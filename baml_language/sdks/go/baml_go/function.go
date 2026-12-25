package baml_go

import (
	"context"
	"errors"
	"fmt"
	"runtime"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// Function is an owned BAML closure returned to Go. It retains the captured
// BAML environment and may be invoked repeatedly.
type Function struct {
	key        uint64
	parameters []string
	owner      *resultOwner
	// native is the native library's handle of a function value it
	// returned (see NativeFunction), so the value goes back as itself.
	native any
}

// NativeFunction is a function value the native library returned, by its
// handle: sent back to the library, it goes as that handle.
func NativeFunction(handle any) Function { return Function{native: handle} }

// NativeFunctionOwner is the native library's handle of a function value
// it returned, if function is one.
func NativeFunctionOwner(function Function) (any, bool) {
	return function.native, function.native != nil
}

// Function decodes a returned FUNCTION_REF and transfers its result ownership
// into an invokable Go value.
func (value Value) Function() (Function, error) {
	if value.value == nil {
		return Function{}, errors.New("decode BAML function: empty value")
	}
	handle := value.value.GetHandleValue()
	if handle == nil || handle.GetHandleType() != cffi.BamlHandleType_FUNCTION_REF || handle.GetKey() == 0 {
		return Function{}, fmt.Errorf("decode BAML function: expected FUNCTION_REF, received %T", value.value.GetValue())
	}
	functionType := handle.GetTy().GetFunction()
	if functionType == nil {
		return Function{}, errors.New("decode BAML function: handle is missing its function type")
	}
	parameters := make([]string, len(functionType.GetParams()))
	for index, parameter := range functionType.GetParams() {
		if parameter == nil || parameter.GetName() == "" {
			return Function{}, fmt.Errorf("decode BAML function: parameter %d has no name", index)
		}
		parameters[index] = parameter.GetName()
	}
	return Function{key: handle.GetKey(), parameters: parameters, owner: value.owner}, nil
}

// ParameterNames returns the BAML parameter names in invocation order.
func (function Function) ParameterNames() []string {
	return append([]string(nil), function.parameters...)
}

// Call invokes the closure through the native handle table.
func (function Function) Call(ctx context.Context, args map[string]Input, options ...CallOption) (Value, error) {
	if function.key == 0 || function.owner == nil {
		return Value{}, errors.New("call BAML function: invalid or released function handle")
	}
	prepared := ApplyInvocationOptions(args, nil, options...)
	if prepared.options.err != nil {
		return Value{}, prepared.options.err
	}
	if len(prepared.options.typeArgs) != 0 {
		return Value{}, errors.New("specialized callable rejects type bindings")
	}
	value, err := callHandle(ctx, function.key, args, prepared.options.controls)
	runtime.KeepAlive(function.owner)
	return value, err
}

// CallPositional invokes the closure with required arguments in declaration
// order and supplied optional arguments by name.
func (function Function) CallPositional(
	ctx context.Context,
	required []Input,
	optional map[string]Input,
	options ...CallOption,
) (Value, error) {
	if len(required) > len(function.parameters) {
		return Value{}, fmt.Errorf(
			"call BAML function: received %d positional arguments for %d parameters",
			len(required),
			len(function.parameters),
		)
	}
	arguments := make(map[string]Input, len(required)+len(optional))
	for index, value := range required {
		arguments[function.parameters[index]] = value
	}
	for name, value := range optional {
		arguments[name] = value
	}
	return function.Call(ctx, arguments, options...)
}

// ReturnedFunction preserves the owning callable identity alongside its typed Call surface.
type ReturnedFunction[Call any] struct {
	Call     Call
	function Function
}

func NewReturnedFunction[Call any](function Function, call Call) ReturnedFunction[Call] {
	return ReturnedFunction[Call]{call, function}
}
func (function ReturnedFunction[Call]) BAMLFunction() Function { return function.function }

// ReturnedFunctionInput is the default back end's encoder of a class's
// function-typed field: it sends no function value inside another value
// (the native back end does).
func ReturnedFunctionInput[Call any](ReturnedFunction[Call]) Input {
	return Input{err: errors.New("a function value inside another value crosses with the native back end only")}
}

// OptionalReturnedFunctionInput is ReturnedFunctionInput for an optional
// field: nil is null.
func OptionalReturnedFunctionInput[Call any](function *ReturnedFunction[Call]) Input {
	if function == nil {
		return NullInput(Null{})
	}
	return ReturnedFunctionInput(*function)
}
