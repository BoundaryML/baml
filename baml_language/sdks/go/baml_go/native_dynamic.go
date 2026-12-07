package baml_go

import (
	"context"
	"errors"
	"time"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// Hooks for the native back end's dynamic calls (bamllib): generic
// functions, methods of generic classes and functions whose values reach an
// instantiated generic class. Their generated bodies are the default back
// end's: they encode arguments as Inputs, state type arguments with TypeOf,
// and decode results with the generated decoders and DecodeAs. The native
// runtime turns those value trees into the library's bytes and back, against
// the signature the library describes.

// ErrNativeDynamicValue is returned for a value the native back end cannot
// send in a dynamic call: one holding an opaque handle, a host value or a
// host function, which belong to the default back end's engine.
var ErrNativeDynamicValue = errors.New("this value holds a handle, a host value or a host function, which a generic BAML function cannot take natively yet")

// NativeInbound is the value tree the default back end would send for
// input.
func NativeInbound(input Input) (*cffi.InboundValue, error) {
	if input.native != nil {
		return nil, ErrNativeDynamicValue
	}
	transaction := &inputTransaction{}
	value, err := input.encodeValue(transaction)
	if len(transaction.keys) > 0 || len(transaction.hostValueKeys) > 0 {
		transaction.rollback()
		return nil, ErrNativeDynamicValue
	}
	return value, err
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

// NativeTypeFromProto wraps a descriptor tree.
func NativeTypeFromProto(t *cffi.BamlTy) BAMLType { return BAMLType{value: t} }

// NativeValue wraps a value tree the native runtime built from the
// library's result, for the generated decoders and DecodeAs.
func NativeValue(v *cffi.BamlOutboundValue) Value { return Value{value: v} }

// NativePrepared reports what a call's options state: the type arguments by
// name (the generated defaults, then any WithTypeArg), the WithOptions
// timeout, and the first error. A trace or cancel token is not supported
// natively (ErrOptionNotNative).
func NativePrepared(prepared PreparedCallOptions) (map[string]BAMLType, time.Duration, error) {
	options := prepared.options
	if options.err != nil {
		return nil, 0, options.err
	}
	if options.controlsSet {
		if inputSet(options.controls.Trace) || inputSet(options.controls.Cancel) {
			return nil, 0, ErrOptionNotNative
		}
		if options.controls.Timeout < 0 {
			return nil, 0, errors.New("negative BAML invocation timeout")
		}
	}
	typeArgs := make(map[string]BAMLType, len(options.typeArgs))
	for _, arg := range options.typeArgs {
		typeArgs[arg.Name] = arg.Type
	}
	return typeArgs, options.controls.Timeout, nil
}

// NativeHostCallable reports the adapter of a Go function passed to a
// function-typed parameter (HostCallable): the native back end registers it
// as a host function of its library and calls it with the arguments BAML
// sends, under ctx, the context of the call that runs the BAML code.
func NativeHostCallable(input Input) (func(ctx context.Context, args []Value) (Input, error), bool) {
	if input.callable == nil {
		return nil, false
	}
	call := input.callable.call
	return func(ctx context.Context, args []Value) (Input, error) {
		return call(HostCallArguments{required: args, frame: &hostInvocationFrame{ctx: ctx, finish: func() {}}})
	}, true
}
