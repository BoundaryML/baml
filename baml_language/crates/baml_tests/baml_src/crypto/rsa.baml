// Tests for `baml.crypto.RsaSha256` (RSASSA-PKCS1-v1_5 with SHA-256 / JWT RS256).
//
// Expected signatures were cross-checked independently against both OpenSSL
// (`openssl dgst -sha256 -sign`) and raw RFC 8017 §8.2 modular exponentiation
// using this throwaway 2048-bit test key.

/// Throwaway 2048-bit PKCS#8 RSA private key used only for deterministic RS256
/// test vectors (same test fixture as `forks/google-cloud-auth`).
function test_rsa_pkcs8_pem() -> string throws never {
    "-----BEGIN PRIVATE KEY-----\n" +
    "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCrhCKMxHDCtU92\n" +
    "YdqaXty3U9JohFzWzjbtFjoH/WjmXAlEM+eAvjKjOWqTjsZmiSQQPx6B56eakvPE\n" +
    "hmLSzdxGe+t5OClBy+Wy2xpo7OsTxYo00LsqVvGuiFAQFbUdESfHuShYqHJRoBVo\n" +
    "BfMt44P5gE9aTDI0svw/3Yt9pEaN5I7/jM55jsU0XAqKYPas2w+zAswUHPmLw4JC\n" +
    "xLAZTuTKSsK1ytIqsHgKr4lLLdw9GBRgOlRnAvnVxo//PcazjssjdEp3N87E083h\n" +
    "2f3Mgj9sAGAepzoQorecQFa1PLJniQ5jRR73ZUxGWt65/eIh7M6e0r1EwEM8lWP0\n" +
    "RIjB91E9AgMBAAECggEABu/vgM+SOwHf3qsrDxrepQieJk2SPrr1BEZlnvycMVMQ\n" +
    "KeLKjo3C2RDBs4mvEychXwnah0kSIaGne++ukBW0/uHUvqCrpIZlekQ773oDsRdI\n" +
    "lYXKyDXfjR5k1J24J16SBBVEYT+g7hXCP+SbtyOwaxdKPl3+Gt0RcFja40BRfTwr\n" +
    "/rLxdTfNxGIFDVXsjJmQvHP5VtHZfH//9AgqQpK+6B2E4QecQnHM5Bp9n9MOa+E6\n" +
    "3zJXEEyZEX6dC29g+K2A8D2LUXTX9hhWoos+3wlbpX5VUQTwGtHWjyGsTwhdFTQr\n" +
    "K7kqOibpAbYRCv8IiLlf1H29DcINcvBB+2EzLRmhqQKBgQDyHsUu1sZw0bis/ZIe\n" +
    "vOZuOnEaiu02/InhHkWX4ZAQpteDh7lztXvMoYVhB+Hs9StWgcW3FJHabYvhJ63V\n" +
    "1gsysqkeYfjZ/W8ISYbXF27ucgUJeUxC/Dlps/m3bxoFXF348K+QWv6UdKz1c4Nw\n" +
    "9zDbC9ewQHCtl4QIgz6QopcIJQKBgQC1WTdxpmD+iPOHuDitonEiNKGmEC6k2kQv\n" +
    "WSrgOourUv9CUGCtt7eL6XpXjg2xCynf2MkLpazYBzmLXqG+fsZkGMQRc7TJkRzl\n" +
    "krwjUvSvFJcu0odOT8mHwnGavTjBtFiPKyItWhzGAQsCsWe6Oe3/OX74TTESD21B\n" +
    "4j3bgcgtOQKBgFWWmP+wvp9dE5pbXM7u2co3cIoAeFCKvzbMG6/P9bxdLiv5y43i\n" +
    "pqu0oVCml6/LDxHaeAj7BYAgX2UtQJ8ptfWrAGuUGIL+usREMZ1RVE6IEc3CijnX\n" +
    "rXf3Phwg8yLX/wQkGPu/nuTdxdJSjjFdwHB+ZDWS4gILYIod0v0P7LHdAoGBAJ8H\n" +
    "aL6KN96ePGlVHKbvn6RuYR8ea7j3Cvo2iInv7VFFTEFb+Rv90sCn8zhagxkxf/wj\n" +
    "wFItbEBZPZZBWzeRNurKaQ4g2HY2gg+0OLYFZjsupFFUH4GGKGWcF0GqE96SB2Mt\n" +
    "YSBCOJ9OhNhMuHivmkzJn9Wg45pB2v7+pl4bFm7JAoGAPbGTgXye0yojEYrPgAG4\n" +
    "WncAmADNT3STn86JmQZ0YcyNHyn7NrAmcA6/aFtyw7LMXOcBqo113iwOFI2Dkem5\n" +
    "3lpNkLS74D027vpxSvZJVN0222HBQO/gg/qLuwequMh3OfGGOIHuoS7eK4HFkhKb\n" +
    "tst4y1NcOyflFIpR9oPNncg=\n" +
    "-----END PRIVATE KEY-----\n"
}

// ─── Known answers (RFC 8017 RSASSA-PKCS1-v1_5 SHA-256) ─────────────────────

test "rsa_sha256_signs_hello_world_rfc8017_vector" {
    let signer = baml.crypto.RsaSha256.from_pkcs8_pem(test_rsa_pkcs8_pem());
    let sig = signer.sign("hello world".to_utf8());
    assert.equal(sig.length(), 256);
    assert.equal(
        sig.to_hex(),
        "8e70a650ff368ffa3497ccf2d1da7c7ade67d6e1cace3c7e55004d9d638314677a5c6978b0ff6b091b0e9830aaf7e50351e854f325d0f4eba2f48ad527eb8d38e1dddc5570caf86ce859d563acef9207c481566b92b8df1965668cffdb20d871ebf9173da6d352f91f923050a3e72b6b1f1d63628d1a02707bf74489b5168b776bf4a20ff2fd813987118782c1b46b90e6a771713ff57e3fe3a9da7dbbef1937e450c216a5677dd5f89969f17510acc9d9467d7dc19d52e69b8887099835ba0704e4575257e2510c15a23d3bbec877a79728eff78351daf1bdd37b9a96d1a96994cefe56ed13ef3e05c1172852cc5fc7e16dbd9674c4f0523764ebeeebfc1d92",
    )
}

test "rsa_sha256_signs_empty_message_vector" {
    let signer = baml.crypto.RsaSha256.from_pkcs8_pem(test_rsa_pkcs8_pem());
    let sig = signer.sign(baml.Uint8Array.zeroes(0));
    assert.equal(sig.length(), 256);
    assert.equal(
        sig.to_hex(),
        "7c6238a8f69a6049730a3b59433b31ba54c57b2ffa0210a47cb5bd692af85c2dadfb9c748db5ed30c1c39fe2480742aac1fd10bcdebfd5c0aca3d917dc6b7f73fe011959246ce60398406c0207ab90e109ef8ac26b9c13c34f8a12bd13eb44f8ca0b79345dda76b321cbac6a310b1c0ffe09256497995d6b94d87530522cd1a6ead9c4aa4d6632c663524000606a9e1e458f21f04775c2d746690ba7ecdd65bd4d020a6268a2556f047e3a73d6ba91b05df34123395e37ede6990869af0cd817d2db1764d37c680e4206c5795344e6cec005215f70c7b8a54dfebfad7d728522d333931757bb146081e89f1e4096735acce1c5c4a51d56826501cf8738d47364",
    )
}

test "rsa_sha256_signs_jwt_rs256_input_and_is_reusable" {
    let signer = baml.crypto.RsaSha256.from_pkcs8_pem(test_rsa_pkcs8_pem());
    let signing_input =
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJ0ZXN0QGV4YW1wbGUuY29tIn0".to_utf8();
    let expected =
        "17ad34ffdc815bf514e8306f7efc2e2c92a3a5cf1b78dc82c1d8f32ef723de67fb4e1ac0a5cdce7c30bac74611093b9c69effd9bbb74fbac1350f2a9f792a4e62b1f9acb9363e1aa58e99ac81b8ebc495ba808f9e5f40664bd7afc24f0dfb37d65a851678983fdc87b4d9a969b13fbf2205a2ffb4b9c1809d9b725bf9ab623a4b13f55184010f3ddf76ddfa0c590eff580d221b001965589562f2f9fa3ac96119f75bb8e9777355c61757a9da29e29c465ab67c043cc90cf72583d724cc69f65aaaa37259022d0ac0d80e0ca59db0c55dee9b0a3d85754153fcbddf16032ec00aa79f1fa12a2de8f9c769191760a5a4bd78283e36d021ebbf9bf051ae8c20c2e";
    let first = signer.sign(signing_input);
    let second = signer.sign(signing_input);
    assert.equal(first.to_hex(), expected);
    assert.equal(second.to_hex(), expected)
}

// ─── Invalid PEM / malformed PKCS#8 keys ────────────────────────────────────

test "rsa_sha256_empty_pem_throws_invalid_key" {
    {
        baml.crypto.RsaSha256.from_pkcs8_pem("");
        baml.sys.panic("expected empty PEM to throw InvalidKey")
    } catch (e) {
        baml.crypto.InvalidKey => assert.is_true(!e.message.is_empty())
    }
}

test "rsa_sha256_non_pem_text_throws_invalid_key" {
    {
        baml.crypto.RsaSha256.from_pkcs8_pem("not a pem key SECRET_SENTINEL");
        baml.sys.panic("expected non-PEM text to throw InvalidKey")
    } catch (e) {
        baml.crypto.InvalidKey => {
            assert.is_true(!e.message.is_empty());
            assert.is_true(!e.message.includes("SECRET_SENTINEL"))
        }
    }
}

test "rsa_sha256_malformed_pkcs8_body_throws_invalid_key" {
    let bad_pem =
        "-----BEGIN PRIVATE KEY-----\nAAAAnotvalidderkeymaterialAAAA\n-----END PRIVATE KEY-----\n";
    {
        baml.crypto.RsaSha256.from_pkcs8_pem(bad_pem);
        baml.sys.panic("expected malformed PKCS#8 PEM to throw InvalidKey")
    } catch (e) {
        baml.crypto.InvalidKey => assert.is_true(!e.message.is_empty())
    }
}

test "rsa_sha256_wrong_pem_label_throws_invalid_key" {
    let wrong_label =
        "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END CERTIFICATE-----\n";
    {
        baml.crypto.RsaSha256.from_pkcs8_pem(wrong_label);
        baml.sys.panic("expected non-private-key PEM label to throw InvalidKey")
    } catch (e) {
        baml.crypto.InvalidKey => assert.is_true(!e.message.is_empty())
    }
}
