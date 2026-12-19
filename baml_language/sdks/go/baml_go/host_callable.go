package baml_go

import (
	"context"
	"errors"
	"fmt"
	"reflect"
	"runtime/debug"
	"sync"
	"sync/atomic"

	"github.com/boundaryml/baml-go/internal/cffi"
	"google.golang.org/protobuf/proto"
)

type HostCallArguments struct {
	required []Value
	optional map[string]Value
	frame    *hostInvocationFrame
}

func (arguments HostCallArguments) Context() context.Context {
	if arguments.frame != nil {
		return arguments.frame.ctx
	}
	return context.Background()
}

func (arguments HostCallArguments) RequiredCount() int { return len(arguments.required) }

func (arguments HostCallArguments) Required(index int) Value { return arguments.required[index] }

func (arguments HostCallArguments) Optional(name string) (Value, bool) {
	value, ok := arguments.optional[name]
	return value, ok
}

func (arguments HostCallArguments) OptionalCount() int { return len(arguments.optional) }

type HostCallableFunc func(HostCallArguments) (Input, error)

type hostCallAdapterFault struct {
	err error
}

func (fault *hostCallAdapterFault) Error() string { return fault.err.Error() }

func (fault *hostCallAdapterFault) Unwrap() error { return fault.err }

func HostCallableArityError(expected, actual int) error {
	return &hostCallAdapterFault{err: fmt.Errorf("BAML host callable expected %d arguments, got %d", expected, actual)}
}

func HostCallableArgumentError(index int, err error) error {
	return &hostCallAdapterFault{err: fmt.Errorf("decode BAML host-call argument %d: %w", index, err)}
}

func HostCallableOptionalArgumentError(name string, err error) error {
	return &hostCallAdapterFault{err: fmt.Errorf("decode BAML host-call optional argument %q: %w", name, err)}
}

func HostCallableOptionalCountError(expected, actual int) error {
	return &hostCallAdapterFault{err: fmt.Errorf("BAML host callable recognized %d supplied optional arguments, got %d", expected, actual)}
}

func HostCallableReturnedFromNever() error {
	return errNeverReturned
}

var errNeverReturned = errors.New("BAML host callable declared to return never returned")

type hostObject interface{ isHostObject() }

type hostCallable struct{ call HostCallableFunc }

func (hostCallable) isHostObject()   {}
func (*hostValueCell) isHostObject() {}

type hostRegistration struct {
	object hostObject
	count  uint64
}

type hostCallablePanicError struct {
	message   string
	recovered any
}

func (err *hostCallablePanicError) Error() string { return err.message }

var hostValues = struct {
	sync.Mutex
	next  atomic.Uint64
	table map[uint64]*hostRegistration
}{table: make(map[uint64]*hostRegistration)}

var completeNativeHostCall = nativeCompleteHostCall

func nextHostValueKey() uint64 {
	for {
		key := hostValues.next.Add(1)
		if key != 0 {
			return key
		}
	}
}

func registerHostObject(object hostObject) uint64 {
	key := nextHostValueKey()
	hostValues.Lock()
	hostValues.table[key] = &hostRegistration{object: object, count: 1}
	hostValues.Unlock()
	return key
}

func registerHostCallable(callable HostCallableFunc) uint64 {
	return registerHostObject(hostCallable{call: callable})
}

type hostKeyGoneError struct{ key uint64 }

func (err *hostKeyGoneError) Error() string {
	return fmt.Sprintf("host value %d is no longer registered", err.key)
}

func retainHostValue(key uint64) error {
	hostValues.Lock()
	defer hostValues.Unlock()
	registration, ok := hostValues.table[key]
	if !ok {
		return &hostKeyGoneError{key: key}
	}
	registration.count++
	return nil
}

func releaseHostValue(key, count uint64) {
	hostValues.Lock()
	defer hostValues.Unlock()
	registration, ok := hostValues.table[key]
	if !ok {
		return
	}
	if count >= registration.count {
		delete(hostValues.table, key)
		return
	}
	registration.count -= count
}

func lookupHostObject(key uint64) (hostObject, bool) {
	hostValues.Lock()
	defer hostValues.Unlock()
	registration, ok := hostValues.table[key]
	if !ok {
		return nil, false
	}
	return registration.object, true
}

func lookupHostCallable(key uint64) (HostCallableFunc, bool) {
	object, ok := lookupHostObject(key)
	callable, isCallable := object.(hostCallable)
	return callable.call, ok && isCallable
}

func HostCallable(callable HostCallableFunc, functionType BAMLType) Input {
	if callable == nil {
		return InvalidInput("BAML host callable is nil")
	}
	if functionType.value == nil || functionType.value.GetFunction() == nil {
		return InvalidInput("BAML host callable requires its function type")
	}
	return Input{deferred: &inputEncoder{encode: func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		if transaction == nil {
			return nil, errors.New("BAML host callable requires an input transaction")
		}
		stated, err := functionType.stated(transaction)
		if err != nil {
			return nil, fmt.Errorf("BAML host callable function type: %w", err)
		}
		key := registerHostCallable(callable)
		transaction.ownHostValue(key)
		value := hostValueInput(key, cffi.BamlHandleType_HOST_VALUE_CALLABLE)
		value.ValueType = stated
		return value, nil
	}}}
}

func hostValueInput(key uint64, kind cffi.BamlHandleType) *cffi.InboundValue {
	return &cffi.InboundValue{Value: &cffi.InboundValue_Handle{Handle: &cffi.BamlHandle{
		Key: key, HandleType: kind,
	}}}
}

func dispatchHostCall(key uint64, callID uint32, payload []byte, frames ...*hostInvocationFrame) {
	var frame *hostInvocationFrame
	if len(frames) != 0 {
		frame = frames[0]
	}
	handedToAdapter := false
	defer func() {
		if !handedToAdapter && frame != nil {
			frame.finish()
		}
	}()
	var call cffi.BamlToHostCall
	if err := proto.Unmarshal(payload, &call); err != nil {
		releaseResultOwner(ownHostCallOutboundHandles(&call))
		completeHostCallBridgeFailure(callID, fmt.Sprintf("decode BAML host-call arguments: %v", err))
		return
	}
	owner := ownHostCallOutboundHandles(&call)
	defer func() {
		if !handedToAdapter {
			releaseResultOwner(owner)
		}
	}()

	callable, ok := lookupHostCallable(key)
	if !ok {
		completeHostCallBridgeFailure(callID, fmt.Sprintf("no Go host callable registered for key %d", key))
		return
	}

	required := make([]Value, 0, len(call.Args))
	optional := make(map[string]Value)
	seenOptional := false
	for index, argument := range call.Args {
		if argument == nil || argument.Value == nil {
			completeHostCallBridgeFailure(callID, fmt.Sprintf("BAML host-call argument %d is empty", index))
			return
		}
		value := Value{value: argument.Value, owner: owner}
		if argument.IsOptionalArg {
			seenOptional = true
			if argument.ArgName == "" {
				completeHostCallBridgeFailure(callID, fmt.Sprintf("BAML host-call optional argument %d has no name", index))
				return
			}
			if _, duplicate := optional[argument.ArgName]; duplicate {
				completeHostCallBridgeFailure(callID, fmt.Sprintf("BAML host-call optional argument %q is duplicated", argument.ArgName))
				return
			}
			optional[argument.ArgName] = value
			continue
		}
		if argument.ArgName != "" {
			completeHostCallBridgeFailure(callID, fmt.Sprintf("BAML host-call required argument %d unexpectedly has name %q", index, argument.ArgName))
			return
		}
		if seenOptional {
			completeHostCallBridgeFailure(callID, fmt.Sprintf("BAML host-call required argument %d follows optional arguments", index))
			return
		}
		required = append(required, value)
	}

	handedToAdapter = true
	go runHostCall(callID, callable, HostCallArguments{required: required, optional: optional, frame: frame}, owner)
}

func ownHostCallOutboundHandles(call *cffi.BamlToHostCall) *resultOwner {
	var keys []uint64
	if call != nil {
		for _, argument := range call.Args {
			if argument != nil {
				keys = appendOutboundHandles(keys, argument.Value)
			}
		}
	}
	return ownOutboundHandleKeys(keys)
}

func runHostCall(callID uint32, callable HostCallableFunc, arguments HostCallArguments, owner *resultOwner) {
	finished := false
	if arguments.frame != nil {
		defer arguments.frame.finish()
	}
	defer releaseResultOwner(owner)
	defer func() {
		if finished {
			return
		}
		releaseResultOwner(owner)
		owner = nil
		if recovered := recover(); recovered != nil {
			if carrier, ok := recovered.(bamlErrorCarrier); ok {
				completeHostCallFailure(callID, carrier, "")
				return
			}
			message := fmt.Sprintf("Go host callable panicked: %v", recovered)
			completeHostCallRaised(callID, &hostCallablePanicError{message: message, recovered: recovered}, string(debug.Stack()))
			return
		}
		completeHostCallRaised(callID, errors.New("Go host callable exited without returning"), string(debug.Stack()))
	}()
	if err := arguments.Context().Err(); err != nil {
		completeHostCallBridgeFailure(callID, fmt.Sprintf("Go host callable invoked after cancellation: %v", err))
		finished = true
		return
	}
	result, err := callable(arguments)
	releaseResultOwner(owner)
	owner = nil
	if err != nil {
		completeHostCallFailure(callID, err, "")
		finished = true
		return
	}
	completeHostCallValue(callID, result, returnedCompletion, "the callable's result")
	finished = true
}

func completeHostCallFailure(callID uint32, err error, traceback string) {
	if err == errNeverReturned {
		completeHostCallContractViolation(callID, err.Error())
		return
	}
	switch failure := err.(type) {
	case *hostCallAdapterFault:
		completeHostCallBridgeFailure(callID, failure.Error())
		return
	case *hostCallThrow:
		completeHostCallValue(callID, failure.value, thrownCompletion, "the callable's thrown value")
		return
	case bamlErrorCarrier:
		if received := failure.bamlError(); received.payload != nil {
			completeHostCallValue(callID, received.payload.forwardInput(), thrownCompletion, "the BAML "+received.Kind+" the callable threw on")
			return
		}
	case thrownByCallback:
		completeHostCallContractViolation(callID, fmt.Sprintf("the callable threw a Go %s, not a value of its declared throws type", failure.thrownGoType()))
		return
	}
	completeHostCallRaised(callID, err, traceback)
}

func completeHostCallRaised(callID uint32, err error, traceback string) {
	if err == nil {
		err = errors.New("Go host callable failed")
	}
	_, key := registerHostCell(err)
	raised := &cffi.HostException{
		Message:   err.Error(),
		ClassName: hostErrorClassName(err),
		Language:  "go",
		Traceback: tracebackOrNil(traceback),
		Handle:    key,
	}
	if !completeHostCall(callID, &cffi.HostCallCompletion{Outcome: &cffi.HostCallCompletion_Raised{Raised: raised}}) {
		releaseHostValue(key, 1)
	}
}

func tracebackOrNil(traceback string) *string {
	if traceback == "" {
		return nil
	}
	return &traceback
}

func hostErrorClassName(err error) string {
	if err == nil {
		return "Error"
	}
	typeOf := reflect.TypeOf(err)
	for typeOf.Kind() == reflect.Pointer {
		typeOf = typeOf.Elem()
	}
	name := typeOf.Name()
	if name == "" || name[0] < 'A' || name[0] > 'Z' {
		return "Error"
	}
	return name
}

type valueCompletion func(*cffi.InboundValue) *cffi.HostCallCompletion

func returnedCompletion(value *cffi.InboundValue) *cffi.HostCallCompletion {
	return &cffi.HostCallCompletion{Outcome: &cffi.HostCallCompletion_Returned{Returned: value}}
}

func thrownCompletion(value *cffi.InboundValue) *cffi.HostCallCompletion {
	return &cffi.HostCallCompletion{Outcome: &cffi.HostCallCompletion_Thrown{Thrown: value}}
}

func completeHostCallValue(callID uint32, input Input, outcome valueCompletion, what string) {
	transaction := &inputTransaction{}
	encoded, err := input.encodeValue(transaction)
	if err == nil {
		err = checkInboundDepth(encoded, resultDepth)
	}
	if err != nil {
		transaction.rollback()
		if isBridgeFault(err) {
			completeHostCallBridgeFailure(callID, fmt.Sprintf("%s cannot cross: %v", what, err))
			return
		}
		completeHostCallContractViolation(callID, fmt.Sprintf("%s does not inhabit its declared type: %v", what, err))
		return
	}
	if !completeHostCall(callID, outcome(encoded)) {
		transaction.rollback()
		return
	}
	transaction.commit()
}

func completeHostCallContractViolation(callID uint32, message string) {
	completeHostCall(callID, &cffi.HostCallCompletion{Outcome: &cffi.HostCallCompletion_ContractViolation{ContractViolation: message}})
}

func completeHostCallBridgeFailure(callID uint32, message string) {
	completeHostCall(callID, &cffi.HostCallCompletion{Outcome: &cffi.HostCallCompletion_BridgeFailure{BridgeFailure: message}})
}

func completeHostCall(callID uint32, completion *cffi.HostCallCompletion) bool {
	payload, err := proto.Marshal(completion)
	if err != nil {
		completeNativeHostCall(callID, nil)
		return false
	}
	completeNativeHostCall(callID, payload)
	return true
}

type invocationStateContextKey struct{}
type invocationStateCarrier struct {
	state       uint64
	owner       *resultOwner
	cancel      *cffi.BamlOutboundValue
	cancelOwner *resultOwner
}
type hostInvocationFrame struct {
	ctx    context.Context
	finish func()
}

var hostInvocationCancellations sync.Map

func dispatchHostInvocation(payload []byte) {
	var envelope cffi.HostInvocation
	if err := proto.Unmarshal(payload, &envelope); err != nil {
		releaseResultOwner(ownOutboundHandles(envelope.Cancel))
		if envelope.EffectiveState != 0 {
			releaseOutboundHandle(envelope.EffectiveState)
		}
		if envelope.CallbackId != 0 {
			completeHostCallBridgeFailure(envelope.CallbackId, fmt.Sprintf("decode host invocation: %v", err))
		}
		return
	}
	carrier := &invocationStateCarrier{state: envelope.EffectiveState,
		owner: ownOutboundHandleKeys([]uint64{envelope.EffectiveState})}
	carrier.cancel = envelope.Cancel
	carrier.cancelOwner = ownOutboundHandles(envelope.Cancel)
	ctx, cancel := context.WithCancel(context.WithValue(context.Background(), invocationStateContextKey{}, carrier))
	hostInvocationCancellations.Store(envelope.CallbackId, cancel)
	var once sync.Once
	frame := &hostInvocationFrame{ctx: ctx, finish: func() {
		once.Do(func() {
			hostInvocationCancellations.Delete(envelope.CallbackId)
		})
	}}
	dispatchHostCall(envelope.HostValueKey, envelope.CallbackId, envelope.ApplicationArgs, frame)
}

func cancelHostInvocation(id uint32) {
	if cancel, ok := hostInvocationCancellations.Load(id); ok {
		cancel.(context.CancelFunc)()
	}
}
