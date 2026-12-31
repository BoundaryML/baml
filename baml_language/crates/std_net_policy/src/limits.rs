use std::time::Duration;
#[cfg(not(target_family = "wasm"))]
pub use std::time::Instant;

use baml_native_rt::BigInt;
#[cfg(target_family = "wasm")]
pub use host_clock::Instant;
use std_common_bindings::time::Duration as BamlDuration;

/// `std::time::Instant` panics on `wasm32-unknown-unknown`, so there the
/// host's monotonic clock stands in for the part of it that is used.
#[cfg(target_family = "wasm")]
mod host_clock {
    use std::{ops::Add, time::Duration};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Instant(i64);

    impl Instant {
        #[must_use]
        pub fn now() -> Self {
            Self(baml_native_rt::host::now_ns())
        }

        #[must_use]
        pub fn saturating_duration_since(&self, earlier: Self) -> Duration {
            Duration::from_nanos(u64::try_from(self.0.saturating_sub(earlier.0)).unwrap_or(0))
        }
    }

    impl Add<Duration> for Instant {
        type Output = Self;

        fn add(self, limit: Duration) -> Self {
            let limit = i64::try_from(limit.as_nanos()).unwrap_or(i64::MAX);
            Self(self.0.saturating_add(limit))
        }
    }
}

/// A timeout from a BAML duration's signed little-endian nanoseconds. Zero and
/// negative durations mean no timeout.
#[must_use]
pub fn timeout_from_le_bytes(bytes: &[u8]) -> Option<Duration> {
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

#[must_use]
pub fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

/// `limit` in the whole milliseconds a host's timers take, never shorter.
#[must_use]
pub fn duration_ms(limit: Duration) -> u64 {
    u64::try_from(limit.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// Fails when the heap cannot hold `len` more bytes received from a peer (see
/// [`baml_native_rt::host::payload_fits`]). Allocating them would end the
/// program instead.
///
/// # Errors
/// Says how large `what` is and which option raises the limit.
pub fn check_fits(what: &str, len: usize) -> Result<(), String> {
    if baml_native_rt::host::payload_fits(len) {
        return Ok(());
    }
    Err(format!(
        "{what} of {len} bytes does not fit in the heap; raise the `maxHeapBytes` option"
    ))
}
