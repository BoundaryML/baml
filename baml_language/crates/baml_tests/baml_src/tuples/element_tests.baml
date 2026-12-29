// A pattern's element is tested, not assumed: an element of another type than
// the pattern asks for falls through to the next arm, for every container
// whose declared type does not already say what it holds.

interface EtHasValue {
    v: int | string,
}

class EtBox {
    v: int | string,

    implements EtHasValue {
        v as v,
    }
}

function et_unknown_tuple(v: unknown) -> string {
    match (v) {
        (let _a: string, let _b: int) => "string,int",
        (let _a: int, let _b: int) => "int,int",
        (let _a: float, let _b: bool) => "float,bool",
        _ => "other",
    }
}

function et_literal_then_type(v: unknown) -> string {
    match (v) {
        (1, let _b: int) => "one",
        ("x", _) => "x",
        _ => "other",
    }
}

function et_generic_tuple<T>(v: T) -> string {
    match (v) {
        (let _x: int, let _y: int) => "int,int",
        (let _x: string, _) => "string,_",
        _ => "other",
    }
}

function et_union_list(v: (int | string | float)[]) -> string {
    match (v) {
        [let _x: int] => "int",
        [let _x: string] => "string",
        [let _x: float, ..] => "float..",
        _ => "other",
    }
}

function et_unknown_list(v: unknown) -> string {
    match (v) {
        [let _x: int, let _y: int] => "int,int",
        [let _x: string, ..] => "string..",
        _ => "other",
    }
}

function et_interface_field(v: EtHasValue) -> string {
    match (v) {
        EtHasValue { v: let _x: int } => "int",
        EtHasValue { v: let _x: string } => "string",
    }
}

function et_sum(v: unknown) -> int {
    match (v) {
        (let a: int, let b: int) => a * 10 + b,
        _ => -1,
    }
}

class EtPair {
    a: int,
    b: string,
}

function et_spread_slots(t: (string, int)) -> EtPair {
    EtPair { a: t.1, b: t.0 }
}

test "tuple_element_types_are_tested" {
    assert.equal(et_unknown_tuple(("a", 1)), "string,int");
    assert.equal(et_unknown_tuple((1, 2)), "int,int");
    assert.equal(et_unknown_tuple((1.5, true)), "float,bool");
    assert.equal(et_unknown_tuple(("a", "b")), "other");
    assert.equal(et_unknown_tuple((1, 2, 3)), "other");
    assert.equal(et_literal_then_type((1, 2)), "one");
    assert.equal(et_literal_then_type((1, "z")), "other");
    assert.equal(et_literal_then_type(("x", 2)), "x");
    assert.equal(et_generic_tuple((1, 2)), "int,int");
    assert.equal(et_generic_tuple((1, "s")), "other");
    assert.equal(et_generic_tuple(("s", 1)), "string,_");
    assert.equal(et_generic_tuple((1.5, 1)), "other");
    assert.equal(et_sum((1, 2)), 12);
    assert.equal(et_sum((1, 2.5)), -1)
}

test "list_element_types_are_tested" {
    assert.equal(et_union_list([1]), "int");
    assert.equal(et_union_list(["s"]), "string");
    assert.equal(et_union_list([1.5]), "float..");
    assert.equal(et_union_list(["s", 2]), "other");
    assert.equal(et_unknown_list([1, 2]), "int,int");
    assert.equal(et_unknown_list([1, "s"]), "other");
    assert.equal(et_unknown_list(["s"]), "string..");
    assert.equal(et_unknown_list([1.5, 2.5]), "other")
}

test "interface_field_types_are_tested" {
    assert.equal(et_interface_field(EtBox { v: 1 }), "int");
    assert.equal(et_interface_field(EtBox { v: "s" }), "string")
}

test "tuple_slots_build_a_class" {
    let pair = et_spread_slots(("s", 7));
    assert.equal(pair.a, 7);
    assert.equal(pair.b, "s")
}

// A value whose declared type already is what the pattern asks for is not
// tested for it; what the type leaves open still is.

type EtInts = int[];

function et_alias_list(xs: EtInts) -> int {
    match (xs) {
        [let a: int, ..] => a,
        _ => 0,
    }
}

function et_nullable_list(xs: int[] | null) -> int {
    match (xs) {
        [let a: int, ..] => a,
        _ => -1,
    }
}

function et_class_field(b: EtBox) -> int {
    match (b) {
        EtBox { v: let n: int } => n,
        _ => 0,
    }
}

function et_class_union(b: EtBox | EtPair) -> int {
    match (b) {
        EtBox { v: let n: int } => n,
        EtPair { a: let a } => 100 + a,
        _ => 0,
    }
}

class EtErr {
    code: int,
}

function et_risky(n: int) -> int throws EtErr {
    if (n == 0) {
        throw EtErr { code: 5 };
    };
    let xs = [1];
    xs[n]
}

// A panic is not in the declared error type, so a caught value is tested.
function et_caught(n: int) -> int {
    et_risky(n) catch_all_panics (e) {
        EtErr { code: let c: int } => c + 1000,
        _ => -7,
    }
}

test "declared_types_leave_the_rest_tested" {
    assert.equal(et_alias_list([3, 4]), 3);
    assert.equal(et_alias_list([]), 0);
    assert.equal(et_nullable_list([3]), 3);
    assert.equal(et_nullable_list(null), -1);
    assert.equal(et_class_field(EtBox { v: 7 }), 7);
    assert.equal(et_class_field(EtBox { v: "a" }), 0);
    assert.equal(et_class_union(EtBox { v: 7 }), 7);
    assert.equal(et_class_union(EtBox { v: "a" }), 0);
    assert.equal(et_class_union(EtPair { a: 1, b: "s" }), 101);
    assert.equal(et_caught(0), 1005);
    assert.equal(et_caught(9), -7)
}

// A typed binding holds the value only once its test passed.

function et_bind_or_next(v: int | string | float) -> string {
    match (v) {
        let n: int if (n > 10) => "big",
        let n: int => "int",
        let s: string => s,
        let f: float => "float",
    }
}

function et_generic_bind<T>(v: unknown, or: T) -> T {
    match (v) {
        let x: T => x.clone(),
        _ => or.clone(),
    }
}

function et_loop_binds(vs: (int | string)[]) -> int {
    let total = 0;
    for (let v in vs) {
        total += match (v) {
            let n: int => n,
            let s: string => s.length() * 100,
        };
    }
    total
}

function et_list_bind(v: unknown) -> int {
    match (v) {
        let xs: int[] => xs.length(),
        let s: string => s.length() * 100,
        let t: int | float => -2,
        _ => -1,
    }
}

// The bound value is the one tested, whatever the guard does to its source.
function et_guard_changes_source(move b: EtBox) -> int {
    let clear = () -> bool {
        b.v = "gone";
        true
    };
    match (b) {
        EtBox { v: let n: int } if (clear()) => n,
        _ => -1,
    }
}

test "typed_bindings_hold_the_tested_value" {
    assert.equal(et_bind_or_next(11), "big");
    assert.equal(et_bind_or_next(1), "int");
    assert.equal(et_bind_or_next("s"), "s");
    assert.equal(et_bind_or_next(1.5), "float");
    assert.equal(et_generic_bind<int>(3, 9), 3);
    assert.equal(et_generic_bind<int>("s", 9), 9);
    assert.equal(et_generic_bind<string>("s", "d"), "s");
    assert.equal(et_generic_bind<unknown>("s", 1), "s");
    assert.equal(et_loop_binds([1, "ab", 2, "c"]), 303);
    assert.equal(et_list_bind([1, 2]), 2);
    assert.equal(et_list_bind(["a"]), -1);
    assert.equal(et_list_bind("ab"), 200);
    assert.equal(et_list_bind(1.5), -2);
    assert.equal(et_list_bind(null), -1);
    assert.equal(et_guard_changes_source(EtBox { v: 7 }), 7);
    assert.equal(et_guard_changes_source(EtBox { v: "s" }), -1)
}

class EtOne {
    n: int,
}

class EtTwo {
    s: string,
}

// The last arm follows from both slots at once, so no one slot shows it.
function et_last_arm(p: (EtOne | EtTwo, EtOne | EtTwo)) -> string {
    match (p) {
        (let a: EtOne, let b: EtOne) => a.n.to_string() + b.n.to_string(),
        (let a: EtTwo, _) => a.s,
        (let a: EtOne, let b: EtTwo) => a.n.to_string() + b.s,
    }
}

test "the_last_arm_binds_both_slots" {
    let one = EtOne { n: 1 };
    let two = EtTwo { s: "b" };
    assert.equal(et_last_arm((one.clone(), one.clone())), "11");
    assert.equal(et_last_arm((two.clone(), one.clone())), "b");
    assert.equal(et_last_arm((one, two)), "1b")
}

// Testing one part of a union of tuples or lists decides the types of the
// others. `te_double` is a named function: no test of its type at run time is
// needed, or made.

function te_double(n: int) -> int throws never {
    n * 2
}

function te_tagged(t: ("f", (int) -> int throws never) | ("n", int) | ("s", string)) -> int {
    match (t) {
        ("f", let f) => f(2),
        ("n", let n) => n + 1,
        ("s", let s) => s.length(),
    }
}

function te_tag_last(t: ((int, int), "i") | ((string, string), "s")) -> string {
    match (t) {
        ((let a, let b), "i") => `${a + b}`,
        ((let a, let b), "s") => a + b,
    }
}

function te_is_tagged(t: ("n", int) | ("s", string)) -> int {
    if (t is ("n", _)) {
        t.1 + 1
    } else {
        t.1.length()
    }
}

function te_list_of_either(xs: int[] | string[]) -> string {
    match (xs) {
        [let a: string, let b] => a + b,
        [let a, .., let b: int] => `${a}-${b}`,
        _ => "other",
    }
}

test "a_test_of_one_part_decides_the_others" {
    let f: ("f", (int) -> int throws never) = ("f", te_double);
    let n: ("n", int) = ("n", 2);
    let s: ("s", string) = ("s", "four");
    assert.equal([te_tagged(f), te_tagged(n), te_tagged(s)], [4, 3, 4]);
    assert.equal([te_is_tagged(n), te_is_tagged(s)], [3, 4]);
    let i: ((int, int), "i") = ((1, 2), "i");
    let t: ((string, string), "s") = (("a", "b"), "s");
    assert.equal([te_tag_last(i), te_tag_last(t)], ["3", "ab"]);
    assert.equal(te_list_of_either(["a", "b"]), "ab");
    assert.equal(te_list_of_either([1, 2, 3]), "1-3");
    assert.equal(te_list_of_either(["a"]), "other")
}

function te_rest(xs: (int | string)[] | int[]) -> (int | string)[] {
    match (xs) {
        [let first: int, ..let rest] => rest.clone(),
        _ => [],
    }
}

test "the_rest_of_a_list_is_a_new_list_of_its_own_type" {
    let ints: int[] = [1, 2, 3];
    let rest = te_rest(ints);
    rest.push("z");
    assert.equal(rest, [2, 3, "z"]);
    let held: unknown = rest;
    assert.is_true(!(held is int[]));
    assert.is_true(held is (int | string)[]);
    assert.equal(ints, [1, 2, 3])
}

// The two list arms take every list, so the last arm is for a string.
function te_list_then_type(xs: int[] | string) -> string {
    match (xs) {
        [let head, ..] => `starts with ${head}`,
        [] => "empty",
        let s: string => s,
    }
}

type TeTree = int | TeTree[]

function te_any_list_then_rest(t: TeTree) -> string {
    match (t) {
        [..] => "list",
        let leaf => `leaf ${leaf}`,
    }
}

interface TeNamed {
    function name(self) -> string throws never
}

class TeDog {
    n string
}

implement TeNamed for TeDog {
    function name(self) -> string {
        self.n
    }
}

function te_interface_then_type(x: TeDog | int) -> string {
    match (x) {
        let named: TeNamed => named.name(),
        let i: int => `int ${i}`,
    }
}

test "the_last_arm_takes_what_the_others_leave" {
    assert.equal(
        [te_list_then_type([1]), te_list_then_type([]), te_list_then_type("s")],
        ["starts with 1", "empty", "s"],
    );
    assert.equal([te_any_list_then_rest([5]), te_any_list_then_rest(5)], ["list", "leaf 5"]);
    assert.equal(
        [te_interface_then_type(TeDog { n: "rex" }), te_interface_then_type(2)],
        ["rex", "int 2"],
    )
}
