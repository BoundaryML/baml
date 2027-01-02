// BEP-104 Rule 3: declaring bare inherent `eq` / `neq` in a package that sees
// `baml.ops.Equals` (a default-implemented interface) is a compile error (E0199)
// directing the user to write `implements baml.ops.Equals { ... }` instead.
test "bare inherent eq and neq colliding with default implements are rejected" {
    root.compiler.AssertHasCode({
        "bad_eq.baml": `
            class BadEq {
                value: int
                function eq(self, other: Self) -> bool throws never { false }
            }
        `,
    }, "E0199");
    root.compiler.AssertHasCode({
        "bad_neq.baml": `
            class BadNeq {
                value: int
                function neq(self, other: Self) -> bool throws never { false }
            }
        `,
    }, "E0199");
}

class StructuralNameFields {
    eq: int
    neq: string
    to_string: string
    to_json: int
    from_json: bool
}

function optional_field(value: StructuralNameFields?) -> int? throws never {
    value?.eq
}

test "fields win over implicit structural methods" {
    own value = StructuralNameFields {
        eq: 7,
        neq: "field",
        to_string: "text",
        to_json: 9,
        from_json: true,
    };
    assert.equal(value.eq, 7)
    assert.equal((value).eq, 7)
    assert.equal((value).neq, "field")
    assert.equal((value).to_string, "text")
    assert.equal((value).to_json, 9)
    assert.equal((value).from_json, true)
    assert.equal(optional_field(value), 7)
    assert.equal(optional_field(null), null)
}

interface StructuralCallbackView {
    eq: (other: int) -> string throws never
    to_json: () -> int throws never
}

class StructuralCallbackFields {
    eq: (other: int) -> string throws never
    to_json: () -> int throws never

    implements StructuralCallbackView {}
}

function call_callback_view(value: StructuralCallbackView) -> string throws never {
    borrow callback = (value).eq;
    assert.equal(callback(7), "callback")
    assert.equal((value.to_json)(), 42)
    (value.eq)(7)
}

test "function fields retain their values and call signatures" {
    own value = StructuralCallbackFields {
        eq: (other: int) -> string throws never { "callback" },
        to_json: () -> int throws never { 42 },
    };
    borrow path_method = value.eq;
    borrow expression_method = (value).eq;
    borrow json_method = (value).to_json;
    assert.equal(path_method(7), "callback")
    assert.equal(expression_method(7), "callback")
    assert.equal(json_method(), 42)
    borrow v = value;
    assert.equal((v.eq)(7), "callback")
    assert.equal((v.eq)(7), "callback")
    assert.equal((v.to_json)(), 42)
    assert.equal(call_callback_view(value), "callback")
}
