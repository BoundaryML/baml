package baml_go

import (
	"errors"
	"fmt"
	"reflect"
	"strings"
)

// BamlError represents a BAML thrown error or panic returned from the native
// shared library.
type BamlError struct {
	Kind      string
	ClassName string
	Message   string
	Trace     []string
	Value     any
	native    *nativePayload
}

func (failure *BamlError) Error() string {
	var rendered strings.Builder
	fmt.Fprintf(&rendered, "BAML %s: %s", failure.Kind, failure.ClassName)
	if failure.Message != "" {
		fmt.Fprintf(&rendered, ": %s", failure.Message)
	}
	for _, line := range failure.Trace {
		rendered.WriteString("\n    ")
		rendered.WriteString(line)
	}
	return rendered.String()
}

// SetTrace attaches rendered BAML stack-trace lines to a native BamlError.
func (failure *BamlError) SetTrace(trace []string) {
	failure.Trace = append([]string(nil), trace...)
}

type bamlErrorCarrier interface {
	error
	bamlError() *BamlError
}

func (failure *BamlError) bamlError() *BamlError { return failure }

// nativePayload is a thrown BAML value as the native library sent it
// (self-describing bytes) and the host values it carries.
type nativePayload struct {
	bytes []byte
	held  any
}

// NewNativeBamlError constructs a BamlError for a thrown or panicking BAML
// value, retaining its raw payload bytes so a callback that returns the error
// throws the same value back into BAML.
func NewNativeBamlError(kind, className, message string, value any, payload []byte, held any) error {
	failure := &BamlError{Kind: kind, ClassName: className, Message: message, Value: value}
	if payload != nil {
		failure.native = &nativePayload{bytes: payload, held: held}
	}
	return failure
}

// NativeErrorPayload reports the bytes, host values, and kind ("error" or
// "panic") of a BamlError returned by the native library.
func NativeErrorPayload(err error) ([]byte, any, string, bool) {
	carrier, ok := err.(bamlErrorCarrier)
	if !ok {
		return nil, nil, "", false
	}
	failure := carrier.bamlError()
	if failure == nil || failure.native == nil {
		return nil, nil, "", false
	}
	return failure.native.bytes, failure.native.held, failure.Kind, true
}

// ThrownValue is a BAML value a host callback throws. Return Throw(value) as
// the callback's error so BAML's typed catch arms match it.
type ThrownValue[T any] struct {
	Value T
}

func (thrown *ThrownValue[T]) Error() string {
	return fmt.Sprintf("BAML value thrown by a host callable: %v", thrown.Value)
}

func (thrown *ThrownValue[T]) thrownGoType() reflect.Type {
	return reflect.TypeFor[T]()
}

// Throw wraps value as a BAML value thrown by a host callback.
func Throw[T any](value T) error {
	return &ThrownValue[T]{Value: value}
}

type thrownByCallback interface {
	error
	thrownGoType() reflect.Type
}

// NativeThrownType reports the Go type of the value wrapped by Throw.
func NativeThrownType(err error) (string, bool) {
	thrown, ok := err.(thrownByCallback)
	if !ok {
		return "", false
	}
	return thrown.thrownGoType().String(), true
}

// ErrOptionNotNative is returned for a call option the native back end cannot honour.
var ErrOptionNotNative = errors.New("this call option is not supported by the native BAML back end")

// NativeArgumentTypeError reports an optional argument whose Go type does not
// match the parameter's expected type.
func NativeArgumentTypeError(function, param string, value any) error {
	message := fmt.Sprintf("argument %q of %s: a Go %T does not have the parameter's type", param, function, value)
	return &BamlError{
		Kind: "error", ClassName: "baml.errors.TypeMismatch",
		Message: message, Value: map[string]any{"message": message},
	}
}

// NativeUnavailable is the error of a method the native back end cannot call.
func NativeUnavailable(method, reason string) error {
	return fmt.Errorf("%s is not available natively: %s", method, reason)
}

// NativeOnly is the error of a method available only on the native back end.
func NativeOnly(method string) error {
	return fmt.Errorf("%s: the methods of an interface implementation can be called with the native back end only", method)
}
