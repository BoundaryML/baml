class Counter {
    base: int,

    function bump(self, amount: int) -> int throws never {
        self.base + amount
    }
}

function main() -> string throws never {
    own c = Counter { base: 40 };
    borrow m: reflect.AnyFunction = c.bump;
    own sig = reflect.signature(m);
    own method_name = "unnamed";
    own n = sig.name;
    if (n != null) {
        method_name = n
    }
    // A lambda has no source-level name, so it reports none.
    own lambda_name = "some";
    if (
        reflect
            .signature((x: int) -> int throws never {
                x
            })
            .name
            == null
    ) {
        lambda_name = "null"
    }
    // Also anchors the non-throwing spelling: `errors` reads `never`.
    return method_name
        + "|"
        + lambda_name
        + "|"
        + sig.args.length().to_string()
        + "|"
        + sig.returns.to_string()
        + "|"
        + sig.errors.to_string();
}

test "signature_bound_method_drops_receiver" {
    assert.equal(main(), "bump|null|1|int|never")
}
