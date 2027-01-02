// Tests for Google Cloud OAuth2 / ADC authentication and credential-file
// diagnostics (`ai.internal._gcp_access_token`, `ai.internal._gcp_project_id`,
// `ai.internal._gcp_quota_project_id`,
// `ai.internal._describe_unreadable_credential_file`).

/// Throwaway 2048-bit PKCS#8 RSA private key (same test fixture as
/// `crypto/rsa.baml`).
function gcp_test_rsa_pkcs8_pem() -> string throws never {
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

function gcp_fake_sa_json() -> string {
    own doc: map<string, string> = {
        "type": "service_account",
        "project_id": "gcp-test-proj",
        "quota_project_id": "gcp-quota-proj",
        "private_key_id": "secret-key-id-9999",
        "private_key": "-----BEGIN PRIVATE KEY-----\nSECRETMATERIALDONOTLEAK\n-----END PRIVATE KEY-----\n",
        "client_email": "bot@gcp-test-proj.iam.gserviceaccount.com",
    };
    baml.json.stringify(doc)
}

function gcp_access_token_error(credentials_json: string?, scope: string) -> string {
    own out = ai.internal._gcp_access_token(credentials_json, scope) catch (e) {
        own access: baml.errors.AccessError => `AccessError:${access.message}`,
        own io: baml.errors.Io => `Io:${io.message}`,
    };
    out
}

// ─── _describe_unreadable_credential_file ────────────────────────────────────

test "describe_unreadable_plain_json_path_includes_path_and_read_error" {
    own msg = ai.internal._describe_unreadable_credential_file(
        "Vertex AI credentials_file",
        "/etc/gcp/key.json",
        "No such file or directory",
        "credentials_json",
    );
    assert.equal(
        msg,
        "Vertex AI credentials_file points to '/etc/gcp/key.json' but the file could not be read: No such file or directory",
    )
}

test "describe_unreadable_document_gives_hint_and_hides_secrets" {
    own sa = gcp_fake_sa_json();
    own msg = ai.internal._describe_unreadable_credential_file(
        "Vertex AI credentials_file",
        sa,
        "filename too long",
        "credentials_json",
    );
    assert.is_true(msg.includes("Vertex AI credentials_file holds a service_account credential document ("));
    assert.is_true(msg.includes("characters, not shown), but it must be a file path; pass the document through credentials_json instead"));
    assert.is_true(!msg.includes("SECRETMATERIALDONOTLEAK"));
    assert.is_true(!msg.includes("secret-key-id-9999"));
    assert.is_true(!msg.includes("filename too long"))
}

test "describe_unreadable_wrapped_and_vowel_and_unknown_documents" {
    own auth_user = baml.json.stringify({
        "type": "authorized_user",
        "client_secret": "TOPSECRET_AU",
    });
    own msg_au = ai.internal._describe_unreadable_credential_file(
        "setting",
        auth_user,
        "err",
        "credentials_json",
    );
    assert.is_true(msg_au.includes("setting holds an authorized_user credential document ("));
    assert.is_true(!msg_au.includes("TOPSECRET_AU"));

    own wrapped = baml.json.stringify(auth_user);
    own msg_wrapped = ai.internal._describe_unreadable_credential_file(
        "setting",
        wrapped,
        "err",
        "credentials_json",
    );
    assert.is_true(msg_wrapped.includes("setting holds an authorized_user credential document ("));
    assert.is_true(!msg_wrapped.includes("TOPSECRET_AU"));

    own unknown = `{"type":"custom_secret_kind","token":"SHOULD_NOT_SHOW"}`;
    own msg_unknown = ai.internal._describe_unreadable_credential_file(
        "setting",
        unknown,
        "err",
        "credentials_json",
    );
    assert.is_true(msg_unknown.includes("setting holds a JSON document ("));
    assert.is_true(!msg_unknown.includes("custom_secret_kind"));
    assert.is_true(!msg_unknown.includes("SHOULD_NOT_SHOW"))
}

test "describe_unreadable_empty_quoted_padded_and_unrecognized" {
    assert.equal(
        ai.internal._describe_unreadable_credential_file("MY_OPT", "   \t ", "enoent", "doc_opt"),
        "MY_OPT is set but empty",
    );
    assert.equal(
        ai.internal._describe_unreadable_credential_file("MY_OPT", `"/creds/key.json"`, "enoent", "doc_opt"),
        "MY_OPT holds the path '/creds/key.json' wrapped in quotes; set it without the quotes",
    );
    assert.equal(
        ai.internal._describe_unreadable_credential_file("MY_OPT", "  /creds/key.JSON \n", "enoent", "doc_opt"),
        "MY_OPT holds the path '/creds/key.JSON' with whitespace around it; set it without the whitespace",
    );
    own opaque = "ya29.a0-secret-token";
    own msg = ai.internal._describe_unreadable_credential_file("MY_OPT", opaque, "enoent", "doc_opt");
    assert.equal(
        msg,
        "MY_OPT does not name a readable file (the value, 20 characters, is not shown because it does not look like a path to a .json file)",
    );
    assert.is_true(!msg.includes("secret-token"))
}

// ─── _gcp_access_token error classification & secret safety ──────────────────

test "gcp_access_token_broken_inline_json_throws_access_error_without_leaking" {
    own broken = gcp_fake_sa_json();
    own msg = gcp_access_token_error(broken, "https://www.googleapis.com/auth/cloud-platform");
    assert.is_true(msg.starts_with("AccessError:Google Cloud:"));
    assert.is_true(!msg.includes("SECRETMATERIALDONOTLEAK"));
    assert.is_true(!msg.includes("secret-key-id-9999"));

    own malformed = `{ not valid json SUPER_SECRET_VALUE`;
    own msg2 = gcp_access_token_error(malformed, "scope");
    assert.is_true(msg2.starts_with("AccessError:Google Cloud: the inline credential is not a credential document: it is not a JSON object ("));
    assert.is_true(!msg2.includes("SUPER_SECRET_VALUE"))
}

test "gcp_access_token_path_in_credentials_json_gives_credentials_file_hint" {
    own msg = gcp_access_token_error("/creds/service-account.json", "scope");
    assert.equal(
        msg,
        "AccessError:Google Cloud: the inline credential is not a credential document: it looks like the path '/creds/service-account.json', which goes in credentials_file",
    );
    own empty_msg = gcp_access_token_error("  ", "scope");
    assert.equal(
        empty_msg,
        "AccessError:Google Cloud: the inline credential is not a credential document: it is empty",
    )
}

// ─── _gcp_project_id & _gcp_quota_project_id ─────────────────────────────────

test "gcp_project_id_reads_inline_and_wrapped_documents" {
    own sa = baml.json.stringify({
        "type": "service_account",
        "project_id": "inline-proj-1",
        "quota_project_id": "quota-proj-1",
    });
    assert.equal(ai.internal._gcp_project_id(sa), "inline-proj-1");

    // JSON-string-wrapped document (e.g. from `vercel env pull`).
    own wrapped = baml.json.stringify(sa);
    assert.equal(ai.internal._gcp_project_id(wrapped), "inline-proj-1");

    // `authorized_user` falls back to `quota_project_id`.
    own au = baml.json.stringify({
        "type": "authorized_user",
        "quota_project_id": "au-quota-proj",
    });
    assert.equal(ai.internal._gcp_project_id(au), "au-quota-proj")
}

test "gcp_quota_project_id_reads_inline_and_wrapped_documents" {
    own doc = baml.json.stringify({
        "type": "authorized_user",
        "quota_project_id": "doc-quota-proj",
    });
    own expected = match (baml.env.get("GOOGLE_CLOUD_QUOTA_PROJECT")) {
        borrow v: string => v.trim(),
        null => "doc-quota-proj",
    };
    assert.equal(ai.internal._gcp_quota_project_id(doc), expected);
    assert.equal(ai.internal._gcp_quota_project_id(baml.json.stringify(doc)), expected)
}

// ─── Loopback HTTP tests (excluded on WASM where http.Server is unavailable) ─

class GcpRecordedRequest {
    method: string,
    url: string,
    content_type: string?,
    body: string,
}

function gcp_run_service_account_loopback() -> string {
    own recorded = baml.sync.Mutex.new<GcpRecordedRequest[]>([]);
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response throws never {
                recorded.with((g) -> {
                    g.push(GcpRecordedRequest {
                        method: req.method,
                        url: req.url,
                        content_type: req.headers.get("content-type"),
                        body: req.body,
                    });
                });
                own body = `{"access_token":"ya29.sa-loopback-token","token_type":"Bearer","expires_in":3600}`;
                baml.http.Response.new(200, { "content-type": "application/json" }, body.to_utf8())
            })
        };
        defer { own _ = task.cancel(); }

        own token_uri = `http://${server.addr()}/oauth2/token`;
        own sa = baml.json.stringify({
            "type": "service_account",
            "project_id": "loopback-proj",
            "client_email": "sa@loopback-proj.iam.gserviceaccount.com",
            "private_key": gcp_test_rsa_pkcs8_pem(),
            "token_uri": token_uri,
        });
        own scope = "https://www.googleapis.com/auth/cloud-platform";
        own first = ai.internal._gcp_access_token(sa, scope);
        // Second call with identical credential material & scope hits the per-engine cache.
        own second = ai.internal._gcp_access_token(sa, scope);

        assert.equal(first, "ya29.sa-loopback-token");
        assert.equal(second, "ya29.sa-loopback-token");
        recorded.with((rec) -> {
        assert.equal(rec.length(), 1);
        borrow req = rec[0];
        assert.equal(req.method, "POST");
        assert.equal(req.url, "/oauth2/token");
        assert.equal(req.content_type, "application/x-www-form-urlencoded");
        assert.is_true(req.body.starts_with("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant%2Dtype%3Ajwt%2Dbearer&assertion="));

        // Verify the JWT assertion has 3 base64url segments (`header.claims.sig`) and RS256 header.
        own assertion = req.body.slice(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant%2Dtype%3Ajwt%2Dbearer&assertion=".length(),
            req.body.length(),
        );
        own jwt_parts = assertion.split("%2E");
        assert.equal(jwt_parts.length(), 3);
        own h_b64 = jwt_parts[0].replace_all("%2D", "-").replace_all("%5F", "_");
        own c_b64 = jwt_parts[1].replace_all("%2D", "-").replace_all("%5F", "_");
        own s_b64 = jwt_parts[2].replace_all("%2D", "-").replace_all("%5F", "_");
        own header_json = uint8array.from_base64(h_b64).to_string();
        own header = baml.json.parse(header_json);
        assert.equal(baml.json.field(header, "alg"), "RS256");
        assert.equal(baml.json.field(header, "typ"), "JWT");
        own claims_json = uint8array.from_base64(c_b64).to_string();
        own claims = baml.json.parse(claims_json);
        assert.equal(baml.json.field(claims, "iss"), "sa@loopback-proj.iam.gserviceaccount.com");
        assert.equal(baml.json.field(claims, "scope"), scope);
        assert.equal(baml.json.field(claims, "aud"), token_uri);
        own iat = match (baml.json.field(claims, "iat")) {
            borrow n: int => n,
            _ => -1,
        };
        own exp = match (baml.json.field(claims, "exp")) {
            borrow n: int => n,
            _ => -1,
        };
        assert.is_true(iat > 0);
        assert.equal(exp - iat, 3600);
        own sig_bytes = uint8array.from_base64(s_b64);
        assert.equal(sig_bytes.length(), 256);
        // RSASSA-PKCS1-v1_5 with SHA-256 is deterministic: verify the signature bytes
        // match signing the exact captured `<header>.<claims>` with the fixture key.
        own expected_sig = baml.crypto.RsaSha256.from_pkcs8_pem(gcp_test_rsa_pkcs8_pem())
            .sign(`${h_b64}.${c_b64}`.to_utf8());
        assert.equal(sig_bytes.to_hex(), expected_sig.to_hex());

        first
        })
    }
}

test "gcp_service_account_rs256_jwt_minting_and_caching_loopback" {
    assert.equal(gcp_run_service_account_loopback(), "ya29.sa-loopback-token")
}

function gcp_run_authorized_user_loopback() -> string {
    own recorded = baml.sync.Mutex.new<GcpRecordedRequest[]>([]);
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response throws never {
                recorded.with((g) -> {
                    g.push(GcpRecordedRequest {
                        method: req.method,
                        url: req.url,
                        content_type: req.headers.get("content-type"),
                        body: req.body,
                    });
                });
                own body = `{"access_token":"ya29.au-loopback-token","token_type":"Bearer","expires_in":3600}`;
                baml.http.Response.new(200, { "content-type": "application/json" }, body.to_utf8())
            })
        };
        defer { own _ = task.cancel(); }

        own token_uri = `http://${server.addr()}/token`;
        own au = baml.json.stringify({
            "type": "authorized_user",
            "client_id": "cid-1",
            "client_secret": "csec-1",
            "refresh_token": "rtok-1",
            "token_uri": token_uri,
        });
        own token = ai.internal._gcp_access_token(au, "https://www.googleapis.com/auth/cloud-platform");
        recorded.with((rec) -> {
        assert.equal(rec.length(), 1);
        assert.equal(rec[0].method, "POST");
        assert.equal(rec[0].url, "/token");
        assert.is_true(rec[0].body.includes("grant_type=refresh_token"));
        assert.is_true(rec[0].body.includes("client_id=cid%2D1"));
        assert.is_true(rec[0].body.includes("client_secret=csec%2D1"));
        assert.is_true(rec[0].body.includes("refresh_token=rtok%2D1"));
        token
        })
    }
}

test "gcp_authorized_user_refresh_grant_loopback" {
    assert.equal(gcp_run_authorized_user_loopback(), "ya29.au-loopback-token")
}

function gcp_run_token_endpoint_error_loopback() -> string {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own task = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response throws never {
                if (req.url == "/oauth-err") {
                    own body = `{"error":"invalid_grant","error_description":"Token expired"}`;
                    baml.http.Response.new(400, { "content-type": "application/json" }, body.to_utf8())
                } else if (req.url == "/oauth-echo-secret") {
                    own body = `{"error":"invalid_grant","error_description":"bad refresh_token=rtok-secret-echo-999"}`;
                    baml.http.Response.new(400, { "content-type": "application/json" }, body.to_utf8())
                } else {
                    own body = "opaque server secret dump DO_NOT_ECHO";
                    baml.http.Response.new(500, { "content-type": "text/plain" }, body.to_utf8())
                }
            })
        };
        defer { own _ = task.cancel(); }

        own doc1 = baml.json.stringify({
            "type": "authorized_user",
            "client_id": "cid-err-1",
            "client_secret": "csec-err-1",
            "refresh_token": "rtok-err-1",
            "token_uri": `http://${server.addr()}/oauth-err`,
        });
        own msg1 = gcp_access_token_error(doc1, "scope");
        assert.equal(
            msg1,
            "AccessError:Google Cloud: token endpoint returned status 400: invalid_grant: Token expired",
        );

        own doc2 = baml.json.stringify({
            "type": "authorized_user",
            "client_id": "cid-err-2",
            "client_secret": "csec-err-2",
            "refresh_token": "rtok-err-2",
            "token_uri": `http://${server.addr()}/raw-err`,
        });
        own msg2 = gcp_access_token_error(doc2, "scope");
        assert.equal(
            msg2,
            "AccessError:Google Cloud: token endpoint returned status 500: a 37-byte body (not shown)",
        );
        assert.is_true(!msg2.includes("DO_NOT_ECHO"));

        own doc3 = baml.json.stringify({
            "type": "authorized_user",
            "client_id": "cid-err-3",
            "client_secret": "csec-err-3",
            "refresh_token": "rtok-secret-echo-999",
            "token_uri": `http://${server.addr()}/oauth-echo-secret`,
        });
        own msg3 = gcp_access_token_error(doc3, "scope");
        assert.is_true(msg3.includes("invalid_grant"));
        assert.is_true(!msg3.includes("rtok-secret-echo-999"));
        assert.is_true(msg3.includes("[REDACTED]"));
        "ok"
    }
}

test "gcp_token_endpoint_error_sanitization_loopback" {
    assert.equal(gcp_run_token_endpoint_error_loopback(), "ok")
}

test "gcp_redact_error_urls_preserves_unicode_offsets" {
    own input = "İİİİİİ failed HTTP://user:pass@sts.example.com:8443/v1/tok?secret=TOPSECRET#frag";
    own redacted = ai.internal._gcp_redact_error_urls(input);
    assert.equal(redacted, "İİİİİİ failed HTTP://sts.example.com:8443");
    assert.is_true(!redacted.includes("TOPSECRET"));
    assert.is_true(!redacted.includes("pass"));
}
