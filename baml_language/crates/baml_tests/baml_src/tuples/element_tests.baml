// A pattern's element is tested, not assumed: an element of another type than
// the pattern asks for falls through to the next arm, for every container
// whose declared type does not already say what it holds.

interface EtHasValue {
    mut v: int | string,
}

class EtBox {
    mut v: int | string,

    implements EtHasValue {
        v as v,
    }
}

function et_unknown_tuple(v: unknown) -> string {
    match (v) {
        (borrow _a: string, borrow _b: int) => "string,int",
        (borrow _a: int, borrow _b: int) => "int,int",
        (borrow _a: float, borrow _b: bool) => "float,bool",
        _ => "other",
    }
}

function et_literal_then_type(v: unknown) -> string {
    match (v) {
        (1, borrow _b: int) => "one",
        ("x", _) => "x",
        _ => "other",
    }
}

function et_generic_tuple<T>(v: T) -> string {
    match (v) {
        (borrow _x: int, borrow _y: int) => "int,int",
        (borrow _x: string, _) => "string,_",
        _ => "other",
    }
}

function et_union_list(v: (int | string | float)[]) -> string {
    match (v) {
        [borrow _x: int] => "int",
        [borrow _x: string] => "string",
        [borrow _x: float, ..] => "float..",
        _ => "other",
    }
}

function et_unknown_list(v: unknown) -> string {
    match (v) {
        [borrow _x: int, borrow _y: int] => "int,int",
        [borrow _x: string, ..] => "string..",
        _ => "other",
    }
}

function et_interface_field(v: EtHasValue) -> string {
    match (v) {
        EtHasValue { v: borrow _x: int } => "int",
        EtHasValue { v: borrow _x: string } => "string",
    }
}

function et_sum(v: unknown) -> int {
    match (v) {
        (borrow a: int, borrow b: int) => a * 10 + b,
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
    own pair = et_spread_slots(("s", 7));
    assert.equal(pair.a, 7);
    assert.equal(pair.b, "s")
}

// A value whose declared type already is what the pattern asks for is not
// tested for it; what the type leaves open still is.

type EtInts = int[];

function et_alias_list(xs: EtInts) -> int {
    match (xs) {
        [borrow a: int, ..] => a,
        _ => 0,
    }
}

function et_nullable_list(xs: int[] | null) -> int {
    match (xs) {
        [borrow a: int, ..] => a,
        _ => -1,
    }
}

function et_class_field(b: EtBox) -> int {
    match (b) {
        EtBox { v: borrow n: int } => n,
        _ => 0,
    }
}

function et_class_union(b: EtBox | EtPair) -> int {
    match (b) {
        EtBox { v: borrow n: int } => n,
        EtPair { a: borrow a } => 100 + a,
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
    own xs = [1];
    xs[n]
}

// A panic is not in the declared error type, so a caught value is tested.
function et_caught(n: int) -> int {
    et_risky(n) catch_all_panics (e) {
        EtErr { code: own c: int } => c + 1000,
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
        borrow n: int if (n > 10) => "big",
        borrow n: int => "int",
        borrow s: string => s,
        borrow f: float => "float",
    }
}

function et_generic_bind<T>(own v: unknown, own or: T) -> T {
    match (own v) {
        own x: T => x,
        _ => or,
    }
}

function et_loop_binds(vs: (int | string)[]) -> int {
    own total = 0;
    for (borrow v in vs) {
        total += match (v) {
            borrow n: int => n,
            borrow s: string => s.length() * 100,
        };
    }
    total
}

function et_list_bind(v: unknown) -> int {
    match (v) {
        borrow xs: int[] => xs.length(),
        borrow s: string => s.length() * 100,
        borrow t: int | float => -2,
        _ => -1,
    }
}

// The bound value is the one tested, whatever the guard does to its source.
function et_guard_changes_source(own b: EtBox) -> int {
    own clear = (mut box: EtBox) -> bool {
        box.v = "gone";
        true
    };
    match (b) {
        EtBox { v: borrow n: int } if (clear(mut b)) => n,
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
    implements baml.Clone {}
}

class EtTwo {
    s: string,
    implements baml.Clone {}
}

// The last arm follows from both slots at once, so no one slot shows it.
function et_last_arm(p: (EtOne | EtTwo, EtOne | EtTwo)) -> string {
    match (p) {
        (borrow a: EtOne, borrow b: EtOne) => a.n.to_string() + b.n.to_string(),
        (borrow a: EtTwo, _) => a.s,
        (borrow a: EtOne, borrow b: EtTwo) => a.n.to_string() + b.s,
    }
}

test "the_last_arm_binds_both_slots" {
    own one = EtOne { n: 1 };
    own two = EtTwo { s: "b" };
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
        ("f", borrow f) => f(2),
        ("n", borrow n) => n + 1,
        ("s", borrow s) => s.length(),
    }
}

function te_tag_last(t: ((int, int), "i") | ((string, string), "s")) -> string {
    match (t) {
        ((borrow a, borrow b), "i") => `${a + b}`,
        ((borrow a, borrow b), "s") => a + b,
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
        [borrow a: string, borrow b] => a + b,
        [borrow a, .., borrow b: int] => `${a}-${b}`,
        _ => "other",
    }
}

test "a_test_of_one_part_decides_the_others" {
    own f: ("f", (int) -> int throws never) = ("f", te_double);
    own n: ("n", int) = ("n", 2);
    own s: ("s", string) = ("s", "four");
    assert.equal([te_tagged(f), te_tagged(n), te_tagged(s)], [4, 3, 4]);
    assert.equal([te_is_tagged(n), te_is_tagged(s)], [3, 4]);
    own i: ((int, int), "i") = ((1, 2), "i");
    own t: ((string, string), "s") = (("a", "b"), "s");
    assert.equal([te_tag_last(i), te_tag_last(t)], ["3", "ab"]);
    assert.equal(te_list_of_either(["a", "b"]), "ab");
    assert.equal(te_list_of_either([1, 2, 3]), "1-3");
    assert.equal(te_list_of_either(["a"]), "other")
}

function te_rest(own xs: (int | string)[] | int[]) -> (int | string)[] {
    match (own xs) {
        [own first: int, ..own rest] => rest,
        _ => [],
    }
}

test "the_rest_of_a_list_is_a_new_list_of_its_own_type" {
    own ints: int[] = [1, 2, 3];
    own rest = te_rest(ints.clone());
    rest.push("z");
    assert.equal(rest, [2, 3, "z"]);
    own held: unknown = rest;
    assert.is_true(!(held is int[]));
    assert.is_true(held is (int | string)[]);
    assert.equal(ints, [1, 2, 3])
}

// The two list arms take every list, so the last arm is for a string.
function te_list_then_type(xs: int[] | string) -> string {
    match (xs) {
        [borrow head, ..] => `starts with ${head}`,
        [] => "empty",
        borrow s: string => s,
    }
}

type TeTree = int | TeTree[]

function te_any_list_then_rest(t: TeTree) -> string {
    match (t) {
        [..] => "list",
        borrow leaf => `leaf ${leaf}`,
    }
}

interface TeNamed {
    function name(self) -> string throws never
}

class TeDog {
    n: string
}

implement TeNamed for TeDog {
    function name(self) -> string {
        self.n
    }
}

function te_interface_then_type(x: TeDog | int) -> string {
    match (x) {
        borrow named: TeNamed => named.name(),
        borrow i: int => `int ${i}`,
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
