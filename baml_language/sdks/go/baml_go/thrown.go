package baml_go

import (
	"errors"
	"fmt"
	"reflect"
)

// ThrownValue is a BAML value a callback throws. A callback whose declared
// throws names BAML values returns Throw(value) as its error, with value of
// the Go type its generated signature documents; the value crosses as the
// declared throws type, so BAML's typed catch arms match it.
type ThrownValue[T any] struct {
	Value T
}

func (thrown *ThrownValue[T]) Error() string {
	return fmt.Sprintf("BAML value thrown by a host callable: %v", thrown.Value)
}

func (thrown *ThrownValue[T]) thrownGoType() reflect.Type {
	return reflect.TypeFor[T]()
}

// Throw makes value the BAML value a callback throws. Return it as the
// callback's error.
func Throw[T any](value T) error {
	return &ThrownValue[T]{Value: value}
}

// thrownByCallback is implemented by every ThrownValue, so a value thrown
// with a Go type other than the callback's declared one is recognized.
type thrownByCallback interface {
	error
	thrownGoType() reflect.Type
}

// HostCallableError is how a generated callback adapter returns the error its
// callback returned when the callback's declared throws names BAML values:
// a value thrown with Throw as the declared Go type T is encoded with encode,
// as the declared throws type; any other error is classified as every
// callback's error is.
func HostCallableError[T any](err error, encode func(T) Input) (Input, error) {
	if thrown, ok := err.(*ThrownValue[T]); ok {
		return Input{}, &hostCallThrow{value: encode(thrown.Value)}
	}
	return Input{}, err
}

// hostCallThrow is a value a generated adapter already encoded as the
// callback's declared throws type.
type hostCallThrow struct {
	value Input
}

func (*hostCallThrow) Error() string { return "BAML value thrown by a host callable" }

// bamlErrorCarrier is implemented by BamlError and every error type that
// embeds or wraps it.
type bamlErrorCarrier interface {
	error
	bamlError() *BamlError
}

func (failure *BamlError) bamlError() *BamlError { return failure }

// ThrownError wraps a typed BAML thrown value (for example a live *InvalidAgeRef
// handle in Bridge3) while preserving full *BamlError compatibility via Unwrap
// and callback error forwarding.
type ThrownError[T any] struct {
	Baml  *BamlError
	Value T
}

func (e *ThrownError[T]) Error() string {
	if e == nil {
		return "<nil>"
	}
	if e.Baml != nil {
		return e.Baml.Error()
	}
	return fmt.Sprintf("BAML error: %v", e.Value)
}

func (e *ThrownError[T]) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Baml
}

func (e *ThrownError[T]) bamlError() *BamlError {
	if e == nil {
		return nil
	}
	return e.Baml
}

// Sentinel errors returned via *HandleError.Unwrap() for Bridge3 C ABI handle
// operations.
var (
	ErrStaleHandle      = errors.New("BAML handle is stale or already released")
	ErrIndexOutOfBounds = errors.New("BAML index out of bounds")
	ErrKeyNotFound      = errors.New("BAML map key not found")
	ErrCycle            = errors.New("BAML cyclic object graph cannot be snapshotted")
	ErrTypeMismatch     = errors.New("BAML type mismatch")
	ErrFieldNotFound    = errors.New("BAML field not found")
	ErrInvalidOperation = errors.New("BAML invalid handle operation")
	ErrRuntimeShutdown  = errors.New("BAML runtime is not initialized or has shut down")
	ErrInvalidArgument  = errors.New("BAML invalid ABI argument")
	ErrInternal         = errors.New("BAML internal runtime error")
)

// HandleError is returned when a Bridge3 C ABI handle operation fails. Use
// errors.Is(err, ErrStaleHandle) etc. to match specific failure categories.
type HandleError struct {
	Op       string
	Code     int32
	Kind     string
	Message  string
	Expected string
	Actual   string
	Sentinel error
}

func (e *HandleError) Error() string {
	if e == nil {
		return "<nil>"
	}
	if e.Message != "" {
		return fmt.Sprintf("BAML %s: %s", e.Op, e.Message)
	}
	if e.Sentinel != nil {
		return fmt.Sprintf("BAML %s: %v (code %d)", e.Op, e.Sentinel, e.Code)
	}
	return fmt.Sprintf("BAML %s failed with code %d", e.Op, e.Code)
}

func (e *HandleError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Sentinel
}

// AbiInfo summarizes the loaded native BAML library's ABI version and
// capabilities.
type AbiInfo struct {
	Format          int      `json:"format"`
	Handles         bool     `json:"handles"`
	InterfaceDigest string   `json:"interface_digest"`
	Capabilities    []string `json:"capabilities"`
}

// nestingCapError is a value nested past an encoder's own recursion cap. The
// caps bound the encoders' recursion, not what crosses. They sit far past the
// wire's 100 messages (every level a value nests costs at least one), so only
// a value the wire refuses anyway, a cycle, or a chain of hundreds of Go
// pointers reaches one.
type nestingCapError struct {
	what  string
	path  string
	limit int
}

func (err *nestingCapError) Error() string {
	return fmt.Sprintf("encode %s at %s: nesting exceeds %d levels (deeper than the wire carries, or a cycle)", err.what, err.path, err.limit)
}

// handleCloneError is a handle Go holds that could not be cloned for a
// request.
type handleCloneError struct {
	what string
	err  error
}

func (err *handleCloneError) Error() string {
	return fmt.Sprintf("clone BAML %s handle for input: %v", err.what, err.err)
}

func (err *handleCloneError) Unwrap() error { return err.err }

// cloneForInput clones key for one inbound occurrence and journals the clone
// in transaction, which releases it if the request never reaches the engine.
func cloneForInput(transaction *inputTransaction, key uint64, what string) (uint64, error) {
	if transaction == nil {
		return 0, fmt.Errorf("a BAML %s handle is sent only within a call's input transaction", what)
	}
	cloned, err := cloneInboundHandle(key)
	if err != nil {
		return 0, &handleCloneError{what: what, err: err}
	}
	if cloned == 0 {
		return 0, &handleCloneError{what: what, err: errors.New("runtime returned a zero handle")}
	}
	transaction.own(cloned)
	return cloned, nil
}
