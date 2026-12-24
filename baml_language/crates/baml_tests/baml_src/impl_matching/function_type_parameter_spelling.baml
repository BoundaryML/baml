// An `implements` on a function type ignores the names of required parameters
// and the order of optional ones, but not the names of optional ones.

interface FnMarker {}
class FnHolder<F> {}
implements FnMarker for FnHolder<(x: int, a?: int, b?: string) -> int throws never> {}
implements FnMarker for FnHolder<() -> unknown throws never> {}
type FnSwapped = FnHolder<(y: int, b?: string, a?: int) -> int throws never>
type FnWrong = FnHolder<(y: int, c?: string, a?: int) -> int throws never>
type FnKnown = FnHolder<() -> int throws never>
type FnUnknown = FnHolder<() -> unknown throws never>

function fn_implements(t: reflect.Type) -> bool throws never {
    t.implements(reflect.Type.of<FnMarker>())
}

test "required_parameter_spelling_and_optional_order_are_ignored" {
    assert.is_true(fn_implements(reflect.Type.of<FnSwapped>()))
}

test "different_optional_parameter_name_does_not_match" {
    assert.is_true(!fn_implements(reflect.Type.of<FnWrong>()))
}

test "return_type_must_match" {
    assert.is_true(!fn_implements(reflect.Type.of<FnKnown>()));
    assert.is_true(fn_implements(reflect.Type.of<FnUnknown>()))
}
