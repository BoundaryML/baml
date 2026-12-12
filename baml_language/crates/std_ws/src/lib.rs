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

// The exported natives use tungstenite on native targets and the host's
// `WebSocket` on wasm. Native test builds compile both backends and test the
// host backend against an in-process host, without changing what a native
// build exports.
#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(not(target_family = "wasm"))]
pub use os::{Natives, ws};
#[cfg(any(test, target_family = "wasm"))]
#[cfg_attr(not(target_family = "wasm"), allow(unreachable_pub, dead_code))]
mod web;
use std::time::Duration;

use baml_native_rt::BigInt;
#[cfg(target_family = "wasm")]
pub use web::{Natives, ws};

use crate::bindings::{time::Duration as BamlDuration, ws::CloseEvent};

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

fn close_event(code: u16, reason: String) -> CloseEvent::Owned {
    CloseEvent::Owned {
        code: i64::from(code),
        reason,
    }
}
