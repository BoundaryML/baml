// A blanket impl covers the types with one run-time representation. A union or
// `never` is not one, so neither satisfies a bound, statically or at run time.

interface BsAny {
    function bs_hi(self) -> string throws never;
}

implement<T> BsAny for T {
    function bs_hi(self) -> string throws never {
        "hi"
    }
}

interface BsList {
    function bs_size(self) -> int throws never;
}

implement<T extends BsAny> BsList for T[] {
    function bs_size(self) -> int throws never {
        self.length()
    }
}

type BsTree = int | BsTree[];

function bs_implements(t: reflect.Type) -> bool throws never {
    t.implements(reflect.Type.of<BsAny>())
}

test "a_blanket_impl_does_not_cover_unions_or_never" {
    assert.is_true(!bs_implements(reflect.Type.of<int | string>()));
    assert.is_true(!bs_implements(reflect.Type.of<int?>()));
    assert.is_true(!bs_implements(reflect.Type.of<never>()));
    assert.is_true(!bs_implements(reflect.Type.of<BsTree>()))
}

test "a_blanket_impl_covers_concrete_types_and_unions_equal_to_one" {
    assert.is_true(bs_implements(reflect.Type.of<int>()));
    assert.is_true(bs_implements(reflect.Type.of<5>()));
    assert.is_true(bs_implements(reflect.Type.of<int | 1>()));
    assert.is_true(bs_implements(reflect.Type.of<true | false>()))
}

test "a_list_of_a_union_does_not_meet_a_bound_on_its_element" {
    let mixed: unknown = [1, "a"];
    let ints: unknown = [1, 2];
    assert.is_true(!(mixed is BsList));
    assert.is_true(ints is BsList)
}
