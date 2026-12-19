use pyo3::prelude::*;

pub fn py_sdk_panic(message: impl Into<String>) -> PyErr {
    let message = message.into();
    Python::attach(|py| {
        let build = || -> PyResult<PyErr> {
            let func = py.import("baml_bridge")?.getattr("make_sdk_panic")?;
            let inst = func.call1((message.as_str(),))?;
            Ok(PyErr::from_value(inst))
        };
        build().unwrap_or_else(|e| e)
    })
}

pub fn bridge_error_to_sdk_panic(err: bridge_cffi::error::BridgeError) -> PyErr {
    py_sdk_panic(err.to_string())
}

pub fn bridge_error_to_initialization_error(err: bridge_cffi::error::BridgeError) -> PyErr {
    pyo3::exceptions::PyRuntimeError::new_err(err.to_string())
}
