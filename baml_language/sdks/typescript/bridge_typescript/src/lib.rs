//! bridge_typescript - napi-rs Node.js bindings for BAML using bex_engine.
//!
//! This crate provides the same API surface as `bridge_python`
//! but powered by napi-rs instead of PyO3.

#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "napi-rs registration wrappers are disabled in Rust unit-test builds"
    )
)]
mod encode;
mod errors;
pub mod handle;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "napi-rs registration wrappers are disabled in Rust unit-test builds"
    )
)]
mod host_instrumentation;
pub mod host_value;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "napi-rs registration wrappers are disabled in Rust unit-test builds"
    )
)]
mod invocation;
pub mod media;
pub mod runtime;
pub mod unhandled_spawn;
mod version;

use napi_derive::napi;

#[napi_derive::module_init]
fn init() {
    if let Err(error) = bridge_cffi::register_bridge(bridge_cffi::BridgeInfo {
        language: bridge_cffi::BridgeLanguage::NodeJs,
        bridge_runtime_name: version::BRIDGE_RUNTIME_NAME.to_string(),
        bridge_runtime_version: version::BRIDGE_RUNTIME_VERSION.to_string(),
        toolchain_version: version::TOOLCHAIN_VERSION.to_string(),
    }) {
        eprintln!("failed to register BAML Node.js bridge: {error}");
    }

    // Wire the bridge_cffi C entry points to this bridge's per-process
    // Node host-value registry. First-call-wins inside bridge_cffi, so
    // repeated module loads (rare under napi-rs, which loads each addon
    // once per Node process) are harmless.
    bridge_cffi::register_host_dispatch_v2(host_value::host_dispatch_callback);
    bridge_cffi::register_host_release_callback(host_value::host_release_callback);
}

#[napi]
pub fn get_version() -> &'static str {
    get_toolchain_version()
}

#[napi(js_name = "getToolchainVersion")]
pub fn get_toolchain_version() -> &'static str {
    version::TOOLCHAIN_VERSION
}

#[napi(js_name = "getBridgeRuntimeVersion")]
pub fn get_bridge_runtime_version() -> &'static str {
    version::BRIDGE_RUNTIME_VERSION
}

#[napi(js_name = "shutdownRuntime")]
/// Finalize the SDK lifetime, drain work and finish telemetry delivery.
/// Repeated calls are harmless; the OS process's exit outcome remains unknown.
/// BAML calls made afterwards fail. Runs automatically on `beforeExit`; await
/// it yourself before `process.exit()` or other early exits.
pub async fn shutdown_runtime() -> napi::Result<()> {
    bridge_cffi::shutdown_runtime(None)
        .await
        .map_err(errors::bridge_error_to_napi)
}

#[napi(js_name = "newFunctionCall")]
pub fn new_function_call() -> String {
    bridge_cffi::allocate_function_call_with_metadata(encode::registered_facts())
        .unwrap_or(0)
        .to_string()
}

#[napi(js_name = "cancelFunctionCall")]
pub fn cancel_function_call(call_id: String) -> napi::Result<bool> {
    let id = call_id.parse::<u64>().map_err(|_| {
        napi::Error::new(
            napi::Status::InvalidArg,
            "callId must be a decimal uint64 string",
        )
    })?;
    Ok(bridge_cffi::cancel_function_call_by_id(id))
}

#[napi(js_name = "releaseFunctionCall")]
pub fn release_function_call(call_id: String) -> napi::Result<bool> {
    let id = call_id
        .parse::<u64>()
        .map_err(|_| napi::Error::from_reason("invalid call ID"))?;
    Ok(bridge_cffi::release_function_call_by_id(id))
}

#[napi(js_name = "invocationClockNs")]
pub fn invocation_clock_ns(call_id: String) -> napi::Result<String> {
    let id = call_id
        .parse::<u64>()
        .map_err(|_| napi::Error::from_reason("invalid call ID"))?;
    bridge_cffi::invocation_clock_by_id(id)
        .map(|value| value.to_string())
        .map_err(errors::bridge_error_to_napi)
}
