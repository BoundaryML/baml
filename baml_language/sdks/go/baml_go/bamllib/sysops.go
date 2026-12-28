package bamllib

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"sync"
	"time"
)

// SysopPolicy selects how a native sysop capability executes.
type SysopPolicy uint8

const (
	// SysopPolicyNative executes the capability natively inside the BAML library.
	SysopPolicyNative SysopPolicy = 0
	// SysopPolicyHost delegates the capability to the Go host via EVENT_SYSOP.
	SysopPolicyHost SysopPolicy = 1
	// SysopPolicyDenied disables the capability; calls fail with an I/O error.
	SysopPolicyDenied SysopPolicy = 2
)

// SysopKind identifies a runtime sysop capability (matching bex2_abi::SysopKind).
type SysopKind uint8

const (
	SysopClock          SysopKind = 0
	SysopRandom         SysopKind = 1
	SysopOutput         SysopKind = 2
	SysopEnv            SysopKind = 3
	SysopArgs           SysopKind = 4
	SysopFilesystem     SysopKind = 5
	SysopHTTP           SysopKind = 6
	SysopWebSocket      SysopKind = 7
	SysopNet            SysopKind = 8
	SysopProcess        SysopKind = 9
	SysopRuntimeCompile SysopKind = 10
)

const (
	sysopPolicySet = 1

	sysopStatusData    = 0
	sysopStatusEnd     = 1
	sysopStatusError   = 2
	sysopStatusTimeout = 3
)

// SysopsConfig overrides runtime sysop capabilities for a loaded Library.
type SysopsConfig struct {
	// Policy overrides per capability (default: SysopPolicyNative).
	Policy map[SysopKind]SysopPolicy
	// Env provides a static environment map read directly in Rust (~20 ns,
	// zero FFI hops). Automatically sets SysopEnv to SysopPolicyHost unless
	// explicitly set to SysopPolicyDenied in Policy.
	Env map[string]string
	// EnvFunc dynamically handles baml.env.get lookups when Env is nil.
	EnvFunc func(key string) (string, bool)
	// HTTP overrides baml.http.* requests using any Go http.RoundTripper
	// (such as http.DefaultTransport, an otelhttp transport, or a mock).
	HTTP http.RoundTripper
	// RawHandler optionally handles other host-delegated sysops (filesystem,
	// websocket) using the raw wire protocol.
	RawHandler func(kind SysopKind, verb uint32, opID uint32, data []byte, complete func(opID uint32, status uint32, data []byte))
}

type sysopRuntime struct {
	cfg *SysopsConfig

	mu      sync.Mutex
	cancels map[uint32]context.CancelFunc
}

func newSysopRuntime(cfg *SysopsConfig) *sysopRuntime {
	if cfg == nil {
		return nil
	}
	return &sysopRuntime{
		cfg:     cfg,
		cancels: map[uint32]context.CancelFunc{},
	}
}

func (s *SysopsConfig) hasDynamicHandlers() bool {
	if s == nil {
		return false
	}
	if s.HTTP != nil || s.EnvFunc != nil || s.RawHandler != nil {
		return true
	}
	for _, p := range s.Policy {
		if p == SysopPolicyHost {
			return true
		}
	}
	return false
}

func buildSysopInit(cfg *SysopsConfig) (flags uint32, mask uint64, envJSON []byte, err error) {
	if cfg == nil {
		return 0, 0, nil, nil
	}
	setPolicy := func(kind SysopKind, pol SysopPolicy) {
		shift := uint(kind) * 2
		mask = (mask &^ (uint64(3) << shift)) | (uint64(pol&3) << shift)
	}
	if cfg.Env != nil {
		envJSON, err = json.Marshal(cfg.Env)
		if err != nil {
			return 0, 0, nil, fmt.Errorf("marshal Sysops.Env: %w", err)
		}
		setPolicy(SysopEnv, SysopPolicyHost)
	} else if cfg.EnvFunc != nil {
		setPolicy(SysopEnv, SysopPolicyHost)
	}
	if cfg.HTTP != nil {
		setPolicy(SysopHTTP, SysopPolicyHost)
	}
	for kind, pol := range cfg.Policy {
		setPolicy(kind, pol)
	}
	return sysopPolicySet, mask, envJSON, nil
}

func (l *Library) onSysopEvent(opID uint32, tag uint64, data []byte) {
	kind := SysopKind(tag & 0xFFFFFFFF)
	verb := uint32((tag >> 32) & 0xFFFFFFFF)
	rt := l.sysops
	if rt == nil || rt.cfg == nil {
		if opID != 0 {
			l.api.sysopComplete(opID, sysopStatusError, []byte("no Go sysop runtime configured"))
		}
		return
	}
	switch kind {
	case SysopHTTP:
		switch verb {
		case 2: // http_abort
			rt.mu.Lock()
			cancel, ok := rt.cancels[opID]
			delete(rt.cancels, opID)
			rt.mu.Unlock()
			if ok && cancel != nil {
				cancel()
			}
		case 1: // http_pull (streamed directly into HostOp queue)
		case 0: // http_start
			if rt.cfg.HTTP == nil {
				l.api.sysopComplete(opID, sysopStatusError, []byte("no Go HTTP RoundTripper configured"))
				return
			}
			go l.runHTTPSysop(opID, rt, data)
		}
	case SysopEnv:
		if verb == 0 {
			if rt.cfg.EnvFunc == nil {
				l.api.sysopComplete(opID, sysopStatusEnd, nil)
				return
			}
			go func() {
				val, ok := rt.cfg.EnvFunc(string(data))
				if !ok {
					l.api.sysopComplete(opID, sysopStatusEnd, nil)
				} else {
					l.api.sysopComplete(opID, sysopStatusData, []byte(val))
				}
			}()
		}
	default:
		if rt.cfg.RawHandler != nil {
			go rt.cfg.RawHandler(kind, verb, opID, data, func(id uint32, status uint32, payload []byte) {
				l.api.sysopComplete(id, status, payload)
			})
		} else if opID != 0 {
			l.api.sysopComplete(opID, sysopStatusError, []byte(fmt.Sprintf("no Go sysop handler for kind %d", kind)))
		}
	}
}

type httpSysopRequestMeta struct {
	Method           string      `json:"method"`
	URL              string      `json:"url"`
	Headers          [][2]string `json:"headers"`
	TimeoutMs        *uint64     `json:"timeout_ms"`
	ConnectTimeoutMs *uint64     `json:"connect_timeout_ms"`
}

type httpSysopResponseHead struct {
	Status  int         `json:"status"`
	URL     string      `json:"url"`
	Headers [][2]string `json:"headers"`
}

func (l *Library) runHTTPSysop(opID uint32, rt *sysopRuntime, data []byte) {
	if len(data) < 4 {
		l.api.sysopComplete(opID, sysopStatusError, []byte("malformed HTTP sysop request"))
		return
	}
	jsonLen := int(binary.LittleEndian.Uint32(data[:4]))
	if 4+jsonLen > len(data) {
		l.api.sysopComplete(opID, sysopStatusError, []byte("truncated HTTP sysop request"))
		return
	}
	var meta httpSysopRequestMeta
	if err := json.Unmarshal(data[4:4+jsonLen], &meta); err != nil {
		l.api.sysopComplete(opID, sysopStatusError, []byte(fmt.Sprintf("invalid HTTP sysop JSON: %v", err)))
		return
	}
	bodyBytes := data[4+jsonLen:]

	ctx := context.Background()
	var cancel context.CancelFunc
	if meta.TimeoutMs != nil && *meta.TimeoutMs > 0 {
		ctx, cancel = context.WithTimeout(ctx, time.Duration(*meta.TimeoutMs)*time.Millisecond)
	} else {
		ctx, cancel = context.WithCancel(ctx)
	}
	rt.mu.Lock()
	rt.cancels[opID] = cancel
	rt.mu.Unlock()
	defer func() {
		rt.mu.Lock()
		delete(rt.cancels, opID)
		rt.mu.Unlock()
		cancel()
	}()

	var bodyReader io.Reader
	if len(bodyBytes) > 0 {
		bodyReader = bytes.NewReader(bodyBytes)
	}
	req, err := http.NewRequestWithContext(ctx, meta.Method, meta.URL, bodyReader)
	if err != nil {
		l.api.sysopComplete(opID, sysopStatusError, []byte(err.Error()))
		return
	}
	for _, h := range meta.Headers {
		req.Header.Add(h[0], h[1])
	}

	resp, err := rt.cfg.HTTP.RoundTrip(req)
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) || errors.Is(ctx.Err(), context.DeadlineExceeded) {
			l.api.sysopComplete(opID, sysopStatusTimeout, []byte("timeout"))
		} else {
			l.api.sysopComplete(opID, sysopStatusError, []byte(err.Error()))
		}
		return
	}
	if resp.Body != nil {
		defer resp.Body.Close()
	}

	respURL := meta.URL
	if resp.Request != nil && resp.Request.URL != nil {
		respURL = resp.Request.URL.String()
	}
	var respHeaders [][2]string
	for k, vals := range resp.Header {
		for _, v := range vals {
			respHeaders = append(respHeaders, [2]string{k, v})
		}
	}
	headBytes, err := json.Marshal(httpSysopResponseHead{
		Status:  resp.StatusCode,
		URL:     respURL,
		Headers: respHeaders,
	})
	if err != nil {
		l.api.sysopComplete(opID, sysopStatusError, []byte(err.Error()))
		return
	}
	l.api.sysopComplete(opID, sysopStatusData, headBytes)

	if resp.Body == nil {
		l.api.sysopComplete(opID, sysopStatusEnd, nil)
		return
	}
	buf := make([]byte, 16*1024)
	for {
		n, rerr := resp.Body.Read(buf)
		if n > 0 {
			if rerr == io.EOF {
				l.api.sysopComplete(opID, sysopStatusEnd, buf[:n])
				return
			}
			l.api.sysopComplete(opID, sysopStatusData, buf[:n])
		}
		if rerr == io.EOF {
			l.api.sysopComplete(opID, sysopStatusEnd, nil)
			return
		}
		if rerr != nil {
			if errors.Is(rerr, context.DeadlineExceeded) || errors.Is(ctx.Err(), context.DeadlineExceeded) {
				l.api.sysopComplete(opID, sysopStatusTimeout, []byte("timeout"))
			} else {
				l.api.sysopComplete(opID, sysopStatusError, []byte(rerr.Error()))
			}
			return
		}
	}
}
