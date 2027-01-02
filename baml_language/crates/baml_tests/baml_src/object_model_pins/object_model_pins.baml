// Behaviour the heap object model must keep. Each test pins what the language
// does today, so a change of representation that alters one of these is a
// language change, not a refactor. Every helper collects garbage between
// building a value and observing it, so the observation also covers a move.
//
// Bodies live in top-level functions rather than test blocks (see
// lambdas/lambdas.baml for why).

enum PinColor {
    Red,
    Green,
}

class PinBox {
    mut items: int[],
}

class PinMixed {
    name: string,
    count: int,
    mut ratio: float,
    ok: bool,
    mut tags: string[],

    implements baml.Clone {}
}

class PinCounter {
    mut n: int,

    function add(self, k: int) -> int {
        self.n + k
    }
}

function pin_add_one(x: int) -> int {
    x + 1
}

// ── enum copy & clone: independence ─────────────────────────────────────────

function pin_variant_copy() -> bool[] {
    own red = PinColor.Red;
    own copy = red;
    baml.sys.collect_garbage();
    [copy == red, copy == PinColor.Green]
}

test "copy of an enum value is equal to it" {
    assert.equal(pin_variant_copy(), [true, false])
}

function pin_copy_mixed_fields() -> string {
    own m = PinMixed { name: "a", count: 3, ratio: 0.5, ok: true, tags: ["x"] };
    own copy = m.clone();
    m.tags.push("y");
    m.ratio = 2.5;
    baml.sys.collect_garbage();
    baml.json.stringify(copy)
}

test "clone of an instance keeps field order and values" {
    assert.equal(pin_copy_mixed_fields(), `{"name":"a","count":3,"ratio":0.5,"ok":true,"tags":["x"]}`)
}

// ── maps keep insertion order through deletes, copies and collections ───────

function pin_map_order() -> string[][] {
    own m: map<string, int> = {};
    m["c"] = 1;
    m["a"] = 2;
    m["b"] = 3;
    m.delete("a");
    m["a"] = 4;
    own copy = m.clone();
    baml.sys.collect_garbage();
    [m.keys().collect(), copy.keys().collect()]
}

test "map key order survives delete, re-insert, clone and gc" {
    assert.equal(pin_map_order(), [["c", "b", "a"], ["c", "b", "a"]])
}

// ── floats ──────────────────────────────────────────────────────────────────

function pin_float_values() -> bool[] {
    own nan = float.nan();
    own values: float[] = [0.1, 0.2, nan];
    own held: map<string, float> = { "x": 1.5 };
    baml.sys.collect_garbage();
    [values[0] + values[1] == 0.30000000000000004, values[2] == values[2], nan == nan, held["x"] == 1.5]
}

test "floats keep their value and equality through collections" {
    assert.equal(pin_float_values(), [true, true, true, true])
}

function pin_float_captured() -> float {
    own total = 0.25;
    borrow mut add = (d: float) -> float |mut total| { total += d; total };
    add(0.5);
    baml.sys.collect_garbage();
    add(1.0)
}

test "a captured float variable keeps its value" {
    assert.equal(pin_float_captured(), 1.75)
}
