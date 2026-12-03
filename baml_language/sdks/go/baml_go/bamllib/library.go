package bamllib

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"sync/atomic"
)

// Library is one loaded shared library: its C functions, its description,
// and the event pump that wakes waiting calls.
//
// How a call waits without holding an OS thread: a goroutine blocked inside
// a C call holds its thread for as long as the call blocks, so 10,000
// waiting calls would mean 10,000 threads. A call that may wait is therefore
// started with baml_lib_call, which returns at once, and the goroutine waits
// on a channel. One pump goroutine waits for the library's wake descriptor
// through Go's poller (kqueue, epoll), so waiting costs it no thread either;
// when the descriptor is readable it takes every queued event with
// baml_lib_next_event and hands each to the channel of its call.
type Library struct {
	path string
	api  capi
	desc Description

	syncPath bool
	// syncSlots bounds the calls on the direct path at once: each holds an
	// OS thread while it runs, and Go's thread limit is fatal. Calls over
	// the bound go through baml_lib_call and wait on a channel instead.
	syncSlots chan struct{}

	mu      sync.Mutex
	waiters map[uint64]chan event
	early   map[uint64]event // events that arrived before their call registered
	// pumpDead is set when the pump stopped: every waiting call got it, and
	// every later waiting call fails with it at once.
	pumpDead error

	pumpOnce sync.Once
	pumpErr  error
	wake     *os.File

	takes atomic.Int64 // results fetched with baml_lib_take (for tests)
}

// event is one finished async call, or the pump's failure.
type event struct {
	status uint32
	data   []byte
	err    error
}

// Config is how the library is started.
type Config struct {
	// Workers is the number of worker threads; 0 lets the library choose.
	Workers uint32
	// MaxCalls bounds the calls in flight; 0 lets the library choose.
	MaxCalls uint32
	// AsyncOnly sends every call through baml_lib_call, also those
	// `describe` says can never wait (which otherwise use
	// baml_lib_call_sync on the calling thread). The environment variable
	// BAML_LIBRARY_ASYNC_ONLY=1 sets it too. For measurements, and for a
	// program that wants every call to hold no thread.
	AsyncOnly bool
}

var (
	openMu sync.Mutex
	opened = map[string]*Library{}
)

// Open loads the library at path and starts it, once per process and file.
// Every Open of the same file (by any path that resolves to it) returns the
// same Library, so two generated packages that use one library share its
// pump and its table of waiting calls. A second, different library is
// refused.
func Open(path string, cfg Config) (*Library, error) {
	openMu.Lock()
	defer openMu.Unlock()
	if resolved, err := filepath.EvalSymlinks(path); err == nil {
		if abs, err := filepath.Abs(resolved); err == nil {
			path = abs
		}
	}
	if lib, ok := opened[path]; ok {
		return lib, nil
	}
	// The same file under another name (a hard link): the same library.
	if info, err := os.Stat(path); err == nil {
		for other, lib := range opened {
			if otherInfo, err := os.Stat(other); err == nil && os.SameFile(info, otherInfo) {
				return lib, nil
			}
		}
	}
	if len(opened) > 0 {
		// The library's runtime is process-wide; a second, different
		// library would share its exported names.
		for other := range opened {
			return nil, fmt.Errorf("a BAML library is already loaded in this process (%s)", other)
		}
	}
	api, err := openAPI(path)
	if err != nil {
		return nil, fmt.Errorf("load BAML library %s: %w", path, err)
	}
	ib := newInitBuf()
	ib.cfg.workers = cfg.Workers
	ib.cfg.maxCalls = cfg.MaxCalls
	switch rc := api.init(ib); rc {
	case rcOK, rcAlready:
	case rcInitFailed:
		n := min(int(ib.errLen), len(ib.err))
		return nil, fmt.Errorf("BAML library %s: program initialization failed: %s", path, ib.err[:n])
	default:
		return nil, fmt.Errorf("BAML library %s: baml_lib_init returned %d", path, rc)
	}
	n := api.describe(ib)
	ib.out = make([]byte, n)
	if got := api.describe(ib); got != n {
		return nil, fmt.Errorf("BAML library %s: description changed size", path)
	}
	lib := &Library{
		path:      path,
		api:       api,
		syncPath:  !cfg.AsyncOnly,
		syncSlots: make(chan struct{}, 4*runtime.GOMAXPROCS(0)),
		waiters:   map[uint64]chan event{},
		early:     map[uint64]event{},
	}
	if err := json.Unmarshal(ib.out, &lib.desc); err != nil {
		return nil, fmt.Errorf("BAML library %s: bad description: %w", path, err)
	}
	lib.desc.prepare()
	opened[path] = lib
	return lib, nil
}

// Description is what baml_lib_describe returns.
func (l *Library) Description() *Description { return &l.desc }

// Stats returns the library's counters as JSON.
func (l *Library) Stats() []byte {
	ib := newInitBuf()
	for {
		n := l.api.stats(ib)
		if n <= uintptr(len(ib.out)) {
			return append([]byte(nil), ib.out[:n]...)
		}
		// The counters grew between the calls: ask again with room to spare.
		ib.out = make([]byte, n+64)
	}
}

// startPump starts the event pump on first use.
func (l *Library) startPump() error {
	l.pumpOnce.Do(func() {
		fd := l.api.wakeFD()
		if fd < 0 {
			l.pumpErr = errors.New("BAML library has no wake descriptor (not initialized)")
			return
		}
		wake, err := pollable(fd)
		if err != nil {
			l.pumpErr = err
			return
		}
		l.wake = wake
		raw, err := l.wake.SyscallConn()
		if err != nil {
			l.pumpErr = fmt.Errorf("poll the BAML wake descriptor: %w", err)
			return
		}
		go func() {
			eb := newEventBuf()
			// Read calls the function, and while it returns false waits in the
			// poller until the descriptor is readable again. The library keeps
			// the descriptor readable exactly while events are queued, and
			// baml_lib_next_event drains it, so the pump never reads it.
			err := raw.Read(func(uintptr) bool {
				l.drain(eb)
				return false
			})
			// Read returns only when polling fails. Waiting calls would then
			// wait forever: fail them, and every later one, with the cause.
			if err == nil {
				err = errors.New("stopped")
			}
			l.stopPump(fmt.Errorf("BAML library event pump stopped: %w", err))
		}()
	})
	return l.pumpErr
}

// stopPump fails every waiting call and makes later waiting calls fail.
func (l *Library) stopPump(err error) {
	l.mu.Lock()
	l.pumpDead = err
	waiters := l.waiters
	l.waiters = map[uint64]chan event{}
	l.early = map[uint64]event{}
	l.mu.Unlock()
	for _, ch := range waiters {
		ch <- event{err: err}
	}
}

// drain takes every queued event and delivers it.
func (l *Library) drain(eb *eventBuf) {
	for {
		switch rc := l.api.nextEvent(eb); rc {
		case rcOK:
			if eb.ev.kind != eventFinished {
				continue
			}
			data := append([]byte(nil), eb.out[:eb.ev.len]...)
			l.deliver(eb.ev.call, event{status: eb.ev.status, data: data})
			if len(eb.out) > 1<<20 {
				// Do not keep the largest event's room forever.
				eb.out = make([]byte, 4096)
			}
		case rcTooSmall:
			eb.grow(eb.ev.len)
		default:
			return
		}
	}
}

func (l *Library) deliver(call uint64, ev event) {
	l.mu.Lock()
	ch, ok := l.waiters[call]
	if ok {
		delete(l.waiters, call)
	} else {
		l.early[call] = ev
	}
	l.mu.Unlock()
	if ok {
		ch <- ev // buffered: never blocks, also when the caller gave up
	}
}

// call runs function id with the arguments in b and returns the status and
// the result bytes. The bytes live in b (sync path) or in a fresh slice
// (async path) and stay valid until b goes back to the pool.
func (l *Library) call(ctx context.Context, id uint32, mayWait bool, b *callBuf) (uint32, []byte, error) {
	if !mayWait && l.syncPath {
		select {
		case l.syncSlots <- struct{}{}:
			status, data, err := l.callSync(id, b)
			<-l.syncSlots
			// The direct path cannot be interrupted. A deadline that passed
			// while it ran still ends the call with the context's error, so
			// both paths report a passed deadline alike; the work is done.
			if err == nil {
				if cerr := ctx.Err(); cerr != nil {
					return 0, nil, cerr
				}
			}
			return status, data, err
		default:
			// Too many direct calls at once: wait on a channel instead.
		}
	}
	if err := l.startPump(); err != nil {
		return 0, nil, err
	}
	l.mu.Lock()
	dead := l.pumpDead
	l.mu.Unlock()
	if dead != nil {
		return 0, nil, dead
	}
	var timeout uint64 // deadlines are refused by the library until step 2; see below
	callID := l.api.call(uint64(id), b, timeout)
	if callID == 0 {
		return 0, nil, errors.New("BAML library refused to start the call (not initialized)")
	}
	l.mu.Lock()
	if l.pumpDead != nil {
		dead := l.pumpDead
		l.mu.Unlock()
		l.api.cancel(callID)
		return 0, nil, dead
	}
	ev, arrived := l.early[callID]
	if arrived {
		delete(l.early, callID)
	} else {
		l.waiters[callID] = b.ch
	}
	l.mu.Unlock()
	if arrived {
		return ev.status, ev.data, nil
	}
	done := ctx.Done()
	if done == nil {
		ev = <-b.ch
		return ev.status, ev.data, ev.err
	}
	select {
	case ev = <-b.ch:
		return ev.status, ev.data, ev.err
	case <-done:
		// A cancelled context and a passed deadline both end the call here:
		// the library cannot take a deadline yet (timeout_ms must be 0), so
		// a context deadline is enforced by cancelling. The call ends where
		// it next waits; its event is still delivered into b.ch, which is
		// therefore not reused.
		l.api.cancel(callID)
		b.ch = make(chan event, 1)
		return 0, nil, ctx.Err()
	}
}

func (l *Library) callSync(id uint32, b *callBuf) (uint32, []byte, error) {
	rc := l.api.callSync(uint64(id), b, 0)
	switch rc {
	case rcOK:
	case rcTooSmall:
		b.grow(b.res.len)
		l.takes.Add(1)
		if rc := l.api.take(b.res.call, b); rc != rcOK {
			return 0, nil, fmt.Errorf("baml_lib_take returned %d", rc)
		}
	default:
		return 0, nil, fmt.Errorf("baml_lib_call_sync returned %d", rc)
	}
	return b.res.status, b.out[:b.res.len], nil
}
