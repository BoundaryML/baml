// A class with its own `FromJson` nested in a generic class decodes through
// the override, both with the target spelled directly and when the target
// is a type argument of a generic wrapper.

class Tag {
    id: int,
    note: string,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            Tag { id: baml.json.to<int>(j), note: "decoded" }
        }
    }
}

class Envelope<T> {
    item: T,
}

function parse_json<T>(raw: string) -> T {
    baml.json.to<T>(baml.json.parse(raw))
}

test "nested generic target decodes through the inner override" {
    let e = baml.json.to<Envelope<Tag>>(baml.json.parse("{\"item\":1}"));
    assert.equal(e.item.id, 1)
    assert.equal(e.item.note, "decoded")
}

test "nested generic target decodes through a generic wrapper" {
    let e = parse_json<Envelope<Tag>>("{\"item\":2}");
    assert.equal(e.item.id, 2)
    assert.equal(e.item.note, "decoded")
}
