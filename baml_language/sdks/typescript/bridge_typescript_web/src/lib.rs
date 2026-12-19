#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[cfg(target_arch = "wasm32")]
pub mod encode;
#[cfg(target_arch = "wasm32")]
mod errors;
#[cfg(target_arch = "wasm32")]
pub mod handle;
#[cfg(target_arch = "wasm32")]
pub mod host_value;
#[cfg(target_arch = "wasm32")]
pub mod invocation;
#[cfg(target_arch = "wasm32")]
pub mod media;
#[cfg(target_arch = "wasm32")]
pub mod runtime;
#[cfg(target_arch = "wasm32")]
mod version;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(start)]
pub fn init() -> Result<(), JsValue> {
    bridge_cffi::register_bridge(bridge_cffi::BridgeInfo {
        language: bridge_cffi::BridgeLanguage::Web,
        bridge_runtime_name: version::BRIDGE_RUNTIME_NAME.to_string(),
        bridge_runtime_version: version::BRIDGE_RUNTIME_VERSION.to_string(),
        toolchain_version: version::TOOLCHAIN_VERSION.to_string(),
    })
    .map(|_| ())
    .map_err(|error| JsValue::from_str(&error))
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = configureWorkerdRuntime)]
pub fn configure_workerd_runtime() {
    bridge_cffi::configure_workerd_runtime();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = newFunctionCall)]
pub fn new_function_call() -> Result<u64, JsValue> {
    bridge_cffi::allocate_function_call().map_err(|error| crate::errors::bridge_error(&error))
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = cancelFunctionCall)]
pub fn cancel_function_call(call_id: u64) -> bool {
    bridge_cffi::cancel_function_call_by_id(call_id)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = getVersion)]
pub fn get_version() -> String {
    get_toolchain_version()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = getToolchainVersion)]
pub fn get_toolchain_version() -> String {
    version::TOOLCHAIN_VERSION.to_string()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = getBridgeRuntimeVersion)]
pub fn get_bridge_runtime_version() -> String {
    version::BRIDGE_RUNTIME_VERSION.to_string()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = releaseFunctionCall)]
pub fn release_function_call(call_id: u64) -> bool {
    bridge_cffi::release_function_call_by_id(call_id)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = invocationClockNs)]
pub fn invocation_clock_ns(call_id: u64) -> Result<u64, JsValue> {
    bridge_cffi::invocation_clock_by_id(call_id)
        .map_err(|error| crate::errors::bridge_error(&error))
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = invocationProtocolVersion)]
pub fn invocation_protocol_version() -> u32 {
    1
}
