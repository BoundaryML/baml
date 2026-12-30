package baml_go

import (
	"fmt"
	"runtime"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// FunctionSpec is an opaque, bound ai.FunctionSpec capability. The type
// parameter retains the authored output type while the engine remains the sole
// owner of the recipe.
type FunctionSpec[TOut any] struct {
	key   uint64
	owner *resultOwner
}

// DecodeFunctionSpec is the generated-code decoder for a Spec operation. The
// output decoder it is given only fixes TOut.
func DecodeFunctionSpec[TOut any](
	_ func(Value) (TOut, error),
) func(Value) (FunctionSpec[TOut], error) {
	return func(value Value) (FunctionSpec[TOut], error) {
		unwrapped, err := value.unwrapUnionVariants()
		if err != nil {
			return FunctionSpec[TOut]{}, err
		}
		handle := unwrapped.value.GetHandleValue()
		if handle == nil || handle.GetKey() == 0 || handle.GetHandleType() != cffi.BamlHandleType_ADT_FUNCTION_SPEC {
			return FunctionSpec[TOut]{}, fmt.Errorf("expected BAML FunctionSpec handle, got %T", unwrapped.value.GetValue())
		}
		return FunctionSpec[TOut]{
			key:   handle.GetKey(),
			owner: unwrapped.owner,
		}, nil
	}
}

// BAMLInput allows a FunctionSpec to be passed back to its owning runtime.
func (spec FunctionSpec[TOut]) BAMLInput() Input {
	if spec.key == 0 || spec.owner == nil {
		return InvalidInput("uninitialized BAML FunctionSpec")
	}
	return liveHandleInput(spec.key, cffi.BamlHandleType_ADT_FUNCTION_SPEC, spec.owner)
}

func liveHandleInput(key uint64, handleType cffi.BamlHandleType, owner *resultOwner) Input {
	return Input{deferred: &inputEncoder{encode: func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		cloned, err := cloneForInput(transaction, key, "capability")
		runtime.KeepAlive(owner)
		if err != nil {
			return nil, err
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_Handle{Handle: &cffi.BamlHandle{
			Key: cloned, HandleType: handleType,
		}}}, nil
	}}}
}
