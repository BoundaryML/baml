// An impl over deeply nested unions matches, and the search terminates.

interface NuDeep {}
class NuHolder<T> {}
implements<T> NuDeep for NuHolder<((((((((((((((((((((((((T)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool> {}

test "deeply_nested_unions_match" {
    assert.is_true(reflect.Type.of<NuHolder<((((((((((((((((((((((((int)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool>>().implements(reflect.Type.of<NuDeep>()))
}
