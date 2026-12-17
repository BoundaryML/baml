// A binding made by one member of a union constrains the others.

interface UbOrdered {}
class UbHolder<T> {}
// The list decides that `T` is `string`. Looking at the tuple alone, `T` could
// just as well be `int`, which must not rule the tuple out.
implements<T, U> UbOrdered for UbHolder<T[] | (T | U, T)> {}

test "binding_from_one_member_constrains_another" {
    assert.is_true(reflect.Type.of<UbHolder<string[] | (int | string, string)>>().implements(reflect.Type.of<UbOrdered>()))
}
