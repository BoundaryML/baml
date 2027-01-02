// Narrowing reads the VALUES of a type, not only its union members: `bool`
// is `true | false` and an enum is its variants, so a test can rule either
// out. Every form of test (`is`, truthiness, `match`, `if let`, `let ... else`,
// `catch`) proves its facts the same way, and the code after a `match` or a
// `catch` keeps what every completing path agrees on, as it does after an
// `if`. Each function below only compiles with that narrowing.

class NaBox {
    v: int,
}

class NaPair {
    w: int,
}

class NaThird {
    t: int,
}

enum NaColor {
    Red,
    Green,
    Blue,
}

class NaOops {
    m: string,
}

// -- bool and enum values ----------------------------------------------------

function na_bool_is_else(b: bool) -> false {
    if (b is true) {
        return false;
    }
    b
}

function na_bool_match_rest(b: bool) -> false {
    match (b) {
        true => false,
        borrow rest => rest,
    }
}

function na_bool_truthy(b: bool) -> string {
    if (b) {
        own t: true = b;
        return `${t}`;
    }
    own f: false = b;
    `${f}`
}

function na_optional_bool_truthy(b: bool?) -> string {
    if (b) {
        own t: true = b;
        return `${t}`;
    }
    own rest: false | null = b;
    `${rest ?? "null"}`
}

function na_enum_is_else(c: NaColor) -> string {
    if (c is NaColor.Red) {
        return "red";
    }
    own rest: NaColor.Green | NaColor.Blue = c;
    match (rest) {
        NaColor.Green => "green",
        NaColor.Blue => "blue",
    }
}

function na_enum_match_rest(c: NaColor) -> string {
    match (c) {
        NaColor.Red => "red",
        borrow rest => {
            own other: NaColor.Green | NaColor.Blue = rest;
            "other"
        },
    }
}

test "bool_and_enum_values_narrow" {
    assert.equal(na_bool_is_else(true), false);
    assert.equal(na_bool_is_else(false), false);
    assert.equal(na_bool_match_rest(false), false);
    assert.equal(na_bool_truthy(true), "true");
    assert.equal(na_bool_truthy(false), "false");
    assert.equal(na_optional_bool_truthy(true), "true");
    assert.equal(na_optional_bool_truthy(null), "null");
    assert.equal(na_enum_is_else(NaColor.Red), "red");
    assert.equal(na_enum_is_else(NaColor.Blue), "blue");
    assert.equal(na_enum_match_rest(NaColor.Green), "other")
}

// -- the meet of two facts ---------------------------------------------------

function na_conjunction(x: NaBox | NaPair | NaThird) -> int {
    if (x is NaBox | NaPair && x is NaPair | NaThird) {
        return x.w;
    }
    0
}

test "conjunction_meets_both_tests" {
    assert.equal(na_conjunction(NaPair { w: 2 }), 2);
    assert.equal(na_conjunction(NaBox { v: 1 }), 0);
    assert.equal(na_conjunction(NaThird { t: 3 }), 0)
}

// -- match ---------------------------------------------------------------------

// A typed arm is only reached by what the arms before it left.
function na_typed_arm_after_null(x: NaBox | NaPair | null) -> int {
    match (x) {
        null => 0,
        borrow b: NaBox | null => x.v,
        _ => 1,
    }
}

// The code after a match has what every arm that completes agrees on.
function na_after_match(x: NaBox | null) -> int {
    match (x) {
        null => {
            return 0;
        },
        _ => {},
    }
    x.v
}

function na_after_match_assigns(own x: NaBox | NaPair, own fallback: NaBox) -> int {
    match (x) {
        NaBox => {
            x = NaBox { v: x.v };
        },
        NaPair => {
            x = fallback;
        },
    }
    x.v
}

test "match_narrows_arms_and_after" {
    assert.equal(na_typed_arm_after_null(NaBox { v: 5 }), 5);
    assert.equal(na_typed_arm_after_null(NaPair { w: 5 }), 1);
    assert.equal(na_typed_arm_after_null(null), 0);
    assert.equal(na_after_match(NaBox { v: 7 }), 7);
    assert.equal(na_after_match(null), 0);
    assert.equal(na_after_match_assigns(NaPair { w: 1 }, NaBox { v: 9 }), 9);
    assert.equal(na_after_match_assigns(NaBox { v: 3 }, NaBox { v: 9 }), 3)
}

// -- let ... else ------------------------------------------------------------

function na_let_else(x: NaBox | null) -> int {
    borrow b: NaBox = x else {
        return 0;
    };
    b.v + x.v
}

function na_let_else_residual(x: NaBox | NaPair) -> int {
    borrow b: NaBox = x else {
        return x.w;
    };
    b.v
}

test "let_else_narrows_its_initializer" {
    assert.equal(na_let_else(NaBox { v: 4 }), 8);
    assert.equal(na_let_else(null), 0);
    assert.equal(na_let_else_residual(NaPair { w: 6 }), 6);
    assert.equal(na_let_else_residual(NaBox { v: 2 }), 2)
}

// -- catch ---------------------------------------------------------------------

function na_risky(fail: bool) -> int throws NaOops {
    if (fail) {
        throw NaOops { m: "no" };
    }
    1
}

// The base completes only where its own facts hold.
function na_after_catch(x: NaBox | null, fail: bool) -> int {
    own n = {
        if (x == null) {
            return 0;
        }
        na_risky(fail)
    } catch (e) {
        NaOops => {
            return -1;
        },
    };
    x.v + n
}

test "catch_keeps_the_facts_of_completing_paths" {
    assert.equal(na_after_catch(NaBox { v: 10 }, false), 11);
    assert.equal(na_after_catch(NaBox { v: 10 }, true), -1);
    assert.equal(na_after_catch(null, false), 0)
}

class NaOther {
    k: int,
}

function na_risky_two(n: int) -> int throws NaOops | NaOther {
    if (n == 0) {
        throw NaOops { m: "oops" };
    }
    if (n == 1) {
        throw NaOther { k: 1 };
    }
    n
}

// Arms exclude each other: what one arm writes is nothing to another.
function na_catch_sibling_write(own x: NaBox | null, n: int) -> int {
    if (x == null) {
        return 0;
    }
    na_risky_two(n) catch (e) {
        NaOops => x.v,
        NaOther => {
            x = null;
            -1
        },
    }
}

test "catch_arms_do_not_see_each_others_writes" {
    assert.equal(na_catch_sibling_write(NaBox { v: 7 }, 0), 7);
    assert.equal(na_catch_sibling_write(NaBox { v: 7 }, 1), -1);
    assert.equal(na_catch_sibling_write(NaBox { v: 7 }, 5), 5)
}

// -- match guards --------------------------------------------------------------

// A guard runs before the arms after it, not before those above it.
function na_guard_writes_later(x: NaBox | NaPair, own y: NaBox | null, c: bool) -> int {
    if (y == null) {
        return 0;
    }
    match (x) {
        borrow b: NaBox => b.v + y.v,
        _ if ({
            y = null;
            c
        }) =>
            -1,
        _ => -2,
    }
}

test "a_guard_only_affects_later_arms" {
    assert.equal(
        na_guard_writes_later(NaBox { v: 1 }, NaBox { v: 4 }, true),
        5,
    );
    assert.equal(
        na_guard_writes_later(NaPair { w: 1 }, NaBox { v: 4 }, true),
        -1,
    );
    assert.equal(
        na_guard_writes_later(NaPair { w: 1 }, NaBox { v: 4 }, false),
        -2,
    )
}

// -- aliases -------------------------------------------------------------------

type NaMaybeBox = NaBox?;

type NaFlag = bool;

type NaLetters = "a" | "b" | null;

// Every test sees through an alias.
function na_alias_null_test(x: NaMaybeBox) -> int {
    if (x == null) {
        return 0;
    }
    x.v
}

function na_alias_truthy(x: NaMaybeBox) -> int {
    if (x) {
        return x.v;
    }
    0
}

function na_alias_bool(f: NaFlag) -> true {
    if (f) {
        return f;
    }
    true
}

function na_alias_literals(s: NaLetters) -> string {
    if (s) {
        return s;
    }
    "none"
}

test "tests_see_through_aliases" {
    assert.equal(na_alias_null_test(NaBox { v: 2 }), 2);
    assert.equal(na_alias_null_test(null), 0);
    assert.equal(na_alias_truthy(NaBox { v: 3 }), 3);
    assert.equal(na_alias_truthy(null), 0);
    assert.equal(na_alias_bool(true), true);
    assert.equal(na_alias_bool(false), true);
    assert.equal(na_alias_literals("a"), "a");
    assert.equal(na_alias_literals(null), "none")
}

// -- bindings of a narrowed bool -------------------------------------------

// A binding of a narrowed `bool` is a `bool`, as a binding of a written
// `true` is.
function na_bool_binding_widens(b: bool) -> bool {
    if (b) {
        own v = b;
        v = false;
        return v;
    }
    b
}

function na_bool_list_widens(b: bool) -> int {
    if (b) {
        own xs = [b];
        xs.push(false);
        return xs.length();
    }
    0
}

test "a_narrowed_bool_binding_widens" {
    assert.equal(na_bool_binding_widens(true), false);
    assert.equal(na_bool_binding_widens(false), false);
    assert.equal(na_bool_list_widens(true), 2)
}

// -- truthiness the MIR verifier proves ------------------------------------

// A branch on a `bool` local proves its value in the one block that reads it.
function na_branch_then(b: bool) -> true {
    if (b) {
        return b;
    }
    true
}

function na_branch_else(b: bool) -> false {
    if (b) {
        return false;
    }
    b
}

function na_while_branch(b: bool) -> true {
    while (b) {
        return b;
    }
    true
}

function na_or_false_side(a: bool, b: bool) -> false {
    if (a || b) {
        return false;
    }
    a
}

// Instances, variants and `0n` decide their truthiness by type.
function na_falsy_drops_instances(x: NaBox | null) -> int {
    if (!x) {
        borrow n: null = x;
        return 0;
    }
    x.v
}

function na_falsy_drops_variants(c: 0 | NaColor) -> int {
    if (!c) {
        own zero: 0 = c;
        return zero;
    }
    1
}

function na_truthy_drops_bigint_zero(x: 0n | NaBox) -> int {
    if (x) {
        borrow b: NaBox = x;
        return b.v;
    }
    -1
}

test "truthiness_narrowings_pass_the_mir_verifier" {
    assert.equal(na_branch_then(true), true);
    assert.equal(na_branch_then(false), true);
    assert.equal(na_branch_else(false), false);
    assert.equal(na_branch_else(true), false);
    assert.equal(na_while_branch(false), true);
    assert.equal(na_while_branch(true), true);
    assert.equal(na_or_false_side(false, false), false);
    assert.equal(na_falsy_drops_instances(null), 0);
    assert.equal(na_falsy_drops_instances(NaBox { v: 6 }), 6);
    assert.equal(na_falsy_drops_variants(0), 0);
    assert.equal(na_falsy_drops_variants(NaColor.Green), 1);
    assert.equal(na_truthy_drops_bigint_zero(0n), -1);
    assert.equal(na_truthy_drops_bigint_zero(NaBox { v: 9 }), 9)
}

// -- enum variants and interfaces --------------------------------------------

interface NaNamed {
    function name(self) -> string throws never;
}

implement NaNamed for NaColor {
    function name(self) -> string {
        "color"
    }
}

function na_variant_named(c: NaColor.Red) -> NaNamed {
    c
}

// A variant implements what its enum does, so a test of the interface takes
// the whole enum.
function na_interface_takes_enum(x: NaColor | int) -> int {
    if (x is NaNamed) {
        return 0;
    }
    x
}

test "variants_implement_what_their_enum_does" {
    assert.equal(na_variant_named(NaColor.Red).name(), "color");
    assert.equal(na_interface_takes_enum(NaColor.Blue), 0);
    assert.equal(na_interface_takes_enum(5), 5)
}

// -- value tests the MIR verifier proves ---------------------------------------

function na_need_false(f: false) -> int {
    0
}

function na_need_three(t: 3) -> int {
    t
}

// `!b` as a value tests `b`.
function na_not_value(b: bool) -> bool {
    !b && na_need_false(b) == 0
}

// A switch on an int tells its literals apart.
function na_int_match_rest(x: 1 | 2 | 3) -> int {
    match (x) {
        1 | 2 => 0,
        borrow rest => na_need_three(rest),
    }
}

test "value_tests_pass_the_mir_verifier" {
    assert.equal(na_not_value(false), true);
    assert.equal(na_not_value(true), false);
    assert.equal(na_int_match_rest(3), 3);
    assert.equal(na_int_match_rest(2), 0)
}

// -- catch arms take values ----------------------------------------------------

function na_throw_color(c: NaColor) -> int throws NaColor {
    throw c;
}

function na_need_green_blue(c: NaColor.Green | NaColor.Blue) -> int {
    2
}

function na_catch_variant_rest(c: NaColor) -> int {
    na_throw_color(c) catch (e) {
        NaColor.Red => 0,
        borrow rest => na_need_green_blue(rest),
    }
}

test "catch_arms_take_values" {
    assert.equal(na_catch_variant_rest(NaColor.Red), 0);
    assert.equal(na_catch_variant_rest(NaColor.Blue), 2)
}

// -- equality with a single value ----------------------------------------------

enum NaOnly {
    Only,
}

// Its `Equals` says any two variants are equal.
enum NaLoose {
    A,
    B,
}

implement baml.ops.Equals for NaLoose {
    function eq(self, other: Self) -> bool throws never {
        true
    }
    function hash(self, state: baml.hash.Hasher) -> void throws never {
        0.hash(state)
    }
}

// `x == S` is the test `x is S`.
function na_eq_bool(b: bool) -> false {
    if (b == true) {
        own t: true = b;
        return false;
    }
    b
}

function na_eq_optional_bool(b: bool?) -> false | null {
    if (true == b) {
        return null;
    }
    b
}

function na_eq_enum(c: NaColor) -> NaColor.Blue {
    if (c == NaColor.Red || c == NaColor.Green) {
        return NaColor.Blue;
    }
    c
}

function na_ne_enum(c: NaColor?) -> NaColor.Red {
    if (c != NaColor.Red) {
        return NaColor.Red;
    }
    c
}

function na_eq_enum_in_union(x: int | NaColor) -> int {
    if (x == NaColor.Red) {
        return 0;
    }
    match (x) {
        borrow i: int => i,
        NaColor.Green => 1,
        NaColor.Blue => 2,
    }
}

function na_eq_string(s: string) -> "a" | "b" {
    if (s == "a") {
        return s;
    }
    "b"
}

function na_eq_int(n: 1 | 2 | 3) -> 2 | 3 {
    if (n == 1) {
        return 2;
    }
    n
}

// No `int` equals a `float`.
function na_eq_mixed_numbers(x: int | float) -> int {
    if (x == 1) {
        return x;
    }
    0
}

// The tested operand is read before the other one writes it.
function na_eq_reads_first(own n: int?, own c: NaColor) -> bool[] {
    own write = () -> NaColor.Red {
        NaColor.Red
    };
    [
        n == {
            n = 5;
            null
        },
        c == {
            c = NaColor.Blue;
            write()
        },
    ]
}

function na_eq_generic<T>(x: T | bool) -> bool {
    if (x == true) {
        borrow t: true = x;
        return t && true;
    }
    false
}

function na_eq_loose(x: NaLoose) -> bool {
    x == NaLoose.A
}

test "equality_with_a_single_value_is_a_test" {
    assert.equal(na_eq_bool(true), false);
    assert.equal(na_eq_bool(false), false);
    assert.equal(na_eq_optional_bool(false), false);
    assert.equal(na_eq_optional_bool(true), null);
    assert.equal(na_eq_enum(NaColor.Green), NaColor.Blue);
    assert.equal(na_eq_enum(NaColor.Blue), NaColor.Blue);
    assert.equal(na_ne_enum(null), NaColor.Red);
    assert.equal(na_ne_enum(NaColor.Red), NaColor.Red);
    assert.equal(na_eq_enum_in_union(7), 7);
    assert.equal(na_eq_enum_in_union(NaColor.Red), 0);
    assert.equal(na_eq_enum_in_union(NaColor.Blue), 2);
    assert.equal(na_eq_string("a"), "a");
    assert.equal(na_eq_string("z"), "b");
    assert.equal(na_eq_int(3), 3);
    assert.equal(na_eq_mixed_numbers(1), 1);
    assert.equal(na_eq_mixed_numbers(1.0), 0);
    assert.equal(na_eq_reads_first(null, NaColor.Red), [true, true]);
    assert.equal(na_eq_reads_first(5, NaColor.Blue), [false, false]);
    assert.equal(na_eq_generic<string>(true), true);
    assert.equal(na_eq_generic<string>("q"), false);
    assert.equal(na_eq_loose(NaLoose.B), true)
}

// -- bindings of a variant -------------------------------------------------------

// A written variant widens to its enum where a written `1` widens to `int`.
function na_variant_binding() -> NaColor {
    own v = NaColor.Red;
    v = NaColor.Blue;
    v
}

function na_variant_join_binding(b: bool) -> NaColor {
    own v = if (b) { NaColor.Red } else { NaColor.Green };
    v = NaColor.Blue;
    v
}

function na_variant_list() -> NaColor[] {
    own xs = [NaColor.Red];
    xs.push(NaColor.Blue);
    xs
}

function na_narrowed_variant_binding(c: NaColor) -> NaColor {
    if (c is NaColor.Red) {
        own v = c;
        v = NaColor.Blue;
        return v;
    }
    c
}

function na_narrowed_int_binding(n: int) -> int {
    if (n is 1) {
        own v = n;
        v = 5;
        return v;
    }
    n
}

// A variant a type names does not widen.
function na_annotated_variants(c: NaColor.Red | NaColor.Green) -> NaColor.Red | NaColor.Green {
    own v = c;
    own read = () -> NaColor.Red | NaColor.Green { v };
    read()
}

test "a_written_variant_widens_in_a_binding" {
    assert.equal(na_variant_binding(), NaColor.Blue);
    assert.equal(na_variant_join_binding(true), NaColor.Blue);
    assert.equal(na_variant_list().length(), 2);
    assert.equal(na_narrowed_variant_binding(NaColor.Red), NaColor.Blue);
    assert.equal(na_narrowed_int_binding(1), 5);
    assert.equal(na_annotated_variants(NaColor.Green), NaColor.Green)
}

// -- an enum of one variant ------------------------------------------------------

// Such an enum and its variant are one type.
function na_only(o: NaOnly) -> NaOnly.Only {
    o
}

function na_only_list(own o: NaOnly[]) -> NaOnly.Only[] {
    o
}

function na_only_rest(o: NaOnly?) -> null {
    if (o is NaOnly.Only) {
        return null;
    }
    o
}

// A variant can be tested for an interface of its enum.
function na_variant_is_interface(c: NaColor.Red) -> int {
    if (c is NaNamed) {
        return c.name().length();
    }
    0
}

test "an_enum_of_one_variant_is_that_variant" {
    assert.equal(na_only(NaOnly.Only), NaOnly.Only);
    assert.equal(na_only_list([NaOnly.Only]).length(), 1);
    assert.equal(na_only_rest(NaOnly.Only), null);
    assert.equal(na_variant_is_interface(NaColor.Red), 5)
}

// -- coverage by shape ---------------------------------------------------------

class NaSwitch {
    on: bool,
}

// No arm takes all of `NaSwitch` by type, but together they cover it, so no
// path skips both assignments.
function na_after_shape_match(g: NaSwitch, own x: NaBox | null) -> int {
    match (g) {
        NaSwitch { on: true } => {
            x = NaBox { v: 1 };
        },
        NaSwitch { on: false } => {
            x = NaBox { v: 2 };
        },
    }
    x.v
}

test "a_match_that_covers_by_shape_does_not_fall_through" {
    assert.equal(na_after_shape_match(NaSwitch { on: true }, null), 1);
    assert.equal(na_after_shape_match(NaSwitch { on: false }, null), 2)
}

// -- equality through an alias -------------------------------------------------

type NaYes = true;

type NaCrimson = NaColor.Red;

type NaNothing = null;

function na_eq_alias_bool(b: bool, yes: NaYes) -> false {
    if (b == yes) {
        return false;
    }
    b
}

function na_eq_alias_variant(c: NaColor, red: NaCrimson) -> int {
    if (red == c) {
        return 0;
    }
    na_need_green_blue(c)
}

function na_eq_alias_null(x: NaBox | null, nothing: NaNothing) -> int {
    if (x != nothing) {
        return x.v;
    }
    0
}

test "equality_sees_through_aliases" {
    assert.equal(na_eq_alias_bool(true, true), false);
    assert.equal(na_eq_alias_bool(false, true), false);
    assert.equal(na_eq_alias_variant(NaColor.Red, NaColor.Red), 0);
    assert.equal(na_eq_alias_variant(NaColor.Blue, NaColor.Red), 2);
    assert.equal(na_eq_alias_null(NaBox { v: 6 }, null), 6);
    assert.equal(na_eq_alias_null(null, null), 0)
}

// -- catch arms that overlap ---------------------------------------------------

function na_throw_color_or_oops(c: NaColor, oops: bool) -> int throws NaColor | NaOops {
    if (oops) {
        throw NaOops { m: "oops" };
    }
    throw c;
}

// The second arm shares only `Green` with what the first one left.
function na_catch_overlapping(c: NaColor) -> int throws never {
    na_throw_color(c) catch (e) {
        NaColor.Red => 0,
        NaColor.Red | NaColor.Green => 1,
        NaColor.Blue => 2,
    }
}

// The first arm is neither inside an error nor around one.
function na_catch_across_errors(c: NaColor, oops: bool) -> int throws never {
    na_throw_color_or_oops(c, oops) catch (e) {
        NaColor.Red | NaOops => 0,
        borrow rest => na_need_green_blue(rest),
    }
}

test "catch_arms_take_the_values_they_share" {
    assert.equal(na_catch_overlapping(NaColor.Red), 0);
    assert.equal(na_catch_overlapping(NaColor.Green), 1);
    assert.equal(na_catch_overlapping(NaColor.Blue), 2);
    assert.equal(na_catch_across_errors(NaColor.Red, false), 0);
    assert.equal(na_catch_across_errors(NaColor.Red, true), 0);
    assert.equal(na_catch_across_errors(NaColor.Blue, false), 2)
}

// -- let-else keeps what was known ---------------------------------------------

// The bound copy widens, the tested local does not.
function na_let_else_keeps_value(own b: bool) -> true {
    b = true;
    own copy = b else {
        return true;
    };
    b
}

// `Blue` was ruled out before the test, so its failure leaves only `Green`.
function na_let_else_rest(c: NaColor) -> int {
    if (c is NaColor.Blue) {
        return 3;
    }
    own red: NaColor.Red = c else {
        own green: NaColor.Green = c;
        return 2;
    };
    1
}

test "let_else_keeps_earlier_facts" {
    assert.equal(na_let_else_keeps_value(false), true);
    assert.equal(na_let_else_rest(NaColor.Red), 1);
    assert.equal(na_let_else_rest(NaColor.Green), 2);
    assert.equal(na_let_else_rest(NaColor.Blue), 3)
}

// -- a pattern test does not pin an assigned value -----------------------------

// `b` holds a fresh `true` after the assignment, so a `let` of it is a `bool`.
// A test that `b` passes says nothing to change that.
function na_fresh_after_is(own b: bool) -> bool {
    b = true;
    if (b is bool) {
        own later = b;
        later = false;
        return later;
    }
    true
}

function na_fresh_after_let_else(own b: bool) -> bool {
    b = true;
    own copy = b else {
        return true;
    };
    own later = b;
    later = false;
    later
}

function na_fresh_in_match_arm(own c: NaColor) -> NaColor {
    c = NaColor.Red;
    match (c) {
        _ => {
            own later = c;
            later = NaColor.Blue;
            later
        },
    }
}

function na_fresh_after_match(own b: bool, n: int) -> bool {
    b = true;
    match (b) {
        borrow same: bool if (n == 1) => {},
        _ => {},
    }
    own later = b;
    later = false;
    later
}

test "a_pattern_test_keeps_an_assigned_value_fresh" {
    assert.equal(na_fresh_after_is(true), false);
    assert.equal(na_fresh_after_let_else(true), false);
    assert.equal(na_fresh_in_match_arm(NaColor.Green), NaColor.Blue);
    assert.equal(na_fresh_after_match(true, 1), false);
    assert.equal(na_fresh_after_match(true, 2), false)
}
