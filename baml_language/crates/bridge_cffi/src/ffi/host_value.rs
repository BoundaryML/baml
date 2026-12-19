use bex_project::{HostCallCompletion, host_release_dispatch};
use bridge_ctypes::{HANDLE_TABLE, decode_host_call_completion};
use sys_native::host_dispatch;

pub use super::super::api::BamlHostDispatchCallback as HostDispatchFn;
use super::super::api::BamlHostReleaseCallback;

struct DrainHostReleasesOnReturn;

impl Drop for DrainHostReleasesOnReturn {
    fn drop(&mut self) {
        host_release_dispatch::drain();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn register_host_dispatch_callback(cb: HostDispatchFn) {
    host_dispatch::set_dispatch_fn(cb);
}

#[unsafe(no_mangle)]
pub extern "C" fn register_host_dispatch_v2(cb: crate::api::BamlHostDispatchV2) {
    host_dispatch::set_dispatch_v2(cb);
}

#[unsafe(no_mangle)]
pub extern "C" fn register_host_cancel_callback(cb: crate::api::BamlHostCancel) {
    host_dispatch::set_cancel_fn(cb);
}

#[unsafe(no_mangle)]
pub extern "C" fn register_host_release_callback(cb: BamlHostReleaseCallback) {
    if host_release_dispatch::install(cb).is_err() {
        eprintln!("BAML internal: register_host_release_callback called twice");
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn complete_host_call(call_id: u32, content: *const i8, length: usize) {
    let _drain_host_releases = DrainHostReleasesOnReturn;

    let bridge_failure = |message: String| {
        host_dispatch::complete_host_call_completion(
            call_id,
            HostCallCompletion::BridgeFailure(message),
        );
    };
    if length > 0 && content.is_null() {
        bridge_failure(format!(
            "complete_host_call: null content pointer with length {length}"
        ));
        return;
    }
    if length > isize::MAX as usize {
        bridge_failure(format!(
            "complete_host_call: length {length} exceeds isize::MAX"
        ));
        return;
    }
    let bytes: &[u8] = if length == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(content as *const u8, length) }
    };
    host_dispatch::complete_host_call_completion(
        call_id,
        decode_host_call_completion(bytes, &HANDLE_TABLE),
    );
}

#[cfg(test)]
mod tests {
    use std::sync::{
        LazyLock, Mutex, Once,
        atomic::{AtomicU64, Ordering},
    };

    use bex_project::BexExternalValue;
    use bridge_ctypes::baml_bridge::cffi::{
        HostCallCompletion as WireCompletion, HostException as WireException, InboundValue,
        host_call_completion::Outcome,
    };
    use prost::Message;

    use super::*;

    fn wire_completion(outcome: Outcome) -> Vec<u8> {
        WireCompletion {
            outcome: Some(outcome),
        }
        .encode_to_vec()
    }

    fn complete(call_id: u32, bytes: &[u8]) {
        complete_host_call(call_id, bytes.as_ptr().cast(), bytes.len());
    }

    static RELEASE_CALLBACK_INIT: Once = Once::new();
    static RELEASED_HOST_KEYS: LazyLock<Mutex<Vec<u64>>> = LazyLock::new(|| Mutex::new(Vec::new()));
    static NEXT_TEST_HOST_KEY: AtomicU64 = AtomicU64::new(10_000_000);

    extern "C" fn record_host_release(key: u64, count: u64) {
        let mut released = RELEASED_HOST_KEYS.lock().unwrap();
        for _ in 0..count {
            released.push(key);
        }
    }

    fn install_release_recorder() {
        RELEASE_CALLBACK_INIT.call_once(|| register_host_release_callback(record_host_release));
    }

    fn take_recorded_release(key: u64) -> bool {
        let mut released = RELEASED_HOST_KEYS.lock().unwrap();
        released
            .iter()
            .position(|candidate| *candidate == key)
            .map(|index| released.swap_remove(index))
            .is_some()
    }

    fn raised_payload(key: u64) -> Vec<u8> {
        wire_completion(Outcome::Raised(WireException {
            message: "bad input".to_string(),
            class_name: "ValueError".to_string(),
            language: "test".to_string(),
            traceback: None,
            handle: key,
        }))
    }

    #[test]
    fn register_host_dispatch_callback_first_call_wins() {
        extern "C" fn dispatch_a(_key: u64, _call_id: u32, _args: *const u8, _len: usize) {}
        extern "C" fn dispatch_b(_key: u64, _call_id: u32, _args: *const u8, _len: usize) {}

        register_host_dispatch_callback(dispatch_a);
        register_host_dispatch_callback(dispatch_b);

    }

    #[tokio::test]
    async fn complete_host_call_null_return_completes_null() {
        use sys_types::{SysOp, SysOpResult};

        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let id = host_dispatch::next_call_id();
        assert!(
            host_dispatch::insert(id, completion),
            "a fresh call id must insert without colliding"
        );

        complete(
            id,
            &wire_completion(Outcome::Returned(InboundValue::default())),
        );
        match result {
            sys_types::SysOpResult::Async(fut) => {
                let value = fut.await.expect("should succeed");
                assert!(matches!(
                    value,
                    sys_types::OpValue::External(BexExternalValue::Null)
                ));
            }
            sys_types::SysOpResult::Ready(_) => panic!("expected async"),
        }

        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let id = host_dispatch::next_call_id();
        assert!(host_dispatch::insert(id, completion));
        complete_host_call(id, std::ptr::null(), 0);
        match result {
            sys_types::SysOpResult::Async(fut) => {
                let error = fut.await.expect_err("no outcome is a bridge failure");
                assert!(matches!(
                    error.payload,
                    sys_types::OpErrorPayload::Vm(sys_types::VmRustFnError::InternalError(
                        sys_types::VmInternalError::BridgeFailure { .. }
                    ))
                ));
            }
            sys_types::SysOpResult::Ready(_) => panic!("expected async"),
        }
    }

    #[tokio::test]
    async fn complete_host_call_raised_exception_delivers_host_outcome() {
        use sys_types::{SysOp, SysOpResult};

        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let id = host_dispatch::next_call_id();
        assert!(
            host_dispatch::insert(id, completion),
            "a fresh call id must insert without colliding"
        );
        let key = NEXT_TEST_HOST_KEY.fetch_add(1, Ordering::Relaxed);
        complete(id, &raised_payload(key));

        match result {
            sys_types::SysOpResult::Async(fut) => {
                let err = fut.await.expect_err("should be error");
                let sys_types::OpErrorPayload::Host(sys_types::HostOutcome::Raised(exception)) =
                    &err.payload
                else {
                    panic!("expected a raised host exception, got {:?}", err.payload)
                };
                assert_eq!(exception.message, "bad input");
                assert_eq!(exception.class_name, "ValueError");
                assert_eq!(exception.handle.key.get(), key);
            }
            sys_types::SysOpResult::Ready(_) => panic!("expected async"),
        }
    }

    #[tokio::test]
    async fn late_unknown_throw_releases_opaque_handle_but_accepted_throw_retains_it() {
        use sys_types::{OpErrorPayload, SysOp, SysOpResult};

        install_release_recorder();

        for _ in 0..64 {
            let key = NEXT_TEST_HOST_KEY.fetch_add(1, Ordering::Relaxed);
            let call_id = host_dispatch::next_call_id();
            complete(call_id, &raised_payload(key));
            assert!(
                take_recorded_release(key),
                "late completion did not synchronously release host key {key}"
            );
        }

        let key = NEXT_TEST_HOST_KEY.fetch_add(1, Ordering::Relaxed);
        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = host_dispatch::next_call_id();
        assert!(host_dispatch::insert(call_id, completion));
        complete(call_id, &raised_payload(key));
        assert!(
            !take_recorded_release(key),
            "accepted throw released native error identity before delivery"
        );

        let SysOpResult::Async(result) = result else {
            panic!("expected asynchronous host-call result")
        };
        let error = result.await.expect_err("throw should complete as an error");
        let OpErrorPayload::Host(sys_types::HostOutcome::Raised(exception)) = &error.payload else {
            panic!(
                "expected the host's raised exception, got {:?}",
                error.payload
            )
        };
        assert_eq!(exception.handle.key.get(), key);
        assert!(
            !take_recorded_release(key),
            "delivered throw did not retain native error identity"
        );
        drop(error);
        host_release_dispatch::drain();
        assert!(
            take_recorded_release(key),
            "dropped accepted throw did not release native error identity"
        );
    }

    #[tokio::test]
    async fn complete_host_call_length_exceeds_isize_max_surfaces_as_bridge_failure() {
        use sys_types::{SysOp, SysOpResult, VmInternalError, VmRustFnError};

        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let id = host_dispatch::next_call_id();
        assert!(
            host_dispatch::insert(id, completion),
            "a fresh call id must insert without colliding"
        );

        let probe: [u8; 1] = [0];
        complete_host_call(id, probe.as_ptr() as *const i8, usize::MAX);

        match result {
            SysOpResult::Async(fut) => {
                let err = fut.await.expect_err("should surface as a bridge failure");
                match err.payload {
                    sys_types::OpErrorPayload::Vm(VmRustFnError::InternalError(
                        VmInternalError::BridgeFailure { ref message },
                    )) => {
                        assert!(
                            message.contains("isize::MAX"),
                            "expected the length-overflow guard's message, got {message:?}"
                        );
                    }
                    other => panic!(
                        "expected VmInternalError::BridgeFailure for an over-isize length, \
                         got {other:?}"
                    ),
                }
            }
            SysOpResult::Ready(_) => panic!("expected async"),
        }
    }
}
