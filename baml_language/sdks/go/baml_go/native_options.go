package baml_go

import (
	"errors"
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

// NativeArgument records the value of optional argument name for a package
// generated with the native back end.
func NativeArgument(name string, value any) CallOption {
	return func(options *callOptions) {
		if options.native == nil {
			options.native = map[string]any{}
		}
		options.native[name] = value
	}
}

// ErrOptionNotNative is returned for a call option the native back end
// cannot honour.
var ErrOptionNotNative = errors.New("this call option is not supported by the native BAML back end")

// NativeArguments applies options and returns the optional arguments they
// set, by parameter name, and the timeout of a WithInvocationOptions (zero
// when none). nil options are skipped, like the default back end does. A
// trace or cancel token in the controls is not supported yet.
func NativeArguments(options []CallOption) (map[string]any, time.Duration, error) {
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
			return nil, 0, errors.New("BAML invocation timeout must not be negative")
		}
	}
	return collected.native, collected.controls.Timeout, nil
}

func inputSet(value Input) bool {
	return value.value != nil || value.deferred != nil || value.err != nil
}
