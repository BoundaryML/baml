package baml_go

import (
	"errors"
	"fmt"
	"github.com/boundaryml/baml-go/internal/cffi"
	"strings"
	"time"
)

// A package generated with `backend = "native"` keeps the call surface of
// the default back end, including `...CallOption` parameters and the
// `With<Function><Param>` setters of optional arguments. Its setters record
// the typed Go value with NativeArgument instead of an Input, and its
// function bodies read them back with NativeArguments. Options only the
// default back end understands (WithTypeArg, WithArgument,
// WithInvocationOptions with a trace or cancel token) are reported as
// errors rather than ignored; a WithInvocationOptions timeout becomes a
// deadline of the call.

// NativeArgument records the value of optional argument param of function
// (its BAML name, `user.f`) for a package generated with the native back
// end. The option belongs to that function: NativeArguments of another
// function reports it.
func NativeArgument(function, param string, value any) CallOption {
	return func(options *callOptions) {
		if options.native == nil {
			options.native = map[string]any{}
		}
		options.native[function+"\x00"+param] = value
	}
}

// ErrOptionNotNative is returned for a call option the native back end
// cannot honour.
var ErrOptionNotNative = errors.New("this call option is not supported by the native BAML back end")

// NativeArguments applies options for a call of function and returns the
// optional arguments they set, by parameter name, and the timeout of a
// WithInvocationOptions (zero when none). nil options are skipped, like the
// default back end does. An option of another function is a BAML
// InvalidArgument error; a trace or cancel token in the controls is not
// supported yet.
func NativeArguments(function string, options []CallOption) (map[string]any, time.Duration, error) {
	arguments, timeout, cancel, err := NativeCallOptions(function, options)
	if err == nil && len(cancel) > 0 {
		return nil, 0, ErrOptionNotNative
	}
	return arguments, timeout, err
}

// NativeCallOptions is NativeArguments with the call's cancel tokens: the
// owners of the native library handles of the WithOptions cancel token
// (nil when none), which the native runtime sends with the call.
func NativeCallOptions(function string, options []CallOption) (map[string]any, time.Duration, []any, error) {
	arguments, timeout, cancel, _, err := nativeCallOptions(function, options, false)
	return arguments, timeout, cancel, err
}

// NativeGenericCallOptions is NativeCallOptions for a generic function: it
// also returns the type arguments WithTypeArg states, by name (they take
// the place of the Go type arguments, as with the default back end).
func NativeGenericCallOptions(function string, options []CallOption) (map[string]any, time.Duration, []any, map[string]BAMLType, error) {
	return nativeCallOptions(function, options, true)
}

func nativeCallOptions(function string, options []CallOption, generic bool) (map[string]any, time.Duration, []any, map[string]BAMLType, error) {
	if len(options) == 0 {
		return nil, 0, nil, nil, nil
	}
	collected := callOptions{arguments: map[string]Input{}}
	for _, option := range options {
		if option != nil {
			option(&collected)
		}
	}
	if collected.err != nil {
		return nil, 0, nil, nil, collected.err
	}
	if len(collected.arguments) > 0 || (len(collected.typeArgs) > 0 && !generic) {
		return nil, 0, nil, nil, ErrOptionNotNative
	}
	var typeArgs map[string]BAMLType
	for _, arg := range collected.typeArgs {
		if typeArgs == nil {
			typeArgs = map[string]BAMLType{}
		}
		typeArgs[arg.Name] = arg.Type
	}
	timeout, cancel, err := nativeControls(&collected)
	if err != nil {
		return nil, 0, nil, nil, err
	}
	var arguments map[string]any
	for key, value := range collected.native {
		owner, param, _ := strings.Cut(key, "\x00")
		if owner != function {
			message := fmt.Sprintf("extra arguments: %s (an option of %s passed to %s)", param, owner, function)
			return nil, 0, nil, nil, &BamlError{
				Kind: "error", ClassName: "baml.errors.InvalidArgument",
				Message: message, Value: map[string]any{"message": message},
			}
		}
		if arguments == nil {
			arguments = map[string]any{}
		}
		arguments[param] = value
	}
	return arguments, timeout, cancel, typeArgs, nil
}

// NativeArgumentTypeError is the error for an optional argument whose value
// does not have the parameter's Go type (an option built for another
// function's parameter of the same name).
func NativeArgumentTypeError(function, param string, value any) error {
	message := fmt.Sprintf("argument %q of %s: a Go %T does not have the parameter's type", param, function, value)
	return &BamlError{
		Kind: "error", ClassName: "baml.errors.TypeMismatch",
		Message: message, Value: map[string]any{"message": message},
	}
}

func inputSet(value Input) bool {
	return value.value != nil || value.deferred != nil || value.err != nil
}

// nativePayload is a thrown BAML value as the native library sent it
// (self-describing bytes) and the host values it carries.
type nativePayload struct {
	bytes []byte
	held  any
}

// NewNativeBamlError is the error a package generated with the native back
// end returns for a thrown or panicking BAML value. It keeps the value's
// bytes, so a callback that returns the error (or panics with it) throws the
// same value on, as with the default back end.
func NewNativeBamlError(kind, className, message string, value any, payload []byte, held any) error {
	failure := &BamlError{Kind: kind, ClassName: className, Message: message, Value: value}
	if payload != nil {
		failure.native = &nativePayload{bytes: payload, held: held}
	}
	return failure
}

// NativeErrorPayload reports the bytes, host values and kind ("error" or
// "panic") of a BAML error the native back end returned (err itself, or an
// error type embedding BamlError, as the default back end tells them apart).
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

// NativeThrownType reports the Go type of the value of an error made by
// Throw (the native back end checks the declared type itself).
func NativeThrownType(err error) (string, bool) {
	thrown, ok := err.(thrownByCallback)
	if !ok {
		return "", false
	}
	return thrown.thrownGoType().String(), true
}

// NativeOpaqueValue is a Value holding the owner of a handle a native
// library issued, for the BAMLDecode method of a generated opaque wrapper
// (which keeps it as its OpaqueHandle).
func NativeOpaqueValue(owner any) Value { return Value{native: owner} }

// NativeOpaqueInputOwner reports the owner of a native handle that an
// opaque wrapper's BAMLInput carries.
func NativeOpaqueInputOwner(input Input) (any, bool) {
	return input.native, input.native != nil
}

// NativeUnavailable is the error of a method the native back end cannot
// call, with the reason.
func NativeUnavailable(method, reason string) error {
	return fmt.Errorf("%s is not available natively: %s", method, reason)
}

// NativeOnly is the error of a method of an interface implementation with
// the default back end: the VM names no method of an `implements` block,
// so only the native back end can call one.
func NativeOnly(method string) error {
	return fmt.Errorf("%s: the methods of an interface implementation can be called with the native back end only", method)
}

// NativeTypeProto is the descriptor tree of t (an error when Go could not
// state the type, as TypeOf of an `any`).
func NativeTypeProto(t BAMLType) (*cffi.BamlTy, error) {
	if t.err != nil {
		return nil, t.err
	}
	if t.rows != nil {
		return nil, errors.New("a runtime-declared BAML type cannot be a type argument natively")
	}
	if t.value == nil {
		return nil, errors.New("uninitialized BAML type")
	}
	return t.value, nil
}

// nativeControls reads a WithOptions: its timeout, and its cancel token as
// the owner of the token's native library handle (nil when none). A trace
// is not supported natively (ErrOptionNotNative).
func nativeControls(options *callOptions) (time.Duration, []any, error) {
	if !options.controlsSet {
		return 0, nil, nil
	}
	controls := options.controls
	if inputSet(controls.Trace) {
		return 0, nil, ErrOptionNotNative
	}
	if controls.Timeout < 0 {
		return 0, nil, errors.New("negative BAML invocation timeout")
	}
	if !inputSet(controls.Cancel) && controls.Cancel.native == nil {
		return controls.Timeout, nil, nil
	}
	if controls.Cancel.err != nil {
		return 0, nil, controls.Cancel.err
	}
	if controls.Cancel.native == nil {
		return 0, nil, fmt.Errorf("%w: the cancel token is not one this native BAML library made", ErrOptionNotNative)
	}
	return controls.Timeout, []any{controls.Cancel.native}, nil
}
