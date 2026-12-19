use bex_project::ConcreteMediaKind;
use bridge_cffi::handle_cffi::{self, HandleError, HandleParts};
use bridge_ctypes::baml_bridge::cffi::BamlHandleType;
use pyo3::{
    Bound, Py, PyAny, PyResult, Python,
    exceptions::{PyTypeError, PyValueError},
    prelude::{PyModule, pyclass, pymethods},
    types::PyAnyMethods,
};
use pyo3_stub_gen::derive::{gen_stub_pyclass, gen_stub_pymethods};

use crate::py_handle::{BamlPyHandle, handle_clone, status_to_pyerr};

type MediaAccessor<T> = fn(u64, i32) -> Result<T, HandleError>;

fn create_media(
    constructor: impl FnOnce(ConcreteMediaKind, &str, Option<&str>) -> Result<HandleParts, HandleError>,
    media_kind: ConcreteMediaKind,
    value: String,
    mime_type: Option<String>,
    context: &str,
) -> PyResult<(u64, u64)> {
    for (field, input) in [
        (context, value.as_str()),
        ("mime_type", mime_type.as_deref().unwrap_or_default()),
    ] {
        if input.contains('\0') {
            return Err(PyValueError::new_err(format!("{field} cannot contain NUL")));
        }
    }
    let parts = constructor(media_kind, &value, mime_type.as_deref())
        .map_err(|error| status_to_pyerr(context, error.into()))?;
    Ok((parts.key, parts.handle_type as u64))
}

fn media_string<T>(
    key: u64,
    handle_type: u64,
    accessor: MediaAccessor<T>,
    context: &str,
) -> PyResult<T> {
    accessor(key, handle_type as i32).map_err(|error| status_to_pyerr(context, error.into()))
}

fn pydantic_is_instance_schema<'py>(
    py: Python<'py>,
    cls: Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let core_schema = py.import("pydantic_core")?.getattr("core_schema")?;
    core_schema.call_method1("is_instance_schema", (cls,))
}

macro_rules! define_media_pyclass {
    ($name:ident, $baml_class:literal, $media_kind:expr, $expected_ht:expr) => {
        #[gen_stub_pyclass]
        #[pyclass(module = "baml_bridge.baml_py")]
        pub struct $name {
            pub(crate) handle: Py<BamlPyHandle>,
        }

        #[gen_stub_pymethods]
        #[pymethods]
        impl $name {
            #[staticmethod]
            #[pyo3(signature = (url, mime_type=None))]
            fn from_url(py: Python<'_>, url: String, mime_type: Option<String>) -> PyResult<Self> {
                let (key, handle_type) = create_media(
                    handle_cffi::media_from_url,
                    $media_kind,
                    url,
                    mime_type,
                    "from_url",
                )?;
                Ok(Self {
                    handle: Py::new(py, BamlPyHandle::new(key, handle_type))?,
                })
            }

            #[staticmethod]
            #[pyo3(signature = (file, mime_type=None))]
            fn from_file(
                py: Python<'_>,
                file: String,
                mime_type: Option<String>,
            ) -> PyResult<Py<Self>> {
                let media = py
                    .import("baml_bridge")?
                    .getattr("_media_from_file")?
                    .call1(($baml_class, file, mime_type))?;
                Ok(media.cast_into::<Self>()?.unbind())
            }

            #[staticmethod]
            #[pyo3(signature = (file, base64, mime_type=None))]
            fn from_file_content(
                py: Python<'_>,
                file: String,
                base64: String,
                mime_type: Option<String>,
            ) -> PyResult<Self> {
                if base64.contains('\0') {
                    return Err(PyValueError::new_err("base64 cannot contain NUL"));
                }
                let (key, handle_type) = create_media(
                    |kind, file, mime_type| {
                        handle_cffi::media_from_file_content(kind, file, &base64, mime_type)
                    },
                    $media_kind,
                    file,
                    mime_type,
                    "from_file_content",
                )?;
                Ok(Self {
                    handle: Py::new(py, BamlPyHandle::new(key, handle_type))?,
                })
            }

            #[staticmethod]
            #[pyo3(signature = (base64, mime_type=None))]
            fn from_base64(
                py: Python<'_>,
                base64: String,
                mime_type: Option<String>,
            ) -> PyResult<Self> {
                let (key, handle_type) = create_media(
                    handle_cffi::media_from_base64,
                    $media_kind,
                    base64,
                    mime_type,
                    "from_base64",
                )?;
                Ok(Self {
                    handle: Py::new(py, BamlPyHandle::new(key, handle_type))?,
                })
            }

            fn url(&self, py: Python<'_>) -> PyResult<Option<String>> {
                self.access_optional_string(py, handle_cffi::media_url, "url")
            }

            fn name(&self, py: Python<'_>) -> PyResult<Option<String>> {
                self.access_optional_string(py, handle_cffi::media_name, "name")
            }

            fn mime_type(&self, py: Python<'_>) -> PyResult<Option<String>> {
                self.access_optional_string(py, handle_cffi::media_mime_type, "mime_type")
            }

            #[classmethod]
            fn _from_pyhandle(
                _cls: &Bound<'_, pyo3::types::PyType>,
                pyhandle: Py<BamlPyHandle>,
            ) -> PyResult<Self> {
                Python::attach(|py| {
                    let pyh = pyhandle.borrow(py);
                    if pyh.handle_type != $expected_ht {
                        return Err(PyTypeError::new_err(format!(
                            "BamlPyHandle.handle_type is {}, expected {} for {}",
                            pyh.handle_type,
                            $expected_ht,
                            stringify!($name),
                        )));
                    }
                    drop(pyh);
                    Ok(Self { handle: pyhandle })
                })
            }

            fn _to_pyhandle(&self, py: Python<'_>) -> PyResult<Py<BamlPyHandle>> {
                let pyh = self.handle.borrow(py);
                let new_key = handle_clone(pyh.handle_key, "_to_pyhandle")?;
                Py::new(py, BamlPyHandle::new(new_key, pyh.handle_type))
            }

            #[classmethod]
            fn __get_pydantic_core_schema__<'py>(
                cls: &Bound<'py, pyo3::types::PyType>,
                _source_type: &Bound<'py, PyAny>,
                _handler: &Bound<'py, PyAny>,
            ) -> PyResult<Bound<'py, PyAny>> {
                pydantic_is_instance_schema(cls.py(), cls.clone().into_any())
            }
        }

        impl $name {
            pub(crate) fn wire_payload(
                &self,
                py: Python<'_>,
            ) -> PyResult<bridge_ctypes::baml_bridge::cffi::BamlValueMedia> {
                use bridge_ctypes::baml_bridge::cffi::{
                    BamlValueMedia, BamlValueMediaFileContent, MediaTypeEnum,
                    baml_value_media::Value,
                };
                let media = match $media_kind {
                    ConcreteMediaKind::Image => MediaTypeEnum::Image,
                    ConcreteMediaKind::Audio => MediaTypeEnum::Audio,
                    ConcreteMediaKind::Video => MediaTypeEnum::Video,
                    ConcreteMediaKind::Pdf => MediaTypeEnum::Pdf,
                };
                let value = if let Some(url) = self.url(py)? {
                    Value::Url(url)
                } else {
                    let base64 = self.access_string(py, handle_cffi::media_base64, "base64")?;
                    match self.name(py)? {
                        Some(name) => {
                            Value::FileContent(BamlValueMediaFileContent { name, base64 })
                        }
                        None => Value::Base64(base64),
                    }
                };
                Ok(BamlValueMedia {
                    media: media as i32,
                    mime_type: self.mime_type(py)?,
                    value: Some(value),
                })
            }

            fn access_optional_string(
                &self,
                py: Python<'_>,
                accessor: MediaAccessor<Option<String>>,
                context: &str,
            ) -> PyResult<Option<String>> {
                let pyh = self.handle.borrow(py);
                media_string(pyh.handle_key, pyh.handle_type, accessor, context)
            }

            fn access_string(
                &self,
                py: Python<'_>,
                accessor: MediaAccessor<String>,
                context: &str,
            ) -> PyResult<String> {
                let pyh = self.handle.borrow(py);
                media_string(pyh.handle_key, pyh.handle_type, accessor, context)
            }
        }
    };
}

define_media_pyclass!(
    BamlImage,
    "baml.media.Image",
    ConcreteMediaKind::Image,
    BamlHandleType::AdtMediaImage as u64
);
define_media_pyclass!(
    BamlAudio,
    "baml.media.Audio",
    ConcreteMediaKind::Audio,
    BamlHandleType::AdtMediaAudio as u64
);
define_media_pyclass!(
    BamlVideo,
    "baml.media.Video",
    ConcreteMediaKind::Video,
    BamlHandleType::AdtMediaVideo as u64
);
define_media_pyclass!(
    BamlPdf,
    "baml.media.Pdf",
    ConcreteMediaKind::Pdf,
    BamlHandleType::AdtMediaPdf as u64
);

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    use pyo3::types::PyModuleMethods;
    m.add_class::<BamlImage>()?;
    m.add_class::<BamlAudio>()?;
    m.add_class::<BamlVideo>()?;
    m.add_class::<BamlPdf>()?;
    Ok(())
}
