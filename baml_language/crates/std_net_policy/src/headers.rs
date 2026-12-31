/// A `tchar` of RFC 9110 §5.6.2, what methods and header names are made of.
const fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// The method to send for `method`. Methods are case-sensitive, but the ones
/// `fetch` upper-cases are upper-cased on every target, so `get` is `GET`.
///
/// # Errors
/// When `method` is empty or not a token.
pub fn check_method(method: &str) -> Result<String, String> {
    if method.is_empty() {
        return Err("Invalid HTTP method '': the request has no method set".to_string());
    }
    if !method.bytes().all(is_tchar) {
        return Err(format!(
            "Invalid HTTP method '{method}': invalid HTTP method"
        ));
    }
    let upper = method.to_ascii_uppercase();
    Ok(match upper.as_str() {
        "DELETE" | "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT" => upper,
        _ => method.to_string(),
    })
}

/// Checks a request header. The error starts with `invalid`: `Invalid HTTP` or
/// `invalid WebSocket`.
///
/// # Errors
/// When the name is not a token, or the value has a control character.
pub fn check_header(invalid: &str, name: &str, value: &str) -> Result<(), String> {
    if name.is_empty() || !name.bytes().all(is_tchar) {
        return Err(format!(
            "{invalid} header name '{name}': invalid HTTP header name"
        ));
    }
    if value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
        return Err(format!(
            "{invalid} header value for '{name}': failed to parse header value"
        ));
    }
    Ok(())
}

/// The text of a received header value. Values are UTF-8 in practice and
/// ISO 8859-1 by the letter of RFC 9110 §5.5, so what is not the one is read
/// as the other.
#[must_use]
pub fn header_text(value: &[u8]) -> String {
    std::str::from_utf8(value).map_or_else(
        |_| value.iter().copied().map(char::from).collect(),
        str::to_owned,
    )
}

/// Whether a request header carries credentials, which another origin must not
/// receive: any with a `-` or `_` delimited part `authorization`, `auth`,
/// `token`, `key`, `secret` or `cookie`.
#[must_use]
pub fn is_credential_header(name: &str) -> bool {
    name.split(['-', '_']).any(|part| {
        ["authorization", "auth", "token", "key", "secret", "cookie"]
            .iter()
            .any(|word| part.eq_ignore_ascii_case(word))
    })
}

/// `Basic <base64>` for the username and password of a URL as it spells them,
/// percent-encoded. None without either.
#[must_use]
pub fn basic_auth(username: &str, password: Option<&str>) -> Option<String> {
    if username.is_empty() && password.is_none() {
        return None;
    }
    let decode = |s: &str| String::from_utf8_lossy(&percent_decode(s)).into_owned();
    let credentials = format!(
        "{}:{}",
        decode(username),
        password.map(decode).unwrap_or_default()
    );
    Some(format!("Basic {}", base64(credentials.as_bytes())))
}

fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let hex = |at: usize| {
        let digit = char::from(*bytes.get(at)?).to_digit(16)?;
        u8::try_from(digit).ok()
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(high), Some(low)) = (hex(i + 1), hex(i + 2))
        {
            out.push(high << 4 | low);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn base64(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= chunk.len() {
                char::from(ALPHABET[((bits >> shift) & 0x3f) as usize])
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_fetch_normalizes_are_upper_cased() {
        assert_eq!(check_method("get").as_deref(), Ok("GET"));
        assert_eq!(check_method("Post").as_deref(), Ok("POST"));
        assert_eq!(check_method("patch").as_deref(), Ok("patch"));
        assert_eq!(check_method("CUSTOM").as_deref(), Ok("CUSTOM"));
        assert!(check_method("").is_err());
        assert!(check_method("GE T").is_err());
        assert!(check_method("GÉT").is_err());
    }

    #[test]
    fn header_names_are_tokens_and_values_have_no_controls() {
        assert!(check_header("Invalid HTTP", "X-A", "tab\tand é").is_ok());
        assert!(check_header("Invalid HTTP", "", "v").is_err());
        assert!(check_header("Invalid HTTP", "X A", "v").is_err());
        for bad in ["a\nb", "a\rb", "a\0b", "a\u{7f}b"] {
            assert!(check_header("Invalid HTTP", "X-A", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn received_values_are_utf8_or_latin1() {
        assert_eq!(header_text("café ✓".as_bytes()), "café ✓");
        assert_eq!(header_text(b"caf\xe9"), "café");
    }

    #[test]
    fn credential_headers_are_found_by_whole_words() {
        for name in [
            "Authorization",
            "Proxy-Authorization",
            "cookie",
            "X-Api-Key",
            "x_auth_token",
            "X-Amz-Security-Token",
            "client-secret",
        ] {
            assert!(is_credential_header(name), "{name}");
        }
        for name in ["Accept", "X-Monkey", "Tokenizer", "X-Keep"] {
            assert!(!is_credential_header(name), "{name}");
        }
    }

    #[test]
    fn userinfo_becomes_basic_auth() {
        assert_eq!(basic_auth("", None), None);
        assert_eq!(
            basic_auth("alice", Some("s%3Aecret")).as_deref(),
            Some("Basic YWxpY2U6czplY3JldA==")
        );
        // A `%` that starts no escape stands for itself.
        assert_eq!(basic_auth("%zz", None).as_deref(), Some("Basic JXp6Og=="));
        for (raw, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
        ] {
            assert_eq!(base64(raw.as_bytes()), encoded);
        }
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0xfc]), "//79/A==");
        assert_eq!(percent_decode("a%41%zz%4"), b"aA%zz%4");
    }
}
