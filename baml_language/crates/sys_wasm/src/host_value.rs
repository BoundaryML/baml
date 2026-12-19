use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::Arc,
};

use bex_project::{HostKey, HostValueArc, HostValueKind, host_release_dispatch};
use bridge_ctypes::{
    CffiHandleTableOptions, DeadHostKey, HANDLE_TABLE, HostValueRegistry, Released,
    decode_host_call_completion,
};
use indexmap::IndexMap;
use js_sys::Function;
use prost::Message;
use sys_ops::io::{self, BexExternalValue, CallId, OpError, SysOpContext, SysOpOutput};
use sys_types::{BexHeap, CompletionHandle, SysOp};
use wasm_bindgen::prelude::*;

use crate::send_wrapper::SendWrapper;

struct HostExecution {
    key: HostKey,
    _retained: Box<dyn Send + Sync>,
    cancel: Option<SendWrapper<Function>>,
}

thread_local! {
    static HOST_VALUES: HostValueRegistry<SendWrapper<Function>> = HostValueRegistry::default();

    static HOST_VALUE_RELEASE_CALLBACK: RefCell<Option<SendWrapper<Function>>> = const { RefCell::new(None) };

    static HOST_CANCEL_CALLBACK: RefCell<Option<SendWrapper<Function>>> = const { RefCell::new(None) };
    static EXECUTIONS: RefCell<HashMap<u32, HostExecution>> = RefCell::new(HashMap::new());

    static IN_FLIGHT: RefCell<HashMap<u32, InFlightHostCall>> = RefCell::new(HashMap::new());

    static NEXT_CALL_ID: RefCell<u32> = const { RefCell::new(1) };

    static WEB_SYNC_MODE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

struct WebSyncModeGuard;

impl Drop for WebSyncModeGuard {
    fn drop(&mut self) {
        WEB_SYNC_MODE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

pub fn with_web_sync_mode<R>(operation: impl FnOnce() -> R) -> R {
    WEB_SYNC_MODE_DEPTH.with(|depth| depth.set(depth.get().saturating_add(1)));
    let _guard = WebSyncModeGuard;
    operation()
}

fn web_sync_mode_active() -> bool {
    WEB_SYNC_MODE_DEPTH.with(|depth| depth.get() > 0)
}

fn web_sync_failure(operation: SysOp, reason: &str) -> sys_types::VmInternalError {
    sys_types::VmInternalError::BridgeFailure {
        message: format!(
            "{operation:?} cannot complete through callFunctionSync in Web {reason}; use the async API callFunction instead"
        ),
    }
}

struct InFlightHostCall {
    operation: SysOp,
    completion: CompletionHandle,
}

fn next_call_id() -> u32 {
    NEXT_CALL_ID.with(|cell| {
        let mut next = cell.borrow_mut();
        let id = *next;
        *next = next.checked_add(1).unwrap_or(1);
        id
    })
}

pub fn host_callable_key_for_call(call_id: u32) -> Option<HostKey> {
    EXECUTIONS.with(|cell| cell.borrow().get(&call_id).map(|execution| execution.key))
}

#[wasm_bindgen(js_name = registerHostCancelCallback)]
pub fn register_host_cancel_callback(callback: Function) -> bool {
    HOST_CANCEL_CALLBACK.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_some() {
            false
        } else {
            *slot = Some(SendWrapper::new(callback));
            true
        }
    })
}

#[must_use]
fn insert_in_flight(call_id: u32, operation: SysOp, completion: CompletionHandle) -> bool {
    let collision = call_id == 0
        || IN_FLIGHT.with(|cell| cell.borrow().contains_key(&call_id))
        || EXECUTIONS.with(|cell| cell.borrow().contains_key(&call_id));
    if collision {
        log::error!(
            "host-call id {call_id} collided with a live in-flight entry; \
             refusing to overwrite and failing the new call"
        );
        completion.complete(Err(OpError::new(
            operation,
            sys_types::VmInternalError::BridgeFailure {
                message: format!("host-call id {call_id} collided with a live in-flight call"),
            },
        )));
        return false;
    }
    IN_FLIGHT.with(|cell| {
        cell.borrow_mut().insert(
            call_id,
            InFlightHostCall {
                operation,
                completion,
            },
        );
    });
    true
}

struct WasmInflightGuard {
    call_id: u32,
}

impl Drop for WasmInflightGuard {
    fn drop(&mut self) {
        let retired = IN_FLIGHT.with(|cell| cell.borrow_mut().remove(&self.call_id));
        if retired.is_some() {
            let callback = EXECUTIONS.with(|cell| {
                cell.borrow()
                    .get(&self.call_id)
                    .and_then(|execution| execution.cancel.clone())
            });
            if let Some(callback) = callback {
                let _ = callback.call1(&JsValue::NULL, &JsValue::from(self.call_id));
            }
        }
    }
}

#[wasm_bindgen(js_name = registerHostCallable)]
pub fn register_host_callable(callable: Function) -> u64 {
    HOST_VALUES
        .with(|registry| registry.insert(SendWrapper::new(callable)))
        .get()
}

pub(crate) fn retain_host_callable(key: u64) -> Result<Arc<HostValueArc>, String> {
    let key = HostKey::new(key).ok_or_else(|| "host callable key 0 names nothing".to_string())?;
    let registered = HOST_VALUES.with(|registry| registry.with(key, |_| ()).is_some());
    if !registered {
        return Err(format!("host callable key {key} is not registered"));
    }
    send_host_value_again(key).map_err(|dead| dead.to_string())?;
    ensure_release_dispatch_installed();
    HostValueArc::try_intern(key, HostValueKind::Callable).map_err(|_live| {
        release_host_value(key, 1);
        format!("host value key {key} is live as an opaque value")
    })
}

#[wasm_bindgen(js_name = mintHostValueKey)]
pub fn mint_host_value_key() -> u64 {
    HOST_VALUES.with(HostValueRegistry::mint_key).get()
}

#[wasm_bindgen(js_name = registerHostValueReleaseCallback)]
pub fn register_host_value_release_callback(callback: Function) -> bool {
    HOST_VALUE_RELEASE_CALLBACK.with(|cell| {
        let mut callback_slot = cell.borrow_mut();
        if callback_slot.is_some() {
            false
        } else {
            callback_slot.replace(SendWrapper::new(callback));
            true
        }
    })
}

pub fn send_host_value_again(key: HostKey) -> Result<(), DeadHostKey> {
    HOST_VALUES.with(|registry| registry.send_again(key))
}

pub fn release_host_value(key: HostKey, count: u64) -> bool {
    match HOST_VALUES.with(|registry| registry.release(key, count)) {
        Released::Held => false,
        Released::Last(value) => {
            drop(value);
            notify_released(key);
            true
        }
        Released::Unknown => {
            log::warn!("host value {key} released {count} more time(s) than it was sent");
            false
        }
    }
}

fn notify_released(key: HostKey) {
    let callback = HOST_VALUE_RELEASE_CALLBACK.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|callback| callback.inner().clone())
    });
    if let Some(callback) = callback
        && let Err(error) = callback.call1(&JsValue::NULL, &JsValue::from(key.get()))
    {
        log::warn!("host-value release callback threw: {error:?}");
    }
}

#[doc(hidden)]
pub fn test_host_value_count() -> u32 {
    HOST_VALUES.with(|registry| registry.len().try_into().unwrap_or(u32::MAX))
}

#[doc(hidden)]
pub fn test_host_value_registered(key: u64) -> bool {
    HostKey::new(key).is_some_and(|key| HOST_VALUES.with(|registry| registry.contains(key)))
}

#[doc(hidden)]
pub fn test_in_flight_host_call_count() -> u32 {
    IN_FLIGHT.with(|cell| cell.borrow().len().try_into().unwrap_or(u32::MAX))
}

#[doc(hidden)]
pub fn test_host_release_callback_installed() -> bool {
    HOST_VALUE_RELEASE_CALLBACK.with(|cell| cell.borrow().is_some())
}

#[doc(hidden)]
pub fn test_fire_host_release(key: u64) {
    host_release_callback(key, 1);
}

#[doc(hidden)]
pub async fn test_missing_host_callable_error(key: u64) -> String {
    let host = WasmHost::direct();
    let callable = HostValueArc::new(
        HostKey::new(key).expect("test keys are nonzero"),
        HostValueKind::Callable,
    );
    let output = host.call_registered_callable(
        SysOp::BamlHostCallHostValue,
        &callable,
        &[],
        &IndexMap::new(),
    );
    match output {
        SysOpOutput::Ready(Err(error)) => error.to_string(),
        SysOpOutput::Async(future) => match future.await {
            Err(error) => error.to_string(),
            Ok(value) => format!("unexpected success: {value:?}"),
        },
        SysOpOutput::Ready(Ok(value)) => format!("unexpected success: {value:?}"),
    }
}

#[doc(hidden)]
pub fn test_sync_pending_host_callable_error(key: u64) -> String {
    with_web_sync_mode(|| {
        let host = WasmHost::direct();
        let callable = HostValueArc::new(
            HostKey::new(key).expect("test keys are nonzero"),
            HostValueKind::Callable,
        );
        let output =
            host.call_registered_callable(SysOp::BamlFsRead, &callable, &[], &IndexMap::new());
        match output {
            SysOpOutput::Ready(Err(error)) => error.to_string(),
            SysOpOutput::Async(future) => match futures::executor::block_on(future) {
                Err(error) => error.to_string(),
                Ok(value) => format!("unexpected success: {value:?}"),
            },
            SysOpOutput::Ready(Ok(value)) => format!("unexpected success: {value:?}"),
        }
    })
}

#[wasm_bindgen(js_name = completeHostCall)]
pub fn complete_host_call(call_id: u32, content: &[u8]) -> bool {
    let _execution = EXECUTIONS.with(|cell| cell.borrow_mut().remove(&call_id));
    let completion = IN_FLIGHT.with(|cell| cell.borrow_mut().remove(&call_id));
    let decoded = decode_host_call_completion(content, &HANDLE_TABLE);
    let Some(in_flight) = completion else {
        drop(decoded);
        host_release_dispatch::drain();
        log::warn!("completeHostCall for unknown call id {call_id}");
        return false;
    };
    let InFlightHostCall {
        operation,
        completion,
    } = in_flight;
    completion.complete(OpError::from_completion(operation, decoded));
    true
}

extern "C" fn host_release_callback(key: u64, count: u64) {
    match HostKey::new(key) {
        Some(key) => {
            release_host_value(key, count);
        }
        None => log::warn!("host value release for the reserved key 0"),
    }
}

fn ensure_release_dispatch_installed() {
    let _ = host_release_dispatch::install(host_release_callback);
}

#[doc(hidden)]
pub struct WasmHost {
    dispatch: WasmHostDispatch,
}

enum WasmHostDispatch {
    DirectRegistry,
    RuntimeCallback(SendWrapper<Function>),
}

impl WasmHost {
    pub fn new(host_dispatch: Function, dispatch_registered_directly: bool) -> Self {
        ensure_release_dispatch_installed();
        let dispatch = if dispatch_registered_directly {
            WasmHostDispatch::DirectRegistry
        } else {
            WasmHostDispatch::RuntimeCallback(SendWrapper::new(host_dispatch))
        };
        Self { dispatch }
    }

    #[allow(dead_code)]
    pub(crate) fn direct() -> Self {
        ensure_release_dispatch_installed();
        Self {
            dispatch: WasmHostDispatch::DirectRegistry,
        }
    }

    pub(crate) fn call_registered_callable(
        &self,
        originating_sysop: SysOp,
        callable: &Arc<HostValueArc>,
        positional: &[BexExternalValue],
        optional: &IndexMap<String, BexExternalValue>,
    ) -> SysOpOutput<BexExternalValue> {
        self.call_registered_callable_with_context(
            originating_sysop,
            callable,
            positional,
            optional,
            None,
        )
    }

    fn call_registered_callable_with_context(
        &self,
        originating_sysop: SysOp,
        callable: &Arc<HostValueArc>,
        positional: &[BexExternalValue],
        optional: &IndexMap<String, BexExternalValue>,
        ctx: Option<&SysOpContext>,
    ) -> SysOpOutput<BexExternalValue> {
        let sync_mode = web_sync_mode_active();
        if sync_mode && !matches!(originating_sysop, SysOp::BamlFsRead) {
            return SysOpOutput::err(web_sync_failure(
                originating_sysop,
                "because it requires asynchronous JavaScript work",
            ));
        }

        let options = CffiHandleTableOptions::for_wire();
        let mut encoded_args = bridge_ctypes::OwnedHostArguments(Some(
            match bridge_ctypes::build_to_host_call(positional, optional, &options) {
                Ok(to_host_call) => to_host_call,
                Err(error) => {
                    return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                        message: format!("failed to encode host-call arguments: {error}"),
                    });
                }
            },
        ));
        let application_args = encoded_args.0.as_ref().unwrap().encode_to_vec();
        let call_id = next_call_id();
        let mut frame = match ctx {
            Some(ctx) => {
                let Some(capture) = ctx.spawner.capture_invocation() else {
                    return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                        message: "host dispatch requires effective invocation state".into(),
                    });
                };
                match bridge_ctypes::build_host_invocation(
                    capture,
                    callable.key,
                    call_id,
                    application_args.clone(),
                ) {
                    Ok(frame) => Some(bridge_ctypes::OwnedHostInvocation(frame)),
                    Err(error) => {
                        return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                            message: error.to_string(),
                        });
                    }
                }
            }
            None => None,
        };
        let encoded = frame
            .as_ref()
            .map_or(application_args, |frame| frame.0.encode_to_vec());
        let (result, completion) = CompletionHandle::pending(originating_sysop);
        let inserted = insert_in_flight(call_id, originating_sysop, completion);
        if inserted {
            let callback = HOST_CANCEL_CALLBACK.with(|slot| slot.borrow().clone());
            EXECUTIONS.with(|cell| {
                cell.borrow_mut().insert(
                    call_id,
                    HostExecution {
                        key: callable.key,
                        _retained: Box::new((
                            ctx.cloned(),
                            Arc::clone(callable),
                            positional.to_vec(),
                            optional.clone(),
                        )),
                        cancel: callback,
                    },
                )
            });
            let call_id_js = JsValue::from_f64(f64::from(call_id));
            let args_js = js_sys::Uint8Array::new_with_length(
                encoded
                    .len()
                    .try_into()
                    .expect("host-call args payload exceeds u32::MAX"),
            );
            args_js.copy_from(&encoded);

            let dispatched = match &self.dispatch {
                WasmHostDispatch::DirectRegistry => {
                    let registered = HOST_VALUES.with(|registry| {
                        registry.with(callable.key, |callable| callable.inner().clone())
                    });
                    match registered {
                        Some(registered) => {
                            if frame.is_some() {
                                registered.call1(&JsValue::NULL, &args_js.into())
                            } else {
                                registered.call2(&JsValue::NULL, &call_id_js, &args_js.into())
                            }
                        }
                        None => Err(JsValue::from_str(&format!(
                            "host callable key {} is not registered",
                            callable.key
                        ))),
                    }
                }
                WasmHostDispatch::RuntimeCallback(host_dispatch) => {
                    let key_js = JsValue::from(callable.key.get());
                    if frame.is_some() {
                        host_dispatch.call1(&JsValue::NULL, &args_js.into())
                    } else {
                        host_dispatch.call3(&JsValue::NULL, &key_js, &call_id_js, &args_js.into())
                    }
                }
            };

            if dispatched.is_ok() {
                if let Some(frame) = frame.as_mut() {
                    frame.handoff();
                }
                encoded_args.0 = None;
            }
            if let Err(error) = dispatched {
                let execution = EXECUTIONS.with(|cell| cell.borrow_mut().remove(&call_id));
                drop(execution);
                let popped = IN_FLIGHT.with(|cell| cell.borrow_mut().remove(&call_id));
                if let Some(in_flight) = popped {
                    let message = error.as_string().unwrap_or_else(|| format!("{error:?}"));
                    in_flight.completion.complete(Err(OpError::new(
                        in_flight.operation,
                        sys_types::VmInternalError::BridgeFailure {
                            message: format!("host_dispatch JS callback threw: {message}"),
                        },
                    )));
                }
            }

            if sync_mode {
                let pending = IN_FLIGHT.with(|cell| cell.borrow_mut().remove(&call_id));
                if let Some(in_flight) = pending {
                    in_flight.completion.complete(Err(OpError::new(
                        in_flight.operation,
                        web_sync_failure(
                            in_flight.operation,
                            "because its JavaScript adapter did not complete reentrantly",
                        ),
                    )));
                }
            }
        }

        drain_pending_unvalidated(result, call_id, inserted)
    }
}

impl io::IoNamespaceHost for WasmHost {
    fn _call_host_value(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        handle: BexExternalValue,
        args: Vec<BexExternalValue>,
        _type_arg_0: ::sys_types::SapTy,
        _type_arg_1: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<BexExternalValue> {
        let host_arc = match handle {
            BexExternalValue::HostValue(arc) => arc,
            other => {
                return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                    message: format!("expected HostValue, got {other:?}"),
                });
            }
        };

        let mut pack = args.into_iter();
        let positional = match pack.next() {
            Some(BexExternalValue::Array { items, .. }) => items,
            other => {
                return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                    message: format!(
                        "host-call args pack[0] must be the positional array, got {other:?}"
                    ),
                });
            }
        };
        let optional = match pack.next() {
            Some(BexExternalValue::Map { entries, .. }) => entries,
            other => {
                return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                    message: format!(
                        "host-call args pack[1] must be the optional map, got {other:?}"
                    ),
                });
            }
        };
        self.call_registered_callable_with_context(
            SysOp::BamlHostCallHostValue,
            &host_arc,
            &positional,
            &optional,
            Some(ctx),
        )
    }
}

fn drain_pending_unvalidated(
    completion: sys_types::HostCompletion,
    call_id: u32,
    install_guard: bool,
) -> SysOpOutput<BexExternalValue> {
    let guard = install_guard.then_some(WasmInflightGuard { call_id });
    SysOpOutput::Async(Box::pin(crate::send_wrapper::SendFuture(async move {
        let _guard = guard;
        Ok(completion.await?)
    })))
}

#[cfg(test)]
mod tests {

    use std::collections::HashSet;

    use bridge_ctypes::baml_bridge::cffi::{
        HostCallCompletion, InboundValue, host_call_completion::Outcome,
        inbound_value::Value as InboundVariant,
    };

    use super::*;

    fn returned_null() -> Vec<u8> {
        HostCallCompletion {
            outcome: Some(Outcome::Returned(InboundValue::default())),
        }
        .encode_to_vec()
    }

    fn insert_pending_call() -> (u32, sys_types::HostCompletion) {
        let call_id = next_call_id();
        let (result, completion) = CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        assert!(insert_in_flight(
            call_id,
            SysOp::BamlHostCallHostValue,
            completion
        ));
        (call_id, result)
    }

    #[test]
    fn minted_keys_are_unique() {
        let mut seen = HashSet::new();
        for _ in 0..1000 {
            let k = mint_host_value_key();
            assert_ne!(k, 0, "the reserved key 0 was minted");
            assert!(seen.insert(k), "minted key {k} was handed out twice");
        }
    }

    #[test]
    fn next_call_id_is_unique_and_nonzero() {
        let mut seen = HashSet::new();
        for _ in 0..1000 {
            let id = next_call_id();
            assert_ne!(id, 0, "minted call id must never be the reserved 0");
            assert!(seen.insert(id), "minted call id {id} was handed out twice");
        }
    }

    #[test]
    fn complete_host_call_resolves_only_the_matching_id() {
        let id_a = next_call_id();
        let id_b = next_call_id();
        let (result_a, completion_a) = CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        let (result_b, completion_b) = CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        IN_FLIGHT.with(|cell| {
            let mut t = cell.borrow_mut();
            t.insert(
                id_a,
                InFlightHostCall {
                    operation: SysOp::BamlHostCallHostValue,
                    completion: completion_a,
                },
            );
            t.insert(
                id_b,
                InFlightHostCall {
                    operation: SysOp::BamlHostCallHostValue,
                    completion: completion_b,
                },
            );
        });

        let fut_a = result_a;
        let mut fut_b = result_b;

        complete_host_call(id_a, &returned_null());

        let a = futures::executor::block_on(fut_a).expect("A completes successfully");
        assert!(matches!(a, BexExternalValue::Null), "A resolved with Null");
        IN_FLIGHT.with(|cell| {
            assert!(
                cell.borrow().contains_key(&id_b),
                "completing A must not touch B's in-flight entry"
            );
            assert!(
                !cell.borrow().contains_key(&id_a),
                "A's entry must be removed once completed"
            );
        });

        complete_host_call(u32::MAX, &returned_null());

        let waker = futures::task::noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(
            std::future::Future::poll(std::pin::Pin::new(&mut fut_b), &mut cx).is_pending(),
            "B must remain pending until its own id is completed"
        );

        complete_host_call(id_b, &returned_null());
        let b = futures::executor::block_on(fut_b).expect("B completes successfully");
        assert!(matches!(b, BexExternalValue::Null), "B resolved with Null");
    }

    #[test]
    fn guard_drop_evicts_in_flight_entry_on_cancel() {
        let call_id = next_call_id();
        let (result, completion) = CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        assert!(
            insert_in_flight(call_id, SysOp::BamlHostCallHostValue, completion),
            "fresh id must insert cleanly"
        );
        assert!(
            IN_FLIGHT.with(|c| c.borrow().contains_key(&call_id)),
            "entry must be present after insert"
        );

        let SysOpOutput::Async(fut) = drain_pending_unvalidated(result, call_id, true) else {
            panic!("pending() must yield an async output");
        };

        drop(fut);

        assert!(
            !IN_FLIGHT.with(|c| c.borrow().contains_key(&call_id)),
            "guard drop on cancel must evict the in-flight entry (no leak)"
        );
    }

    #[test]
    fn guard_drop_after_normal_completion_is_noop() {
        let call_id = next_call_id();
        let (result, completion) = CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        assert!(
            insert_in_flight(call_id, SysOp::BamlHostCallHostValue, completion),
            "fresh id must insert cleanly"
        );

        let SysOpOutput::Async(fut) = drain_pending_unvalidated(result, call_id, true) else {
            panic!("pending() must yield an async output");
        };

        complete_host_call(call_id, &returned_null());
        assert!(
            !IN_FLIGHT.with(|c| c.borrow().contains_key(&call_id)),
            "completion must remove the in-flight entry"
        );

        let value = futures::executor::block_on(fut).expect("completes successfully");
        assert!(matches!(value, BexExternalValue::Null));
        assert!(
            !IN_FLIGHT.with(|c| c.borrow().contains_key(&call_id)),
            "entry stays removed after the future (and its guard) is dropped"
        );
    }

    #[test]
    fn malformed_completion_is_bridge_failure_and_removes_entry() {
        let (call_id, result) = insert_pending_call();
        complete_host_call(call_id, &[0xff]);
        assert!(!IN_FLIGHT.with(|cell| cell.borrow().contains_key(&call_id)));

        let future = result;
        let error = futures::executor::block_on(future).expect_err("malformed bytes must fail");
        assert!(matches!(
            error.payload,
            sys_types::OpErrorPayload::Vm(sys_types::VmRustFnError::InternalError(
                sys_types::VmInternalError::BridgeFailure { .. }
            ))
        ));
    }

    #[test]
    fn a_completion_with_no_outcome_is_bridge_failure_and_removes_entry() {
        let (call_id, result) = insert_pending_call();
        assert!(complete_host_call(call_id, &[]));
        assert!(!IN_FLIGHT.with(|cell| cell.borrow().contains_key(&call_id)));

        let future = result;
        let error = futures::executor::block_on(future).expect_err("no outcome must fail");
        assert!(matches!(
            error.payload,
            sys_types::OpErrorPayload::Vm(sys_types::VmRustFnError::InternalError(
                sys_types::VmInternalError::BridgeFailure { .. }
            ))
        ));
    }

    #[test]
    fn colliding_call_id_is_bridge_failure_without_replacing_live_call() {
        let call_id = next_call_id();
        let (first_result, first_completion) =
            CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        assert!(insert_in_flight(
            call_id,
            SysOp::BamlHostCallHostValue,
            first_completion
        ));

        let (second_result, second_completion) =
            CompletionHandle::pending(SysOp::BamlHostCallHostValue);
        assert!(!insert_in_flight(
            call_id,
            SysOp::BamlHostCallHostValue,
            second_completion
        ));
        assert!(IN_FLIGHT.with(|cell| cell.borrow().contains_key(&call_id)));

        let second_future = second_result;
        let error = futures::executor::block_on(second_future)
            .expect_err("colliding call id must fail the new call");
        assert!(matches!(
            error.payload,
            sys_types::OpErrorPayload::Vm(sys_types::VmRustFnError::InternalError(
                sys_types::VmInternalError::BridgeFailure { .. }
            ))
        ));

        assert!(complete_host_call(call_id, &returned_null()));
        let first_future = first_result;
        let value = futures::executor::block_on(first_future)
            .expect("the original live call must remain completable");
        assert!(matches!(value, BexExternalValue::Null));
    }

    #[test]
    fn structured_user_error_removes_entry() {
        let (call_id, result) = insert_pending_call();
        let payload = HostCallCompletion {
            outcome: Some(Outcome::Thrown(InboundValue {
                value_type: None,
                value: Some(InboundVariant::StringValue("boom".to_string())),
            })),
        }
        .encode_to_vec();
        complete_host_call(call_id, &payload);
        assert!(!IN_FLIGHT.with(|cell| cell.borrow().contains_key(&call_id)));

        let future = result;
        let error = futures::executor::block_on(future).expect_err("throw must fail the sysop");
        assert!(matches!(
            error.payload,
            sys_types::OpErrorPayload::Host(sys_types::HostOutcome::Thrown(ref value))
                if matches!(value.as_ref(), BexExternalValue::String(value) if value.as_str() == "boom")
        ));
    }

    #[test]
    fn duplicate_completion_is_a_noop_after_first_removal() {
        let (call_id, result) = insert_pending_call();
        complete_host_call(call_id, &returned_null());
        complete_host_call(call_id, &[0xff]);
        assert!(!IN_FLIGHT.with(|cell| cell.borrow().contains_key(&call_id)));

        let future = result;
        let value = futures::executor::block_on(future).expect("first completion wins");
        assert!(matches!(value, BexExternalValue::Null));
    }
}
