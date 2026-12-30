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
	b3        [b3Count]uintptr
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
	for i, name := range bridge3SymbolNames {
		if addr, err := purego.Dlsym(handle, name); err == nil {
			api.b3[i] = addr
		}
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

func (a *puregoAPI) interfaceDigest(b *opBuf) uintptr {
	if a.b3[b3InterfaceDigest] == 0 {
		return 0
	}
	b.argv[0] = ptr(b.out)
	b.argv[1] = uintptr(len(b.out))
	r, _, _ := purego.SyscallN(a.b3[b3InterfaceDigest], b.argv[:2]...)
	runtime.KeepAlive(b)
	return r
}

func (a *puregoAPI) takeBuf(id uint64, b *opBuf) int32 {
	b.argv[0] = uintptr(id)
	b.argv[1] = ptr(b.out)
	b.argv[2] = uintptr(len(b.out))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outLen))
	r, _, _ := purego.SyscallN(a.sym[symTake], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) lastError(b *opBuf) uintptr {
	if a.b3[b3LastError] == 0 {
		return 0
	}
	b.argv[0] = ptr(b.out)
	b.argv[1] = uintptr(len(b.out))
	r, _, _ := purego.SyscallN(a.b3[b3LastError], b.argv[:2]...)
	runtime.KeepAlive(b)
	return r
}

func (a *puregoAPI) alloc(typeID uint32, b *opBuf) int32 {
	if a.b3[b3Alloc] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(typeID)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[b3Alloc], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) allocTyped(b *opBuf) int32 {
	if a.b3[b3AllocTyped] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = ptr(b.inA)
	b.argv[1] = uintptr(len(b.inA))
	b.argv[2] = ptr(b.inB)
	b.argv[3] = uintptr(len(b.inB))
	b.argv[4] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[b3AllocTyped], b.argv[:5]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) callOut5(sym int, handle uint64, b *opBuf) int32 {
	if a.b3[sym] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = ptr(b.out)
	b.argv[2] = uintptr(len(b.out))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[4] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[sym], b.argv[:5]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) callOut6(sym int, handle, index uint64, b *opBuf) int32 {
	if a.b3[sym] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(index)
	b.argv[2] = ptr(b.out)
	b.argv[3] = uintptr(len(b.out))
	b.argv[4] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[5] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[sym], b.argv[:6]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) callU64Out(sym int, handle uint64, b *opBuf) int32 {
	if a.b3[sym] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[sym], b.argv[:2]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) callU8Out(sym int, handle uint64, b *opBuf) int32 {
	if a.b3[sym] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(unsafe.Pointer(&b.outU8))
	r, _, _ := purego.SyscallN(a.b3[sym], b.argv[:2]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) instanceFields(handle uint64, expectedTypeID uint32, b *opBuf) int32 {
	if a.b3[b3InstanceFields] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(expectedTypeID)
	b.argv[2] = ptr(b.out)
	b.argv[3] = uintptr(len(b.out))
	b.argv[4] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[5] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[b3InstanceFields], b.argv[:6]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) fieldGet(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
	if a.b3[b3FieldGet] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(expectedTypeID)
	b.argv[2] = uintptr(fieldIdx)
	b.argv[3] = ptr(b.out)
	b.argv[4] = uintptr(len(b.out))
	b.argv[5] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[6] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[b3FieldGet], b.argv[:7]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) fieldSet(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
	if a.b3[b3FieldSet] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(expectedTypeID)
	b.argv[2] = uintptr(fieldIdx)
	b.argv[3] = ptr(b.inA)
	b.argv[4] = uintptr(len(b.inA))
	r, _, _ := purego.SyscallN(a.b3[b3FieldSet], b.argv[:5]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) listLen(handle uint64, b *opBuf) int32 { return a.callU64Out(b3ListLen, handle, b) }
func (a *puregoAPI) listGet(handle, index uint64, b *opBuf) int32 {
	return a.callOut6(b3ListGet, handle, index, b)
}

func (a *puregoAPI) listSet(handle, index uint64, b *opBuf) int32 {
	if a.b3[b3ListSet] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(index)
	b.argv[2] = ptr(b.inA)
	b.argv[3] = uintptr(len(b.inA))
	r, _, _ := purego.SyscallN(a.b3[b3ListSet], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) listInsert(handle, index uint64, b *opBuf) int32 {
	if a.b3[b3ListInsert] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(index)
	b.argv[2] = ptr(b.inA)
	b.argv[3] = uintptr(len(b.inA))
	r, _, _ := purego.SyscallN(a.b3[b3ListInsert], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) listPush(handle uint64, b *opBuf) int32 {
	if a.b3[b3ListPush] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	r, _, _ := purego.SyscallN(a.b3[b3ListPush], b.argv[:3]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) listPop(handle uint64, b *opBuf) int32 { return a.callOut5(b3ListPop, handle, b) }
func (a *puregoAPI) listRemove(handle, index uint64, b *opBuf) int32 {
	return a.callOut6(b3ListRemove, handle, index, b)
}

func (a *puregoAPI) listSlice(handle, start, end uint64, b *opBuf) int32 {
	if a.b3[b3ListSlice] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(start)
	b.argv[2] = uintptr(end)
	b.argv[3] = ptr(b.out)
	b.argv[4] = uintptr(len(b.out))
	b.argv[5] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[6] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[b3ListSlice], b.argv[:7]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) listClear(handle uint64) int32 {
	if a.b3[b3ListClear] == 0 {
		return rcErrInvalidOperation
	}
	r, _, _ := purego.SyscallN(a.b3[b3ListClear], uintptr(handle))
	return int32(r)
}

func (a *puregoAPI) mapLen(handle uint64, b *opBuf) int32 { return a.callU64Out(b3MapLen, handle, b) }

func (a *puregoAPI) mapHas(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapHas] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outU8))
	r, _, _ := purego.SyscallN(a.b3[b3MapHas], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) mapGet(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapGet] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outU8))
	b.argv[4] = ptr(b.out)
	b.argv[5] = uintptr(len(b.out))
	b.argv[6] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[7] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[b3MapGet], b.argv[:8]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) mapSet(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapSet] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	b.argv[3] = ptr(b.inB)
	b.argv[4] = uintptr(len(b.inB))
	r, _, _ := purego.SyscallN(a.b3[b3MapSet], b.argv[:5]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) mapDelete(handle uint64, b *opBuf) int32 {
	if a.b3[b3MapDelete] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outU8))
	b.argv[4] = ptr(b.out)
	b.argv[5] = uintptr(len(b.out))
	b.argv[6] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[7] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[b3MapDelete], b.argv[:8]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) mapKeys(handle uint64, b *opBuf) int32 { return a.callOut5(b3MapKeys, handle, b) }
func (a *puregoAPI) mapEntries(handle uint64, b *opBuf) int32 {
	return a.callOut5(b3MapEntries, handle, b)
}

func (a *puregoAPI) mapClear(handle uint64) int32 {
	if a.b3[b3MapClear] == 0 {
		return rcErrInvalidOperation
	}
	r, _, _ := purego.SyscallN(a.b3[b3MapClear], uintptr(handle))
	return int32(r)
}

func (a *puregoAPI) bytesAlloc(b *opBuf) int32 {
	if a.b3[b3BytesAlloc] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = ptr(b.inA)
	b.argv[1] = uintptr(len(b.inA))
	b.argv[2] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[b3BytesAlloc], b.argv[:3]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) bytesLen(handle uint64, b *opBuf) int32 {
	return a.callU64Out(b3BytesLen, handle, b)
}

func (a *puregoAPI) bytesReadAt(handle, offset uint64, b *opBuf) int32 {
	if a.b3[b3BytesReadAt] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(offset)
	b.argv[2] = ptr(b.out)
	b.argv[3] = uintptr(len(b.out))
	b.argv[4] = uintptr(unsafe.Pointer(&b.outLen))
	r, _, _ := purego.SyscallN(a.b3[b3BytesReadAt], b.argv[:5]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) bytesWriteAt(handle, offset uint64, b *opBuf) int32 {
	if a.b3[b3BytesWriteAt] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(offset)
	b.argv[2] = ptr(b.inA)
	b.argv[3] = uintptr(len(b.inA))
	r, _, _ := purego.SyscallN(a.b3[b3BytesWriteAt], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) stringAlloc(b *opBuf) int32 {
	if a.b3[b3StringAlloc] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = ptr(b.inA)
	b.argv[1] = uintptr(len(b.inA))
	b.argv[2] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[b3StringAlloc], b.argv[:3]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) stringLen(handle uint64, b *opBuf) int32 {
	return a.callU64Out(b3StringLen, handle, b)
}
func (a *puregoAPI) stringReadUTF8(handle uint64, b *opBuf) int32 {
	return a.callOut5(b3StringReadUTF8, handle, b)
}

func (a *puregoAPI) bigIntFromWords(negative uint8, b *opBuf) int32 {
	if a.b3[b3BigIntFromWords] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(negative)
	b.argv[1] = ptr(b.inA)
	b.argv[2] = uintptr(len(b.inA))
	b.argv[3] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[b3BigIntFromWords], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) bigIntToWords(handle uint64, b *opBuf) int32 {
	if a.b3[b3BigIntToWords] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(unsafe.Pointer(&b.outU8))
	b.argv[2] = ptr(b.out)
	b.argv[3] = uintptr(len(b.out))
	b.argv[4] = uintptr(unsafe.Pointer(&b.outLen))
	b.argv[5] = uintptr(unsafe.Pointer(&b.outTakeID))
	r, _, _ := purego.SyscallN(a.b3[b3BigIntToWords], b.argv[:6]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) tupleLen(handle uint64, b *opBuf) int32 {
	return a.callU64Out(b3TupleLen, handle, b)
}
func (a *puregoAPI) tupleGet(handle, index uint64, b *opBuf) int32 {
	return a.callOut6(b3TupleGet, handle, index, b)
}
func (a *puregoAPI) tupleElements(handle uint64, b *opBuf) int32 {
	return a.callOut5(b3TupleElements, handle, b)
}

func (a *puregoAPI) handleRetain(handle uint64) int32 {
	if a.b3[b3HandleRetain] == 0 {
		return rcErrInvalidOperation
	}
	r, _, _ := purego.SyscallN(a.b3[b3HandleRetain], uintptr(handle))
	return int32(r)
}

func (a *puregoAPI) handleKind(handle uint64, b *opBuf) int32 {
	return a.callU8Out(b3HandleKind, handle, b)
}

func (a *puregoAPI) handleTypeID(handle uint64, b *opBuf) int32 {
	if a.b3[b3HandleTypeID] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(unsafe.Pointer(&b.outU32))
	r, _, _ := purego.SyscallN(a.b3[b3HandleTypeID], b.argv[:2]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) handleSame(aHandle, bHandle uint64, b *opBuf) int32 {
	if a.b3[b3HandleSame] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(aHandle)
	b.argv[1] = uintptr(bHandle)
	b.argv[2] = uintptr(unsafe.Pointer(&b.outU8))
	r, _, _ := purego.SyscallN(a.b3[b3HandleSame], b.argv[:3]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) handleDowngrade(handle uint64, b *opBuf) int32 {
	return a.callU64Out(b3HandleDowngrade, handle, b)
}

func (a *puregoAPI) handleUpgrade(weak uint64, b *opBuf) int32 {
	return a.callU64Out(b3HandleUpgrade, weak, b)
}

func (a *puregoAPI) handleWeakRelease(weak uint64) int32 {
	if a.b3[b3HandleWeakRelease] == 0 {
		return rcErrInvalidOperation
	}
	r, _, _ := purego.SyscallN(a.b3[b3HandleWeakRelease], uintptr(weak))
	return int32(r)
}

func (a *puregoAPI) repr(handle uint64, b *opBuf) int32 { return a.callOut5(b3Repr, handle, b) }

func (a *puregoAPI) futureAwait(handle uint64, flags uint32, timeoutMs uint64, b *opBuf) int32 {
	if a.b3[b3FutureAwait] == 0 {
		return rcErrInvalidOperation
	}
	b.argv[0] = uintptr(handle)
	b.argv[1] = uintptr(flags)
	b.argv[2] = uintptr(timeoutMs)
	b.argv[3] = uintptr(unsafe.Pointer(&b.outU64))
	r, _, _ := purego.SyscallN(a.b3[b3FutureAwait], b.argv[:4]...)
	runtime.KeepAlive(b)
	return int32(r)
}

func (a *puregoAPI) futureCancel(handle uint64, b *opBuf) int32 {
	return a.callU8Out(b3FutureCancel, handle, b)
}
