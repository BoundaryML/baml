//! Native BEP-092 implementation for `baml.env`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

trait EnvPlatform {
    fn lookup(key: &str) -> Result<Option<String>, crate::bindings::env::GetError>;
}

#[cfg(not(target_family = "wasm"))]
type Platform = os::Os;
#[cfg(target_family = "wasm")]
type Platform = web::Web;

impl crate::bindings::env::Rust for Natives {
    async fn get(key: String) -> Result<Option<String>, crate::bindings::env::GetError> {
        Platform::lookup(&key)
    }
}

#[cfg(not(target_family = "wasm"))]
mod os {
    use super::{EnvPlatform, not_unicode};

    pub(crate) struct Os;

    impl EnvPlatform for Os {
        fn lookup(key: &str) -> Result<Option<String>, crate::bindings::env::GetError> {
            match std::env::var(key) {
                Ok(v) => Ok(Some(v)),
                Err(std::env::VarError::NotPresent) => Ok(None),
                Err(std::env::VarError::NotUnicode(_)) => Err(not_unicode(key)),
            }
        }
    }
}

/// On wasm the environment is whatever the host exposes (`env_get`).
#[cfg(any(target_family = "wasm", test))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod web {
    use super::{EnvPlatform, not_unicode};

    pub(crate) struct Web;

    impl EnvPlatform for Web {
        fn lookup(key: &str) -> Result<Option<String>, crate::bindings::env::GetError> {
            let value = baml_native_rt::host::env_get(key).map_err(|e| {
                crate::bindings::errors::Io::Owned {
                    message: e.to_string(),
                }
            })?;
            decode_host_value(key, value)
        }
    }

    pub(crate) fn decode_host_value(
        key: &str,
        value: Option<Vec<u8>>,
    ) -> Result<Option<String>, crate::bindings::env::GetError> {
        value
            .map(|bytes| String::from_utf8(bytes).map_err(|_| not_unicode(key)))
            .transpose()
    }
}

fn not_unicode(key: &str) -> crate::bindings::env::GetError {
    crate::bindings::errors::ParseError::Owned {
        message: format!("environment variable '{key}' is not valid UTF-8"),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    use crate::{Natives, bindings::env::Rust as _};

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
    fn env_get_reads_present_and_missing_vars() {
        let pkg = block_on_ready(Natives::get("CARGO_PKG_NAME".to_string()))
            .expect("CARGO_PKG_NAME should be valid UTF-8");
        assert_eq!(pkg.as_deref(), Some("std_env"));

        let missing = block_on_ready(Natives::get(
            "__BAML_STD_ENV_DEFINITELY_MISSING_VAR_9F3A__".to_string(),
        ))
        .expect("missing var should return Ok(None)");
        assert_eq!(missing, None);
    }

    #[test]
    fn host_values_decode_like_os_values() {
        use crate::web::decode_host_value;

        assert_eq!(decode_host_value("K", None).unwrap(), None);
        assert_eq!(
            decode_host_value("K", Some(b"v".to_vec())).unwrap(),
            Some("v".to_string())
        );
        assert!(decode_host_value("K", Some(vec![0xff])).is_err());
    }
}
