//rust:async
rust function sha256_hex(input: string) -> string

//rust:async
rust function sha256_prefix(input: string, prefix_len: int) -> string

function sha256_short(input: string, prefix_len: int = 12) -> string {
    sha256_prefix(input, prefix_len)
}

function main(input: string = "hello baml") -> string {
    sha256_short(input, prefix_len = 16)
}

test "pkg_hash computes deterministic sha256 digests" {
    let digest = sha256_hex("hello");
    assert.equal(
        digest,
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
    );
    assert.equal(sha256_short("hello", prefix_len = 8), "2cf24dba");
    assert.equal(sha256_short("hello"), "2cf24dba5fb0");
}
