//go:build bamllib_cgo && cgo && (darwin || linux) && (amd64 || arm64)

package bamllib

/*
#cgo linux LDFLAGS: -ldl
#include <dlfcn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

// One shim per C function: cgo cannot call a function pointer itself.
typedef int32_t (*init_fn)(const void *, uint8_t *, size_t, size_t *);
typedef size_t (*describe_fn)(uint8_t *, size_t);
typedef uint64_t (*call_fn)(uint32_t, uint64_t, const uint8_t *, size_t, uint64_t);
typedef int32_t (*call_sync_fn)(uint32_t, uint64_t, const uint8_t *, size_t, uint64_t, uint8_t *, size_t, void *);
typedef int32_t (*take_fn)(uint64_t, uint8_t *, size_t, size_t *);
typedef int32_t (*cancel_fn)(uint64_t);
typedef int32_t (*wake_fd_fn)(void);
typedef int32_t (*next_event_fn)(void *, uint8_t *, size_t);
typedef int32_t (*release_fn)(uint64_t);
typedef int32_t (*host_reply_fn)(uint64_t, uint32_t, const uint8_t *, size_t);
typedef int32_t (*instantiate_fn)(uint64_t, const uint8_t *, size_t, uint64_t *, uint8_t *, size_t, size_t *);
typedef int32_t (*reply_sync_fn)(uint64_t, uint32_t, const uint8_t *, size_t, uint8_t *, size_t, void *);
typedef int32_t (*sysop_complete_fn)(uint32_t, uint32_t, const uint8_t *, size_t);

static int32_t bl_init(void *f, const void *c, uint8_t *e, size_t n, size_t *l) { return ((init_fn)f)(c, e, n, l); }
static size_t bl_describe(void *f, uint8_t *o, size_t n) { return ((describe_fn)f)(o, n); }
static uint64_t bl_call(void *f, uint32_t k, uint64_t t, const uint8_t *a, size_t n, uint64_t to) { return ((call_fn)f)(k, t, a, n, to); }
static int32_t bl_call_sync(void *f, uint32_t k, uint64_t t, const uint8_t *a, size_t n, uint64_t to, uint8_t *o, size_t c, void *r) { return ((call_sync_fn)f)(k, t, a, n, to, o, c, r); }
static int32_t bl_release(void *f, uint64_t h) { return ((release_fn)f)(h); }
static int32_t bl_host_reply(void *f, uint64_t id, uint32_t s, const uint8_t *b, size_t n) { return ((host_reply_fn)f)(id, s, b, n); }
static int32_t bl_reply_sync(void *f, uint64_t id, uint32_t s, const uint8_t *b, size_t n, uint8_t *o, size_t c, void *r) { return ((reply_sync_fn)f)(id, s, b, n, o, c, r); }
static int32_t bl_take(void *f, uint64_t id, uint8_t *o, size_t c) { return ((take_fn)f)(id, o, c, NULL); }
static int32_t bl_cancel(void *f, uint64_t id) { return ((cancel_fn)f)(id); }
static int32_t bl_wake_fd(void *f) { return ((wake_fd_fn)f)(); }
static int32_t bl_instantiate(void *f, uint64_t fn, const uint8_t *a, size_t n, uint64_t *d, uint8_t *o, size_t c, size_t *l) { return ((instantiate_fn)f)(fn, a, n, d, o, c, l); }
static int32_t bl_next_event(void *f, void *e, uint8_t *o, size_t c) { return ((next_event_fn)f)(e, o, c); }
static int32_t bl_sysop_complete(void *f, uint32_t op, uint32_t st, const uint8_t *d, size_t n) { return ((sysop_complete_fn)f)(op, st, d, n); }
*/
import "C"

import (
	"errors"
	"unsafe"
)

// CallPath names the implementation that calls C, for tests and benchmarks.
const CallPath = "cgo"

// cgoAPI calls the dlopen'ed functions through the C shims above. The
// library is opened at run time, as with the pure-Go loader, so the path is
// chosen the same way and the program does not link against it.
type cgoAPI struct {
	sym       [symCount]unsafe.Pointer
	inst      unsafe.Pointer // baml_lib_instantiate, nil in a library without it
	sysopComp unsafe.Pointer // baml_lib_sysop_complete, nil in a library without it
}

func openAPI(path string) (capi, error) {
	cpath := C.CString(path)
	defer C.free(unsafe.Pointer(cpath))
	handle := C.dlopen(cpath, C.RTLD_NOW|C.RTLD_LOCAL)
	if handle == nil {
		return nil, errors.New(C.GoString(C.dlerror()))
	}
	api := &cgoAPI{}
	for i, name := range symbolNames {
		cname := C.CString(name)
		addr := C.dlsym(handle, cname)
		C.free(unsafe.Pointer(cname))
		if addr == nil {
			return nil, errors.New("missing symbol " + name)
		}
		api.sym[i] = addr
	}
	cname := C.CString(symInstantiateName)
	api.inst = C.dlsym(handle, cname)
	C.free(unsafe.Pointer(cname))
	sname := C.CString(symSysopCompleteName)
	api.sysopComp = C.dlsym(handle, sname)
	C.free(unsafe.Pointer(sname))
	return api, nil
}

func bytesPtr(b []byte) *C.uint8_t {
	if len(b) == 0 {
		return nil
	}
	return (*C.uint8_t)(unsafe.Pointer(&b[0]))
}

func (a *cgoAPI) init(b *initBuf) int32 {
	b.cfg.size = uint32(unsafe.Sizeof(b.cfg))
	if len(b.envOverrides) > 0 {
		cenv := C.CBytes(b.envOverrides)
		defer C.free(cenv)
		b.cfg.envOverrides = uintptr(cenv)
		b.cfg.envOverridesLen = uintptr(len(b.envOverrides))
	} else {
		b.cfg.envOverrides = 0
		b.cfg.envOverridesLen = 0
	}
	return int32(C.bl_init(a.sym[symInit], unsafe.Pointer(&b.cfg), bytesPtr(b.err), C.size_t(len(b.err)), (*C.size_t)(unsafe.Pointer(&b.errLen))))
}

func (a *cgoAPI) describe(b *initBuf) uintptr {
	return uintptr(C.bl_describe(a.sym[symDescribe], bytesPtr(b.out), C.size_t(len(b.out))))
}

func (a *cgoAPI) stats(b *initBuf) uintptr {
	return uintptr(C.bl_describe(a.sym[symStats], bytesPtr(b.out), C.size_t(len(b.out))))
}

func (a *cgoAPI) call(kind uint32, target uint64, b *callBuf, timeoutMs uint64) uint64 {
	return uint64(C.bl_call(a.sym[symCall], C.uint32_t(kind), C.uint64_t(target), bytesPtr(b.args.B), C.size_t(len(b.args.B)), C.uint64_t(timeoutMs)))
}

func (a *cgoAPI) callSync(kind uint32, target uint64, b *callBuf, timeoutMs uint64) int32 {
	return int32(C.bl_call_sync(a.sym[symCallSync], C.uint32_t(kind), C.uint64_t(target), bytesPtr(b.args.B), C.size_t(len(b.args.B)), C.uint64_t(timeoutMs),
		bytesPtr(b.out), C.size_t(len(b.out)), unsafe.Pointer(&b.res)))
}

func (a *cgoAPI) take(id uint64, b *callBuf) int32 {
	return int32(C.bl_take(a.sym[symTake], C.uint64_t(id), bytesPtr(b.out), C.size_t(len(b.out))))
}

func (a *cgoAPI) replySync(reply uint64, status uint32, b *callBuf) int32 {
	return int32(C.bl_reply_sync(a.sym[symReplySync], C.uint64_t(reply), C.uint32_t(status), bytesPtr(b.reply.B), C.size_t(len(b.reply.B)),
		bytesPtr(b.out), C.size_t(len(b.out)), unsafe.Pointer(&b.res)))
}

func (a *cgoAPI) hostReply(reply uint64, status uint32, b *replyBuf) int32 {
	return int32(C.bl_host_reply(a.sym[symHostReply], C.uint64_t(reply), C.uint32_t(status), bytesPtr(b.w.B), C.size_t(len(b.w.B))))
}

func (a *cgoAPI) release(handle uint64) int32 {
	return int32(C.bl_release(a.sym[symRelease], C.uint64_t(handle)))
}

func (a *cgoAPI) cancel(call uint64) int32 {
	return int32(C.bl_cancel(a.sym[symCancel], C.uint64_t(call)))
}

func (a *cgoAPI) wakeFD() int32 {
	return int32(C.bl_wake_fd(a.sym[symWakeFD]))
}

func (a *cgoAPI) nextEvent(b *eventBuf) int32 {
	return int32(C.bl_next_event(a.sym[symNextEvent], unsafe.Pointer(&b.ev), bytesPtr(b.out), C.size_t(len(b.out))))
}

func (a *cgoAPI) instantiate(fn uint64, typeArgs []byte, derived *uint64, out []byte, outLen *uintptr) (int32, bool) {
	if a.inst == nil {
		return 0, false
	}
	// Copies in C memory: cgo forbids passing Go pointers to Go memory
	// that holds Go pointers, and these are small and rare.
	args := C.CBytes(typeArgs)
	defer C.free(args)
	var cout unsafe.Pointer
	if len(out) > 0 {
		cout = C.malloc(C.size_t(len(out)))
		defer C.free(cout)
	}
	var d C.uint64_t
	var l C.size_t
	rc := int32(C.bl_instantiate(a.inst, C.uint64_t(fn), (*C.uint8_t)(args), C.size_t(len(typeArgs)), &d, (*C.uint8_t)(cout), C.size_t(len(out)), &l))
	*derived = uint64(d)
	*outLen = uintptr(l)
	if cout != nil {
		n := int(l)
		if n > len(out) {
			n = len(out)
		}
		copy(out, unsafe.Slice((*byte)(cout), n))
	}
	return rc, true
}

func (a *cgoAPI) sysopComplete(opID uint32, status uint32, data []byte) int32 {
	if a.sysopComp == nil {
		return rcOK
	}
	if len(data) == 0 {
		return int32(C.bl_sysop_complete(a.sysopComp, C.uint32_t(opID), C.uint32_t(status), nil, 0))
	}
	cdata := C.CBytes(data)
	defer C.free(cdata)
	return int32(C.bl_sysop_complete(a.sysopComp, C.uint32_t(opID), C.uint32_t(status), (*C.uint8_t)(cdata), C.size_t(len(data))))
}
