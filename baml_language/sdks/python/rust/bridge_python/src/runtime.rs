use bridge_ctypes::baml_bridge::cffi::CallFunctionArgs;
use prost::Message;
use pyo3::{
    Bound, IntoPyObjectExt, Py, Python,
    prelude::{PyResult, pyfunction, pymethods},
    pyclass,
    types::{PyAny, PyDict},
};
use pyo3_stub_gen::{
    derive::{gen_methods_from_python, gen_stub_pyclass, gen_stub_pyfunction, gen_stub_pymethods},
    inventory::submit,
};

use crate::{
    callback_dispatch::{DispatchScope, SyncMessage},
    errors::{bridge_error_to_sdk_panic, py_sdk_panic},
};

#[gen_stub_pyclass]
#[pyclass]
pub struct BamlRuntime;

#[gen_stub_pymethods]
#[pymethods]
impl BamlRuntime {
    #[staticmethod]
    fn initialize_runtime(
        root_path: String,
        files: std::collections::HashMap<String, String>,
    ) -> PyResult<Self> {
        match bridge_cffi::initialize_runtime(&root_path, files) {
            Ok(_bex) => Ok(BamlRuntime),
            Err(e) => Err(bridge_error_to_sdk_panic(e)),
        }
    }

    #[staticmethod]
    #[pyo3(signature = (bytecode, embedded_baml_toml=None))]
    fn initialize_runtime_from_blob(
        bytecode: Vec<u8>,
        embedded_baml_toml: Option<String>,
    ) -> PyResult<Self> {
        match bridge_cffi::initialize_runtime_from_blob(&bytecode, embedded_baml_toml.as_deref()) {
            Ok(_bex) => Ok(BamlRuntime),
            Err(e) => Err(crate::errors::bridge_error_to_initialization_error(e)),
        }
    }
}

submit! {
    gen_methods_from_python! {
        r#"
        import typing

        class BamlRuntime:
            def call_function(self, args_proto: bytes, kwargs: typing.Optional[dict] = None, cancel: typing.Any = None, *, stream: bool = False) -> typing.Any:
                """Call a BAML function asynchronously."""

            def call_function_sync(self, args_proto: bytes, kwargs: typing.Optional[dict] = None, cancel: typing.Any = None, *, stream: bool = False) -> typing.Any:
                """Call a BAML function synchronously (blocking)."""
        "#
    }
}

#[pymethods]
impl BamlRuntime {
    #[pyo3(signature = (args_proto, kwargs=None, cancel=None, *, stream=false))]
    fn call_function<'py>(
        &self,
        py: Python<'py>,
        args_proto: Vec<u8>,
        kwargs: Option<&Bound<'py, PyDict>>,
        cancel: Option<&Bound<'py, PyAny>>,
        stream: bool,
    ) -> PyResult<Py<PyAny>> {
        let args_proto = encode_request(py, args_proto, kwargs, cancel)?;
        let request = bridge_cffi::decode_invocation_request(&args_proto);

        let environment = match &request {
            Ok(call) => Some(DispatchScope::asynchronous(py, call.host_call_id())?),
            Err(_) => None,
        };

        #[cfg(unix)]
        if let Some((event_loop, queue)) = crate::async_completion::running_loop_queue(py)? {
            return crate::async_completion::start(
                &event_loop,
                queue,
                request,
                stream,
                environment,
            );
        }
        share_tokio_runtime();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let _environment = environment;
            let (bytes, retained) = execute_python_invocation(request, stream).await;
            Python::attach(|py| result_with_stream(py, bytes, retained, stream))
        })
        .map(pyo3::Bound::into)
    }

    #[pyo3(signature = (args_proto, kwargs=None, cancel=None, *, stream=false))]
    fn call_function_sync(
        &self,
        py: Python<'_>,
        args_proto: Vec<u8>,
        kwargs: Option<&Bound<'_, PyDict>>,
        cancel: Option<&Bound<'_, PyAny>>,
        stream: bool,
    ) -> PyResult<Py<PyAny>> {
        let args_proto = encode_request(py, args_proto, kwargs, cancel)?;
        let request = (|| -> Result<_, bridge_cffi::BridgeError> {
            let request = bridge_cffi::decode_invocation_request(&args_proto)?;
            let rt = bridge_cffi::get_tokio_runtime()?;
            Ok((request, rt))
        })();

        let (request, rt) = match request {
            Ok(v) => v,
            Err(e) => {
                return result_with_stream(py, bridge_cffi::error_to_outbound(e), None, stream);
            }
        };

        let call_id = request.host_call_id();
        let (sender, mut receiver) = std::sync::mpsc::channel();
        let _environment = DispatchScope::synchronous(call_id, sender.clone())?;
        let (retained_sender, retained_receiver) = std::sync::mpsc::channel();
        let task = rt.spawn(async move {
            let (bytes, retained) = execute_python_invocation(Ok(request), stream).await;
            let _ = retained_sender.send(retained);
            bytes
        });
        rt.spawn(async move {
            let bytes = match task.await {
                Ok(bytes) => bytes,
                Err(error) => bridge_cffi::error_to_outbound(bridge_cffi::BridgeError::Internal(
                    format!("BAML execution task failed: {error}"),
                )),
            };
            let _ = sender.send(SyncMessage::Finished(bytes));
        });
        loop {
            let message = py.detach({
                let receiver = &mut receiver;
                move || receiver.recv_timeout(std::time::Duration::from_millis(100))
            });
            if let Err(error) = py.check_signals() {
                bridge_cffi::cancel_function_call_by_id(call_id);
                return Err(error);
            }
            match message {
                Ok(SyncMessage::Dispatch(dispatch)) => crate::host_value::dispatch_sync(dispatch),
                Ok(SyncMessage::Finished(bytes)) => {
                    return result_with_stream(
                        py,
                        bytes,
                        retained_receiver.try_recv().ok().flatten(),
                        stream,
                    );
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(py_sdk_panic(
                        "BAML callback queue disconnected before completion",
                    ));
                }
            }
        }
    }
}

fn share_tokio_runtime() {
    static SHARED: std::sync::Once = std::sync::Once::new();
    SHARED.call_once(|| {
        if let Ok(runtime) = bridge_cffi::shared_tokio_runtime() {
            let _ = pyo3_async_runtimes::tokio::init_with_runtime(runtime);
        }
    });
}

fn encode_request(
    py: Python<'_>,
    args_proto: Vec<u8>,
    kwargs: Option<&Bound<'_, PyDict>>,
    cancel: Option<&Bound<'_, PyAny>>,
) -> PyResult<Vec<u8>> {
    let mut call = CallFunctionArgs::decode(args_proto.as_slice())
        .map_err(|error| py_sdk_panic(format!("malformed CallFunctionArgs: {error}")))?;
    if let Err(error) = crate::encode::encode_call_kwargs(py, &mut call, kwargs, cancel) {
        bridge_cffi::release_function_call_by_id(call.call_id);
        return Err(error);
    }
    Ok(call.encode_to_vec())
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn get_runtime() -> PyResult<BamlRuntime> {
    bridge_cffi::get_runtime().map_err(|e| match e {
        bridge_cffi::BridgeError::NotInitialized => py_sdk_panic(
            "BAML runtime has not been initialized — did baml_sdk/__init__.py fail to import?",
        ),
        other => bridge_error_to_sdk_panic(other),
    })?;
    Ok(BamlRuntime)
}

pub(crate) type RetainedStream = (
    bex_project::HostInvocation,
    crate::py_handle::BamlPyHandle,
    Vec<u8>,
);

pub(crate) async fn execute_python_invocation(
    request: Result<bridge_cffi::InvocationRequest, bridge_cffi::BridgeError>,
    stream: bool,
) -> (Vec<u8>, Option<RetainedStream>) {
    let mut request = match request {
        Ok(request) => request,
        Err(error) => return (bridge_cffi::error_to_outbound(error), None),
    };
    let retained = if stream {
        let (execution, key) = match request.retain_stream().await {
            Ok(retained) => retained,
            Err(error) => return (bridge_cffi::error_to_outbound(error), None),
        };
        let state = crate::py_handle::BamlPyHandle::new(
            key,
            bridge_ctypes::baml_bridge::cffi::BamlHandleType::InvocationState as u64,
        );
        let cancel = match bridge_cffi::host_instrumentation::cancel_token(&execution) {
            Ok(cancel) => cancel,
            Err(error) => return (bridge_cffi::error_to_outbound(error), None),
        };
        Some((execution, state, cancel))
    } else {
        None
    };
    (bridge_cffi::execute_invocation(request).await, retained)
}

pub(crate) fn result_with_stream(
    py: Python<'_>,
    bytes: Vec<u8>,
    retained: Option<RetainedStream>,
    stream: bool,
) -> PyResult<Py<PyAny>> {
    if stream {
        let frame = retained.map(|(execution, key, cancel)| {
            crate::invocation::stream_frame(execution, key, cancel)
        });
        (bytes, frame).into_py_any(py)
    } else {
        bytes.into_py_any(py)
    }
}
