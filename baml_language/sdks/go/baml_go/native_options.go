package baml_go

import (
	"errors"
	"fmt"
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
	if len(options) == 0 {
		return nil, 0, nil
	}
	collected := callOptions{arguments: map[string]Input{}}
	for _, option := range options {
		if option != nil {
			option(&collected)
		}
	}
	if collected.err != nil {
		return nil, 0, collected.err
	}
	if len(collected.arguments) > 0 || len(collected.typeArgs) > 0 {
		return nil, 0, ErrOptionNotNative
	}
	if collected.controlsSet {
		if inputSet(collected.controls.Trace) || inputSet(collected.controls.Cancel) {
			return nil, 0, ErrOptionNotNative
		}
		if collected.controls.Timeout < 0 {
			return nil, 0, errors.New("negative BAML invocation timeout")
		}
	}
	var arguments map[string]any
	for key, value := range collected.native {
		owner, param, _ := strings.Cut(key, "\x00")
		if owner != function {
			message := fmt.Sprintf("extra arguments: %s (an option of %s passed to %s)", param, owner, function)
			return nil, 0, &BamlError{
				Kind: "error", ClassName: "baml.errors.InvalidArgument",
				Message: message, Value: map[string]any{"message": message},
			}
		}
		if arguments == nil {
			arguments = map[string]any{}
		}
		arguments[param] = value
	}
	return arguments, collected.controls.Timeout, nil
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
