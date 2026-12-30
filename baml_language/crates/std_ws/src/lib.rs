#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::ws::WebSocket {
        type Marker = crate::bindings::ws::WebSocket::Instance;
    }
}

// The exported natives use tungstenite on native targets (and delegate to
// `web` when `SysopPolicy::HostDelegated` is active) and the host's
// `WebSocket` on wasm.
#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(not(target_family = "wasm"))]
pub use os::{Natives, ws};

#[cfg_attr(not(target_family = "wasm"), allow(unreachable_pub, dead_code))]
mod web;
use std::time::Duration;

use baml_native_rt::BigInt;
use http::{
    HeaderName, HeaderValue,
    header::{AUTHORIZATION, PROXY_AUTHORIZATION},
};
#[cfg(target_family = "wasm")]
pub use web::{Natives, ws};

use crate::bindings::{time::Duration as BamlDuration, ws::CloseEvent};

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

pub(crate) fn close_event(code: u16, reason: String) -> CloseEvent::Owned {
    CloseEvent::Owned {
        code: i64::from(code),
        reason,
    }
}

/// Strips username/password/fragment from a parsed URL so diagnostic messages
/// never expose credentials.
pub(crate) fn redact_ws_url(parsed: &url::Url) -> String {
    let mut clean = parsed.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_fragment(None);
    clean.into()
}

/// Validates a WebSocket URL (`ws://` or `wss://` with a non-empty host),
/// returning `(parsed, use_tls, host)`.
pub(crate) fn validate_ws_url(url_str: &str) -> Result<(url::Url, bool, String), String> {
    let parsed = url::Url::parse(url_str).map_err(|e| format!("invalid WebSocket URL: {e}"))?;
    let use_tls = match parsed.scheme() {
        "ws" => false,
        "wss" => true,
        other => {
            let safe = redact_ws_url(&parsed);
            return Err(format!(
                "invalid WebSocket URL '{safe}': unsupported scheme '{other}'"
            ));
        }
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| {
            let safe = redact_ws_url(&parsed);
            format!("invalid WebSocket URL '{safe}': missing host")
        })?
        .to_string();
    Ok((parsed, use_tls, host))
}

/// `Basic <base64>` from percent-decoded URL userinfo, or `None` when absent.
pub(crate) fn basic_auth_from_url(parsed: &url::Url) -> Option<String> {
    let (raw_user, raw_pass) = (parsed.username(), parsed.password());
    if raw_user.is_empty() && raw_pass.is_none() {
        return None;
    }
    let mut creds = percent_decode(raw_user);
    creds.push(b':');
    creds.extend(raw_pass.map(percent_decode).unwrap_or_default());
    let creds = String::from_utf8_lossy(&creds).into_owned();
    Some(format!("Basic {}", base64_encode(creds.as_bytes())))
}

pub(crate) fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(&h), Some(&l)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex(h), hex(l))
        {
            out.push(u8::try_from(h * 16 + l).unwrap_or(0));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> shift) & 0x3F) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Validated WebSocket handshake headers split into origin headers and optional
/// caller-supplied `Proxy-Authorization`.
pub(crate) struct ValidatedWsHeaders {
    pub(crate) headers: Vec<(HeaderName, HeaderValue)>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(crate) proxy_auth: Option<String>,
}

/// Validates and normalizes WebSocket request headers, applying URL userinfo as
/// `Authorization: Basic ...` when the caller did not pass `Authorization`.
pub(crate) fn validate_ws_headers(
    headers: &[(String, String)],
    parsed: &url::Url,
) -> Result<ValidatedWsHeaders, String> {
    let mut out: Vec<(HeaderName, HeaderValue)> = Vec::new();
    let mut has_authorization = false;
    let mut proxy_auth: Option<String> = None;

    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| format!("invalid WebSocket header name '{name}': {error}"))?;
        let val = HeaderValue::from_str(value)
            .map_err(|error| format!("invalid WebSocket header value for '{name}': {error}"))?;
        if name == PROXY_AUTHORIZATION {
            if proxy_auth.is_none()
                && let Ok(v) = val.to_str()
            {
                proxy_auth = Some(v.to_string());
            }
            continue;
        }
        if name == AUTHORIZATION {
            has_authorization = true;
        }
        out.retain(|(n, _)| *n != name);
        out.push((name, val));
    }

    if !has_authorization && let Some(basic) = basic_auth_from_url(parsed) {
        let hv = HeaderValue::from_str(&basic)
            .map_err(|e| format!("invalid WebSocket Authorization header: {e}"))?;
        out.push((AUTHORIZATION, hv));
    }

    Ok(ValidatedWsHeaders {
        headers: out,
        proxy_auth,
    })
}

/// The largest message `WebSocket.next` accepts, however the peer split it into
/// frames. A longer one ends the connection with an `Io` error.
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Close codes an endpoint may send (RFC 6455 §7.4).
pub(crate) fn sendable_close_code(code: i64) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    matches!(code, 1000..=1003 | 1007..=1013 | 3000..=4999).then_some(code)
}

/// Validates `close` arguments (RFC 6455 §7.4 & §5.5).
pub(crate) fn check_close_args(code: i64, reason: &str) -> Result<u16, String> {
    let Some(close_code) = sendable_close_code(code) else {
        return Err(format!("{code} is not a valid WebSocket close code"));
    };
    if reason.len() > 123 {
        return Err(format!(
            "WebSocket close reason is {} bytes; a close frame carries at most 123",
            reason.len()
        ));
    }
    Ok(close_code)
}
