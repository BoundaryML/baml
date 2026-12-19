use std::collections::HashMap;

use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = stageRuntimeBytecode)]
#[allow(clippy::needless_pass_by_value)]
pub fn stage_runtime_bytecode(
    bytecode: JsValue,
    embedded_baml_toml: Option<String>,
) -> Result<(), JsValue> {
    let bytecode = match bytecode.as_string() {
        Some(encoded) => encoded.into_bytes(),
        None => js_sys::Uint8Array::new(&bytecode).to_vec(),
    };
    let sys_ops = sys_wasm::build()
        .map_err(|error| crate::errors::setup_error(crate::errors::CLIENT, error))?;
    bridge_cffi::stage_runtime_from_blob_with_sys_ops(
        &bytecode,
        embedded_baml_toml.as_deref(),
        sys_ops,
    )
    .map_err(|error| crate::errors::bridge_error(&error))
}

#[wasm_bindgen(js_name = stageRuntimeSources)]
pub fn stage_runtime_sources(root_path: &str, files: JsValue) -> Result<(), JsValue> {
    let files: HashMap<String, String> =
        serde_wasm_bindgen::from_value(files).map_err(|error| {
            crate::errors::setup_error(
                crate::errors::INVALID_ARGUMENT,
                format!("source files must be a record of string contents: {error}"),
            )
        })?;
    let sys_ops = sys_wasm::build()
        .map_err(|error| crate::errors::setup_error(crate::errors::CLIENT, error))?;
    bridge_cffi::stage_runtime_from_files_with_sys_ops(root_path, files, sys_ops)
        .map_err(|error| crate::errors::bridge_error(&error))
}

#[wasm_bindgen(js_name = shutdownRuntime)]
pub async fn shutdown_runtime() -> Result<(), JsValue> {
    bridge_cffi::shutdown_runtime(None)
        .await
        .map_err(|error| crate::errors::bridge_error(&error))
}

#[wasm_bindgen(js_name = callFunctionSync)]
pub fn call_function_sync(
    encoded_args: &[u8],
    kwargs: &JsValue,
    cancel: &JsValue,
) -> Result<Vec<u8>, JsValue> {
    let encoded_args = crate::encode::encode_request(encoded_args, kwargs, cancel, true)?;
    Ok(sys_wasm::with_web_sync_mode(|| {
        bridge_cffi::call_function_in_wasm_sync(&encoded_args)
    }))
}

#[wasm_bindgen(js_name = callFunction)]
pub fn call_function(
    encoded_args: &[u8],
    kwargs: &JsValue,
    cancel: &JsValue,
) -> Result<js_sys::Promise, JsValue> {
    let encoded_args = crate::encode::encode_request(encoded_args, kwargs, cancel, false)?;
    Ok(wasm_bindgen_futures::future_to_promise(async move {
        let bytes = bridge_cffi::call_function_in_wasm(&encoded_args).await;
        Ok(js_sys::Uint8Array::from(bytes.as_slice()).into())
    }))
}
