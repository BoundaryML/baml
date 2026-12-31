//! Native BEP-092 implementation for `baml.env`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

type GetError = crate::bindings::env::GetError;

impl crate::bindings::env::Rust for Natives {
    async fn get(key: String) -> Result<Option<String>, GetError> {
        use baml_native_rt::{host, sysop};

        let value = match sysop::policy(sysop::ENV) {
            // A wasm host is always asked through its imports, so both policies
            // are the same lookup there.
            #[cfg(not(target_family = "wasm"))]
            sysop::Policy::HostDelegated => host::env_get_async(key.clone()).await,
            #[cfg(target_family = "wasm")]
            sysop::Policy::HostDelegated => host::process_env(&key),
            sysop::Policy::Native => host::process_env(&key),
            sysop::Policy::Denied => Err(std::io::Error::other(
                "sysop 'env' is disabled by host policy",
            )),
        }
        .map_err(|e| crate::bindings::errors::Io::Owned {
            message: e.to_string(),
        })?;
        decode_value(&key, value)
    }
}

fn decode_value(key: &str, value: Option<Vec<u8>>) -> Result<Option<String>, GetError> {
    value
        .map(|bytes| String::from_utf8(bytes).map_err(|_| not_unicode(key)))
        .transpose()
}

fn not_unicode(key: &str) -> GetError {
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

    static ENV_POLICY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn env_get_reads_present_and_missing_vars() {
        let _guard = ENV_POLICY_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        use crate::decode_value as decode_host_value;

        assert_eq!(decode_host_value("K", None).unwrap(), None);
        assert_eq!(
            decode_host_value("K", Some(b"v".to_vec())).unwrap(),
            Some("v".to_string())
        );
        assert!(decode_host_value("K", Some(vec![0xff])).is_err());
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn env_host_delegated_and_denied_policies() {
        use std::{collections::HashMap, sync::Arc, task::Wake, thread::Thread};

        struct ThreadWaker(Thread);
        impl Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        fn block_on<F: Future>(fut: F) -> F::Output {
            let mut fut = pin!(fut);
            let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
            let mut cx = Context::from_waker(&waker);
            loop {
                match fut.as_mut().poll(&mut cx) {
                    Poll::Ready(out) => return out,
                    Poll::Pending => std::thread::park(),
                }
            }
        }

        struct FakeEnvHost;
        impl baml_native_rt::host::Host for FakeEnvHost {
            fn env_get(&self, key: &str) -> Option<Vec<u8>> {
                match key {
                    "DYNAMIC_KEY" => Some(b"from_dynamic_host".to_vec()),
                    _ => None,
                }
            }
        }

        let _guard = ENV_POLICY_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // 1. Static env_overrides fast path.
        let mut overrides = HashMap::new();
        overrides.insert("STATIC_KEY".to_string(), b"from_override_map".to_vec());
        baml_native_rt::host::set_env_overrides(Some(Arc::new(overrides)));
        bex2_abi::set_active_sysop_policy(
            bex2_abi::SysopPolicyTable::from_profile(bex2_abi::SysopProfile::NativeFull).with(
                bex2_abi::SysopKind::Env,
                bex2_abi::SysopPolicy::HostDelegated,
            ),
        );
        assert_eq!(
            block_on(Natives::get("STATIC_KEY".to_string())).unwrap(),
            Some("from_override_map".to_string())
        );
        assert_eq!(
            block_on(Natives::get("CARGO_PKG_NAME".to_string())).unwrap(),
            None
        );

        // 2. Dynamic Host::env_get fallback when env_overrides is None.
        baml_native_rt::host::set_env_overrides(None);
        baml_native_rt::host::replace_host(Some(Arc::new(FakeEnvHost)));
        assert_eq!(
            block_on(Natives::get("DYNAMIC_KEY".to_string())).unwrap(),
            Some("from_dynamic_host".to_string())
        );

        // 3. Denied policy returns Io error.
        bex2_abi::set_active_sysop_policy(
            bex2_abi::SysopPolicyTable::from_profile(bex2_abi::SysopProfile::NativeFull)
                .with(bex2_abi::SysopKind::Env, bex2_abi::SysopPolicy::Denied),
        );
        assert!(block_on(Natives::get("STATIC_KEY".to_string())).is_err());

        // Restore defaults.
        baml_native_rt::host::replace_host(None);
        baml_native_rt::host::set_env_overrides(None);
        bex2_abi::set_active_sysop_policy(bex2_abi::SysopPolicyTable::from_profile(
            bex2_abi::SysopProfile::NativeFull,
        ));
    }
}
