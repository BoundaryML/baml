// A generic impl on a function type matches by unifying the parameter and
// return types, whatever the required parameter is called.

interface GfMarker {}
class GfHolder<F> {}
implements<T> GfMarker for GfHolder<(x: T, a?: T) -> T[] throws never> {}
type GfGeneric = GfHolder<(y: string, a?: string) -> string[] throws never>

test "generic_function_type_impl_matches" {
    assert.is_true(reflect.Type.of<GfGeneric>().implements(reflect.Type.of<GfMarker>()))
}
