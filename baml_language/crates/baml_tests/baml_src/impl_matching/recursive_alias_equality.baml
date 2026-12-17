// An impl on a recursive alias matches another alias that denotes the same
// recursive set, and not one that denotes a different set.

interface RaMarker {}
class RaHolder<T> {}
type RaTree = int | RaTree[]
type RaSameTree = int | RaSameTree[]
type RaOtherTree = string | RaOtherTree[]
implements RaMarker for RaHolder<RaTree> {}

test "an_equal_recursive_alias_matches" {
    assert.is_true(reflect.Type.of<RaHolder<RaSameTree>>().implements(reflect.Type.of<RaMarker>()))
}

test "a_different_recursive_alias_does_not_match" {
    assert.is_true(!reflect.Type.of<RaHolder<RaOtherTree>>().implements(reflect.Type.of<RaMarker>()))
}
