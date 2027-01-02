global _GCP_CLOUD_PLATFORM_SCOPE: string = "https://www.googleapis.com/auth/cloud-platform";
global _GCP_DEFAULT_TOKEN_URI: string = "https://oauth2.googleapis.com/token";
global _GCP_DEFAULT_STS_TOKEN_URL: string = "https://sts.googleapis.com/v1/token";
global _GCP_METADATA_TOKEN_URL: string =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token";
global _GCP_METADATA_PROJECT_URL: string =
    "http://metadata.google.internal/computeMetadata/v1/project/project-id";

global _GCP_REFRESH_THRESHOLD_SECS: bigint = 225n;

global _GCP_MAX_ERROR_TEXT: int = 300;

class _GcpToken {
    access_token: string,
    /// Unix seconds when the token expires; `null` means no expiry was
    /// reported (google-auth treats such tokens as never expiring).
    expires_at: bigint?,
}

global _GCP_TOKEN_CACHE: baml.sync.Mutex<map<string, _GcpToken>> =
    baml.sync.Mutex.new<map<string, _GcpToken>>({});

class _GcpHttpResponse {
    status: int,
    body: string,
    url: string,
}

class _GcpParsedDocument {
    text: string,
    doc: map<string, baml.json.json>,
}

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
        borrow t: string => if (_gcp_is_known_credential_type(t)) {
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
    own parsed = baml.json.parse(text) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    match (own parsed) {
        own obj: map<string, baml.json.json> => _GcpParsedDocument {
            text: text,
            doc: own obj,
        },
        borrow inner: string => {
            own inner_parsed = baml.json.parse(inner) catch (_) {
                baml.json.ParseError => {
                    return null;
                },
            };
            match (own inner_parsed) {
                own obj: map<string, baml.json.json> => _GcpParsedDocument {
                    text: inner,
                    doc: own obj,
                },
                _ => null,
            }
        },
        _ => null,
    }
}

function _gcp_is_plain_path(value: string) -> bool throws never {
    if (value.byte_length() > 512) {
        return false;
    }
    own suffix = value.slice(-5, value.length());
    if (suffix.length() != 5 || !suffix.is_ascii() || suffix.to_lower_case() != ".json") {
        return false;
    }
    for (borrow ch in value.chars()) {
        if (ch == "{" || ch == "}" || ch == "\"" || ch == "'" || ch.is_control()) {
            return false;
        }
    }
    true
}

function _gcp_classify_path_setting(value: string) -> _GcpPathSetting throws never {
    own length = value.length();
    own trimmed = value.trim();
    if (trimmed.is_empty()) {
        return _GcpPathEmpty {};
    }
    if (borrow parsed: _GcpParsedDocument = _gcp_parse_credential_document(value)) {
        return _GcpPathDocument {
            kind: _gcp_document_kind(parsed.doc),
            length: length,
        };
    }
    own json_val: baml.json.json = baml.json.parse(value) catch (_) {
        baml.json.ParseError => null,
    };
    match (json_val) {
        borrow inner: string => {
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
        borrow p: _GcpPathPlain => `${setting} points to '${p.path}' but the file could not be read`,
        borrow q: _GcpPathQuoted =>
            `${setting} holds the path '${q.path}' wrapped in quotes; set it without the quotes`,
        borrow d: _GcpPathPadded => `${setting} holds the path '${d.path}' with whitespace around it; set it without the whitespace`,
        borrow doc: _GcpPathDocument => {
            own document = match (doc.kind) {
                borrow name: string => {
                    own article = if (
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
        borrow u: _GcpPathUnrecognized => `${setting} does not name a readable file (the value, ${u.length} characters, is not shown because it does not look like a path to a .json file)`,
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
    own held = _gcp_classify_path_setting(value);
    own described = _gcp_describe_unreadable_path_setting(held, setting);
    match (held) {
        _GcpPathPlain => `${described}: ${read_error}`,
        _GcpPathDocument => `${described}; pass the document through ${document_option} instead`,
        _ => described,
    }
}

function _gcp_not_a_document_message(text: string) -> string throws never {
    own held = _gcp_classify_path_setting(text);
    own reason = match (held) {
        _GcpPathEmpty => "it is empty",
        borrow p: _GcpPathPlain =>
            `it looks like the path '${p.path}', which goes in credentials_file`,
        borrow q: _GcpPathQuoted =>
            `it looks like the path '${q.path}', which goes in credentials_file`,
        borrow d: _GcpPathPadded =>
            `it looks like the path '${d.path}', which goes in credentials_file`,
        _ => `it is not a JSON object (${text.length()} characters, not shown)`,
    };
    `Google Cloud: the inline credential is not a credential document: ${reason}`
}

function _gcp_document(credentials_json: string) -> _GcpParsedDocument
    throws baml.errors.AccessError
{
    match (own _gcp_parse_credential_document(credentials_json)) {
        own parsed: _GcpParsedDocument => parsed,
        null => {
            throw baml.errors.AccessError {
                message: _gcp_not_a_document_message(credentials_json),
            };
        },
    }
}

function _gcp_now_unix() -> bigint throws never {
    own secs = baml.time.Instant.now().to_timestamp_seconds();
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
    own hasher = baml.crypto.Sha256.new();
    hasher.update(credential_material.to_utf8());
    hasher.update(_gcp_zero_byte());
    hasher.update(scope.to_utf8());
    hasher.finish().to_hex()
}

function _gcp_metadata_cache_key(scope: string) -> string throws never {
    own sep = _gcp_zero_byte();
    own hasher = baml.crypto.Sha256.new();
    hasher.update(sep);
    hasher.update("gce-metadata".to_utf8());
    hasher.update(sep);
    hasher.update(scope.to_utf8());
    hasher.finish().to_hex()
}

function _gcp_cached_token(key: string) -> string? throws never {
    own now = _gcp_now_unix();
    _GCP_TOKEN_CACHE.with((mut cache) -> {
        match (cache.get(key)) {
            null => null,
            borrow entry: _GcpToken => match (entry.expires_at) {
                null => entry.access_token,
                borrow exp: bigint => if (now + _GCP_REFRESH_THRESHOLD_SECS < exp) {
                    entry.access_token
                } else {
                    null
                },
            },
        }
    })
}

function _gcp_store_token(key: string, own token: _GcpToken) -> void throws never {
    _GCP_TOKEN_CACHE.with((mut cache) -> |own token| {
        own _ = cache.set(key, own token);
    });
}

function _gcp_hex_digit(n: int) -> string throws never {
    own digits = "0123456789ABCDEF";
    digits.slice(n, n + 1)
}

function _gcp_percent_encode(s: string) -> string throws never {
    own bytes = s.to_utf8();
    own len = bytes.length();
    own parts: string[] = [];
    own i = 0;
    while (i < len) {
        own b = bytes[i];
        if ((b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122)) {
            own ch = string.from_code_points([b]) catch (_) {
                baml.errors.InvalidArgument => "",
            };
            parts.push(ch);
        } else {
            own hi = _gcp_hex_digit((b >> 4) & 15);
            own lo = _gcp_hex_digit(b & 15);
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
    own offset = 0;
    own cursor = s;
    while (!cursor.is_empty()) {
        own sep = match (cursor.index_of("://")) {
            borrow idx: int => idx,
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
    own out: string[] = [];
    own rest = msg;
    while (!rest.is_empty()) {
        own url_start = match (_gcp_find_http_scheme_start(rest)) {
            borrow i: int => i,
            null => {
                out.push(rest);
                return out.join("");
            },
        };
        own wrapped_in_parens = url_start > 0 && rest.slice(url_start - 1, url_start) == "(";
        out.push(rest.slice(0, url_start));
        own tail = rest.slice(url_start, rest.length());
        own chars = tail.chars();
        own n = chars.length();
        own url_end = n;
        own i = 0;
        while (i < n) {
            own ch = chars[i];
            if (ch == " " || ch == "'" || ch == "\"" || ch == "\n" || ch == "\r" || ch == "\t") {
                url_end = i;
                break;
            }
            i += 1;
        }
        if (wrapped_in_parens && url_end > 0 && chars[url_end - 1] == ")") {
            url_end -= 1;
        }
        own raw_url = tail.slice(0, url_end);
        own sep = raw_url.index_of("://") ?? 0;
        own scheme_prefix = raw_url.slice(0, sep + 3);
        own after_scheme = raw_url.slice(sep + 3, raw_url.length());
        own auth_end = after_scheme.length();
        if (borrow slash: int = after_scheme.index_of("/")) {
            if (slash < auth_end) {
                auth_end = slash;
            }
        }
        if (borrow qmark: int = after_scheme.index_of("?")) {
            if (qmark < auth_end) {
                auth_end = qmark;
            }
        }
        if (borrow hash: int = after_scheme.index_of("#")) {
            if (hash < auth_end) {
                auth_end = hash;
            }
        }
        own authority = after_scheme.slice(0, auth_end);
        own host_port = if (borrow at: int = authority.last_index_of("@")) {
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
    own sep = match (url.index_of("://")) {
        borrow idx: int => idx,
        null => {
            throw baml.errors.AccessError {
                message: "Google Cloud: credential exchange URL is not a valid URL",
            };
        },
    };
    own scheme = url.slice(0, sep).to_lower_case();
    own rest = url.slice(sep + 3, url.length());
    own auth_end = rest.length();
    if (borrow slash: int = rest.index_of("/")) {
        if (slash < auth_end) {
            auth_end = slash;
        }
    }
    if (borrow qmark: int = rest.index_of("?")) {
        if (qmark < auth_end) {
            auth_end = qmark;
        }
    }
    if (borrow hash: int = rest.index_of("#")) {
        if (hash < auth_end) {
            auth_end = hash;
        }
    }
    own authority = rest.slice(0, auth_end);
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
    own host = if (authority.starts_with("[")) {
        match (authority.index_of("]")) {
            borrow close: int => authority.slice(0, close + 1).to_lower_case(),
            null => "",
        }
    } else if (borrow colon: int = authority.last_index_of(":")) {
        authority.slice(0, colon).to_lower_case()
    } else {
        authority.to_lower_case()
    };
    if (host == "localhost" || host == "[::1]") {
        return;
    }
    own octets = host.split(".");
    if (octets.length() == 4 && octets[0] == "127") {
        own ok = true;
        for (borrow part in octets) {
            if (part.is_empty() || part.length() > 3 || !part.is_ascii_numeric()) {
                ok = false;
                break;
            }
            own n = int.parse(part) catch (_) {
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
    own headers: map<string, string>,
    body: string,
) -> _GcpHttpResponse throws baml.errors.Io {
    own req = baml.http.Request {
        method: method,
        url: url,
        headers: own headers,
        body: body,
        // 5s total timeout (no separate connect timeout) so non-GCE metadata
        // probes are strictly bounded.
        timeout: baml.time.Duration.from_seconds(5),
        connect_timeout: baml.time.Duration.from_seconds(0),
    };
    own resp = baml.http.send(req) catch (e) {
        borrow io: baml.errors.Io => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(io.message)}`,
            };
        },
        borrow timeout: baml.errors.Timeout => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(timeout.message)}`,
            };
        },
        borrow invalid: baml.errors.InvalidArgument => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(invalid.message)}`,
            };
        },
    };
    own text = resp.text() catch (e) {
        borrow io: baml.errors.Io => {
            throw baml.errors.Io {
                message: `Google Cloud: ${_gcp_redact_error_urls(io.message)}`,
            };
        },
        borrow timeout: baml.errors.Timeout => {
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
    own empty: map<string, baml.json.json> = {};
    empty
}

function _gcp_empty_headers() -> map<string, string> throws never {
    own empty: map<string, string> = {};
    empty
}

function _gcp_parse_json_object(text: string, what: string) -> map<string, baml.json.json>
    throws baml.errors.AccessError
{
    own parsed = baml.json.parse(text) catch (_) {
        baml.json.ParseError => {
            throw baml.errors.AccessError {
                message: `Google Cloud: failed to parse ${what}: invalid JSON`,
            };
        },
    };
    match (own parsed) {
        own obj: map<string, baml.json.json> => obj,
        _ => _gcp_empty_json_object(),
    }
}

function _gcp_str_field(
    doc: map<string, baml.json.json>,
    key: string,
    credential_type: string,
) -> string throws baml.errors.AccessError {
    match (doc.get(key)) {
        borrow s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: `Google Cloud: ${credential_type} ADC missing '${key}'`,
            };
        },
    }
}

function _gcp_opt_str_field(doc: map<string, baml.json.json>, key: string) -> string? throws never {
    match (doc.get(key)) {
        borrow s: string => s,
        _ => null,
    }
}

function _gcp_opt_u64_field(doc: map<string, baml.json.json>, key: string) -> bigint? throws never {
    match (doc.get(key)) {
        borrow n: int => if (n >= 0) { 0n + n } else { null },
        borrow n: bigint => if (n >= 0n) { n } else { null },
        _ => null,
    }
}

/// `text` cut to `_GCP_MAX_ERROR_TEXT` characters, marked when cut, with
/// control characters replaced by spaces so it cannot rewrite a log.
function _gcp_bounded_text(text: string) -> string throws never {
    own chars = text.chars();
    own total = chars.length();
    own limit = if (total > _GCP_MAX_ERROR_TEXT) {
        _GCP_MAX_ERROR_TEXT
    } else {
        total
    };
    own parts: string[] = [];
    own i = 0;
    while (i < limit) {
        own ch = chars[i];
        parts.push(if (ch.is_control()) { " " } else { ch });
        i += 1;
    }
    if (total > _GCP_MAX_ERROR_TEXT) {
        parts.push("…");
    }
    parts.join("")
}

function _gcp_redact_secrets(text: string, secrets: string[]) -> string throws never {
    own out = text;
    for (borrow secret in secrets) {
        if (!secret.is_empty()) {
            out = out.replace_all(secret, "[REDACTED]");
            own encoded = _gcp_percent_encode(secret);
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
    own parsed: baml.json.json = baml.json.parse(body) catch (_) {
        baml.json.ParseError => null,
    };
    own obj: map<string, baml.json.json> = match (own parsed) {
        own m: map<string, baml.json.json> => m,
        _ => {
            return `a ${body.byte_length()}-byte body (not shown)`;
        },
    };
    own description: string? = match (obj.get("error_description")) {
        borrow s: string => _gcp_bounded_text(_gcp_redact_secrets(s, secrets)),
        _ => null,
    };
    own parts: string[] = [];
    match (obj.get("error")) {
        borrow code: string => {
            parts.push(_gcp_bounded_text(_gcp_redact_secrets(code, secrets)));
            if (borrow desc: string = description) {
                parts.push(desc);
            }
            null
        },
        borrow err_obj: map<string, baml.json.json> => {
            if (borrow st: string = _gcp_opt_str_field(err_obj, "status")) {
                parts.push(_gcp_bounded_text(_gcp_redact_secrets(st, secrets)));
            }
            if (borrow msg: string = _gcp_opt_str_field(err_obj, "message")) {
                parts.push(_gcp_bounded_text(_gcp_redact_secrets(msg, secrets)));
            }
            null
        },
        _ => {
            if (borrow desc: string = description) {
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

function _gcp_days_from_civil(year: int, month: int, day: int) -> int throws never {
    own y = if (month <= 2) { year - 1 } else { year };
    own era = (if (y >= 0) { y } else { y - 399 }) / 400;
    own yoe = y - era * 400;
    own doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    own doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

function _gcp_rfc3339_to_unix(s: string) -> bigint? throws never {
    if (!s.ends_with("Z")) {
        return null;
    }
    own without_z = s.slice(0, s.length() - 1);
    own t_idx = match (without_z.index_of("T")) {
        borrow i: int => i,
        null => {
            return null;
        },
    };
    own date_str = without_z.slice(0, t_idx);
    own time_full = without_z.slice(t_idx + 1, without_z.length());

    own date_parts = date_str.split("-");
    if (date_parts.length() != 3) {
        return null;
    }
    own year = baml.Int.parse(date_parts[0]) catch (_) {
        baml.errors.ParseError => {
            return null;
        },
    };
    own month = match (_gcp_parse_nonneg_int(date_parts[1])) {
        borrow m: int => m,
        null => {
            return null;
        },
    };
    own day = match (_gcp_parse_nonneg_int(date_parts[2])) {
        borrow d: int => d,
        null => {
            return null;
        },
    };
    if (month < 1 || month > 12 || day < 1 || day > 31) {
        return null;
    }

    own time_parts_dot = time_full.split(".");
    own time_str = time_parts_dot[0];
    own time_parts = time_str.split(":");
    if (time_parts.length() != 3) {
        return null;
    }
    own hour = match (_gcp_parse_nonneg_int(time_parts[0])) {
        borrow h: int => h,
        null => {
            return null;
        },
    };
    own minute = match (_gcp_parse_nonneg_int(time_parts[1])) {
        borrow m: int => m,
        null => {
            return null;
        },
    };
    own second = match (_gcp_parse_nonneg_int(time_parts[2])) {
        borrow sec: int => sec,
        null => {
            return null;
        },
    };
    if (hour > 23 || minute > 59 || second > 60) {
        return null;
    }

    own days = _gcp_days_from_civil(year, month, day);
    if (days < 0) {
        return null;
    }
    (0n + days) * 86400n + (0n + hour) * 3600n + (0n + minute) * 60n + (0n + second)
}

function _gcp_parse_token_response(body: string) -> _GcpToken throws baml.errors.AccessError {
    own obj = _gcp_parse_json_object(body, "token response");
    own access_token = match (obj.get("access_token")) {
        borrow s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: token response missing 'access_token'",
            };
        },
    };
    own expires_at: bigint? = match (_gcp_opt_u64_field(obj, "expires_in")) {
        borrow secs: bigint => _gcp_now_unix() + secs,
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
    own req_headers: map<string, string> = {};
    for (own (k, v) in headers.entries()) {
        own _ = req_headers.set(k, v);
    }
    own _ = req_headers.set("content-type", "application/x-www-form-urlencoded");
    own resp = _gcp_http("POST", url, own req_headers, body);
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

function _gcp_mint_service_account(doc: map<string, baml.json.json>, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    own client_email = _gcp_str_field(doc, "client_email", "service_account");
    own private_key = _gcp_str_field(doc, "private_key", "service_account");
    own token_uri = _gcp_opt_str_field(doc, "token_uri") ?? _GCP_DEFAULT_TOKEN_URI;

    own now = _gcp_now_unix();
    own now_int = now.to_int() catch (_) {
        baml.errors.InvalidArgument => 0,
    };
    own header: map<string, baml.json.json> = { "alg": "RS256", "typ": "JWT" };
    own claims: map<string, baml.json.json> = {
        "iss": client_email,
        "scope": scope,
        "aud": token_uri,
        "iat": now_int,
        "exp": now_int + 3600,
    };
    own header_b64 = _gcp_base64url_no_pad(_gcp_stringify(header).to_utf8());
    own claims_b64 = _gcp_base64url_no_pad(_gcp_stringify(claims).to_utf8());
    own signing_input = `${header_b64}.${claims_b64}`;

    own signer = baml.crypto.RsaSha256.from_pkcs8_pem(private_key) catch (e) {
        borrow err: baml.crypto.InvalidKey => {
            throw baml.errors.AccessError {
                message: `Google Cloud: failed to parse PKCS8 private key: ${err.message}`,
            };
        },
    };
    own sig = signer.sign(signing_input.to_utf8());
    own sig_b64 = _gcp_base64url_no_pad(sig);
    own jwt = `${signing_input}.${sig_b64}`;

    own body = `grant_type=${_gcp_percent_encode("urn:ietf:params:oauth:grant-type:jwt-bearer")}&assertion=${_gcp_percent_encode(jwt)}`;
    _gcp_post_token_form(token_uri, _gcp_empty_headers(), body, [jwt, private_key])
}

function _gcp_mint_authorized_user(doc: map<string, baml.json.json>) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    own client_id = _gcp_str_field(doc, "client_id", "authorized_user");
    own client_secret = _gcp_str_field(doc, "client_secret", "authorized_user");
    own refresh_token = _gcp_str_field(doc, "refresh_token", "authorized_user");
    own token_uri = _gcp_opt_str_field(doc, "token_uri") ?? _GCP_DEFAULT_TOKEN_URI;

    own body = `grant_type=refresh_token&client_id=${_gcp_percent_encode(client_id)}&client_secret=${_gcp_percent_encode(client_secret)}&refresh_token=${_gcp_percent_encode(refresh_token)}`;
    _gcp_post_token_form(token_uri, _gcp_empty_headers(), body, [
        client_secret,
        refresh_token,
    ])
}

function _gcp_fetch_subject_token(source: map<string, baml.json.json>) -> string
    throws baml.errors.Io | baml.errors.AccessError
{
    own raw = if (borrow file: string = _gcp_opt_str_field(source, "file")) {
        match (_gcp_read_file(file)) {
            borrow contents: string => contents,
            null => {
                throw baml.errors.Io {
                    message: `Google Cloud: failed to read WIF subject-token file '${file}'`,
                };
            },
        }
    } else if (borrow url: string = _gcp_opt_str_field(source, "url")) {
        own headers: map<string, string> = {};
        match (source.get("headers")) {
            borrow hs: map<string, baml.json.json> => {
                for (own (k, v) in hs.entries()) {
                    if (borrow s: string = v) {
                        own _ = headers.set(k, s);
                    }
                }
                null
            },
            _ => null,
        };
        own resp = _gcp_http("GET", url, own headers, "");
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

    if (borrow format_obj: map<string, baml.json.json> = source.get("format")) {
        own format_type = _gcp_opt_str_field(format_obj, "type") ?? "text";
        if (format_type == "json") {
            own field = match (_gcp_opt_str_field(format_obj, "subject_token_field_name")) {
                borrow f: string => f,
                null => {
                    throw baml.errors.AccessError {
                        message: "Google Cloud: external_account JSON format missing 'subject_token_field_name'",
                    };
                },
            };
            own parsed = _gcp_parse_json_object(raw, "subject token JSON");
            return match (_gcp_opt_str_field(parsed, field)) {
                borrow tok: string => tok,
                null => {
                    throw baml.errors.AccessError {
                        message: `Google Cloud: subject token JSON missing '${field}'`,
                    };
                },
            };
        }
    }
    raw.trim()
}

function _gcp_mint_external_account(doc: map<string, baml.json.json>, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    own audience = _gcp_str_field(doc, "audience", "external_account");
    own subject_token_type = _gcp_str_field(doc, "subject_token_type", "external_account");
    own token_url = _gcp_opt_str_field(doc, "token_url") ?? _GCP_DEFAULT_STS_TOKEN_URL;
    if (!doc.has("credential_source")) {
        throw baml.errors.AccessError {
            message: "Google Cloud: external_account missing 'credential_source'",
        };
    }
    own empty_source = _gcp_empty_json_object();
    borrow raw_source = doc.get("credential_source");
    borrow source: map<string, baml.json.json> = match (raw_source) {
        borrow m: map<string, baml.json.json> => m,
        _ => empty_source,
    };

    if (borrow env_id: string = _gcp_opt_str_field(source, "environment_id")) {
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

    own subject_token = _gcp_fetch_subject_token(source);
    own impersonation_url = _gcp_opt_str_field(doc, "service_account_impersonation_url");
    own sts_scope = if (impersonation_url != null) {
        _GCP_CLOUD_PLATFORM_SCOPE
    } else {
        scope
    };

    own body = `grant_type=${_gcp_percent_encode("urn:ietf:params:oauth:grant-type:token-exchange")}&audience=${_gcp_percent_encode(audience)}&scope=${_gcp_percent_encode(sts_scope)}&requested_token_type=${_gcp_percent_encode("urn:ietf:params:oauth:token-type:access_token")}&subject_token=${_gcp_percent_encode(subject_token)}&subject_token_type=${_gcp_percent_encode(subject_token_type)}`;

    own headers: map<string, string> = {};
    own secrets: string[] = [subject_token];
    own client_id = _gcp_opt_str_field(doc, "client_id");
    own client_secret = _gcp_opt_str_field(doc, "client_secret");
    match ((client_id, client_secret)) {
        (borrow id: string, borrow secret: string) => {
            secrets.push(secret);
            own pair = `${id}:${secret}`;
            own basic = pair.to_utf8().to_base64();
            secrets.push(basic);
            own _ = headers.set("authorization", `Basic ${basic}`);
            null
        },
        _ => {
            if (borrow user_project: string = _gcp_opt_str_field(doc, "workforce_pool_user_project")) {
                own options = _gcp_stringify({ "userProject": user_project });
                body = `${body}&options=${_gcp_percent_encode(options)}`;
            }
            null
        },
    };

    own sts_token = _gcp_post_token_form(token_url, headers, body, secrets);
    match (impersonation_url) {
        null => sts_token,
        borrow url: string => _gcp_impersonate(url, sts_token.access_token, scope, false, null),
    }
}

function _gcp_mint_external_account_authorized_user(doc: map<string, baml.json.json>) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    own refresh_token = _gcp_str_field(doc, "refresh_token", "external_account_authorized_user");
    own client_id = _gcp_str_field(doc, "client_id", "external_account_authorized_user");
    own client_secret = _gcp_str_field(doc, "client_secret", "external_account_authorized_user");
    own token_url = _gcp_opt_str_field(doc, "token_url") ?? _GCP_DEFAULT_STS_TOKEN_URL;

    own pair = `${client_id}:${client_secret}`;
    own basic = pair.to_utf8().to_base64();
    own headers: map<string, string> = { "authorization": `Basic ${basic}` };
    own body = `grant_type=refresh_token&refresh_token=${_gcp_percent_encode(refresh_token)}`;
    _gcp_post_token_form(token_url, headers, body, [
        client_secret,
        refresh_token,
        basic,
    ])
}

function _gcp_impersonate(
    url: string,
    source_bearer: string,
    scope: string,
    has_delegates: bool,
    delegates: baml.json.json,
) -> _GcpToken throws baml.errors.Io | baml.errors.AccessError {
    _gcp_validate_token_exchange_url(url);
    own scopes: baml.json.json[] = [scope];
    own req_body: map<string, baml.json.json> = { "scope": scopes, "lifetime": "3600s" };
    if (has_delegates) {
        own _ = req_body.set("delegates", delegates.clone());
    }
    own headers: map<string, string> = {
        "content-type": "application/json",
        "authorization": `Bearer ${source_bearer}`,
    };
    own resp = _gcp_http("POST", url, own headers, _gcp_stringify(req_body));
    if (resp.status < 200 || resp.status >= 300) {
        throw baml.errors.AccessError {
            message: `Google Cloud: service-account impersonation endpoint returned status ${resp.status}: ${_gcp_describe_error_body(resp.body, [source_bearer])}`,
        };
    }
    own obj = _gcp_parse_json_object(resp.body, "impersonation response");
    own access_token = match (obj.get("accessToken")) {
        borrow s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonation response missing 'accessToken'",
            };
        },
    };
    own ts = match (_gcp_opt_str_field(obj, "expireTime")) {
        borrow s: string => s,
        _ => {
            throw baml.errors.AccessError {
                message: "Google Cloud: impersonation response missing 'expireTime'",
            };
        },
    };
    own expires_at: bigint = match (_gcp_rfc3339_to_unix(ts)) {
        borrow secs: bigint => secs,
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
    own url = _gcp_str_field(
        doc,
        "service_account_impersonation_url",
        "impersonated_service_account",
    );
    if (!doc.has("source_credentials")) {
        throw baml.errors.AccessError {
            message: "Google Cloud: impersonated_service_account missing 'source_credentials'",
        };
    }
    own empty_source = _gcp_empty_json_object();
    borrow raw_source = doc.get("source_credentials");
    borrow source: map<string, baml.json.json> = match (raw_source) {
        borrow m: map<string, baml.json.json> => m,
        _ => empty_source,
    };
    own source_token = match (source.get("type")) {
        borrow t: string => if (t == "authorized_user") {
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
    own has_delegates = doc.has("delegates");
    borrow delegates: baml.json.json = if (has_delegates) {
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

function _gcp_mint_metadata(scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    own url = `${_GCP_METADATA_TOKEN_URL}?scopes=${_gcp_percent_encode(scope)}`;
    own headers: map<string, string> = { "Metadata-Flavor": "Google" };
    own resp = _gcp_http("GET", url, own headers, "");
    if (resp.status < 200 || resp.status >= 300) {
        throw baml.errors.AccessError {
            message: `Google Cloud: no ADC credentials found (checked GOOGLE_APPLICATION_CREDENTIALS, the gcloud ADC file, and the GCE metadata server, which returned status ${resp.status}). To set up ADC, run \`gcloud auth application-default login\` or see https://cloud.google.com/docs/authentication/external/set-up-adc`,
        };
    }
    _gcp_parse_token_response(resp.body)
}

function _gcp_metadata_project_id() -> string? throws never {
    own headers: map<string, string> = { "Metadata-Flavor": "Google" };
    own resp = _gcp_http("GET", _GCP_METADATA_PROJECT_URL, own headers, "") catch (_) {
        baml.errors.Io => {
            return null;
        },
    };
    if (resp.status < 200 || resp.status >= 300) {
        return null;
    }
    own pid = resp.body.trim();
    if (pid.is_empty()) {
        null
    } else {
        pid
    }
}

function _gcp_mint_from_credentials_json(json_str: string, scope: string) -> _GcpToken
    throws baml.errors.Io | baml.errors.AccessError
{
    own doc = _gcp_parse_json_object(json_str, "credential JSON");
    match (doc.get("type")) {
        borrow t: string => if (t == "authorized_user") {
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
    own key = _gcp_cache_key(json_str, scope);
    if (borrow cached: string = _gcp_cached_token(key)) {
        return cached;
    }
    own token = _gcp_mint_from_credentials_json(json_str, scope);
    own access_token = token.access_token;
    _gcp_store_token(key, own token);
    access_token
}

function _gcp_gcloud_config_dir() -> string? throws never {
    if (borrow dir: string = _gcp_env("CLOUDSDK_CONFIG")) {
        return dir;
    }
    if (borrow home: string = _gcp_env("HOME")) {
        return `${home}/.config/gcloud`;
    }
    if (borrow appdata: string = _gcp_env("APPDATA")) {
        return `${appdata}/gcloud`;
    }
    null
}

function _gcp_adc_config_path() -> string? throws never {
    if (borrow dir: string = _gcp_gcloud_config_dir()) {
        `${dir}/application_default_credentials.json`
    } else {
        null
    }
}

function _gcp_gac_contents() -> string? throws baml.errors.AccessError {
    own value = match (_gcp_env("GOOGLE_APPLICATION_CREDENTIALS")) {
        borrow v: string => v,
        null => {
            return null;
        },
    };
    match (_gcp_read_file(value)) {
        borrow contents: string => contents,
        null => {
            own held = _gcp_classify_path_setting(value);
            own described =
                _gcp_describe_unreadable_path_setting(held, "GOOGLE_APPLICATION_CREDENTIALS");
            own hint = match (held) {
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
    own in_core = false;
    for (borrow raw_line in contents.lines()) {
        own line = raw_line.trim();
        if (line.starts_with("[")) {
            in_core = line == "[core]";
            continue;
        }
        if (!in_core) {
            continue;
        }
        if (borrow eq: int = line.index_of("=")) {
            own key = line.slice(0, eq).trim();
            if (key == "project") {
                own val = line.slice(eq + 1, line.length()).trim();
                if (!val.is_empty()) {
                    return val;
                }
            }
        }
    }
    null
}

function _gcp_gcloud_config_project() -> string? throws never {
    own dir = match (_gcp_gcloud_config_dir()) {
        borrow d: string => d,
        null => {
            return null;
        },
    };
    own config_name = match (_gcp_env("CLOUDSDK_ACTIVE_CONFIG_NAME")) {
        borrow name: string => name,
        null => match (_gcp_read_file(`${dir}/active_config`)) {
            borrow s: string => s.trim(),
            null => "default",
        },
    };
    own contents = match (_gcp_read_file(`${dir}/configurations/config_${config_name}`)) {
        borrow c: string => c,
        null => {
            return null;
        },
    };
    _gcp_parse_gcloud_config_project(contents)
}

function _gcp_project_id_from_json(json_str: string) -> string? throws never {
    own parsed: baml.json.json = baml.json.parse(json_str) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    own obj: map<string, baml.json.json> = match (own parsed) {
        own m: map<string, baml.json.json> => m,
        _ => {
            return null;
        },
    };
    if (borrow pid: string = _gcp_opt_str_field(obj, "project_id")) {
        return pid;
    }
    _gcp_opt_str_field(obj, "quota_project_id")
}

function _gcp_quota_project_id_from_json(json_str: string) -> string? throws never {
    own parsed: baml.json.json = baml.json.parse(json_str) catch (_) {
        baml.json.ParseError => {
            return null;
        },
    };
    own obj: map<string, baml.json.json> = match (own parsed) {
        own m: map<string, baml.json.json> => m,
        _ => {
            return null;
        },
    };
    _gcp_opt_str_field(obj, "quota_project_id")
}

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
        borrow raw: string => {
            own parsed = _gcp_document(raw);
            _gcp_token_from_credentials_json(parsed.text, scope)
        },
        null => {
            if (borrow contents: string = _gcp_gac_contents()) {
                return _gcp_token_from_credentials_json(contents, scope);
            }
            if (borrow path: string = _gcp_adc_config_path()) {
                if (borrow contents: string = _gcp_read_file(path)) {
                    return _gcp_token_from_credentials_json(contents, scope);
                }
            }
            own key = _gcp_metadata_cache_key(scope);
            if (borrow cached: string = _gcp_cached_token(key)) {
                return cached;
            }
            own token = _gcp_mint_metadata(scope);
            own access_token = token.access_token;
            _gcp_store_token(key, own token);
            access_token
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
    own adc = true;
    if (borrow raw: string = credentials_json) {
        own parsed = _gcp_document(raw);
        if (borrow pid: string = _gcp_project_id_from_json(parsed.text)) {
            return pid;
        }
        adc = false;
    }

    for (borrow env_key in ["GOOGLE_CLOUD_PROJECT", "GCLOUD_PROJECT"]) {
        if (borrow val: string = _gcp_env(env_key)) {
            own trimmed = val.trim();
            // Ignore unexpanded `$VAR` placeholders from .env files. A set-but-
            // empty var is honored so the misconfiguration is visible.
            if (!trimmed.starts_with("$")) {
                return trimmed;
            }
        }
    }

    if (adc) {
        if (borrow contents: string = _gcp_gac_contents()) {
            if (borrow pid: string = _gcp_project_id_from_json(contents)) {
                return pid;
            }
        }
    }

    if (borrow pid: string = _gcp_gcloud_config_project()) {
        return pid;
    }

    if (adc) {
        if (borrow path: string = _gcp_adc_config_path()) {
            if (borrow contents: string = _gcp_read_file(path)) {
                if (borrow pid: string = _gcp_project_id_from_json(contents)) {
                    return pid;
                }
            }
        }
    }

    _gcp_metadata_project_id()
}

function _gcp_quota_project_id(credentials_json: string?) -> string? throws never {
    if (borrow val: string = _gcp_env("GOOGLE_CLOUD_QUOTA_PROJECT")) {
        return val.trim();
    }
    match (credentials_json) {
        borrow raw: string => match (_gcp_parse_credential_document(raw)) {
            borrow parsed: _GcpParsedDocument => _gcp_quota_project_id_from_json(parsed.text),
            null => null,
        },
        null => {
            own gac = _gcp_gac_contents() catch (_) {
                baml.errors.AccessError => null,
            };
            if (borrow contents: string = gac) {
                if (borrow qp: string = _gcp_quota_project_id_from_json(contents)) {
                    return qp;
                }
            }
            if (borrow path: string = _gcp_adc_config_path()) {
                if (borrow contents: string = _gcp_read_file(path)) {
                    if (borrow qp: string = _gcp_quota_project_id_from_json(contents)) {
                        return qp;
                    }
                }
            }
            null
        },
    }
}
