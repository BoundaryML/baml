// docs:start all
// docs:start float
function main() -> string {
    own tokens = 950_000;
    own price_cents_per_mtok = 300;

    own cents = tokens * price_cents_per_mtok / 1_000_000;
    own dollars = cents / 100.0;

    `this call will cost about $${dollars}`
}

// docs:end float

// docs:end all

test "chapter example" {
    assert.equal(main(), "this call will cost about $2.85")
}
