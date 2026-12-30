package baml_go

import (
	"fmt"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// Stream is an opaque ai.stream.Stream[T] capability. A partial and the settled
// value share the one type: a partial is T parsed from the text received so
// far.
type Stream[T any] struct {
	key   uint64
	owner *resultOwner
}

// DecodeStream is the generated-code decoder for a flat Stream projection.
// The value decoder it is given only fixes T.
func DecodeStream[T any](_ func(Value) (T, error)) func(Value) (Stream[T], error) {
	return func(value Value) (Stream[T], error) {
		unwrapped, err := value.unwrapUnionVariants()
		if err != nil {
			return Stream[T]{}, err
		}
		handle := unwrapped.value.GetHandleValue()
		if handle == nil || handle.GetKey() == 0 || handle.GetHandleType() != cffi.BamlHandleType_ADT_TAGGED_HEAP_HANDLE {
			return Stream[T]{}, fmt.Errorf("expected BAML Stream handle, got %T", unwrapped.value.GetValue())
		}
		return Stream[T]{
			key:   handle.GetKey(),
			owner: unwrapped.owner,
		}, nil
	}
}

func (stream Stream[T]) BAMLInput() Input {
	if stream.key == 0 || stream.owner == nil {
		return InvalidInput("uninitialized BAML Stream")
	}
	return liveHandleInput(stream.key, cffi.BamlHandleType_ADT_TAGGED_HEAP_HANDLE, stream.owner)
}
