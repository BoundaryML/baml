// Virtual calls whose callee takes its own type arguments: through a plain
// class, a generic class, an interface default, `Self`, and an impl on a
// non-class type.

interface BoxOp {
    function id<T>(self, own x: T) -> T throws never
    function is_match<T>(self, x: unknown) -> bool throws never
    function default_is_match<T>(self, x: unknown) -> bool throws never {
        x is T
    }
    function is_self(self, x: unknown) -> bool throws never {
        x is Self
    }
}

class PlainOp {
    tag: string,

    implements BoxOp {
        function id<T>(self, own x: T) -> T throws never {
            x
        }

        function is_match<T>(self, x: unknown) -> bool throws never {
            x is T
        }
    }
}

class GenOp<A> {
    item: A,

    implements BoxOp {
        function id<T>(self, own x: T) -> T throws never {
            x
        }

        function is_match<T>(self, x: unknown) -> bool throws never {
            (self.item is A) && (x is T)
        }
    }
}

interface ElemCheck {
    function check_elem_and_arg<T>(self, elem: unknown, arg: unknown) -> bool throws never
    function is_same_container(self, other: unknown) -> bool throws never {
        other is Self
    }
}

implement<A> ElemCheck for A[] {
    function check_elem_and_arg<T>(self, elem: unknown, arg: unknown) -> bool throws never {
        (elem is A) && (arg is T)
    }
}

function vt_call_concrete(op: BoxOp, same: unknown, diff: unknown) -> string throws never {
    own s = op.id<string>("hello");
    own n = op.id<int>(42);
    own m1 = op.is_match<string>("ok");
    own m2 = op.is_match<int>("ok");
    own d1 = op.default_is_match<int>(99);
    own d2 = op.default_is_match<string>(99);
    own self1 = op.is_self(same);
    own self2 = op.is_self(diff);
    `${s},${n},${m1},${m2},${d1},${d2},${self1},${self2}`
}

function vt_forward_id<U>(op: BoxOp, own x: U) -> U throws never {
    op.id<U>(own x)
}

function vt_forward_check<U>(op: BoxOp, x: unknown) -> bool throws never {
    op.is_match<U>(x)
}

function vt_forward_default_check<U>(op: BoxOp, x: unknown) -> bool throws never {
    op.default_is_match<U>(x)
}

function vt_check_container<U>(c: ElemCheck, elem: unknown, arg: unknown, same: unknown, diff: unknown) -> string throws never {
    own a = c.check_elem_and_arg<U>(elem, arg);
    own b = c.check_elem_and_arg<bool>(elem, arg);
    own s1 = c.is_same_container(same);
    own s2 = c.is_same_container(diff);
    `${a},${b},${s1},${s2}`
}

test "iterator_default_methods_make_virtual_calls_with_type_args" {
    own m: map<string, int> = { "a": 10, "b": 20, "c": 30 };
    assert.equal(m.keys().collect().join(","), "a,b,c");
    assert.equal(m.values().collect(), [10, 20, 30]);
    assert.equal(m.keys().map((k) -> { k + "!" }).collect().join(","), "a!,b!,c!")
}

test "plain_class_impl_with_concrete_type_args" {
    own plain = PlainOp { tag: "p" };
    own other_plain = PlainOp { tag: "p2" };
    own gen = GenOp<int> { item: 7 };
    assert.equal(
        vt_call_concrete(plain, other_plain, gen),
        "hello,42,true,false,true,false,true,false"
    )
}

test "generic_class_impl_with_concrete_type_args" {
    own plain = PlainOp { tag: "p" };
    own gen = GenOp<int> { item: 7 };
    own other_gen = GenOp<int> { item: 8 };
    assert.equal(
        vt_call_concrete(gen, other_gen, plain),
        "hello,42,true,false,true,false,true,false"
    )
}

test "type_args_forwarded_from_the_caller" {
    own plain = PlainOp { tag: "p" };
    own gen = GenOp<int> { item: 7 };
    assert.equal(vt_forward_id<string>(plain, "fwd"), "fwd");
    assert.equal(vt_forward_id<int>(gen, 123), 123);
    assert.is_true(vt_forward_check<string>(plain, "abc"));
    assert.is_true(!vt_forward_check<int>(plain, "abc"));
    assert.is_true(vt_forward_check<string>(gen, "xyz"));
    assert.is_true(!vt_forward_check<int>(gen, "xyz"));
    assert.is_true(vt_forward_default_check<int>(plain, 5));
    assert.is_true(!vt_forward_default_check<string>(gen, 5))
}

test "impl_on_an_array_type_unifies_the_element_type" {
    own ints: int[] = [1, 2];
    own strs: string[] = ["a", "b"];
    assert.equal(vt_check_container<string>(ints, 42, "ok", [3, 4], ["z"]), "true,false,true,false");
    assert.equal(vt_check_container<int>(strs, "hi", 99, ["c"], [5]), "true,false,true,false");
    assert.equal(vt_check_container<string>(ints, "not_int", "ok", [3], ["z"]), "false,false,true,false")
}
