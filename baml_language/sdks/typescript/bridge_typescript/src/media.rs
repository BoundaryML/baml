use bex_project::ConcreteMediaKind;
use bridge_cffi::handle_cffi::{self, HandleError, HandleParts};
use bridge_ctypes::baml_bridge::cffi::BamlHandleType;
use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::handle::{BamlHandle, handle_clone, status_to_napi};

type MediaAccessor<T> = fn(u64, i32) -> std::result::Result<T, HandleError>;

fn create_media(
    constructor: impl FnOnce(
        ConcreteMediaKind,
        &str,
        Option<&str>,
    ) -> std::result::Result<HandleParts, HandleError>,
    media_kind: ConcreteMediaKind,
    value: String,
    mime_type: Option<String>,
    context: &str,
) -> napi::Result<(u64, i32)> {
    for (field, input) in [
        (context, value.as_str()),
        ("mimeType", mime_type.as_deref().unwrap_or_default()),
    ] {
        if input.contains('\0') {
            return Err(napi::Error::new(
                napi::Status::InvalidArg,
                format!("{field} cannot contain NUL"),
            ));
        }
    }
    let parts = constructor(media_kind, &value, mime_type.as_deref())
        .map_err(|error| status_to_napi(context, error.into()))?;
    Ok((parts.key, parts.handle_type))
}

fn media_string<T>(
    key: u64,
    handle_type: i32,
    accessor: MediaAccessor<T>,
    context: &str,
) -> napi::Result<T> {
    accessor(key, handle_type).map_err(|error| status_to_napi(context, error.into()))
}

macro_rules! define_media_napi_class {
    ($name:ident, $media_kind:expr, $expected_ht:expr) => {
        #[napi(custom_finalize)]
        pub struct $name {
            key: u64,
            handle_type: i32,
        }

        #[napi]
        impl $name {
            #[napi(factory, js_name = "fromUrl")]
            pub fn from_url(url: String, mime_type: Option<String>) -> napi::Result<Self> {
                let (key, handle_type) = create_media(
                    handle_cffi::media_from_url,
                    $media_kind,
                    url,
                    mime_type,
                    "fromUrl",
                )?;
                Ok(Self { key, handle_type })
            }

            #[napi(factory, js_name = "fromFileContent")]
            pub fn from_file_content(
                file: String,
                base64: String,
                mime_type: Option<String>,
            ) -> napi::Result<Self> {
                if base64.contains('\0') {
                    return Err(napi::Error::new(
                        napi::Status::InvalidArg,
                        "base64 cannot contain NUL".to_owned(),
                    ));
                }
                let (key, handle_type) = create_media(
                    |kind, file, mime_type| {
                        handle_cffi::media_from_file_content(kind, file, &base64, mime_type)
                    },
                    $media_kind,
                    file,
                    mime_type,
                    "fromFileContent",
                )?;
                Ok(Self { key, handle_type })
            }

            #[napi(factory, js_name = "fromBase64")]
            pub fn from_base64(base64: String, mime_type: Option<String>) -> napi::Result<Self> {
                let (key, handle_type) = create_media(
                    handle_cffi::media_from_base64,
                    $media_kind,
                    base64,
                    mime_type,
                    "fromBase64",
                )?;
                Ok(Self { key, handle_type })
            }

            #[napi]
            pub fn url(&self) -> napi::Result<Option<String>> {
                media_string(self.key, self.handle_type, handle_cffi::media_url, "url")
            }

            #[napi]
            pub fn name(&self) -> napi::Result<Option<String>> {
                media_string(self.key, self.handle_type, handle_cffi::media_name, "name")
            }

            #[napi]
            pub fn base64(&self) -> napi::Result<String> {
                media_string(
                    self.key,
                    self.handle_type,
                    handle_cffi::media_base64,
                    "base64",
                )
            }

            #[napi(js_name = "mimeType")]
            pub fn mime_type(&self) -> napi::Result<Option<String>> {
                media_string(
                    self.key,
                    self.handle_type,
                    handle_cffi::media_mime_type,
                    "mimeType",
                )
            }

            #[napi(factory, js_name = "_fromHandle")]
            pub fn from_handle(handle: &BamlHandle) -> napi::Result<Self> {
                if handle.handle_type() != $expected_ht as i32 {
                    return Err(napi::Error::new(
                        napi::Status::InvalidArg,
                        format!(
                            "BamlHandle.handleType is {}, expected {} for {}",
                            handle.handle_type(),
                            $expected_ht as i32,
                            stringify!($name),
                        ),
                    ));
                }
                let new_key = handle_clone(handle.key_u64(), "_fromHandle")?;
                Ok(Self {
                    key: new_key,
                    handle_type: $expected_ht as i32,
                })
            }

            #[napi(js_name = "_toHandle")]
            pub fn to_handle(&self) -> napi::Result<BamlHandle> {
                let new_key = handle_clone(self.key, "_toHandle")?;
                Ok(BamlHandle::from_parts(new_key, self.handle_type))
            }
        }

        impl ObjectFinalize for $name {
            fn finalize(self, _env: Env) -> napi::Result<()> {
                let _ = handle_cffi::release_handle(self.key);
                Ok(())
            }
        }
    };
}

define_media_napi_class!(
    BamlImage,
    ConcreteMediaKind::Image,
    BamlHandleType::AdtMediaImage as u64
);
define_media_napi_class!(
    BamlAudio,
    ConcreteMediaKind::Audio,
    BamlHandleType::AdtMediaAudio as u64
);
define_media_napi_class!(
    BamlVideo,
    ConcreteMediaKind::Video,
    BamlHandleType::AdtMediaVideo as u64
);
define_media_napi_class!(
    BamlPdf,
    ConcreteMediaKind::Pdf,
    BamlHandleType::AdtMediaPdf as u64
);
