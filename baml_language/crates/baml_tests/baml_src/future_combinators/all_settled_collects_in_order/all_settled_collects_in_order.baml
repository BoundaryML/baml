// `all_settled` awaits every future and returns their outcomes in input order.

function main() -> int {
    own outcomes = scope {
        own fs = [spawn { 1 }, spawn { 2 }, spawn { 3 }];
        await baml.future.all_settled(own fs)
    };
    own results = outcomes.map((outcome) -> {
        match (outcome) {
            borrow s: baml.future.Success<int> => s.value,
            _ => baml.sys.panic("expected success"),
        }
    });
    results[0] * 100 + results[1] * 10 + results[2]
}

test "all_settled_collects_in_order" {
    assert.equal(main(), 123)
}
