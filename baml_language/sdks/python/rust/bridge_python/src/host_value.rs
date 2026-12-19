use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, PoisonError},
};

use bridge_cffi::complete_host_call;
use bridge_ctypes::{
    HostKey, Released, TableKey, WireHandle,
    baml_bridge::cffi::{
        BamlHandleType, BamlOutboundValue, BamlToHostCall, HostCallCompletion,
        baml_outbound_value::Value as OutboundValue,
    },
};
use bridge_encode::{BridgeFault, Completion, Encoded};
use prost::Message;
use pyo3::{
    Bound, Py, PyAny, PyResult, Python,
    prelude::*,
    types::{PyAnyMethods, PyDict, PyModule, PyTuple},
};
use pyo3_stub_gen::derive::gen_stub_pyfunction;

struct Registered {
    object: Py<PyAny>,
    signature: Option<bex_project::WireTy>,
}

static REGISTRY: LazyLock<bridge_ctypes::HostValueRegistry<Registered>> =
    LazyLock::new(bridge_ctypes::HostValueRegistry::default);

static CALLBACK_SIGNATURES: LazyLock<Mutex<HashMap<u32, Option<bex_project::WireTy>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn take_callback_signature(call_id: u32) -> Option<bex_project::WireTy> {
    CALLBACK_SIGNATURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&call_id)
        .flatten()
}

pub(crate) fn register_callable(
    callable: Py<PyAny>,
    marker: Option<std::sync::Arc<bex_project::HostMarker>>,
    signature: bex_project::WireTy,
) -> PyResult<HostKey> {
    let descriptor =
        bridge_cffi::host_instrumentation::registration_marker(marker.as_ref(), "python");
    let key = REGISTRY.insert(Registered {
        object: callable,
        signature: Some(signature),
    });
    bex_project::HostValueArc::register_annotation(key, descriptor);
    Ok(key)
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _host_value_registry_len() -> usize {
    REGISTRY.len()
}

fn register_host_opaque(value: Py<PyAny>) -> HostKey {
    REGISTRY.insert(Registered {
        object: value,
        signature: None,
    })
}

pub(crate) fn send_again(key: HostKey) -> PyResult<()> {
    REGISTRY
        .send_again(key)
        .map_err(|dead| pyo3::exceptions::PyRuntimeError::new_err(dead.to_string()))
}

pub(crate) fn release(key: HostKey, count: u64) {
    match REGISTRY.release(key, count) {
        Released::Held => {}
        Released::Last(entry) => {
            bex_project::HostValueArc::discard_annotation(key);
            if let Some(entry) = entry {
                Python::attach(|_py| drop(entry));
            }
        }
        Released::Unknown => {
            log::warn!("released {count} reference(s) to unregistered host value {key}");
        }
    }
}

pub extern "C" fn host_release_callback(host_value_key: u64, count: u64) {
    match HostKey::new(host_value_key) {
        Some(key) => release(key, count),
        None => log::warn!("released {count} reference(s) to host value key 0"),
    }
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn lookup_host_value(
    py: Python<'_>,
    handle: &crate::py_handle::BamlPyHandle,
) -> Option<Py<PyAny>> {
    let WireHandle::Host(key, _) = handle.wire_handle().ok()? else {
        return None;
    };
    REGISTRY.with(key, |entry| entry.object.clone_ref(py))
}

#[pyo3::pyclass]
pub(crate) struct HostExecutionLease {
    call_id: u32,
    args: Option<Vec<u8>>,
    frame: Option<Box<bridge_ctypes::OwnedHostInvocation>>,
    execution: Option<sys_native::host_dispatch::HostExecutionGuard>,
}

impl HostExecutionLease {
    fn new(
        call_id: u32,
        args: Vec<u8>,
        frame: bridge_ctypes::OwnedHostInvocation,
        execution: sys_native::host_dispatch::HostExecutionGuard,
    ) -> Self {
        Self {
            call_id,
            args: Some(args),
            frame: Some(Box::new(frame)),
            execution: Some(execution),
        }
    }
}

#[pyo3::pymethods]
impl HostExecutionLease {
    fn start(&mut self) -> bool {
        if sys_native::host_dispatch::start_execution(self.call_id).is_none() {
            return false;
        }
        self.args = None;
        true
    }

    fn frame(&self) -> PyResult<(crate::py_handle::BamlPyHandle, Vec<u8>)> {
        let frame = self
            .frame
            .as_ref()
            .ok_or_else(|| pyo3::exceptions::PyRuntimeError::new_err("callback already exited"))?;
        let key =
            crate::py_handle::handle_clone(frame.0.effective_state, "callback invocation capture")?;
        let state =
            crate::py_handle::BamlPyHandle::new(key, BamlHandleType::InvocationState as u64);
        let cancel = frame.0.cancel.as_ref().ok_or_else(|| {
            pyo3::exceptions::PyRuntimeError::new_err(
                "callback has no effective cancellation token",
            )
        })?;
        Ok((
            state,
            bridge_cffi::control_projection::clone_outbound(cancel)
                .map_err(crate::errors::bridge_error_to_sdk_panic)?
                .encode_to_vec(),
        ))
    }

    fn finish(&mut self) {
        if let Some(args) = self.args.take() {
            discard_host_call_args(&args);
        }
        drop(self.frame.take());
        drop(self.execution.take());
    }
}

impl Drop for HostExecutionLease {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(crate) extern "C" fn host_dispatch_callback(request: *const u8, length: usize) {
    if request.is_null() || length > isize::MAX as usize {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(request, length) };
    let frame = match bridge_cffi::invocation_protocol::decode_host_invocation(bytes) {
        Ok(frame) => bridge_ctypes::OwnedHostInvocation(frame),
        Err(_) => return,
    };
    let call_id = frame.0.callback_id;
    let key = frame.0.host_value_key;
    let args = frame.0.application_args.clone();
    catch_dispatch_panic(call_id, || {
        dispatch_host_callable(key, call_id, args.as_ptr(), args.len(), frame)
    });
}

fn dispatch_host_callable(
    host_value_key: u64,
    call_id: u32,
    args: *const u8,
    length: usize,
    frame: bridge_ctypes::OwnedHostInvocation,
) {
    let bytes: Vec<u8> = if length == 0 || args.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(args, length) }.to_vec()
    };

    let Some(execution) = sys_native::host_dispatch::retain_execution(call_id) else {
        discard_host_call_args(&bytes);
        sys_native::host_dispatch::finish_abi_execution(call_id);
        return;
    };

    let registered = Python::attach(|py| {
        HostKey::new(host_value_key).and_then(|key| {
            REGISTRY.with(key, |entry| {
                (entry.object.clone_ref(py), entry.signature.clone())
            })
        })
    });
    let callable: Py<PyAny> = match registered {
        Some((callable, signature)) => {
            CALLBACK_SIGNATURES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(call_id, signature);
            callable
        }
        None => {
            let message = format!("no host callable registered for key {host_value_key}");
            discard_host_call_args(&bytes);
            send_dispatch_bridge_failure(call_id, message);
            return;
        }
    };

    crate::callback_dispatch::route(crate::callback_dispatch::Dispatch {
        callable,
        call_id,
        execution: HostExecutionLease::new(call_id, bytes.clone(), frame, execution),
        args: bytes,
    });
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

pub(crate) fn dispatch_sync(dispatch: crate::callback_dispatch::Dispatch) {
    let call_id = dispatch.call_id;
    let mut execution = Some(dispatch.execution);
    if !execution.as_mut().unwrap().start() {
        drop(take_callback_signature(call_id));
        return;
    }
    catch_dispatch_panic(call_id, || {
        let result = Python::attach(|py| -> PyResult<()> {
            let frame = execution.as_ref().unwrap().frame()?;
            let value = PyModule::import(py, "baml_bridge._dispatch")?
                .getattr("_invoke_with_frame")?
                .call1((dispatch.callable, dispatch.args, frame))?
                .unbind();
            let is_coroutine: bool = PyModule::import(py, "asyncio")?
                .getattr("iscoroutine")?
                .call1((value.bind(py),))?
                .extract()?;
            if !is_coroutine {
                complete_with_value(py, call_id, value.bind(py));
                return Ok(());
            }
            let context = PyModule::import(py, "contextvars")?
                .getattr("copy_context")?
                .call0()?
                .unbind();
            let rt = bridge_cffi::get_tokio_runtime()
                .map_err(crate::errors::bridge_error_to_sdk_panic)?;
            let execution = execution.take();
            rt.spawn_blocking(move || {
                let _execution = execution;
                catch_dispatch_panic(call_id, || {
                    let result = Python::attach(|py| -> PyResult<()> {
                        let runner = PyModule::import(py, "baml_bridge._dispatch")?
                            .getattr("_run_sync_coroutine")?;
                        let value = context
                            .bind(py)
                            .call_method1("run", (runner, call_id, value.bind(py)))?
                            .unbind();
                        complete_with_value(py, call_id, value.bind(py));
                        Ok(())
                    });
                    complete_dispatch_result(call_id, result);
                })
            });
            Ok(())
        });
        complete_dispatch_result(call_id, result);
    });
}

fn catch_dispatch_panic(call_id: u32, action: impl FnOnce()) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)) {
        send_dispatch_bridge_failure(
            call_id,
            format!("host callable dispatch panicked: {}", panic_message(&panic)),
        );
    }
}

fn complete_dispatch_result(call_id: u32, result: PyResult<()>) {
    if let Err(error) = result {
        Python::attach(|py| send_dispatch_error_from_pyerr(call_id, py, &error));
    }
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _invoke_host_callable(
    py: Python<'_>,
    callable: Py<PyAny>,
    args: Vec<u8>,
) -> PyResult<Py<PyAny>> {
    let (positional, kwargs) = decode_args(py, &args)?;
    callable.call(py, &positional, Some(&kwargs))
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _register_host_call_execution(
    py: Python<'_>,
    call_id: u32,
    event_loop: Py<PyAny>,
) -> PyResult<bool> {
    let cancel = PyModule::import(py, "baml_bridge._dispatch")?
        .getattr("_cancel_dispatch")?
        .unbind();
    Ok(sys_native::host_dispatch::set_cancellation_hook(
        call_id,
        move || {
            catch_dispatch_panic(call_id, || {
                Python::attach(|py| {
                    if let Err(error) = event_loop
                        .bind(py)
                        .call_method1("call_soon_threadsafe", (cancel.bind(py), call_id))
                    {
                        log::warn!("could not cancel Python host call {call_id}: {error}");
                    }
                });
            });
        },
    ))
}

pub(crate) fn discard_host_call_args(args: &[u8]) {
    fn discard(value: BamlOutboundValue) {
        match value.value {
            Some(OutboundValue::HandleValue(handle)) => {
                let owned = match WireHandle::try_from(&handle) {
                    Ok(WireHandle::Engine(key)) => Some(key),
                    Ok(WireHandle::Host(..)) => TableKey::new(handle.pin),
                    Err(_) => None,
                };
                if let Some(key) = owned {
                    let _ = bridge_cffi::handle_cffi::release_handle(key.get());
                }
            }
            Some(OutboundValue::ListValue(list)) => {
                for value in list.items {
                    discard(value);
                }
            }
            Some(OutboundValue::TupleValue(tuple)) => {
                for value in tuple.items {
                    discard(value);
                }
            }
            Some(OutboundValue::MapValue(map)) => {
                for entry in map.entries {
                    if let Some(value) = entry.value {
                        discard(value);
                    }
                }
            }
            Some(OutboundValue::ClassValue(class)) => {
                for field in class.fields {
                    if let Some(value) = field.value {
                        discard(value);
                    }
                }
            }
            Some(OutboundValue::UnionVariantValue(union)) => {
                if let Some(value) = union.value {
                    discard(*value);
                }
            }
            _ => {}
        }
    }
    if let Ok(call) = BamlToHostCall::decode(args) {
        for arg in call.args {
            if let Some(value) = arg.value {
                discard(value);
            }
        }
    }
    bex_project::host_release_dispatch::drain();
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _discard_host_call_args(args: Vec<u8>) {
    discard_host_call_args(&args);
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _complete_host_call_success(py: Python<'_>, call_id: u32, value: Py<PyAny>) {
    catch_dispatch_panic(call_id, || complete_with_value(py, call_id, value.bind(py)));
}

fn complete_with_value(py: Python<'_>, call_id: u32, value: &Bound<'_, PyAny>) {
    let observation = bridge_cffi::host_instrumentation::callback(call_id).map(|owner| {
        let outcome = btel_types::InvocationOutcome::Ok;
        let capture = owner
            .wants_value(outcome)
            .then(|| crate::host_capture::capture(value));
        (owner, capture)
    });
    let ret = match take_callback_signature(call_id) {
        Some(bex_project::WireTy::Function { ret, .. }) => *ret,
        Some(_) | None => bex_project::WireTy::Unknown,
    };
    let completion = crate::encode::encode_result(py, value, &ret);
    match &completion {
        Completion::Wire(_) => {
            if let Some((owner, capture)) = observation {
                owner.observe(btel_types::InvocationOutcome::Ok, capture);
            }
        }
        Completion::HostError(_) => {}
        Completion::ContractViolation(error) => observe_dispatch_error(
            call_id,
            py,
            &pyo3::exceptions::PyTypeError::new_err(error.to_string()),
        ),
        Completion::BridgeFailure(fault) => {
            let message = match fault {
                BridgeFault::Value(error) => error.to_string(),
                BridgeFault::Host(error) => error.to_string(),
            };
            observe_dispatch_error(
                call_id,
                py,
                &pyo3::exceptions::PyTypeError::new_err(message),
            );
        }
    }
    match completion.into_wire(Encoded::Returned) {
        Ok(wire) => complete(call_id, &wire),
        Err(error) => send_dispatch_error_from_pyerr(call_id, py, &error),
    }
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _complete_host_call_error(py: Python<'_>, call_id: u32, error: Py<PyAny>) {
    catch_dispatch_panic(call_id, || {
        send_dispatch_error_from_pyerr(call_id, py, &pyo3::PyErr::from_value(error.into_bound(py)));
    });
}

fn decode_args<'py>(
    py: Python<'py>,
    bytes: &[u8],
) -> PyResult<(Bound<'py, PyTuple>, Bound<'py, PyDict>)> {
    let decoder = PyModule::import(py, "baml_bridge.proto")
        .and_then(|proto| proto.getattr("_decode_host_call_args"))
        .inspect_err(|_| discard_host_call_args(bytes))?;
    decoder.call1((bytes,))?.extract()
}

fn complete(call_id: u32, completion: &HostCallCompletion) {
    let bytes = completion.encode_to_vec();
    complete_host_call(call_id, bytes.as_ptr() as *const i8, bytes.len());
}

pub(crate) fn send_dispatch_bridge_failure(call_id: u32, message: String) {
    drop(take_callback_signature(call_id));
    sys_native::host_dispatch::complete_with_error(
        call_id,
        sys_native::OpError::new(
            sys_native::SysOp::BamlHostCallHostValue,
            sys_native::VmInternalError::BridgeFailure { message },
        ),
    );
}

fn try_encode_baml_error_throw(
    py: Python<'_>,
    call_id: u32,
    py_err: &pyo3::PyErr,
) -> PyResult<Option<HostCallCompletion>> {
    let errors_mod = match PyModule::import(py, "baml_bridge.errors") {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    let baml_error_cls = errors_mod.getattr("BamlError")?;
    let baml_panic_cls = errors_mod.getattr("BamlPanic")?;
    let exc_value = py_err.value(py);
    let is_baml_error = exc_value.is_instance(&baml_error_cls)?;
    let is_baml_panic = exc_value.is_instance(&baml_panic_cls)?;
    if !is_baml_error && !is_baml_panic {
        return Ok(None);
    }

    let inner = exc_value.getattr("value")?;
    if inner.is_none() {
        return Ok(None);
    }
    let signature = take_callback_signature(call_id);
    let throws = match signature {
        _ if is_baml_panic => bex_project::WireTy::Unknown,
        Some(bex_project::WireTy::Function { throws, .. }) => *throws,
        Some(_) | None => bex_project::WireTy::Unknown,
    };
    crate::encode::encode_result(py, &inner, &throws)
        .into_wire(Encoded::Thrown)
        .map(Some)
}

fn send_dispatch_error_from_pyerr(call_id: u32, py: Python<'_>, py_err: &pyo3::PyErr) {
    observe_dispatch_error(call_id, py, py_err);

    if let Ok(Some(completion)) = try_encode_baml_error_throw(py, call_id, py_err) {
        complete(call_id, &completion);
        return;
    }
    send_dispatch_error_opaque(call_id, py, py_err);
}

fn observe_dispatch_error(call_id: u32, py: Python<'_>, py_err: &pyo3::PyErr) {
    if let Some(owner) = bridge_cffi::host_instrumentation::callback(call_id) {
        let cancelled = PyModule::import(py, "asyncio")
            .and_then(|module| module.getattr("CancelledError"))
            .is_ok_and(|kind| py_err.matches(py, kind).unwrap_or(false));
        let outcome = if cancelled {
            btel_types::InvocationOutcome::Cancelled
        } else {
            btel_types::InvocationOutcome::Errored
        };
        let capture = if owner.wants_value(outcome) {
            PyModule::import(py, "baml_bridge._instrumentation")
                .and_then(|module| module.getattr("_exception_capture"))
                .and_then(|capture| capture.call1((py_err.value(py),)))
                .ok()
                .map(|value| crate::host_capture::capture(&value))
        } else {
            None
        };
        owner.observe(outcome, capture);
    }
}

fn send_dispatch_error_opaque(call_id: u32, py: Python<'_>, py_err: &pyo3::PyErr) {
    drop(take_callback_signature(call_id));

    let class_name = py_err
        .get_type(py)
        .name()
        .map(|name| name.to_string())
        .unwrap_or_else(|_| "Exception".to_string());
    let message = py_err.to_string();
    let traceback = format_traceback(py, py_err);

    let handle_key = register_host_opaque(py_err.value(py).clone().unbind().into_any());
    complete(
        call_id,
        &bridge_encode::raised(message, class_name, "python", traceback, handle_key),
    );
}

fn format_traceback(py: Python<'_>, py_err: &pyo3::PyErr) -> Option<String> {
    let tb = py_err.traceback(py)?;
    let traceback_mod = PyModule::import(py, "traceback").ok()?;
    let exc_type = py_err.get_type(py);
    let exc_value = py_err.value(py);
    let formatted = traceback_mod
        .getattr("format_exception")
        .ok()?
        .call1((exc_type, exc_value, tb))
        .ok()?;
    let lines: Vec<String> = formatted.extract().ok()?;
    Some(lines.concat())
}
