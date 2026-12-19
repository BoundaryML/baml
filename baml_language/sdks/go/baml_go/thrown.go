package baml_go

import (
	"errors"
	"fmt"
	"reflect"
	"runtime"
	"strconv"

	"github.com/boundaryml/baml-go/internal/cffi"
)

type ThrownValue[T any] struct {
	Value T
}

func (thrown *ThrownValue[T]) Error() string {
	return fmt.Sprintf("BAML value thrown by a host callable: %v", thrown.Value)
}

func (thrown *ThrownValue[T]) thrownGoType() reflect.Type {
	return reflect.TypeFor[T]()
}

func Throw[T any](value T) error {
	return &ThrownValue[T]{Value: value}
}

type thrownByCallback interface {
	error
	thrownGoType() reflect.Type
}

func HostCallableError[T any](err error, encode func(T) Input) (Input, error) {
	if thrown, ok := err.(*ThrownValue[T]); ok {
		return Input{}, &hostCallThrow{value: encode(thrown.Value)}
	}
	return Input{}, err
}

type hostCallThrow struct {
	value Input
}

func (*hostCallThrow) Error() string { return "BAML value thrown by a host callable" }

type errorPayload struct {
	value *cffi.BamlOutboundValue
	owner *resultOwner
}

type bamlErrorCarrier interface {
	error
	bamlError() *BamlError
}

func (failure *BamlError) bamlError() *BamlError { return failure }

type bridgeFaultError interface {
	error
	bridgeFault()
}

func (*wireDepthError) bridgeFault()    {}
func (*classNestingError) bridgeFault() {}
func (*nestingCapError) bridgeFault()   {}
func (*handleCloneError) bridgeFault()  {}
func (*forwardFault) bridgeFault()      {}

func isBridgeFault(err error) bool {
	var fault bridgeFaultError
	return errors.As(err, &fault)
}

type nestingCapError struct {
	what  string
	path  string
	limit int
}

func (err *nestingCapError) Error() string {
	return fmt.Sprintf("encode %s at %s: nesting exceeds %d levels (deeper than the wire carries, or a cycle)", err.what, err.path, err.limit)
}

type handleCloneError struct {
	what string
	err  error
}

func (err *handleCloneError) Error() string {
	return fmt.Sprintf("clone BAML %s handle for input: %v", err.what, err.err)
}

func (err *handleCloneError) Unwrap() error { return err.err }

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

type forwardFault struct {
	err error
}

func (fault *forwardFault) Error() string {
	return fmt.Sprintf("the value the engine sent cannot be sent back: %v", fault.err)
}

func (fault *forwardFault) Unwrap() error { return fault.err }

func (payload *errorPayload) forwardInput() Input {
	return Input{deferred: &inputEncoder{encode: func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		encoded, err := outboundToInbound(payload.value, transaction)
		runtime.KeepAlive(payload.owner)
		if err != nil {
			return nil, &forwardFault{err: err}
		}
		return encoded, nil
	}}}
}

func outboundToInbound(value *cffi.BamlOutboundValue, transaction *inputTransaction) (*cffi.InboundValue, error) {
	if value == nil {
		return nil, errors.New("thrown value is empty")
	}
	switch item := value.Value.(type) {
	case nil, *cffi.BamlOutboundValue_NullValue:
		return &cffi.InboundValue{}, nil
	case *cffi.BamlOutboundValue_StringValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_StringValue{StringValue: item.StringValue}}, nil
	case *cffi.BamlOutboundValue_IntValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_IntValue{IntValue: item.IntValue}}, nil
	case *cffi.BamlOutboundValue_FloatValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_FloatValue{FloatValue: item.FloatValue}}, nil
	case *cffi.BamlOutboundValue_BoolValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_BoolValue{BoolValue: item.BoolValue}}, nil
	case *cffi.BamlOutboundValue_BigintValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_BigintValue{BigintValue: item.BigintValue}}, nil
	case *cffi.BamlOutboundValue_Uint8ArrayValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_Uint8ArrayValue{
			Uint8ArrayValue: append([]byte(nil), item.Uint8ArrayValue...),
		}}, nil
	case *cffi.BamlOutboundValue_LiteralValue:
		return literalToInbound(item.LiteralValue)
	case *cffi.BamlOutboundValue_EnumValue:
		if item.EnumValue == nil {
			return nil, errors.New("thrown enum value is empty")
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_EnumValue{EnumValue: &cffi.InboundEnumValue{
			Name: item.EnumValue.GetName(), Value: item.EnumValue.GetValue(),
		}}}, nil
	case *cffi.BamlOutboundValue_UnionVariantValue:
		return outboundToInbound(item.UnionVariantValue.GetValue(), transaction)
	case *cffi.BamlOutboundValue_ListValue:
		list := item.ListValue
		if list == nil {
			return nil, errors.New("thrown list value is empty")
		}
		stated, err := annotationStatement(ListBAMLType(BAMLType{value: list.GetItemType()}).value)
		if err != nil {
			return nil, fmt.Errorf("list: %w", err)
		}
		values := make([]*cffi.InboundValue, len(list.GetItems()))
		for index, element := range list.GetItems() {
			if values[index], err = outboundToInbound(element, transaction); err != nil {
				return nil, fmt.Errorf("[%d]: %w", index, err)
			}
		}
		return &cffi.InboundValue{ValueType: stated, Value: &cffi.InboundValue_ListValue{
			ListValue: &cffi.InboundListValue{Values: values},
		}}, nil
	case *cffi.BamlOutboundValue_TupleValue:
		tuple := item.TupleValue
		if tuple == nil {
			return nil, errors.New("thrown tuple value is empty")
		}
		arity, ok := tupleArity(BAMLType{value: tuple.GetTupleType()})
		if !ok {
			return nil, errors.New("tuple: the engine sent no tuple type annotation")
		}
		if arity != len(tuple.GetItems()) {
			return nil, fmt.Errorf("tuple: annotation of arity %d beside %d slots", arity, len(tuple.GetItems()))
		}
		stated, err := annotationStatement(tuple.GetTupleType())
		if err != nil {
			return nil, fmt.Errorf("tuple: %w", err)
		}
		values := make([]*cffi.InboundValue, len(tuple.GetItems()))
		for index, element := range tuple.GetItems() {
			if values[index], err = outboundToInbound(element, transaction); err != nil {
				return nil, fmt.Errorf("[%d]: %w", index, err)
			}
		}
		return &cffi.InboundValue{ValueType: stated, Value: &cffi.InboundValue_ListValue{
			ListValue: &cffi.InboundListValue{Values: values},
		}}, nil
	case *cffi.BamlOutboundValue_MapValue:
		mapValue := item.MapValue
		if mapValue == nil {
			return nil, errors.New("thrown map value is empty")
		}
		stated, err := annotationStatement(MapBAMLType(
			BAMLType{value: mapValue.GetKeyType()},
			BAMLType{value: mapValue.GetValueType()},
		).value)
		if err != nil {
			return nil, fmt.Errorf("map: %w", err)
		}
		entries, err := outboundEntriesToInbound(mapValue.GetEntries(), transaction)
		if err != nil {
			return nil, err
		}
		return &cffi.InboundValue{ValueType: stated, Value: &cffi.InboundValue_MapValue{
			MapValue: &cffi.InboundMapValue{Entries: entries},
		}}, nil
	case *cffi.BamlOutboundValue_ClassValue:
		class := item.ClassValue
		if class == nil {
			return nil, errors.New("thrown class value is empty")
		}
		stated, err := annotationStatement(&cffi.BamlTy{Ty: &cffi.BamlTy_ClassTy{ClassTy: &cffi.BamlTyClass{
			Head:     &cffi.BamlTyClass_Name{Name: class.GetName()},
			TypeArgs: class.GetTypeArgs(),
		}}})
		if err != nil {
			return nil, fmt.Errorf("class %q: %w", class.GetName(), err)
		}
		fields, err := outboundEntriesToInbound(class.GetFields(), transaction)
		if err != nil {
			return nil, fmt.Errorf("class %q%w", class.GetName(), err)
		}
		return &cffi.InboundValue{ValueType: stated, Value: &cffi.InboundValue_ClassValue{
			ClassValue: &cffi.InboundClassValue{Fields: fields},
		}}, nil
	case *cffi.BamlOutboundValue_HandleValue:
		return handleToInbound(item.HandleValue, transaction)
	case *cffi.BamlOutboundValue_MediaValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_MediaValue{MediaValue: item.MediaValue}}, nil
	case *cffi.BamlOutboundValue_PromptAstValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_PromptAstValue{PromptAstValue: item.PromptAstValue}}, nil
	case *cffi.BamlOutboundValue_TyValue:
		if err := validateBAMLType(item.TyValue, typeStated); err != nil {
			return nil, fmt.Errorf("type value: %w", err)
		}
		stated, err := repointLiveHeads(item.TyValue, func(key uint64) (uint64, error) {
			return cloneForInput(transaction, key, "runtime declaration")
		})
		if err != nil {
			return nil, err
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_TyValue{TyValue: stated}}, nil
	default:
		return nil, fmt.Errorf("thrown value arm %T has no inbound form", item)
	}
}

func outboundEntriesToInbound(entries []*cffi.BamlOutboundMapEntry, transaction *inputTransaction) ([]*cffi.InboundMapEntry, error) {
	encoded := make([]*cffi.InboundMapEntry, len(entries))
	for index, entry := range entries {
		value, err := outboundToInbound(entry.GetValue(), transaction)
		if err != nil {
			return nil, fmt.Errorf(".%s: %w", entry.GetKey(), err)
		}
		encoded[index] = &cffi.InboundMapEntry{
			Key:   &cffi.InboundMapEntry_StringKey{StringKey: entry.GetKey()},
			Value: value,
		}
	}
	return encoded, nil
}

func literalToInbound(literal *cffi.BamlLiteralValue) (*cffi.InboundValue, error) {
	switch item := literal.GetLiteral().(type) {
	case *cffi.BamlLiteralValue_StringValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_StringValue{StringValue: item.StringValue}}, nil
	case *cffi.BamlLiteralValue_IntValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_IntValue{IntValue: item.IntValue}}, nil
	case *cffi.BamlLiteralValue_BigintValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_BigintValue{BigintValue: item.BigintValue}}, nil
	case *cffi.BamlLiteralValue_FloatValue:
		float, err := strconv.ParseFloat(item.FloatValue, 64)
		if err != nil {
			return nil, fmt.Errorf("thrown float literal %q: %w", item.FloatValue, err)
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_FloatValue{FloatValue: float}}, nil
	case *cffi.BamlLiteralValue_BoolValue:
		return &cffi.InboundValue{Value: &cffi.InboundValue_BoolValue{BoolValue: item.BoolValue}}, nil
	default:
		return nil, fmt.Errorf("thrown literal arm %T has no inbound form", item)
	}
}

func handleToInbound(handle *cffi.BamlOutboundHandle, transaction *inputTransaction) (*cffi.InboundValue, error) {
	if handle == nil || handle.GetKey() == 0 {
		return nil, errors.New("thrown handle is empty")
	}
	switch handle.GetHandleType() {
	case cffi.BamlHandleType_HOST_VALUE_OPAQUE:
		if err := resendHostKey(transaction, handle.GetKey()); err != nil {
			return nil, err
		}
		return hostValueInput(handle.GetKey(), handle.GetHandleType()), nil
	case cffi.BamlHandleType_HOST_VALUE_CALLABLE:
		stated, err := annotationStatement(handle.GetTy())
		if err != nil {
			return nil, fmt.Errorf("host callable: %w", err)
		}
		if err := resendHostKey(transaction, handle.GetKey()); err != nil {
			return nil, err
		}
		value := hostValueInput(handle.GetKey(), handle.GetHandleType())
		value.ValueType = stated
		return value, nil
	default:
		cloned, err := cloneForInput(transaction, handle.GetKey(), "thrown value's")
		if err != nil {
			return nil, err
		}
		return &cffi.InboundValue{Value: &cffi.InboundValue_Handle{Handle: &cffi.BamlHandle{
			Key: cloned, HandleType: handle.GetHandleType(),
		}}}, nil
	}
}

func resendHostKey(transaction *inputTransaction, key uint64) error {
	if transaction == nil {
		return errors.New("a host key is sent only within a call's input transaction")
	}
	if err := retainHostValue(key); err != nil {
		return err
	}
	transaction.ownHostValue(key)
	return nil
}

func annotationStatement(ty *cffi.BamlTy) (*cffi.BamlTy, error) {
	if ty == nil {
		return nil, errors.New("the engine sent no type annotation")
	}
	if err := validateBAMLType(ty, typeStated); err != nil {
		return nil, fmt.Errorf("cannot state the type the engine annotated: %w", err)
	}
	if len(liveHeadKeys(ty)) != 0 {
		return nil, errors.New("cannot state the type the engine annotated: it names a run-time declaration")
	}
	return ty, nil
}
