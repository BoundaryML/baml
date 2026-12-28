//! Native BEP-092 implementation for `baml.random` (`SystemRandom`,
//! `Xoshiro256PlusPlus`, and `ChaCha20`).

#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::unused_async_trait_impl,
    clippy::used_underscore_items
)]

use std::sync::{Mutex, PoisonError};

use rand_chacha::ChaCha20Rng;
use rand_core::{RngCore, SeedableRng};
use rand_xoshiro::Xoshiro256PlusPlus as InnerXoshiro;

pub mod bindings;
#[cfg(not(test))]
mod glue;

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::random::Xoshiro256PlusPlus {
        type Marker = crate::bindings::random::Xoshiro256PlusPlus::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::random::ChaCha20 {
        type Marker = crate::bindings::random::ChaCha20::Instance;
    }
}

pub struct Natives;

/// Minimum seed length, in bytes, for the seedable PRNGs.
const SEED_LEN: usize = 32;

fn seed_array(seed: &[u8]) -> Result<[u8; SEED_LEN], String> {
    let head = seed.get(..SEED_LEN).ok_or_else(|| {
        format!(
            "Rng seed must be at least {SEED_LEN} bytes, got {}",
            seed.len()
        )
    })?;
    let mut arr = [0u8; SEED_LEN];
    arr.copy_from_slice(head);
    Ok(arr)
}

fn byte_count(bytes: i64) -> Result<usize, String> {
    usize::try_from(bytes)
        .map_err(|_| format!("Rng.random: byte count must be non-negative, got {bytes}"))
}

fn try_alloc_zeroed(n: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    buf.try_reserve(n)
        .map_err(|_| format!("Rng.random: allocation of {n} bytes failed"))?;
    buf.resize(n, 0u8);
    Ok(buf)
}

fn user_panic<'s>(
    gc: &mut crate::bindings::__rt::Gc<'s>,
    message: String,
) -> crate::bindings::Panic<'s> {
    crate::bindings::Panic::UserPanic(
        gc.alloc_owned(crate::bindings::panics::UserPanic::Owned { message }),
    )
}

fn alloc_failure<'s>(
    gc: &mut crate::bindings::__rt::Gc<'s>,
    message: String,
) -> crate::bindings::Panic<'s> {
    crate::bindings::Panic::AllocFailure(
        gc.alloc_owned(crate::bindings::panics::AllocFailure::Owned { message }),
    )
}

pub mod random {
    use std::sync::Mutex;

    use rand_chacha::ChaCha20Rng;
    use rand_xoshiro::Xoshiro256PlusPlus as InnerXoshiro;

    pub struct Xoshiro256PlusPlus(pub(crate) Mutex<InnerXoshiro>);
    impl Clone for Xoshiro256PlusPlus {
        fn clone(&self) -> Self {
            Self(Mutex::new(
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone(),
            ))
        }
    }

    pub struct ChaCha20(pub(crate) Mutex<ChaCha20Rng>);
    impl Clone for ChaCha20 {
        fn clone(&self) -> Self {
            Self(Mutex::new(
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone(),
            ))
        }
    }
}

impl crate::bindings::random::ChaCha20::Rust for crate::random::ChaCha20 {
    fn _new<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
        seed: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::random::ChaCha20::Instance>,
        crate::bindings::Panic<'s>,
    > {
        let arr = match seed_array(&gc.bytes(&seed)) {
            Ok(arr) => arr,
            Err(msg) => return Err(user_panic(gc, msg)),
        };
        let rng = ChaCha20Rng::from_seed(arr);
        Ok(crate::bindings::random::ChaCha20::instance_cloneable(
            gc,
            Self(Mutex::new(rng)),
        ))
    }

    fn _random<'s>(
        &self,
        gc: &mut crate::bindings::__rt::Gc<'s>,
        bytes: i64,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
        crate::bindings::Panic<'s>,
    > {
        let n = match byte_count(bytes) {
            Ok(n) => n,
            Err(msg) => return Err(user_panic(gc, msg)),
        };
        let mut buf = match try_alloc_zeroed(n) {
            Ok(buf) => buf,
            Err(msg) => return Err(alloc_failure(gc, msg)),
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fill_bytes(&mut buf);
        Ok(gc.alloc_bytes(&buf))
    }

    fn _random_int<'s>(
        &self,
        _gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<i64, crate::bindings::Panic<'s>> {
        let val = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next_u64()
            .cast_signed();
        Ok(val)
    }
}

trait RandomPlatform {
    type Error: std::fmt::Display;

    fn fill_entropy(buf: &mut [u8]) -> Result<(), Self::Error>;
}

#[cfg(not(target_family = "wasm"))]
type Platform = os::Os;
#[cfg(target_family = "wasm")]
type Platform = web::Web;

#[cfg(not(target_family = "wasm"))]
mod os {
    use super::RandomPlatform;

    pub(crate) struct Os;

    impl RandomPlatform for Os {
        type Error = getrandom::Error;

        fn fill_entropy(buf: &mut [u8]) -> Result<(), Self::Error> {
            getrandom::getrandom(buf)
        }
    }
}

/// On wasm, entropy comes from the host's `random_fill` import
/// (`crypto.getRandomValues`), which cannot fail.
#[cfg(any(target_family = "wasm", test))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod web {
    use super::RandomPlatform;

    pub(crate) struct Web;

    impl RandomPlatform for Web {
        type Error = std::convert::Infallible;

        fn fill_entropy(buf: &mut [u8]) -> Result<(), Self::Error> {
            baml_native_rt::host::random_fill(buf);
            Ok(())
        }
    }
}

impl crate::bindings::random::SystemRandom::Rust for Natives {
    async fn _random(_this: crate::bindings::random::SystemRandom::Owned, bytes: i64) -> Vec<u8> {
        // The binding has no error channel; `defer_panic` / `defer_alloc_failure`
        // raise the same panic classes as `ChaCha20` and `Xoshiro256PlusPlus`,
        // without unwinding across wasm32.
        let n = match byte_count(bytes) {
            Ok(n) => n,
            Err(msg) => {
                baml_native_rt::defer_panic(msg);
                return Vec::new();
            }
        };
        let mut buf = match try_alloc_zeroed(n) {
            Ok(buf) => buf,
            Err(msg) => {
                baml_native_rt::defer_alloc_failure(msg);
                return Vec::new();
            }
        };
        if let Err(e) = Platform::fill_entropy(&mut buf) {
            panic!("SystemRandom.random: system entropy unavailable: {e}");
        }
        buf
    }

    async fn _random_int(_this: crate::bindings::random::SystemRandom::Owned) -> i64 {
        let mut buf = [0u8; 8];
        if let Err(e) = Platform::fill_entropy(&mut buf) {
            panic!("SystemRandom.random_int: system entropy unavailable: {e}");
        }
        i64::from_le_bytes(buf)
    }
}

impl crate::bindings::random::Xoshiro256PlusPlus::Rust for crate::random::Xoshiro256PlusPlus {
    fn _new<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
        seed: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::random::Xoshiro256PlusPlus::Instance>,
        crate::bindings::Panic<'s>,
    > {
        let arr = match seed_array(&gc.bytes(&seed)) {
            Ok(arr) => arr,
            Err(msg) => return Err(user_panic(gc, msg)),
        };
        let rng = InnerXoshiro::from_seed(arr);
        Ok(
            crate::bindings::random::Xoshiro256PlusPlus::instance_cloneable(
                gc,
                Self(Mutex::new(rng)),
            ),
        )
    }

    fn _random<'s>(
        &self,
        gc: &mut crate::bindings::__rt::Gc<'s>,
        bytes: i64,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
        crate::bindings::Panic<'s>,
    > {
        let n = match byte_count(bytes) {
            Ok(n) => n,
            Err(msg) => return Err(user_panic(gc, msg)),
        };
        let mut buf = match try_alloc_zeroed(n) {
            Ok(buf) => buf,
            Err(msg) => return Err(alloc_failure(gc, msg)),
        };
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fill_bytes(&mut buf);
        Ok(gc.alloc_bytes(&buf))
    }

    fn _random_int<'s>(
        &self,
        _gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<i64, crate::bindings::Panic<'s>> {
        let val = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next_u64()
            .cast_signed();
        Ok(val)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    use crate::{
        Natives,
        bindings::random::SystemRandom::{Owned, Rust as _},
        seed_array,
    };

    fn block_on_ready<F: Future>(fut: F) -> F::Output {
        let mut fut = pin!(fut);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("expected immediately ready future"),
        }
    }

    #[test]
    fn system_random_and_seed_validation() {
        let bytes = block_on_ready(Natives::_random(Owned {}, 16));
        assert_eq!(bytes.len(), 16);
        let _ = block_on_ready(Natives::_random_int(Owned {}));
        assert!(seed_array(&[0u8; 31]).is_err());
        assert!(seed_array(&[1u8; 32]).is_ok());
    }

    #[test]
    fn system_random_rejects_invalid_and_oversized_counts_consistently() {
        assert_eq!(baml_native_rt::take_deferred_panic(), None);
        let bytes = block_on_ready(Natives::_random(Owned {}, -1));
        assert!(bytes.is_empty());
        assert_eq!(
            baml_native_rt::take_deferred_panic(),
            Some((
                false,
                "Rng.random: byte count must be non-negative, got -1".to_string()
            ))
        );
        // Oversized allocation raises `AllocFailure` (consistent with ChaCha20/Xoshiro).
        let _ = block_on_ready(Natives::_random(Owned {}, i64::MAX));
        assert_eq!(
            baml_native_rt::take_deferred_panic(),
            Some((
                true,
                format!("Rng.random: allocation of {} bytes failed", i64::MAX)
            ))
        );
        let bytes = block_on_ready(Natives::_random(Owned {}, 4));
        assert_eq!(bytes.len(), 4);
        assert_eq!(baml_native_rt::take_deferred_panic(), None);
    }
}
