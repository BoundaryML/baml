class Counter {
    base: int,

    function bump(self, amount: int) -> int throws never {
        self.base + amount
    }
}

function main() -> int throws never {
    own c = Counter { base: 40 };
    borrow m: reflect.SharedFunction<Returns = int, Throws = never> = c.bump;
    return m.call_dynamic({ "amount": 2 }) catch (e) {
        _ => -1
    };
}

test "call_any_bound_method_callee" {
    assert.equal(main(), 42)
}
