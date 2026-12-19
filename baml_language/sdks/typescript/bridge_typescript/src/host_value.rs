use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

use bridge_ctypes::{
    HostKey, Released,
    baml_bridge::cffi::{BamlHandleType, BamlToHostCall, HostCallCompletion},
};
use bridge_encode::{Completion, Encoded};
use napi::{
    Env, Status,
    bindgen_prelude::{Buffer, External, FnArgs, Function, Unknown},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;
use prost::Message;
use sys_native::{OpError, SysOp, VmInternalError};

use crate::handle::HandleKey;

static SYNC_CALLS: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Mutex::default);

pub(crate) struct SyncCallGuard(u64);

impl SyncCallGuard {
    pub(crate) fn new(call_id: u64) -> Self {
        SYNC_CALLS.lock().unwrap().insert(call_id);
        Self(call_id)
    }
}

impl Drop for SyncCallGuard {
    fn drop(&mut self) {
        SYNC_CALLS.lock().unwrap().remove(&self.0);
    }
}

#[napi(js_name = "_getHostCallOrigin")]
pub fn get_host_call_origin(call_id: u32) -> Option<String> {
    sys_native::host_dispatch::origin_call_id(call_id).map(|origin| origin.0.to_string())
}

#[derive(Clone)]
pub struct HostExecutionLease(Arc<Mutex<HostExecutionState>>);

struct HostExecutionState {
    call_id: u32,
    args: Option<Vec<u8>>,
    frame: Option<bridge_ctypes::OwnedHostInvocation>,
    execution: Option<sys_native::host_dispatch::HostExecutionGuard>,
}

impl HostExecutionLease {
    fn finish(&self) {
        let (args, frame, execution) = {
            let mut state = self.0.lock().unwrap();
            (
                state.args.take(),
                state.frame.take(),
                state.execution.take(),
            )
        };
        if let Some(args) = args {
            discard_host_call_args(&args);
        }
        drop((frame, execution));
    }
}

impl Drop for HostExecutionState {
    fn drop(&mut self) {
        if let Some(args) = self.args.take() {
            discard_host_call_args(&args);
        }
    }
}

#[napi(
    js_name = "_startHostCallExecution",
    ts_args_type = "execution: object"
)]
pub fn start_host_call_execution(execution: &External<HostExecutionLease>) -> Option<String> {
    let mut state = execution.0.lock().unwrap();
    let origin = sys_native::host_dispatch::start_execution(state.call_id)?;
    state.args = None;
    Some(origin.0.to_string())
}

#[napi(js_name = "_hostInvocationFrame", ts_args_type = "execution: object")]
pub fn host_invocation_frame(
    execution: &External<HostExecutionLease>,
) -> napi::Result<(crate::handle::BamlHandle, Buffer)> {
    let state = execution.0.lock().unwrap();
    let frame = state
        .frame
        .as_ref()
        .ok_or_else(|| napi::Error::from_reason("callback already exited"))?;
    let key = crate::handle::handle_clone(frame.0.effective_state, "callback invocation capture")?;
    let invocation =
        crate::handle::BamlHandle::from_parts(key, BamlHandleType::InvocationState as i32);
    let cancel = bridge_cffi::control_projection::clone_outbound(
        frame
            .0
            .cancel
            .as_ref()
            .ok_or_else(|| napi::Error::from_reason("callback has no effective token"))?,
    )
    .map_err(crate::errors::bridge_error_to_napi)?;
    Ok((invocation, cancel.encode_to_vec().into()))
}

#[napi(
    js_name = "_finishHostCallExecution",
    ts_args_type = "execution: object"
)]
pub fn finish_host_call_execution(execution: &External<HostExecutionLease>) {
    execution.finish();
}

fn discard_host_call_args(args: &[u8]) {
    if let Ok(call) = BamlToHostCall::decode(args) {
        for arg in call.args {
            if let Some(value) = arg.value {
                bridge_ctypes::release_outbound_references(value);
            }
        }
    }
    bex_project::host_release_dispatch::drain();
}

#[napi(js_name = "_discardHostCallArgs")]
pub fn discard_host_call_args_from_js(args: Buffer) {
    discard_host_call_args(&args);
}

pub(crate) type DispatchArgs = FnArgs<(u32, Buffer, External<HostExecutionLease>)>;

type DispatchTsfn =
    ThreadsafeFunction<DispatchArgs, (), DispatchArgs, Status, false, false, DISPATCH_QUEUE_SIZE>;

const DISPATCH_QUEUE_SIZE: usize = 1024;

struct Registered {
    tsfn: Arc<DispatchTsfn>,
    signature: Option<bex_project::WireTy>,
}

static REGISTRY: LazyLock<bridge_ctypes::HostValueRegistry<Registered>> =
    LazyLock::new(bridge_ctypes::HostValueRegistry::default);

static CALLBACK_SIGNATURES: LazyLock<Mutex<HashMap<u32, Option<bex_project::WireTy>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn take_callback_signature(call_id: u32) -> Option<bex_project::WireTy> {
    CALLBACK_SIGNATURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&call_id)
        .flatten()
}

pub(crate) fn register_callable(
    callable: Function<'_, DispatchArgs, ()>,
    marker: Option<std::sync::Arc<bex_project::HostMarker>>,
    signature: bex_project::WireTy,
) -> napi::Result<HostKey> {
    let descriptor =
        bridge_cffi::host_instrumentation::registration_marker(marker.as_ref(), "typescript");
    let tsfn: DispatchTsfn = callable
        .build_threadsafe_function()
        .callee_handled::<false>()
        .weak::<false>()
        .max_queue_size::<DISPATCH_QUEUE_SIZE>()
        .build()?;
    let key = REGISTRY.insert(Registered {
        tsfn: Arc::new(tsfn),
        signature: Some(signature),
    });
    bex_project::HostValueArc::register_annotation(key, descriptor);
    Ok(key)
}

#[napi(js_name = "completeHostCallValue")]
pub fn complete_host_call_value(
    env: Env,
    call_id: u32,
    value: Unknown<'_>,
) -> napi::Result<String> {
    let ret = match take_callback_signature(call_id) {
        Some(bex_project::WireTy::Function { ret, .. }) => *ret,
        Some(_) | None => bex_project::WireTy::Unknown,
    };
    let completion = crate::encode::encode_result(&env, value, &ret);
    let outcome = match &completion {
        Completion::Wire(_) => "ok",
        Completion::HostError(_)
        | Completion::ContractViolation(_)
        | Completion::BridgeFailure(_) => "error",
    };
    let wire = completion.into_wire(Encoded::Returned)?;
    complete(call_id, &wire);
    Ok(outcome.to_string())
}

#[napi(js_name = "completeHostCallThrow")]
pub fn complete_host_call_throw(
    env: Env,
    call_id: u32,
    value: Unknown<'_>,
    is_panic: bool,
) -> napi::Result<()> {
    let signature = take_callback_signature(call_id);
    let throws = match signature {
        _ if is_panic => bex_project::WireTy::Unknown,
        Some(bex_project::WireTy::Function { throws, .. }) => *throws,
        Some(_) | None => bex_project::WireTy::Unknown,
    };
    let wire = crate::encode::encode_result(&env, value, &throws).into_wire(Encoded::Thrown)?;
    complete(call_id, &wire);
    Ok(())
}

#[napi(js_name = "completeHostCallRaised")]
pub fn complete_host_call_raised(
    call_id: u32,
    class_name: String,
    message: String,
    stack: Option<String>,
    handle: HandleKey,
) -> napi::Result<()> {
    drop(take_callback_signature(call_id));
    let handle = HostKey::new(handle.to_u64()).ok_or_else(|| {
        napi::Error::new(
            Status::InvalidArg,
            "a raised error must be registered first",
        )
    })?;
    complete(
        call_id,
        &bridge_encode::raised(message, class_name, "nodejs", stack, handle),
    );
    Ok(())
}

#[napi(js_name = "completeHostCallBridgeFailure")]
pub fn complete_host_call_bridge_failure(call_id: u32, message: String) {
    drop(take_callback_signature(call_id));
    complete(call_id, &bridge_encode::bridge_failure(message));
}

fn complete(call_id: u32, completion: &HostCallCompletion) {
    let bytes = completion.encode_to_vec();
    bridge_cffi::complete_host_call(call_id, bytes.as_ptr() as *const i8, bytes.len());
}

pub(crate) fn send_again(key: HostKey) -> napi::Result<()> {
    REGISTRY
        .send_again(key)
        .map_err(|dead| napi::Error::new(Status::InvalidArg, dead.to_string()))
}

pub(crate) fn release(key: HostKey, count: u64) {
    match REGISTRY.release(key, count) {
        Released::Held => {}
        Released::Last(Some(registered)) => {
            bex_project::HostValueArc::discard_annotation(key);
            drop(registered);
        }
        Released::Last(None) => forget_opaque(key),
        Released::Unknown => {
            log::warn!("host value {key} released {count} more time(s) than it was sent");
        }
    }
}

fn forget_opaque(key: HostKey) {
    let Some(tsfn) = HOST_VALUE_RELEASE_CALLBACK.get() else {
        return;
    };
    let status = tsfn.call(
        HandleKey::from_u64(key.get()),
        ThreadsafeFunctionCallMode::NonBlocking,
    );
    if status != Status::Ok {
        log::warn!(
            "host-value-release tsfn returned {status:?} for key {key}; \
             TS-side map entry will leak",
        );
    }
}

pub extern "C" fn host_release_callback(host_value_key: u64, count: u64) {
    match HostKey::new(host_value_key) {
        Some(key) => release(key, count),
        None => log::warn!("host value release for the reserved key 0"),
    }
}

#[napi(js_name = "releaseHostValueKey")]
pub fn release_host_value_key(key: HandleKey) {
    match HostKey::new(key.to_u64()) {
        Some(key) => release(key, 1),
        None => log::warn!("host value release for the reserved key 0"),
    }
}

#[napi(js_name = "_hostValueCount")]
pub fn host_value_count() -> u32 {
    u32::try_from(REGISTRY.len()).unwrap_or(u32::MAX)
}

#[napi(js_name = "_hostValueRegistered")]
pub fn host_value_registered(key: HandleKey) -> bool {
    HostKey::new(key.to_u64()).is_some_and(|key| REGISTRY.contains(key))
}

type HostValueReleaseTsfn = ThreadsafeFunction<
    HandleKey,
    (),
    HandleKey,
    Status,
    false,
    true,
    HOST_VALUE_RELEASE_QUEUE_SIZE,
>;

const HOST_VALUE_RELEASE_QUEUE_SIZE: usize = 4096;

static HOST_VALUE_RELEASE_CALLBACK: OnceLock<Arc<HostValueReleaseTsfn>> = OnceLock::new();

#[napi(js_name = "mintHostValueKey")]
pub fn mint_host_value_key() -> HandleKey {
    HandleKey::from_u64(REGISTRY.mint_key().get())
}

#[napi(ts_args_type = "callback: (key: HandleKey) => void")]
pub fn register_host_value_release_callback(
    callback: Function<'_, HandleKey, ()>,
) -> napi::Result<()> {
    let tsfn: HostValueReleaseTsfn = callback
        .build_threadsafe_function()
        .callee_handled::<false>()
        .weak::<true>()
        .max_queue_size::<HOST_VALUE_RELEASE_QUEUE_SIZE>()
        .build()?;
    let _ = HOST_VALUE_RELEASE_CALLBACK.set(Arc::new(tsfn));
    Ok(())
}

#[expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI entry point: pointer validity is the caller's contract, documented \
              alongside the registered HostDispatchFn signature in bridge_cffi"
)]
pub extern "C" fn host_dispatch_callback(request: *const u8, length: usize) {
    if request.is_null() || length > isize::MAX as usize {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(request, length) };
    let frame = match bridge_cffi::invocation_protocol::decode_host_invocation(bytes) {
        Ok(frame) => bridge_ctypes::OwnedHostInvocation(frame),
        Err(_) => return,
    };
    let host_value_key = frame.0.host_value_key;
    let call_id = frame.0.callback_id;
    let application_args = frame.0.application_args.clone();
    dispatch_host_callable(
        host_value_key,
        call_id,
        application_args.as_ptr(),
        application_args.len(),
        frame,
    );
}

fn dispatch_host_callable(
    host_value_key: u64,
    call_id: u32,
    args: *const u8,
    length: usize,
    frame: bridge_ctypes::OwnedHostInvocation,
) {
    let Some(origin) = sys_native::host_dispatch::origin_call_id(call_id) else {
        if !args.is_null() {
            discard_host_call_args(unsafe { std::slice::from_raw_parts(args, length) });
        }
        sys_native::host_dispatch::finish_abi_execution(call_id);
        return;
    };
    let is_sync = SYNC_CALLS.lock().unwrap().contains(&origin.0);
    if is_sync {
        if !args.is_null() {
            discard_host_call_args(unsafe { std::slice::from_raw_parts(args, length) });
        }
        sys_native::host_dispatch::complete_with_error(
            call_id,
            OpError::new(
                SysOp::BamlHostCallHostValue,
                VmInternalError::BridgeFailure {
                    message: "host callables are only supported on the async call path; \
                              use the async API instead of synchronously invoking a \
                              returned closure that retains a host callback"
                        .to_string(),
                },
            ),
        );
        return;
    }
    let Some(execution) = sys_native::host_dispatch::retain_execution(call_id) else {
        if !args.is_null() {
            discard_host_call_args(unsafe { std::slice::from_raw_parts(args, length) });
        }
        sys_native::host_dispatch::finish_abi_execution(call_id);
        return;
    };

    let bytes: Vec<u8> = if length == 0 || args.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(args, length) }.to_vec()
    };

    let tsfn: Option<Arc<DispatchTsfn>> = HostKey::new(host_value_key).and_then(|key| {
        REGISTRY.with(key, |entry| {
            CALLBACK_SIGNATURES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(call_id, entry.signature.clone());
            Arc::clone(&entry.tsfn)
        })
    });
    let Some(tsfn) = tsfn else {
        discard_host_call_args(&bytes);
        send_dispatch_error_no_callable(call_id, host_value_key);
        return;
    };

    let execution = HostExecutionLease(Arc::new(Mutex::new(HostExecutionState {
        call_id,
        args: Some(bytes.clone()),
        frame: Some(frame),
        execution: Some(execution),
    })));
    let status = tsfn.call(
        FnArgs::from((
            call_id,
            Buffer::from(bytes),
            External::new(execution.clone()),
        )),
        ThreadsafeFunctionCallMode::NonBlocking,
    );
    if status != Status::Ok {
        send_dispatch_error_tsfn_status(call_id, status);
        execution.finish();
    }
}

fn send_dispatch_error_no_callable(call_id: u32, host_value_key: u64) {
    drop(take_callback_signature(call_id));
    sys_native::host_dispatch::complete_with_error(
        call_id,
        OpError::new(
            SysOp::BamlHostCallHostValue,
            VmInternalError::BridgeFailure {
                message: format!("no host callable registered for key {host_value_key}"),
            },
        ),
    );
}

fn send_dispatch_error_tsfn_status(call_id: u32, status: Status) {
    drop(take_callback_signature(call_id));
    sys_native::host_dispatch::complete_with_error(
        call_id,
        OpError::new(
            SysOp::BamlHostCallHostValue,
            VmInternalError::BridgeFailure {
                message: format!("threadsafe_function call failed with status {status:?}"),
            },
        ),
    );
}

#[napi(
    js_name = "_hostCaptureRequested",
    ts_args_type = "execution: object, outcome: string"
)]
pub fn host_capture_requested(execution: &External<HostExecutionLease>, outcome: String) -> bool {
    let id = execution.0.lock().unwrap().call_id;
    let outcome = if outcome == "ok" {
        btel_types::InvocationOutcome::Ok
    } else {
        btel_types::InvocationOutcome::Errored
    };
    bridge_cffi::host_instrumentation::callback(id).is_some_and(|owner| owner.wants_value(outcome))
}

#[napi(
    js_name = "_recordHostCallResult",
    ts_args_type = "execution: object, outcome: string, value?: string"
)]
pub fn record_host_call_result(
    execution: &External<HostExecutionLease>,
    outcome: String,
    value: Option<String>,
) {
    let id = execution.0.lock().unwrap().call_id;
    let outcome = match outcome.as_str() {
        "ok" => btel_types::InvocationOutcome::Ok,
        "cancelled" => btel_types::InvocationOutcome::Cancelled,
        _ => btel_types::InvocationOutcome::Errored,
    };
    if let Some(owner) = bridge_cffi::host_instrumentation::callback(id) {
        let value = value
            .filter(|_| owner.wants_value(outcome))
            .map(|value| crate::host_instrumentation::capture(&value));
        owner.observe(outcome, value);
    }
}
