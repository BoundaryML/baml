use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::errors::bridge_error_to_napi;

#[napi]
pub struct BamlRuntime {}

#[napi]
impl BamlRuntime {
    #[napi(factory, js_name = "initializeRuntime")]
    pub fn initialize_runtime(
        root_path: String,
        files: std::collections::HashMap<String, String>,
    ) -> napi::Result<Self> {
        match bridge_cffi::initialize_runtime(&root_path, files) {
            Ok(_bex) => Ok(BamlRuntime {}),
            Err(e) => Err(bridge_error_to_napi(e)),
        }
    }

    #[napi(factory, js_name = "initializeRuntimeFromBlob")]
    pub fn initialize_runtime_from_blob(
        bytecode: Either<String, Buffer>,
        embedded_baml_toml: Option<String>,
    ) -> napi::Result<Self> {
        let bytecode: &[u8] = match &bytecode {
            Either::A(encoded) => encoded.as_bytes(),
            Either::B(bytes) => bytes.as_ref(),
        };
        match bridge_cffi::initialize_runtime_from_blob(bytecode, embedded_baml_toml.as_deref()) {
            Ok(_bex) => Ok(BamlRuntime {}),
            Err(e) => Err(bridge_error_to_napi(e)),
        }
    }

    #[napi]
    pub fn call_function_sync<'env>(
        &self,
        env: &'env Env,
        args_proto: Buffer,
        kwargs: Option<Object<'env>>,
        cancel: Option<Unknown<'env>>,
    ) -> napi::Result<Buffer> {
        let args_proto =
            crate::encode::encode_request(env, args_proto.as_ref(), kwargs, cancel, true)?;
        let request = (|| -> std::result::Result<_, bridge_cffi::BridgeError> {
            let request = bridge_cffi::decode_invocation_request(&args_proto)?;
            let rt = bridge_cffi::get_tokio_runtime()?;
            Ok((request, rt))
        })();

        let (request, rt) = match request {
            Ok(v) => v,
            Err(e) => return Ok(Buffer::from(bridge_cffi::error_to_outbound(e))),
        };

        let _sync_call = crate::host_value::SyncCallGuard::new(request.host_call_id());
        let bytes = rt.block_on(bridge_cffi::execute_invocation(request));

        Ok(Buffer::from(bytes))
    }

    #[napi(ts_return_type = "Promise<Buffer>")]
    pub fn call_function<'e>(
        &self,
        env: &'e Env,
        args_proto: Buffer,
        kwargs: Option<Object<'e>>,
        cancel: Option<Unknown<'e>>,
    ) -> napi::Result<PromiseRaw<'e, Buffer>> {
        let args_proto =
            crate::encode::encode_request(env, args_proto.as_ref(), kwargs, cancel, false)?;
        let request = bridge_cffi::decode_invocation_request(&args_proto);

        env.spawn_future(async move {
            let bytes = match request {
                Ok(request) => bridge_cffi::execute_invocation(request).await,
                Err(e) => bridge_cffi::error_to_outbound(e),
            };
            Ok(Buffer::from(bytes))
        })
    }
}

#[napi(js_name = "getRuntime")]
pub fn get_runtime() -> napi::Result<BamlRuntime> {
    bridge_cffi::get_runtime().map_err(|e| match e {
        bridge_cffi::BridgeError::NotInitialized => napi::Error::new(
            napi::Status::GenericFailure,
            "BamlError: BAML runtime has not been initialized — call BamlRuntime.initializeRuntime first.",
        ),
        other => bridge_error_to_napi(other),
    })?;
    Ok(BamlRuntime {})
}
