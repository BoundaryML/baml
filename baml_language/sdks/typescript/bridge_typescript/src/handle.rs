use bridge_cffi::{BamlCffiStatus, handle_cffi};
use bridge_ctypes::WireHandle;
use napi::bindgen_prelude::*;
use napi_derive::napi;

pub(crate) fn status_to_napi(context: &str, status: BamlCffiStatus) -> napi::Error {
    let detail = status.description();
    napi::Error::new(napi::Status::GenericFailure, format!("{context}: {detail}"))
}

pub(crate) fn handle_clone(key: u64, context: &str) -> napi::Result<u64> {
    handle_cffi::clone_handle(key).map_err(|error| status_to_napi(context, error.into()))
}

#[napi(object)]
pub struct HandleKey {
    pub low: i32,
    pub high: i32,
}

impl HandleKey {
    pub fn to_u64(&self) -> u64 {
        ((self.high as u32 as u64) << 32) | (self.low as u32 as u64)
    }

    pub fn from_u64(v: u64) -> Self {
        HandleKey {
            low: v as i32,
            high: (v >> 32) as i32,
        }
    }
}

#[napi(custom_finalize)]
pub struct BamlHandle {
    key: u64,
    handle_type: i32,
}

#[napi]
impl BamlHandle {
    #[napi(constructor)]
    pub fn new(key: HandleKey, handle_type: i32) -> Self {
        BamlHandle {
            key: key.to_u64(),
            handle_type,
        }
    }

    #[napi(getter)]
    pub fn key(&self) -> HandleKey {
        HandleKey::from_u64(self.key)
    }

    #[napi(getter)]
    pub fn handle_type(&self) -> i32 {
        self.handle_type
    }

    #[napi(js_name = "clone")]
    pub fn clone_handle(&self) -> napi::Result<BamlHandle> {
        let key = match self.wire_handle()? {
            WireHandle::Host(key, _) => key.get(),
            WireHandle::Engine(_) => handle_clone(self.key, "BamlHandle.clone")?,
        };
        Ok(BamlHandle {
            key,
            handle_type: self.handle_type,
        })
    }

    #[napi(js_name = "_cloneKeyForWire")]
    pub fn clone_key_for_wire(&self) -> napi::Result<HandleKey> {
        let key = match self.wire_handle()? {
            WireHandle::Host(key, _) => {
                crate::host_value::send_again(key)?;
                key.get()
            }
            WireHandle::Engine(_) => handle_clone(self.key, "BamlHandle._cloneKeyForWire")?,
        };
        Ok(HandleKey::from_u64(key))
    }

    #[napi(getter, js_name = "isHostValue")]
    pub fn is_host_value(&self) -> bool {
        matches!(self.wire_handle(), Ok(WireHandle::Host(..)))
    }
}

impl BamlHandle {
    pub(crate) fn from_parts(key: u64, handle_type: i32) -> Self {
        BamlHandle { key, handle_type }
    }

    pub(crate) fn key_u64(&self) -> u64 {
        self.key
    }

    fn wire_handle(&self) -> napi::Result<WireHandle> {
        WireHandle::from_parts(self.key, self.handle_type)
            .map_err(|error| napi::Error::new(napi::Status::InvalidArg, error.to_string()))
    }
}

impl ObjectFinalize for BamlHandle {
    fn finalize(self, _env: Env) -> napi::Result<()> {
        if let Ok(WireHandle::Engine(key)) = self.wire_handle() {
            let _ = handle_cffi::release_handle(key.get());
        }
        Ok(())
    }
}

#[napi(js_name = "_releaseWireHandle")]
pub fn release_wire_handle(key: HandleKey) -> napi::Result<()> {
    handle_cffi::release_handle(key.to_u64())
        .map_err(|error| status_to_napi("host-call decode rollback", error.into()))
}

#[napi(js_name = "_seedMediaHandle")]
pub fn seed_media_handle() -> napi::Result<(HandleKey, i32)> {
    let parts = handle_cffi::seed_media_handle();
    Ok((HandleKey::from_u64(parts.key), parts.handle_type))
}

#[napi(js_name = "_seedHeapHandle")]
pub fn seed_heap_handle(slab_key: u32) -> napi::Result<(HandleKey, i32)> {
    let parts = handle_cffi::seed_heap_handle(u64::from(slab_key));
    Ok((HandleKey::from_u64(parts.key), parts.handle_type))
}

#[napi(js_name = "_liveHandleCount")]
pub fn live_handle_count() -> u32 {
    u32::try_from(bridge_cffi::handle_cffi::live_handle_count()).unwrap_or(u32::MAX)
}

#[napi(js_name = "_handleRefcount")]
pub fn handle_refcount(key: HandleKey) -> Option<u32> {
    bridge_cffi::handle_cffi::handle_refcount(key.to_u64())
        .map(|count| u32::try_from(count).unwrap_or(u32::MAX))
}
