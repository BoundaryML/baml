// Pure-BAML Google Cloud OAuth2 / Application Default Credentials (ADC)
// authentication and credential-file diagnostics.
//
// Implements:
//   - `ai.internal._gcp_access_token`
//   - `ai.internal._describe_unreadable_credential_file`
//   - `ai.internal._gcp_project_id`
//   - `ai.internal._gcp_quota_project_id`
//
// Mirrors `forks/google-cloud-auth` and `crates/sys_auth/src/gcp.rs` across
// both native and VM runtimes, using `baml.crypto.RsaSha256` for RS256 JWT
// signing and `baml.sync.atomic` for concurrent-safe per-engine token
// caching.

// ─── Constants & token cache ─────────────────────────────────────────────────

const _GCP_CLOUD_PLATFORM_SCOPE: string = "https://www.googleapis.com/auth/cloud-platform";
const _GCP_DEFAULT_TOKEN_URI: string = "https://oauth2.googleapis.com/token";
const _GCP_DEFAULT_STS_TOKEN_URL: string = "https://sts.googleapis.com/v1/token";
const _GCP_METADATA_TOKEN_URL: string =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";
const _GCP_METADATA_PROJECT_URL: string =
    "http://metadata.google.internal/computeMetadata/v1/project/project-id";

/// Re-mint when a cached token is within this window of its expiry (3m45s).
const _GCP_REFRESH_THRESHOLD_SECS: bigint = 225n;

/// The longest provider-supplied text an error carries.
const _GCP_MAX_ERROR_TEXT: int = 300;

class _GcpToken {
    access_token: string,
    /// Unix seconds when the token expires; `null` means no expiry was
    /// reported (google-auth treats such tokens as never expiring).
    expires_at: bigint?,
}

class _GcpTokenCache {
    tokens: map<string, _GcpToken>,
}

const _GCP_TOKEN_CACHE: _GcpTokenCache = _GcpTokenCache { tokens: {} };

class _GcpHttpResponse {
    status: int,
    body: string,
    url: string,
}

class _GcpParsedDocument {
    text: string,
    doc: map<string, baml.json.json>,
}

// ─── PathSetting classification (secret-safe diagnostics) ────────────────────

class _GcpPathEmpty {}

class _GcpPathPlain {
    path: string,
}

class _GcpPathQuoted {
    path: string,
}

class _GcpPathPadded {
    path: string,
}

class _GcpPathDocument {
    kind: string?,
    length: int,
}

class _GcpPathUnrecognized {
    length: int,
}

type _GcpPathSetting = _GcpPathEmpty
    | _GcpPathPlain
    | _GcpPathQuoted
    | _GcpPathPadded
    | _GcpPathDocument
    | _GcpPathUnrecognized;

function _gcp_is_known_credential_type(type_field: string) -> bool throws never {
    type_field == "authorized_user"
        || type_field == "service_account"
        || type_field == "external_account"
        || type_field == "external_account_authorized_user"
        || type_field == "impersonated_service_account"
        || type_field == "gdch_service_account"
}

function _gcp_document_kind(doc: map<string, baml.json.json>) -> string? throws never {
    match (doc.get("type")) {
        let t: string => if (_gcp_is_known_credential_type(t)) {
            t
        } else {
            null
        },
        _ => null,
    }
}

/// `text` as a credential document: itself when it is a JSON object, or the
/// text a JSON string holds when that is one (`vercel env pull` and friends
/// store documents so). `null` for anything else.
function _gcp_parse_credential_document(text: string) -> _GcpParsedDocument? throws never {
    let parsed = baml.json.parse(text) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    match (parsed) {
        let obj: map<string, baml.json.json> => _GcpParsedDocument {
            text: text,
            doc: obj,
        },
        let inner: string => {
            let inner_parsed = baml.json.parse(inner) catch (_) {
                baml.json.ParseError => {
                    return null;
                },
            };
            match (inner_parsed) {
                let obj: map<string, baml.json.json> => _GcpParsedDocument {
                    text: inner,
                    doc: obj,
                },
                _ => null,
            }
        },
        _ => null,
    }
}

/// Whether an error may quote `value` as a path: one to a `.json` file, with
/// nothing in it that a misplaced document or token has and a path does not.
/// The check errs toward hiding.
function _gcp_is_plain_path(value: string) -> bool throws never {
    if (value.byte_length() > 512) {
        return false;
    }
    let suffix = value.slice(-5, value.length());
    if (suffix.length() != 5 || !suffix.is_ascii() || suffix.to_lower_case() != ".json") {
        return false;
    }
    for (let ch in value.chars()) {
        if (ch == "{" || ch == "}" || ch == "\"" || ch == "'" || ch.is_control()) {
            return false;
        }
    }
    true
}

function _gcp_classify_path_setting(value: string) -> _GcpPathSetting throws never {
    let length = value.length();
    let trimmed = value.trim();
    if (trimmed.is_empty()) {
        return _GcpPathEmpty {};
    }
    if let parsed: _GcpParsedDocument = _gcp_parse_credential_document(value) {
        return _GcpPathDocument {
            kind: _gcp_document_kind(parsed.doc),
            length: length,
        };
    }
    let json_val: baml.json.json = baml.json.parse(value) catch (_) {
        baml.json.ParseError => null,
    };
    match (json_val) {
        let inner: string => {
            if (_gcp_is_plain_path(inner)) {
                return _GcpPathQuoted { path: inner };
            }
            null
        },
        _ => null,
    };
    if (_gcp_is_plain_path(value)) {
        _GcpPathPlain { path: value }
    } else if (_gcp_is_plain_path(trimmed)) {
        _GcpPathPadded { path: trimmed }
    } else {
        _GcpPathUnrecognized { length: length }
    }
}

function _gcp_describe_unreadable_path_setting(held: _GcpPathSetting, setting: string) -> string
    throws never
{
    match (held) {
        _GcpPathEmpty => `${setting} is set but empty`,
        let p: _GcpPathPlain => `${setting} points to '${p.path}' but the file could not be read`,
        let q: _GcpPathQuoted =>
            `${setting} holds the path '${q.path}' wrapped in quotes; set it without the quotes`,
        let d: _GcpPathPadded => `${setting} holds the path '${d.path}' with whitespace around it; set it without the whitespace`,
        let doc: _GcpPathDocument => {
            let document = match (doc.kind) {
                let name: string => {
                    let article = if (
                        name.starts_with("a")
                            || name.starts_with("e")
                            || name.starts_with("i")
                            || name.starts_with("o")
                            || name.starts_with("u")
                    ) {
                        "an"
                    } else {
                        "a"
                    };
                    `${article} ${name} credential document`
                },
                null => "a JSON document",
            };
            `${setting} holds ${document} (${doc.length} characters, not shown), but it must be a file path`
        },
        let u: _GcpPathUnrecognized => `${setting} does not name a readable file (the value, ${u.length} characters, is not shown because it does not look like a path to a .json file)`,
    }
}

/// (internal) Why the credential-file option `setting` names no readable
/// file, from its `value` and the error `read_error` reading it raised.
///
/// A credential document or token put there by mistake must not reach the
/// error, so the value is quoted, with `read_error` (which repeats it), only
/// when it is plainly a path to a `.json` file. A document is named as one,
/// with `document_option` as where it goes; anything else is described by its
/// length.
function _describe_unreadable_credential_file(
    setting: string,
    value: string,
    read_error: string,
    document_option: string,
) -> string throws never {
    let held = _gcp_classify_path_setting(value);
    let described = _gcp_describe_unreadable_path_setting(held, setting);
    match (held) {
        _GcpPathPlain => `${described}: ${read_error}`,
        _GcpPathDocument => `${described}; pass the document through ${document_option} instead`,
        _ => described,
    }
}

function _gcp_not_a_document_message(text: string) -> string throws never {
    let held = _gcp_classify_path_setting(text);
    let reason = match (held) {
        _GcpPathEmpty => "it is empty",
        let p: _GcpPathPlain =>
            `it looks like the path '${p.path}', which goes in credentials_file`,
        let q: _GcpPathQuoted =>
            `it looks like the path '${q.path}', which goes in credentials_file`,
        let d: _GcpPathPadded =>
            `it looks like the path '${d.path}', which goes in credentials_file`,
        _ => `it is not a JSON object (${text.length()} characters, not shown)`,
    };
    `Google Cloud: the inline credential is not a credential document: ${reason}`
}

function _gcp_document(credentials_json: string) -> _GcpParsedDocument
    throws baml.errors.AccessError
{
    match (_gcp_parse_credential_document(credentials_json)) {
        let parsed: _GcpParsedDocument => parsed,
        null => {
            throw baml.errors.AccessError {
                message: _gcp_not_a_document_message(credentials_json),
            };
        },
    }
}

// ─── Small helpers (time, cache, encoding, IO, JSON, timestamps) ─────────────

function _gcp_now_unix() -> bigint throws never {
    let secs = baml.time.Instant.now().to_timestamp_seconds();
    if (secs < 0n) {
        0n
    } else {
        secs
    }
}

function _gcp_zero_byte() -> uint8array throws never {
    baml.Uint8Array.zeroes(1) catch (_) {
        baml.errors.InvalidArgument => b"",
    }
}

/// Cache keys are SHA-256 over the credential material + NUL + scope so the
/// cache map never holds raw credentials and distinct identities never collide.
function _gcp_cache_key(credential_material: string, scope: string) -> string throws never {
    let hasher = baml.crypto.Sha256.new();
    hasher.update(credential_material.to_utf8());
    hasher.update(_gcp_zero_byte());
    hasher.update(scope.to_utf8());
    hasher.finish().to_hex()
}

function _gcp_metadata_cache_key(scope: string) -> string throws never {
    let sep = _gcp_zero_byte();
    let hasher = baml.crypto.Sha256.new();
    hasher.update(sep);
    hasher.update("gce-metadata".to_utf8());
    hasher.update(sep);
    hasher.update(scope.to_utf8());
    hasher.finish().to_hex()
}

function _gcp_cached_token(key: string) -> string? throws never {
    let now = _gcp_now_unix();
    baml.sync.atomic(_GCP_TOKEN_CACHE, () -> string? throws never {
        match (_GCP_TOKEN_CACHE.tokens.get(key)) {
            null => null,
            let entry: _GcpToken => match (entry.expires_at) {
                null => entry.access_token,
                let exp: bigint => if (now + _GCP_REFRESH_THRESHOLD_SECS < exp) {
                    entry.access_token
                } else {
                    null
                },
            },
        }
    })
}

function _gcp_store_token(key: string, token: _GcpToken) -> void throws never {
    baml.sync.atomic(_GCP_TOKEN_CACHE, () -> void throws never {
        let _ = _GCP_TOKEN_CACHE.tokens.set(key, token);
    })
}

function _gcp_hex_digit(n: int) -> string throws never {
    let digits = "0123456789ABCDEF";
    digits.slice(n, n + 1)
}

/// UTF-8 percent-encoding matching `percent_encoding::NON_ALPHANUMERIC`
/// (encodes every byte outside ASCII `0-9`, `A-Z`, `a-z` as uppercase `%XX`).
function _gcp_percent_encode(s: string) -> string throws never {
    let bytes = s.to_utf8();
    let len = bytes.length();
    let parts: string[] = [];
    let i = 0;
    while (i < len) {
        let b = bytes[i];
        if ((b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122)) {
            let ch = string.from_code_points([b]) catch (_) {
                baml.errors.InvalidArgument => "",
            };
            parts.push(ch);
        } else {
            let hi = _gcp_hex_digit((b >> 4) & 15);
            let lo = _gcp_hex_digit(b & 15);
            parts.push(`%${hi}${lo}`);
        }
        i += 1;
    }
    parts.join("")
}

function _gcp_base64url_no_pad(bytes: uint8array) -> string throws never {
    bytes
        .to_base64()
        .replace_all("+", "-")
        .replace_all("/", "_")
        .replace_all("=", "")
}

function _gcp_env(key: string) -> string? throws never {
    baml.env.get(key) catch (_) {
        baml.errors.Io => null,
        baml.errors.ParseError => null,
    }
}

function _gcp_read_file(path: string) -> string? throws never {
    baml.fs.read(path) catch (_) {
        baml.errors.Io => null,
        baml.errors.ParseError => null,
    }
}

/// Finds the earliest case-insensitive `http://` or `https://` character offset
/// in `s` without lowercasing `s`, so character offsets stay aligned even when
/// `s` contains characters whose lowercase form expands (e.g. U+0130 `İ`).
function _gcp_find_http_scheme_start(s: string) -> int? throws never {
    let offset = 0;
    let cursor = s;
    while (!cursor.is_empty()) {
        let sep = match (cursor.index_of("://")) {
            let idx: int => idx,
            null => {
                return null;
            },
        };
        if (sep >= 5 && cursor.slice(sep - 5, sep).to_lower_case() == "https") {
            return offset + sep - 5;
        }
        if (sep >= 4 && cursor.slice(sep - 4, sep).to_lower_case() == "http") {
            return offset + sep - 4;
        }
        offset += sep + 3;
        cursor = cursor.slice(sep + 3, cursor.length());
    }
    null
}

/// Redacts embedded `http://` or `https://` URLs (case-insensitively) in
/// transport error messages down to `scheme://host[:port]`, stripping userinfo,
/// path, `?query`, and `#fragment` so credentials in a WIF `credential_source.url`
/// are never echoed in thrown exceptions.
function _gcp_redact_error_urls(msg: string) -> string throws never {
    let out: string[] = [];
    let rest = msg;
    while (!rest.is_empty()) {
        let url_start = match (_gcp_find_http_scheme_start(rest)) {
            let i: int => i,
            null => {
                out.push(rest);
                return out.join("");
            },
        };
        let wrapped_in_parens = url_start > 0 && rest.slice(url_start - 1, url_start) == "(";
        out.push(rest.slice(0, url_start));
        let tail = rest.slice(url_start, rest.length());
        let chars = tail.chars();
        let n = chars.length();
        let url_end = n;
        let i = 0;
        while (i < n) {
            let ch = chars[i];
            if (ch == " " || ch == "'" || ch == "\"" || ch == "\n" || ch == "\r" || ch == "\t") {
                url_end = i;
                break;
            }
            i += 1;
        }
        // Preserve a single outer closing `)` when the URL itself was wrapped in `(...)`.
        if (wrapped_in_parens && url_end > 0 && chars[url_end - 1] == ")") {
            url_end -= 1;
        }
        let raw_url = tail.slice(0, url_end);
        let sep = raw_url.index_of("://") ?? 0;
        let scheme_prefix = raw_url.slice(0, sep + 3);
        let after_scheme = raw_url.slice(sep + 3, raw_url.length());
        let auth_end = after_scheme.length();
        if let slash: int = after_scheme.index_of("/") {
            if (slash < auth_end) {
                auth_end = slash;
            }
        }
        if let qmark: int = after_scheme.index_of("?") {
            if (qmark < auth_end) {
                auth_end = qmark;
            }
        }
        if let hash: int = after_scheme.index_of("#") {
            if (hash < auth_end) {
                auth_end = hash;
            }
        }
        let authority = after_scheme.slice(0, auth_end);
        let host_port = if let at: int = authority.last_index_of("@") {
            authority.slice(at + 1, authority.length())
        } else {
            authority
        };
        out.push(`${scheme_prefix}${host_port}`);
        rest = tail.slice(url_end, n);
    }
    out.join("")
}

/// Validates that a credential-bearing token-exchange or impersonation URL uses
/// `https://` (allowing `http://` only for loopback `localhost`, `127.0.0.0/8`,
/// or `[::1]` so local test servers work without allowing plaintext remote hops).
function _gcp_validate_token_exchange_url(url: string) -> void throws baml.errors.AccessError {
    let sep = match (url.index_of("://")) {
        let idx: int => idx,
        null => {
            throw baml.errors.AccessError {
                message: "Google Cloud: credential exchange URL is not a valid URL",
            };
        },
    };
    let scheme = url.slice(0, sep).to_lower_case();
    let rest = url.slice(sep + 3, url.length());
    let auth_end = rest.length();
    if let slash: int = rest.index_of("/") {
        if (slash < auth_end) {
            auth_end = slash;
        }
    }
    if let qmark: int = rest.index_of("?") {
        if (qmark < auth_end) {
            auth_end = qmark;
        }
    }
    if let hash: int = rest.index_of("#") {
        if (hash < auth_end) {
            auth_end = hash;
        }
    }
    let authority = rest.slice(0, auth_end);
    if (authority.is_empty() || authority.includes("@")) {
        throw baml.errors.AccessError {
            message: "Google Cloud: credential exchange URL has an invalid host",
        };
    }
    if (scheme == "https") {
        return;
    }
    if (scheme != "http") {
        throw baml.errors.AccessError {
            message: `Google Cloud: credential exchange URL must use https (got scheme '${scheme}')`,
        };
    }
    let host = if (authority.starts_with("[")) {
        match (authority.index_of("]")) {
            let close: int => authority.slice(0, close + 1).to_lower_case(),
            null => "",
        }
    } else if let colon: int = authority.last_index_of(":") {
        authority.slice(0, colon).to_lower_case()
    } else {
        authority.to_lower_case()
    };
    if (host == "localhost" || host == "[::1]") {
        return;
    }
    let octets = host.split(".");
    if (octets.length() == 4 && octets[0] == "127") {
        let ok = true;
        for (let part in octets) {
            if (part.is_empty() || part.length() > 3 || !part.is_ascii_numeric()) {
                ok = false;
                break;
            }
            let n = int.parse(part) catch (_) {
                baml.errors.ParseError => -1,
            };
            if (n < 0 || n > 255) {
                ok = false;
                break;
            }
        }
        if (ok) {
            return;
        }
    }
    throw baml.errors.AccessError {
        message: "Google Cloud: credential exchange URL must use https for non-loopback hosts",
    };
}

function _gcp_http(
    method: string,
    url: string,
    headers: map<string, string>,
    body: string,
) -> _GcpHttpResponse throws baml.errors.Io {
    let req = baml.http.Request {
        method: method,
        url: url,
        headers: headers,
        body: body,
        // Match `sys_auth::io_bridge::CREDENTIAL_REQUEST_TIMEOUT_NANOS` (5s
        // total, no separate connect timeout) so non-GCE metadata probes are
        // strictly bounded.
        timeout: baml.time.Duration.from_seconds(5),
        connect_timeout: baml.time.Duration.from_seconds(0),
    };
    let resp = baml.http.send(req) catch (e) {
        let io: baml.errors.Io => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(io.message)}`,
            };
        },
        let timeout: baml.errors.Timeout => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(timeout.message)}`,
            };
        },
        let invalid: baml.errors.InvalidArgument => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(invalid.message)}`,
            };
        },
    };
    let text = resp.text() catch (e) {
        let io: baml.errors.Io => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(io.message)}`,
            };
        },
        let timeout: baml.errors.Timeout => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(timeout.message)}`,
            };
        },
    };
    _GcpHttpResponse {
        status: resp.status_code,
        body: text,
        url: resp.url,
    }
}

function _gcp_stringify(value: unknown) -> string throws baml.errors.AccessError {
    baml.json.stringify(value) catch (_) {
        baml.json.SerializationError => {
            throw baml.errors.AccessError {
                message: "Google Cloud: failed to serialize JSON payload",
            };
        },
    }
}

function _gcp_empty_json_object() -> map<string, baml.json.json> throws never {
    let empty: map<string, baml.json.json> = {};
    empty
}

function _gcp_empty_headers() -> map<string, string> throws never {
    let empty: map<string, string> = {};
    empty
}

function _gcp_parse_json_object(text: string, what: string) -> map<string, baml.json.json>
    throws baml.errors.AccessError
{
    let parsed = baml.json.parse(text) catch (_) {
        baml.json.ParseError => {
            throw baml.errors.AccessError {
                message: `Google Cloud: failed to parse ${what}: invalid JSON`,
            };
        },
    };
    match (parsed) {
        let obj: map<string, baml.json.json> => obj,
        _ => _gcp_empty_json_object(),
    }
}

function _gcp_str_field(
    doc: map<string, baml.json.json>,
    key: string,
    credential_type: string,
) -> string throws baml.errors.AccessError {
    match (doc.get(key)) {
        let s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: `Google Cloud: ${credential_type} ADC missing '${key}'`,
            };
        },
    }
}

function _gcp_opt_str_field(doc: map<string, baml.json.json>, key: string) -> string? throws never {
    match (doc.get(key)) {
        let s: string => s,
        _ => null,
    }
}

function _gcp_opt_u64_field(doc: map<string, baml.json.json>, key: string) -> bigint? throws never {
    match (doc.get(key)) {
        let n: int => if (n >= 0) { 0n + n } else { null },
        let n: bigint => if (n >= 0n) { n } else { null },
        _ => null,
    }
}

/// `text` cut to `_GCP_MAX_ERROR_TEXT` characters, marked when cut, with
/// control characters replaced by spaces so it cannot rewrite a log.
function _gcp_bounded_text(text: string) -> string throws never {
    let chars = text.chars();
    let total = chars.length();
    let limit = if (total > _GCP_MAX_ERROR_TEXT) {
        _GCP_MAX_ERROR_TEXT
    } else {
        total
    };
    let parts: string[] = [];
    let i = 0;
    while (i < limit) {
        let ch = chars[i];
        parts.push(if (ch.is_control()) { " " } else { ch });
        i += 1;
    }
    if (total > _GCP_MAX_ERROR_TEXT) {
        parts.push("…");
    }
    parts.join("")
}

/// Redacts any submitted secret values (raw or percent-encoded) from a provider
/// error text before it can reach an exception message.
function _gcp_redact_secrets(text: string, secrets: string[]) -> string throws never {
    let out = text;
    for (let secret in secrets) {
        if (!secret.is_empty()) {
            out = out.replace_all(secret, "[REDACTED]");
            let encoded = _gcp_percent_encode(secret);
            if (encoded != secret && !encoded.is_empty()) {
                out = out.replace_all(encoded, "[REDACTED]");
            }
        }
    }
    out
}

/// What an error may say about a token or IAM endpoint's error body: only
/// Google's OAuth2 (`error`, `error_description`) and API (`error.status`,
/// `error.message`) fields, each scrubbed of submitted secrets, bounded, and
/// scrubbed of control chars. Any other body is described by its byte length.
function _gcp_describe_error_body(body: string, secrets: string[]) -> string throws never {
    let parsed: baml.json.json = baml.json.parse(body) catch (_) {
        baml.json.ParseError => null,
    };
    let obj: map<string, baml.json.json> = match (parsed) {
        let m: map<string, baml.json.json> => m,
        _ => {
            return `a ${body.byte_length()}-byte body (not shown)`;
        },
    };
    let description: string? = match (obj.get("error_description")) {
        let s: string => _gcp_bounded_text(_gcp_redact_secrets(s, secrets)),
        _ => null,
    };
    let parts: string[] = [];
    match (obj.get("error")) {
        let code: string => {
            parts.push(_gcp_bounded_text(_gcp_redact_secrets(code, secrets)));
            if let desc: string = description {
                parts.push(desc);
            }
            null
        },
        let err_obj: map<string, baml.json.json> => {
            if let st: string = _gcp_opt_str_field(err_obj, "status") {
                parts.push(_gcp_bounded_text(_gcp_redact_secrets(st, secrets)));
            }
            if let msg: string = _gcp_opt_str_field(err_obj, "message") {
                parts.push(_gcp_bounded_text(_gcp_redact_secrets(msg, secrets)));
            }
            null
        },
        _ => {
            if let desc: string = description {
                parts.push(desc);
            }
            null
        },
    };
    if (parts.length() == 0) {
        `a ${body.byte_length()}-byte body (not shown)`
    } else {
        parts.join(": ")
    }
}

function _gcp_parse_nonneg_int(s: string) -> int? throws never {
    if (s.is_empty() || !s.is_ascii_numeric()) {
        return null;
    }
    baml.Int.parse(s) catch (_) {
        baml.errors.ParseError => null,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
function _gcp_days_from_civil(year: int, month: int, day: int) -> int throws never {
    let y = if (month <= 2) { year - 1 } else { year };
    let era = (if (y >= 0) { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parse an RFC 3339 UTC timestamp (`2026-07-09T12:34:56Z`, optionally with
/// fractional seconds) to unix seconds. Only the `Z` offset is supported.
function _gcp_rfc3339_to_unix(s: string) -> bigint? throws never {
    if (!s.ends_with("Z")) {
        return null;
    }
    let without_z = s.slice(0, s.length() - 1);
    let t_idx = match (without_z.index_of("T")) {
        let i: int => i,
        null => {
            return null;
        },
    };
    let date_str = without_z.slice(0, t_idx);
    let time_full = without_z.slice(t_idx + 1, without_z.length());

    let date_parts = date_str.split("-");
    if (date_parts.length() != 3) {
        return null;
    }
    let year = baml.Int.parse(date_parts[0]) catch (_) {
        baml.errors.ParseError => {
            return null;
        },
    };
    let month = match (_gcp_parse_nonneg_int(date_parts[1])) {
        let m: int => m,
        null => {
            return null;
        },
    };
    let day = match (_gcp_parse_nonneg_int(date_parts[2])) {
        let d: int => d,
        null => {
            return null;
        },
    };
    if (month < 1 || month > 12 || day < 1 || day > 31) {
        return null;
    }

    let time_parts_dot = time_full.split(".");
    let time_str = time_parts_dot[0];
    let time_parts = time_str.split(":");
    if (time_parts.length() != 3) {
        return null;
    }
    let hour = match (_gcp_parse_nonneg_int(time_parts[0])) {
        let h: int => h,
        null => {
            return null;
        },
    };
    let minute = match (_gcp_parse_nonneg_int(time_parts[1])) {
        let m: int => m,
        null => {
            return null;
        },
    };
    let second = match (_gcp_parse_nonneg_int(time_parts[2])) {
        let sec: int => sec,
        null => {
            return null;
        },
    };
    if (hour > 23 || minute > 59 || second > 60) {
        return null;
    }

    let days = _gcp_days_from_civil(year, month, day);
    if (days < 0) {
        return null;
    }
    (0n + days) * 86400n + (0n + hour) * 3600n + (0n + minute) * 60n + (0n + second)
}

// ─── Token endpoint helpers ──────────────────────────────────────────────────

function _gcp_parse_token_response(body: string) -> _GcpToken throws baml.errors.AccessError {
    let obj = _gcp_parse_json_object(body, "token response");
    let access_token = match (obj.get("access_token")) {
        let s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: token response missing 'access_token'",
            };
        },
    };
    let expires_at: bigint? = match (_gcp_opt_u64_field(obj, "expires_in")) {
        let secs: bigint => _gcp_now_unix() + secs,
        null => null,
    };
    _GcpToken {
        access_token: access_token,
        expires_at: expires_at,
    }
}

function _gcp_post_token_form(
    url: string,
    headers: map<string, string>,
    body: string,
    secrets: string[],
) -> _GcpToken throws baml.errors.Io | baml.errors.AccessError {
    _gcp_validate_token_exchange_url(url);
    let req_headers: map<string, string> = {};
    for (let (let k, let v) in headers.entries()) {
        let _ = req_headers.set(k, v);
    }
    let _ = req_headers.set("content-type", "application/x-www-form-urlencoded");
    let resp = _gcp_http("POST", url, req_headers, body);
    if (!resp.url.is_empty()) {
        _gcp_validate_token_exchange_url(resp.url);
    }
    if (resp.status < 200 || resp.status >= 300) {
        throw baml.errors.AccessError {
            message: `Google Cloud: token endpoint returned status ${resp.status}: ${_gcp_describe_error_body(resp.body, secrets)}`,
        };
    }
    _gcp_parse_token_response(resp.body)
}

// ─── Flows: service account (RS256 JWT-bearer) ───────────────────────────────

function _gcp_mint_service_account(doc: map<string, baml.json.json>, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let client_email = _gcp_str_field(doc, "client_email", "service_account");
    let private_key = _gcp_str_field(doc, "private_key", "service_account");
    let token_uri = _gcp_opt_str_field(doc, "token_uri") ?? _GCP_DEFAULT_TOKEN_URI;

    let now = _gcp_now_unix();
    let now_int = now.to_int() catch (_) {
        baml.errors.InvalidArgument => 0,
    };
    let header: map<string, baml.json.json> = { "alg": "RS256", "typ": "JWT" };
    let claims: map<string, baml.json.json> = {
        "iss": client_email,
        "scope": scope,
        "aud": token_uri,
        "iat": now_int,
        "exp": now_int + 3600,
    };
    let header_b64 = _gcp_base64url_no_pad(_gcp_stringify(header).to_utf8());
    let claims_b64 = _gcp_base64url_no_pad(_gcp_stringify(claims).to_utf8());
    let signing_input = `${header_b64}.${claims_b64}`;

    let signer = baml.crypto.RsaSha256.from_pkcs8_pem(private_key) catch (e) {
        let err: baml.crypto.InvalidKey => {
            throw baml.errors.AccessError {
                message: `Google Cloud: failed to parse PKCS8 private key: ${err.message}`,
            };
        },
    };
    let sig = signer.sign(signing_input.to_utf8());
    let sig_b64 = _gcp_base64url_no_pad(sig);
    let jwt = `${signing_input}.${sig_b64}`;

    let body = `grant_type=${_gcp_percent_encode("urn:ietf:params:oauth:grant-type:jwt-bearer")}&assertion=${_gcp_percent_encode(jwt)}`;
    _gcp_post_token_form(token_uri, _gcp_empty_headers(), body, [jwt, private_key])
}

// ─── Flows: authorized user (OAuth2 refresh-token grant) ─────────────────────

function _gcp_mint_authorized_user(doc: map<string, baml.json.json>) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let client_id = _gcp_str_field(doc, "client_id", "authorized_user");
    let client_secret = _gcp_str_field(doc, "client_secret", "authorized_user");
    let refresh_token = _gcp_str_field(doc, "refresh_token", "authorized_user");
    let token_uri = _gcp_opt_str_field(doc, "token_uri") ?? _GCP_DEFAULT_TOKEN_URI;

    let body = `grant_type=refresh_token&client_id=${_gcp_percent_encode(client_id)}&client_secret=${_gcp_percent_encode(client_secret)}&refresh_token=${_gcp_percent_encode(refresh_token)}`;
    _gcp_post_token_form(token_uri, _gcp_empty_headers(), body, [
        client_secret,
        refresh_token,
    ])
}

// ─── Flows: external account (workload identity federation) ──────────────────

function _gcp_fetch_subject_token(source: map<string, baml.json.json>) -> string
    throws baml.errors.Io | baml.errors.AccessError
{
    let raw = if let file: string = _gcp_opt_str_field(source, "file") {
        match (_gcp_read_file(file)) {
            let contents: string => contents,
            null => {
                throw baml.errors.Io {
                    message: `Google Cloud: failed to read WIF subject-token file '${file}'`,
                };
            },
        }
    } else if let url: string = _gcp_opt_str_field(source, "url") {
        let headers: map<string, string> = {};
        match (source.get("headers")) {
            let hs: map<string, baml.json.json> => {
                for (let (let k, let v) in hs.entries()) {
                    if let s: string = v {
                        let _ = headers.set(k, s);
                    }
                }
                null
            },
            _ => null,
        };
        let resp = _gcp_http("GET", url, headers, "");
        if (resp.status < 200 || resp.status >= 300) {
            throw baml.errors.AccessError {
                message: `Google Cloud: WIF subject-token endpoint returned status ${resp.status}`,
            };
        }
        resp.body
    } else {
        throw baml.errors.AccessError {
            message: "Google Cloud: external_account credential_source must provide 'file' or 'url'",
        };
    };

    let format_obj: map<string, baml.json.json> = match (source.get("format")) {
        let m: map<string, baml.json.json> => m,
        _ => _gcp_empty_json_object(),
    };
    let format_type = _gcp_opt_str_field(format_obj, "type") ?? "text";
    if (format_type == "json") {
        let field = match (_gcp_opt_str_field(format_obj, "subject_token_field_name")) {
            let f: string => f,
            null => {
                throw baml.errors.AccessError {
                    message: "Google Cloud: external_account JSON format missing 'subject_token_field_name'",
                };
            },
        };
        let parsed = _gcp_parse_json_object(raw, "subject token JSON");
        match (_gcp_opt_str_field(parsed, field)) {
            let tok: string => tok,
            null => {
                throw baml.errors.AccessError {
                    message: `Google Cloud: subject token JSON missing '${field}'`,
                };
            },
        }
    } else {
        raw.trim()
    }
}

function _gcp_mint_external_account(doc: map<string, baml.json.json>, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let audience = _gcp_str_field(doc, "audience", "external_account");
    let subject_token_type = _gcp_str_field(doc, "subject_token_type", "external_account");
    let token_url = _gcp_opt_str_field(doc, "token_url") ?? _GCP_DEFAULT_STS_TOKEN_URL;
    if (!doc.has("credential_source")) {
        throw baml.errors.AccessError {
            message: "Google Cloud: external_account missing 'credential_source'",
        };
    }
    let source: map<string, baml.json.json> = match (doc.get("credential_source")) {
        let m: map<string, baml.json.json> => m,
        _ => _gcp_empty_json_object(),
    };

    if let env_id: string = _gcp_opt_str_field(source, "environment_id") {
        if (env_id.starts_with("aws")) {
            throw baml.errors.AccessError {
                message: "Google Cloud: AWS-sourced workload identity federation is not supported",
            };
        }
    }
    if (source.has("executable")) {
        throw baml.errors.AccessError {
            message: "Google Cloud: executable-sourced workload identity federation is not supported",
        };
    }

    let subject_token = _gcp_fetch_subject_token(source);
    let impersonation_url = _gcp_opt_str_field(doc, "service_account_impersonation_url");
    let sts_scope = if (impersonation_url != null) {
        _GCP_CLOUD_PLATFORM_SCOPE
    } else {
        scope
    };

    let body = `grant_type=${_gcp_percent_encode("urn:ietf:params:oauth:grant-type:token-exchange")}&audience=${_gcp_percent_encode(audience)}&scope=${_gcp_percent_encode(sts_scope)}&requested_token_type=${_gcp_percent_encode("urn:ietf:params:oauth:token-type:access_token")}&subject_token=${_gcp_percent_encode(subject_token)}&subject_token_type=${_gcp_percent_encode(subject_token_type)}`;

    let headers: map<string, string> = {};
    let secrets: string[] = [subject_token];
    let client_id = _gcp_opt_str_field(doc, "client_id");
    let client_secret = _gcp_opt_str_field(doc, "client_secret");
    match ((client_id, client_secret)) {
        (let id: string, let secret: string) => {
            secrets.push(secret);
            let pair = `${id}:${secret}`;
            let basic = pair.to_utf8().to_base64();
            secrets.push(basic);
            let _ = headers.set("authorization", `Basic ${basic}`);
            null
        },
        _ => {
            if let user_project: string = _gcp_opt_str_field(doc, "workforce_pool_user_project") {
                let options = _gcp_stringify({ "userProject": user_project });
                body = `${body}&options=${_gcp_percent_encode(options)}`;
            }
            null
        },
    };

    let sts_token = _gcp_post_token_form(token_url, headers, body, secrets);
    match (impersonation_url) {
        null => sts_token,
        let url: string => _gcp_impersonate(url, sts_token.access_token, scope, false, null),
    }
}

// ─── Flows: external account authorized user ─────────────────────────────────

function _gcp_mint_external_account_authorized_user(doc: map<string, baml.json.json>) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let refresh_token = _gcp_str_field(doc, "refresh_token", "external_account_authorized_user");
    let client_id = _gcp_str_field(doc, "client_id", "external_account_authorized_user");
    let client_secret = _gcp_str_field(doc, "client_secret", "external_account_authorized_user");
    let token_url = _gcp_opt_str_field(doc, "token_url") ?? _GCP_DEFAULT_STS_TOKEN_URL;

    let pair = `${client_id}:${client_secret}`;
    let basic = pair.to_utf8().to_base64();
    let headers: map<string, string> = { "authorization": `Basic ${basic}` };
    let body = `grant_type=refresh_token&refresh_token=${_gcp_percent_encode(refresh_token)}`;
    _gcp_post_token_form(token_url, headers, body, [
        client_secret,
        refresh_token,
        basic,
    ])
}

// ─── Flows: impersonated service account ─────────────────────────────────────

function _gcp_impersonate(
    url: string,
    source_bearer: string,
    scope: string,
    has_delegates: bool,
    delegates: baml.json.json,
) -> _GcpToken throws baml.errors.Io | baml.errors.AccessError {
    _gcp_validate_token_exchange_url(url);
    let scopes: baml.json.json[] = [scope];
    let req_body: map<string, baml.json.json> = { "scope": scopes, "lifetime": "3600s" };
    if (has_delegates) {
        let _ = req_body.set("delegates", delegates);
    }
    let headers: map<string, string> = {
        "content-type": "application/json",
        "authorization": `Bearer ${source_bearer}`,
    };
    let resp = _gcp_http("POST", url, headers, _gcp_stringify(req_body));
    if (resp.status < 200 || resp.status >= 300) {
        throw baml.errors.AccessError {
            message: `Google Cloud: service-account impersonation endpoint returned status ${resp.status}: ${_gcp_describe_error_body(resp.body, [source_bearer])}`,
        };
    }
    let obj = _gcp_parse_json_object(resp.body, "impersonation response");
    let access_token = match (obj.get("accessToken")) {
        let s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonation response missing 'accessToken'",
            };
        },
    };
    let ts = match (_gcp_opt_str_field(obj, "expireTime")) {
        let s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonation response missing 'expireTime'",
            };
        },
    };
    let expires_at: bigint = match (_gcp_rfc3339_to_unix(ts)) {
        let secs: bigint => secs,
        null => {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonation response has an unparseable 'expireTime'",
            };
        },
    };
    _GcpToken {
        access_token: access_token,
        expires_at: expires_at,
    }
}

function _gcp_mint_impersonated(doc: map<string, baml.json.json>, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let url = _gcp_str_field(
        doc,
        "service_account_impersonation_url",
        "impersonated_service_account",
    );
    if (!doc.has("source_credentials")) {
        throw baml.errors.AccessError {
            message: "Google Cloud: impersonated_service_account missing 'source_credentials'",
        };
    }
    let source: map<string, baml.json.json> = match (doc.get("source_credentials")) {
        let m: map<string, baml.json.json> => m,
        _ => _gcp_empty_json_object(),
    };
    let source_token = match (source.get("type")) {
        let t: string => if (t == "authorized_user") {
            _gcp_mint_authorized_user(source)
        } else if (t == "service_account") {
            _gcp_mint_service_account(source, _GCP_CLOUD_PLATFORM_SCOPE)
        } else {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonated_service_account source_credentials type is not supported (only service_account and authorized_user)",
            };
        },
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonated_service_account source_credentials missing 'type'",
            };
        },
    };
    let has_delegates = doc.has("delegates");
    let delegates: baml.json.json = if (has_delegates) {
        doc.get("delegates")
    } else {
        null
    };
    _gcp_impersonate(
        url,
        source_token.access_token,
        scope,
        has_delegates,
        delegates,
    )
}

// ─── Flows: GCE metadata server ──────────────────────────────────────────────

function _gcp_mint_metadata(scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let url = `${_GCP_METADATA_TOKEN_URL}?scopes=${_gcp_percent_encode(scope)}`;
    let headers: map<string, string> = { "Metadata-Flavor": "Google" };
    let resp = _gcp_http("GET", url, headers, "");
    if (resp.status < 200 || resp.status >= 300) {
        throw baml.errors.AccessError {
            message: `Google Cloud: no ADC credentials found (checked GOOGLE_APPLICATION_CREDENTIALS, the gcloud ADC file, and the GCE metadata server, which returned status ${resp.status}). To set up ADC, run \`gcloud auth application-default login\` or see https://cloud.google.com/docs/authentication/external/set-up-adc`,
        };
    }
    _gcp_parse_token_response(resp.body)
}

function _gcp_metadata_project_id() -> string? throws never {
    let headers: map<string, string> = { "Metadata-Flavor": "Google" };
    let resp = _gcp_http("GET", _GCP_METADATA_PROJECT_URL, headers, "") catch (_) {
        baml.errors.Io => {
            return null;
        },
    };
    if (resp.status < 200 || resp.status >= 300) {
        return null;
    }
    let pid = resp.body.trim();
    if (pid.is_empty()) {
        null
    } else {
        pid
    }
}

// ─── Credential-type dispatch ────────────────────────────────────────────────

function _gcp_mint_from_credentials_json(json_str: string, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    let doc = _gcp_parse_json_object(json_str, "credential JSON");
    match (doc.get("type")) {
        let t: string => if (t == "authorized_user") {
            _gcp_mint_authorized_user(doc)
        } else if (t == "service_account") {
            _gcp_mint_service_account(doc, scope)
        } else if (t == "external_account") {
            _gcp_mint_external_account(doc, scope)
        } else if (t == "external_account_authorized_user") {
            _gcp_mint_external_account_authorized_user(doc)
        } else if (t == "impersonated_service_account") {
            _gcp_mint_impersonated(doc, scope)
        } else if (t == "gdch_service_account") {
            throw baml.errors.AccessError {
                message: "Google Cloud: GDCH service-account credentials are not supported",
            };
        } else {
            // The field is the document's own text: it is not quoted.
            throw baml.errors.AccessError {
                message: "Google Cloud: unsupported ADC credential type (supported: service_account, authorized_user, external_account, external_account_authorized_user, impersonated_service_account)",
            };
        },
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: ADC JSON missing 'type' field",
            };
        },
    }
}

function _gcp_token_from_credentials_json(json_str: string, scope: string) -> string
    throws baml.errors.Io | baml.errors.AccessError
{
    let key = _gcp_cache_key(json_str, scope);
    if let cached: string = _gcp_cached_token(key) {
        return cached;
    }
    let token = _gcp_mint_from_credentials_json(json_str, scope);
    _gcp_store_token(key, token);
    token.access_token
}

// ─── Discovery: ADC paths, gcloud config, project & quota project ────────────

function _gcp_gcloud_config_dir() -> string? throws never {
    if let dir: string = _gcp_env("CLOUDSDK_CONFIG") {
        return dir;
    }
    if let home: string = _gcp_env("HOME") {
        return `${home}/.config/gcloud`;
    }
    if let appdata: string = _gcp_env("APPDATA") {
        return `${appdata}/gcloud`;
    }
    null
}

function _gcp_adc_config_path() -> string? throws never {
    if let dir: string = _gcp_gcloud_config_dir() {
        `${dir}/application_default_credentials.json`
    } else {
        null
    }
}

function _gcp_gac_contents() -> string? throws baml.errors.AccessError {
    let value = match (_gcp_env("GOOGLE_APPLICATION_CREDENTIALS")) {
        let v: string => v,
        null => {
            return null;
        },
    };
    match (_gcp_read_file(value)) {
        let contents: string => contents,
        null => {
            let held = _gcp_classify_path_setting(value);
            let described =
                _gcp_describe_unreadable_path_setting(held, "GOOGLE_APPLICATION_CREDENTIALS");
            let hint = match (held) {
                _GcpPathDocument => "; pass a document through GOOGLE_APPLICATION_CREDENTIALS_CONTENT or the client's credentials_json",
                _ => "",
            };
            throw baml.errors.AccessError {
                message: `Google Cloud: ${described}${hint}`,
            };
        },
    }
}

function _gcp_parse_gcloud_config_project(contents: string) -> string? throws never {
    let in_core = false;
    for (let raw_line in contents.lines()) {
        let line = raw_line.trim();
        if (line.starts_with("[")) {
            in_core = line == "[core]";
            continue;
        }
        if (!in_core) {
            continue;
        }
        if let eq: int = line.index_of("=") {
            let key = line.slice(0, eq).trim();
            if (key == "project") {
                let val = line.slice(eq + 1, line.length()).trim();
                if (!val.is_empty()) {
                    return val;
                }
            }
        }
    }
    null
}

function _gcp_gcloud_config_project() -> string? throws never {
    let dir = match (_gcp_gcloud_config_dir()) {
        let d: string => d,
        null => {
            return null;
        },
    };
    let config_name = match (_gcp_env("CLOUDSDK_ACTIVE_CONFIG_NAME")) {
        let name: string => name,
        null => match (_gcp_read_file(`${dir}/active_config`)) {
            let s: string => s.trim(),
            null => "default",
        },
    };
    let contents = match (_gcp_read_file(`${dir}/configurations/config_${config_name}`)) {
        let c: string => c,
        null => {
            return null;
        },
    };
    _gcp_parse_gcloud_config_project(contents)
}

function _gcp_project_id_from_json(json_str: string) -> string? throws never {
    let parsed: baml.json.json = baml.json.parse(json_str) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    let obj: map<string, baml.json.json> = match (parsed) {
        let m: map<string, baml.json.json> => m,
        _ => {
            return null;
        },
    };
    if let pid: string = _gcp_opt_str_field(obj, "project_id") {
        return pid;
    }
    _gcp_opt_str_field(obj, "quota_project_id")
}

function _gcp_quota_project_id_from_json(json_str: string) -> string? throws never {
    let parsed: baml.json.json = baml.json.parse(json_str) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    let obj: map<string, baml.json.json> = match (parsed) {
        let m: map<string, baml.json.json> => m,
        _ => {
            return null;
        },
    };
    _gcp_opt_str_field(obj, "quota_project_id")
}

// ─── Public-to-package entry points (`ai.internal._gcp_*`) ───────────────────

/// (internal) Mints a Google Cloud OAuth2 access token for `scope`, returning the bare
/// token (the caller builds the `Bearer` header).
///
/// `credentials_json` is an inline credential JSON document — service account,
/// authorized user, workload identity federation, or impersonated service
/// account: the same documents `GOOGLE_APPLICATION_CREDENTIALS` accepts. It is
/// used as-is: a broken document raises instead of silently falling back.
/// `null` runs the Application Default Credentials chain
/// (`GOOGLE_APPLICATION_CREDENTIALS`, the well-known ADC config file, the
/// gcloud config file, then the GCE metadata server).
///
/// Tokens are cached per-engine until shortly before expiry, so repeated
/// calls with the same credentials and scope do not re-mint.
function _gcp_access_token(credentials_json: string?, scope: string) -> string
    throws baml.errors.Io | baml.errors.AccessError
{
    match (credentials_json) {
        let raw: string => {
            let parsed = _gcp_document(raw);
            _gcp_token_from_credentials_json(parsed.text, scope)
        },
        null => {
            // 1. GOOGLE_APPLICATION_CREDENTIALS file path (set-but-unreadable is a hard error).
            if let contents: string = _gcp_gac_contents() {
                return _gcp_token_from_credentials_json(contents, scope);
            }
            // 2. Well-known ADC config file.
            if let path: string = _gcp_adc_config_path() {
                if let contents: string = _gcp_read_file(path) {
                    return _gcp_token_from_credentials_json(contents, scope);
                }
            }
            // 3. GCE metadata server.
            let key = _gcp_metadata_cache_key(scope);
            if let cached: string = _gcp_cached_token(key) {
                return cached;
            }
            let token = _gcp_mint_metadata(scope);
            _gcp_store_token(key, token);
            token.access_token
        },
    }
}

/// (internal) Resolves the Google Cloud project id from `credentials_json`
/// when it carries one, else from the google-auth chain
/// (`GOOGLE_CLOUD_PROJECT` / `GCLOUD_PROJECT`, the ADC and gcloud config
/// files, the metadata server). With `credentials_json`, the ADC credential
/// files are skipped: they hold other identities, whose project is not the
/// token's.
///
/// An absent source is skipped. A source that cannot be used (a document that
/// is not one, an unreadable `GOOGLE_APPLICATION_CREDENTIALS`) raises the
/// error `_gcp_access_token` would, rather than being skipped for another
/// source's project.
///
/// # Returns
///
/// The project id, or `null` when it is not discoverable — the caller decides
/// whether that is fatal.
function _gcp_project_id(credentials_json: string?) -> string? throws baml.errors.AccessError {
    let adc = true;
    if let raw: string = credentials_json {
        let parsed = _gcp_document(raw);
        if let pid: string = _gcp_project_id_from_json(parsed.text) {
            return pid;
        }
        adc = false;
    }

    for (let env_key in ["GOOGLE_CLOUD_PROJECT", "GCLOUD_PROJECT"]) {
        if let val: string = _gcp_env(env_key) {
            let trimmed = val.trim();
            // Ignore unexpanded `$VAR` placeholders from .env files. A set-but-
            // empty var is honored so the misconfiguration is visible.
            if (!trimmed.starts_with("$")) {
                return trimmed;
            }
        }
    }

    if (adc) {
        if let contents: string = _gcp_gac_contents() {
            if let pid: string = _gcp_project_id_from_json(contents) {
                return pid;
            }
        }
    }

    if let pid: string = _gcp_gcloud_config_project() {
        return pid;
    }

    if (adc) {
        if let path: string = _gcp_adc_config_path() {
            if let contents: string = _gcp_read_file(path) {
                if let pid: string = _gcp_project_id_from_json(contents) {
                    return pid;
                }
            }
        }
    }

    _gcp_metadata_project_id()
}

/// (internal) Resolves the quota/billing project for the
/// `x-goog-user-project` header, matching google-auth's `Credentials.apply`:
/// `GOOGLE_CLOUD_QUOTA_PROJECT` always wins, then the credential document's
/// `quota_project_id`.
///
/// Discovery is best-effort and never fails.
///
/// # Returns
///
/// The quota project id, or `null` when it is not discoverable.
function _gcp_quota_project_id(credentials_json: string?) -> string? throws never {
    if let val: string = _gcp_env("GOOGLE_CLOUD_QUOTA_PROJECT") {
        return val.trim();
    }
    match (credentials_json) {
        let raw: string => match (_gcp_parse_credential_document(raw)) {
            let parsed: _GcpParsedDocument => _gcp_quota_project_id_from_json(parsed.text),
            null => null,
        },
        null => {
            let gac = _gcp_gac_contents() catch (_) {
                baml.errors.AccessError => null,
            };
            if let contents: string = gac {
                if let qp: string = _gcp_quota_project_id_from_json(contents) {
                    return qp;
                }
            }
            if let path: string = _gcp_adc_config_path() {
                if let contents: string = _gcp_read_file(path) {
                    if let qp: string = _gcp_quota_project_id_from_json(contents) {
                        return qp;
                    }
                }
            }
            null
        },
    }
}
