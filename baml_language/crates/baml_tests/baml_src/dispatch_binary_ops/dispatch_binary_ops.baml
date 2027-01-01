// Direct calls to `baml.ops.__dispatch_binary`, and a class that implements
// `Add` for more than one right-hand type.

class DbVec2 {
    x: int,
    y: int,
}

implement baml.ops.Add<DbVec2> for DbVec2 {
    type Output = DbVec2;
    function add(self, rhs: DbVec2) -> DbVec2 throws never {
        DbVec2 {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

implement baml.ops.Add<int> for DbVec2 {
    type Output = DbVec2;
    function add(self, rhs: int) -> DbVec2 throws never {
        DbVec2 {
            x: self.x + rhs,
            y: self.y + rhs,
        }
    }
}

function db_render(v: unknown) -> string {
    match (v) {
        let d: DbVec2 => `${d.x},${d.y}`,
        _ => "not a DbVec2",
    }
}

test "dispatch_binary_on_primitives" {
    assert.equal(baml.ops.__dispatch_binary(0, 10, 32), 42);
    assert.equal(baml.ops.__dispatch_binary(1, 50, 8), 42);
    assert.equal(baml.ops.__dispatch_binary(0, 1.5, 2), 3.5);
    assert.equal(baml.ops.__dispatch_binary(0, 10n, 32), 42n);
    assert.equal(baml.ops.__dispatch_binary(0, "a", "b"), "ab");
    assert.equal(baml.ops.__dispatch_binary(8, 1, 5), 32)
}

test "dispatch_binary_picks_the_impl_by_right_hand_type" {
    let v1 = DbVec2 { x: 10, y: 20 };
    let v2 = DbVec2 { x: 5, y: 7 };
    assert.equal(db_render(baml.ops.__dispatch_binary(0, v1, v2)), "15,27");
    assert.equal(db_render(baml.ops.__dispatch_binary(0, v1, 10)), "20,30")
}

test "operator_plus_picks_the_impl_by_right_hand_type" {
    let v1 = DbVec2 { x: 10, y: 20 };
    let v2 = DbVec2 { x: 5, y: 7 };
    let by_vec = v1 + v2;
    let by_int = v1 + 10;
    assert.equal(by_vec, DbVec2 { x: 15, y: 27 });
    assert.equal(by_int, DbVec2 { x: 20, y: 30 })
}

test "unknown_error_renders_its_message_and_wraps_context" {
    let plain = baml.errors.UnknownError.from<int>("boom");
    let wrapped = baml.errors.UnknownError.with_message<int>("boom", "step 1");
    assert.equal(plain.to_string(), "UnknownError: boom");
    assert.equal(wrapped.to_string(), "UnknownError: step 1: boom")
}

function db_known_int() -> bool {
    let kept = baml.errors.UnknownError.from<int>(42);
    match (kept) {
        let n: int => n == 42,
        _ => false,
    }
}

test "unknown_error_from_a_known_type_is_the_value" {
    assert.is_true(db_known_int())
}

test "json_parse_reads_a_bool_field" {
    let parsed = baml.json.parse("{\"ok\":true}");
    let seen = match (parsed) {
        let m: map<string, baml.json.json> => match (m.get("ok")) {
            let b: bool => b,
            _ => false,
        },
        _ => false,
    };
    assert.is_true(seen)
}

test "sys_argv_is_callable" {
    let args = baml.sys.argv();
    assert.is_true(args.length() >= 0)
}

class GenericAcc<T> { items: T[] }

implement<T> baml.ops.Add<GenericAcc<T>> for GenericAcc<T> {
    type Output = string;
    function add(self, rhs: GenericAcc<T>) -> string throws never {
        reflect.Type.of<T>().to_string()
    }
}

class AddsAnything { n: int }

implement<T extends baml.Concrete> baml.ops.Add<T> for AddsAnything {
    type Output = string;
    function add(self, rhs: T) -> string throws never {
        reflect.Type.of<T>().to_string()
    }
}

test "a dynamically dispatched operator passes a generic impl its type arguments" {
    let a = GenericAcc<int> { items: [1] };
    let sum = match (baml.ops.__dispatch_binary(0, a, a)) { let s: string => s, _ => "?" };
    assert.equal(sum, "int")
    let f = (x: int) -> int { x };
    assert.equal(AddsAnything { n: 1 } + f, reflect.Type.of_value(f).to_string())
}

class WideAcc<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> { n: int }

implement<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> baml.ops.Add<WideAcc<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>> for WideAcc<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> {
    type Output = string;
    function add(self, rhs: WideAcc<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>) -> string throws never {
        reflect.Type.of<T1>().to_string() + " " + reflect.Type.of<T17>().to_string()
    }
}

test "a dynamically dispatched operator passes all 17 type arguments" {
    let a = WideAcc<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float, string> { n: 1 };
    let sum = match (baml.ops.__dispatch_binary(0, a, a)) { let s: string => s, _ => "?" };
    assert.equal(sum, "int string")
}

class AddsFunctions { n: int }

implement baml.ops.Add<(int) -> int throws never> for AddsFunctions {
    type Output = string;
    function add(self, rhs: (int) -> int throws never) -> string throws never {
        "int"
    }
}

implement baml.ops.Add<(int) -> int | string throws never> for AddsFunctions {
    type Output = int;
    function add(self, rhs: (int) -> int | string throws never) -> int throws never {
        41
    }
}

interface HoldsConcrete {
    type Item extends baml.Concrete;
    function item(self) -> Self.Item throws never
}

class HoldsFunction {
    f: (int) -> int | string throws never

    implements HoldsConcrete {
        type Item = (int) -> int | string throws never;
        function item(self) -> (int) -> int | string throws never throws never {
            self.f
        }
    }
}

function add_held<T extends HoldsConcrete>(holder: T) -> string {
    AddsAnything { n: 1 } + holder.item()
}

// The closure's own type is `(int) -> int`, which has another implementation
// with another `Output` than the type it is used at.
test "an operator picks the impl by the type its right operand is used at" {
    let f: (int) -> int | string throws never = (x: int) -> int throws never { x };
    let sum = AddsFunctions { n: 1 } + f;
    assert.equal(sum + 1, 42)
    assert.equal(AddsFunctions { n: 1 } + ((x: int) -> int throws never { x }), "int")
    assert.equal(AddsAnything { n: 1 } + f, "(int) -> int | string throws never")
    assert.equal(add_held(HoldsFunction { f: f }), "(int) -> int | string throws never")
}
