//! Shared HTTP/WebSocket proxy resolution (`hyper-util` matcher), URL Basic auth,
//! and HTTP/1.1 `CONNECT` tunneling over [`AsyncTcpStream`].

use base64::Engine as _;
pub use hyper_util::client::proxy::matcher::{Intercept, Matcher as ProxyMatcher};

use crate::AsyncTcpStream;

const MAX_CONNECT_RESPONSE_BYTES: usize = 16 * 1024;

/// Resolved HTTP proxy target returned by [`resolve_proxy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyTarget {
    /// Socket address (`host:port` or `[ipv6]:port`) of the proxy server.
    pub connect_addr: String,
    /// Optional `Basic <base64>` `Proxy-Authorization` value parsed from the proxy URL.
    pub basic_auth: Option<String>,
}

/// Formats `host` and `port` as an authority/socket-address string, bracketing
/// bare IPv6 literals when not already bracketed.
#[must_use]
pub fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Returns `parsed` serialized with any URL userinfo (`user:pass@`) and
/// `#fragment` stripped, suitable for HTTP/2 `:authority`, HTTP proxy
/// absolute-URI request targets, and WebSocket upgrade URIs.
#[must_use]
pub fn sanitize_url(parsed: &url::Url) -> String {
    let mut clean = parsed.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_fragment(None);
    clean.into()
}

/// Synthesizes an `Authorization: Basic <base64>` header value from percent-decoded
/// URL userinfo (`user:pass@host`), returning `None` when no userinfo is present.
#[must_use]
pub fn basic_auth_from_url(parsed: &url::Url) -> Option<String> {
    let raw_user = parsed.username();
    let raw_pass = parsed.password();
    if raw_user.is_empty() && raw_pass.is_none() {
        return None;
    }
    let user = percent_encoding::percent_decode_str(raw_user).decode_utf8_lossy();
    let pass = raw_pass
        .map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy())
        .unwrap_or_default();
    let mut credentials = Vec::with_capacity(user.len() + 1 + pass.len());
    credentials.extend_from_slice(user.as_bytes());
    credentials.push(b':');
    credentials.extend_from_slice(pass.as_bytes());
    Some(format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(&credentials)
    ))
}

/// Resolves an HTTP proxy for `parsed` using `matcher` (`HTTP_PROXY`/`HTTPS_PROXY`/
/// `ALL_PROXY`/`NO_PROXY` via `hyper-util`).
///
/// Normalizes `ws://` → `http://` and `wss://` → `https://` before querying
/// `matcher.intercept(&uri)` so WebSocket URLs follow standard proxy env vars.
///
/// # Errors
/// Returns an error if the matched proxy uses an unsupported scheme (anything
/// other than `http`) or is missing a host.
pub fn resolve_proxy(
    parsed: &url::Url,
    matcher: &ProxyMatcher,
) -> Result<Option<ProxyTarget>, String> {
    let scheme = match parsed.scheme() {
        "http" | "ws" => "http",
        "https" | "wss" => "https",
        _ => return Ok(None),
    };
    let Some(host) = parsed.host_str() else {
        return Ok(None);
    };
    let authority = match parsed.port() {
        Some(port) => format_host_port(host, port),
        None => host.to_string(),
    };
    let Ok(lookup_uri) = http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query("/")
        .build()
    else {
        return Ok(None);
    };

    let Some(intercept) = matcher.intercept(&lookup_uri) else {
        return Ok(None);
    };

    let proxy_uri = intercept.uri();
    match proxy_uri.scheme_str() {
        Some("http") => {}
        Some(other) => {
            return Err(format!(
                "unsupported proxy scheme '{other}' in proxy URI '{proxy_uri}' (only 'http' is supported)"
            ));
        }
        None => return Err(format!("proxy URI '{proxy_uri}' is missing a scheme")),
    }
    let proxy_host = proxy_uri
        .host()
        .ok_or_else(|| format!("proxy URI '{proxy_uri}' is missing a host"))?;
    let proxy_port = proxy_uri.port_u16().unwrap_or(80);
    let basic_auth = intercept
        .basic_auth()
        .and_then(|hv| hv.to_str().ok())
        .map(str::to_owned);

    Ok(Some(ProxyTarget {
        connect_addr: format_host_port(proxy_host, proxy_port),
        basic_auth,
    }))
}

/// Performs an HTTP/1.1 `CONNECT` tunnel handshake over `tcp` without reading
/// past the terminating `\r\n\r\n` of the proxy response headers.
///
/// # Errors
/// Returns an error on header-injection attempts, socket I/O failure, premature
/// EOF, oversized/malformed response headers, or non-2xx proxy status.
pub async fn establish_http_proxy_tunnel(
    tcp: &AsyncTcpStream,
    target_authority: &str,
    proxy_auth: Option<&str>,
) -> Result<(), String> {
    if target_authority.contains(['\r', '\n']) {
        return Err(format!("invalid proxy CONNECT target '{target_authority}'"));
    }
    let mut req = format!("CONNECT {target_authority} HTTP/1.1\r\nHost: {target_authority}\r\n");
    if let Some(auth) = proxy_auth {
        if auth.contains(['\r', '\n']) {
            return Err("invalid Proxy-Authorization header value".to_string());
        }
        req.push_str("Proxy-Authorization: ");
        req.push_str(auth);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");

    tcp.write_all(req.as_bytes())
        .await
        .map_err(|e| format!("failed to send proxy CONNECT for '{target_authority}': {e}"))?;

    let mut resp = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        let n = tcp
            .read(&mut byte)
            .await
            .map_err(|e| format!("failed to read proxy CONNECT response: {e}"))?;
        if n == 0 {
            return Err(format!(
                "proxy closed connection before completing CONNECT for '{target_authority}'"
            ));
        }
        resp.push(byte[0]);
        if resp.ends_with(b"\r\n\r\n") {
            break;
        }
        if resp.len() >= MAX_CONNECT_RESPONSE_BYTES {
            return Err(format!(
                "proxy CONNECT response exceeded {MAX_CONNECT_RESPONSE_BYTES} bytes"
            ));
        }
    }

    let status_line_end = resp
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(resp.len());
    let status_line = String::from_utf8_lossy(&resp[..status_line_end]);
    let status_code = parse_http_status_code(&status_line)
        .ok_or_else(|| format!("malformed proxy CONNECT response status line: '{status_line}'"))?;
    if !(200..=299).contains(&status_code) {
        return Err(format!(
            "proxy CONNECT to '{target_authority}' failed: {status_line}"
        ));
    }
    Ok(())
}

fn parse_http_status_code(status_line: &str) -> Option<u16> {
    let rest = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))?;
    let code_str = rest.split_whitespace().next()?;
    if code_str.len() != 3 {
        return None;
    }
    code_str.parse::<u16>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_proxy_handles_http_https_ws_wss_and_no_proxy_cidr_ipv6() {
        let matcher = ProxyMatcher::builder()
            .http("http://puser:p%3Apass@proxy.local:8080")
            .https("proxy.secure:3128")
            .no("localhost, .internal.test, ::1, 127.0.0.0/8, fd00::/8")
            .build();

        let http_p = resolve_proxy(&url::Url::parse("http://example.com/a").unwrap(), &matcher)
            .unwrap()
            .unwrap();
        assert_eq!(http_p.connect_addr, "proxy.local:8080");
        assert_eq!(http_p.basic_auth.as_deref(), Some("Basic cHVzZXI6cDpwYXNz"));

        let ws_p = resolve_proxy(&url::Url::parse("ws://example.com/ws").unwrap(), &matcher)
            .unwrap()
            .unwrap();
        assert_eq!(ws_p.connect_addr, "proxy.local:8080");
        assert_eq!(ws_p.basic_auth.as_deref(), Some("Basic cHVzZXI6cDpwYXNz"));

        let https_p = resolve_proxy(&url::Url::parse("https://example.com/a").unwrap(), &matcher)
            .unwrap()
            .unwrap();
        assert_eq!(https_p.connect_addr, "proxy.secure:3128");
        assert_eq!(https_p.basic_auth, None);

        let wss_p = resolve_proxy(&url::Url::parse("wss://example.com/ws").unwrap(), &matcher)
            .unwrap()
            .unwrap();
        assert_eq!(wss_p.connect_addr, "proxy.secure:3128");

        // NO_PROXY bypasses exact host, subdomain suffix, IPv6 literal, and IPv4/IPv6 CIDR.
        for bypassed in [
            "http://localhost:9000/",
            "https://api.internal.test/",
            "https://[::1]:8443/",
            "wss://[::1]:9443/ws",
            "http://127.0.0.42:8080/",
            "https://[fd12::1]:443/",
        ] {
            assert!(
                resolve_proxy(&url::Url::parse(bypassed).unwrap(), &matcher)
                    .unwrap()
                    .is_none(),
                "expected {bypassed} to bypass proxy"
            );
        }
        assert!(
            resolve_proxy(
                &url::Url::parse("https://notinternal.test/").unwrap(),
                &matcher
            )
            .unwrap()
            .is_some()
        );
    }

    #[test]
    fn basic_auth_and_sanitize_url() {
        let u = url::Url::parse("http://alice:s%3Aecret@example.com:8080/p?q=1#frag").unwrap();
        assert_eq!(
            basic_auth_from_url(&u).as_deref(),
            Some("Basic YWxpY2U6czplY3JldA==")
        );
        assert_eq!(sanitize_url(&u), "http://example.com:8080/p?q=1");

        let no_auth = url::Url::parse("https://example.com/").unwrap();
        assert_eq!(basic_auth_from_url(&no_auth), None);
    }

    #[cfg(feature = "tls")]
    #[test]
    fn tls_server_name_strips_ipv6_brackets() {
        let parsed = url::Url::parse("https://[::1]:8443/v1").unwrap();
        let sn = crate::tls::server_name_from_host(parsed.host_str().unwrap()).unwrap();
        assert_eq!(
            sn,
            rustls_pki_types::ServerName::IpAddress(
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST).into()
            )
        );
    }
}
