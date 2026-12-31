// Decoding a class whose field has a custom `from_json` runs no finalizer for
// instances the program never got: only the decoded one is finalized, and only
// once it is unreachable.

const cjd_finalized: int[] = [];

class CjdResource {
    id: int,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            cjd_finalized.push(self.id);
        }
    }
}

class CjdHooked {
    value: int,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws never {
            CjdHooked { value: 7 }
        }
    }
}

class CjdPair {
    resource: CjdResource,
    hooked: CjdHooked,
}

function cjd_finalized_while_live() -> int[] throws baml.json.DecodeError | baml.json.ParseError {
    let pair = baml.json.decode<CjdPair>("{\"resource\": {\"id\": 1}, \"hooked\": 0}");
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    let seen = cjd_finalized.slice(0, cjd_finalized.length());
    assert.equal(pair.resource.id + pair.hooked.value, 8);
    seen
}

test "json_decode_finalizes_no_instance_while_the_result_is_live" {
    assert.equal(cjd_finalized_while_live(), [])
}

// The same with the resource behind a union, whose members are tried in turn.
const cjd_union_finalized: int[] = [];

class CjdUnionResource {
    id: int,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            cjd_union_finalized.push(self.id);
        }
    }
}

class CjdUnionPair {
    resource: int | CjdUnionResource,
    hooked: CjdHooked,
}

function cjd_union_finalized_while_live() -> int[] throws baml.json.DecodeError | baml.json.ParseError {
    let pair = baml.json.decode<CjdUnionPair>("{\"resource\": {\"id\": 1}, \"hooked\": 0}");
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    let seen = cjd_union_finalized.slice(0, cjd_union_finalized.length());
    assert.equal(pair.hooked.value, 7);
    seen
}

test "json_decode_of_a_union_finalizes_no_instance_while_the_result_is_live" {
    assert.equal(cjd_union_finalized_while_live(), [])
}
