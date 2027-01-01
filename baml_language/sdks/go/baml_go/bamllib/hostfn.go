package bamllib

// Host functions (Go functions passed to BAML), the answers to their host
// calls, host errors, failures nobody awaited, and handles.
//
// A host function is registered under a fresh id when an argument that
// holds it is written (kind 1 in the byte format) and forgotten when the
// library reports that the BAML closure around it was collected
// (HOST_FN_DROPPED). BAML calls it in two ways:
//
//   - while a call made with baml_lib_call_sync runs, baml_lib_call_sync
//     returns BAML_LIB_HOST_CALL on the calling thread; the answer goes back
//     with baml_lib_reply_sync (Library.callSync);
//   - otherwise as a HOST_CALL event, read by the pump; the answer goes back
//     with baml_lib_host_reply (Library.answerEvent).
//
// Either way the function runs on a goroutine of its own, under the context
// of the call that runs the BAML code (a call that already finished:
// context.Background()), so a goroutine waiting on a call still holds no
// thread, and a callback that calls runtime.Goexit or panics ends its own
// goroutine only.

import (
	"context"
	"errors"
	"fmt"
	"reflect"
	"runtime"
	"runtime/debug"
	"strings"
	"sync"
	"sync/atomic"
	"weak"
)

// HostFn is the adapter generated for a Go function passed to BAML: it
// reads the arguments of one host call from args (a u32 count, then each
// argument self-describing), runs the Go function with ctx, writes the
// answer into w (one self-describing value, or a host error record) and
// returns the reply status (ReplyReturned, ReplyThrew or ReplyHostError).
type HostFn func(ctx context.Context, args *Reader, w *Writer) uint32

type hostFn struct {
	fn   HostFn
	prog *Program
}

func (l *Library) hostFn(id uint64) *hostFn {
	l.fnMu.Lock()
	defer l.fnMu.Unlock()
	return l.hostFns[id]
}

// registerHostFn registers fn under a fresh id. Ids are never reused.
func (l *Library) registerHostFn(p *Program, fn HostFn) uint64 {
	id := l.nextFn.Add(1)
	l.fnMu.Lock()
	l.hostFns[id] = &hostFn{fn: fn, prog: p}
	l.fnMu.Unlock()
	return id
}

func (l *Library) unregisterHostFns(ids []uint64) {
	if len(ids) == 0 {
		return
	}
	l.fnMu.Lock()
	for _, id := range ids {
		delete(l.hostFns, id)
	}
	l.fnMu.Unlock()
}

// HostFnCount is the number of host functions the library still holds (for
// tests: drop notices bring it down).
func (l *Library) HostFnCount() int {
	l.fnMu.Lock()
	defer l.fnMu.Unlock()
	return len(l.hostFns)
}

// answerEvent runs the host function of a HOST_CALL event and answers it
// with baml_lib_host_reply. A reply the library no longer waits for (the
// call was cancelled, or its deadline passed) is dropped.
func (l *Library) answerEvent(ctx context.Context, call, reply, fnID uint64, fn *hostFn, args []byte, read epochRead) {
	rb := replyPool.Get().(*replyBuf)
	rb.w.reset()
	rb.w.lib = l
	rb.w.ctx = ctx
	if fn != nil {
		rb.w.prog = fn.prog
	}
	l.invoke(ctx, fnID, fn, args, &rb.w, func(status uint32) {
		l.hv.endRead(read)
		rc := l.api.hostReply(reply, status, rb)
		if rc == rcOK {
			rb.w.commit()
			// A handle in an accepted reply stays valid until the library
			// has read it (README "Handles in accepted bytes").
			rb.w.unpinAll()
		} else {
			// Nothing was delivered: the host values it carried count no
			// send, and its handles are not held.
			rb.w.rollback()
		}
		rb.w.reset()
		if cap(rb.w.B) > 1<<20 {
			rb.w.B = make([]byte, 0, 256)
		}
		replyPool.Put(rb)
	})
}

var replyPool = newPool(func() any { return newReplyBuf() })

// invoke runs a host function and hands its reply status to finish, which
// runs on the same goroutine, also when the function panics or calls
// runtime.Goexit (finish is deferred).
func (l *Library) invoke(ctx context.Context, fnID uint64, fn *hostFn, args []byte, w *Writer, finish func(uint32)) {
	status := uint32(ReplyHostError)
	finished := false
	defer func() {
		if !finished {
			recovered := recover()
			w.discard()
			switch {
			case recovered != nil:
				// A callback whose Go surface returns no error forwards a
				// BAML error it received by panicking with it: thrown on.
				// Any other panic is the host's own.
				if err, ok := recovered.(error); ok && fn != nil {
					if status, ok = fn.prog.forward(w, err, -1); ok {
						break
					}
					w.discard()
				}
				status = l.writeHostError(w, &panicError{value: recovered}, string(debug.Stack()))
			default:
				// runtime.Goexit: recover returns nil while deferred
				// functions run.
				status = l.writeHostError(w, errors.New("Go host callable exited without returning"), string(debug.Stack()))
			}
		}
		finish(status)
	}()
	if fn == nil {
		status = l.writeHostError(w, fmt.Errorf("no Go host function is registered under id %d", fnID), "")
		finished = true
		return
	}
	// As with the default back end, the callback gets a context of its own,
	// cancelled (context.Canceled) when the call running the BAML code ends
	// early: by a cancel or a deadline.
	cbctx, cancel := context.WithCancel(context.Background())
	stop := context.AfterFunc(ctx, cancel)
	defer stop()
	defer cancel()
	r := Reader{B: args, prog: fn.prog, ctx: cbctx}
	w.ctx = cbctx
	w.prog = fn.prog
	status = fn.fn(cbctx, &r, w)
	finished = true
}

// panicError is a panic of a Go host function, raised in BAML as
// baml.errors.HostCallable. Unexported, so its class name is "Error", as
// with the default back end.
type panicError struct{ value any }

func (e *panicError) Error() string { return fmt.Sprintf("Go host callable panicked: %v", e.value) }

// ArgumentError is what a generated adapter reports when it cannot read a
// host call's arguments (a count or a value that is not what the function
// type says): a failure of the SDK's own, which the default back end
// surfaces as baml.panics.SdkPanic.
func (w *Writer) ArgumentError(p *Program, err error) uint32 {
	return w.PanicReply(p, "baml.panics.SdkPanic", fmt.Sprintf("decode BAML host-call arguments: %v", err))
}

// ContractViolation answers a host call with a
// baml.panics.HostContractViolation panic: the Go function broke its
// declared contract (a result or thrown value that is not of the declared
// type, a return from a function declared to return never), as the default
// back end reports it.
func (w *Writer) ContractViolation(p *Program, message string) uint32 {
	return w.PanicReply(p, "baml.panics.HostContractViolation", message)
}

// ResultError answers a host call whose return value failed to encode:
// wire-depth limits surface as baml.panics.SdkPanic (a bridge failure),
// while type/contract mismatches surface as baml.panics.HostContractViolation.
func (w *Writer) ResultError(p *Program, err error) uint32 {
	if strings.Contains(err.Error(), "nested deeper than") {
		return w.PanicReply(p, "baml.panics.SdkPanic", err.Error())
	}
	return w.ContractViolation(p, "the callable's result does not inhabit its declared type: "+err.Error())
}

// PanicReply answers with a Format v7 SlotPanicRecord carrying className and
// message. The library constructs the listed baml.panics class (or falls back
// to a panic string).
func (w *Writer) PanicReply(p *Program, className, message string) uint32 {
	w.discard()
	message = strings.ToValidUTF8(message, "\uFFFD")
	w.U8(SlotPanicRecord)
	w.String(className)
	w.U32(1)
	w.String("message")
	w.WriteSlotString(message)
	return ReplyPanic
}

// Failure is how a generated adapter answers with the error its Go function
// returned (other than a value thrown with baml_go.Throw as the declared
// type): a BAML error the function received is thrown on as it arrived, a
// value thrown as another Go type is sent as thrown (the library refuses it
// as a contract violation), and anything else is a host error.
func (w *Writer) Failure(p *Program, err error) uint32 {
	return w.FailureAt(p, err, -1)
}

// FailureAt is Failure for a callback whose declared throws type is at
// union site throwsSite (the site of the function type's "x" step): a BAML
// error thrown on names its union member as the callback declares it.
func (w *Writer) FailureAt(p *Program, err error, throwsSite int) uint32 {
	w.discard()
	if status, ok := p.forward(w, err, throwsSite); ok {
		return status
	}
	w.discard()
	return w.lib.writeHostError(w, err, "")
}

// forward writes err when the manifest classifies it as a BAML error to
// throw on, or a value thrown as another Go type.
func (p *Program) forward(w *Writer, err error, throwsSite int) (uint32, bool) {
	if p == nil || p.m.Classify == nil || err == nil {
		return 0, false
	}
	f := p.m.Classify(err)
	switch f.Kind {
	case FailForward:
		var held []heldValue
		var handles []*Handle
		if info, ok := f.Held.(*forwardHeld); ok && info != nil {
			held, handles = info.values, info.handles
		}
		out, rerr := forwardSlot(f.Payload)
		if rerr != nil {
			return w.ContractViolation(p, "the BAML error the callable returned cannot be thrown on: "+rerr.Error()), true
		}
		for _, h := range handles {
			if !w.pinHandle(h) {
				return w.ContractViolation(p, "the BAML error the callable returned carries a released handle"), true
			}
		}
		w.B = append(w.B, out...)
		for _, h := range held {
			w.retainToken(h.token, h.value)
		}
		if f.Panic {
			return ReplyPanic, true
		}
		return ReplyThrew, true
	case FailThrown:
		return w.ContractViolation(p, fmt.Sprintf("the callable threw a Go %s, not a value of its declared throws type", f.GoType)), true
	}
	return 0, false
}

// Kinds of Failure.
const (
	// FailRaised is a Go error of the host's own: a host error.
	FailRaised = iota
	// FailForward is a BAML error the callback received and returns (or
	// panics with): its bytes are thrown on.
	FailForward
	// FailThrown is a value thrown with baml_go.Throw as a Go type other
	// than the declared one.
	FailThrown
)

// Failure classifies a callback's error (Manifest.Classify).
type Failure struct {
	Kind    int
	Payload []byte // FailForward: the thrown value, self-describing
	Held    any    // FailForward: the host values it carries
	Panic   bool   // FailForward: the value is a panic
	GoType  string // FailThrown: the Go type it was thrown as
}

// writeHostError writes a Format v7 host error (reply status 2): u32 count (5)
// followed by 5 flat slots for baml.errors.HostCallable (message, class_name,
// language, traceback, _handle).
func (l *Library) writeHostError(w *Writer, err error, traceback string) uint32 {
	w.discard()
	w.lib = l
	w.U32(5)
	w.WriteSlotString(strings.ToValidUTF8(err.Error(), "\uFFFD"))
	w.WriteSlotString(hostErrorClassName(err))
	w.WriteSlotString("go")
	if traceback == "" {
		w.WriteSlotNull()
	} else {
		w.WriteSlotString(strings.ToValidUTF8(traceback, "\uFFFD"))
	}
	w.WriteSlotHostValue(nil, err)
	return ReplyHostError
}

// hostErrorClassName is the name of err's Go type (behind pointers), or
// "Error" for an unnamed or unexported one, as the default back end says.
func hostErrorClassName(err error) string {
	if err == nil {
		return "Error"
	}
	t := reflect.TypeOf(err)
	for t.Kind() == reflect.Pointer {
		t = t.Elem()
	}
	name := t.Name()
	if name == "" || name[0] < 'A' || name[0] > 'Z' {
		return "Error"
	}
	return name
}

// UnhandledHandler is called with the error of a task a call spawned that
// failed with nobody awaiting it (an UNHANDLED event, which the library
// sends after a collection finds the task unreachable). The default panics
// on a goroutine of its own, which ends the process, as the default back
// end does. Set it before the first call.
var UnhandledHandler = func(err error) { panic(err) }

func (l *Library) unhandled(status uint32, data []byte, read epochRead) {
	ended := false
	defer func() {
		if !ended {
			l.hv.endRead(read)
		}
	}()
	var err error
	l.mu.Lock()
	var p *Program
	if len(l.progs) > 0 {
		p = l.progs[0]
	}
	l.mu.Unlock()
	if p != nil {
		err = p.statusError(context.Background(), status, data)
	} else {
		err = fmt.Errorf("BAML spawned work failed (status %d)", status)
	}
	ended = true
	l.hv.endRead(read)
	if err == nil {
		err = errors.New("BAML spawned work failed without an error result")
	}
	UnhandledHandler(err)
}

// Handle owns one handle the library issued (a function value BAML
// returned, or an instance of an opaque class). It is released when the Go
// value is collected, or by Release; a call that sends it keeps it valid
// until the call ends (an async call reads its arguments after
// baml_lib_call returns), so a Release meanwhile waits for the call.
type Handle struct {
	id         uint64
	lib        *Library
	pins       atomic.Int64
	released   atomic.Bool // Release was called
	freed      atomic.Bool // baml_lib_release ran
	realizedTy atomic.Pointer[RealizedTy]
	wrapMu     sync.Mutex
	wrappers   map[reflect.Type]any // reflect.Type of *W -> weak.Pointer[W]
}

// SetRealizedType caches the canonical RealizedTy on h if not already set.
func (h *Handle) SetRealizedType(rt *RealizedTy) {
	if h != nil && rt != nil {
		h.realizedTy.CompareAndSwap(nil, rt)
	}
}

// CachedRealizedType returns the cached canonical RealizedTy on h, or nil.
func (h *Handle) CachedRealizedType() *RealizedTy {
	if h == nil {
		return nil
	}
	return h.realizedTy.Load()
}

func (l *Library) newHandle(id uint64) *Handle {
	l.internMu.Lock()
	if wp, ok := l.intern[id]; ok {
		if existing := wp.Value(); existing != nil && !existing.released.Load() {
			l.internMu.Unlock()
			// Deduplicate: release the duplicate C handle count outside the
			// lock so repeated crossings never accumulate refcounts (H1).
			l.api.release(id)
			return existing
		}
	}
	h := &Handle{id: id, lib: l}
	l.intern[id] = weak.Make(h)
	l.internMu.Unlock()
	l.handles.Add(1)
	runtime.SetFinalizer(h, func(h *Handle) { h.free() })
	return h
}

// InternWrapper returns the canonical *W wrapper for h (creating one via
// makeWrapper on first access) without creating a strong reference cycle
// between h and *W.
func InternWrapper[W any](h *Handle, makeWrapper func(*Handle) *W) *W {
	if h == nil {
		return nil
	}
	t := reflect.TypeFor[*W]()
	h.wrapMu.Lock()
	defer h.wrapMu.Unlock()
	if h.wrappers == nil {
		h.wrappers = make(map[reflect.Type]any, 2)
	}
	if raw, ok := h.wrappers[t]; ok {
		if wp, ok := raw.(weak.Pointer[W]); ok {
			if existing := wp.Value(); existing != nil {
				return existing
			}
		}
	}
	w := makeWrapper(h)
	h.wrappers[t] = weak.Make(w)
	return w
}

// SameReference reports whether h and other (a *Handle) name the same BAML
// object: the same load of the library and the same handle id. While Go
// holds a reference to an object, every crossing of it carries the same id
// (each crossing is one count, given back by its own Handle).
func (h *Handle) SameReference(other any) bool {
	o, ok := other.(*Handle)
	return ok && h != nil && o != nil && h.lib == o.lib && h.id == o.id
}

type referenceKey struct {
	lib *Library
	id  uint64
}

// ReferenceKey is a comparable key of the object h names (its load and its
// id): references hash by it.
func (h *Handle) ReferenceKey() any {
	if h == nil {
		return nil
	}
	return referenceKey{h.lib, h.id}
}

// ID is the library's handle id (0 once released).
func (h *Handle) ID() uint64 {
	if h == nil || h.freed.Load() {
		return 0
	}
	return h.id
}

// Release lets the handle go now instead of when the Go value is
// collected; a call still using it keeps it until the call ends.
func (h *Handle) Release() {
	if h == nil || h.released.Swap(true) {
		return
	}
	h.lib.internMu.Lock()
	if wp, ok := h.lib.intern[h.id]; ok {
		if cur := wp.Value(); cur == nil || cur == h {
			delete(h.lib.intern, h.id)
		}
	}
	h.lib.internMu.Unlock()
	if h.pins.Load() == 0 {
		h.free()
	}
}

func (h *Handle) pin() bool {
	h.pins.Add(1)
	if h.released.Load() {
		h.unpin()
		return false
	}
	return true
}

func (h *Handle) unpin() {
	if h.pins.Add(-1) == 0 && h.released.Load() {
		h.free()
	}
}

func (h *Handle) free() {
	if h.freed.Swap(true) {
		return
	}
	runtime.SetFinalizer(h, nil)
	h.lib.internMu.Lock()
	if wp, ok := h.lib.intern[h.id]; ok {
		if cur := wp.Value(); cur == nil || cur == h {
			delete(h.lib.intern, h.id)
		}
	}
	h.lib.internMu.Unlock()
	h.lib.api.release(h.id)
	h.lib.handles.Add(-1)
}

// HandleCount is the number of handles Go still holds (for tests).
func (l *Library) HandleCount() int64 { return l.handles.Load() }
