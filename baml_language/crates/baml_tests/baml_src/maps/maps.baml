// Unified tests for map construction, access, and methods.
//
// Converted from crates/baml_tests/tests/maps.rs.
//
// Map tests that mutate a local map and then read from it require a helper
// function because test-block locals are boxed (VM bug): reading a local
// after m.set(...) would return Object(Any) instead of the concrete int.

// ─── len ─────────────────────────────────────────────────────────────────────

function map_len_helper() -> int {
    own map = {
        "hi": 123,
        "it_works": 456
    };
    map.length()
}

test "len" {
    assert.equal(map_len_helper(), 2)
}

// ─── set returns displaced value ──────────────────────────────────────────────

function map_set_first_insert_main() -> int? {
    own m: map<string, int> = {};
    m.set("a", 1)
}

test "map_set_first_insert_returns_null" {
    assert.equal(map_set_first_insert_main(), null)
}

function map_set_replace_returns_previous_main() -> int? {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    m.set("a", 2)
}

test "map_set_replace_returns_previous" {
    assert.equal(map_set_replace_returns_previous_main(), 1)
}

function map_set_then_get_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.set("a", 2);
    m.get("a") ?? -1
}

test "map_set_then_get_reads_latest" {
    assert.equal(map_set_then_get_main(), 2)
}

function map_set_grows_length_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.set("b", 2);
    own _ = m.set("c", 3);
    m.length()
}

test "map_set_grows_length" {
    assert.equal(map_set_grows_length_main(), 3)
}

function map_set_replace_preserves_length_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.set("a", 2);
    own _ = m.set("a", 3);
    m.length()
}

test "map_set_replace_preserves_length" {
    assert.equal(map_set_replace_preserves_length_main(), 1)
}

// ─── delete ───────────────────────────────────────────────────────────────────

function map_delete_returns_previous_main() -> int? {
    own m: map<string, int> = {};
    own _ = m.set("a", 42);
    m.delete("a")
}

test "map_delete_returns_previous" {
    assert.equal(map_delete_returns_previous_main(), 42)
}

function map_delete_absent_main() -> int? {
    own m: map<string, int> = {};
    m.delete("missing")
}

test "map_delete_absent_returns_null" {
    assert.equal(map_delete_absent_main(), null)
}

function map_delete_already_deleted_main() -> int? {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.delete("a");
    m.delete("a")
}

test "map_delete_already_deleted_returns_null" {
    assert.equal(map_delete_already_deleted_main(), null)
}

function map_delete_shrinks_length_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.set("b", 2);
    own _ = m.delete("a");
    m.length()
}

test "map_delete_shrinks_length" {
    assert.equal(map_delete_shrinks_length_main(), 1)
}

function map_delete_does_not_affect_other_keys_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.set("b", 2);
    own _ = m.delete("a");
    m.get("b") ?? -1
}

test "map_delete_does_not_affect_other_keys" {
    assert.equal(map_delete_does_not_affect_other_keys_main(), 2)
}

// ─── get_or_insert ────────────────────────────────────────────────────────────

function map_get_or_insert_inserts_when_absent_main() -> int {
    own m: map<string, int> = {};
    m.get_or_insert("k", 10)
}

test "map_get_or_insert_inserts_when_absent" {
    assert.equal(map_get_or_insert_inserts_when_absent_main(), 10)
}

function map_get_or_insert_returns_existing_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("k", 1);
    m.get_or_insert("k", 99)
}

test "map_get_or_insert_returns_existing_when_present" {
    assert.equal(map_get_or_insert_returns_existing_main(), 1)
}

function map_get_or_insert_does_not_overwrite_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("k", 1);
    own _ = m.get_or_insert("k", 99);
    m.get("k") ?? -1
}

test "map_get_or_insert_does_not_overwrite" {
    assert.equal(map_get_or_insert_does_not_overwrite_main(), 1)
}

function map_get_or_insert_persists_main() -> int {
    own m: map<string, int> = {};
    own _ = m.get_or_insert("k", 7);
    m.get("k") ?? -1
}

test "map_get_or_insert_persists_inserted_value" {
    assert.equal(map_get_or_insert_persists_main(), 7)
}

function map_get_or_insert_grows_length_main() -> int {
    own m: map<string, int> = {};
    own _ = m.get_or_insert("a", 1);
    own _ = m.get_or_insert("a", 2);
    m.length()
}

test "map_get_or_insert_grows_length_only_when_absent" {
    assert.equal(map_get_or_insert_grows_length_main(), 1)
}

// ─── clear ────────────────────────────────────────────────────────────────────

function map_clear_removes_all_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.set("b", 2);
    m.clear();
    m.length()
}

test "map_clear_removes_all" {
    assert.equal(map_clear_removes_all_main(), 0)
}

function map_clear_already_empty_main() -> int {
    own m: map<string, int> = {};
    m.clear();
    m.length()
}

test "map_clear_already_empty_is_noop" {
    assert.equal(map_clear_already_empty_main(), 0)
}

function map_clear_then_reuse_main() -> int {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    m.clear();
    own _ = m.set("b", 99);
    m.get("b") ?? -1
}

test "map_clear_then_reuse" {
    assert.equal(map_clear_then_reuse_main(), 99)
}

function map_clear_makes_get_return_null_main() -> int? {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    m.clear();
    m.get("a")
}

test "map_clear_makes_get_return_null" {
    assert.equal(map_clear_makes_get_return_null_main(), null)
}

// ─── take_all ─────────────────────────────────────────────────────────────────

class MapTakeAllStore {
    mut stock: map<string, int>
    name: string
}

function map_take_all_empties_every_reference() -> bool {
    own m = baml.sync.Mutex.new({ "a": 1, "b": 2 });
    own alias = m.clone();
    own taken = m.with((g) -> {
        g.take_all()
    });
    own m_empty = m.with((g) -> {
        g.length() == 0 && !g.has("a")
    });
    own alias_empty = alias.with((g) -> {
        g.length() == 0
    });
    taken == { "a": 1, "b": 2 } && m_empty && alias_empty
}

test "map_take_all_returns_contents_and_empties_every_reference" {
    assert.is_true(map_take_all_empties_every_reference())
}

function map_take_all_keeps_order() -> string[] {
    own m = { "z": 1, "a": 2, "m": 3 };
    // Replacing a value keeps the key's position; re-adding a key moves it last.
    m["z"] = 10;
    own _ = m.delete("a");
    m["a"] = 20;
    m.take_all().keys().collect()
}

test "map_take_all_keeps_insertion_order" {
    assert.equal(map_take_all_keeps_order(), ["z", "m", "a"])
}

function map_take_all_is_independent() -> bool {
    own m = { "a": 1 };
    own taken = m.take_all();
    m["b"] = 2;
    own original_insert_stays = taken == { "a": 1 } && m == { "b": 2 };
    taken["c"] = 3;
    original_insert_stays && taken == { "a": 1, "c": 3 } && m == { "b": 2 }
}

test "map_take_all_is_independent_both_ways" {
    assert.is_true(map_take_all_is_independent())
}

function map_take_all_empty() -> bool {
    own m: map<string, int> = {};
    own taken = m.take_all();
    m["a"] = 1;
    taken.length() == 0 && m.length() == 1
}

test "map_take_all_empty" {
    assert.is_true(map_take_all_empty())
}

function map_take_all_class_field() -> bool {
    own store = MapTakeAllStore { stock: { "lamp": 4 }, name: "main" };
    own old = store.stock.take_all();
    old == { "lamp": 4 } && store.stock.length() == 0 && store.name == "main"
}

test "map_take_all_class_field" {
    assert.is_true(map_take_all_class_field())
}

test "map_take_all_keeps_runtime_key_and_value_types" {
    own m: map<int, string?> = { 1: "one" };
    assert.is_true(reflect.Type.of_value(m.take_all()) == reflect.Type.of<map<int, string?>>());
    // `m` is now empty; both it and what it hands over keep the types.
    assert.is_true(reflect.Type.of_value(m) == reflect.Type.of<map<int, string?>>());
    assert.is_true(reflect.Type.of_value(m.take_all()) == reflect.Type.of<map<int, string?>>())
}

// ─── has integrates with new methods ──────────────────────────────────────────

function map_has_after_delete_main() -> bool {
    own m: map<string, int> = {};
    own _ = m.set("a", 1);
    own _ = m.delete("a");
    m.has("a")
}

test "map_has_after_delete_is_false" {
    assert.is_true(!map_has_after_delete_main())
}

function map_has_after_get_or_insert_main() -> bool {
    own m: map<string, int> = {};
    own _ = m.get_or_insert("k", 7);
    m.has("k")
}

test "map_has_after_get_or_insert_is_true" {
    assert.is_true(map_has_after_get_or_insert_main())
}

// ─── map element subscript access (m[key]) ────────────────────────────────────

function create_map_helper() -> map<string, string> {
    { "hello": "world" }
}

function use_map_helper() -> string {
    own map = create_map_helper();
    map["hello"]
}

test "create_and_access" {
    assert.equal(use_map_helper(), "world")
}

// access_no_key: accessing a missing key should throw MapKeyNotFound.

function use_map_no_key_helper() -> string {
    own map = create_map_helper();
    map["world"]
}

test "access_no_key" {
    {
        use_map_no_key_helper();
        baml.sys.panic("expected map access to throw")
    } catch (e) {
        baml.panics.MapKeyNotFound => null
    }
}

// contains: use map.has() before subscript access.

function use_map_contains_helper() -> string {
    own map = { "hello": "world" };
    if (map.has("hello")) {
        map["hello"]
    } else {
        "hi"
    }
}

test "contains" {
    assert.equal(use_map_contains_helper(), "world")
}

// modify: assign and compound-assign via subscript, then read back.

function edit_map_key_helper() -> int {
    own map = { "hi": 123 };
    map["hi"] = 42 - 4;
    map["hi"] += 4;
    map["hi"]
}

test "modify" {
    assert.equal(edit_map_key_helper(), 42)
}
