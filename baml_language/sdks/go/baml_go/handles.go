package baml_go

import "errors"

// Input carries a native opaque handle or invocation control value.
type Input struct {
	native   any
	traceSet bool
	err      error
}

// InputMarshaler is implemented by generated opaque class wrappers so bamllib
// can extract the underlying native handle owner.
type InputMarshaler interface {
	BAMLInput() Input
}

// Value carries a decoded native opaque handle owner for generated opaque
// class wrappers.
type Value struct {
	native any
}

// HostValue is a `baml.host.Value`: a Go value BAML holds by reference and
// never looks into. Copies of a HostValue keep identity via cell pointer.
type HostValue struct {
	cell *hostValueCell
}

type hostValueCell struct {
	value any
}

// NewHostValue wraps value to pass to BAML.
func NewHostValue(value any) HostValue {
	return HostValue{cell: &hostValueCell{value: value}}
}

// Value returns the wrapped Go value.
func (value HostValue) Value() any {
	if value.cell == nil {
		return nil
	}
	return value.cell.value
}

// Equal reports whether value and other are the same host value.
func (value HostValue) Equal(other HostValue) bool {
	return value.cell == other.cell
}

// BAMLType reports the BAML type descriptor of `baml.host.Value`.
func (HostValue) BAMLType() BAMLType { return HostValueBAMLType() }

// HostValueBAMLType describes `baml.host.Value`.
func HostValueBAMLType() BAMLType { return ClassBAMLType("baml.host.Value") }

// OpaqueHandle retains a reference to a runtime-owned BAML object (such as a
// CancelToken, TcpStream, File, or Regex) returned by the native library.
type OpaqueHandle struct {
	handle *opaqueHandle
}

type opaqueHandle struct {
	native any
}

// OpaqueHandleInput wraps an OpaqueHandle as an Input carrying its native owner.
func OpaqueHandleInput(value OpaqueHandle) Input {
	if value.handle != nil && value.handle.native != nil {
		return Input{native: value.handle.native}
	}
	return Input{err: errors.New("uninitialized BAML opaque handle")}
}

// Equal reports whether value and other reference the same BAML object.
func (value OpaqueHandle) Equal(other OpaqueHandle) bool {
	if value.handle == nil || other.handle == nil {
		return value.handle == other.handle
	}
	if same, ok := value.handle.native.(interface{ SameReference(any) bool }); ok {
		return same.SameReference(other.handle.native)
	}
	return value.handle.native == other.handle.native
}

// Key returns a comparable map key matching Equal.
func (value OpaqueHandle) Key() any {
	if value.handle == nil {
		return nil
	}
	if keyed, ok := value.handle.native.(interface{ ReferenceKey() any }); ok {
		return keyed.ReferenceKey()
	}
	return value.handle.native
}

// BAMLInput returns the Input representation of this handle.
func (value OpaqueHandle) BAMLInput() Input { return OpaqueHandleInput(value) }

// NativeOpaqueValue wraps a native handle owner in a Value for generated
// opaque wrapper BAMLDecode methods.
func NativeOpaqueValue(owner any) Value { return Value{native: owner} }

// NativeOpaqueInputOwner extracts the native handle owner carried by an Input.
func NativeOpaqueInputOwner(input Input) (any, bool) {
	return input.native, input.native != nil
}

// OpaqueHandle decodes a native handle owner from a Value.
func (value Value) OpaqueHandle(_ string) (OpaqueHandle, error) {
	if value.native != nil {
		return OpaqueHandle{handle: &opaqueHandle{native: value.native}}, nil
	}
	return OpaqueHandle{}, errors.New("BAML value is uninitialized")
}

// Function is an owned BAML closure returned by the native library.
type Function struct {
	native any
}

// NativeFunction wraps a native library function handle.
func NativeFunction(handle any) Function { return Function{native: handle} }

// NativeFunctionOwner extracts the native library handle from a Function.
func NativeFunctionOwner(function Function) (any, bool) {
	return function.native, function.native != nil
}

// ReturnedFunction pairs a typed Go Call signature with the underlying BAML
// function handle so returned closures can be both called and passed back.
type ReturnedFunction[Call any] struct {
	Call     Call
	function Function
}

// NewReturnedFunction constructs a ReturnedFunction.
func NewReturnedFunction[Call any](function Function, call Call) ReturnedFunction[Call] {
	return ReturnedFunction[Call]{Call: call, function: function}
}

// BAMLFunction returns the underlying native function handle.
func (function ReturnedFunction[Call]) BAMLFunction() Function { return function.function }
