#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::http::_ResponseBody {
        type Marker = crate::bindings::http::_ResponseBody::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_SseState {
        type Marker = crate::bindings::http::_SseState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_ServerState {
        type Marker = crate::bindings::http::_ServerState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_TlsKeys {
        type Marker = crate::bindings::http::_TlsKeys::Instance;
    }
}

// The exported natives use hyper on native targets and the host's fetch on
// wasm. Native test builds compile both backends and test the host-fetch
// backend against an in-process host, without changing what a native build
// exports.
#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
use std::str::FromStr as _;
use std::time::Duration;

#[cfg(not(target_family = "wasm"))]
use ::http::{HeaderName, HeaderValue, Method};
use baml_native_rt::BigInt;
#[cfg(not(target_family = "wasm"))]
pub use native::{Natives, http};

use crate::bindings::time::Duration as BamlDuration;

/// Converts signed little-endian two's-complement nanosecond bytes into an
/// optional timeout duration. Non-positive values mean "no timeout" (`None`).
pub(crate) fn optional_timeout_from_le_bytes(bytes: &[u8]) -> Option<Duration> {
    let &last = bytes.last()?;
    if (last & 0x80) != 0 {
        return None;
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Some(Duration::from_nanos(u64::MAX));
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    let val = u64::from_le_bytes(buf);
    (val > 0).then(|| Duration::from_nanos(val))
}

pub(crate) fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

/// Lower-cases header names and joins repeated headers with `", "`.
pub(crate) fn collect_response_headers<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<(String, String)> {
    let mut grouped: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        let key = name.to_lowercase();
        let val = value.to_string();
        if let Some(existing) = grouped.iter_mut().find(|(k, _)| k == &key) {
            existing.1.push_str(", ");
            existing.1.push_str(&val);
        } else {
            grouped.push((key, val));
        }
    }
    grouped
}

/// Validates and parses an HTTP method for `baml.http.{op}`.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn parse_http_method(method: &str, op: &str) -> Result<Method, String> {
    if method.is_empty() {
        return Err(format!("baml.http.{op}: Request.method cannot be empty"));
    }
    Method::from_str(method).map_err(|_| format!("baml.http.{op}: invalid HTTP method `{method}`"))
}

/// Parses an HTTP URL and validates that its scheme is `http` or `https`.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn validate_http_url(url_str: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(url_str)
        .map_err(|e| format!("Failed to build HTTP request for '{url_str}': {e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => Err(format!(
            "HTTP request to '{parsed}' failed: unsupported URL scheme '{other}'"
        )),
    }
}

/// Policy for proxy-only headers (`Proxy-Authorization`) during validation.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProxyHeaderPolicy {
    /// Drop `Proxy-Authorization` before validating its value (origin-bound requests).
    Strip,
    /// Validate and preserve `Proxy-Authorization` (forward-proxy requests).
    Preserve,
}

/// Validates HTTP header names and values, applying `proxy_policy` to
/// `Proxy-Authorization` before parsing its value.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn validate_http_headers(
    headers: &[(String, String)],
    proxy_policy: ProxyHeaderPolicy,
) -> Result<Vec<(HeaderName, HeaderValue)>, String> {
    let mut out = Vec::with_capacity(headers.len());
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| format!("Invalid HTTP header name '{k}': {e}"))?;
        if name == ::http::header::PROXY_AUTHORIZATION && proxy_policy == ProxyHeaderPolicy::Strip {
            continue;
        }
        let val = HeaderValue::from_str(v)
            .map_err(|e| format!("Invalid HTTP header value for '{k}': {e}"))?;
        out.push((name, val));
    }
    Ok(out)
}
