//go:build !bamllib_cgo && (darwin || linux) && (amd64 || arm64)

package bamllib

import (
	"runtime"
	"unsafe"

	"github.com/ebitengine/purego"
)

// CallPath names the implementation that calls C, for tests and benchmarks.
const CallPath = "purego"

// puregoAPI calls the library's C functions with purego.SyscallN. Each call
// fills the argument array of the heap buffer it was given and passes it as
// the variadic slice, so SyscallN allocates nothing. The addresses in that
// array are plain integers to the garbage collector, which is why they must
// point into heap buffers that the caller keeps alive (runtime.KeepAlive)
// until the call returns.
type puregoAPI struct {
	sym       [symCount]uintptr
	inst      uintptr // baml_lib_instantiate, 0 in a library without it
	sysopComp uintptr // baml_lib_sysop_complete, 0 in a library without it
}

func openAPI(path string) (capi, error) {
	// RTLD_LOCAL: every library built this way exports the same names.
	handle, err := purego.Dlopen(path, purego.RTLD_NOW|purego.RTLD_LOCAL)
	if err != nil {
		return nil, err
	}
	api := &puregoAPI{}
	for i, name := range symbolNames {
		addr, err := purego.Dlsym(handle, name)
		if err != nil {
			return nil, err
		}
		api.sym[i] = addr
	}
	if addr, err := purego.Dlsym(handle, symInstantiateName); err == nil {
		api.inst = addr
	}
	if addr, err := purego.Dlsym(handle, symSysopCompleteName); err == nil {
		api.sysopComp = addr
	}
	return api, nil
}

func (a *puregoAPI) init(b *initBuf) int32 {
	b.cfg.size = uint32(unsafe.Sizeof(b.cfg))
	b.cfg.envOverrides = ptr(b.envOverrides)
	b.cfg.envOverridesLen = uintptr(len(b.envOverrides))
	b.argv[0] = uintptr(unsafe.Pointer(&b.cfg))
	b.argv[1] = ptr(b.err)
	b.argv[2] = uintptr(len(b.err))
	b.argv[3] = uintptr(unsafe.Pointer(&b.errLen))
	r, _, _ := purego.SyscallN(a.sym[symInit], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) describe(b *initBuf) uintptr {
	b.argv[0] = ptr(b.out)
	b.argv[1] = uintptr(len(b.out))
	r, _, _ := purego.SyscallN(a.sym[symDescribe], b.argv[:2]...)
	runtime.KeepAlive(b)
	return r
}

func (a *puregoAPI) stats(b *initBuf) uintptr {
	b.argv[0] = ptr(b.out)
	b.argv[1] = uintptr(len(b.out))
	r, _, _ := purego.SyscallN(a.sym[symStats], b.argv[:2]...)
	runtime.KeepAlive(b)
	return r
}

func (a *puregoAPI) call(kind uint32, target uint64, b *callBuf, timeoutMs uint64) uint64 {
	b.argv[0] = uintptr(kind)
	b.argv[1] = uintptr(target)
	b.argv[2] = ptr(b.args.B)
	b.argv[3] = uintptr(len(b.args.B))
	b.argv[4] = uintptr(timeoutMs)
	r, _, _ := purego.SyscallN(a.sym[symCall], b.argv[:5]...)
	runtime.KeepAlive(b)
	return uint64(r)
}

func (a *puregoAPI) callSync(kind uint32, target uint64, b *callBuf, timeoutMs uint64) int32 {
	b.argv[0] = uintptr(kind)
	b.argv[1] = uintptr(target)
	b.argv[2] = ptr(b.args.B)
	b.argv[3] = uintptr(len(b.args.B))
	b.argv[4] = uintptr(timeoutMs)
	b.argv[5] = ptr(b.out)
	b.argv[6] = uintptr(len(b.out))
	b.argv[7] = uintptr(unsafe.Pointer(&b.res))
	r, _, _ := purego.SyscallN(a.sym[symCallSync], b.argv[:8]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) take(id uint64, b *callBuf) int32 {
	b.argv[0] = uintptr(id)
	b.argv[1] = ptr(b.out)
	b.argv[2] = uintptr(len(b.out))
	b.argv[3] = 0
	r, _, _ := purego.SyscallN(a.sym[symTake], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) replySync(reply uint64, status uint32, b *callBuf) int32 {
	b.argv[0] = uintptr(reply)
	b.argv[1] = uintptr(status)
	b.argv[2] = ptr(b.reply.B)
	b.argv[3] = uintptr(len(b.reply.B))
	b.argv[4] = ptr(b.out)
	b.argv[5] = uintptr(len(b.out))
	b.argv[6] = uintptr(unsafe.Pointer(&b.res))
	r, _, _ := purego.SyscallN(a.sym[symReplySync], b.argv[:7]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) hostReply(reply uint64, status uint32, b *replyBuf) int32 {
	b.argv[0] = uintptr(reply)
	b.argv[1] = uintptr(status)
	b.argv[2] = ptr(b.w.B)
	b.argv[3] = uintptr(len(b.w.B))
	r, _, _ := purego.SyscallN(a.sym[symHostReply], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) release(handle uint64) int32 {
	r, _, _ := purego.SyscallN(a.sym[symRelease], uintptr(handle))
	return int32(r)
}

func (a *puregoAPI) cancel(call uint64) int32 {
	r, _, _ := purego.SyscallN(a.sym[symCancel], uintptr(call))
	return int32(r)
}

func (a *puregoAPI) wakeFD() int32 {
	r, _, _ := purego.SyscallN(a.sym[symWakeFD])
	return int32(r)
}

func (a *puregoAPI) nextEvent(b *eventBuf) int32 {
	b.argv[0] = uintptr(unsafe.Pointer(&b.ev))
	b.argv[1] = ptr(b.out)
	b.argv[2] = uintptr(len(b.out))
	r, _, _ := purego.SyscallN(a.sym[symNextEvent], b.argv[:3]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) instantiate(fn uint64, typeArgs []byte, derived *uint64, out []byte, outLen *uintptr) (int32, bool) {
	if a.inst == 0 {
		return 0, false
	}
	r, _, _ := purego.SyscallN(a.inst, uintptr(fn), ptr(typeArgs), uintptr(len(typeArgs)),
		uintptr(unsafe.Pointer(derived)), ptr(out), uintptr(len(out)), uintptr(unsafe.Pointer(outLen)))
	runtime.KeepAlive(typeArgs)
	runtime.KeepAlive(out)
	runtime.KeepAlive(derived)
	runtime.KeepAlive(outLen)
	return int32(r), true
}

func (a *puregoAPI) sysopComplete(opID uint32, status uint32, data []byte) int32 {
	if a.sysopComp == 0 {
		return rcOK
	}
	r, _, _ := purego.SyscallN(a.sysopComp, uintptr(opID), uintptr(status), ptr(data), uintptr(len(data)))
	runtime.KeepAlive(data)
	return int32(r)
}
