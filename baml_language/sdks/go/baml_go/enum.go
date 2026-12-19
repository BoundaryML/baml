package baml_go

import (
	"fmt"

	"github.com/boundaryml/baml-go/internal/cffi"
)

func Enum(name string, value string, variants ...string) Input {
	if name == "" {
		return Input{err: fmt.Errorf("BAML enum name is empty")}
	}
	if !containsEnumVariant(variants, value) {
		return Input{err: fmt.Errorf("invalid BAML enum %q variant %q", name, value)}
	}
	return Input{value: &cffi.InboundValue{Value: &cffi.InboundValue_EnumValue{
		EnumValue: &cffi.InboundEnumValue{Name: name, Value: value},
	}}}
}

func (value Value) Enum(name string, variants ...string) (string, error) {
	unwrapped, err := value.unwrapUnionVariants()
	if err != nil {
		return "", err
	}
	value = unwrapped
	if value.value == nil {
		return "", fmt.Errorf("BAML value is uninitialized")
	}
	item, ok := value.value.Value.(*cffi.BamlOutboundValue_EnumValue)
	if !ok || item.EnumValue == nil {
		return "", fmt.Errorf("expected BAML enum %q, got %T", name, value.value.Value)
	}
	if item.EnumValue.Name != name {
		return "", fmt.Errorf("expected BAML enum %q, got %q", name, item.EnumValue.Name)
	}
	if item.EnumValue.IsDynamic {
		return "", fmt.Errorf(
			"BAML enum %q returned dynamic variant %q for a closed enum",
			name,
			item.EnumValue.Value,
		)
	}
	if !containsEnumVariant(variants, item.EnumValue.Value) {
		return "", fmt.Errorf(
			"BAML enum %q returned unknown variant %q",
			name,
			item.EnumValue.Value,
		)
	}
	return item.EnumValue.Value, nil
}

func containsEnumVariant(variants []string, value string) bool {
	for _, variant := range variants {
		if value == variant {
			return true
		}
	}
	return false
}
