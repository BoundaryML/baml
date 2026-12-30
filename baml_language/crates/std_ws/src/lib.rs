#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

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

mod natives;
pub use natives::{Natives, ws};

// Tungstenite, on native targets.
#[cfg(not(target_family = "wasm"))]
mod os;
// The host's `WebSocket`: on wasm, and where `SysopPolicy::HostDelegated` is set.
mod web;

use std::time::Duration;

use std_net_policy::{Url, check_header};

/// Why a connection did not open.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WsConnectError {
    Io(String),
    Timeout {
        message: String,
        duration: Duration,
    },
    /// The host has no `WebSocket`.
    Unavailable,
}

impl WsConnectError {
    pub(crate) fn timed_out(url: &Url, duration: Duration) -> Self {
        Self::Timeout {
            message: format!(
                "Connecting WebSocket to '{}' timed out",
                url.request_target()
            ),
            duration,
        }
    }
}

/// What `WebSocket.next` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WsEvent {
    Text(String),
    Binary(Vec<u8>),
    Close { code: u16, reason: String },
}

/// A checked opening handshake.
pub(crate) struct Handshake {
    pub(crate) url: Url,
    /// Lower-case names, each once: the last value given wins.
    pub(crate) headers: Vec<(String, String)>,
    /// For a proxy, never the server.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub(crate) proxy_authorization: Option<String>,
}

impl Handshake {
    /// Checks a URL and headers. The user and password of the URL become an
    /// `Authorization` header if there is none.
    pub(crate) fn new(url: &str, headers: &[(String, String)]) -> Result<Self, String> {
        let url = validate_ws_url(url)?;
        let mut checked: Vec<(String, String)> = Vec::new();
        let mut proxy_authorization = None;
        for (name, value) in headers {
            let name = name.to_ascii_lowercase();
            check_header("invalid WebSocket", &name, value)?;
            if name == "proxy-authorization" {
                proxy_authorization.get_or_insert_with(|| value.clone());
                continue;
            }
            checked.retain(|(n, _)| *n != name);
            checked.push((name, value.clone()));
        }
        if !checked.iter().any(|(name, _)| name == "authorization")
            && let Some(basic) = url.basic_auth()
        {
            checked.push(("authorization".to_string(), basic));
        }
        Ok(Self {
            url,
            headers: checked,
            proxy_authorization,
        })
    }
}

/// Parses a `ws://` or `wss://` URL.
pub(crate) fn validate_ws_url(url: &str) -> Result<Url, String> {
    let url = Url::parse(url).map_err(|e| format!("invalid WebSocket URL: {}", e.reason))?;
    match url.scheme() {
        "ws" | "wss" => Ok(url),
        other => Err(format!(
            "invalid WebSocket URL '{url}': unsupported scheme '{other}'"
        )),
    }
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
