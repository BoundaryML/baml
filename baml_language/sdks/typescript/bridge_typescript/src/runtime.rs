//! BamlRuntime napi class.
//!
//! A zero-sized handle: the single source of truth for the `Arc<dyn Bex>`
//! singleton is `bridge_cffi`, fetched via `bridge_cffi::get_runtime()`
//! at each call site (mirrors `bridge_python` after 31e-phase4), so this no
//! longer caches its own clone.

use std::sync::{Mutex, PoisonError};

use baml_sdkgen_types::ProgramDescriptor;
use bridge_encode::Facts;
use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::errors::bridge_error_to_napi;

// Keep runtime replacement and source facts publication in the same order
// when different Node workers initialize the process-global runtime.
// Invocations continue to use the current runtime without taking this lock.
static INITIALIZING_RUNTIME: Mutex<()> = Mutex::new(());

/// The main BAML runtime. A zero-sized handle (see module docs).
#[napi]
pub struct BamlRuntime {}

#[napi]
impl BamlRuntime {
    /// Initialize the process-global runtime from in-memory BAML source
    /// files. A second call replaces the prior runtime; the result is reachable
    /// via the module-level `getRuntime()`. Renamed from `fromFiles` for
    /// parity with `bridge_python`'s sole `initialize_runtime` constructor and
    /// the `initializeRuntime(...)` import the spec docs use.
    #[napi(factory, js_name = "initializeRuntime")]
    pub fn initialize_runtime(
        root_path: String,
        files: std::collections::HashMap<String, String>,
    ) -> napi::Result<Self> {
        let _initializing = INITIALIZING_RUNTIME
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (_, facts) =
            bridge_cffi::initialize_runtime_with_source_metadata(&root_path, files, |db, root| {
                let symbols = baml_ide::build_symbol_pool(db, root);
                let descriptor = ProgramDescriptor::describe(&symbols);
                Facts::from_descriptor(&descriptor).map_err(|error| {
                    bex_project::RuntimeError::Other(format!(
                        "Failed to read source program types: {error}"
                    ))
                })
            })
            .map_err(bridge_error_to_napi)?;
        crate::encode::set_source_facts(facts);
        Ok(BamlRuntime {})
    }

    /// Initialize the process-global runtime from precompiled BAML bytecode:
    /// a raw artifact, or the encoded string generated SDKs embed (decoded
    /// natively, never in JavaScript).
    #[napi(factory, js_name = "initializeRuntimeFromBlob")]
    pub fn initialize_runtime_from_blob(
        bytecode: Either<String, Buffer>,
        embedded_baml_toml: Option<String>,
    ) -> napi::Result<Self> {
        let bytecode: &[u8] = match &bytecode {
            Either::A(encoded) => encoded.as_bytes(),
            Either::B(bytes) => bytes.as_ref(),
        };
        let _initializing = INITIALIZING_RUNTIME
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        bridge_cffi::initialize_runtime_from_blob(bytecode, embedded_baml_toml.as_deref())
            .map_err(bridge_error_to_napi)?;
        crate::encode::clear_source_facts();
        Ok(BamlRuntime {})
    }

    /// Call a BAML function synchronously (blocking).
    ///
    /// `args_proto` carries the call's control part (target, type arguments,
    /// invocation options) with no `kwargs`; `kwargs` are the arguments by
    /// declared parameter name as JavaScript values, encoded here against the
    /// target's declared types, and `cancel` the `$baml.cancel` token. A value
    /// that does not fit raises before anything is sent.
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

        // The whole Result -> BamlOutboundResult translation (incl. the
        // catch_unwind -> SdkPanic boundary and error/panic routing) lives in
        // bridge_cffi; we just return the encoded envelope bytes for the TS
        // decoder to surface.
        let _sync_call = crate::host_value::SyncCallGuard::new(request.host_call_id());
        let bytes = rt.block_on(bridge_cffi::execute_invocation(request));

        Ok(Buffer::from(bytes))
    }

    /// Call a BAML function asynchronously. Arguments as for
    /// [`Self::call_function_sync`]; they are encoded on the JavaScript thread
    /// before the future is spawned.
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
        // `decode_invocation_request` pins a handle target before the future is spawned,
        // so a JS-side release of that handle cannot race the call.
        let request = bridge_cffi::decode_invocation_request(&args_proto);

        // Same shared execute_invocation as the sync + C-ABI paths — returns the
        // encoded BamlOutboundResult envelope bytes for the TS decoder.
        env.spawn_future(async move {
            let bytes = match request {
                Ok(request) => bridge_cffi::execute_invocation(request).await,
                Err(e) => bridge_cffi::error_to_outbound(e),
            };
            Ok(Buffer::from(bytes))
        })
    }
}

/// Return the process-global `BamlRuntime`, or a `BamlError`-shaped
/// `napi::Error` if `initializeRuntime` has not run yet. The handle is
/// zero-sized; the `Arc<dyn Bex>` lives in `bridge_cffi`. Mirrors
/// `bridge_python`'s module-level `get_runtime()`.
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
