package baml_go

import "errors"

// Function is the identity of a BAML function value returned to Go, which
// sends the value back as itself. ReturnedFunction pairs it with a typed Call.
type Function struct {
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

// ErrFunctionInValue is the error of a function value inside another value
// sent or read through BAMLInput and BAMLDecode. Generated functions pass and
// return such values themselves.
var ErrFunctionInValue = errors.New("a function value inside another value cannot cross through BAMLInput or BAMLDecode")

// ReturnedFunction preserves the owning callable identity alongside its typed Call surface.
type ReturnedFunction[Call any] struct {
	Call     Call
	function Function
}

func NewReturnedFunction[Call any](function Function, call Call) ReturnedFunction[Call] {
	return ReturnedFunction[Call]{call, function}
}
func (function ReturnedFunction[Call]) BAMLFunction() Function { return function.function }

// ReturnedFunctionInput encodes a class's function-typed field for
// BAMLInput, which cannot carry one: the input is ErrFunctionInValue.
func ReturnedFunctionInput[Call any](ReturnedFunction[Call]) Input {
	return Input{err: ErrFunctionInValue}
}

// OptionalReturnedFunctionInput is ReturnedFunctionInput for an optional
// field: nil is null.
func OptionalReturnedFunctionInput[Call any](function *ReturnedFunction[Call]) Input {
	if function == nil {
		return NullInput(Null{})
	}
	return ReturnedFunctionInput(*function)
}
