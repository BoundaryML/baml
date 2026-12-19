package baml_go

import (
	"context"
	"fmt"
	"runtime"

	"github.com/boundaryml/baml-go/internal/cffi"
)

type FunctionSpec[TOut any] struct {
	key       uint64
	owner     *resultOwner
	decodeOut func(Value) (TOut, error)
}

type EventCallback func(context.Context, Value)

func EventCallbackInput(callback EventCallback) Input {
	if callback == nil {
		return NullInput(Null{})
	}
	eventCallbackType := FunctionBAMLType(
		[]FunctionParamBAMLType{{Type: UnknownBAMLType()}},
		PrimitiveBAMLType(NullType),
		UnknownBAMLType(),
	)
	return HostCallable(func(arguments HostCallArguments) (Input, error) {
		if arguments.RequiredCount() != 1 {
			return InvalidInput("invalid stream event callback arity"), HostCallableArityError(1, arguments.RequiredCount())
		}
		if arguments.OptionalCount() != 0 {
			return InvalidInput("unexpected stream event callback argument"), HostCallableOptionalCountError(0, arguments.OptionalCount())
		}
		callback(arguments.Context(), arguments.Required(0))
		return NullInput(Null{}), nil
	}, eventCallbackType)
}

func DecodeFunctionSpec[TOut any](
	decodeOut func(Value) (TOut, error),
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
			key:       handle.GetKey(),
			owner:     unwrapped.owner,
			decodeOut: decodeOut,
		}, nil
	}
}

func (spec FunctionSpec[TOut]) BAMLInput() Input {
	if spec.key == 0 || spec.owner == nil {
		return InvalidInput("uninitialized BAML FunctionSpec")
	}
	return liveHandleInput(spec.key, cffi.BamlHandleType_ADT_FUNCTION_SPEC, spec.owner)
}

func (spec FunctionSpec[TOut]) Call(ctx context.Context, options ...CallOption) (TOut, error) {
	arguments := map[string]Input{"self": spec.BAMLInput()}
	prepared := ApplyInvocationOptions(arguments, nil, options...)
	value, err := CallWithPreparedOptions(ctx, "ai.FunctionSpec.call", arguments, prepared)
	if err != nil {
		var zero TOut
		return zero, err
	}
	return spec.decodeOut(value)
}

func (spec FunctionSpec[TOut]) Parse(ctx context.Context, json string, options ...CallOption) (TOut, error) {
	value, err := Call(ctx, "ai.FunctionSpec.parse", map[string]Input{
		"self": spec.BAMLInput(),
		"json": String(json),
	}, options...)
	if err != nil {
		var zero TOut
		return zero, err
	}
	return spec.decodeOut(value)
}

func (spec FunctionSpec[TOut]) Prompt(ctx context.Context, options ...CallOption) (Prompt, error) {
	value, err := Call(ctx, "ai.FunctionSpec.prompt", map[string]Input{"self": spec.BAMLInput()}, options...)
	if err != nil {
		return Prompt{}, err
	}
	return value.Prompt()
}

func (spec FunctionSpec[TOut]) BuildRequest(ctx context.Context, options ...CallOption) (Value, error) {
	arguments := map[string]Input{"self": spec.BAMLInput()}
	return CallWithPreparedOptions(ctx, "ai.FunctionSpec.build_request", arguments, ApplyInvocationOptions(arguments, nil, options...))
}

func (spec FunctionSpec[TOut]) Name(ctx context.Context, options ...CallOption) (string, error) {
	value, err := Call(ctx, "ai.FunctionSpec.name", map[string]Input{"self": spec.BAMLInput()}, options...)
	if err != nil {
		return "", err
	}
	return value.String()
}

func (spec FunctionSpec[TOut]) Arguments(ctx context.Context, options ...CallOption) (map[string]any, error) {
	value, err := Call(ctx, "ai.FunctionSpec.arguments", map[string]Input{"self": spec.BAMLInput()}, options...)
	if err != nil {
		return nil, err
	}
	decoded, err := decodeDynamicValue(value, "ai.FunctionSpec.arguments", 0)
	if err != nil {
		return nil, err
	}
	arguments, ok := decoded.(map[string]any)
	if !ok {
		return nil, fmt.Errorf("ai.FunctionSpec.arguments returned Go type %T", decoded)
	}
	return arguments, nil
}

func (spec FunctionSpec[TOut]) OutputType(ctx context.Context, options ...CallOption) (BAMLType, error) {
	value, err := Call(ctx, "ai.FunctionSpec.output_type", map[string]Input{"self": spec.BAMLInput()}, options...)
	if err != nil {
		return BAMLType{}, err
	}
	return value.Type()
}

func (spec FunctionSpec[TOut]) Tools(ctx context.Context, options ...CallOption) (Value, error) {
	return Call(ctx, "ai.FunctionSpec.tools", map[string]Input{"self": spec.BAMLInput()}, options...)
}

func (spec FunctionSpec[TOut]) RequestedModel(ctx context.Context, options ...CallOption) (string, error) {
	value, err := Call(ctx, "ai.FunctionSpec.requested_model", map[string]Input{"self": spec.BAMLInput()}, options...)
	if err != nil {
		return "", err
	}
	return value.String()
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
