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
typedef int32_t (*alloc_fn)(uint32_t, const uint8_t *, size_t, uint64_t *);
typedef int32_t (*alloc_typed_fn)(const uint8_t *, size_t, const uint8_t *, size_t, uint64_t *);
typedef int32_t (*alloc_bytes_fn)(const uint8_t *, size_t, uint64_t *);
typedef int32_t (*instance_fields_fn)(uint64_t, uint32_t, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*out5_fn)(uint64_t, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*out6_fn)(uint64_t, uint64_t, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*field_get_fn)(uint64_t, uint32_t, uint32_t, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*field_set_fn)(uint64_t, uint32_t, uint32_t, const uint8_t *, size_t);
typedef int32_t (*u64_out_fn)(uint64_t, uint64_t *);
typedef int32_t (*u32_out_fn)(uint64_t, uint32_t *);
typedef int32_t (*u8_out_fn)(uint64_t, uint8_t *);
typedef int32_t (*u64_u64_in_fn)(uint64_t, uint64_t, const uint8_t *, size_t);
typedef int32_t (*u64_in_fn)(uint64_t, const uint8_t *, size_t);
typedef int32_t (*list_slice_fn)(uint64_t, uint64_t, uint64_t, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*map_has_fn)(uint64_t, const uint8_t *, size_t, uint8_t *);
typedef int32_t (*map_get_fn)(uint64_t, const uint8_t *, size_t, uint8_t *, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*map_set_fn)(uint64_t, const uint8_t *, size_t, const uint8_t *, size_t);
typedef int32_t (*bytes_read_at_fn)(uint64_t, uint64_t, uint8_t *, size_t, size_t *);
typedef int32_t (*bigint_from_fn)(uint8_t, const uint8_t *, size_t, uint64_t *);
typedef int32_t (*bigint_to_fn)(uint64_t, uint8_t *, uint8_t *, size_t, size_t *, uint64_t *);
typedef int32_t (*handle_same_fn)(uint64_t, uint64_t, uint8_t *);
typedef int32_t (*future_await_fn)(uint64_t, uint32_t, uint64_t, uint64_t *);

static int32_t bl_init(void *f, const void *c, uint8_t *e, size_t n, size_t *l) { return ((init_fn)f)(c, e, n, l); }
static size_t bl_describe(void *f, uint8_t *o, size_t n) { return ((describe_fn)f)(o, n); }
static uint64_t bl_call(void *f, uint32_t k, uint64_t t, const uint8_t *a, size_t n, uint64_t to) { return ((call_fn)f)(k, t, a, n, to); }
static int32_t bl_call_sync(void *f, uint32_t k, uint64_t t, const uint8_t *a, size_t n, uint64_t to, uint8_t *o, size_t c, void *r) { return ((call_sync_fn)f)(k, t, a, n, to, o, c, r); }
static int32_t bl_release(void *f, uint64_t h) { return ((release_fn)f)(h); }
static int32_t bl_host_reply(void *f, uint64_t id, uint32_t s, const uint8_t *b, size_t n) { return ((host_reply_fn)f)(id, s, b, n); }
static int32_t bl_reply_sync(void *f, uint64_t id, uint32_t s, const uint8_t *b, size_t n, uint8_t *o, size_t c, void *r) { return ((reply_sync_fn)f)(id, s, b, n, o, c, r); }
static int32_t bl_take(void *f, uint64_t id, uint8_t *o, size_t c) { return ((take_fn)f)(id, o, c, NULL); }
static int32_t bl_take_len(void *f, uint64_t id, uint8_t *o, size_t c, size_t *l) { return ((take_fn)f)(id, o, c, l); }
static int32_t bl_cancel(void *f, uint64_t id) { return ((cancel_fn)f)(id); }
static int32_t bl_wake_fd(void *f) { return ((wake_fd_fn)f)(); }
static int32_t bl_instantiate(void *f, uint64_t fn, const uint8_t *a, size_t n, uint64_t *d, uint8_t *o, size_t c, size_t *l) { return ((instantiate_fn)f)(fn, a, n, d, o, c, l); }
static int32_t bl_next_event(void *f, void *e, uint8_t *o, size_t c) { return ((next_event_fn)f)(e, o, c); }
static int32_t bl_sysop_complete(void *f, uint32_t op, uint32_t st, const uint8_t *d, size_t n) { return ((sysop_complete_fn)f)(op, st, d, n); }
static int32_t bl_alloc(void *f, uint32_t tid, const uint8_t *b, size_t n, uint64_t *out) { return ((alloc_fn)f)(tid, b, n, out); }
static int32_t bl_alloc_typed(void *f, const uint8_t *tj, size_t tjl, const uint8_t *b, size_t n, uint64_t *out) { return ((alloc_typed_fn)f)(tj, tjl, b, n, out); }
static int32_t bl_alloc_bytes(void *f, const uint8_t *d, size_t n, uint64_t *out) { return ((alloc_bytes_fn)f)(d, n, out); }
static int32_t bl_instance_fields(void *f, uint64_t h, uint32_t tid, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((instance_fields_fn)f)(h, tid, o, c, l, t); }
static int32_t bl_out5(void *f, uint64_t h, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((out5_fn)f)(h, o, c, l, t); }
static int32_t bl_out6(void *f, uint64_t h, uint64_t i, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((out6_fn)f)(h, i, o, c, l, t); }
static int32_t bl_field_get(void *f, uint64_t h, uint32_t tid, uint32_t idx, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((field_get_fn)f)(h, tid, idx, o, c, l, t); }
static int32_t bl_field_set(void *f, uint64_t h, uint32_t tid, uint32_t idx, const uint8_t *b, size_t n) { return ((field_set_fn)f)(h, tid, idx, b, n); }
static int32_t bl_u64_out(void *f, uint64_t h, uint64_t *o) { return ((u64_out_fn)f)(h, o); }
static int32_t bl_u32_out(void *f, uint64_t h, uint32_t *o) { return ((u32_out_fn)f)(h, o); }
static int32_t bl_u8_out(void *f, uint64_t h, uint8_t *o) { return ((u8_out_fn)f)(h, o); }
static int32_t bl_u64_u64_in(void *f, uint64_t h, uint64_t i, const uint8_t *b, size_t n) { return ((u64_u64_in_fn)f)(h, i, b, n); }
static int32_t bl_u64_in(void *f, uint64_t h, const uint8_t *b, size_t n) { return ((u64_in_fn)f)(h, b, n); }
static int32_t bl_list_slice(void *f, uint64_t h, uint64_t s, uint64_t e, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((list_slice_fn)f)(h, s, e, o, c, l, t); }
static int32_t bl_map_has(void *f, uint64_t h, const uint8_t *k, size_t kl, uint8_t *p) { return ((map_has_fn)f)(h, k, kl, p); }
static int32_t bl_map_get(void *f, uint64_t h, const uint8_t *k, size_t kl, uint8_t *p, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((map_get_fn)f)(h, k, kl, p, o, c, l, t); }
static int32_t bl_map_set(void *f, uint64_t h, const uint8_t *k, size_t kl, const uint8_t *v, size_t vl) { return ((map_set_fn)f)(h, k, kl, v, vl); }
static int32_t bl_bytes_read_at(void *f, uint64_t h, uint64_t off, uint8_t *o, size_t c, size_t *rd) { return ((bytes_read_at_fn)f)(h, off, o, c, rd); }
static int32_t bl_bigint_from(void *f, uint8_t neg, const uint8_t *m, size_t ml, uint64_t *out) { return ((bigint_from_fn)f)(neg, m, ml, out); }
static int32_t bl_bigint_to(void *f, uint64_t h, uint8_t *neg, uint8_t *o, size_t c, size_t *l, uint64_t *t) { return ((bigint_to_fn)f)(h, neg, o, c, l, t); }
static int32_t bl_handle_same(void *f, uint64_t a, uint64_t b, uint8_t *same) { return ((handle_same_fn)f)(a, b, same); }
static int32_t bl_future_await(void *f, uint64_t h, uint32_t flags, uint64_t to, uint64_t *call) { return ((future_await_fn)f)(h, flags, to, call); }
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
	b3        [b3Count]unsafe.Pointer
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
	for i, name := range bridge3SymbolNames {
		cname := C.CString(name)
		api.b3[i] = C.dlsym(handle, cname)
		C.free(unsafe.Pointer(cname))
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

func (a *cgoAPI) interfaceDigest(b *opBuf) uintptr {
	if a.b3[b3InterfaceDigest] == nil {
		return 0
	}
	return uintptr(C.bl_describe(a.b3[b3InterfaceDigest], bytesPtr(b.out), C.size_t(len(b.out))))
}

func (a *cgoAPI) takeBuf(id uint64, b *opBuf) int32 {
	var l C.size_t
	rc := int32(C.bl_take_len(a.sym[symTake], C.uint64_t(id), bytesPtr(b.out), C.size_t(len(b.out)), &l))
	b.outLen = uintptr(l)
	return rc
}

func (a *cgoAPI) lastError(b *opBuf) uintptr {
	if a.b3[b3LastError] == nil {
		return 0
	}
	return uintptr(C.bl_describe(a.b3[b3LastError], bytesPtr(b.out), C.size_t(len(b.out))))
}

func (a *cgoAPI) alloc(typeID uint32, b *opBuf) int32 {
	if a.b3[b3Alloc] == nil {
		return rcErrInvalidOperation
	}
	var out C.uint64_t
	rc := int32(C.bl_alloc(a.b3[b3Alloc], C.uint32_t(typeID), bytesPtr(b.inA), C.size_t(len(b.inA)), &out))
	b.outU64 = uint64(out)
	return rc
}

func (a *cgoAPI) allocTyped(b *opBuf) int32 {
	if a.b3[b3AllocTyped] == nil {
		return rcErrInvalidOperation
	}
	var out C.uint64_t
	rc := int32(C.bl_alloc_typed(a.b3[b3AllocTyped], bytesPtr(b.inA), C.size_t(len(b.inA)), bytesPtr(b.inB), C.size_t(len(b.inB)), &out))
	b.outU64 = uint64(out)
	return rc
}

func (a *cgoAPI) callOut5(sym int, handle uint64, b *opBuf) int32 {
	if a.b3[sym] == nil {
		return rcErrInvalidOperation
	}
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_out5(a.b3[sym], C.uint64_t(handle), bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) callOut6(sym int, handle, index uint64, b *opBuf) int32 {
	if a.b3[sym] == nil {
		return rcErrInvalidOperation
	}
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_out6(a.b3[sym], C.uint64_t(handle), C.uint64_t(index), bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) callU64Out(sym int, handle uint64, b *opBuf) int32 {
	if a.b3[sym] == nil {
		return rcErrInvalidOperation
	}
	var o C.uint64_t
	rc := int32(C.bl_u64_out(a.b3[sym], C.uint64_t(handle), &o))
	b.outU64 = uint64(o)
	return rc
}

func (a *cgoAPI) callU8Out(sym int, handle uint64, b *opBuf) int32 {
	if a.b3[sym] == nil {
		return rcErrInvalidOperation
	}
	var o C.uint8_t
	rc := int32(C.bl_u8_out(a.b3[sym], C.uint64_t(handle), &o))
	b.outU8 = uint8(o)
	return rc
}

func (a *cgoAPI) instanceFields(handle uint64, expectedTypeID uint32, b *opBuf) int32 {
	if a.b3[b3InstanceFields] == nil {
		return rcErrInvalidOperation
	}
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_instance_fields(a.b3[b3InstanceFields], C.uint64_t(handle), C.uint32_t(expectedTypeID), bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) fieldGet(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
	if a.b3[b3FieldGet] == nil {
		return rcErrInvalidOperation
	}
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_field_get(a.b3[b3FieldGet], C.uint64_t(handle), C.uint32_t(expectedTypeID), C.uint32_t(fieldIdx), bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) fieldSet(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
	if a.b3[b3FieldSet] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_field_set(a.b3[b3FieldSet], C.uint64_t(handle), C.uint32_t(expectedTypeID), C.uint32_t(fieldIdx), bytesPtr(b.inA), C.size_t(len(b.inA))))
}

func (a *cgoAPI) listLen(handle uint64, b *opBuf) int32 { return a.callU64Out(b3ListLen, handle, b) }
func (a *cgoAPI) listGet(handle, index uint64, b *opBuf) int32 {
	return a.callOut6(b3ListGet, handle, index, b)
}

func (a *cgoAPI) listSet(handle, index uint64, b *opBuf) int32 {
	if a.b3[b3ListSet] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_u64_u64_in(a.b3[b3ListSet], C.uint64_t(handle), C.uint64_t(index), bytesPtr(b.inA), C.size_t(len(b.inA))))
}

func (a *cgoAPI) listInsert(handle, index uint64, b *opBuf) int32 {
	if a.b3[b3ListInsert] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_u64_u64_in(a.b3[b3ListInsert], C.uint64_t(handle), C.uint64_t(index), bytesPtr(b.inA), C.size_t(len(b.inA))))
}

func (a *cgoAPI) listPush(handle uint64, b *opBuf) int32 {
	if a.b3[b3ListPush] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_u64_in(a.b3[b3ListPush], C.uint64_t(handle), bytesPtr(b.inA), C.size_t(len(b.inA))))
}

func (a *cgoAPI) listPop(handle uint64, b *opBuf) int32 { return a.callOut5(b3ListPop, handle, b) }
func (a *cgoAPI) listRemove(handle, index uint64, b *opBuf) int32 {
	return a.callOut6(b3ListRemove, handle, index, b)
}

func (a *cgoAPI) listSlice(handle, start, end uint64, b *opBuf) int32 {
	if a.b3[b3ListSlice] == nil {
		return rcErrInvalidOperation
	}
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_list_slice(a.b3[b3ListSlice], C.uint64_t(handle), C.uint64_t(start), C.uint64_t(end), bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) listClear(handle uint64) int32 {
	if a.b3[b3ListClear] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_release(a.b3[b3ListClear], C.uint64_t(handle)))
}

func (a *cgoAPI) mapLen(handle uint64, b *opBuf) int32 { return a.callU64Out(b3MapLen, handle, b) }

func (a *cgoAPI) mapHas(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapHas] == nil {
		return rcErrInvalidOperation
	}
	var p C.uint8_t
	rc := int32(C.bl_map_has(a.b3[b3MapHas], C.uint64_t(handle), bytesPtr(b.inA), C.size_t(len(b.inA)), &p))
	b.outU8 = uint8(p)
	return rc
}

func (a *cgoAPI) mapGet(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapGet] == nil {
		return rcErrInvalidOperation
	}
	var p C.uint8_t
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_map_get(a.b3[b3MapGet], C.uint64_t(handle), bytesPtr(b.inA), C.size_t(len(b.inA)), &p, bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outU8 = uint8(p)
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) mapSet(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapSet] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_map_set(a.b3[b3MapSet], C.uint64_t(handle), bytesPtr(b.inA), C.size_t(len(b.inA)), bytesPtr(b.inB), C.size_t(len(b.inB))))
}

func (a *cgoAPI) mapDelete(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapDelete] == nil {
		return rcErrInvalidOperation
	}
	var p C.uint8_t
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_map_get(a.b3[b3MapDelete], C.uint64_t(handle), bytesPtr(b.inA), C.size_t(len(b.inA)), &p, bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outU8 = uint8(p)
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) mapKeys(handle uint64, b *opBuf) int32 { return a.callOut5(b3MapKeys, handle, b) }
func (a *cgoAPI) mapEntries(handle uint64, b *opBuf) int32 {
	return a.callOut5(b3MapEntries, handle, b)
}

func (a *cgoAPI) mapClear(handle uint64) int32 {
	if a.b3[b3MapClear] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_release(a.b3[b3MapClear], C.uint64_t(handle)))
}

func (a *cgoAPI) bytesAlloc(b *opBuf) int32 {
	if a.b3[b3BytesAlloc] == nil {
		return rcErrInvalidOperation
	}
	var out C.uint64_t
	rc := int32(C.bl_alloc_bytes(a.b3[b3BytesAlloc], bytesPtr(b.inA), C.size_t(len(b.inA)), &out))
	b.outU64 = uint64(out)
	return rc
}

func (a *cgoAPI) bytesLen(handle uint64, b *opBuf) int32 { return a.callU64Out(b3BytesLen, handle, b) }

func (a *cgoAPI) bytesReadAt(handle, offset uint64, b *opBuf) int32 {
	if a.b3[b3BytesReadAt] == nil {
		return rcErrInvalidOperation
	}
	var rd C.size_t
	rc := int32(C.bl_bytes_read_at(a.b3[b3BytesReadAt], C.uint64_t(handle), C.uint64_t(offset), bytesPtr(b.out), C.size_t(len(b.out)), &rd))
	b.outLen = uintptr(rd)
	return rc
}

func (a *cgoAPI) bytesWriteAt(handle, offset uint64, b *opBuf) int32 {
	if a.b3[b3BytesWriteAt] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_u64_u64_in(a.b3[b3BytesWriteAt], C.uint64_t(handle), C.uint64_t(offset), bytesPtr(b.inA), C.size_t(len(b.inA))))
}

func (a *cgoAPI) stringAlloc(b *opBuf) int32 {
	if a.b3[b3StringAlloc] == nil {
		return rcErrInvalidOperation
	}
	var out C.uint64_t
	rc := int32(C.bl_alloc_bytes(a.b3[b3StringAlloc], bytesPtr(b.inA), C.size_t(len(b.inA)), &out))
	b.outU64 = uint64(out)
	return rc
}

func (a *cgoAPI) stringLen(handle uint64, b *opBuf) int32 {
	return a.callU64Out(b3StringLen, handle, b)
}
func (a *cgoAPI) stringReadUTF8(handle uint64, b *opBuf) int32 {
	return a.callOut5(b3StringReadUTF8, handle, b)
}

func (a *cgoAPI) bigIntFromWords(negative uint8, b *opBuf) int32 {
	if a.b3[b3BigIntFromWords] == nil {
		return rcErrInvalidOperation
	}
	var out C.uint64_t
	rc := int32(C.bl_bigint_from(a.b3[b3BigIntFromWords], C.uint8_t(negative), bytesPtr(b.inA), C.size_t(len(b.inA)), &out))
	b.outU64 = uint64(out)
	return rc
}

func (a *cgoAPI) bigIntToWords(handle uint64, b *opBuf) int32 {
	if a.b3[b3BigIntToWords] == nil {
		return rcErrInvalidOperation
	}
	var neg C.uint8_t
	var l C.size_t
	var tid C.uint64_t
	rc := int32(C.bl_bigint_to(a.b3[b3BigIntToWords], C.uint64_t(handle), &neg, bytesPtr(b.out), C.size_t(len(b.out)), &l, &tid))
	b.outU8 = uint8(neg)
	b.outLen = uintptr(l)
	b.outTakeID = uint64(tid)
	return rc
}

func (a *cgoAPI) tupleLen(handle uint64, b *opBuf) int32 { return a.callU64Out(b3TupleLen, handle, b) }
func (a *cgoAPI) tupleGet(handle, index uint64, b *opBuf) int32 {
	return a.callOut6(b3TupleGet, handle, index, b)
}
func (a *cgoAPI) tupleElements(handle uint64, b *opBuf) int32 {
	return a.callOut5(b3TupleElements, handle, b)
}

func (a *cgoAPI) handleRetain(handle uint64) int32 {
	if a.b3[b3HandleRetain] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_release(a.b3[b3HandleRetain], C.uint64_t(handle)))
}

func (a *cgoAPI) handleKind(handle uint64, b *opBuf) int32 {
	return a.callU8Out(b3HandleKind, handle, b)
}

func (a *cgoAPI) handleTypeID(handle uint64, b *opBuf) int32 {
	if a.b3[b3HandleTypeID] == nil {
		return rcErrInvalidOperation
	}
	var o C.uint32_t
	rc := int32(C.bl_u32_out(a.b3[b3HandleTypeID], C.uint64_t(handle), &o))
	b.outU32 = uint32(o)
	return rc
}

func (a *cgoAPI) handleSame(aHandle, bHandle uint64, b *opBuf) int32 {
	if a.b3[b3HandleSame] == nil {
		return rcErrInvalidOperation
	}
	var s C.uint8_t
	rc := int32(C.bl_handle_same(a.b3[b3HandleSame], C.uint64_t(aHandle), C.uint64_t(bHandle), &s))
	b.outU8 = uint8(s)
	return rc
}

func (a *cgoAPI) handleDowngrade(handle uint64, b *opBuf) int32 {
	return a.callU64Out(b3HandleDowngrade, handle, b)
}

func (a *cgoAPI) handleUpgrade(weak uint64, b *opBuf) int32 {
	return a.callU64Out(b3HandleUpgrade, weak, b)
}

func (a *cgoAPI) handleWeakRelease(weak uint64) int32 {
	if a.b3[b3HandleWeakRelease] == nil {
		return rcErrInvalidOperation
	}
	return int32(C.bl_release(a.b3[b3HandleWeakRelease], C.uint64_t(weak)))
}

func (a *cgoAPI) repr(handle uint64, b *opBuf) int32 { return a.callOut5(b3Repr, handle, b) }

func (a *cgoAPI) futureAwait(handle uint64, flags uint32, timeoutMs uint64, b *opBuf) int32 {
	if a.b3[b3FutureAwait] == nil {
		return rcErrInvalidOperation
	}
	var cid C.uint64_t
	rc := int32(C.bl_future_await(a.b3[b3FutureAwait], C.uint64_t(handle), C.uint32_t(flags), C.uint64_t(timeoutMs), &cid))
	b.outU64 = uint64(cid)
	return rc
}

func (a *cgoAPI) futureCancel(handle uint64, b *opBuf) int32 {
	return a.callU8Out(b3FutureCancel, handle, b)
}
