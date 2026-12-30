package baml_go

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"sync/atomic"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// HostCallArguments is the validated engine-to-Go callback argument split.
// Required arguments retain declared positional order. Supplied optional
// arguments are keyed by their canonical BAML parameter name; omitted optional
// arguments are absent.
type HostCallArguments struct {
	required []Value
	optional map[string]Value
}

// Context is the context a generated adapter passes the callback.
func (HostCallArguments) Context() context.Context { return context.Background() }

// RequiredCount returns the number of required positional arguments.
func (arguments HostCallArguments) RequiredCount() int { return len(arguments.required) }

// Required returns a required positional argument. Generated adapters validate
// the count before indexing.
func (arguments HostCallArguments) Required(index int) Value { return arguments.required[index] }

// Optional returns a supplied optional argument by its canonical BAML name.
func (arguments HostCallArguments) Optional(name string) (Value, bool) {
	value, ok := arguments.optional[name]
	return value, ok
}

// OptionalCount returns the number of supplied optional arguments.
func (arguments HostCallArguments) OptionalCount() int { return len(arguments.optional) }

// HostCallableFunc is the wire-level adapter implemented by generated callback
// codecs. Arguments are already validated and partitioned according to the
// canonical BAML callback calling convention; the returned Input is validated
// against the callback's declared return type by the BAML runtime.
type HostCallableFunc func(HostCallArguments) (Input, error)

// hostCallAdapterFault is a fault a callback's adapter found before running
// the callback: an argument it could not decode, or a dispatch of another
// arity than the callback's. It is the bridge's own, never the callback's.
type hostCallAdapterFault struct {
	err error
}

func (fault *hostCallAdapterFault) Error() string { return fault.err.Error() }

func (fault *hostCallAdapterFault) Unwrap() error { return fault.err }

// HostCallableArityError reports malformed runtime dispatch without requiring
// generated packages to import formatting helpers solely for adapter guards.
func HostCallableArityError(expected, actual int) error {
	return &hostCallAdapterFault{err: fmt.Errorf("BAML host callable expected %d arguments, got %d", expected, actual)}
}

// HostCallableArgumentError identifies the callback argument whose canonical
// generated decoder rejected the runtime payload.
func HostCallableArgumentError(index int, err error) error {
	return &hostCallAdapterFault{err: fmt.Errorf("decode BAML host-call argument %d: %w", index, err)}
}

// HostCallableOptionalArgumentError identifies a supplied named callback
// argument whose generated decoder rejected the runtime payload.
func HostCallableOptionalArgumentError(name string, err error) error {
	return &hostCallAdapterFault{err: fmt.Errorf("decode BAML host-call optional argument %q: %w", name, err)}
}

// HostCallableOptionalCountError reports optional names outside the generated
// callback contract without exposing the runtime's internal argument map.
func HostCallableOptionalCountError(expected, actual int) error {
	return &hostCallAdapterFault{err: fmt.Errorf("BAML host callable recognized %d supplied optional arguments, got %d", expected, actual)}
}

// HostCallableReturnedFromNever reports that a callback declared `-> never`
// returned: it broke its contract.
func HostCallableReturnedFromNever() error {
	return errNeverReturned
}

var errNeverReturned = errors.New("BAML host callable declared to return never returned")

// hostObject is what a host key names: a callable, or the cell of a host
// value. The set is closed.
type hostObject interface{ isHostObject() }

// hostCallable is a registered host callable.
type hostCallable struct{ call HostCallableFunc }

func (hostCallable) isHostObject()   {}
func (*hostValueCell) isHostObject() {}

// hostRegistration is one registered key: its object and how many references
// to the key Go has handed out. Each send of the key takes one; the engine's
// release, or the rollback of a send that never reached it, gives them back.
type hostRegistration struct {
	object hostObject
	count  uint64
}

var hostValues = struct {
	sync.Mutex
	next  atomic.Uint64
	table map[uint64]*hostRegistration
}{table: make(map[uint64]*hostRegistration)}

func nextHostValueKey() uint64 {
	for {
		key := hostValues.next.Add(1)
		if key != 0 {
			return key
		}
	}
}

// registerHostObject registers object under a fresh key, holding the one
// reference the send it is registered for takes.
func registerHostObject(object hostObject) uint64 {
	key := nextHostValueKey()
	hostValues.Lock()
	hostValues.table[key] = &hostRegistration{object: object, count: 1}
	hostValues.Unlock()
	return key
}

// registerHostCallable registers callable for one send.
func registerHostCallable(callable HostCallableFunc) uint64 {
	return registerHostObject(hostCallable{call: callable})
}

// hostKeyGoneError refuses a send of a key whose references were all given
// back: sending it would hand the engine a key Go no longer resolves.
type hostKeyGoneError struct{ key uint64 }

func (err *hostKeyGoneError) Error() string {
	return fmt.Sprintf("host value %d is no longer registered", err.key)
}

// retainHostValue takes one more reference to key for sending it again. The
// check and the count are one step under the registry lock, so a release
// racing the send either comes after the count or makes the send fail.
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

// releaseHostValue gives back count references to key; the last one removes
// it. A key that is not registered is ignored: giving back a reference twice
// is a bug of whoever gave it, never applied to another key.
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

// lookupHostObject is the object registered under key.
func lookupHostObject(key uint64) (hostObject, bool) {
	hostValues.Lock()
	defer hostValues.Unlock()
	registration, ok := hostValues.table[key]
	if !ok {
		return nil, false
	}
	return registration.object, true
}

// HostCallable registers callable for the engine to invoke and sends its
// handle, stating functionType beside it: a host callable has no type of its
// own, so the one its slot declares is what the engine binds it to.
//
// Registration is deferred until the containing call is encoded, so a failed
// argument encoding cannot leak the Go closure. Once the request reaches the
// engine, the engine owns the reference the send took: the host-release
// callback gives it back when the engine drops it, which may be a
// garbage-collection cycle after the call returns.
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
