//! What a redirect does to a request, and which headers go out.

use super::*;

fn request(method: &str, url: &str, body: &str, headers: &[(&str, &str)]) -> NextRequest {
    NextRequest {
        method: method.to_string(),
        url: Url::parse(url).unwrap(),
        headers: pairs(headers),
        body: Blob::from(body.as_bytes().to_vec()),
    }
}

fn pairs(headers: &[(&str, &str)]) -> Headers {
    headers
        .iter()
        .map(|&(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// The request after a redirect, without the referer it always gains.
fn redirected(
    status: u16,
    mut request: NextRequest,
    target: &str,
    same_proxy: bool,
) -> (String, Vec<u8>, Headers) {
    let target = Url::parse(target).unwrap();
    assert!(request.redirect(status, target, same_proxy).is_ok());
    request.headers.retain(|(name, _)| name != "referer");
    (request.method, request.body.to_vec(), request.headers)
}

const START: &str = "http://a.example/start";
const SAME: &str = "http://a.example/next";
const CROSS: &str = "http://b.example/next";

#[test]
fn proxy_authorization_value_skipped_when_not_via_proxy() {
    let headers = [
        ("Proxy-Authorization", "Basic bad\r\nval"),
        ("X-Custom", "ok"),
    ];
    let next = request("GET", START, "", &headers);
    // Origin-bound requests drop Proxy-Authorization before validating its value.
    let (wire, proxy_auth) = next.wire_headers(false).unwrap();
    assert_eq!(wire, pairs(&[("X-Custom", "ok"), ("accept", "*/*")]));
    assert_eq!(proxy_auth, None);

    // Forward-proxy requests still validate Proxy-Authorization values.
    let Err(HttpRequestError::Io(err)) = next.wire_headers(true) else {
        panic!("forward-proxy request must reject invalid Proxy-Authorization value");
    };
    assert!(err.contains("Proxy-Authorization"));

    // Non-proxy headers are still validated without a proxy.
    let bad = request("GET", START, "", &[("X-Bad", "line1\nline2")]);
    assert!(bad.wire_headers(false).is_err());
}

#[test]
fn proxy_authorization_never_goes_to_the_origin() {
    let next = request("GET", START, "", &[("proxy-authorization", "Basic p")]);
    let (wire, proxy_auth) = next.wire_headers(true).unwrap();
    assert_eq!(wire, pairs(&[("accept", "*/*")]));
    assert_eq!(proxy_auth.as_deref(), Some("Basic p"));
}

#[test]
fn repeated_headers_are_sent_as_one() {
    let headers = [
        ("X-A", "1"),
        ("Cookie", "a=1"),
        ("x-a", "2"),
        ("cookie", "b=2"),
    ];
    let (wire, _) = request("GET", START, "", &headers)
        .wire_headers(false)
        .unwrap();
    let want = [("X-A", "1, 2"), ("Cookie", "a=1; b=2"), ("accept", "*/*")];
    assert_eq!(wire, pairs(&want));
}

#[test]
fn redirect_method_and_header_semantics_rfc9110() {
    // 303 HEAD stays HEAD & drops payload headers; cross-origin keeps Proxy-Authorization iff same proxy.
    let headers = [
        ("Authorization", "Bearer t"),
        ("Proxy-Authorization", "Basic p"),
        ("Content-Type", "text/plain"),
    ];
    let (m, _, h) = redirected(303, request("HEAD", START, "", &headers), SAME, true);
    assert_eq!((m.as_str(), h.len()), ("HEAD", 2));

    let headers = [
        ("Authorization", "Basic a"),
        ("Proxy-Authorization", "Basic p"),
        ("Cookie", "sid=1"),
        ("Host", "a.example"),
        ("Content-Length", "7"),
        ("X-Keep", "yes"),
    ];
    let (m, b, h) = redirected(303, request("PUT", START, "payload", &headers), CROSS, true);
    assert_eq!(m, "GET");
    assert!(b.is_empty());
    let kept = [("Proxy-Authorization", "Basic p"), ("X-Keep", "yes")];
    assert_eq!(h, pairs(&kept));

    // Proxy change strips Proxy-Authorization even on same-origin redirect.
    let headers = [("Proxy-Authorization", "Basic p"), ("X-Keep", "yes")];
    let (_, _, h) = redirected(302, request("GET", START, "", &headers), SAME, false);
    assert_eq!(h, pairs(&[("X-Keep", "yes")]));

    // 301/302: POST->GET (drops body), PUT preserved; 307/308: POST + body preserved.
    for status in [301, 302] {
        let json = [("content-type", "application/json")];
        let (m, b, h) = redirected(status, request("POST", START, "x", &json), SAME, true);
        assert!(m == "GET" && b.is_empty() && h.is_empty());
        let (m, b, _) = redirected(status, request("PUT", START, "x", &[]), SAME, true);
        assert_eq!((m.as_str(), &b[..]), ("PUT", &b"x"[..]));
    }
    for status in [307, 308] {
        let (m, b, _) = redirected(status, request("POST", START, "k", &[]), SAME, true);
        assert_eq!((m.as_str(), &b[..]), ("POST", &b"k"[..]));
    }
}

/// Every header either copy of the redirect code used to strip.
#[test]
fn credentials_stay_with_the_origin_they_were_given_for() {
    let secret = [
        "Authorization",
        "Cookie",
        "Host",
        "X-Api-Key",
        "api-key",
        "x-goog-api-key",
        "X-Auth-Token",
        "x-amz-security-token",
        "X-Client-Secret",
    ];
    let headers: Vec<(&str, &str)> = secret.iter().map(|&name| (name, "s")).collect();
    let (_, _, h) = redirected(307, request("GET", START, "", &headers), CROSS, true);
    assert_eq!(h, []);
    let (_, _, h) = redirected(307, request("GET", START, "", &headers), SAME, true);
    assert_eq!(h, pairs(&headers));
}

/// Credentials in the URL go wherever an `Authorization` header would.
#[test]
fn url_credentials_follow_redirects_within_the_origin() {
    let start = "http://u:p@a.example/start";
    let (_, _, h) = redirected(302, request("GET", start, "", &[]), SAME, true);
    assert_eq!(h, pairs(&[("authorization", "Basic dTpw")]));
    let (_, _, h) = redirected(302, request("GET", start, "", &[]), CROSS, true);
    assert_eq!(h, []);
}

/// The VM's client sends the whole URL across origins, so the BAML suites,
/// which run on both, only cover a redirect within one.
#[test]
fn referer_hides_the_path_from_other_origins() {
    let referer = |from: &str, to: &str| {
        let mut next = request("GET", from, "", &[("Referer", "https://caller.test/")]);
        next.redirect(302, Url::parse(to).unwrap(), true).ok()?;
        assert_eq!(next.headers.len(), 1);
        next.headers.pop().map(|(_, value)| value)
    };
    // The redirect itself is refused.
    assert_eq!(referer("https://a.test/x", "http://a.test/"), None);
    assert_eq!(
        referer("https://a.test/x?token=1", "https://b.test/").as_deref(),
        Some("https://a.test/")
    );
    assert_eq!(
        referer("https://a.test/x?q=1#f", "https://a.test/y").as_deref(),
        Some("https://a.test/x?q=1")
    );
}

#[test]
fn redirect_policy_allows_same_origin_unspecified_local_listeners() {
    let allowed = |from: &str, to: &str| {
        let target = Url::parse(from).unwrap().join(to).unwrap();
        request("GET", from, "", &[])
            .redirect(302, target, true)
            .is_ok()
    };
    for base in [
        "http://0.0.0.0:8000/start",
        "http://[::]:8000/start",
        "http://[::ffff:0.0.0.0]:8000/start",
    ] {
        assert!(allowed(base, "/final"), "same-origin redirect from {base}");
        assert!(
            allowed(base, "http://127.0.0.1:8000/final"),
            "redirect from {base} to loopback"
        );
        assert!(
            !allowed(base, "http://example.com/final"),
            "redirect from {base} to an external HTTP host"
        );
    }
    let metadata = "http://169.254.169.254/latest";
    assert!(allowed(metadata, "/meta-data"));
    assert!(!allowed(metadata, "http://example.com/"));
}
