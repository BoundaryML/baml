//! Shared HTTP/WebSocket proxy resolution (`hyper-util`), URL Basic auth, and HTTP/1.1 `CONNECT`.

use std::{future::poll_fn, pin::Pin, task::Poll};

use base64::Engine as _;
use hyper::rt::{Read as HyperRead, ReadBuf, Write as HyperWrite};
pub use hyper_util::client::proxy::matcher::Intercept;

const MAX_CONNECT_RESPONSE_BYTES: usize = 16 * 1024;

fn has_wildcard_no_proxy(raw: &str) -> bool {
    raw.split(',').any(|p| p.trim() == "*")
}

/// Wrapper around `hyper-util`'s proxy `Matcher` that also honors `NO_PROXY=*` for IP literals.
#[derive(Debug)]
pub struct ProxyMatcher {
    inner: hyper_util::client::proxy::matcher::Matcher,
    bypass_all: bool,
}

impl ProxyMatcher {
    #[must_use]
    pub fn from_env() -> Self {
        let bypass_all = std::env::var_os("REQUEST_METHOD").is_none()
            && std::env::var("NO_PROXY")
                .or_else(|_| std::env::var("no_proxy"))
                .is_ok_and(|v| has_wildcard_no_proxy(&v));
        Self {
            inner: hyper_util::client::proxy::matcher::Matcher::from_env(),
            bypass_all,
        }
    }

    #[must_use]
    pub fn builder() -> ProxyMatcherBuilder {
        ProxyMatcherBuilder {
            inner: hyper_util::client::proxy::matcher::Matcher::builder(),
            bypass_all: false,
        }
    }

    #[must_use]
    pub fn intercept(&self, dst: &http::Uri) -> Option<Intercept> {
        if self.bypass_all {
            return None;
        }
        self.inner.intercept(dst)
    }
}

/// Builder for [`ProxyMatcher`].
pub struct ProxyMatcherBuilder {
    inner: hyper_util::client::proxy::matcher::Builder,
    bypass_all: bool,
}

impl ProxyMatcherBuilder {
    #[must_use]
    pub fn all(mut self, val: impl AsRef<str>) -> Self {
        self.inner = self.inner.all(val.as_ref().to_string());
        self
    }

    #[must_use]
    pub fn http(mut self, val: impl AsRef<str>) -> Self {
        self.inner = self.inner.http(val.as_ref().to_string());
        self
    }

    #[must_use]
    pub fn https(mut self, val: impl AsRef<str>) -> Self {
        self.inner = self.inner.https(val.as_ref().to_string());
        self
    }

    #[must_use]
    pub fn no(mut self, val: impl AsRef<str>) -> Self {
        let s = val.as_ref();
        self.bypass_all = has_wildcard_no_proxy(s);
        self.inner = self.inner.no(s.to_string());
        self
    }

    #[must_use]
    pub fn build(self) -> ProxyMatcher {
        ProxyMatcher {
            inner: self.inner.build(),
            bypass_all: self.bypass_all,
        }
    }
}

/// Resolved HTTP/HTTPS proxy target returned by [`resolve_proxy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyTarget {
    pub host: String,
    pub connect_addr: String,
    pub use_tls: bool,
    pub basic_auth: Option<String>,
}

/// Formats `host` and `port` as `host:port`, bracketing bare IPv6 literals.
#[must_use]
pub fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Returns `parsed` serialized with URL userinfo and `#fragment` stripped.
#[must_use]
pub fn sanitize_url(parsed: &url::Url) -> String {
    let mut clean = parsed.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_fragment(None);
    clean.into()
}

/// Synthesizes `Basic <base64>` from percent-decoded URL userinfo, or `None` if absent.
#[must_use]
pub fn basic_auth_from_url(parsed: &url::Url) -> Option<String> {
    let (raw_user, raw_pass) = (parsed.username(), parsed.password());
    if raw_user.is_empty() && raw_pass.is_none() {
        return None;
    }
    let user = percent_encoding::percent_decode_str(raw_user).decode_utf8_lossy();
    let pass = raw_pass
        .map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy())
        .unwrap_or_default();
    let mut creds = Vec::with_capacity(user.len() + 1 + pass.len());
    creds.extend_from_slice(user.as_bytes());
    creds.push(b':');
    creds.extend_from_slice(pass.as_bytes());
    Some(format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(&creds)
    ))
}

/// Resolves an HTTP/HTTPS proxy for `parsed` (`ws`→`http`, `wss`→`https`).
///
/// # Errors
/// Returns an error (without proxy URLs or credentials) on unsupported proxy scheme or missing host.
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
    let authority = parsed
        .port()
        .map_or_else(|| host.to_string(), |p| format_host_port(host, p));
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
    let (use_tls, default_port) = match proxy_uri.scheme_str() {
        Some("http") => (false, 80),
        Some("https") => (true, 443),
        Some(other) => {
            return Err(format!(
                "unsupported proxy scheme '{other}' (only 'http' and 'https' are supported)"
            ));
        }
        None => return Err("proxy configuration is missing a scheme".to_string()),
    };
    let authority = proxy_uri
        .authority()
        .ok_or_else(|| "proxy configuration is missing a host".to_string())?;
    let proxy_host = authority.host();
    if proxy_host.is_empty() {
        return Err("proxy configuration is missing a host".to_string());
    }
    let host_port = authority
        .as_str()
        .rsplit_once('@')
        .map_or(authority.as_str(), |(_, hp)| hp);
    let has_explicit_port = host_port
        .strip_prefix('[')
        .and_then(|s| s.split_once(']').map(|(_, rest)| rest))
        .unwrap_or(host_port)
        .contains(':');
    let proxy_port = match (has_explicit_port, proxy_uri.port_u16()) {
        (true, Some(port)) => port,
        (true, None) => return Err("proxy configuration has an invalid port".to_string()),
        (false, _) => default_port,
    };
    let basic_auth = intercept
        .basic_auth()
        .and_then(|hv| hv.to_str().ok())
        .map(str::to_owned);

    Ok(Some(ProxyTarget {
        host: proxy_host.to_string(),
        connect_addr: format_host_port(proxy_host, proxy_port),
        use_tls,
        basic_auth,
    }))
}

/// Performs an HTTP/1.1 `CONNECT` tunnel handshake over `io`, skipping `1xx` interim responses
/// (RFC 9110 §15.2) within a cumulative size cap without reading past the final `\r\n\r\n`.
///
/// # Errors
/// Returns an error on CRLF injection, I/O failure, premature EOF, oversized/malformed headers,
/// or a non-2xx final status.
pub async fn establish_http_proxy_tunnel<S: HyperRead + HyperWrite + Unpin>(
    io: &mut S,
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

    let mut rem = req.as_bytes();
    while !rem.is_empty() {
        let n = poll_fn(|cx| Pin::new(&mut *io).poll_write(cx, rem))
            .await
            .map_err(|e| format!("failed to send proxy CONNECT for '{target_authority}': {e}"))?;
        if n == 0 {
            return Err(format!(
                "proxy closed connection while sending CONNECT for '{target_authority}'"
            ));
        }
        rem = &rem[n..];
    }
    poll_fn(|cx| Pin::new(&mut *io).poll_flush(cx))
        .await
        .map_err(|e| format!("failed to flush proxy CONNECT for '{target_authority}': {e}"))?;

    let mut total_bytes = 0usize;
    let mut resp = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        resp.clear();
        loop {
            let n = poll_fn(|cx| {
                let mut rbuf = ReadBuf::new(&mut byte[..]);
                match Pin::new(&mut *io).poll_read(cx, rbuf.unfilled()) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(Ok(())) => Poll::Ready(Ok(rbuf.filled().len())),
                    Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                }
            })
            .await
            .map_err(|e| format!("failed to read proxy CONNECT response: {e}"))?;
            if n == 0 {
                return Err(format!(
                    "proxy closed connection before completing CONNECT for '{target_authority}'"
                ));
            }
            resp.push(byte[0]);
            total_bytes += 1;
            if resp.ends_with(b"\r\n\r\n") {
                break;
            }
            if total_bytes >= MAX_CONNECT_RESPONSE_BYTES {
                return Err(format!(
                    "proxy CONNECT response exceeded {MAX_CONNECT_RESPONSE_BYTES} bytes"
                ));
            }
        }

        let end = resp
            .windows(2)
            .position(|w| w == b"\r\n")
            .unwrap_or(resp.len());
        let status_line = String::from_utf8_lossy(&resp[..end]);
        let code = parse_http_status_code(&status_line).ok_or_else(|| {
            format!("malformed proxy CONNECT response status line: '{status_line}'")
        })?;
        if (100..=199).contains(&code) {
            if total_bytes >= MAX_CONNECT_RESPONSE_BYTES {
                return Err(format!(
                    "proxy CONNECT response exceeded {MAX_CONNECT_RESPONSE_BYTES} bytes"
                ));
            }
            continue;
        }
        if !(200..=299).contains(&code) {
            return Err(format!(
                "proxy CONNECT to '{target_authority}' failed: {status_line}"
            ));
        }
        return Ok(());
    }
}

fn parse_http_status_code(status_line: &str) -> Option<u16> {
    let rest = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))?;
    let code_str = rest.split_whitespace().next()?;
    (code_str.len() == 3)
        .then(|| code_str.parse::<u16>().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        io,
        pin::pin,
        task::{Context, Waker},
    };

    use hyper::rt::ReadBufCursor;

    use super::*;

    struct MockIo(VecDeque<u8>);

    impl HyperRead for MockIo {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            mut buf: ReadBufCursor<'_>,
        ) -> Poll<io::Result<()>> {
            let q = &mut self.get_mut().0;
            while buf.remaining() > 0
                && let Some(b) = q.pop_front()
            {
                buf.put_slice(&[b]);
            }
            Poll::Ready(Ok(()))
        }
    }

    impl HyperWrite for MockIo {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn resolve_proxy_and_helpers() {
        let m = ProxyMatcher::builder()
            .http("http://puser:p%3Apass@proxy.local:8080")
            .https("https://proxy.secure")
            .no("localhost, .internal.test, ::1, 127.0.0.0/8, fd00::/8")
            .build();
        let res =
            |u: &str, matcher: &ProxyMatcher| resolve_proxy(&url::Url::parse(u).unwrap(), matcher);

        for u in ["http://example.com/a", "ws://example.com/ws"] {
            let p = res(u, &m).unwrap().unwrap();
            assert_eq!(
                (p.connect_addr.as_str(), p.use_tls),
                ("proxy.local:8080", false)
            );
            assert_eq!(p.basic_auth.as_deref(), Some("Basic cHVzZXI6cDpwYXNz"));
        }
        for u in ["https://example.com/a", "wss://example.com/ws"] {
            let p = res(u, &m).unwrap().unwrap();
            assert_eq!(
                (p.host.as_str(), p.connect_addr.as_str(), p.use_tls),
                ("proxy.secure", "proxy.secure:443", true)
            );
        }
        for u in [
            "http://localhost:9000/",
            "https://api.internal.test/",
            "https://[::1]:8443/",
            "wss://[::1]:9443/ws",
            "http://127.0.0.42:8080/",
            "https://[fd12::1]:443/",
        ] {
            assert!(res(u, &m).unwrap().is_none(), "expected {u} bypassed");
        }
        assert!(res("https://notinternal.test/", &m).unwrap().is_some());

        // ALL_PROXY fallback + NO_PROXY=* bypasses DNS, IPv4, and IPv6 literals.
        let all = ProxyMatcher::builder().all("http://all.proxy:3128").build();
        assert_eq!(
            res("https://example.com/", &all)
                .unwrap()
                .unwrap()
                .connect_addr,
            "all.proxy:3128"
        );
        let wild = ProxyMatcher::builder()
            .all("http://all.proxy:3128")
            .no("*")
            .build();
        for u in [
            "http://example.com/",
            "http://127.0.0.1:8080/",
            "https://[::1]:8443/",
        ] {
            assert!(
                res(u, &wild).unwrap().is_none(),
                "NO_PROXY=* must bypass {u}"
            );
        }
        // Non-wildcard NO_PROXY (including `~`) must not bypass unrelated IP literals.
        let tilde = ProxyMatcher::builder()
            .all("http://all.proxy:3128")
            .no("~")
            .build();
        for u in ["http://127.0.0.1:8080/", "https://[::1]:8443/"] {
            assert!(
                res(u, &tilde).unwrap().is_some(),
                "NO_PROXY=~ must not bypass {u}"
            );
        }

        // Unsupported proxy scheme and invalid explicit port errors omit credentials.
        let socks = ProxyMatcher::builder()
            .http("socks5://suser:spass@socks.local:1080")
            .build();
        let err = res("http://example.com/", &socks).unwrap_err();
        assert!(!err.contains("suser") && !err.contains("spass"));

        let bad_port = ProxyMatcher::builder()
            .http("http://suser:spass@proxy.local:65536")
            .build();
        let err = res("http://example.com/", &bad_port).unwrap_err();
        assert!(!err.contains("suser") && !err.contains("spass"));

        // Basic auth synthesis and URL sanitization.
        let u = url::Url::parse("http://alice:s%3Aecret@example.com:8080/p?q=1#frag").unwrap();
        assert_eq!(
            basic_auth_from_url(&u).as_deref(),
            Some("Basic YWxpY2U6czplY3JldA==")
        );
        assert_eq!(sanitize_url(&u), "http://example.com:8080/p?q=1");
        assert_eq!(
            basic_auth_from_url(&url::Url::parse("https://example.com/").unwrap()),
            None
        );

        #[cfg(feature = "tls")]
        assert_eq!(
            crate::tls::server_name_from_host("[::1]").unwrap(),
            rustls_pki_types::ServerName::IpAddress(
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST).into()
            ),
        );
    }

    #[test]
    fn connect_tunnel_skips_1xx_preserves_tunnel_bytes_and_rejects_407() {
        let poll_now = |io: &mut MockIo| {
            let mut fut = pin!(establish_http_proxy_tunnel(
                io,
                "example.com:443",
                Some("Basic dTpwbw==")
            ));
            match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(r) => r,
                Poll::Pending => panic!("mock future pending"),
            }
        };

        let mut ok_io = MockIo(
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 Connection Established\r\n\r\nTLS"
                .iter()
                .copied()
                .collect(),
        );
        poll_now(&mut ok_io).unwrap();
        assert_eq!(ok_io.0.into_iter().collect::<Vec<_>>(), b"TLS");

        let mut err_io = MockIo(
            b"HTTP/1.1 407 Proxy Auth Required\r\n\r\n"
                .iter()
                .copied()
                .collect(),
        );
        assert!(poll_now(&mut err_io).is_err());
    }
}
