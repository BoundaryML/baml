package baml_go

type OptionalArg[T any] struct {
	value T
	set   bool
}

func NewOptionalArg[T any](value T) OptionalArg[T] {
	return OptionalArg[T]{value: value, set: true}
}

func (argument OptionalArg[T]) Get() (T, bool) {
	return argument.value, argument.set
}

func (argument OptionalArg[T]) IsSet() bool {
	return argument.set
}

func (argument OptionalArg[T]) Or(fallback T) T {
	if argument.set {
		return argument.value
	}
	return fallback
}
