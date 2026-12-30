package baml_go

import (
	"context"
	"errors"
	"fmt"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// Function is the identity of a BAML function value returned to Go, which
// sends the value back as itself. ReturnedFunction pairs it with a typed Call.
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

// CallPositional always fails: it called a closure of the embedded engine.
// The decoders generated for function-typed class fields name it; a function
// value the native library returned is called through ReturnedFunction.Call.
func (Function) CallPositional(
	context.Context,
	[]Input,
	map[string]Input,
	...CallOption,
) (Value, error) {
	return Value{}, errNoEngine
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
