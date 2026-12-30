package baml_go

import (
	"fmt"
	"slices"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// encodeInputs encodes inputs in name order under one transaction, which it
// rolls back when any of them fails to encode.
func encodeInputs(inputs map[string]Input) (map[string]*cffi.InboundValue, *inputTransaction, error) {
	names := make([]string, 0, len(inputs))
	for name := range inputs {
		names = append(names, name)
	}
	slices.Sort(names)

	transaction := &inputTransaction{}
	encoded := make(map[string]*cffi.InboundValue, len(inputs))
	for _, name := range names {
		value, err := inputs[name].encodeValue(transaction)
		if err != nil {
			transaction.rollback()
			return nil, nil, fmt.Errorf("input %q: %w", name, err)
		}
		encoded[name] = value
	}
	return encoded, transaction, nil
}

// ownedValue wraps wire in a Value that owns the handles it carries.
func ownedValue(wire *cffi.BamlOutboundValue) Value {
	return Value{value: wire, owner: ownOutboundHandles(wire)}
}
