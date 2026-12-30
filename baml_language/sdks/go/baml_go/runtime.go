package baml_go

import (
	"errors"
	"fmt"
	"math"
	"math/big"
	"strconv"
	"strings"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// Input is a value supplied to a BAML callable.
type Input struct {
	value    *cffi.InboundValue
	err      error
	deferred *inputEncoder
	// native is the owner of a handle a native library issued (an opaque
	// instance in a package generated with `backend = "native"`).
	native any
}

// inputEncoder is indirect so exported Input retains its original comparable
// Go representation even when it carries deferred transactional work.
type inputEncoder struct {
	encode func(*inputTransaction) (*cffi.InboundValue, error)
}

// inputTransaction owns what one request transfers to the engine while it is
// encoded: native handle clones (one per occurrence, including each live head
// of a stated type) and host-key references (one per occurrence: a fresh
// registration or a key sent again). A request that never
// reaches the engine rolls them back. Once it does, the engine consumes every
// transfer it carries, on success and on every failure, so the transaction is
// committed: releasing a clone then would release the reference Go kept,
// since an identity-bearing row clones to its own key.
type inputTransaction struct {
	keys []uint64
	// hostValueKeys holds one entry per host-key reference the request took.
	hostValueKeys []uint64
	// classDepth is how many generated classes enclose the value being
	// encoded; GeneratedClass bounds it so a cyclic Go value is refused.
	classDepth int
}

func (transaction *inputTransaction) own(key uint64) {
	transaction.keys = append(transaction.keys, key)
}

func (transaction *inputTransaction) ownHostValue(key uint64) {
	transaction.hostValueKeys = append(transaction.hostValueKeys, key)
}

// commit hands every transfer to the engine once it has the request. The
// engine gives the host-key references back through the host-release
// callback.
func (transaction *inputTransaction) commit() {
	if transaction != nil {
		transaction.keys = nil
		transaction.hostValueKeys = nil
	}
}

func (transaction *inputTransaction) rollback() {
	if transaction == nil {
		return
	}
	for _, key := range transaction.keys {
		if key != 0 {
			releaseInboundHandle(key)
		}
	}
	transaction.keys = nil
	for _, key := range transaction.hostValueKeys {
		releaseHostValue(key, 1)
	}
	transaction.hostValueKeys = nil
}

func (input Input) encodeValue(transaction *inputTransaction) (*cffi.InboundValue, error) {
	if input.err != nil {
		return nil, input.err
	}
	if input.deferred != nil {
		return input.deferred.encode(transaction)
	}
	if input.value == nil {
		return nil, errors.New("uninitialized baml_go.Input")
	}
	return input.value, nil
}

// Null is the sole Go value corresponding to BAML's standalone null type.
// Optional and union types use their own generated representations.
type Null struct{}

// BAMLInput and BAMLType let a standalone null participate in generic
// parameters and reflectively encoded containers without losing its exact
// wire descriptor.
func (value Null) BAMLInput() Input { return NullInput(value) }
func (Null) BAMLType() BAMLType     { return PrimitiveBAMLType(NullType) }

func String(value string) Input {
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_StringValue{StringValue: value}}}
}

func Int64(value int64) Input {
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_IntValue{IntValue: value}}}
}

func BigInt(value *big.Int) Input {
	if value == nil {
		return Input{}
	}
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_BigintValue{BigintValue: value.Text(16)}}}
}

// MustBigIntLiteral parses a generator-owned decimal bigint literal. Generated
// source only calls this with compiler-validated constants.
func MustBigIntLiteral(value string) *big.Int {
	integer, ok := new(big.Int).SetString(value, 10)
	if !ok {
		panic("invalid generated BAML bigint literal: " + value)
	}
	return integer
}

// MustFloatLiteral parses compiler-owned BAML float source text at runtime.
// Generated source must not embed float literals as Go constants: Go's
// constant conversion loses the sign bit of -0.0 before it becomes float64.
// strconv.ParseFloat preserves IEEE-754 details such as signed zero and uses
// the same decimal/exponent syntax accepted by BAML's compiler. BAML has no
// NaN or infinity literal syntax, so those non-finite spellings are rejected
// even though strconv accepts them. Finite decimal underflow follows normal
// IEEE rounding to signed zero; overflow is rejected.
func MustFloatLiteral(value string) float64 {
	parsed, err := strconv.ParseFloat(value, 64)
	if err != nil {
		var numberError *strconv.NumError
		underflow := errors.As(err, &numberError) && numberError.Err == strconv.ErrRange && !math.IsInf(parsed, 0)
		if !underflow {
			panic("invalid generated BAML float literal: " + value)
		}
	}
	if math.IsNaN(parsed) || math.IsInf(parsed, 0) {
		panic("invalid generated BAML float literal: " + value)
	}
	return parsed
}

func Float64(value float64) Input {
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_FloatValue{FloatValue: value}}}
}

func Bool(value bool) Input {
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_BoolValue{BoolValue: value}}}
}

// Type encodes a reflected BAML type value. The descriptor remains opaque to
// callers and is validated before it crosses the ABI. A type naming a runtime
// declaration is encoded with the call, which sends a fresh reference per
// occurrence and keeps the caller's.
func Type(value BAMLType) Input {
	if err := validateBAMLTypeValue(value, typeStated); err != nil {
		return InvalidInput("invalid BAML type value: " + err.Error())
	}
	encode := func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		stated, err := value.stated(transaction)
		if err != nil {
			return nil, fmt.Errorf("invalid BAML type value: %w", err)
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_TyValue{TyValue: stated}}, nil
	}
	if value.transfers() {
		return Input{deferred: &inputEncoder{encode: encode}}
	}
	encoded, err := encode(nil)
	return Input{value: encoded, err: err}
}

func NullInput(_ Null) Input {
	return Input{value: &cffi.InboundValue{}}
}

func Uint8Array(value []byte) Input {
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_Uint8ArrayValue{
		Uint8ArrayValue: append([]byte(nil), value...),
	}}}
}

// Value is a value returned by a BAML callable. Its typed accessors validate
// the wire value before exposing it to generated code.
type Value struct {
	value *cffi.BamlOutboundValue
	owner *resultOwner
	// native: see NativeOpaqueValue.
	native any
}

// TypeArgument binds one BAML callable type parameter to a concrete runtime
// type. Generated generic functions construct these from Go type arguments;
// callers normally use the generated surface instead of this wire-level type.
type TypeArgument struct {
	Name string
	Type BAMLType
}

type callOptions struct {
	arguments   map[string]Input
	typeArgs    []TypeArgument
	controls    InvocationControls
	controlsSet bool
	err         error
	// native holds the optional arguments of a package generated with the
	// native back end (NativeArgument); the default back end never sets it.
	native map[string]any
}

// CallOption is shared by every generated callable option type. WithTypeArg
// therefore composes with ordinary defaulted arguments and nil options remain
// valid Go values.
type CallOption func(*callOptions)

// WithTypeArg explicitly binds one named BAML type parameter. A later binding
// of the same name replaces the generated Go-instantiation default in place.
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

// WithArgument is the generator hook used by ordinary optional BAML
// parameters. Public generated setters retain their type-safe signatures.
func WithArgument(name string, value Input) CallOption {
	return func(options *callOptions) { options.arguments[name] = value }
}

// BamlError is the structured base payload for an ordinary BAML throw. The
// three BEP-066 reflection channels below are distinct concrete Go errors;
// other BAML classes remain BamlError values with their exact class identity.
//
// A BamlError a call returned keeps the value the throw carried: a callback
// that returns the error (or, when its Go surface returns no error, panics
// with it) throws that same value on.
type BamlError struct {
	Kind      string
	ClassName string
	Message   string
	Trace     []string
	Value     any
	// native is the value as a library built with `baml build --shared`
	// sent it (packages generated with `backend = "native"`).
	native *nativePayload
}

func (failure *BamlError) Error() string { return renderBamlError(failure) }

// SetTrace attaches rendered BAML stack-trace lines to a native BamlError.
func (failure *BamlError) SetTrace(trace []string) {
	failure.Trace = append([]string(nil), trace...)
}

type Diagnostic struct {
	Code    string
	Message string
	Span    any
}

type CompilationError struct {
	BamlError
	Diagnostics []Diagnostic
}

func (failure *CompilationError) Error() string { return renderBamlError(&failure.BamlError) }

// NotFound is a reflection lookup by name that found nothing.
type NotFound struct{ BamlError }

func (failure *NotFound) Error() string { return renderBamlError(&failure.BamlError) }

func renderBamlError(failure *BamlError) string {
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

// UnexpectedNeverReturn reports native/runtime drift for a BAML function
// whose canonical return type is never. Generated functions call this only
// when the bridge unexpectedly receives an ok result arm.
func UnexpectedNeverReturn(function string) error {
	return fmt.Errorf("BAML never-returning function %q returned successfully", function)
}
