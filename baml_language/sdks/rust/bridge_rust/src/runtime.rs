use std::{
    collections::HashMap,
    ffi::CString,
    sync::atomic::{AtomicU32, Ordering},
};

use prost::Message as _;

use crate::{
    BamlValue, Error, SdkError, capi, completion, decode,
    encode::{ArgumentError, Arguments},
    wire,
};

pub fn initialize_from_bytecode(bytecode: &[u8]) -> Result<(), SdkError> {
    initialize_from_bytecode_with_metadata(bytecode, None)
}

pub fn initialize_from_bytecode_with_metadata(
    bytecode: &[u8],
    embedded_baml_toml: Option<&str>,
) -> Result<(), SdkError> {
    let api = capi::api()?;
    let manifest = embedded_baml_toml
        .map(CString::new)
        .transpose()
        .map_err(|_| SdkError::new("embedded baml.toml contains an interior NUL byte"))?;
    #[expect(unsafe_code)]
    let status = unsafe {
        match manifest.as_ref() {
            Some(manifest) => (api.initialize_runtime_from_blob_with_metadata)(
                bytecode.as_ptr(),
                bytecode.len(),
                manifest.as_ptr(),
            ),
            None => (api.initialize_runtime_from_blob)(bytecode.as_ptr(), bytecode.len()),
        }
    };
    api.take_status(status).map_err(SdkError::new)
}

pub fn shutdown() -> Result<(), SdkError> {
    let Some(api) = capi::loaded_api() else {
        return Ok(());
    };
    #[expect(unsafe_code)]
    let status = unsafe { (api.shutdown_runtime)() };
    api.take_status(status).map_err(SdkError::new)
}

static EXIT_HOOK_PID: AtomicU32 = AtomicU32::new(0);

pub(crate) fn shutdown_at_exit() {
    EXIT_HOOK_PID.store(std::process::id(), Ordering::Relaxed);
    #[expect(unsafe_code)]
    let status = unsafe { libc::atexit(shutdown_on_exit) };
    if status != 0 {
        log::warn!(
            "could not register the BAML runtime shutdown for process exit; \
             call baml_bridge::runtime::shutdown() before exiting",
        );
    }
}

extern "C" fn shutdown_on_exit() {
    if std::process::id() != EXIT_HOOK_PID.load(Ordering::Relaxed) {
        return;
    }
    if let Err(error) = shutdown() {
        log::warn!("BAML runtime shutdown at process exit failed: {error}");
    }
}

pub fn initialize_from_files(
    root_path: &str,
    files: &HashMap<String, String>,
) -> Result<(), SdkError> {
    let api = capi::api()?;
    let root = CString::new(root_path)
        .map_err(|_| SdkError::new("root path contains an interior NUL byte"))?;
    let files_json = serde_json::to_string(files)
        .map_err(|e| SdkError::new(format!("failed to encode source files: {e}")))?;
    let files_json = CString::new(files_json)
        .map_err(|_| SdkError::new("source contents contain an interior NUL byte"))?;
    #[expect(unsafe_code)]
    let ok = unsafe { (api.create_baml_runtime)(root.as_ptr(), files_json.as_ptr()) };
    if ok.is_null() {
        Err(SdkError::new(
            "failed to initialize the BAML runtime from source files \
             (details on the engine's diagnostic output)",
        ))
    } else {
        Ok(())
    }
}

pub fn invoke_sync<R: BamlValue, E: BamlValue>(
    fqn: &str,
    encode: impl FnOnce(&mut Arguments) -> Result<Vec<wire::BamlTyArg>, ArgumentError>,
) -> Result<R, Error<E>> {
    invoke_sync_with_options(fqn, encode, crate::invocation::InvocationOptions::default())
}

pub async fn invoke<R: BamlValue, E: BamlValue>(
    fqn: &str,
    encode: impl FnOnce(&mut Arguments) -> Result<Vec<wire::BamlTyArg>, ArgumentError>,
) -> Result<R, Error<E>> {
    invoke_with_options(fqn, encode, crate::invocation::InvocationOptions::default()).await
}

struct CallAllocation<'a> {
    api: &'a capi::Api,
    id: u64,
}

impl<'a> CallAllocation<'a> {
    fn new(api: &'a capi::Api) -> Result<Self, SdkError> {
        #[expect(unsafe_code)]
        let id = unsafe { (api.new_function_call)() };
        if id == 0 {
            return Err(SdkError::new("runtime call allocation failed"));
        }
        let allocation = Self { api, id };
        let mut now = 0;
        #[expect(unsafe_code)]
        let status = unsafe { (api.invocation_clock_ns)(id, &raw mut now) };
        if status != 0 {
            return Err(SdkError::new("runtime invocation clock is unavailable"));
        }
        Ok(allocation)
    }
    fn submitted(&mut self) {
        self.id = 0;
    }
}

impl Drop for CallAllocation<'_> {
    fn drop(&mut self) {
        if self.id != 0 {
            #[expect(unsafe_code)]
            unsafe {
                (self.api.release_function_call)(self.id);
            }
        }
    }
}

#[doc(hidden)]
pub fn invoke_sync_with_options<R: BamlValue, E: BamlValue>(
    fqn: &str,
    encode: impl FnOnce(&mut Arguments) -> Result<Vec<wire::BamlTyArg>, ArgumentError>,
    options: crate::invocation::InvocationOptions,
) -> Result<R, Error<E>> {
    if tokio::runtime::Handle::try_current().is_ok() && !crate::host_value::in_blocking_dispatch() {
        return Err(Error::CalledSyncFromAsync);
    }
    let receiver = dispatch_controlled(
        wire::call_function_args::CallTarget::FunctionName(fqn.to_string()),
        encode,
        options,
    )?;
    decode::decode_result(&receiver.wait_blocking())
}
#[doc(hidden)]
pub async fn invoke_with_options<R: BamlValue, E: BamlValue>(
    fqn: &str,
    encode: impl FnOnce(&mut Arguments) -> Result<Vec<wire::BamlTyArg>, ArgumentError>,
    options: crate::invocation::InvocationOptions,
) -> Result<R, Error<E>> {
    let receiver = dispatch_controlled(
        wire::call_function_args::CallTarget::FunctionName(fqn.to_string()),
        encode,
        options,
    )?;
    decode::decode_result(&receiver.wait().await)
}
#[doc(hidden)]
pub fn invoke_handle_sync_with_options<R: BamlValue, E: BamlValue>(
    handle: u64,
    encode: impl FnOnce(&mut Arguments) -> Result<(), ArgumentError>,
    options: crate::invocation::InvocationOptions,
) -> Result<R, Error<E>> {
    if tokio::runtime::Handle::try_current().is_ok() && !crate::host_value::in_blocking_dispatch() {
        return Err(Error::CalledSyncFromAsync);
    }
    let receiver = dispatch_controlled(
        handle_target(handle)?,
        |arguments| encode(arguments).map(|()| Vec::new()),
        options,
    )?;
    decode::decode_result(&receiver.wait_blocking())
}
#[doc(hidden)]
pub async fn invoke_handle_with_options<R: BamlValue, E: BamlValue>(
    handle: u64,
    encode: impl FnOnce(&mut Arguments) -> Result<(), ArgumentError>,
    options: crate::invocation::InvocationOptions,
) -> Result<R, Error<E>> {
    let receiver = dispatch_controlled(
        handle_target(handle)?,
        |arguments| encode(arguments).map(|()| Vec::new()),
        options,
    )?;
    decode::decode_result(&receiver.wait().await)
}

fn handle_target(handle: u64) -> Result<wire::call_function_args::CallTarget, SdkError> {
    if handle == 0 {
        return Err(SdkError::new("cannot invoke a zero BAML function handle"));
    }
    Ok(wire::call_function_args::CallTarget::FunctionHandle(handle))
}

pub(crate) fn dispatch_controlled<E>(
    target: wire::call_function_args::CallTarget,
    encode: impl FnOnce(&mut Arguments) -> Result<Vec<wire::BamlTyArg>, ArgumentError>,
    options: crate::invocation::InvocationOptions,
) -> Result<completion::Receiver, Error<E>> {
    let api = capi::api()?;
    crate::host_value::ensure_callbacks_registered(api);
    let mut allocation = CallAllocation::new(api)?;
    let call_id = allocation.id;
    let mut arguments = Arguments::new();
    let prepared = options.prepare(call_id, arguments.encoder())?;
    let type_args = encode(&mut arguments)?;
    let (kwargs, encoder) = arguments.into_parts();
    let args = wire::CallFunctionArgs {
        kwargs,
        type_args,
        call_id,
        invocation: Some(prepared.wire),
        call_target: Some(target),
    }
    .encode_to_vec();
    let mut receiver = completion::register(api);
    receiver.bind_call_id(call_id);
    #[expect(unsafe_code)]
    unsafe {
        (api.call_function)(args.as_ptr(), args.len(), receiver.dispatch_id());
    }
    allocation.submitted();
    encoder.commit();
    Ok(receiver)
}

#[cfg(test)]
mod tests {
    #[test]
    fn zero_function_handle_fails_before_loading_the_c_api() {
        let Err(error) = super::handle_target(0) else {
            panic!("a zero function handle must fail before dispatch")
        };
        assert_eq!(
            error.to_string(),
            "cannot invoke a zero BAML function handle"
        );
    }
}
