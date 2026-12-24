package bamllib

// The C functions of a BAML program built with `baml pack --native --shared`
// (`bex2_boundary/baml_lib.h`), behind one small interface with two
// implementations:
//
//   - capi_purego.go (the default): a pure-Go loader. It needs no C compiler
//     when the user builds or cross-compiles. It calls through
//     purego.SyscallN with an argument array kept in the heap buffer of the
//     call, so a call allocates nothing.
//   - capi_cgo.go (build tag `bamllib_cgo`): cgo and a few C shims that call
//     the dlopen'ed functions. A fallback in case a Go release breaks the
//     loader.
//
// Memory handed to C: every pointer either implementation passes to C points
// into a callBuf (inside a Call), an eventBuf or an initBuf. Those are only
// ever made by noinline constructors (newCall, newEventBuf, newInitBuf), so they live on the heap, which Go never moves.
// A buffer on a goroutine stack would be wrong: a goroutine's stack can be
// copied to a new address while the C call runs (it happened in the cost
// measurement: C wrote a result into the old stack). The interface takes these
// buffer types instead of raw pointers so no other memory can reach C.

import (
	"errors"
	"unsafe"
)

// errUnsupported is what loading a library returns on a target where the
// runtime cannot call C yet. Supported: darwin and linux, on amd64 and
// arm64 (purego by default, or cgo with the bamllib_cgo build tag).
var errUnsupported = errors.New("the native BAML runtime does not support this platform yet (darwin and linux on amd64 or arm64)")

// Return codes and statuses (baml_lib.h).
const (
	rcOK            = 0
	rcTooSmall      = 1
	rcEmpty         = 2
	rcAlready       = 3
	rcUnknownCall   = 4
	rcUnknownHandle = 5
	rcHostCall      = 6
	rcUnknownReply  = 7
	rcWrongReply    = 8
	rcInitFailed    = -3

	targetExport   = 0
	targetCallable = 1
	// targetOptions (BAML_LIB_TARGET_OPTIONS), OR-ed into a target kind:
	// the argument bytes start with an options block.
	targetOptions = 0x100
	// optionCancel is bit 0 of the options block: cancel tokens.
	optionCancel = 1

	eventFinished         = 1
	eventHostCall         = 2
	eventHostFnDropped    = 3
	eventUnhandled        = 4
	eventHostValueDropped = 5
	eventSysop            = 6
)

// Statuses of a host function's answer (baml_lib.h, BAML_LIB_REPLY_*).
const (
	ReplyReturned  = 0
	ReplyThrew     = 1
	ReplyHostError = 2
	// ReplyPanic raises one self-describing value (a string, or an instance
	// of a baml.panics class) as a panic in the waiting task.
	ReplyPanic = 3
)

// Call statuses (crate README, "Results").
const (
	StatusReturned  = 0
	StatusThrew     = 1
	StatusPanicked  = 2
	StatusExited    = 3
	StatusCancelled = 4
	StatusTimedOut  = 5
	StatusRefused   = 6
)

// cConfig is baml_lib_config.
type cConfig struct {
	size            uint32
	workers         uint32
	maxCalls        uint32
	sysopFlags      uint32
	sysopPolicyMask uint64
	envOverrides    uintptr
	envOverridesLen uintptr
}

// cResult is baml_lib_result (40 bytes since format 4).
type cResult struct {
	call   uint64
	status uint32
	kind   uint32
	len    uint64
	reply  uint64
	hostFn uint64
}

// cEvent is baml_lib_event (40 bytes since format 4).
type cEvent struct {
	call   uint64
	kind   uint32
	status uint32
	len    uint64
	reply  uint64
	hostFn uint64
}

// callBuf is everything one call hands to C: the argument bytes, room for the
// result, the result header, and (for the pure-Go loader) the argument array.
// reply holds a host function's answer on the sync path (reply_sync).
type callBuf struct {
	args   Writer
	reply  Writer
	out    []byte
	res    cResult
	argv   [8]uintptr
	wt     waiter
	reader Reader
	// discard: see waiter.discard.
	discard func(status uint32, data []byte)
	// read: this call's result is being read (see event.read).
	read    epochRead
	reading bool
}

// replyBuf is what baml_lib_host_reply receives: a host function's answer
// to a host-call event.
type replyBuf struct {
	w    Writer
	argv [8]uintptr
}

//go:noinline
func newReplyBuf() *replyBuf {
	b := new(replyBuf)
	b.w.B = make([]byte, 0, 256)
	return b
}

// eventBuf is what the event pump hands to baml_lib_next_event.
type eventBuf struct {
	ev   cEvent
	out  []byte
	argv [8]uintptr
}

// initBuf is what baml_lib_init and baml_lib_describe receive.
type initBuf struct {
	cfg          cConfig
	envOverrides []byte
	errLen       uintptr
	err          []byte
	out          []byte
	argv         [8]uintptr
}

const initialOut = 512

//go:noinline
func newEventBuf() *eventBuf {
	b := new(eventBuf)
	b.out = make([]byte, 4096)
	return b
}

//go:noinline
func newInitBuf() *initBuf {
	b := new(initBuf)
	b.err = make([]byte, 4096)
	return b
}

// grow gives the buffer room for n result bytes. The new slice is stored in
// a heap object, so it is heap memory too.
func (b *callBuf) grow(n uint64) {
	if uint64(len(b.out)) < n {
		b.out = make([]byte, n)
	}
}

func (b *eventBuf) grow(n uint64) {
	if uint64(len(b.out)) < n {
		b.out = make([]byte, n)
	}
}

// capi is the library's C surface. Each method maps to one C function.
type capi interface {
	// init runs baml_lib_init with b.cfg; on failure the message is in b.err[:b.errLen].
	init(b *initBuf) int32
	// describe copies the description into b.out (nil asks the length).
	describe(b *initBuf) uintptr
	stats(b *initBuf) uintptr
	// call starts an async call with the bytes in b.args.
	call(kind uint32, target uint64, b *callBuf, timeoutMs uint64) uint64
	// callSync runs a call on this thread, result into b.out and b.res.
	callSync(kind uint32, target uint64, b *callBuf, timeoutMs uint64) int32
	// take copies a kept result (or a host call's arguments, by reply id)
	// into b.out.
	take(id uint64, b *callBuf) int32
	// replySync answers a host call of a sync call with b.reply and waits
	// for the call, like callSync.
	replySync(reply uint64, status uint32, b *callBuf) int32
	// hostReply answers a host-call event with b.w.
	hostReply(reply uint64, status uint32, b *replyBuf) int32
	release(handle uint64) int32
	cancel(call uint64) int32
	wakeFD() int32
	// nextEvent pops one event into b.ev and b.out.
	nextEvent(b *eventBuf) int32
	// instantiate runs baml_lib_instantiate (ok false: the library has no
	// such function).
	instantiate(fn uint64, typeArgs []byte, derived *uint64, out []byte, outLen *uintptr) (rc int32, ok bool)
	// sysopComplete runs baml_lib_sysop_complete (no-op when the library lacks it).
	sysopComplete(opID uint32, status uint32, data []byte) int32
}

// ptr is the address of a byte slice's data, or 0 for an empty slice (the
// library accepts a null pointer with a zero length).
func ptr(b []byte) uintptr {
	if len(b) == 0 {
		return 0
	}
	return uintptr(unsafe.Pointer(&b[0]))
}

// The symbols every library exports.
var symbolNames = [...]string{
	"baml_lib_init",
	"baml_lib_describe",
	"baml_lib_stats",
	"baml_lib_call",
	"baml_lib_call_sync",
	"baml_lib_take",
	"baml_lib_cancel",
	"baml_lib_wake_fd",
	"baml_lib_next_event",
	"baml_lib_release",
	"baml_lib_host_reply",
	"baml_lib_reply_sync",
}

// The symbols a library may lack (an older one): looked up separately.
const (
	symInstantiateName   = "baml_lib_instantiate"
	symSysopCompleteName = "baml_lib_sysop_complete"
)

const (
	symInit = iota
	symDescribe
	symStats
	symCall
	symCallSync
	symTake
	symCancel
	symWakeFD
	symNextEvent
	symRelease
	symHostReply
	symReplySync
	symCount
)
