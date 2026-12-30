// Tests for `reflect.Type.of<T>()` inside generic functions.
//
// Converted from crates/baml_tests/tests/reflect_type_of_generic.rs.
//
// In this namespace (reflect_type_of_generic), class User becomes
// "reflect_type_of_generic.User". Primitive types (int, string) remain
// unqualified. The Rust tests assert bare names like "User" because they
// run in a flat source layout with package "user" and no namespace.
//
// Each body is lifted into a top-level helper function to avoid the
// test-block local-boxing VM bug (especially for closures and instances).

class User { name: string }

// ─── Bare-T tests ─────────────────────────────────────────────────────────────

function describe<T>() -> string {
    reflect.Type.of<T>().to_string()
}

function describe_user_fn() -> string {
    describe<User>()
}

test "describe_user_returns_user" {
    assert.equal(describe_user_fn(), "reflect_type_of_generic.User")
}

function describe_int_fn() -> string {
    describe<int>()
}

test "describe_int_returns_int" {
    assert.equal(describe_int_fn(), "int")
}

function describe_string_fn() -> string {
    describe<string>()
}

test "describe_string_returns_string" {
    assert.equal(describe_string_fn(), "string")
}

// ─── Composite template tests ─────────────────────────────────────────────────

function array_of<T>() -> reflect.Type {
    reflect.Type.of<T[]>()
}

function array_of_user_to_string_fn() -> string {
    array_of<User>().to_string()
}

test "array_of_user_to_string" {
    assert.equal(array_of_user_to_string_fn(), "reflect_type_of_generic.User[]")
}

function array_of_int_fn() -> string {
    array_of<int>().to_string()
}

test "array_of_int_to_string" {
    assert.equal(array_of_int_fn(), "int[]")
}

// ─── Equality tests ───────────────────────────────────────────────────────────

function described_type<T>() -> reflect.Type {
    reflect.Type.of<T>()
}

function described_type_eq_concrete_fn() -> bool {
    described_type<User>() == User.type()
}

test "described_type_eq_concrete" {
    assert.is_true(described_type_eq_concrete_fn())
}

function described_type_neq_different_fn() -> bool {
    described_type<int>() == User.type()
}

test "described_type_neq_different" {
    assert.is_true(!described_type_neq_different_fn())
}

// ─── Closure captures type args ───────────────────────────────────────────────

function make_describer<T>() -> () -> string throws never {
    return () -> string { reflect.Type.of<T>().to_string() }
}

function closure_captures_type_arg_user_fn() -> string {
    let f = make_describer<User>();
    f()
}

test "closure_captures_type_arg_user" {
    assert.equal(closure_captures_type_arg_user_fn(), "reflect_type_of_generic.User")
}

function closure_captures_type_arg_int_fn() -> string {
    let f = make_describer<int>();
    f()
}

test "closure_captures_type_arg_int" {
    assert.equal(closure_captures_type_arg_int_fn(), "int")
}

// ─── Forwarding chain tests ───────────────────────────────────────────────────

function fwd<T>() -> reflect.Type {
    described_type<T>()
}

function fwd_user_eq_reflect_type_of_user_fn() -> bool {
    fwd<User>() == User.type()
}

test "fwd_user_eq_reflect_type_of_user" {
    assert.is_true(fwd_user_eq_reflect_type_of_user_fn())
}

function fwd_int_neq_user_fn() -> bool {
    fwd<int>() == User.type()
}

test "fwd_int_neq_user" {
    assert.is_true(!fwd_int_neq_user_fn())
}

function level1<T>() -> reflect.Type {
    reflect.Type.of<T>()
}

function level2<T>() -> reflect.Type {
    level1<T>()
}

function level3<T>() -> reflect.Type {
    level2<T>()
}

function three_level_forwarding_eq_concrete_fn() -> bool {
    level3<User>() == User.type()
}

test "three_level_forwarding_eq_concrete" {
    assert.is_true(three_level_forwarding_eq_concrete_fn())
}

function level1_str<T>() -> string {
    reflect.Type.of<T>().to_string()
}

function level2_str<T>() -> string {
    level1_str<T>()
}

function level3_str<T>() -> string {
    level2_str<T>()
}

function three_level_forwarding_to_string_fn() -> string {
    level3_str<int>()
}

test "three_level_forwarding_to_string" {
    assert.equal(three_level_forwarding_to_string_fn(), "int")
}

// ─── Closure capturing composite type ─────────────────────────────────────────

function make_array_describer<T>() -> () -> string throws never {
    return () -> string { reflect.Type.of<T[]>().to_string() }
}

function closure_captures_type_arg_array_of_user_fn() -> string {
    let f = make_array_describer<User>();
    f()
}

test "closure_captures_type_arg_array_of_user" {
    assert.equal(closure_captures_type_arg_array_of_user_fn(), "reflect_type_of_generic.User[]")
}

function make_opt_describer<T>() -> () -> string throws never {
    return () -> string { reflect.Type.of<T?>().to_string() }
}

function closure_captures_type_arg_optional_of_int_fn() -> string {
    let f = make_opt_describer<int>();
    f()
}

test "closure_captures_type_arg_optional_of_int" {
    assert.equal(closure_captures_type_arg_optional_of_int_fn(), "int | null")
}

// ─── Depth-3 method-call paths ────────────────────────────────────────────────

class Box<T> {
    value: T

    function describe(self) -> string {
        reflect.Type.of<T>().to_string()
    }
}

class Holder {
    box: Box<int>
}

function type_of_depth3_path_in_method_fn() -> string {
    let h: Holder = Holder { box: Box<int> { value: 42 } };
    h.box.describe()
}

test "type_of_depth3_path_in_method" {
    assert.equal(type_of_depth3_path_in_method_fn(), "int")
}

class Inner<U> {
    v: U

    function name(self) -> string {
        reflect.Type.of<U>().to_string()
    }
}

class Outer<T> {
    inner: Inner<T>

    function outer_describe(self) -> string {
        self.inner.name()
    }
}

function type_of_depth3_picks_inner_type_param_fn() -> string {
    let o: Outer<int> = Outer<int> { inner: Inner<int> { v: 7 } };
    o.outer_describe()
}

test "type_of_depth3_picks_inner_type_param" {
    assert.equal(type_of_depth3_picks_inner_type_param_fn(), "int")
}

class InnerShow<U> {
    v: U

    function show(self) -> string {
        reflect.Type.of<U>().to_string()
    }
}

class HolderStr<T> {
    inner: InnerShow<T>

    function delegate(self) -> string {
        self.inner.show()
    }
}

function type_of_self_field_method_depth3_fn() -> string {
    let h: HolderStr<string> = HolderStr<string> { inner: InnerShow<string> { v: "x" } };
    h.delegate()
}

test "type_of_self_field_method_depth3" {
    assert.equal(type_of_self_field_method_depth3_fn(), "string")
}

class Leaf<T> {
    v: T

    function describe(self) -> string {
        reflect.Type.of<T>().to_string()
    }
}

class Mid {
    leaf: Leaf<int>
}

class Root {
    mid: Mid
}

function type_of_depth4_path_picks_prefix_class_args_fn() -> string {
    let r: Root = Root { mid: Mid { leaf: Leaf<int> { v: 1 } } };
    r.mid.leaf.describe()
}

test "type_of_depth4_path_picks_prefix_class_args" {
    assert.equal(type_of_depth4_path_picks_prefix_class_args_fn(), "int")
}

// ─── Many type arguments ──────────────────────────────────────────────────────

// The runtime caches a type built from up to 8 type arguments. These build one
// from 8 (the most it caches), 9 and 10, inside closures called from an array
// so that the optimizer cannot build the type at compile time. The second
// closure differs from the others in the last type argument alone.

class Eight<A, B, C, D, E, F, G, H> {}

function make_eight_describer<A, B, C, D, E, F, G, H>() -> () -> string throws never {
    return () -> string { reflect.Type.of<Eight<A, B, C, D, E, F, G, H>>().to_string() }
}

function eight_type_args_fn() -> string[] {
    let describers = [
        make_eight_describer<int, string, bool, float, int, string, bool, float>(),
        make_eight_describer<int, string, bool, float, int, string, bool, User>(),
        make_eight_describer<int, string, bool, float, int, string, bool, float>(),
    ];
    describers.map((describe) -> { describe() })
}

test "eight_type_args" {
    assert.equal(eight_type_args_fn(), [
        "reflect_type_of_generic.Eight<int, string, bool, float, int, string, bool, float>",
        "reflect_type_of_generic.Eight<int, string, bool, float, int, string, bool, reflect_type_of_generic.User>",
        "reflect_type_of_generic.Eight<int, string, bool, float, int, string, bool, float>",
    ])
}

class Nine<A, B, C, D, E, F, G, H, I> {}

function make_nine_describer<A, B, C, D, E, F, G, H, I>() -> () -> string throws never {
    return () -> string { reflect.Type.of<Nine<A, B, C, D, E, F, G, H, I>>().to_string() }
}

function nine_type_args_fn() -> string[] {
    let describers = [
        make_nine_describer<int, string, bool, float, int, string, bool, float, int>(),
        make_nine_describer<int, string, bool, float, int, string, bool, float, User>(),
        make_nine_describer<int, string, bool, float, int, string, bool, float, int>(),
    ];
    describers.map((describe) -> { describe() })
}

test "nine_type_args" {
    assert.equal(nine_type_args_fn(), [
        "reflect_type_of_generic.Nine<int, string, bool, float, int, string, bool, float, int>",
        "reflect_type_of_generic.Nine<int, string, bool, float, int, string, bool, float, reflect_type_of_generic.User>",
        "reflect_type_of_generic.Nine<int, string, bool, float, int, string, bool, float, int>",
    ])
}

class Ten<A, B, C, D, E, F, G, H, I, J> {}

function make_ten_describer<A, B, C, D, E, F, G, H, I, J>() -> () -> string throws never {
    return () -> string { reflect.Type.of<Ten<A, B, C, D, E, F, G, H, I, J>>().to_string() }
}

function ten_type_args_fn() -> string[] {
    let describers = [
        make_ten_describer<int, string, bool, float, int, string, bool, float, int, string>(),
        make_ten_describer<int, string, bool, float, int, string, bool, float, int, User>(),
        make_ten_describer<int, string, bool, float, int, string, bool, float, int, string>(),
    ];
    describers.map((describe) -> { describe() })
}

test "ten_type_args" {
    assert.equal(ten_type_args_fn(), [
        "reflect_type_of_generic.Ten<int, string, bool, float, int, string, bool, float, int, string>",
        "reflect_type_of_generic.Ten<int, string, bool, float, int, string, bool, float, int, reflect_type_of_generic.User>",
        "reflect_type_of_generic.Ten<int, string, bool, float, int, string, bool, float, int, string>",
    ])
}

// `==` and `to_string` find an implementation that covers only some
// instantiations of a class (here `Last = int`) while the program runs. That
// implementation can have any number of type parameters: 16 fit the space the
// runtime sets aside, 17 do not.

class Sixteen<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, Last> {
    n: int
}

implements<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> baml.ops.Equals for Sixteen<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, int> {
    function eq(self, other: Self) -> bool {
        reflect.Type.of<T16>().to_string() == "float"
    }

    function hash(self, state: baml.hash.Hasher) -> void {
        0.hash(state)
    }
}

implements<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> baml.ToString for Sixteen<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, int> {
    function to_string(self) -> string {
        reflect.Type.of<T1>().to_string() + "," + reflect.Type.of<T16>().to_string()
    }
}

function sixteen_box(n: int) -> Sixteen<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float, int> {
    Sixteen<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float, int> { n: n }
}

test "sixteen_type_args_in_a_conditional_implementation" {
    assert.is_true([sixteen_box(1)] == [sixteen_box(2)]);
    assert.equal(`${[sixteen_box(1)]}`, "[int,float]")
}

class Seventeen<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, Last> {
    n: int
}

implements<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> baml.ops.Equals for Seventeen<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, int> {
    function eq(self, other: Self) -> bool {
        reflect.Type.of<T17>().to_string() == "int"
    }

    function hash(self, state: baml.hash.Hasher) -> void {
        0.hash(state)
    }
}

implements<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> baml.ToString for Seventeen<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, int> {
    function to_string(self) -> string {
        reflect.Type.of<T1>().to_string() + "," + reflect.Type.of<T17>().to_string()
    }
}

function seventeen_box(n: int) -> Seventeen<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float, int, int> {
    Seventeen<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float, int, int> { n: n }
}

test "seventeen_type_args_in_a_conditional_implementation" {
    assert.is_true([seventeen_box(1)] == [seventeen_box(2)]);
    assert.equal(`${[seventeen_box(1)]}`, "[int,int]")
}
