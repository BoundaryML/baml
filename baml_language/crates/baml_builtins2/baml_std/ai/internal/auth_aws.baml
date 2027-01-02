class _AwsCredentials {
    access_key_id: string,
    secret_access_key: string,
    session_token: string?,
}

class _AwsUrlParts {
    scheme: string,
    authority: string,
    path: string,
    query: string,
}

class _AwsQueryParam {
    key: string,
    value: string,
}

class _AwsHttpResponse {
    status: int,
    body: string,
    url: string,
}

class _AwsSsoTarget {
    start_url: string,
    region: string,
    cache_key: string,
}

function _aws_bytes_from_ints(bytes: int[]) -> uint8array throws never {
    own n = bytes.length();
    own out = baml.Uint8Array.zeroes(n) catch (_) {
        baml.errors.InvalidArgument => b"",
    };
    own i = 0;
    while (i < n) {
        out[i] = bytes[i];
        i += 1;
    }
    out
}

function _aws_sha256_hex(data: uint8array) -> string throws never {
    own h = baml.crypto.Sha256.new();
    h.update(data);
    h.finish().to_hex()
}

function _aws_rotl32(x: int, n: int) -> int throws never {
    ((x << n) | (x >> (32 - n))) & 0xFFFFFFFF
}

/// (internal) Lowercase hex SHA-1 digest (FIPS 180-4), used exclusively to
/// compute AWS SSO token cache filenames (`~/.aws/sso/cache/<sha1>.json`).
function _aws_sha1_hex(data: uint8array) -> string throws never {
    own orig_len = data.length();
    own bit_len = orig_len * 8;

    own padded: int[] = [];
    own i = 0;
    while (i < orig_len) {
        padded.push(data[i]);
        i += 1;
    }
    padded.push(0x80);
    while ((padded.length() % 64) != 56) {
        padded.push(0);
    }
    padded.push((bit_len >> 56) & 0xFF);
    padded.push((bit_len >> 48) & 0xFF);
    padded.push((bit_len >> 40) & 0xFF);
    padded.push((bit_len >> 32) & 0xFF);
    padded.push((bit_len >> 24) & 0xFF);
    padded.push((bit_len >> 16) & 0xFF);
    padded.push((bit_len >> 8) & 0xFF);
    padded.push(bit_len & 0xFF);

    own h0 = 0x67452301;
    own h1 = 0xEFCDAB89;
    own h2 = 0x98BADCFE;
    own h3 = 0x10325476;
    own h4 = 0xC3D2E1F0;

    own total = padded.length();
    own offset = 0;
    while (offset < total) {
        own w: int[] = [];
        own j = 0;
        while (j < 16) {
            own base = offset + j * 4;
            own word = (padded[base] << 24)
                | (padded[base + 1] << 16)
                | (padded[base + 2] << 8)
                | padded[base + 3];
            w.push(word & 0xFFFFFFFF);
            j += 1;
        }
        while (j < 80) {
            own x = w[j - 3] ^ w[j - 8] ^ w[j - 14] ^ w[j - 16];
            w.push(_aws_rotl32(x, 1));
            j += 1;
        }

        own a = h0;
        own b = h1;
        own c = h2;
        own d = h3;
        own e = h4;

        j = 0;
        while (j < 80) {
            own f = 0;
            own k = 0;
            if (j < 20) {
                f = (b & c) | ((0xFFFFFFFF ^ b) & d);
                k = 0x5A827999;
            } else if (j < 40) {
                f = b ^ c ^ d;
                k = 0x6ED9EBA1;
            } else if (j < 60) {
                f = (b & c) | (b & d) | (c & d);
                k = 0x8F1BBCDC;
            } else {
                f = b ^ c ^ d;
                k = 0xCA62C1D6;
            }
            own temp = (_aws_rotl32(a, 5) + f + e + k + w[j]) & 0xFFFFFFFF;
            e = d;
            d = c;
            c = _aws_rotl32(b, 30);
            b = a;
            a = temp;
            j += 1;
        }

        h0 = (h0 + a) & 0xFFFFFFFF;
        h1 = (h1 + b) & 0xFFFFFFFF;
        h2 = (h2 + c) & 0xFFFFFFFF;
        h3 = (h3 + d) & 0xFFFFFFFF;
        h4 = (h4 + e) & 0xFFFFFFFF;

        offset += 64;
    }

    own digest: int[] = [
        (h0 >> 24) & 0xFF,
        (h0 >> 16) & 0xFF,
        (h0 >> 8) & 0xFF,
        h0 & 0xFF,
        (h1 >> 24) & 0xFF,
        (h1 >> 16) & 0xFF,
        (h1 >> 8) & 0xFF,
        h1 & 0xFF,
        (h2 >> 24) & 0xFF,
        (h2 >> 16) & 0xFF,
        (h2 >> 8) & 0xFF,
        h2 & 0xFF,
        (h3 >> 24) & 0xFF,
        (h3 >> 16) & 0xFF,
        (h3 >> 8) & 0xFF,
        h3 & 0xFF,
        (h4 >> 24) & 0xFF,
        (h4 >> 16) & 0xFF,
        (h4 >> 8) & 0xFF,
        h4 & 0xFF,
    ];
    _aws_bytes_from_ints(digest).to_hex()
}

function _aws_pad2(n: int) -> string throws never {
    if (n < 10) {
        `0${n}`
    } else {
        `${n}`
    }
}

function _aws_pad4(n: int) -> string throws never {
    if (n < 10) {
        `000${n}`
    } else if (n < 100) {
        `00${n}`
    } else if (n < 1000) {
        `0${n}`
    } else {
        `${n}`
    }
}

function _aws_civil_from_days(days: int) -> (int, int, int) throws never {
    own z = days + 719468;
    own era = if (z >= 0) {
        z / 146097
    } else {
        (z - 146096) / 146097
    };
    own doe = z - era * 146097;
    own yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    own y = yoe + era * 400;
    own doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    own mp = (5 * doy + 2) / 153;
    own d = doy - (153 * mp + 2) / 5 + 1;
    own m = if (mp < 10) { mp + 3 } else { mp - 9 };
    own year = if (m <= 2) { y + 1 } else { y };
    (year, m, d)
}

function _aws_format_date(unix_secs: int) -> string throws never {
    own secs = if (unix_secs < 0) { 0 } else { unix_secs };
    own days = secs / 86400;
    own (y, m, d) = _aws_civil_from_days(days);
    `${_aws_pad4(y)}${_aws_pad2(m)}${_aws_pad2(d)}`
}

function _aws_format_date_time(unix_secs: int) -> string throws never {
    own secs = if (unix_secs < 0) { 0 } else { unix_secs };
    own days = secs / 86400;
    own tod = secs % 86400;
    own (y, m, d) = _aws_civil_from_days(days);
    own hh = tod / 3600;
    own mm = tod % 3600 / 60;
    own ss = tod % 60;
    `${_aws_pad4(y)}${_aws_pad2(m)}${_aws_pad2(d)}T${_aws_pad2(hh)}${_aws_pad2(mm)}${_aws_pad2(ss)}Z`
}

function _aws_now_unix_secs() -> int throws never {
    own secs = baml.time.Instant.now().to_timestamp_seconds().to_int() catch (_) {
        baml.errors.InvalidArgument => 0,
    };
    if (secs < 0) {
        0
    } else {
        secs
    }
}

function _aws_is_unreserved_byte(b: int) -> bool throws never {
    (b >= 48 && b <= 57)
        || (b >= 65 && b <= 90)
        || (b >= 97 && b <= 122)
        || b == 45
        || b == 46
        || b == 95
        || b == 126
}

function _aws_hex_upper_byte(nibble: int) -> int throws never {
    if (nibble < 10) {
        48 + nibble
    } else {
        65 + (nibble - 10)
    }
}

function _aws_hex_value(b: int) -> int throws never {
    if (b >= 48 && b <= 57) {
        b - 48
    } else if (b >= 65 && b <= 70) {
        b - 55
    } else if (b >= 97 && b <= 102) {
        b - 87
    } else {
        -1
    }
}

function _aws_percent_encode(s: string, encode_slash: bool) -> string throws never {
    own raw = s.to_utf8();
    own len = raw.length();
    own out: int[] = [];
    own i = 0;
    while (i < len) {
        own b = raw[i];
        if (_aws_is_unreserved_byte(b) || (!encode_slash && b == 47)) {
            out.push(b);
        } else {
            out.push(37);
            out.push(_aws_hex_upper_byte((b >> 4) & 0xF));
            out.push(_aws_hex_upper_byte(b & 0xF));
        }
        i += 1;
    }
    _aws_bytes_from_ints(out).to_string()
}

function _aws_percent_decode_then_encode(s: string) -> string throws never {
    own raw = s.to_utf8();
    own len = raw.length();
    own decoded: int[] = [];
    own i = 0;
    while (i < len) {
        if (raw[i] == 37 && i + 2 < len) {
            own hi = _aws_hex_value(raw[i + 1]);
            own lo = _aws_hex_value(raw[i + 2]);
            if (hi >= 0 && lo >= 0) {
                decoded.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        decoded.push(raw[i]);
        i += 1;
    }
    own decoded_str = _aws_bytes_from_ints(decoded).to_string();
    _aws_percent_encode(decoded_str, true)
}

function _aws_is_valid_scheme(scheme: string) -> bool throws never {
    if (scheme.is_empty()) {
        return false;
    }
    own chars = scheme.chars();
    own first = chars[0];
    if (!(first >= "a" && first <= "z")) {
        return false;
    }
    own i = 1;
    while (i < chars.length()) {
        own ch = chars[i];
        own ok = (ch >= "a" && ch <= "z")
            || (ch >= "0" && ch <= "9")
            || ch == "+"
            || ch == "-"
            || ch == ".";
        if (!ok) {
            return false;
        }
        i += 1;
    }
    true
}

/// (internal) Splits `url` into scheme, authority, path, and query without
/// depending on `baml.url`. Never quotes the URL in error messages (query
/// strings may carry credentials). When `require_canonical_ascii_host` is true
/// (SigV4 signing), rejects percent-encoded or non-ASCII hostnames that would
/// serialize differently at the HTTP transport layer.
function _aws_parse_url_impl(url: string, require_canonical_ascii_host: bool) -> _AwsUrlParts
    throws baml.errors.AccessError
{
    own sep = url.index_of("://");
    own sep_idx = match (sep) {
        borrow idx: int => idx,
        null => throw baml.errors.AccessError {
            message: "AWS SigV4 signing: invalid request URL for signing: it has no scheme (`https://…`)",
        },
    };
    own scheme = url.slice(0, sep_idx).to_lower_case();
    if (!_aws_is_valid_scheme(scheme)) {
        throw baml.errors.AccessError {
            message: "AWS SigV4 signing: invalid request URL for signing: it has an invalid scheme",
        };
    }
    own rest = url.slice(sep_idx + 3, url.length());

    own authority_end = rest.length();
    if (borrow slash: int = rest.index_of("/")) {
        if (slash < authority_end) {
            authority_end = slash;
        }
    }
    if (borrow qmark: int = rest.index_of("?")) {
        if (qmark < authority_end) {
            authority_end = qmark;
        }
    }
    if (borrow hash: int = rest.index_of("#")) {
        if (hash < authority_end) {
            authority_end = hash;
        }
    }

    own authority = rest.slice(0, authority_end);
    if (authority.is_empty()) {
        throw baml.errors.AccessError {
            message: "AWS SigV4 signing: invalid request URL for signing: it has no host",
        };
    }
    if (_aws_extract_host_no_userinfo(authority, require_canonical_ascii_host) == null) {
        throw baml.errors.AccessError {
            message: "AWS SigV4 signing: invalid request URL for signing: it has an invalid host or port",
        };
    }

    own remainder_with_fragment = rest.slice(authority_end, rest.length());
    own remainder = if (borrow f_idx: int = remainder_with_fragment.index_of("#")) {
        remainder_with_fragment.slice(0, f_idx)
    } else {
        remainder_with_fragment
    };
    own path = "";
    own query = "";
    if (borrow q_idx: int = remainder.index_of("?")) {
        path = remainder.slice(0, q_idx);
        query = remainder.slice(q_idx + 1, remainder.length());
    } else {
        path = remainder;
    }

    _AwsUrlParts {
        scheme: scheme,
        authority: authority,
        path: path,
        query: query,
    }
}

function _aws_parse_url(url: string) -> _AwsUrlParts throws baml.errors.AccessError {
    _aws_parse_url_impl(url, true)
}

function _aws_strip_url_tab_newline(s: string) -> string throws never {
    own raw = s.to_utf8();
    own len = raw.length();
    own out: int[] = [];
    own i = 0;
    while (i < len) {
        own b = raw[i];
        if (b != 0x09 && b != 0x0A && b != 0x0D) {
            out.push(b);
        }
        i += 1;
    }
    _aws_bytes_from_ints(out).to_string()
}

/// (internal) Applies WHATWG URL path preprocessing and percent-encoding
/// (matching `url::Url` / Fetch serialization) before SigV4 path normalization
/// and double-encoding, preserving existing `%XX` escapes verbatim.
///
/// Removes raw TAB, LF, and CR (`0x09`, `0x0A`, `0x0D`), and for special
/// schemes (`http`/`https`) maps `\` (`0x5C`) to `/` (`0x2F`) before splitting.
function _aws_url_serialize_path(path: string, is_special_scheme: bool) -> string throws never {
    own raw = path.to_utf8();
    own len = raw.length();
    own out: int[] = [];
    own i = 0;
    while (i < len) {
        own b = raw[i];
        if (b == 0x09 || b == 0x0A || b == 0x0D) {
            i += 1;
            continue;
        }
        if (is_special_scheme && b == 0x5C) {
            out.push(0x2F);
            i += 1;
            continue;
        }
        own needs_encode = b <= 0x1F
            || b >= 0x7F
            || b == 0x20
            || b == 0x22
            || b == 0x23
            || b == 0x3C
            || b == 0x3E
            || b == 0x3F
            || b == 0x60
            || b == 0x7B
            || b == 0x7D;
        if (needs_encode) {
            out.push(37);
            out.push(_aws_hex_upper_byte((b >> 4) & 0xF));
            out.push(_aws_hex_upper_byte(b & 0xF));
        } else {
            out.push(b);
        }
        i += 1;
    }
    _aws_bytes_from_ints(out).to_string()
}

function _aws_format_ipv6(groups: string[]) -> string throws never {
    own best_start = -1;
    own best_len = 0;
    own cur_start = -1;
    own cur_len = 0;
    own i = 0;
    while (i < 8) {
        if (groups[i] == "0") {
            if (cur_start == -1) {
                cur_start = i;
                cur_len = 1;
            } else {
                cur_len += 1;
            }
            if (cur_len > best_len) {
                best_start = cur_start;
                best_len = cur_len;
            }
        } else {
            cur_start = -1;
            cur_len = 0;
        }
        i += 1;
    }
    if (best_len < 2) {
        return `[${groups.join(":")}]`;
    }
    own left: string[] = [];
    own j = 0;
    while (j < best_start) {
        left.push(groups[j]);
        j += 1;
    }
    own right: string[] = [];
    own k = best_start + best_len;
    while (k < 8) {
        right.push(groups[k]);
        k += 1;
    }
    `[${left.join(":")}::${right.join(":")}]`
}

/// (internal) Computes the SigV4 `host` header value, normalizing host case,
/// RFC 5952 IPv6 spelling, and numeric port formatting (`:` / `:0000443` ->
/// stripped for `https`), matching `url::Url` / Fetch transport serialization.
function _aws_host_header(parts: _AwsUrlParts) -> string throws never {
    own raw_host = parts.authority;
    own port_num: int? = null;
    if (parts.authority.starts_with("[")) {
        if (borrow close: int = parts.authority.index_of("]")) {
            raw_host = parts.authority.slice(0, close + 1);
            own after = parts.authority.slice(close + 1, parts.authority.length());
            if (after.starts_with(":")) {
                port_num = _aws_parse_port_num(after.slice(1, after.length()));
            }
        }
    } else if (borrow colon: int = parts.authority.last_index_of(":")) {
        own host = parts.authority.slice(0, colon);
        own p = parts.authority.slice(colon + 1, parts.authority.length());
        if (p.is_empty()) {
            raw_host = host;
        } else if (borrow parsed: int = _aws_parse_port_num(p)) {
            raw_host = host;
            port_num = parsed;
        }
    }
    own canonical_host = if (raw_host.starts_with("[")) {
        match (_aws_expand_ipv6(raw_host.to_lower_case())) {
            borrow gs: string[] => _aws_format_ipv6(gs),
            null => raw_host.to_lower_case(),
        }
    } else {
        raw_host.to_lower_case()
    };
    match (port_num) {
        borrow p: int => {
            if ((parts.scheme == "http" && p == 80) || (parts.scheme == "https" && p == 443)) {
                canonical_host
            } else {
                `${canonical_host}:${p}`
            }
        },
        null => canonical_host,
    }
}

function _aws_is_single_dot_segment(seg: string) -> bool throws never {
    own lower = seg.to_lower_case();
    lower == "." || lower == "%2e"
}

function _aws_is_double_dot_segment(seg: string) -> bool throws never {
    own lower = seg.to_lower_case();
    lower == ".." || lower == ".%2e" || lower == "%2e." || lower == "%2e%2e"
}

/// (internal) RFC 3986 / WHATWG dot-segment removal (including encoded `%2e`
/// variants) for SigV4 canonical URI paths.
///
/// Runs transport dot-segment resolution BEFORE collapsing repeated slashes so
/// `/a//%2e%2e/b` removes the preceding empty segment (yielding `/a/b`, matching
/// `url::Url` and Fetch) rather than popping `a`.
function _aws_normalize_uri_path(uri_path: string) -> string throws never {
    if (uri_path.is_empty()) {
        return "/";
    }
    own with_slash = if (uri_path.starts_with("/")) {
        uri_path
    } else {
        "/" + uri_path
    };
    if (
        !with_slash.includes(".")
            && !with_slash.includes("//")
            && !with_slash.includes("%2e")
            && !with_slash.includes("%2E")
    ) {
        return with_slash;
    }

    own raw_segments = with_slash.slice(1, with_slash.length()).split("/");
    own resolved: string[] = [];
    own idx = 0;
    own total = raw_segments.length();
    while (idx < total) {
        own segment = raw_segments[idx];
        own is_last = idx == total - 1;
        if (_aws_is_single_dot_segment(segment)) {
            if (is_last) {
                resolved.push("");
            }
        } else if (_aws_is_double_dot_segment(segment)) {
            own _ = resolved.pop();
            if (is_last) {
                resolved.push("");
            }
        } else {
            resolved.push(segment);
        }
        idx += 1;
    }

    own ends_with_slash = resolved.length() > 0 && resolved[resolved.length() - 1] == "";
    own collapsed: string[] = [];
    for (borrow segment in resolved) {
        if (!segment.is_empty()) {
            collapsed.push(segment);
        }
    }
    own result = "/" + collapsed.join("/");
    if (ends_with_slash && !result.ends_with("/")) {
        result = result + "/";
    }
    result
}

/// (internal) Applies transport-compatible path serialization for `scheme`,
/// normalizes dot-segments, and double-encodes `path` (SigV4 default settings:
/// `UriPathNormalizationMode::Enabled` + `PercentEncodingMode::Double`).
function _aws_canonicalize_path_for_scheme(path: string, scheme: string) -> string throws never {
    own is_special_scheme = scheme == "http" || scheme == "https";
    own serialized = _aws_url_serialize_path(path, is_special_scheme);
    own normalized = _aws_normalize_uri_path(serialized);
    _aws_percent_encode(normalized, false)
}

function _aws_canonicalize_path(path: string) -> string throws never {
    _aws_canonicalize_path_for_scheme(path, "https")
}

function _aws_canonicalize_query(query: string) -> string throws never {
    own cleaned = _aws_strip_url_tab_newline(query);
    if (cleaned.is_empty()) {
        return "";
    }
    own pairs: _AwsQueryParam[] = [];
    for (borrow part in cleaned.split("&")) {
        if (part.is_empty()) {
            continue;
        }
        own raw_k = part;
        own raw_v = "";
        if (borrow eq_idx: int = part.index_of("=")) {
            raw_k = part.slice(0, eq_idx);
            raw_v = part.slice(eq_idx + 1, part.length());
        }
        pairs.push(_AwsQueryParam {
            key: _aws_percent_decode_then_encode(raw_k),
            value: _aws_percent_decode_then_encode(raw_v),
        });
    }
    pairs.sort_by(
        (a: _AwsQueryParam, b: _AwsQueryParam) -> baml.ops.Ordering throws never {
            if (a.key < b.key) {
                baml.ops.Ordering.Less
            } else if (a.key > b.key) {
                baml.ops.Ordering.Greater
            } else if (a.value < b.value) {
                baml.ops.Ordering.Less
            } else if (a.value > b.value) {
                baml.ops.Ordering.Greater
            } else {
                baml.ops.Ordering.Equal
            }
        },
    );
    own encoded: string[] = [];
    for (borrow pair in pairs) {
        encoded.push(`${pair.key}=${pair.value}`);
    }
    encoded.join("&")
}

function _aws_trim_all(value: string) -> string throws never {
    own chars = value.chars();
    own n = chars.length();
    own start = 0;
    while (start < n && chars[start] == " ") {
        start += 1;
    }
    own end = n;
    while (end > start && chars[end - 1] == " ") {
        end -= 1;
    }
    own out: string[] = [];
    own prev_space = false;
    own i = start;
    while (i < end) {
        own ch = chars[i];
        if (ch == " ") {
            if (!prev_space) {
                out.push(" ");
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
        i += 1;
    }
    out.join("")
}

function _aws_is_excluded_header(lower_name: string) -> bool throws never {
    lower_name == "authorization"
        || lower_name == "user-agent"
        || lower_name == "x-amzn-trace-id"
        || lower_name == "transfer-encoding"
}

function _aws_push_header(mut grouped: map<string, string[]>, name: string, value: string) -> void
    throws never
{
    if (grouped.has(name)) {
        grouped[name].push(value);
    } else {
        own _ = grouped.set(name, [value]);
    }
}

function _aws_signing_key(
    secret: string,
    date_stamp: string,
    region: string,
    service: string,
) -> uint8array throws never {
    own k_date = baml.crypto.HmacSha256.mac(`AWS4${secret}`.to_utf8(), date_stamp.to_utf8());
    own k_region = baml.crypto.HmacSha256.mac(k_date, region.to_utf8());
    own k_service = baml.crypto.HmacSha256.mac(k_region, service.to_utf8());
    baml.crypto.HmacSha256.mac(k_service, "aws4_request".to_utf8())
}

/// (internal) Headers the signer computes itself; caller-supplied copies are
/// dropped so they are never concatenated into canonical headers or sent stale.
function _aws_is_signer_owned_header(lower_name: string) -> bool throws never {
    lower_name == "host" || lower_name == "x-amz-date" || lower_name == "x-amz-security-token"
}

function _aws_sign_headers_at(
    method: string,
    url: string,
    headers: map<string, string>,
    body: uint8array,
    creds: _AwsCredentials,
    region: string,
    service: string,
    unix_secs: int,
) -> map<string, string> throws baml.errors.AccessError {
    own parts = _aws_parse_url(url);
    own date_stamp = _aws_format_date(unix_secs);
    own date_time = _aws_format_date_time(unix_secs);
    own payload_hash = _aws_sha256_hex(body);

    own grouped: map<string, string[]> = {};
    for (own (name, value) in headers.entries()) {
        own lower = name.to_lower_case();
        if (_aws_is_signer_owned_header(lower)) {
            continue;
        }
        _aws_push_header(mut grouped, lower, _aws_trim_all(value));
    }
    _aws_push_header(mut grouped, "host", _aws_host_header(parts));
    _aws_push_header(mut grouped, "x-amz-date", date_time);
    if (borrow token: string = creds.session_token) {
        _aws_push_header(mut grouped, "x-amz-security-token", token);
    }

    own signed_names: string[] = [];
    for (own name in grouped.keys()) {
        if (!_aws_is_excluded_header(name)) {
            signed_names.push(name);
        }
    }
    signed_names.sort();

    own canonical_header_lines: string[] = [];
    for (borrow name in signed_names) {
        own joined = if (borrow vals: string[] = grouped.get(name)) {
            vals.join(",")
        } else {
            ""
        };
        canonical_header_lines.push(`${name}:${joined}\n`);
    }
    own canonical_headers = canonical_header_lines.join("");
    own signed_headers = signed_names.join(";");

    own canonical_path = _aws_canonicalize_path_for_scheme(parts.path, parts.scheme);
    own canonical_query = _aws_canonicalize_query(parts.query);

    own canonical_request = `${method}\n${canonical_path}\n${canonical_query}\n${canonical_headers}\n${signed_headers}\n${payload_hash}`;

    own scope = `${date_stamp}/${region}/${service}/aws4_request`;
    own string_to_sign =
        `AWS4-HMAC-SHA256\n${date_time}\n${scope}\n${_aws_sha256_hex(canonical_request.to_utf8())}`;

    own signing_key = _aws_signing_key(creds.secret_access_key, date_stamp, region, service);
    own signature = baml.crypto.HmacSha256.mac(signing_key, string_to_sign.to_utf8()).to_hex();

    own authorization = `AWS4-HMAC-SHA256 Credential=${creds.access_key_id}/${scope}, SignedHeaders=${signed_headers}, Signature=${signature}`;

    own out: map<string, string> = { "x-amz-date": date_time, "authorization": authorization };
    if (borrow token: string = creds.session_token) {
        own _ = out.set("x-amz-security-token", token);
    }
    out
}

function _aws_strip_ini_comment(line: string) -> string throws never {
    own chars = line.chars();
    own n = chars.length();
    own prev_ws = true;
    own i = 0;
    while (i < n) {
        own ch = chars[i];
        if ((ch == "#" || ch == ";") && prev_ws) {
            return line.slice(0, i);
        }
        prev_ws = ch == " " || ch == "\t";
        i += 1;
    }
    line
}

function _aws_parse_ini(text: string) -> map<string, map<string, string>> throws never {
    own sections: map<string, map<string, string>> = {};
    own current: string? = null;

    for (borrow raw in text.lines()) {
        own line = _aws_strip_ini_comment(raw).trim();
        if (line.is_empty()) {
            continue;
        }
        if (line.starts_with("[")) {
            if (line.ends_with("]") && line.length() >= 2) {
                own name = line.slice(1, line.length() - 1).trim();
                if (!sections.has(name)) {
                    own empty: map<string, string> = {};
                    own _ = sections.set(name, own empty);
                }
                current = name;
            }
            continue;
        }
        if (borrow section: string = current) {
            if (borrow eq_idx: int = line.index_of("=")) {
                own key = line.slice(0, eq_idx).trim();
                own value = line.slice(eq_idx + 1, line.length()).trim();
                if (!key.is_empty()) {
                    if (sections.has(section)) {
                        own _ = sections[section].set(key, value);
                    } else {
                        own entries: map<string, string> = {};
                        own _ = entries.set(key, value);
                        own _ = sections.set(section, own entries);
                    }
                }
            }
        }
    }

    sections
}

function _aws_env(key: string) -> string? throws never {
    baml.env.get(key) catch (_) {
        baml.errors.Io => null,
        baml.errors.ParseError => null,
    }
}

function _aws_read_file(path: string) -> string? throws never {
    baml.fs.read(path) catch (_) {
        baml.errors.Io => null,
        baml.errors.ParseError => null,
    }
}

function _aws_active_profile_name(profile_override: string?) -> string throws never {
    if (borrow p: string = profile_override) {
        if (!p.is_empty()) {
            return p;
        }
    }
    if (borrow p: string = _aws_env("AWS_PROFILE")) {
        if (!p.is_empty()) {
            return p;
        }
    }
    "default"
}

function _aws_home_dir() -> string? throws never {
    if (borrow h: string = _aws_env("HOME")) {
        if (!h.is_empty()) {
            return h;
        }
    }
    if (borrow h: string = _aws_env("USERPROFILE")) {
        if (!h.is_empty()) {
            return h;
        }
    }
    null
}

function _aws_config_path() -> string? throws never {
    if (borrow p: string = _aws_env("AWS_CONFIG_FILE")) {
        if (!p.is_empty()) {
            return p;
        }
    }
    if (borrow h: string = _aws_home_dir()) {
        return `${h}/.aws/config`;
    }
    null
}

function _aws_credentials_path() -> string? throws never {
    if (borrow p: string = _aws_env("AWS_SHARED_CREDENTIALS_FILE")) {
        if (!p.is_empty()) {
            return p;
        }
    }
    if (borrow h: string = _aws_home_dir()) {
        return `${h}/.aws/credentials`;
    }
    null
}

function _aws_config_section_to_profile(section: string) -> string? throws never {
    if (section == "default") {
        return "default";
    }
    if (section.starts_with("profile ")) {
        return section.slice(8, section.length()).trim();
    }
    null
}

function _aws_merge_section(
    mut profiles: map<string, map<string, string>>,
    name: string,
    entries: map<string, string>,
) -> void throws never {
    if (profiles.has(name)) {
        for (own (k, v) in entries.entries()) {
            own _ = profiles[name].set(k, v);
        }
    } else {
        own copy: map<string, string> = {};
        for (own (k, v) in entries.entries()) {
            own _ = copy.set(k, v);
        }
        own _ = profiles.set(name, own copy);
    }
}

function _aws_load_profiles() -> map<string, map<string, string>> throws never {
    own profiles: map<string, map<string, string>> = {};

    if (borrow path: string = _aws_config_path()) {
        if (borrow text: string = _aws_read_file(path)) {
            own ini = _aws_parse_ini(text);
            for (own (section, entries) in ini.entries()) {
                if (borrow name: string = _aws_config_section_to_profile(section)) {
                    _aws_merge_section(mut profiles, name, entries);
                }
            }
        }
    }

    if (borrow path: string = _aws_credentials_path()) {
        if (borrow text: string = _aws_read_file(path)) {
            own ini = _aws_parse_ini(text);
            for (own (section, entries) in ini.entries()) {
                _aws_merge_section(mut profiles, section, entries);
            }
        }
    }

    profiles
}

function _aws_load_sso_sessions() -> map<string, map<string, string>> throws never {
    own sessions: map<string, map<string, string>> = {};
    if (borrow path: string = _aws_config_path()) {
        if (borrow text: string = _aws_read_file(path)) {
            own ini = _aws_parse_ini(text);
            for (own (section, entries) in ini.entries()) {
                if (section.starts_with("sso-session ")) {
                    own name = section.slice(12, section.length()).trim();
                    own _ = sessions.set(name, own entries);
                }
            }
        }
    }
    sessions
}

function _aws_resolve_region_from_profiles(
    profiles: map<string, map<string, string>>,
    selected_profile: string,
) -> string? throws never {
    own current = selected_profile;
    own visited: string[] = [];
    own result: string? = null;

    while (!visited.includes(current)) {
        visited.push(current);

        if (borrow p: map<string, string> = profiles.get(current)) {
            if (borrow region: string = p.get("region")) {
                result = region;
                break;
            }
            if (borrow source: string = p.get("source_profile")) {
                if (source == current) {
                    break;
                }
                current = source;
            } else {
                break;
            }
        } else {
            break;
        }
    }

    result
}

function _aws_json_string_field(val: baml.json.json, field: string) -> string? throws never {
    own target = field.to_lower_case();
    match (val) {
        borrow obj: map<string, baml.json.json> => {
            for (own (k, v) in obj.entries()) {
                if (k.to_lower_case() == target) {
                    if (borrow s: string = v) {
                        return s;
                    }
                }
            }
            null
        },
        _ => null,
    }
}

function _aws_json_int_field(val: baml.json.json, field: string) -> int? throws never {
    own target = field.to_lower_case();
    match (val) {
        borrow obj: map<string, baml.json.json> => {
            for (own (k, v) in obj.entries()) {
                if (k.to_lower_case() == target) {
                    if (borrow n: int = v) {
                        return n;
                    }
                }
            }
            null
        },
        _ => null,
    }
}

function _aws_parse_json(text: string, context: string) -> baml.json.json
    throws baml.errors.AccessError
{
    baml.json.parse(text) catch (e) {
        baml.json.ParseError => {
            throw baml.errors.AccessError {
                message: `AWS credentials: AWS credential parse error: ${context}: ${e.message}`,
            };
        },
    }
}

function _aws_credentials_from_value(val: baml.json.json) -> _AwsCredentials
    throws baml.errors.AccessError
{
    own access_key_id = _aws_json_string_field(val, "AccessKeyId");
    own akid = match (access_key_id) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing AccessKeyId",
        },
    };
    own secret_access_key = _aws_json_string_field(val, "SecretAccessKey");
    own secret = match (secret_access_key) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing SecretAccessKey",
        },
    };
    own token = _aws_json_string_field(val, "SessionToken") ?? _aws_json_string_field(val, "Token");
    _AwsCredentials {
        access_key_id: akid,
        secret_access_key: secret,
        session_token: token,
    }
}

function _aws_parse_credential_process(stdout: string) -> _AwsCredentials
    throws baml.errors.AccessError
{
    own val = _aws_parse_json(stdout.trim(), "invalid credential_process output");
    own version = _aws_json_int_field(val, "Version");
    if (version != 1) {
        throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: credential_process output must have Version == 1",
        };
    }
    own akid = match (_aws_json_string_field(val, "AccessKeyId")) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing AccessKeyId",
        },
    };
    own secret = match (_aws_json_string_field(val, "SecretAccessKey")) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing SecretAccessKey",
        },
    };
    own token = _aws_json_string_field(val, "SessionToken");
    _AwsCredentials {
        access_key_id: akid,
        secret_access_key: secret,
        session_token: token,
    }
}

function _aws_parse_refreshable_credentials(body: string) -> _AwsCredentials
    throws baml.errors.Io | baml.errors.AccessError
{
    own val = _aws_parse_json(body, "invalid credential JSON");
    if (borrow code: string = _aws_json_string_field(val, "Code")) {
        if (code.to_lower_case() != "success") {
            own msg = _aws_json_string_field(val, "Message") ?? "no message";
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: credential endpoint returned error [${code}]: ${msg}`,
            };
        }
    }
    own akid = match (_aws_json_string_field(val, "AccessKeyId")) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing AccessKeyId",
        },
    };
    own secret = match (_aws_json_string_field(val, "SecretAccessKey")) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing SecretAccessKey",
        },
    };
    own token = match (
        _aws_json_string_field(val, "Token") ?? _aws_json_string_field(val, "SessionToken")
    ) {
        borrow s: string => s,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing Token",
        },
    };
    own exp = _aws_json_string_field(val, "Expiration") ?? _aws_json_string_field(val, "ExpiresAt");
    if (exp == null) {
        throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: missing Expiration",
        };
    }
    _AwsCredentials {
        access_key_id: akid,
        secret_access_key: secret,
        session_token: token,
    }
}

function _aws_parse_env_bool(raw: string) -> bool? throws never {
    match (raw.trim().to_lower_case()) {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => null,
    }
}

function _aws_split_command(command: string) -> string[]? throws never {
    own chars = command.chars();
    own n = chars.length();
    own parts: string[] = [];
    own current: string[] = [];
    own has_current = false;
    own quote: string? = null;
    own i = 0;

    while (i < n) {
        own c = chars[i];
        i += 1;
        if (own q: string = quote) {
            if (q == "'") {
                if (c == "'") {
                    quote = null;
                } else {
                    current.push(c);
                }
            } else {
                if (c == "\"") {
                    quote = null;
                } else if (c == "\\") {
                    if (i >= n) {
                        return null;
                    }
                    own next = chars[i];
                    i += 1;
                    if (next == "\"" || next == "\\" || next == "$" || next == "`") {
                        current.push(next);
                    } else {
                        current.push("\\");
                        current.push(next);
                    }
                } else {
                    current.push(c);
                }
            }
        } else {
            if (c == "'" || c == "\"") {
                quote = c;
                has_current = true;
            } else if (c == "\\") {
                if (i >= n) {
                    return null;
                }
                own next = chars[i];
                i += 1;
                current.push(next);
                has_current = true;
            } else if (c.is_whitespace()) {
                if (has_current) {
                    parts.push(current.join(""));
                    own _ = current.clear();
                    has_current = false;
                }
            } else {
                current.push(c);
                has_current = true;
            }
        }
    }

    if (quote != null) {
        return null;
    }
    if (has_current) {
        parts.push(current.join(""));
    }
    if (parts.length() == 0) {
        null
    } else {
        parts
    }
}

function _aws_http_request(
    method: string,
    url: string,
    own headers: map<string, string>,
) -> _AwsHttpResponse throws baml.errors.Io {
    own req = baml.http.Request {
        method: method,
        url: url,
        headers: own headers,
        body: "",
        timeout: baml.time.Duration.from_seconds(5),
        connect_timeout: baml.time.Duration.from_seconds(0),
    };
    own resp = baml.http.send(req) catch (e) {
        baml.errors.Io => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: ${e.message}`,
            };
        },
        baml.errors.Timeout => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: ${e.message}`,
            };
        },
        baml.errors.InvalidArgument => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: ${e.message}`,
            };
        },
    };
    own body = resp.text() catch (e) {
        baml.errors.Io => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: ${e.message}`,
            };
        },
        baml.errors.Timeout => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: ${e.message}`,
            };
        },
    };
    _AwsHttpResponse {
        status: resp.status_code,
        body: body,
        url: resp.url,
    }
}

function _aws_credentials_from_options(
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
) -> _AwsCredentials? throws baml.errors.AccessError {
    if (borrow akid: string = access_key_id) {
        if (borrow secret: string = secret_access_key) {
            return _AwsCredentials {
                access_key_id: akid,
                secret_access_key: secret,
                session_token: session_token,
            };
        }
    }
    if (access_key_id == null && secret_access_key == null && session_token == null) {
        return null;
    }
    own missing: string[] = [];
    if (access_key_id == null) {
        missing.push("access_key_id");
    }
    if (secret_access_key == null) {
        missing.push("secret_access_key");
    }
    throw baml.errors.AccessError {
        message: `AWS static credentials are incomplete: ${missing.join(", ")} not set. Set access_key_id and secret_access_key together (and session_token for temporary credentials), or none of them to use the AWS provider chain.`,
    };
}

function _aws_creds_from_env() -> _AwsCredentials? throws never {
    own akid = _aws_env("AWS_ACCESS_KEY_ID");
    own secret = _aws_env("AWS_SECRET_ACCESS_KEY");
    if (borrow a: string = akid) {
        if (borrow s: string = secret) {
            if (!a.trim().is_empty() && !s.trim().is_empty()) {
                own token: string? = null;
                if (borrow raw_tok: string = _aws_env("AWS_SESSION_TOKEN")) {
                    own trimmed = raw_tok.trim();
                    if (!trimmed.is_empty()) {
                        token = trimmed;
                    }
                }
                return _AwsCredentials {
                    access_key_id: a,
                    secret_access_key: s,
                    session_token: token,
                };
            }
        }
    }
    null
}

function _aws_creds_from_sso(profile: map<string, string>) -> _AwsCredentials
    throws baml.errors.Io | baml.errors.AccessError
{
    own account_id = profile.get("sso_account_id") ?? "";
    own role_name = profile.get("sso_role_name") ?? "";

    own target = match (profile.get("sso_session")) {
        borrow session: string => {
            own sessions = _aws_load_sso_sessions();
            borrow s_opt = sessions.get(session);
            borrow s = match (s_opt) {
                borrow found: map<string, string> => found,
                null => {
                    throw baml.errors.AccessError {
                        message: `AWS credentials: AWS credential parse error: sso-session '${session}' not found in config`,
                    };
                },
            };
            own start_url = match (s.get("sso_start_url")) {
                borrow v: string => v,
                null => {
                    throw baml.errors.AccessError {
                        message: "AWS credentials: AWS credential parse error: sso-session missing sso_start_url",
                    };
                },
            };
            own region = match (s.get("sso_region")) {
                borrow v: string => v,
                null => {
                    throw baml.errors.AccessError {
                        message: "AWS credentials: AWS credential parse error: sso-session missing sso_region",
                    };
                },
            };
            _AwsSsoTarget {
                start_url: start_url,
                region: region,
                cache_key: session,
            }
        },
        null => {
            own start_url = match (profile.get("sso_start_url")) {
                borrow v: string => v,
                null => {
                    throw baml.errors.AccessError {
                        message: "AWS credentials: AWS credential parse error: profile missing sso_start_url",
                    };
                },
            };
            own region = match (profile.get("sso_region")) {
                borrow v: string => v,
                null => {
                    throw baml.errors.AccessError {
                        message: "AWS credentials: AWS credential parse error: profile missing sso_region",
                    };
                },
            };
            _AwsSsoTarget {
                start_url: start_url,
                region: region,
                cache_key: start_url,
            }
        },
    };

    own region_trimmed = target.region.trim().to_lower_case();
    if (!_aws_is_valid_region(region_trimmed)) {
        throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: invalid sso_region",
        };
    }

    own home = match (_aws_home_dir()) {
        borrow h: string => h,
        null => throw baml.errors.Io {
            message: "AWS credentials: AWS config IO error: cannot determine home directory for SSO cache",
        },
    };
    own hash = _aws_sha1_hex(target.cache_key.to_utf8());
    own cache_path = `${home}/.aws/sso/cache/${hash}.json`;
    own token_json = match (_aws_read_file(cache_path)) {
        borrow text: string => text,
        null => throw baml.errors.Io {
            message: `AWS credentials: AWS config IO error: SSO token cache not found at ${cache_path}; run \`aws sso login\``,
        },
    };
    own token_val = _aws_parse_json(token_json, "invalid SSO token cache");
    own access_token = match (baml.json.field(token_val, "accessToken")) {
        borrow s: string => s,
        _ => throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: SSO token cache missing accessToken",
        },
    };

    own url = `https://portal.sso.${region_trimmed}.amazonaws.com/federation/credentials?role_name=${_aws_percent_encode(role_name, true)}&account_id=${_aws_percent_encode(account_id, true)}`;
    own resp = _aws_http_request("GET", url, { "x-amz-sso_bearer_token": access_token });
    if (resp.status != 200) {
        throw baml.errors.Io {
            message: `AWS credentials: AWS config IO error: SSO GetRoleCredentials returned HTTP ${resp.status}`,
        };
    }
    own body_val = _aws_parse_json(resp.body, "invalid SSO credentials response");
    borrow role_creds = baml.json.field(body_val, "roleCredentials");
    if (role_creds == null) {
        throw baml.errors.AccessError {
            message: "AWS credentials: AWS credential parse error: SSO response missing roleCredentials",
        };
    }
    _aws_credentials_from_value(role_creds)
}

function _aws_run_credential_process(command: string) -> _AwsCredentials
    throws baml.errors.Io | baml.errors.AccessError
{
    own opted_in = false;
    if (borrow raw_flag: string = _aws_env("BAML_AWS_CREDENTIAL_PROCESS")) {
        if (!raw_flag.trim().is_empty()) {
            if (borrow parsed: bool = _aws_parse_env_bool(raw_flag)) {
                opted_in = parsed;
            } else {
                throw baml.errors.Io {
                    message: `AWS credentials: AWS config IO error: BAML_AWS_CREDENTIAL_PROCESS must be a boolean (1/true/yes/on or 0/false/no/off), got "${raw_flag}"`,
                };
            }
        }
    }
    if (!opted_in) {
        throw baml.errors.Io {
            message: "AWS credentials: AWS config IO error: credential_process is disabled: it runs an arbitrary command outside BAML's IO sandbox, so it is opt-in. Set BAML_AWS_CREDENTIAL_PROCESS=1 to allow it.",
        };
    }
    own argv = match (own _aws_split_command(command)) {
        own tokens: string[] => tokens,
        null => {
            throw baml.errors.Io {
                message: "AWS credentials: AWS config IO error: credential_process is not a runnable command line (empty, or an unterminated quote)",
            };
        },
    };
    own out = baml.sys.run(
        argv[0],
        args = argv.slice(1, argv.length()),
        capture_output = true,
        stdin = "ignore",
    ) catch (e) {
        baml.errors.Io => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: failed to spawn credential_process: ${e.message}`,
            };
        },
        baml.errors.Timeout => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: failed to spawn credential_process: ${e.message}`,
            };
        },
        baml.errors.InvalidArgument => {
            throw baml.errors.Io {
                message: `AWS credentials: AWS config IO error: failed to spawn credential_process: ${e.message}`,
            };
        },
    };
    if (!out.ok()) {
        own status = if (out.signal != null) {
            -1
        } else {
            out.exit_code
        };
        throw baml.errors.Io {
            message: `AWS credentials: AWS config IO error: credential_process exited with status ${status}`,
        };
    }
    _aws_parse_credential_process(out.stdout.to_string())
}

function _aws_creds_from_profile(profile_override: string?) -> _AwsCredentials?
    throws baml.errors.Io | baml.errors.AccessError
{
    own profiles = _aws_load_profiles();
    own name = _aws_active_profile_name(profile_override);
    borrow profile = profiles.get(name);
    if (borrow p: map<string, string> = profile) {
        // Assume-role profiles are not yet implemented; fail explicitly rather
        // than silently signing with base static keys or falling through to
        // container/IMDS credentials for a different principal.
        if (borrow role_arn: string = p.get("role_arn")) {
            if (!role_arn.is_empty()) {
                throw baml.errors.AccessError {
                    message: `AWS credentials: profile '${name}' sets 'role_arn', which is not yet supported`,
                };
            }
        }

        if (borrow access: string = p.get("aws_access_key_id")) {
            if (borrow secret: string = p.get("aws_secret_access_key")) {
                if (!access.is_empty() && !secret.is_empty()) {
                    own token: string? = null;
                    if (borrow t: string = p.get("aws_session_token")) {
                        if (!t.is_empty()) {
                            token = t;
                        }
                    }
                    return _AwsCredentials {
                        access_key_id: access,
                        secret_access_key: secret,
                        session_token: token,
                    };
                }
            }
        }

        if (borrow command: string = p.get("credential_process")) {
            if (!command.is_empty()) {
                return _aws_run_credential_process(command);
            }
        }

        if (p.has("sso_account_id") && p.has("sso_role_name")) {
            return _aws_creds_from_sso(p);
        }

        // `source_profile` is not followed for credentials. Fail explicitly
        // instead of falling through to container or IMDS credentials for a
        // different principal.
        if (borrow source: string = p.get("source_profile")) {
            if (!source.is_empty()) {
                throw baml.errors.AccessError {
                    message: `AWS credentials: profile '${name}' sets 'source_profile' without a usable credential source; assume-role is not yet supported`,
                };
            }
        }
    }
    null
}

function _aws_parse_ipv4_octet(s: string) -> int? throws never {
    if (s.is_empty() || s.length() > 3 || !s.is_ascii_numeric()) {
        return null;
    }
    own val = int.parse(s) catch (_) {
        baml.errors.ParseError => -1,
    };
    if (val >= 0 && val <= 255) {
        val
    } else {
        null
    }
}

/// (internal) Parses a non-empty ASCII decimal port (`0..=65535`), stripping
/// arbitrary leading zeros so zero-padded ports like `000080` match WHATWG URL
/// parsing without integer overflow.
function _aws_parse_port_num(port: string) -> int? throws never {
    if (port.is_empty() || !port.is_ascii_numeric()) {
        return null;
    }
    own raw = port.to_utf8();
    own start = 0;
    while (start + 1 < raw.length() && raw[start] == 48) {
        start += 1;
    }
    own trimmed = port.slice(start, port.length());
    if (trimmed.length() > 5) {
        return null;
    }
    own val = int.parse(trimmed) catch (_) {
        baml.errors.ParseError => -1,
    };
    if (val >= 0 && val <= 65535) {
        val
    } else {
        null
    }
}

function _aws_is_valid_port(port: string) -> bool throws never {
    port.is_empty() || _aws_parse_port_num(port) != null
}

/// (internal) Returns true iff `region` (already trimmed & lowercased) is a
/// valid single DNS label matching AWS region syntax (`[a-z0-9][a-z0-9-]*[a-z0-9]`,
/// max 63 chars), preventing host/fragment injection when interpolated into
/// `portal.sso.<region>.amazonaws.com`.
function _aws_is_valid_region(region: string) -> bool throws never {
    own raw = region.to_utf8();
    own len = raw.length();
    if (len == 0 || len > 63) {
        return false;
    }
    own first = raw[0];
    own last = raw[len - 1];
    own first_ok = (first >= 97 && first <= 122) || (first >= 48 && first <= 57);
    own last_ok = (last >= 97 && last <= 122) || (last >= 48 && last <= 57);
    if (!first_ok || !last_ok) {
        return false;
    }
    own i = 0;
    while (i < len) {
        own b = raw[i];
        own ok = (b >= 97 && b <= 122) || (b >= 48 && b <= 57) || b == 45;
        if (!ok) {
            return false;
        }
        i += 1;
    }
    true
}

function _aws_is_canonical_ascii_host(host: string) -> bool throws never {
    if (host.is_empty()) {
        return false;
    }
    own raw = host.to_utf8();
    own i = 0;
    while (i < raw.length()) {
        own b = raw[i];
        own ok = (b >= 48 && b <= 57)
            || (b >= 65 && b <= 90)
            || (b >= 97 && b <= 122)
            || b == 45
            || b == 46;
        if (!ok) {
            return false;
        }
        i += 1;
    }
    true
}

function _aws_extract_host_no_userinfo(authority: string, require_canonical_ascii: bool) -> string?
    throws never
{
    if (
        authority.is_empty()
            || authority.includes("@")
            || authority.includes(" ")
            || authority.includes("\t")
            || authority.includes("\r")
            || authority.includes("\n")
    ) {
        return null;
    }
    if (authority.starts_with("[")) {
        own close = match (authority.index_of("]")) {
            borrow idx: int => idx,
            null => {
                return null;
            },
        };
        own host = authority.slice(0, close + 1).to_lower_case();
        if (_aws_expand_ipv6(host) == null) {
            return null;
        }
        own after = authority.slice(close + 1, authority.length());
        if (after.is_empty()) {
            return host;
        }
        if (after.starts_with(":")) {
            own port = after.slice(1, after.length());
            if (_aws_is_valid_port(port)) {
                return host;
            }
        }
        return null;
    }
    if (authority.includes("[") || authority.includes("]")) {
        return null;
    }
    if (borrow colon: int = authority.last_index_of(":")) {
        own host = authority.slice(0, colon);
        own port = authority.slice(colon + 1, authority.length());
        if (
            host.is_empty()
                || host.includes(":")
                || (require_canonical_ascii && !_aws_is_canonical_ascii_host(host))
                || !_aws_is_valid_port(port)
        ) {
            return null;
        }
        return host.to_lower_case();
    }
    if (require_canonical_ascii && !_aws_is_canonical_ascii_host(authority)) {
        return null;
    }
    authority.to_lower_case()
}

function _aws_canonical_ipv6_group(group: string) -> string? throws never {
    if (group.is_empty() || group.length() > 4) {
        return null;
    }
    own chars = group.to_lower_case().chars();
    own i = 0;
    while (i < chars.length()) {
        own ch = chars[i];
        own is_hex = (ch >= "0" && ch <= "9") || (ch >= "a" && ch <= "f");
        if (!is_hex) {
            return null;
        }
        i += 1;
    }
    own start = 0;
    while (start < chars.length() - 1 && chars[start] == "0") {
        start += 1;
    }
    group.to_lower_case().slice(start, group.length())
}

function _aws_expand_ipv6(host: string) -> string[]? throws never {
    if (!host.starts_with("[") || !host.ends_with("]")) {
        return null;
    }
    own inner = host.slice(1, host.length() - 1);
    if (inner.is_empty()) {
        return null;
    }
    own ipv4_groups: string[] = [];
    own hex_body = inner;
    if (inner.includes(".")) {
        own last_colon = match (inner.last_index_of(":")) {
            borrow idx: int => idx,
            null => {
                return null;
            },
        };
        own v4_str = inner.slice(last_colon + 1, inner.length());
        own octets = v4_str.split(".");
        if (octets.length() != 4) {
            return null;
        }
        own o0 = _aws_parse_ipv4_octet(octets[0]);
        own o1 = _aws_parse_ipv4_octet(octets[1]);
        own o2 = _aws_parse_ipv4_octet(octets[2]);
        own o3 = _aws_parse_ipv4_octet(octets[3]);
        match ((o0, o1, o2, o3)) {
            (borrow b0: int, borrow b1: int, borrow b2: int, borrow b3: int) => {
                own g1 = _aws_canonical_ipv6_group(_aws_bytes_from_ints([b0, b1]).to_hex());
                own g2 = _aws_canonical_ipv6_group(_aws_bytes_from_ints([b2, b3]).to_hex());
                match ((g1, g2)) {
                    (borrow h1: string, borrow h2: string) => {
                        ipv4_groups.push(h1);
                        ipv4_groups.push(h2);
                    },
                    _ => {
                        return null;
                    },
                };
            },
            _ => {
                return null;
            },
        };
        if (last_colon > 0 && inner.at(last_colon - 1) == ":") {
            hex_body = inner.slice(0, last_colon + 1);
        } else {
            hex_body = inner.slice(0, last_colon);
        }
    }
    own target_groups = 8 - ipv4_groups.length();
    own groups: string[] = [];
    if (borrow dbl: int = hex_body.index_of("::")) {
        own left_str = hex_body.slice(0, dbl);
        own right_str = hex_body.slice(dbl + 2, hex_body.length());
        if (right_str.includes("::")) {
            return null;
        }
        own left_parts: string[] = if (left_str.is_empty()) {
            []
        } else {
            left_str.split(":")
        };
        own right_parts: string[] = if (right_str.is_empty()) {
            []
        } else {
            right_str.split(":")
        };
        own missing = target_groups - left_parts.length() - right_parts.length();
        if (missing < 1) {
            return null;
        }
        for (borrow p in left_parts) {
            match (_aws_canonical_ipv6_group(p)) {
                borrow g: string => groups.push(g),
                null => {
                    return null;
                },
            };
        }
        own z = 0;
        while (z < missing) {
            groups.push("0");
            z += 1;
        }
        for (borrow p in right_parts) {
            match (_aws_canonical_ipv6_group(p)) {
                borrow g: string => groups.push(g),
                null => {
                    return null;
                },
            };
        }
    } else {
        own parts = hex_body.split(":");
        if (parts.length() != target_groups) {
            return null;
        }
        for (borrow p in parts) {
            match (_aws_canonical_ipv6_group(p)) {
                borrow g: string => groups.push(g),
                null => {
                    return null;
                },
            };
        }
    }
    for (borrow g in ipv4_groups) {
        groups.push(g);
    }
    groups
}

function _aws_ipv6_is_loopback_or_eks(host: string) -> bool throws never {
    own groups = match (own _aws_expand_ipv6(host)) {
        own gs: string[] => gs,
        null => {
            return false;
        },
    };
    own is_loopback = groups[0] == "0"
        && groups[1] == "0"
        && groups[2] == "0"
        && groups[3] == "0"
        && groups[4] == "0"
        && groups[5] == "0"
        && groups[6] == "0"
        && groups[7] == "1";
    own is_eks = groups[0] == "fd00"
        && groups[1] == "ec2"
        && groups[2] == "0"
        && groups[3] == "0"
        && groups[4] == "0"
        && groups[5] == "0"
        && groups[6] == "0"
        && (groups[7] == "23" || groups[7] == "254");
    is_loopback || is_eks
}

function _aws_validate_container_full_uri(full_uri: string) -> void throws baml.errors.AccessError {
    own parts = _aws_parse_url_impl(full_uri, false) catch (_) {
        baml.errors.AccessError => throw baml.errors.AccessError {
            message: "AWS credentials: AWS_CONTAINER_CREDENTIALS_FULL_URI is not a valid URL",
        },
    };
    own host = match (_aws_extract_host_no_userinfo(parts.authority, false)) {
        borrow h: string => h,
        null => throw baml.errors.AccessError {
            message: "AWS credentials: AWS_CONTAINER_CREDENTIALS_FULL_URI has an invalid host",
        },
    };
    if (parts.scheme == "https") {
        return;
    }
    if (parts.scheme != "http") {
        throw baml.errors.AccessError {
            message: `AWS credentials: AWS_CONTAINER_CREDENTIALS_FULL_URI must use https or loopback/link-local http (got scheme '${parts.scheme}')`,
        };
    }
    if (
        host == "localhost"
            || _aws_ipv6_is_loopback_or_eks(host)
            || host == "169.254.170.2"
            || host == "169.254.170.23"
    ) {
        return;
    }
    own octets = host.split(".");
    if (octets.length() == 4) {
        own o0 = _aws_parse_ipv4_octet(octets[0]);
        own o1 = _aws_parse_ipv4_octet(octets[1]);
        own o2 = _aws_parse_ipv4_octet(octets[2]);
        own o3 = _aws_parse_ipv4_octet(octets[3]);
        if (o0 == 127 && o1 != null && o2 != null && o3 != null) {
            return;
        }
    }
    throw baml.errors.AccessError {
        message: "AWS credentials: AWS_CONTAINER_CREDENTIALS_FULL_URI uses plain http with a non-loopback host",
    };
}

function _aws_creds_from_container() -> _AwsCredentials?
    throws baml.errors.Io | baml.errors.AccessError
{
    own url: string? = null;
    if (borrow rel: string = _aws_env("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI")) {
        if (!rel.is_empty()) {
            if (!rel.starts_with("/")) {
                throw baml.errors.AccessError {
                    message: "AWS credentials: AWS_CONTAINER_CREDENTIALS_RELATIVE_URI must start with '/'",
                };
            }
            own built = `http://169.254.170.2${rel}`;
            _aws_validate_container_full_uri(built);
            url = built;
        }
    }
    if (url == null) {
        if (borrow full: string = _aws_env("AWS_CONTAINER_CREDENTIALS_FULL_URI")) {
            if (!full.is_empty()) {
                _aws_validate_container_full_uri(full);
                url = full;
            }
        }
    }
    own resolved_url = match (url) {
        borrow u: string => u,
        null => {
            return null;
        },
    };

    own headers: map<string, string> = {};
    own has_token_file = false;
    if (borrow token_file: string = _aws_env("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE")) {
        if (!token_file.is_empty()) {
            has_token_file = true;
            own token = match (_aws_read_file(token_file)) {
                borrow t: string => t,
                null => throw baml.errors.Io {
                    // Never quote the value: a base64 token may be placed here by mistake.
                    message: `AWS credentials: AWS config IO error: AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE names no readable file (the value, ${token_file.length()} characters, is not shown)`,
                },
            };
            own _ = headers.set("Authorization", token.trim());
        }
    }
    if (!has_token_file) {
        if (borrow token: string = _aws_env("AWS_CONTAINER_AUTHORIZATION_TOKEN")) {
            if (!token.is_empty()) {
                own _ = headers.set("Authorization", token);
            }
        }
    }

    own resp = _aws_http_request("GET", resolved_url, own headers);
    if (!resp.url.is_empty()) {
        if (
            resolved_url.to_lower_case().starts_with("https://")
                && !resp.url.to_lower_case().starts_with("https://")
        ) {
            throw baml.errors.AccessError {
                message: "AWS credentials: container credentials endpoint redirected from https to non-https",
            };
        }
        _aws_validate_container_full_uri(resp.url);
    }
    if (resp.status != 200) {
        throw baml.errors.Io {
            message: `AWS credentials: AWS config IO error: container credentials endpoint returned HTTP ${resp.status}`,
        };
    }
    _aws_parse_refreshable_credentials(resp.body)
}

function _aws_creds_from_imds() -> _AwsCredentials?
    throws baml.errors.Io | baml.errors.AccessError
{
    if (borrow disabled: string = _aws_env("AWS_EC2_METADATA_DISABLED")) {
        if (disabled.to_lower_case() == "true") {
            return null;
        }
    }

    own imds_base = "http://169.254.169.254";
    own token_resp = _aws_http_request("PUT", `${imds_base}/latest/api/token`, {
        "x-aws-ec2-metadata-token-ttl-seconds": "21600",
    });
    own token_headers: map<string, string> = {};
    if (token_resp.status == 200) {
        own _ = token_headers.set("x-aws-ec2-metadata-token", token_resp.body.trim());
    }

    own role_path = `${imds_base}/latest/meta-data/iam/security-credentials/`;
    own role_resp = _aws_http_request("GET", role_path, token_headers.clone());
    if (role_resp.status != 200) {
        throw baml.errors.Io {
            message: `AWS credentials: AWS config IO error: IMDS role lookup returned HTTP ${role_resp.status}`,
        };
    }
    own role = role_resp.body.trim();
    if (role.is_empty()) {
        throw baml.errors.AccessError {
            message: "AWS credentials: no AWS credentials found: IMDS returned no role",
        };
    }

    own creds_resp = _aws_http_request("GET", `${role_path}${role}`, own token_headers);
    if (creds_resp.status != 200) {
        throw baml.errors.Io {
            message: `AWS credentials: AWS config IO error: IMDS credentials returned HTTP ${creds_resp.status}`,
        };
    }
    _aws_parse_refreshable_credentials(creds_resp.body)
}

function _aws_resolve_credentials(
    profile: string?,
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
) -> _AwsCredentials throws baml.errors.Io | baml.errors.AccessError {
    if (own explicit: _AwsCredentials = _aws_credentials_from_options(
        access_key_id,
        secret_access_key,
        session_token,
    )) {
        return explicit;
    }

    own tried: string[] = [];

    if (own env_creds: _AwsCredentials = _aws_creds_from_env()) {
        return env_creds;
    }
    tried.push("environment");

    if (own profile_creds: _AwsCredentials = _aws_creds_from_profile(profile)) {
        return profile_creds;
    }
    tried.push("profile");

    if (own container_creds: _AwsCredentials = _aws_creds_from_container()) {
        return container_creds;
    }
    tried.push("container");

    if (own imds_creds: _AwsCredentials = _aws_creds_from_imds()) {
        return imds_creds;
    }
    tried.push("imds");

    throw baml.errors.AccessError {
        message: `AWS credentials: no AWS credentials found: tried: ${tried.join(", ")}`,
    };
}

/// (internal) SigV4-signs `request` for `service` and returns it with the signature
/// headers applied (`authorization`, `x-amz-date`, and `x-amz-security-token`
/// for session credentials).
///
/// The signature covers the request's method, URL, headers, and body, so this
/// must be the LAST mutation of the request — anything added afterwards
/// invalidates it.
///
/// Credentials come from `access_key_id` + `secret_access_key` (+ optional
/// `session_token`), else, when none of them is set, from the AWS provider
/// chain: environment, shared config/credentials files (static keys,
/// `credential_process`, SSO cache), the container endpoint, then EC2 IMDS. A
/// key pair missing a half, or a session token without one, raises
/// `AccessError`.
function _aws_sign_request(
    request: baml.http.Request,
    service: string,
    region: string?,
    profile: string?,
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
) -> baml.http.Request throws baml.errors.Io | baml.errors.AccessError {
    own creds = _aws_resolve_credentials(profile, access_key_id, secret_access_key, session_token);
    own resolved_region = match (_aws_resolve_region(region, profile)) {
        borrow r: string => r,
        null => throw baml.errors.AccessError {
            message: "AWS region not found: set the client's region option, AWS_REGION, AWS_DEFAULT_REGION, or a region in the active profile.",
        },
    };
    own sig_headers = _aws_sign_headers_at(
        request.method,
        request.url,
        request.headers,
        request.body.to_utf8(),
        creds,
        resolved_region,
        service,
        _aws_now_unix_secs(),
    );
    own updated_headers: map<string, string> = {};
    for (own (k, v) in request.headers.entries()) {
        own lower = k.to_lower_case();
        if (_aws_is_signer_owned_header(lower) || lower == "authorization") {
            continue;
        }
        own _ = updated_headers.set(k, v);
    }
    for (own (k, v) in sig_headers.entries()) {
        own _ = updated_headers.set(k, v);
    }
    baml.http.Request {
        method: request.method,
        url: request.url,
        headers: own updated_headers,
        body: request.body,
        timeout: request.timeout.clone(),
        connect_timeout: request.connect_timeout.clone(),
    }
}

function _aws_resolve_region(region: string?, profile: string?) -> string? throws never {
    if (borrow r: string = region) {
        return r;
    }
    if (borrow r: string = _aws_env("AWS_REGION")) {
        return r;
    }
    if (borrow r: string = _aws_env("AWS_DEFAULT_REGION")) {
        return r;
    }
    own profiles = _aws_load_profiles();
    own name = _aws_active_profile_name(profile);
    _aws_resolve_region_from_profiles(profiles, name)
}
