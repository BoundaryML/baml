// Tests for `baml.crypto.HmacSha256`.
//
// Known-answer vectors are RFC 4231 (HMAC-SHA-256) test cases 1, 2, 3, 4, 6, 7
// and the official AWS SigV4 IAM signing-key derivation chain, cross-checked
// against Python's `hmac` + `hashlib.sha256`.

// ─── Known answers (RFC 4231) ───────────────────────────────────────────────

test "hmac_sha256_rfc4231_case1" {
    // 20-byte key of 0x0b, message "Hi There".
    let key = baml.Uint8Array.from_hex("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b");
    let tag = baml.crypto.HmacSha256.mac(key, "Hi There".to_utf8());
    assert.equal(
        tag.to_hex(),
        "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
    )
}

test "hmac_sha256_rfc4231_case2" {
    // Short ASCII key "Jefe".
    let tag = baml.crypto.HmacSha256.mac(
        "Jefe".to_utf8(),
        "what do ya want for nothing?".to_utf8(),
    );
    assert.equal(
        tag.to_hex(),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
    )
}

test "hmac_sha256_rfc4231_case3" {
    // 20-byte key of 0xaa, 50-byte message of 0xdd.
    let key = baml.Uint8Array.from_hex("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let data = baml.Uint8Array.from_hex(
        "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
    );
    assert.equal(
        baml.crypto.HmacSha256.mac(key, data).to_hex(),
        "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
    )
}

test "hmac_sha256_rfc4231_case4" {
    // 25-byte key 0x01..0x19, 50-byte message of 0xcd.
    let key = baml.Uint8Array.from_hex("0102030405060708090a0b0c0d0e0f10111213141516171819");
    let data = baml.Uint8Array.from_hex(
        "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd",
    );
    assert.equal(
        baml.crypto.HmacSha256.mac(key, data).to_hex(),
        "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
    )
}

test "hmac_sha256_rfc4231_case6_long_key" {
    // 131-byte key of 0xaa (> 64-byte SHA-256 block size; must be pre-hashed per RFC 2104).
    let key = baml.Uint8Array.from_hex(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    assert.equal(key.length(), 131);
    let tag = baml.crypto.HmacSha256.mac(
        key,
        "Test Using Larger Than Block-Size Key - Hash Key First".to_utf8(),
    );
    assert.equal(
        tag.to_hex(),
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
    )
}

test "hmac_sha256_rfc4231_case7_long_key_and_message" {
    // 131-byte key of 0xaa and multi-block message (> 64 bytes).
    let key = baml.Uint8Array.from_hex(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    let tag = baml.crypto.HmacSha256.mac(
        key,
        "This is a test using a larger than block-size key and a larger than block-size data. The key needs to be hashed before being used by the HMAC algorithm.".to_utf8(),
    );
    assert.equal(
        tag.to_hex(),
        "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2",
    )
}

test "hmac_sha256_empty_message_and_empty_key" {
    let empty = baml.Uint8Array.zeroes(0);
    assert.equal(
        baml.crypto.HmacSha256.mac("Jefe".to_utf8(), empty).to_hex(),
        "923598ca6d64af2a5dba79dcd021a8a0fe5c5f557519adaaf0ad532d4506dd30",
    );
    assert.equal(
        baml.crypto.HmacSha256.mac(empty, empty).to_hex(),
        "b613679a0814d9ec772f95d778c35fc5ff1697c493715653c6c712144292c5ad",
    )
}

// ─── Incremental updates, reset, and Hasher interface ───────────────────────

test "hmac_sha256_split_updates_match_single_shot" {
    let key = "Jefe".to_utf8();
    let split = baml.crypto.HmacSha256.new(key);
    split.update("what do ya ".to_utf8());
    split.update("".to_utf8());
    split.update("want for ".to_utf8());
    split.update("nothing?".to_utf8());
    let split_tag = split.finish();
    assert.equal(split_tag.length(), 32);
    assert.equal(
        split_tag.to_hex(),
        baml.crypto.HmacSha256.mac(key, "what do ya want for nothing?".to_utf8()).to_hex(),
    )
}

test "hmac_sha256_finish_resets_to_initial_keyed_state" {
    let h = baml.crypto.HmacSha256.new("Jefe".to_utf8());
    h.update("what do ya want for nothing?".to_utf8());
    assert.equal(
        h.finish().to_hex(),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
    );
    // Calling finish immediately after resets yields the MAC of the empty
    // message under the same key.
    assert.equal(
        h.finish().to_hex(),
        "923598ca6d64af2a5dba79dcd021a8a0fe5c5f557519adaaf0ad532d4506dd30",
    );
    // Feeding the original message again repeats its MAC.
    h.update("what do ya want for nothing?".to_utf8());
    assert.equal(
        h.finish().to_hex(),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
    )
}

function feed_hmac_hasher(h: baml.crypto.Hasher, data: uint8array) -> void {
    h.update(data)
}

test "hmac_sha256_works_through_hasher_interface_and_shared_handle" {
    let h = baml.crypto.HmacSha256.new("Jefe".to_utf8()).readonly();
    let alias = h;
    h.update("what do ya ".to_utf8());
    alias.update("want for ".to_utf8());
    feed_hmac_hasher(h.upcast<baml.crypto.Hasher>(), "nothing?".to_utf8());
    assert.equal(
        h.upcast<baml.crypto.Hasher>().finish().to_hex(),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
    )
}

// ─── AWS SigV4 signing-key derivation chain ─────────────────────────────────

test "hmac_sha256_aws_sigv4_signing_key_chain" {
    // Official AWS SigV4 documentation example (IAM request, 2015-08-30).
    let k_date = baml.crypto.HmacSha256.mac(
        "AWS4wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_utf8(),
        "20150830".to_utf8(),
    );
    let k_region = baml.crypto.HmacSha256.mac(k_date, "us-east-1".to_utf8());
    let k_service = baml.crypto.HmacSha256.mac(k_region, "iam".to_utf8());
    let k_signing = baml.crypto.HmacSha256.mac(k_service, "aws4_request".to_utf8());
    assert.equal(
        k_signing.to_hex(),
        "c4afb1cc5771d871763a393e44b703571b55cc28424d1a5e86da6ed3c154a4b9",
    );

    let string_to_sign =
        "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/iam/aws4_request\nf536975d06c0309214f805bb90ccff089219ecd68b2577efef23edd43b7e1a59";
    let signature = baml.crypto.HmacSha256.mac(k_signing, string_to_sign.to_utf8());
    assert.equal(
        signature.to_hex(),
        "5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7",
    )
}
