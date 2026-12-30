package baml_go

import (
	"errors"
	"fmt"
	"strings"
	"time"
)

// CallOption configures a single BAML function invocation (optional arguments,
// explicit generic type arguments, timeouts, cancel tokens).
type CallOption func(*callOptions)

// TypeArgument binds a named generic type parameter for a single call.
type TypeArgument struct {
	Name string
	Type BAMLType
}

// InvocationControls carries call-scoped controls built by generated WithOptions.
type InvocationControls struct {
	Trace   Input
	Cancel  Input
	Timeout time.Duration
}

type callOptions struct {
	native      map[string]any
	typeArgs    []TypeArgument
	controls    InvocationControls
	controlsSet bool
	err         error
}

// WithTypeArg explicitly states the BAML type argument for a generic parameter.
func WithTypeArg(name string, value BAMLType) CallOption {
	return func(options *callOptions) {
		for index := range options.typeArgs {
			if options.typeArgs[index].Name == name {
				options.typeArgs[index].Type = value
				return
			}
		}
		options.typeArgs = append(options.typeArgs, TypeArgument{Name: name, Type: value})
	}
}

// WithInvocationOptions attaches invocation controls (timeout, cancel token)
// to a single call.
func WithInvocationOptions(value InvocationControls) CallOption {
	return func(options *callOptions) {
		if options.controlsSet {
			options.err = errors.New("more than one WithOptions in one BAML invocation")
			return
		}
		options.controlsSet = true
		options.controls = value
	}
}

// NativeArgument records the typed value of optional parameter `param` of
// `function` (its BAML name, e.g. `user.f`).
func NativeArgument(function, param string, value any) CallOption {
	return func(options *callOptions) {
		if options.native == nil {
			options.native = map[string]any{}
		}
		options.native[function+"\x00"+param] = value
	}
}

// NativeTraceSelectionInput marks that a caller supplied a trace selection
// option, which the native back end reports with ErrOptionNotNative.
func NativeTraceSelectionInput() Input {
	return Input{traceSet: true}
}

// NativeArguments applies options for a call and rejects cancel tokens.
func NativeArguments(function string, options []CallOption) (map[string]any, time.Duration, error) {
	arguments, timeout, cancel, err := NativeCallOptions(function, options)
	if err == nil && len(cancel) > 0 {
		return nil, 0, ErrOptionNotNative
	}
	return arguments, timeout, err
}

// NativeCallOptions applies call options for a non-generic function.
func NativeCallOptions(function string, options []CallOption) (map[string]any, time.Duration, []any, error) {
	arguments, timeout, cancel, _, err := nativeCallOptions(function, options, false)
	return arguments, timeout, cancel, err
}

// NativeGenericCallOptions applies call options for a generic function, also
// returning any explicit WithTypeArg bindings.
func NativeGenericCallOptions(function string, options []CallOption) (map[string]any, time.Duration, []any, map[string]BAMLType, error) {
	return nativeCallOptions(function, options, true)
}

func nativeCallOptions(function string, options []CallOption, generic bool) (map[string]any, time.Duration, []any, map[string]BAMLType, error) {
	if len(options) == 0 {
		return nil, 0, nil, nil, nil
	}
	var collected callOptions
	for _, option := range options {
		if option != nil {
			option(&collected)
		}
	}
	if collected.err != nil {
		return nil, 0, nil, nil, collected.err
	}
	if len(collected.typeArgs) > 0 && !generic {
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

func nativeControls(options *callOptions) (time.Duration, []any, error) {
	if !options.controlsSet {
		return 0, nil, nil
	}
	controls := options.controls
	if controls.Trace.traceSet || controls.Trace.native != nil || controls.Trace.err != nil {
		return 0, nil, ErrOptionNotNative
	}
	if controls.Timeout < 0 {
		return 0, nil, errors.New("negative BAML invocation timeout")
	}
	if controls.Cancel.native == nil && controls.Cancel.err == nil && !controls.Cancel.traceSet {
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

// OptionalArg preserves whether a named callback argument was supplied.
// Its zero value means omitted. A supplied nullable argument remains set even
// when its value is nil, so omission and explicit BAML null stay distinct.
type OptionalArg[T any] struct {
	value T
	set   bool
}

// NewOptionalArg constructs a supplied callback argument. Generated callback
// adapters use this when BAML provided the corresponding named argument.
func NewOptionalArg[T any](value T) OptionalArg[T] {
	return OptionalArg[T]{value: value, set: true}
}

// Get returns the supplied value and whether the argument was supplied.
func (argument OptionalArg[T]) Get() (T, bool) {
	return argument.value, argument.set
}

// IsSet reports whether BAML supplied the argument.
func (argument OptionalArg[T]) IsSet() bool {
	return argument.set
}

// Or returns the supplied value, or fallback when the argument was omitted.
func (argument OptionalArg[T]) Or(fallback T) T {
	if argument.set {
		return argument.value
	}
	return fallback
}
