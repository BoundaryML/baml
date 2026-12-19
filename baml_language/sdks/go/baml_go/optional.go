package baml_go

import "math/big"

func Optional[T any](value *T, encode func(T) Input) Input {
	if value == nil {
		return NullInput(Null{})
	}
	return encode(*value)
}

func OptionalEncoder[T any](encode func(T) Input) func(*T) Input {
	return func(value *T) Input { return Optional(value, encode) }
}

func OptionalBigInt(value *big.Int) Input {
	if value == nil {
		return NullInput(Null{})
	}
	return BigInt(value)
}

func DecodeOptional[T any](value Value, decode func(Value) (T, error)) (*T, error) {
	isNull, err := value.isNull()
	if err != nil || isNull {
		return nil, err
	}
	decoded, err := decode(value)
	if err != nil {
		return nil, err
	}
	return &decoded, nil
}

func OptionalDecoder[T any](decode func(Value) (T, error)) func(Value) (*T, error) {
	return func(value Value) (*T, error) { return DecodeOptional(value, decode) }
}

func DecodeOptionalBigInt(value Value) (*big.Int, error) {
	isNull, err := value.isNull()
	if err != nil || isNull {
		return nil, err
	}
	return value.BigInt()
}

func DecodeField[T any](class ClassValue, name string, decode func(Value) (T, error)) (T, error) {
	field, err := class.Field(name)
	if err != nil {
		var zero T
		return zero, err
	}
	decoded, err := decode(field)
	return decoded, classFieldError(class.name, name, err)
}

func DecodeOptionalField[T any](class ClassValue, name string, decode func(Value) (T, error)) (*T, error) {
	field, err := class.Field(name)
	if err != nil {
		return nil, err
	}
	decoded, err := DecodeOptional(field, decode)
	return decoded, classFieldError(class.name, name, err)
}

func DecodeOptionalBigIntField(class ClassValue, name string) (*big.Int, error) {
	field, err := class.Field(name)
	if err != nil {
		return nil, err
	}
	decoded, err := DecodeOptionalBigInt(field)
	return decoded, classFieldError(class.name, name, err)
}
