// An impl over a union of twelve array members cannot be matched by trying
// every way to pair members up (12! ways): when the remaining members cannot be
// paired, the search must end promptly.

interface LuFixed {}
interface LuGeneric {}
interface LuTwoMaps {}
interface LuBoundBefore {}
interface LuBoundInside {}
interface LuSameTwice {}
class LuHolder<T> {}
class LuPair<A, B> {}
class LuC0 {}
class LuC1 {}
class LuC2 {}
class LuC3 {}
class LuC4 {}
class LuC5 {}
class LuC6 {}
class LuC7 {}
class LuC8 {}
class LuC9 {}
class LuC10 {}
class LuC11 {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> LuFixed for LuHolder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, int>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, U> LuGeneric for LuHolder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, U[]>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, U, V> LuTwoMaps for LuHolder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, U[]> | map<string, V[]>> {}
implements<U, T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> LuBoundBefore for LuPair<U, T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, U>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> LuBoundInside for LuHolder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, T0>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, U> LuSameTwice for LuHolder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | (U, U)> {}
type LuPairWrong = LuPair<int, LuC0[] | LuC1[] | LuC2[] | LuC3[] | LuC4[] | LuC5[] | LuC6[] | LuC7[] | LuC8[] | LuC9[] | LuC10[] | LuC11[] | map<string, bool>>
type LuPairRight = LuPair<bool, LuC0[] | LuC1[] | LuC2[] | LuC3[] | LuC4[] | LuC5[] | LuC6[] | LuC7[] | LuC8[] | LuC9[] | LuC10[] | LuC11[] | map<string, bool>>
type LuTwoTypes = LuHolder<LuC0[] | LuC1[] | LuC2[] | LuC3[] | LuC4[] | LuC5[] | LuC6[] | LuC7[] | LuC8[] | LuC9[] | LuC10[] | LuC11[] | (int, string)>
type LuOneMap = LuHolder<LuC0[] | LuC1[] | LuC2[] | LuC3[] | LuC4[] | LuC5[] | LuC6[] | LuC7[] | LuC8[] | LuC9[] | LuC10[] | LuC11[] | map<string, bool>>
type LuListMap = LuHolder<LuC0[] | LuC1[] | LuC2[] | LuC3[] | LuC4[] | LuC5[] | LuC6[] | LuC7[] | LuC8[] | LuC9[] | LuC10[] | LuC11[] | map<string, bool[]>>
type LuListMapAndInt = LuHolder<LuC0[] | LuC1[] | LuC2[] | LuC3[] | LuC4[] | LuC5[] | LuC6[] | LuC7[] | LuC8[] | LuC9[] | LuC10[] | LuC11[] | map<string, bool[]> | int>

test "fixed_map_member_does_not_match_a_different_map" {
    assert.is_true(!reflect.Type.of<LuOneMap>().implements(reflect.Type.of<LuFixed>()))
}

test "generic_map_member_needs_a_list_value" {
    assert.is_true(!reflect.Type.of<LuOneMap>().implements(reflect.Type.of<LuGeneric>()));
    assert.is_true(reflect.Type.of<LuListMap>().implements(reflect.Type.of<LuGeneric>()))
}

test "two_map_members_cannot_pair_with_one_map_and_an_int" {
    assert.is_true(!reflect.Type.of<LuListMapAndInt>().implements(reflect.Type.of<LuTwoMaps>()))
}

test "type_parameter_bound_before_the_union_is_checked" {
    assert.is_true(!reflect.Type.of<LuPairWrong>().implements(reflect.Type.of<LuBoundBefore>()));
    assert.is_true(reflect.Type.of<LuPairRight>().implements(reflect.Type.of<LuBoundBefore>()))
}

test "type_parameter_bound_inside_the_union_is_checked" {
    assert.is_true(!reflect.Type.of<LuOneMap>().implements(reflect.Type.of<LuBoundInside>()))
}

test "one_type_parameter_used_twice_must_be_one_type" {
    assert.is_true(!reflect.Type.of<LuTwoTypes>().implements(reflect.Type.of<LuSameTwice>()))
}
