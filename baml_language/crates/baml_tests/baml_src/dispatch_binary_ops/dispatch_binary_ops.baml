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
        borrow d: DbVec2 => `${d.x},${d.y}`,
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
    own v1 = DbVec2 { x: 10, y: 20 };
    own v2 = DbVec2 { x: 5, y: 7 };
    assert.equal(db_render(baml.ops.__dispatch_binary(0, v1, v2)), "15,27");
    assert.equal(db_render(baml.ops.__dispatch_binary(0, v1, 10)), "20,30")
}

test "operator_plus_picks_the_impl_by_right_hand_type" {
    own v1 = DbVec2 { x: 10, y: 20 };
    own v2 = DbVec2 { x: 5, y: 7 };
    own by_vec = v1 + v2;
    own by_int = v1 + 10;
    assert.equal(by_vec, DbVec2 { x: 15, y: 27 });
    assert.equal(by_int, DbVec2 { x: 20, y: 30 })
}

test "unknown_error_renders_its_message_and_wraps_context" {
    own plain = baml.errors.UnknownError.from<int>("boom");
    own wrapped = baml.errors.UnknownError.with_message<int>("boom", "step 1");
    assert.equal(plain.to_string(), "UnknownError: boom");
    assert.equal(wrapped.to_string(), "UnknownError: step 1: boom")
}

function db_known_int() -> bool {
    own kept = baml.errors.UnknownError.from<int>(42);
    match (kept) {
        borrow n: int => n == 42,
        _ => false,
    }
}

test "unknown_error_from_a_known_type_is_the_value" {
    assert.is_true(db_known_int())
}

test "json_parse_reads_a_bool_field" {
    own parsed = baml.json.parse("{\"ok\":true}");
    own seen = match (parsed) {
        borrow m: map<string, baml.json.json> => match (m.get("ok")) {
            borrow b: bool => b,
            _ => false,
        },
        _ => false,
    };
    assert.is_true(seen)
}

test "sys_argv_is_callable" {
    own args = baml.sys.argv();
    assert.is_true(args.length() >= 0)
}
