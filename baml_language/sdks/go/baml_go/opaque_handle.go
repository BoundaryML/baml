package baml_go

import (
	"fmt"
	"runtime"

	"github.com/boundaryml/baml-go/internal/cffi"
)

type OpaqueHandle struct {
	handle *opaqueHandle
}

type opaqueHandle struct {
	key uint64
}

var cloneOutboundHandle = nativeHandleClone

func finalizeOpaqueHandle(handle *opaqueHandle) {
	if handle != nil && handle.key != 0 {
		releaseOutboundHandle(handle.key)
		handle.key = 0
	}
}

func OpaqueHandleInput(value OpaqueHandle) Input {
	if value.handle == nil || value.handle.key == 0 {
		return InvalidInput("uninitialized BAML opaque handle")
	}
	handle := value.handle
	return Input{deferred: &inputEncoder{encode: func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		cloned, err := cloneForInput(transaction, handle.key, "opaque")
		runtime.KeepAlive(handle)
		if err != nil {
			return nil, err
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_Handle{Handle: &cffi.BamlHandle{
			Key: cloned, HandleType: cffi.BamlHandleType_ADT_RUNTIME_VALUE,
		}}}, nil
	}}}
}

func (value OpaqueHandle) Equal(other OpaqueHandle) bool {
	if value.handle == nil || other.handle == nil {
		return value.handle == other.handle
	}
	return value.handle.key == other.handle.key
}

func (value OpaqueHandle) BAMLInput() Input { return OpaqueHandleInput(value) }

func (value Value) OpaqueHandle(className string) (OpaqueHandle, error) {
	return value.runtimeValue(className, func(handle *cffi.BamlOutboundHandle) error {
		if name := handle.GetTy().GetClassTy().GetName(); name != className {
			return fmt.Errorf("expected BAML %s handle, got one of class %q", className, name)
		}
		return nil
	})
}

func (value Value) RuntimeValue() (OpaqueHandle, error) {
	return value.runtimeValue("runtime value", func(*cffi.BamlOutboundHandle) error { return nil })
}

func (value Value) runtimeValue(what string, check func(*cffi.BamlOutboundHandle) error) (OpaqueHandle, error) {
	unwrapped, err := value.unwrapUnionVariants()
	if err != nil {
		return OpaqueHandle{}, err
	}
	value = unwrapped
	if value.value == nil {
		return OpaqueHandle{}, fmt.Errorf("BAML value is uninitialized")
	}
	encoded, ok := value.value.Value.(*cffi.BamlOutboundValue_HandleValue)
	if !ok || encoded.HandleValue == nil {
		return OpaqueHandle{}, fmt.Errorf("expected BAML %s handle, got %T", what, value.value.Value)
	}
	handle := encoded.HandleValue
	if handle.HandleType != cffi.BamlHandleType_ADT_RUNTIME_VALUE {
		return OpaqueHandle{}, fmt.Errorf("BAML returned handle type %d for %s, expected %d", handle.HandleType, what, cffi.BamlHandleType_ADT_RUNTIME_VALUE)
	}
	if err := check(handle); err != nil {
		return OpaqueHandle{}, err
	}
	if handle.Key == 0 {
		return OpaqueHandle{}, fmt.Errorf("BAML returned a zero %s handle", what)
	}
	cloned, err := cloneOutboundHandle(handle.Key)
	if err != nil {
		return OpaqueHandle{}, fmt.Errorf("clone BAML %s handle: %w", what, err)
	}
	if cloned == 0 {
		return OpaqueHandle{}, fmt.Errorf("clone BAML %s handle: runtime returned a zero handle", what)
	}
	owned := &opaqueHandle{key: cloned}
	runtime.SetFinalizer(owned, finalizeOpaqueHandle)
	runtime.KeepAlive(value.owner)
	return OpaqueHandle{handle: owned}, nil
}
