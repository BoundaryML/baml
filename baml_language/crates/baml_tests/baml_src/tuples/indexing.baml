class TpiName { name: string }
class TpiCounter { mut n: int }

function tpi_counted(mut counter: TpiCounter) -> (int, string)? {
    counter.n += 1;
    (counter.n, "x")
}

function tpi_optional(t: (int, string)?) -> string? { t?.1 }
function tpi_nullable_element(t: (TpiName?, int)) -> string? { t.0?.name }
function tpi_nested(t: ((int,)?, int)) -> int? { t.0?.0 }

function tpi_child_mutation() -> (int[], string) {
    own tuple = ([1], "a");
    own (own xs, own s) = tuple;
    xs.push(2);
    xs[0] = 3;
    (xs, s)
}

function tpi_nested_slots(t: ((int, string), bool)) -> string { t.0.1 }
function tpi_narrow_union(t: (int, string) | (float, string)) -> string {
    match t {
        own ints: (int, string) => ints.1,
        own floats: (float, string) => floats.1,
    }
}

class TpiFields { first: int, second: string }
function tpi_fields_from_tuple(t: (int, string)) -> TpiFields {
    TpiFields { first: t.0, second: t.1 }
}

test "tuple_dot_access" {
    own counter = TpiCounter { n: 0 };
    assert.equal(tpi_counted(mut counter)?.0, 1)
    assert.equal(counter.n, 1)
    assert.equal(tpi_optional((1, "a")), "a")
    assert.equal(tpi_optional(null), null)
    assert.equal(tpi_nullable_element((TpiName { name: "n" }, 1)), "n")
    assert.equal(tpi_nullable_element((null, 1)), null)
    assert.equal(tpi_nested(((7,), 1)), 7)
    assert.equal(tpi_nested((null, 1)), null)
    assert.equal(tpi_child_mutation(), ([3, 2], "a"))
    assert.equal(tpi_nested_slots(((1, "a"), true)), "a")
    assert.equal(tpi_narrow_union((1, "a")), "a")
    assert.equal(tpi_fields_from_tuple((1, "a")), TpiFields { first: 1, second: "a" })
}

class TpiCallback { f: (int) -> int throws never }
function tpi_function_slot(t: ((int) -> int throws never,)) -> int { (t.0)(3) }
function tpi_function_field(value: TpiCallback) -> int { (value.f)(3) }
function tpi_increment(x: int) -> int { x + 1 }
test "tuple_function_slot_call" {
    assert.equal(tpi_function_slot((tpi_increment,)), 4)
    assert.equal(tpi_function_field(TpiCallback { f: tpi_increment }), 4)
}
