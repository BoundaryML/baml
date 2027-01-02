
type TpChain = (int, TpChain?)

type TpChainOrNull = (int, TpChainOrNull) | null

function tp_chain() -> TpChain {
    (1, (2, null))
}

function tp_chain_sum(chain: TpChain?) -> int {
    if (chain == null) {
        0
    } else {
        chain.0 + tp_chain_sum(chain.1)
    }
}

function tp_chain_match_sum(chain: TpChain?) -> int {
    match (chain) {
        null => 0,
        (borrow head, borrow rest) => head + tp_chain_match_sum(rest),
    }
}

function tp_chain_second(chain: TpChain) -> int? {
    chain.1?.0
}

function tp_chain_or_null_len(chain: TpChainOrNull) -> int {
    match (chain) {
        null => 0,
        (_, borrow rest) => 1 + tp_chain_or_null_len(rest),
    }
}

test "tuple_recursive_alias_chain" {
    own chain = tp_chain();
    assert.equal(chain.0, 1)
    assert.equal(tp_chain_sum(chain), 3)
    assert.equal(tp_chain_match_sum(chain), 3)
    assert.equal(tp_chain_second(chain), 2)
    assert.equal(tp_chain_second((1, null)), null)
    assert.equal(tp_chain_or_null_len((1, (2, (3, null)))), 3)
    assert.equal(tp_chain_or_null_len(null), 0)
}
