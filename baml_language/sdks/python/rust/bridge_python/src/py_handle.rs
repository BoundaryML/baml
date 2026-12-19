use bridge_cffi::{BamlCffiStatus, handle_cffi};
use bridge_ctypes::{TableKey, WireHandle};
use pyo3::prelude::*;
use pyo3_stub_gen::derive::{gen_stub_pyclass, gen_stub_pyfunction, gen_stub_pymethods};

pub(crate) fn status_to_pyerr(context: &str, status: BamlCffiStatus) -> PyErr {
    let detail = status.description();
    pyo3::exceptions::PyRuntimeError::new_err(format!("{context}: {detail}"))
}

pub(crate) fn handle_clone(key: u64, context: &str) -> PyResult<u64> {
    handle_cffi::clone_handle(key).map_err(|error| status_to_pyerr(context, error.into()))
}

pub(crate) fn release_wire_handle(key: u64, context: &str) -> PyResult<()> {
    handle_cffi::release_handle(key).map_err(|error| status_to_pyerr(context, error.into()))
}

#[gen_stub_pyclass]
#[pyclass]
pub struct BamlPyHandle {
    pub(crate) handle_key: u64,
    pub(crate) handle_type: u64,
}

#[gen_stub_pymethods]
#[pymethods]
impl BamlPyHandle {
    #[new]
    fn py_new(handle_key: u64, handle_type: u64) -> PyResult<Self> {
        let handle = Self {
            handle_key,
            handle_type,
        };
        if let Ok(WireHandle::Host(key, _)) = handle.wire_handle() {
            crate::host_value::send_again(key)?;
        }
        Ok(handle)
    }

    fn __copy__(&self) -> PyResult<Self> {
        Ok(Self {
            handle_key: wire_key(self.wire_reference()?),
            handle_type: self.handle_type,
        })
    }

    fn __deepcopy__(&self, _memo: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.__copy__()
    }

    fn _clone_key_for_wire(&self) -> PyResult<(u64, u64)> {
        Ok((wire_key(self.wire_reference()?), self.handle_type))
    }

    fn _key_for_invocation(&self) -> PyResult<u64> {
        if self.handle_type
            != bridge_ctypes::baml_bridge::cffi::BamlHandleType::InvocationState as u64
        {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "expected an invocation-state handle",
            ));
        }
        Ok(self.handle_key)
    }

    fn _key_for_call(&self) -> PyResult<u64> {
        use bridge_ctypes::baml_bridge::cffi::BamlHandleType;

        if self.handle_type != BamlHandleType::FunctionRef as u64 {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "handle does not reference a BAML callable",
            ));
        }
        Ok(self.handle_key)
    }
}

impl BamlPyHandle {
    pub fn new(handle_key: u64, handle_type: u64) -> Self {
        let handle = Self {
            handle_key,
            handle_type,
        };
        debug_assert!(
            !matches!(handle.wire_handle(), Ok(WireHandle::Host(..))),
            "a handle to a host value takes its reference through `py_new`"
        );
        handle
    }

    pub(crate) fn wire_reference(&self) -> PyResult<WireHandle> {
        match self.wire_handle()? {
            WireHandle::Host(key, kind) => {
                crate::host_value::send_again(key)?;
                Ok(WireHandle::Host(key, kind))
            }
            WireHandle::Engine(_) => {
                let cloned = handle_clone(self.handle_key, "BamlPyHandle wire reference")?;
                TableKey::new(cloned)
                    .map(WireHandle::Engine)
                    .ok_or_else(|| {
                        pyo3::exceptions::PyRuntimeError::new_err("a cloned handle key is 0")
                    })
            }
        }
    }

    pub(crate) fn wire_handle(&self) -> PyResult<WireHandle> {
        let handle_type = i32::try_from(self.handle_type).map_err(|_| {
            pyo3::exceptions::PyTypeError::new_err("handle type does not fit the wire")
        })?;
        WireHandle::from_parts(self.handle_key, handle_type)
            .map_err(|error| pyo3::exceptions::PyTypeError::new_err(error.to_string()))
    }
}

fn wire_key(handle: WireHandle) -> u64 {
    match handle {
        WireHandle::Engine(key) => key.get(),
        WireHandle::Host(key, _) => key.get(),
    }
}

impl Drop for BamlPyHandle {
    fn drop(&mut self) {
        match self.wire_handle() {
            Ok(WireHandle::Engine(key)) => {
                let _ = handle_cffi::release_handle(key.get());
            }
            Ok(WireHandle::Host(key, _)) => crate::host_value::release(key, 1),
            Err(_) => {}
        }
    }
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _seed_media_handle() -> PyResult<(u64, u64)> {
    let parts = handle_cffi::seed_media_handle();
    Ok((parts.key, parts.handle_type as u64))
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _seed_heap_handle(slab_key: u64) -> PyResult<(u64, u64)> {
    let parts = handle_cffi::seed_heap_handle(slab_key);
    Ok((parts.key, parts.handle_type as u64))
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _release_wire_handle(key: u64) -> PyResult<()> {
    release_wire_handle(key, "BamlPyHandle wire-encode rollback")
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _live_handle_count() -> usize {
    bridge_cffi::handle_cffi::live_handle_count()
}

#[gen_stub_pyfunction]
#[pyfunction]
pub fn _handle_refcount(key: u64) -> Option<u64> {
    bridge_cffi::handle_cffi::handle_refcount(key)
}
