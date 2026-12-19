package baml_go

import (
	"errors"
	"fmt"
	"runtime"
	"sync"

	"github.com/boundaryml/baml-go/internal/cffi"
)

type HostValue struct {
	cell *hostValueCell
}

type hostValueCell struct {
	value any
	mu    sync.Mutex
	key uint64
}

func NewHostValue(value any) HostValue {
	return HostValue{cell: &hostValueCell{value: value}}
}

func registerHostCell(value any) (*hostValueCell, uint64) {
	cell := &hostValueCell{value: value}
	cell.key = registerHostObject(cell)
	return cell, cell.key
}

func (value HostValue) Value() any {
	if value.cell == nil {
		return nil
	}
	return value.cell.value
}

func (value HostValue) Equal(other HostValue) bool {
	return value.cell == other.cell
}

func HostValueInput(value HostValue) Input {
	if value.cell == nil {
		return InvalidInput("uninitialized BAML host value")
	}
	cell := value.cell
	return Input{deferred: &inputEncoder{encode: func(transaction *inputTransaction) (*cffi.InboundValue, error) {
		if transaction == nil {
			return nil, errors.New("BAML host value requires an input transaction")
		}
		cell.mu.Lock()
		defer cell.mu.Unlock()
		if cell.key == 0 || retainHostValue(cell.key) != nil {
			cell.key = registerHostObject(cell)
		}
		transaction.ownHostValue(cell.key)
		return hostValueInput(cell.key, cffi.BamlHandleType_HOST_VALUE_OPAQUE), nil
	}}}
}

func (value HostValue) BAMLInput() Input { return HostValueInput(value) }

func (HostValue) BAMLType() BAMLType { return HostValueBAMLType() }

func HostValueBAMLType() BAMLType { return ClassBAMLType("baml.host.Value") }

func (value Value) HostValue() (HostValue, error) {
	unwrapped, err := value.unwrapUnionVariants()
	if err != nil {
		return HostValue{}, err
	}
	value = unwrapped
	if value.value == nil {
		return HostValue{}, fmt.Errorf("BAML value is uninitialized")
	}
	encoded, ok := value.value.Value.(*cffi.BamlOutboundValue_HandleValue)
	if !ok || encoded.HandleValue == nil {
		return HostValue{}, fmt.Errorf("expected a BAML host value handle, got %T", value.value.Value)
	}
	handle := encoded.HandleValue
	if handle.HandleType != cffi.BamlHandleType_HOST_VALUE_OPAQUE {
		return HostValue{}, fmt.Errorf("BAML returned handle type %d for a host value, expected %d", handle.HandleType, cffi.BamlHandleType_HOST_VALUE_OPAQUE)
	}
	object, live := lookupHostObject(handle.Key)
	runtime.KeepAlive(value.owner)
	cell, isCell := object.(*hostValueCell)
	if handle.Key == 0 || !live || !isCell {
		return HostValue{}, fmt.Errorf("BAML returned host value %d, which this process does not hold", handle.Key)
	}
	return HostValue{cell: cell}, nil
}
