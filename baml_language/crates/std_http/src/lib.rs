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

    #[cfg(not(target_family = "wasm"))]
    mod fetch_backing {
        use crate::{bindings::http, fetch::http as fetch};

        impl ::baml_native_rt::RustClassBacking for fetch::_ResponseBody {
            type Marker = http::_ResponseBody::Instance;
        }
        impl ::baml_native_rt::RustClassBacking for fetch::_SseState {
            type Marker = http::_SseState::Instance;
        }
        impl ::baml_native_rt::RustClassBacking for fetch::_ServerState {
            type Marker = http::_ServerState::Instance;
        }
        impl ::baml_native_rt::RustClassBacking for fetch::_TlsKeys {
            type Marker = http::_TlsKeys::Instance;
        }
    }
}

// The exported natives use hyper on native targets and the host's fetch on
// wasm. Native test builds compile both backends and test the host-fetch
// backend against an in-process host, without changing what a native build
// exports.
#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
pub use native::{Natives, http};

#[cfg(any(test, target_family = "wasm"))]
#[cfg_attr(not(target_family = "wasm"), allow(unreachable_pub))]
mod fetch;
use std::time::Duration;

use baml_native_rt::BigInt;
#[cfg(target_family = "wasm")]
pub use fetch::{Natives, http};

use crate::bindings::time::Duration as BamlDuration;

/// Converts signed little-endian two's-complement nanosecond bytes into an
/// optional timeout duration. Non-positive values mean "no timeout" (`None`).
fn optional_timeout_from_le_bytes(bytes: &[u8]) -> Option<Duration> {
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

fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

/// Lower-cases header names and joins repeated headers with `", "`.
fn collect_response_headers<'a>(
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
