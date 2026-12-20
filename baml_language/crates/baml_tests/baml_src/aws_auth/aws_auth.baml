// Tests for `ai.internal._aws_sign_request` and `ai.internal._aws_resolve_region`.

function _aws_test_request(
    method: string,
    url: string,
    headers: map<string, string>,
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
    let url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-3-5-haiku-20241022-v1%3A0/converse";
    let orig_headers: map<string, string> = { "content-type": "application/json" };
    let req = _aws_test_request("POST", url, orig_headers, "{}");

    let signed = ai.internal._aws_sign_request(
        req,
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );

    let amz_date = signed.headers.get("x-amz-date") ?? "";
    assert.equal(amz_date.length(), 16);
    assert.equal(amz_date.at(8), "T");
    assert.equal(amz_date.at(15), "Z");

    let date_stamp = amz_date.slice(0, 8);
    assert.is_true(date_stamp.is_ascii_numeric());

    let auth = signed.headers.get("authorization") ?? "";
    let expected_prefix = `AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/${date_stamp}/us-east-1/bedrock/aws4_request, SignedHeaders=content-type;host;x-amz-date, Signature=`;
    assert.is_true(auth.starts_with(expected_prefix));

    let sig = auth.slice(expected_prefix.length(), auth.length());
    assert.equal(sig.length(), 64);
    assert.is_true(sig.is_ascii_hex());

    assert.equal(signed.headers.get("x-amz-security-token"), null);
    assert.equal(signed.headers.get("content-type"), "application/json");
    // Original request headers must not be mutated in place.
    assert.equal(req.headers.get("authorization"), null);
}

test "aws_sign_request_with_session_token_sets_security_token_header" {
    let url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m/converse";
    let req = _aws_test_request("POST", url, { "content-type": "application/json" }, "{}");

    let signed = ai.internal._aws_sign_request(
        req,
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "FwoGZXIvYXdzEBYaDH",
    );

    assert.equal(signed.headers.get("x-amz-security-token"), "FwoGZXIvYXdzEBYaDH");
    let auth = signed.headers.get("authorization") ?? "";
    assert.contains(auth, "SignedHeaders=content-type;host;x-amz-date;x-amz-security-token");
}

test "aws_sign_request_signature_covers_body_headers_and_url" {
    let url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m%3A1/converse?b=hello%20world&a=1";
    let base_headers: map<string, string> = { "content-type": "application/json" };

    let signed_a = ai.internal._aws_sign_request(
        _aws_test_request("POST", url, base_headers, `{"a":1}`),
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );
    let signed_b = ai.internal._aws_sign_request(
        _aws_test_request("POST", url, base_headers, `{"a":2}`),
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );
    assert.is_true(
        (signed_a.headers.get("authorization") ?? "")
            != (signed_b.headers.get("authorization") ?? ""),
    );

    let extra_headers: map<string, string> = {
        "content-type": "application/json",
        "X-Custom": "v",
    };
    let signed_h = ai.internal._aws_sign_request(
        _aws_test_request("POST", url, extra_headers, `{"a":1}`),
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );
    let auth_h = signed_h.headers.get("authorization") ?? "";
    assert.contains(auth_h, "SignedHeaders=content-type;host;x-amz-date;x-custom");
    assert.is_true(auth_h != (signed_a.headers.get("authorization") ?? ""));

    let other_url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m%3A2/converse?b=hello%20world&a=2";
    let signed_u = ai.internal._aws_sign_request(
        _aws_test_request("POST", other_url, base_headers, `{"a":1}`),
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );
    assert.is_true(
        (signed_u.headers.get("authorization") ?? "")
            != (signed_a.headers.get("authorization") ?? ""),
    );
}

test "aws_sign_request_excludes_unsigned_headers" {
    let url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m/converse";
    let headers: map<string, string> = {
        "Content-Type": "application/json",
        "User-Agent": "baml-test/1.0",
        "Authorization": "stale",
        "X-Amzn-Trace-Id": "Root=1-2-3",
        "Transfer-Encoding": "chunked",
        "X-Custom": "ok",
    };
    let signed = ai.internal._aws_sign_request(
        _aws_test_request("POST", url, headers, "{}"),
        "bedrock",
        "us-east-1",
        null,
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        null,
    );
    let auth = signed.headers.get("authorization") ?? "";
    assert.contains(auth, "SignedHeaders=content-type;host;x-amz-date;x-custom,");
}

test "aws_sign_request_partial_explicit_credentials_throws_access_error" {
    let url = "https://bedrock-runtime.us-east-1.amazonaws.com/model/m/converse";
    let req = _aws_test_request("POST", url, { "content-type": "application/json" }, "{}");

    // Missing secret_access_key
    let msg1 = {
        let _ = ai.internal._aws_sign_request(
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
    let msg2 = {
        let _ = ai.internal._aws_sign_request(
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
    let msg3 = {
        let _ = ai.internal._aws_sign_request(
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
    let req_no_scheme = _aws_test_request(
        "POST",
        "bedrock.example/model?api_key=SEKRIT",
        {},
        "{}",
    );
    let msg1 = {
        let _ = ai.internal._aws_sign_request(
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

    let req_no_host = _aws_test_request(
        "POST",
        "https:///model?api_key=SEKRIT",
        {},
        "{}",
    );
    let msg2 = {
        let _ = ai.internal._aws_sign_request(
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
}

test "aws_resolve_region_returns_explicit_region" {
    assert.equal(ai.internal._aws_resolve_region("eu-west-1", null), "eu-west-1");
    assert.equal(
        ai.internal._aws_resolve_region("ap-southeast-1", "custom-profile"),
        "ap-southeast-1",
    );
}
