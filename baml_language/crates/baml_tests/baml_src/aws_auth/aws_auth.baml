// Tests for `ai.internal._aws_sign_request` and `ai.internal._aws_resolve_region`.

function _aws_test_request(
    method: string,
    url: string,
    own headers: map<string, string>,
    body: string,
) -> baml.http.Request {
    baml.http.Request {
        method: method,
        url: url,
        headers: headers,
        body: body,
        timeout: null,
        connect_timeout: null,
    }
}

test "aws_sign_request_explicit_credentials_sets_sigv4_headers" {
    own url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse";
    own orig_headers: map<string, string> = { "content-type": "application/json" };
    own req = _aws_test_request("POST", url, own orig_headers, "{}");

    own signed = ai.internal._aws_sign_request(
        req,
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );

    own amz_date = signed.headers.get("x-amz-date") ?? "";
    assert.equal(amz_date.length(), 16);
    assert.equal(amz_date.at(8), "T");
    assert.equal(amz_date.at(15), "Z");

    own date_stamp = amz_date.slice(0, 8);
    assert.is_true(date_stamp.is_ascii_numeric());

    own auth = signed.headers.get("authorization") ?? "";
    own expected_prefix = `AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/${date_stamp}/us-east-1/bedrock/aws4_request, SignedHeaders=content-type;host;x-amz-date, Signature=`;
    assert.is_true(auth.starts_with(expected_prefix));

    own sig = auth.slice(expected_prefix.length(), auth.length());
    assert.equal(sig.length(), 64);
    assert.is_true(sig.is_ascii_hex());

    assert.equal(signed.headers.get("x-amz-security-token"), null);
    assert.equal(signed.headers.get("content-type"), "application/json");
    // Original request headers must not be mutated in place.
    assert.equal(req.headers.get("authorization"), null);
}

test "aws_sign_request_with_session_token_sets_security_token_header" {
    own url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m/converse";
    own req = _aws_test_request("POST", url, { "content-type": "application/json" }, "{}");

    own signed = ai.internal._aws_sign_request(
        req,
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "FwoGZXIvYXdzEBYaDH",
    );

    assert.equal(signed.headers.get("x-amz-security-token"), "FwoGZXIvYXdzEBYaDH");
    own auth = signed.headers.get("authorization") ?? "";
    assert.contains(auth, "SignedHeaders=content-type;host;x-amz-date;x-amz-security-token");
}

test "aws_sign_request_signature_covers_body_headers_and_url" {
    own url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m%3A1/converse?b=hello%20world&a=1";
    own base_headers: map<string, string> = { "content-type": "application/json" };
    own creds = ai.internal._AwsCredentials {
        access_key_id: "AKIAIOSFODNN7EXAMPLE",
        secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        session_token: null,
    };
    own fixed_ts = 1440938160;

    own auth_a = ai.internal._aws_sign_headers_at(
        "POST",
        url,
        base_headers,
        `{"a":1}`.to_utf8(),
        creds,
        "us-east-1",
        "bedrock",
        fixed_ts,
    ).get("authorization") ?? "";
    own auth_b = ai.internal._aws_sign_headers_at(
        "POST",
        url,
        base_headers,
        `{"a":2}`.to_utf8(),
        creds,
        "us-east-1",
        "bedrock",
        fixed_ts,
    ).get("authorization") ?? "";
    assert.is_true(auth_a != auth_b);

    own extra_headers: map<string, string> = {
        "content-type": "application/json",
        "X-Custom": "v",
    };
    own auth_h = ai.internal._aws_sign_headers_at(
        "POST",
        url,
        extra_headers,
        `{"a":1}`.to_utf8(),
        creds,
        "us-east-1",
        "bedrock",
        fixed_ts,
    ).get("authorization") ?? "";
    assert.contains(auth_h, "SignedHeaders=content-type;host;x-amz-date;x-custom");
    assert.is_true(auth_h != auth_a);

    own other_url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m%3A2/converse?b=hello%20world&a=2";
    own auth_u = ai.internal._aws_sign_headers_at(
        "POST",
        other_url,
        base_headers,
        `{"a":1}`.to_utf8(),
        creds,
        "us-east-1",
        "bedrock",
        fixed_ts,
    ).get("authorization") ?? "";
    assert.is_true(auth_u != auth_a);
}

test "aws_sign_request_excludes_unsigned_headers" {
    own url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m/converse";
    own headers: map<string, string> = {
        "Content-Type": "application/json",
        "User-Agent": "baml-test/1.0",
        "Authorization": "stale",
        "X-Amzn-Trace-Id": "Root=1-2-3",
        "Transfer-Encoding": "chunked",
        "X-Custom": "ok",
    };
    own signed = ai.internal._aws_sign_request(
        _aws_test_request("POST", url, own headers, "{}"),
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );
    own auth = signed.headers.get("authorization") ?? "";
    assert.contains(auth, "SignedHeaders=content-type;host;x-amz-date;x-custom,");
    assert.equal(signed.headers.get("Authorization"), null);
}

test "aws_sign_request_partial_explicit_credentials_throws_access_error" {
    own url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m/converse";
    own req = _aws_test_request("POST", url, { "content-type": "application/json" }, "{}");

    // Missing secret_access_key
    own msg1 = {
        own _ = ai.internal._aws_sign_request(
            req,
            "bedrock",
            "us-east-1",
            null,
            "AKIAIOSFODNN7EXAMPLE",
            null,
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg1, "secret_access_key not set");

    // Missing access_key_id
    own msg2 = {
        own _ = ai.internal._aws_sign_request(
            req,
            "bedrock",
            "us-east-1",
            null,
            null,
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg2, "access_key_id not set");

    // Lone session_token
    own msg3 = {
        own _ = ai.internal._aws_sign_request(
            req,
            "bedrock",
            "us-east-1",
            null,
            null,
            null,
            "lone-token",
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg3, "access_key_id, secret_access_key not set");
}

test "aws_sign_request_invalid_url_throws_access_error_without_leaking_url" {
    own req_no_scheme = _aws_test_request(
        "POST",
        "bedrock.example/model?api_key=SEKRIT",
        {},
        "{}",
    );
    own msg1 = {
        own _ = ai.internal._aws_sign_request(
            req_no_scheme,
            "bedrock",
            "us-east-1",
            null,
            "AKID",
            "secret",
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg1, "no scheme");
    assert.is_true(!msg1.includes("SEKRIT"));

    own req_no_host = _aws_test_request(
        "POST",
        "https:///model?api_key=SEKRIT",
        {},
        "{}",
    );
    own msg2 = {
        own _ = ai.internal._aws_sign_request(
            req_no_host,
            "bedrock",
            "us-east-1",
            null,
            "AKID",
            "secret",
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg2, "no host");
    assert.is_true(!msg2.includes("SEKRIT"));

    own req_bad_port = _aws_test_request(
        "POST",
        "https://example.com:bogus/path?api_key=SEKRIT",
        {},
        "{}",
    );
    own msg3 = {
        own _ = ai.internal._aws_sign_request(
            req_bad_port,
            "bedrock",
            "us-east-1",
            null,
            "AKID",
            "secret",
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg3, "invalid host or port");
    assert.is_true(!msg3.includes("SEKRIT"));

    own req_bad_ipv6 = _aws_test_request(
        "POST",
        "https://[g::1]/path?api_key=SEKRIT",
        {},
        "{}",
    );
    own msg4 = {
        own _ = ai.internal._aws_sign_request(
            req_bad_ipv6,
            "bedrock",
            "us-east-1",
            null,
            "AKID",
            "secret",
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg4, "invalid host or port");
    assert.is_true(!msg4.includes("SEKRIT"));

    own req_bad_scheme = _aws_test_request(
        "POST",
        "1://example.com/path?api_key=SEKRIT",
        {},
        "{}",
    );
    own msg5 = {
        own _ = ai.internal._aws_sign_request(
            req_bad_scheme,
            "bedrock",
            "us-east-1",
            null,
            "AKID",
            "secret",
            null,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
        baml.errors.Io => `unexpected io: ${e.message}`,
    };
    assert.contains(msg5, "invalid scheme");
    assert.is_true(!msg5.includes("SEKRIT"));
}

test "aws_resolve_region_returns_explicit_region" {
    assert.equal(ai.internal._aws_resolve_region("eu-west-1", null), "eu-west-1");
    assert.equal(
        ai.internal._aws_resolve_region("ap-southeast-1", "custom-profile"),
        "ap-southeast-1",
    );
}

// ─── Deterministic SigV4 known-answer vectors & canonicalization ────────────

test "aws_sigv4_get_vanilla_known_answer_vector" {
    // Official aws-sig-v4-test-suite `get-vanilla` case at 2015-08-30T12:36:00Z.
    own creds = ai.internal._AwsCredentials {
        access_key_id: "AKIDEXAMPLE",
        secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        session_token: null,
    };
    own signed = ai.internal._aws_sign_headers_at(
        "GET",
        "https://example.amazonaws.com/",
        {},
        b"",
        creds,
        "us-east-1",
        "service",
        1440938160,
    );
    assert.equal(signed.get("x-amz-date"), "20150830T123600Z");
    assert.equal(
        signed.get("authorization"),
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31",
    );
    assert.equal(signed.get("x-amz-security-token"), null);

    // Backslash in http/https path and raw TAB/LF/CR in path or query sign identically to transport-normalized URLs.
    own signed_backslash = ai.internal._aws_sign_headers_at(
        "GET",
        "https://example.amazonaws.com/a\\b",
        {},
        b"",
        creds,
        "us-east-1",
        "service",
        1440938160,
    );
    own signed_slash = ai.internal._aws_sign_headers_at(
        "GET",
        "https://example.amazonaws.com/a/b",
        {},
        b"",
        creds,
        "us-east-1",
        "service",
        1440938160,
    );
    assert.equal(signed_backslash.get("authorization"), signed_slash.get("authorization"));

    own signed_raw_tab = ai.internal._aws_sign_headers_at(
        "GET",
        "https://example.amazonaws.com/a\tb?k=v\t1",
        {},
        b"",
        creds,
        "us-east-1",
        "service",
        1440938160,
    );
    own signed_clean = ai.internal._aws_sign_headers_at(
        "GET",
        "https://example.amazonaws.com/ab?k=v1",
        {},
        b"",
        creds,
        "us-east-1",
        "service",
        1440938160,
    );
    assert.equal(signed_raw_tab.get("authorization"), signed_clean.get("authorization"));
}

test "aws_sigv4_signing_key_kat" {
    own key = ai.internal._aws_signing_key(
        "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        "20150830",
        "us-east-1",
        "iam",
    );
    own creq = "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/iam/aws4_request\nf536975d06c0309214f805bb90ccff089219ecd68b2577efef23edd43b7e1a59";
    assert.equal(
        baml.crypto.HmacSha256.mac(key, creq.to_utf8()).to_hex(),
        "5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7",
    );
}

test "aws_sigv4_date_formatting" {
    assert.equal(ai.internal._aws_format_date(1440938160), "20150830");
    assert.equal(ai.internal._aws_format_date_time(1440938160), "20150830T123600Z");
    assert.equal(ai.internal._aws_format_date_time(0), "19700101T000000Z");
    assert.equal(ai.internal._aws_format_date_time(1709251199), "20240229T235959Z");
}

test "aws_sigv4_url_host_header_strips_default_port" {
    own p1 = ai.internal._aws_parse_url("https://example.amazonaws.com/");
    assert.equal(ai.internal._aws_host_header(p1), "example.amazonaws.com");

    own p2 = ai.internal._aws_parse_url("https://example.amazonaws.com:443/foo");
    assert.equal(ai.internal._aws_host_header(p2), "example.amazonaws.com");

    own p3 = ai.internal._aws_parse_url("http://example.amazonaws.com:80/bar?x=1#frag");
    assert.equal(ai.internal._aws_host_header(p3), "example.amazonaws.com");
    assert.equal(p3.path, "/bar");
    assert.equal(p3.query, "x=1");

    own p4 = ai.internal._aws_parse_url("http://localhost:4566/model/x/converse");
    assert.equal(ai.internal._aws_host_header(p4), "localhost:4566");
    assert.equal(p4.path, "/model/x/converse");

    // Fragment before `?` must be stripped before splitting query.
    own p5 = ai.internal._aws_parse_url("https://example.com/path#frag?not_query=1");
    assert.equal(p5.path, "/path");
    assert.equal(p5.query, "");

    // Bracketed IPv6 hosts with default, empty, leading-zero, and non-default ports.
    own p6 = ai.internal._aws_parse_url("https://[::1]:443/v1");
    assert.equal(ai.internal._aws_host_header(p6), "[::1]");
    own p7 = ai.internal._aws_parse_url("https://[0:0:0:0:0:0:0:1]:8443/v1");
    assert.equal(ai.internal._aws_host_header(p7), "[::1]:8443");
    own p8 = ai.internal._aws_parse_url("https://EXAMPLE.amazonaws.com:0000000443/v1");
    assert.equal(ai.internal._aws_host_header(p8), "example.amazonaws.com");
    own p9 = ai.internal._aws_parse_url("https://example.amazonaws.com:/v1");
    assert.equal(ai.internal._aws_host_header(p9), "example.amazonaws.com");
    own p10 = ai.internal._aws_parse_url("https://[::1]:/v1");
    assert.equal(ai.internal._aws_host_header(p10), "[::1]");

    // Container credential URL validation accepts empty and zero-padded ports, rejects out-of-range ports.
    ai.internal._aws_validate_container_full_uri("http://127.0.0.1:/credentials");
    ai.internal._aws_validate_container_full_uri("http://127.0.0.1:000080/credentials");
    ai.internal._aws_validate_container_full_uri("http://[::1]:/credentials");
    assert.is_true(!ai.internal._aws_is_valid_port("65536"));
    assert.is_true(!ai.internal._aws_is_valid_port("000065536"));
}

test "aws_sigv4_path_and_query_canonicalization" {
    // Bedrock model path with encoded colon must be double-encoded (`%3A` -> `%253A`).
    assert.equal(
        ai.internal._aws_canonicalize_path(
            "/model/anthropic.claude-3-haiku-20240307-v1%3A0/converse",
        ),
        "/model/anthropic.claude-3-haiku-20240307-v1%253A0/converse",
    );
    assert.equal(ai.internal._aws_canonicalize_path(""), "/");
    assert.equal(ai.internal._aws_canonicalize_path("/a/b/../c/./d/"), "/a/c/d/");
    assert.equal(ai.internal._aws_canonicalize_path("/a//b/"), "/a/b/");
    // Raw spaces match pre-escaped `%20` after transport-compatible serialization + SigV4 double-encoding.
    assert.equal(ai.internal._aws_canonicalize_path("/a b"), "/a%2520b");
    assert.equal(ai.internal._aws_canonicalize_path("/a%20b"), "/a%2520b");
    // Encoded dot segments normalize like WHATWG URL / transport (before slash collapsing).
    assert.equal(ai.internal._aws_canonicalize_path("/a/%2e%2e/b"), "/b");
    assert.equal(ai.internal._aws_canonicalize_path("/a//%2e%2e/b"), "/a/b");
    assert.equal(ai.internal._aws_canonicalize_path("/a/%2E/b"), "/a/b");
    // WHATWG URL path preprocessing: raw TAB/LF/CR removed; `\` maps to `/` for http/https only.
    assert.equal(ai.internal._aws_canonicalize_path("/a\\b"), "/a/b");
    assert.equal(ai.internal._aws_canonicalize_path("/a\\..\\b"), "/b");
    assert.equal(ai.internal._aws_canonicalize_path_for_scheme("/a\\b", "custom"), "/a%5Cb");
    assert.equal(ai.internal._aws_canonicalize_path("/a\tb\nc\rd"), "/abcd");
    assert.equal(ai.internal._aws_canonicalize_path("/a%09b"), "/a%2509b");

    // Query params sorted by (key, value), decode-then-encode (no double-encoding).
    assert.equal(ai.internal._aws_canonicalize_query(""), "");
    assert.equal(
        ai.internal._aws_canonicalize_query("b=2&a=1&b=1&empty"),
        "a=1&b=1&b=2&empty=",
    );
    assert.equal(
        ai.internal._aws_canonicalize_query("k=hello%20world&raw=a/b:c"),
        "k=hello%20world&raw=a%2Fb%3Ac",
    );
    assert.equal(
        ai.internal._aws_canonicalize_query("k=v\t1&a=b\r\n2&e=%09"),
        "a=b2&e=%09&k=v1",
    );

    // Header trim_all: trims leading/trailing ASCII spaces and collapses runs.
    assert.equal(ai.internal._aws_trim_all("   hello   world  "), "hello world");
}

// ─── INI parser, profile region resolution, JSON parsers, command split, SHA-1

test "aws_ini_parser_and_profile_region_resolution" {
    own ini = ai.internal._aws_parse_ini(
        "# top comment\n[default]\naws_access_key_id = AKIA\nregion = us-east-1 ; trailing\nurl = http://x/a#b\n\n[profile work]\nregion = us-west-2 # note\n\n[profile child]\nsource_profile = work\n\n[profile loop_a]\nsource_profile = loop_b\n\n[profile loop_b]\nsource_profile = loop_a\n",
    );
    borrow def = ini.get("default");
    assert.not_null(def);
    assert.equal(def?.get("aws_access_key_id"), "AKIA");
    assert.equal(def?.get("region"), "us-east-1");
    assert.equal(def?.get("url"), "http://x/a#b");

    assert.equal(ini.get("profile work")?.get("region"), "us-west-2");

    // Config section mapping rules.
    assert.equal(ai.internal._aws_config_section_to_profile("default"), "default");
    assert.equal(ai.internal._aws_config_section_to_profile("profile work"), "work");
    assert.equal(ai.internal._aws_config_section_to_profile("sso-session my"), null);
    assert.equal(ai.internal._aws_config_section_to_profile("work"), null);

    // Profile region resolution with source_profile chaining and cycle detection.
    own profiles: map<string, map<string, string>> = {
        "default": { "region": "us-east-1" },
        "work": { "region": "us-west-2" },
        "child": { "source_profile": "work" },
        "loop_a": { "source_profile": "loop_b" },
        "loop_b": { "source_profile": "loop_a" },
    };
    assert.equal(ai.internal._aws_resolve_region_from_profiles(profiles, "default"), "us-east-1");
    assert.equal(ai.internal._aws_resolve_region_from_profiles(profiles, "child"), "us-west-2");
    assert.equal(ai.internal._aws_resolve_region_from_profiles(profiles, "loop_a"), null);
    assert.equal(ai.internal._aws_resolve_region_from_profiles(profiles, "missing"), null);
}

test "aws_credential_json_parsers" {
    // credential_process v1
    own cp = ai.internal._aws_parse_credential_process(
        `{"Version":1,"AccessKeyId":"AKID","SecretAccessKey":"SEC","SessionToken":"TOK"}`,
    );
    assert.equal(cp.access_key_id, "AKID");
    assert.equal(cp.secret_access_key, "SEC");
    assert.equal(cp.session_token, "TOK");

    // credential_process rejects wrong Version
    own bad_ver = {
        own _ = ai.internal._aws_parse_credential_process(
            `{"Version":2,"AccessKeyId":"A","SecretAccessKey":"B"}`,
        );
        ""
    } catch (e) {
        baml.errors.AccessError => e.message,
    };
    assert.contains(bad_ver, "Version == 1");

    // Refreshable ECS/IMDS JSON
    own imds = ai.internal._aws_parse_refreshable_credentials(
        `{"Code":"Success","AccessKeyId":"ASIA","SecretAccessKey":"SECRET","Token":"TOKEN","Expiration":"2030-01-01T00:00:00Z"}`,
    );
    assert.equal(imds.access_key_id, "ASIA");
    assert.equal(imds.secret_access_key, "SECRET");
    assert.equal(imds.session_token, "TOKEN");

    // Non-Success Code surfaces as Io
    own err_code = {
        own _ = ai.internal._aws_parse_refreshable_credentials(
            `{"Code":"AssumeRoleUnauthorizedAccess","Message":"denied"}`,
        );
        ""
    } catch (e) {
        baml.errors.Io => e.message,
        baml.errors.AccessError => `unexpected access: ${e.message}`,
    };
    assert.contains(err_code, "AssumeRoleUnauthorizedAccess");
}

test "aws_split_command_quotes_and_escapes" {
    assert.equal(
        ai.internal._aws_split_command("aws-vault exec prod --json"),
        ["aws-vault", "exec", "prod", "--json"],
    );
    assert.equal(
        ai.internal._aws_split_command(
            "/usr/bin/creds --profile \"my profile\" --note 'a b' --path a\\ b",
        ),
        ["/usr/bin/creds", "--profile", "my profile", "--note", "a b", "--path", "a b"],
    );
    assert.equal(
        ai.internal._aws_split_command("creds '; rm -rf /'"),
        ["creds", "; rm -rf /"],
    );
    assert.equal(ai.internal._aws_split_command(""), null);
    assert.equal(ai.internal._aws_split_command("   "), null);
    assert.equal(ai.internal._aws_split_command("creds \"unterminated"), null);
}

test "aws_sha1_known_answer_vectors" {
    assert.equal(
        ai.internal._aws_sha1_hex(b""),
        "da39a3ee5e6b4b0d3255bfef95601890afd80709",
    );
    assert.equal(
        ai.internal._aws_sha1_hex("abc".to_utf8()),
        "a9993e364706816aba3e25717850c26c9cd0d89d",
    );
    assert.equal(
        ai.internal._aws_sha1_hex(
            "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_utf8(),
        ),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1",
    );
}
