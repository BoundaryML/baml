package baml_go

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"sync/atomic"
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
// input. A native library handle in it (an opaque instance, a cancel token)
// is a handle node whose key is its position in natives + 1.
func NativeInbound(input Input) (*cffi.InboundValue, []any, error) {
	var natives []any
	transaction := &inputTransaction{natives: &natives}
	value, err := input.encodeValue(transaction)
	if len(transaction.keys) > 0 || len(transaction.hostValueKeys) > 0 {
		transaction.rollback()
		return nil, nil, ErrNativeDynamicValue
	}
	return value, natives, err
}

// nativeOutbound holds the owners of native library handles a dynamic
// call's result carries, by the key of the handle node that stands for
// them, until Value.OpaqueHandle takes them.
var nativeOutbound sync.Map

var nativeOutboundKey atomic.Uint64

// NativeHandleOutbound is a handle node for the owner of a native library
// handle (an opaque instance of className in a dynamic call's result); the
// generated wrapper's decoder (Value.OpaqueHandle) takes the owner back.
func NativeHandleOutbound(owner any, className string) *cffi.BamlOutboundValue {
	key := nativeOutboundKey.Add(1) | 1<<63
	nativeOutbound.Store(key, owner)
	return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_HandleValue{HandleValue: &cffi.BamlOutboundHandle{
		Key: key, HandleType: cffi.BamlHandleType_ADT_RUNTIME_VALUE,
		Ty: ClassBAMLType(className).value,
	}}}
}

// takeNativeOutbound is the owner a handle node of NativeHandleOutbound
// stands for, or false for any other value.
func takeNativeOutbound(value Value) (any, bool) {
	unwrapped, err := value.unwrapUnionVariants()
	if err != nil || unwrapped.value == nil {
		return nil, false
	}
	encoded, ok := unwrapped.value.Value.(*cffi.BamlOutboundValue_HandleValue)
	if !ok || encoded.HandleValue == nil || encoded.HandleValue.Key&(1<<63) == 0 {
		return nil, false
	}
	return nativeOutbound.LoadAndDelete(encoded.HandleValue.Key)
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
// timeout and cancel tokens (see nativeControls), and the first error.
func NativePrepared(prepared PreparedCallOptions) (map[string]BAMLType, time.Duration, []any, error) {
	options := prepared.options
	if options.err != nil {
		return nil, 0, nil, options.err
	}
	timeout, cancel, err := nativeControls(&options)
	if err != nil {
		return nil, 0, nil, err
	}
	typeArgs := make(map[string]BAMLType, len(options.typeArgs))
	for _, arg := range options.typeArgs {
		typeArgs[arg.Name] = arg.Type
	}
	return typeArgs, timeout, cancel, nil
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
