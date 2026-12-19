use super::{BamlBridgeInfoV1, ffi::handle::BamlCffiStatus};
use crate::Buffer;

pub const BAML_API_V1_ABI_VERSION: u32 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum BamlCffiMediaKind {
    Unspecified = 0,
    Image = 1,
    Audio = 2,
    Pdf = 3,
    Video = 4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum BamlCffiHandleType {
    Unspecified = 0,
    UntaggedBexHeap = 2,
    FunctionRef = 5,
    MediaImage = 6,
    MediaAudio = 7,
    MediaVideo = 8,
    MediaPdf = 9,
    PromptAst = 11,
    TaggedHeapHandle = 14,
    HostValueCallable = 15,
    HostValueOpaque = 16,
    FunctionSpec = 17,
    RuntimeValue = 18,
    InvocationState = 19,
    TraceReservation = 20,
    HostValuePin = 21,
}

pub type BamlResultCallback = extern "C" fn(call_id: u32, content: *const i8, length: usize);

pub type BamlHostDispatchCallback =
    extern "C" fn(host_value_key: u64, call_id: u32, args: *const u8, length: usize);

pub type BamlHostReleaseCallback = extern "C" fn(host_value_key: u64, count: u64);

pub type BamlUnhandledSpawnErrorCallback =
    extern "C" fn(content: *const i8, length: usize, cancelled: i32);

pub type BamlVersionFn = extern "C" fn() -> Buffer;
pub type BamlInitializeRuntimeFromBlobFn =
    extern "C" fn(bytecode: *const u8, length: usize) -> Buffer;
pub type BamlInitializeRuntimeFromBlobWithMetadataFn =
    extern "C" fn(bytecode: *const u8, length: usize, baml_toml: *const libc::c_char) -> Buffer;
pub type BamlFreeBufferFn = extern "C" fn(buffer: Buffer);
pub type BamlRegisterCallbackFn = extern "C" fn(callback: BamlResultCallback);
pub type BamlCallFunctionFn =
    extern "C" fn(encoded_args: *const u8, length: usize, callback_id: u32);
pub type BamlNewFunctionCallFn = extern "C" fn() -> u64;
pub type BamlCancelFunctionCallFn = extern "C" fn(id: u64) -> i32;
pub type BamlRegisterHostDispatchCallbackFn = extern "C" fn(callback: BamlHostDispatchCallback);
pub type BamlRegisterHostReleaseCallbackFn = extern "C" fn(callback: BamlHostReleaseCallback);
pub type BamlRegisterUnhandledSpawnErrorCallbackFn =
    extern "C" fn(callback: BamlUnhandledSpawnErrorCallback);
pub type BamlShutdownRuntimeFn = extern "C" fn() -> Buffer;
pub type BamlCompleteHostCallFn = extern "C" fn(call_id: u32, content: *const i8, length: usize);
pub type BamlHandleCloneFn = unsafe extern "C" fn(key: u64, out_key: *mut u64) -> BamlCffiStatus;
pub type BamlHandleReleaseFn = unsafe extern "C" fn(key: u64) -> BamlCffiStatus;
pub type BamlMediaConstructorFn = unsafe extern "C" fn(
    media_kind: i32,
    value: *const libc::c_char,
    mime_type_or_null: *const libc::c_char,
    out_key: *mut u64,
    out_handle_type: *mut i32,
) -> BamlCffiStatus;
pub type BamlMediaFromFileContentFn = unsafe extern "C" fn(
    media_kind: i32,
    file: *const libc::c_char,
    base64: *const libc::c_char,
    mime_type_or_null: *const libc::c_char,
    out_key: *mut u64,
    out_handle_type: *mut i32,
) -> BamlCffiStatus;
pub type BamlMediaAccessorFn =
    unsafe extern "C" fn(key: u64, handle_type: i32, out: *mut Buffer) -> BamlCffiStatus;
pub type BamlRegisterBridgeFn = unsafe extern "C" fn(info: *const BamlBridgeInfoV1) -> Buffer;
pub type BamlGetApiV1Fn = extern "C" fn() -> *const BamlApiV1;

pub type BamlHostDispatchV2 = extern "C" fn(request: *const u8, length: usize);
pub type BamlHostCancel = extern "C" fn(callback_id: u32);
pub type BamlInvocationProtocolVersionFn = extern "C" fn() -> u32;
pub type BamlInvocationClockNsFn =
    unsafe extern "C" fn(call_id: u64, out_now: *mut u64) -> BamlCffiStatus;
pub type BamlReleaseFunctionCallFn = extern "C" fn(call_id: u64) -> i32;
pub type BamlRegisterHostDispatchV2Fn = extern "C" fn(callback: BamlHostDispatchV2);
pub type BamlRegisterHostCancelCallbackFn = extern "C" fn(callback: BamlHostCancel);
pub type BamlTraceSelectionFn = unsafe extern "C" fn(
    call_id: u64,
    key: u64,
    out_selection: *mut Buffer,
    out_reservation: *mut u64,
) -> BamlCffiStatus;
pub type BamlInvocationContextFn =
    unsafe extern "C" fn(key: u64, out_context: *mut Buffer) -> BamlCffiStatus;

#[repr(C)]
pub struct BamlApiV1 {
    pub abi_version: u32,
    pub struct_size: usize,
    pub version: BamlVersionFn,
    pub initialize_runtime_from_blob: BamlInitializeRuntimeFromBlobFn,
    pub free_buffer: BamlFreeBufferFn,
    pub register_callback: BamlRegisterCallbackFn,
    pub call_function: BamlCallFunctionFn,
    pub new_function_call: BamlNewFunctionCallFn,
    pub cancel_function_call: BamlCancelFunctionCallFn,
    pub register_host_dispatch_callback: BamlRegisterHostDispatchCallbackFn,
    pub register_host_release_callback: BamlRegisterHostReleaseCallbackFn,
    pub complete_host_call: BamlCompleteHostCallFn,
    pub handle_clone: BamlHandleCloneFn,
    pub handle_release: BamlHandleReleaseFn,
    pub media_from_url: BamlMediaConstructorFn,
    pub media_from_file: BamlMediaConstructorFn,
    pub media_from_base64: BamlMediaConstructorFn,
    pub media_url: BamlMediaAccessorFn,
    pub media_file: BamlMediaAccessorFn,
    pub media_base64: BamlMediaAccessorFn,
    pub media_mime_type: BamlMediaAccessorFn,
    pub register_bridge: BamlRegisterBridgeFn,
    pub register_unhandled_spawn_error_callback: BamlRegisterUnhandledSpawnErrorCallbackFn,
    pub shutdown_runtime: BamlShutdownRuntimeFn,
    pub initialize_runtime_from_blob_with_metadata: BamlInitializeRuntimeFromBlobWithMetadataFn,
    pub invocation_protocol_version: BamlInvocationProtocolVersionFn,
    pub invocation_clock_ns: BamlInvocationClockNsFn,
    pub release_function_call: BamlReleaseFunctionCallFn,
    pub register_host_dispatch_v2: BamlRegisterHostDispatchV2Fn,
    pub register_host_cancel_callback: BamlRegisterHostCancelCallbackFn,
    pub trace_selection: BamlTraceSelectionFn,
    pub invocation_context: BamlInvocationContextFn,
    pub media_name: BamlMediaAccessorFn,
    pub media_from_file_content: BamlMediaFromFileContentFn,
}

static BAML_API_V1: BamlApiV1 = BamlApiV1 {
    abi_version: BAML_API_V1_ABI_VERSION,
    struct_size: std::mem::size_of::<BamlApiV1>(),
    version: crate::version,
    initialize_runtime_from_blob: crate::initialize_runtime_from_blob_ffi,
    free_buffer: crate::free_buffer,
    register_callback: crate::register_callback,
    call_function: crate::call_function,
    new_function_call: crate::new_function_call,
    cancel_function_call: crate::cancel_function_call,
    register_host_dispatch_callback: crate::register_host_dispatch_callback,
    register_host_release_callback: crate::register_host_release_callback,
    complete_host_call: crate::complete_host_call,
    handle_clone: crate::baml_handle_clone,
    handle_release: crate::baml_handle_release,
    media_from_url: crate::baml_media_from_url,
    media_from_file: crate::baml_media_from_file,
    media_from_base64: crate::baml_media_from_base64,
    media_url: crate::baml_media_url,
    media_file: crate::baml_media_file,
    media_base64: crate::baml_media_base64,
    media_mime_type: crate::baml_media_mime_type,
    register_bridge: crate::register_bridge_ffi,
    register_unhandled_spawn_error_callback: crate::register_unhandled_spawn_error_callback,
    shutdown_runtime: crate::shutdown_runtime_ffi,
    initialize_runtime_from_blob_with_metadata: crate::initialize_runtime_from_blob_with_metadata,
    invocation_protocol_version: crate::invocation_protocol_version,
    invocation_clock_ns: crate::invocation_clock_ns,
    release_function_call: crate::release_function_call,
    register_host_dispatch_v2: crate::register_host_dispatch_v2,
    register_host_cancel_callback: crate::register_host_cancel_callback,
    trace_selection: crate::trace_selection_ffi,
    invocation_context: crate::invocation_context_ffi,
    media_name: crate::baml_media_name,
    media_from_file_content: crate::baml_media_from_file_content,
};

#[unsafe(no_mangle)]
pub extern "C" fn baml_get_api_v1() -> *const BamlApiV1 {
    &BAML_API_V1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_v1_reports_its_exact_layout() {
        let api = unsafe { &*baml_get_api_v1() };
        assert_eq!(api.abi_version, BAML_API_V1_ABI_VERSION);
        assert_eq!(api.struct_size, std::mem::size_of::<BamlApiV1>());
    }

    #[test]
    fn a_changed_contract_uses_a_new_abi_revision() {
        assert_eq!(BAML_API_V1_ABI_VERSION, 6);
    }

    #[test]
    fn api_v1_contains_the_complete_production_cffi_surface() {
        macro_rules! assert_same_function {
            ($actual:expr, $expected:path) => {
                assert_eq!($actual as *const (), $expected as *const ());
            };
        }

        let api = unsafe { &*baml_get_api_v1() };
        assert_same_function!(api.version, crate::version);
        assert_same_function!(
            api.initialize_runtime_from_blob,
            crate::initialize_runtime_from_blob_ffi
        );
        assert_same_function!(api.free_buffer, crate::free_buffer);
        assert_same_function!(api.register_callback, crate::register_callback);
        assert_same_function!(api.call_function, crate::call_function);
        assert_same_function!(api.new_function_call, crate::new_function_call);
        assert_same_function!(api.cancel_function_call, crate::cancel_function_call);
        assert_same_function!(
            api.register_host_dispatch_callback,
            crate::register_host_dispatch_callback
        );
        assert_same_function!(
            api.register_host_release_callback,
            crate::register_host_release_callback
        );
        assert_same_function!(api.complete_host_call, crate::complete_host_call);
        assert_same_function!(api.handle_clone, crate::baml_handle_clone);
        assert_same_function!(api.handle_release, crate::baml_handle_release);
        assert_same_function!(api.media_from_url, crate::baml_media_from_url);
        assert_same_function!(api.media_from_file, crate::baml_media_from_file);
        assert_same_function!(api.media_from_base64, crate::baml_media_from_base64);
        assert_same_function!(api.media_url, crate::baml_media_url);
        assert_same_function!(api.media_file, crate::baml_media_file);
        assert_same_function!(api.media_base64, crate::baml_media_base64);
        assert_same_function!(api.media_mime_type, crate::baml_media_mime_type);
        assert_same_function!(api.media_name, crate::baml_media_name);
        assert_same_function!(
            api.media_from_file_content,
            crate::baml_media_from_file_content
        );
        assert_same_function!(api.register_bridge, crate::register_bridge_ffi);
        assert_same_function!(
            api.register_unhandled_spawn_error_callback,
            crate::register_unhandled_spawn_error_callback
        );
        assert_same_function!(api.shutdown_runtime, crate::shutdown_runtime_ffi);
        assert_same_function!(
            api.initialize_runtime_from_blob_with_metadata,
            crate::initialize_runtime_from_blob_with_metadata
        );
    }

    #[test]
    fn every_v1_field_retains_its_declared_function_type() {
        let api = unsafe { &*baml_get_api_v1() };
        let _: BamlVersionFn = api.version;
        let _: BamlInitializeRuntimeFromBlobFn = api.initialize_runtime_from_blob;
        let _: BamlFreeBufferFn = api.free_buffer;
        let _: BamlRegisterCallbackFn = api.register_callback;
        let _: BamlCallFunctionFn = api.call_function;
        let _: BamlNewFunctionCallFn = api.new_function_call;
        let _: BamlCancelFunctionCallFn = api.cancel_function_call;
        let _: BamlRegisterHostDispatchCallbackFn = api.register_host_dispatch_callback;
        let _: BamlRegisterHostReleaseCallbackFn = api.register_host_release_callback;
        let _: BamlCompleteHostCallFn = api.complete_host_call;
        let _: BamlHandleCloneFn = api.handle_clone;
        let _: BamlHandleReleaseFn = api.handle_release;
        let _: BamlMediaConstructorFn = api.media_from_url;
        let _: BamlMediaConstructorFn = api.media_from_file;
        let _: BamlMediaConstructorFn = api.media_from_base64;
        let _: BamlMediaAccessorFn = api.media_url;
        let _: BamlMediaAccessorFn = api.media_file;
        let _: BamlMediaAccessorFn = api.media_base64;
        let _: BamlMediaAccessorFn = api.media_mime_type;
        let _: BamlMediaAccessorFn = api.media_name;
        let _: BamlMediaFromFileContentFn = api.media_from_file_content;
        let _: BamlRegisterBridgeFn = api.register_bridge;
        let _: BamlRegisterUnhandledSpawnErrorCallbackFn =
            api.register_unhandled_spawn_error_callback;
        let _: BamlShutdownRuntimeFn = api.shutdown_runtime;
        let _: BamlInitializeRuntimeFromBlobWithMetadataFn =
            api.initialize_runtime_from_blob_with_metadata;
        let _: BamlGetApiV1Fn = baml_get_api_v1;
    }

    #[test]
    fn public_media_and_handle_discriminants_match_the_wire_contract() {
        use bridge_ctypes::baml_bridge::cffi::{BamlHandleType, MediaTypeEnum};

        let media_pairs = [
            (
                BamlCffiMediaKind::Unspecified,
                MediaTypeEnum::MediaTypeUnspecified,
            ),
            (BamlCffiMediaKind::Image, MediaTypeEnum::Image),
            (BamlCffiMediaKind::Audio, MediaTypeEnum::Audio),
            (BamlCffiMediaKind::Pdf, MediaTypeEnum::Pdf),
            (BamlCffiMediaKind::Video, MediaTypeEnum::Video),
        ];
        for (public, wire) in media_pairs {
            assert_eq!(public as i32, wire as i32);
        }

        let handle_pairs = [
            (
                BamlCffiHandleType::Unspecified,
                BamlHandleType::HandleUnspecified,
            ),
            (
                BamlCffiHandleType::UntaggedBexHeap,
                BamlHandleType::UntaggedBexHeap,
            ),
            (BamlCffiHandleType::FunctionRef, BamlHandleType::FunctionRef),
            (
                BamlCffiHandleType::MediaImage,
                BamlHandleType::AdtMediaImage,
            ),
            (
                BamlCffiHandleType::MediaAudio,
                BamlHandleType::AdtMediaAudio,
            ),
            (
                BamlCffiHandleType::MediaVideo,
                BamlHandleType::AdtMediaVideo,
            ),
            (BamlCffiHandleType::MediaPdf, BamlHandleType::AdtMediaPdf),
            (BamlCffiHandleType::PromptAst, BamlHandleType::AdtPromptAst),
            (
                BamlCffiHandleType::TaggedHeapHandle,
                BamlHandleType::AdtTaggedHeapHandle,
            ),
            (
                BamlCffiHandleType::HostValueCallable,
                BamlHandleType::HostValueCallable,
            ),
            (
                BamlCffiHandleType::HostValueOpaque,
                BamlHandleType::HostValueOpaque,
            ),
            (
                BamlCffiHandleType::FunctionSpec,
                BamlHandleType::AdtFunctionSpec,
            ),
            (
                BamlCffiHandleType::RuntimeValue,
                BamlHandleType::AdtRuntimeValue,
            ),
            (
                BamlCffiHandleType::InvocationState,
                BamlHandleType::InvocationState,
            ),
            (
                BamlCffiHandleType::TraceReservation,
                BamlHandleType::TraceReservation,
            ),
            (
                BamlCffiHandleType::HostValuePin,
                BamlHandleType::HostValuePin,
            ),
        ];
        for (public, wire) in handle_pairs {
            assert_eq!(public as i32, wire as i32);
        }
    }
}
