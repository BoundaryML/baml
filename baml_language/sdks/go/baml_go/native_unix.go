//go:build (darwin || linux) && cgo

package baml_go

/*
#cgo linux LDFLAGS: -ldl
#cgo CFLAGS: -I${SRCDIR}/internal/cffi/include

#include "baml_cffi.h"
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

#if defined(__linux__)
#include <features.h>
#endif

static int baml_is_musl(void) {
#if defined(__linux__) && !defined(__GLIBC__)
	return 1;
#else
	return 0;
#endif
}

extern void bamlGoResultCallback(uint32_t call_id, int8_t *content, size_t length);
extern void bamlGoUnhandledSpawnErrorCallback(int8_t *content, size_t length, int32_t cancelled);
extern void bamlGoHostDispatchV2(uint8_t *args, size_t length);
extern void bamlGoHostCancel(uint32_t call_id);
extern void bamlGoHostRelease(uint64_t host_value_key, uint64_t count);

static void baml_go_result_callback(uint32_t call_id, const int8_t *content, size_t length) {
	bamlGoResultCallback(call_id, (int8_t *)content, length);
}
static void baml_go_host_dispatch(const uint8_t *args, size_t length) {
	bamlGoHostDispatchV2((uint8_t *)args, length);
}
static void baml_go_host_cancel(uint32_t call_id) { bamlGoHostCancel(call_id); }
static void baml_go_host_release(uint64_t host_value_key, uint64_t count) { bamlGoHostRelease(host_value_key, count); }

static void baml_go_unhandled_spawn_error_callback(const int8_t *content, size_t length, int32_t cancelled) {
	bamlGoUnhandledSpawnErrorCallback((int8_t *)content, length, cancelled);
}

static void *baml_library_handle = NULL;
static const BamlApiV1 *baml_api = NULL;
static char baml_loader_error[512];

static const char *baml_open_library(const char *path) {
	if (baml_api != NULL) {
		return NULL;
	}

	dlerror();
	void *handle = dlopen(path, RTLD_NOW | RTLD_LOCAL);
	if (handle == NULL) {
		const char *error = dlerror();
		snprintf(baml_loader_error, sizeof(baml_loader_error), "dlopen: %s", error == NULL ? "unknown error" : error);
		return baml_loader_error;
	}

	dlerror();
	void *symbol = dlsym(handle, "baml_get_api_v1");
	const char *symbol_error = dlerror();
	if (symbol_error != NULL || symbol == NULL) {
		snprintf(baml_loader_error, sizeof(baml_loader_error), "dlsym(baml_get_api_v1): %s", symbol_error == NULL ? "symbol not found" : symbol_error);
		dlclose(handle);
		return baml_loader_error;
	}

	const BamlApiV1 *api = ((BamlGetApiV1Fn)symbol)();
	if (api == NULL) {
		snprintf(baml_loader_error, sizeof(baml_loader_error), "baml_get_api_v1 returned NULL");
		dlclose(handle);
		return baml_loader_error;
	}
	if (!baml_api_v1_is_compatible(api)) {
		if (api->abi_version != BAML_API_V1_ABI_VERSION) {
			snprintf(baml_loader_error, sizeof(baml_loader_error), "unsupported BAML ABI version %u (expected %u)", api->abi_version, BAML_API_V1_ABI_VERSION);
		} else {
			snprintf(baml_loader_error, sizeof(baml_loader_error), "truncated BAML ABI v1 table: got %zu bytes, need at least %zu", api->struct_size, (size_t)BAML_API_V1_MIN_SIZE);
		}
		dlclose(handle);
		return baml_loader_error;
	}
	const size_t required_size = sizeof(BamlApiV1);
	if (api->struct_size < required_size) {
		snprintf(baml_loader_error, sizeof(baml_loader_error), "truncated BAML ABI v1 table: got %zu bytes, need at least %zu", api->struct_size, required_size);
		dlclose(handle);
		return baml_loader_error;
	}
	if (api->version == NULL || api->initialize_runtime_from_blob == NULL ||
		api->free_buffer == NULL || api->register_callback == NULL ||
		api->call_function == NULL || api->new_function_call == NULL ||
		api->cancel_function_call == NULL ||
		api->register_host_dispatch_callback == NULL ||
		api->register_host_release_callback == NULL ||
		api->complete_host_call == NULL || api->handle_clone == NULL ||
		api->handle_release == NULL || api->media_from_url == NULL ||
		api->media_from_file == NULL || api->media_from_base64 == NULL ||
		api->media_url == NULL || api->media_file == NULL ||
		api->media_name == NULL || api->media_from_file_content == NULL ||
		api->media_base64 == NULL || api->media_mime_type == NULL ||
		api->register_bridge == NULL ||
		api->register_unhandled_spawn_error_callback == NULL ||
		api->shutdown_runtime == NULL ||
		api->initialize_runtime_from_blob_with_metadata == NULL ||
		api->invocation_clock_ns == NULL || api->release_function_call == NULL ||
		api->register_host_dispatch_v2 == NULL ||
		api->register_host_cancel_callback == NULL || api->invocation_protocol_version == NULL || api->trace_selection == NULL || api->invocation_context == NULL) {
		snprintf(baml_loader_error, sizeof(baml_loader_error), "BAML ABI v1 table contains a NULL required function");
		dlclose(handle);
		return baml_loader_error;
	}

	baml_library_handle = handle;
	baml_api = api;
	return NULL;
}

static void baml_close_library_after_load_failure(void) {
	if (baml_library_handle != NULL) {
		dlclose(baml_library_handle);
	}
	baml_library_handle = NULL;
	baml_api = NULL;
}

static BamlBuffer baml_version(void) { return baml_api->version(); }
static BamlBuffer baml_register_go_bridge(const uint8_t *runtime_name, size_t runtime_name_length, const uint8_t *sdk_version, size_t length, const uint8_t *runtime_version, size_t runtime_version_length) {
	const BamlBridgeInfoV1 info = {
		.struct_size = sizeof(BamlBridgeInfoV1),
		.language = BAML_BRIDGE_LANGUAGE_GO,
		.sdk_version = sdk_version,
		.sdk_version_len = length,
		.bridge_runtime_name = runtime_name,
		.bridge_runtime_name_len = runtime_name_length,
		.bridge_runtime_version = runtime_version,
		.bridge_runtime_version_len = runtime_version_length,
	};
	return baml_api->register_bridge(&info);
}
static BamlBuffer baml_initialize(const uint8_t *bytecode, size_t length) {
	return baml_api->initialize_runtime_from_blob(bytecode, length);
}
static BamlBuffer baml_initialize_with_metadata(const uint8_t *bytecode, size_t length, const char *baml_toml) {
	return baml_api->initialize_runtime_from_blob_with_metadata(bytecode, length, baml_toml);
}
static void baml_free_buffer(BamlBuffer buffer) { baml_api->free_buffer(buffer); }
static void baml_register_go_callback(void) {
	baml_api->register_callback(baml_go_result_callback);
	baml_api->register_host_dispatch_v2(baml_go_host_dispatch);
	baml_api->register_host_cancel_callback(baml_go_host_cancel);
	baml_api->register_host_release_callback(baml_go_host_release);
}
static void baml_register_go_unhandled_spawn_error_callback(void) { baml_api->register_unhandled_spawn_error_callback(baml_go_unhandled_spawn_error_callback); }
static BamlBuffer baml_shutdown(void) { return baml_api->shutdown_runtime(); }
static uint64_t baml_new_function_call(void) { return baml_api->new_function_call(); }
static int32_t baml_release_function_call(uint64_t id) { return baml_api->release_function_call(id); }
static uint32_t baml_trace_selection(uint64_t id, uint64_t key, BamlBuffer *out, uint64_t *owner) { return baml_api->trace_selection(id, key, out, owner); }
static uint32_t baml_invocation_context(uint64_t key, BamlBuffer *out) { return baml_api->invocation_context(key, out); }
static uint32_t baml_invocation_clock_ns(uint64_t id, uint64_t *out) { return baml_api->invocation_clock_ns(id, out); }
static void baml_call_function(const uint8_t *args, size_t length, uint32_t callback_id) {
	baml_api->call_function(args, length, callback_id);
}
static int32_t baml_cancel_function_call(uint64_t call_id) { return baml_api->cancel_function_call(call_id); }
static void baml_complete_host_call_go(uint32_t call_id, const uint8_t *content, size_t length) { baml_api->complete_host_call(call_id, (const int8_t *)content, length); }
static uint32_t baml_handle_clone_go(uint64_t key, uint64_t *out_key) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->handle_clone(key, out_key); }
static uint32_t baml_handle_release_go(uint64_t key) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->handle_release(key); }
static uint32_t baml_media_from_url_go(int32_t kind, const char *value, const char *mime_type, uint64_t *out_key, int32_t *out_handle_type) {
	return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_from_url(kind, value, mime_type, out_key, out_handle_type);
}
static uint32_t baml_media_from_base64_go(int32_t kind, const char *value, const char *mime_type, uint64_t *out_key, int32_t *out_handle_type) {
	return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_from_base64(kind, value, mime_type, out_key, out_handle_type);
}
static uint32_t baml_media_url_go(uint64_t key, int32_t handle_type, BamlBuffer *out) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_url(key, handle_type, out); }
static uint32_t baml_media_name_go(uint64_t key, int32_t handle_type, BamlBuffer *out) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_name(key, handle_type, out); }
static uint32_t baml_media_from_file_content_go(int32_t kind, const char *file, const char *base64, const char *mime_type, uint64_t *out_key, int32_t *out_handle_type) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_from_file_content(kind, file, base64, mime_type, out_key, out_handle_type); }
static uint32_t baml_media_base64_go(uint64_t key, int32_t handle_type, BamlBuffer *out) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_base64(key, handle_type, out); }
static uint32_t baml_media_mime_type_go(uint64_t key, int32_t handle_type, BamlBuffer *out) { return baml_api == NULL ? BAML_CFFI_STATUS_INTERNAL_ERROR : baml_api->media_mime_type(key, handle_type, out); }
*/
import "C"

import (
	"fmt"
	"runtime"
	"unsafe"

	"github.com/boundaryml/baml-go/internal/cffi"
)

func nativeOpen(path string) (string, error) {
	cPath := C.CString(path)
	defer C.free(unsafe.Pointer(cPath))
	if message := C.baml_open_library(cPath); message != nil {
		return "", fmt.Errorf("load BAML runtime %q: %s", path, C.GoString(message))
	}
	buffer := C.baml_version()
	if buffer.ptr == nil || buffer.len == 0 {
		if buffer.ptr != nil {
			C.baml_free_buffer(buffer)
		}
		C.baml_close_library_after_load_failure()
		return "", fmt.Errorf("load BAML runtime %q: runtime returned an empty version", path)
	}
	version := C.GoStringN((*C.char)(unsafe.Pointer(buffer.ptr)), C.int(buffer.len))
	C.baml_free_buffer(buffer)
	return version, nil
}

func nativeCloseAfterLoadFailure() { C.baml_close_library_after_load_failure() }

func nativeRegisterBridge(runtimeName string, sdkVersion string, runtimeVersion string) error {
	nameBytes := []byte(runtimeName)
	bytes := []byte(sdkVersion)
	runtimeBytes := []byte(runtimeVersion)
	var namePointer *C.uint8_t
	var pointer *C.uint8_t
	var runtimePointer *C.uint8_t
	if len(nameBytes) != 0 {
		namePointer = (*C.uint8_t)(unsafe.Pointer(&nameBytes[0]))
	}
	if len(bytes) != 0 {
		pointer = (*C.uint8_t)(unsafe.Pointer(&bytes[0]))
	}
	if len(runtimeBytes) != 0 {
		runtimePointer = (*C.uint8_t)(unsafe.Pointer(&runtimeBytes[0]))
	}
	buffer := C.baml_register_go_bridge(namePointer, C.size_t(len(nameBytes)), pointer, C.size_t(len(bytes)), runtimePointer, C.size_t(len(runtimeBytes)))
	defer C.baml_free_buffer(buffer)
	if buffer.len == 0 {
		return nil
	}
	message := C.GoBytes(unsafe.Pointer(buffer.ptr), C.int(buffer.len))
	return fmt.Errorf("%s", message)
}

func nativeInitialize(bytecode []byte, embeddedBamlToml string) error {
	var pointer *C.uint8_t
	if len(bytecode) != 0 {
		pointer = (*C.uint8_t)(unsafe.Pointer(&bytecode[0]))
	}
	var buffer C.BamlBuffer
	if embeddedBamlToml == "" {
		buffer = C.baml_initialize(pointer, C.size_t(len(bytecode)))
	} else {
		manifest := C.CString(embeddedBamlToml)
		defer C.free(unsafe.Pointer(manifest))
		buffer = C.baml_initialize_with_metadata(pointer, C.size_t(len(bytecode)), manifest)
	}
	defer C.baml_free_buffer(buffer)
	if buffer.len == 0 {
		return nil
	}
	message := C.GoBytes(unsafe.Pointer(buffer.ptr), C.int(buffer.len))
	return fmt.Errorf("%s", message)
}

func nativeRegisterUnhandledSpawnErrorCallback() {
	C.baml_register_go_unhandled_spawn_error_callback()
}

func nativeShutdown() error {
	buffer := C.baml_shutdown()
	defer C.baml_free_buffer(buffer)
	if buffer.len == 0 {
		return nil
	}
	return fmt.Errorf("shutdown BAML runtime: %s", C.GoBytes(unsafe.Pointer(buffer.ptr), C.int(buffer.len)))
}

func nativeRegisterCallback() { C.baml_register_go_callback() }

func nativeNewFunctionCall() uint64       { return uint64(C.baml_new_function_call()) }
func nativeReleaseFunctionCall(id uint64) { C.baml_release_function_call(C.uint64_t(id)) }
func nativeInvocationClockNs(id uint64) (uint64, error) {
	var value C.uint64_t
	if status := C.baml_invocation_clock_ns(C.uint64_t(id), &value); status != C.BAML_CFFI_STATUS_OK {
		return 0, fmt.Errorf("BAML invocation clock failed: status %d", status)
	}
	return uint64(value), nil
}

func nativeCall(encoded []byte, callbackID uint32) {
	var encodedPointer *C.uint8_t
	if len(encoded) != 0 {
		encodedPointer = (*C.uint8_t)(unsafe.Pointer(&encoded[0]))
	}
	C.baml_call_function(encodedPointer, C.size_t(len(encoded)), C.uint32_t(callbackID))
}

func nativeCancel(callID uint64) int32 {
	return int32(C.baml_cancel_function_call(C.uint64_t(callID)))
}

func nativeCompleteHostCall(callID uint32, content []byte) {
	var pointer *C.uint8_t
	if len(content) != 0 {
		pointer = (*C.uint8_t)(unsafe.Pointer(&content[0]))
	}
	C.baml_complete_host_call_go(C.uint32_t(callID), pointer, C.size_t(len(content)))
}

func nativeHandleClone(key uint64) (uint64, error) {
	var cloned C.uint64_t
	status := uint32(C.baml_handle_clone_go(C.uint64_t(key), &cloned))
	if err := nativeHandleStatus("clone BAML handle", status); err != nil {
		return 0, err
	}
	if cloned == 0 {
		return 0, fmt.Errorf("clone BAML handle: runtime returned a zero handle")
	}
	return uint64(cloned), nil
}

func nativeHandleRelease(key uint64) {
	_ = C.baml_handle_release_go(C.uint64_t(key))
}

func nativeMediaConstruct(operation mediaConstructor, kind cffi.MediaTypeEnum, value string, mimeType *string) (uint64, cffi.BamlHandleType, error) {
	cValue := C.CString(value)
	defer C.free(unsafe.Pointer(cValue))
	var cMimeType *C.char
	if mimeType != nil {
		cMimeType = C.CString(*mimeType)
		defer C.free(unsafe.Pointer(cMimeType))
	}
	var key C.uint64_t
	var handleType C.int32_t
	var status C.uint32_t
	switch operation {
	case mediaFromURL:
		status = C.baml_media_from_url_go(C.int32_t(kind), cValue, cMimeType, &key, &handleType)
	case mediaFromBase64:
		status = C.baml_media_from_base64_go(C.int32_t(kind), cValue, cMimeType, &key, &handleType)
	default:
		return 0, cffi.BamlHandleType_HANDLE_UNSPECIFIED, fmt.Errorf("unknown BAML media constructor %d", operation)
	}
	if err := nativeHandleStatus(operation.String(), uint32(status)); err != nil {
		return 0, cffi.BamlHandleType_HANDLE_UNSPECIFIED, err
	}
	return uint64(key), cffi.BamlHandleType(handleType), nil
}

func nativeMediaFromFileContent(kind cffi.MediaTypeEnum, file string, base64 string, mimeType *string) (uint64, cffi.BamlHandleType, error) {
	cFile := C.CString(file)
	defer C.free(unsafe.Pointer(cFile))
	cBase64 := C.CString(base64)
	defer C.free(unsafe.Pointer(cBase64))
	var cMimeType *C.char
	if mimeType != nil {
		cMimeType = C.CString(*mimeType)
		defer C.free(unsafe.Pointer(cMimeType))
	}
	var key C.uint64_t
	var handleType C.int32_t
	status := C.baml_media_from_file_content_go(C.int32_t(kind), cFile, cBase64, cMimeType, &key, &handleType)
	if err := nativeHandleStatus(mediaFromFileContent.String(), uint32(status)); err != nil {
		return 0, cffi.BamlHandleType_HANDLE_UNSPECIFIED, err
	}
	return uint64(key), cffi.BamlHandleType(handleType), nil
}

func nativeMediaAccess(operation mediaAccessor, key uint64, handleType cffi.BamlHandleType) (*string, error) {
	var buffer C.BamlBuffer
	var status C.uint32_t
	switch operation {
	case mediaURL:
		status = C.baml_media_url_go(C.uint64_t(key), C.int32_t(handleType), &buffer)
	case mediaName:
		status = C.baml_media_name_go(C.uint64_t(key), C.int32_t(handleType), &buffer)
	case mediaBase64:
		status = C.baml_media_base64_go(C.uint64_t(key), C.int32_t(handleType), &buffer)
	case mediaMIMEType:
		status = C.baml_media_mime_type_go(C.uint64_t(key), C.int32_t(handleType), &buffer)
	default:
		return nil, fmt.Errorf("unknown BAML media accessor %d", operation)
	}
	if err := nativeHandleStatus(operation.String(), uint32(status)); err != nil {
		return nil, err
	}
	defer C.baml_free_buffer(buffer)
	hasPointer := buffer.ptr != nil
	if err := validateNativeMediaBuffer(hasPointer, uint64(buffer.len)); err != nil {
		return nil, fmt.Errorf("%s: %w", operation, err)
	}
	if !hasPointer {
		return nil, nil
	}
	bytes := C.GoBytes(unsafe.Pointer(buffer.ptr), C.int(buffer.len))
	value := string(bytes)
	return &value, nil
}

func nativeRuntimeTarget() (string, error) {
	switch runtime.GOOS {
	case "darwin":
		switch runtime.GOARCH {
		case "arm64":
			return "aarch64-apple-darwin", nil
		case "amd64":
			return "x86_64-apple-darwin", nil
		}
	case "linux":
		libc := "gnu"
		if C.baml_is_musl() != 0 {
			libc = "musl"
		}
		switch runtime.GOARCH {
		case "arm64":
			return "aarch64-unknown-linux-" + libc, nil
		case "amd64":
			return "x86_64-unknown-linux-" + libc, nil
		}
	}
	return "", fmt.Errorf("BAML has no released native runtime target for %s/%s", runtime.GOOS, runtime.GOARCH)
}

//export bamlGoResultCallback
func bamlGoResultCallback(callID C.uint32_t, content *C.int8_t, length C.size_t) {
	value, ok := pendingCalls.LoadAndDelete(uint32(callID))
	if !ok {
		// The caller stopped waiting (see abandonPendingCall). Nobody will
		// decode this result, so release the handles it holds.
		releaseAbandonedResult(C.GoBytes(unsafe.Pointer(content), C.int(length)))
		return
	}
	call := value.(*pendingCall)
	payload := C.GoBytes(unsafe.Pointer(content), C.int(length))
	call.result <- payload
}

//export bamlGoUnhandledSpawnErrorCallback
func bamlGoUnhandledSpawnErrorCallback(content *C.int8_t, length C.size_t, cancelled C.int32_t) {
	payload := C.GoBytes(unsafe.Pointer(content), C.int(length))
	go reportUnhandledSpawnError(payload, cancelled != 0)
}

//export bamlGoHostDispatchV2
func bamlGoHostDispatchV2(content *C.uint8_t, length C.size_t) {
	if content == nil || uint64(length) > uint64(^uint32(0)>>1) {
		return
	}
	dispatchHostInvocation(C.GoBytes(unsafe.Pointer(content), C.int(length)))
}

//export bamlGoHostCancel
func bamlGoHostCancel(callID C.uint32_t) { cancelHostInvocation(uint32(callID)) }

//export bamlGoHostRelease
func bamlGoHostRelease(hostValueKey, count C.uint64_t) {
	releaseHostValue(uint64(hostValueKey), uint64(count))
}

func nativeTraceSelection(id, key uint64) ([]byte, uint64, error) {
	var output C.BamlBuffer
	var owner C.uint64_t
	if status := C.baml_trace_selection(C.uint64_t(id), C.uint64_t(key), &output, &owner); status != C.BAML_CFFI_STATUS_OK {
		return nil, 0, fmt.Errorf("invalid trace selection: status %d", status)
	}
	defer C.baml_free_buffer(output)
	return C.GoBytes(unsafe.Pointer(output.ptr), C.int(output.len)), uint64(owner), nil
}
func nativeInvocationContext(key uint64) ([]byte, error) {
	var output C.BamlBuffer
	if status := C.baml_invocation_context(C.uint64_t(key), &output); status != C.BAML_CFFI_STATUS_OK {
		return nil, fmt.Errorf("invalid invocation context: status %d", status)
	}
	defer C.baml_free_buffer(output)
	return C.GoBytes(unsafe.Pointer(output.ptr), C.int(output.len)), nil
}
