// `baml.json.decode` into a recursive alias produces values that are members of
// the alias, so they can be matched and summed.

type JsonTree = int | JsonTree[]

function rj_sum(t: JsonTree) -> int {
    match (t) {
        borrow n: int => n,
        borrow arr: JsonTree[] => {
            own total = 0;
            for (borrow child in arr) {
                total += rj_sum(child);
            }
            total
        },
    }
}

function rj_decode_sum(text: string) -> int throws baml.json.DecodeError | baml.json.ParseError {
    rj_sum(baml.json.decode<JsonTree>(text))
}

test "decoded_nested_arrays_sum" {
    assert.equal(rj_decode_sum("[10, [20, [30, 40]]]"), 100)
}

test "decoded_bare_int" {
    assert.equal(rj_decode_sum("7"), 7)
}

test "decoded_value_is_a_member_of_the_alias" {
    own parsed: unknown = baml.json.decode<JsonTree>("[1, [2, 3]]");
    assert.is_true(parsed is JsonTree)
}
