#ifndef BAML_CFFI_H
#define BAML_CFFI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#  define BAML_CFFI_CALL __cdecl
#  if defined(BAML_CFFI_BUILD)
#    define BAML_CFFI_API __declspec(dllexport)
#  else
#    define BAML_CFFI_API __declspec(dllimport)
#  endif
#else
#  define BAML_CFFI_CALL
#  if defined(BAML_CFFI_BUILD) && (defined(__GNUC__) || defined(__clang__))
#    define BAML_CFFI_API __attribute__((visibility("default")))
#  else
#    define BAML_CFFI_API
#  endif
#endif

#define BAML_API_V1_ABI_VERSION 6

enum BamlCffiHandleType
#ifdef __cplusplus
  : int32_t
#endif
 {
  BAML_CFFI_HANDLE_TYPE_UNSPECIFIED = 0,
  BAML_CFFI_HANDLE_TYPE_UNTAGGED_BEX_HEAP = 2,
  BAML_CFFI_HANDLE_TYPE_FUNCTION_REF = 5,
  BAML_CFFI_HANDLE_TYPE_MEDIA_IMAGE = 6,
  BAML_CFFI_HANDLE_TYPE_MEDIA_AUDIO = 7,
  BAML_CFFI_HANDLE_TYPE_MEDIA_VIDEO = 8,
  BAML_CFFI_HANDLE_TYPE_MEDIA_PDF = 9,
  BAML_CFFI_HANDLE_TYPE_PROMPT_AST = 11,
  BAML_CFFI_HANDLE_TYPE_TAGGED_HEAP_HANDLE = 14,
  BAML_CFFI_HANDLE_TYPE_HOST_VALUE_CALLABLE = 15,
  BAML_CFFI_HANDLE_TYPE_HOST_VALUE_OPAQUE = 16,
  BAML_CFFI_HANDLE_TYPE_FUNCTION_SPEC = 17,
  BAML_CFFI_HANDLE_TYPE_RUNTIME_VALUE = 18,
  BAML_CFFI_HANDLE_TYPE_INVOCATION_STATE = 19,
  BAML_CFFI_HANDLE_TYPE_TRACE_RESERVATION = 20,
  BAML_CFFI_HANDLE_TYPE_HOST_VALUE_PIN = 21,
};
#ifndef __cplusplus
typedef int32_t BamlCffiHandleType;
#endif

enum BamlCffiMediaKind
#ifdef __cplusplus
  : int32_t
#endif
 {
  BAML_CFFI_MEDIA_KIND_UNSPECIFIED = 0,
  BAML_CFFI_MEDIA_KIND_IMAGE = 1,
  BAML_CFFI_MEDIA_KIND_AUDIO = 2,
  BAML_CFFI_MEDIA_KIND_PDF = 3,
  BAML_CFFI_MEDIA_KIND_VIDEO = 4,
};
#ifndef __cplusplus
typedef int32_t BamlCffiMediaKind;
#endif

enum BamlCffiStatus
#ifdef __cplusplus
  : uint32_t
#endif
 {
  BAML_CFFI_STATUS_OK = 0,
  BAML_CFFI_STATUS_INVALID_HANDLE = 1,
  BAML_CFFI_STATUS_TYPE_MISMATCH = 2,
  BAML_CFFI_STATUS_UNSUPPORTED_HANDLE_TYPE = 3,
  BAML_CFFI_STATUS_INTERNAL_ERROR = 4,
  BAML_CFFI_STATUS_UNEXPECTED_NULLPTR = 5,
};
#ifndef __cplusplus
typedef uint32_t BamlCffiStatus;
#endif

enum BamlBridgeLanguage
#ifdef __cplusplus
  : uint32_t
#endif
 {
  BAML_BRIDGE_LANGUAGE_NODE_JS = 1,
  BAML_BRIDGE_LANGUAGE_PYTHON = 2,
  BAML_BRIDGE_LANGUAGE_GO = 3,
  BAML_BRIDGE_LANGUAGE_RUST = 4,
  BAML_BRIDGE_LANGUAGE_C_SHARP = 5,
  BAML_BRIDGE_LANGUAGE_CPP = 6,
  BAML_BRIDGE_LANGUAGE_JAVA = 7,
  BAML_BRIDGE_LANGUAGE_SWIFT = 8,
  BAML_BRIDGE_LANGUAGE_WEB = 9,
  BAML_BRIDGE_LANGUAGE_RUBY = 10,
};
#ifndef __cplusplus
typedef uint32_t BamlBridgeLanguage;
#endif

typedef struct BamlBuffer {
  const int8_t *ptr;
  size_t len;
} BamlBuffer;

typedef struct BamlBuffer (*BamlVersionFn)(void);

typedef struct BamlBuffer (*BamlInitializeRuntimeFromBlobFn)(const uint8_t *bytecode, size_t length);

typedef void (*BamlFreeBufferFn)(struct BamlBuffer buffer);

typedef void (*BamlResultCallback)(uint32_t call_id, const int8_t *content, size_t length);

typedef void (*BamlRegisterCallbackFn)(BamlResultCallback callback);

typedef void (*BamlCallFunctionFn)(const uint8_t *encoded_args, size_t length, uint32_t callback_id);

typedef uint64_t (*BamlNewFunctionCallFn)(void);

typedef int32_t (*BamlCancelFunctionCallFn)(uint64_t id);

typedef void (*BamlHostDispatchCallback)(uint64_t host_value_key,
                                         uint32_t call_id,
                                         const uint8_t *args,
                                         size_t length);

typedef void (*BamlRegisterHostDispatchCallbackFn)(BamlHostDispatchCallback callback);

typedef void (*BamlHostReleaseCallback)(uint64_t host_value_key, uint64_t count);

typedef void (*BamlRegisterHostReleaseCallbackFn)(BamlHostReleaseCallback callback);

typedef void (*BamlCompleteHostCallFn)(uint32_t call_id, const int8_t *content, size_t length);

typedef BamlCffiStatus (*BamlHandleCloneFn)(uint64_t key, uint64_t *out_key);

typedef BamlCffiStatus (*BamlHandleReleaseFn)(uint64_t key);

typedef BamlCffiStatus (*BamlMediaConstructorFn)(int32_t media_kind,
                                                 const char *value,
                                                 const char *mime_type_or_null,
                                                 uint64_t *out_key,
                                                 int32_t *out_handle_type);

typedef BamlCffiStatus (*BamlMediaAccessorFn)(uint64_t key,
                                              int32_t handle_type,
                                              struct BamlBuffer *out);

typedef struct BamlBridgeInfoV1 {
  size_t struct_size;
  uint32_t language;
  const uint8_t *sdk_version;
  size_t sdk_version_len;
  const uint8_t *bridge_runtime_name;
  size_t bridge_runtime_name_len;
  const uint8_t *bridge_runtime_version;
  size_t bridge_runtime_version_len;
} BamlBridgeInfoV1;

typedef struct BamlBuffer (*BamlRegisterBridgeFn)(const struct BamlBridgeInfoV1 *info);

typedef void (*BamlUnhandledSpawnErrorCallback)(const int8_t *content,
                                                size_t length,
                                                int32_t cancelled);

typedef void (*BamlRegisterUnhandledSpawnErrorCallbackFn)(BamlUnhandledSpawnErrorCallback callback);

typedef struct BamlBuffer (*BamlShutdownRuntimeFn)(void);

typedef struct BamlBuffer (*BamlInitializeRuntimeFromBlobWithMetadataFn)(const uint8_t *bytecode,
                                                                         size_t length,
                                                                         const char *baml_toml);

typedef uint32_t (*BamlInvocationProtocolVersionFn)(void);

typedef BamlCffiStatus (*BamlInvocationClockNsFn)(uint64_t call_id, uint64_t *out_now);

typedef int32_t (*BamlReleaseFunctionCallFn)(uint64_t call_id);

typedef void (*BamlHostDispatchV2)(const uint8_t *request, size_t length);

typedef void (*BamlRegisterHostDispatchV2Fn)(BamlHostDispatchV2 callback);

typedef void (*BamlHostCancel)(uint32_t callback_id);

typedef void (*BamlRegisterHostCancelCallbackFn)(BamlHostCancel callback);

typedef BamlCffiStatus (*BamlTraceSelectionFn)(uint64_t call_id,
                                               uint64_t key,
                                               struct BamlBuffer *out_selection,
                                               uint64_t *out_reservation);

typedef BamlCffiStatus (*BamlInvocationContextFn)(uint64_t key, struct BamlBuffer *out_context);

typedef BamlCffiStatus (*BamlMediaFromFileContentFn)(int32_t media_kind,
                                                     const char *file,
                                                     const char *base64,
                                                     const char *mime_type_or_null,
                                                     uint64_t *out_key,
                                                     int32_t *out_handle_type);

typedef struct BamlApiV1 {
  uint32_t abi_version;
  size_t struct_size;
  BamlVersionFn version;
  BamlInitializeRuntimeFromBlobFn initialize_runtime_from_blob;
  BamlFreeBufferFn free_buffer;
  BamlRegisterCallbackFn register_callback;
  BamlCallFunctionFn call_function;
  BamlNewFunctionCallFn new_function_call;
  BamlCancelFunctionCallFn cancel_function_call;
  BamlRegisterHostDispatchCallbackFn register_host_dispatch_callback;
  BamlRegisterHostReleaseCallbackFn register_host_release_callback;
  BamlCompleteHostCallFn complete_host_call;
  BamlHandleCloneFn handle_clone;
  BamlHandleReleaseFn handle_release;
  BamlMediaConstructorFn media_from_url;
  BamlMediaConstructorFn media_from_file;
  BamlMediaConstructorFn media_from_base64;
  BamlMediaAccessorFn media_url;
  BamlMediaAccessorFn media_file;
  BamlMediaAccessorFn media_base64;
  BamlMediaAccessorFn media_mime_type;
  BamlRegisterBridgeFn register_bridge;
  BamlRegisterUnhandledSpawnErrorCallbackFn register_unhandled_spawn_error_callback;
  BamlShutdownRuntimeFn shutdown_runtime;
  BamlInitializeRuntimeFromBlobWithMetadataFn initialize_runtime_from_blob_with_metadata;
  BamlInvocationProtocolVersionFn invocation_protocol_version;
  BamlInvocationClockNsFn invocation_clock_ns;
  BamlReleaseFunctionCallFn release_function_call;
  BamlRegisterHostDispatchV2Fn register_host_dispatch_v2;
  BamlRegisterHostCancelCallbackFn register_host_cancel_callback;
  BamlTraceSelectionFn trace_selection;
  BamlInvocationContextFn invocation_context;
  BamlMediaAccessorFn media_name;
  BamlMediaFromFileContentFn media_from_file_content;
} BamlApiV1;

typedef const struct BamlApiV1 *(*BamlGetApiV1Fn)(void);

#ifdef __cplusplus
extern "C" {
#endif

BAML_CFFI_API const struct BamlApiV1 *baml_get_api_v1(void);

BAML_CFFI_API
BamlCffiStatus __testonly_seed_heap_handle(uint64_t slab_key,
                                           uint64_t *out_key,
                                           int32_t *out_handle_type);

BAML_CFFI_API
struct BamlBuffer initialize_runtime_from_blob_with_metadata(const uint8_t *bytecode,
                                                             size_t length,
                                                             const char *baml_toml);

#ifdef __cplusplus
}
#endif

#define BAML_API_V1_MIN_SIZE \
  (offsetof(BamlApiV1, media_from_file_content) + \
   sizeof(((BamlApiV1 *)0)->media_from_file_content))

static inline bool baml_api_v1_is_compatible(const BamlApiV1 *api) {
  return api != NULL && api->abi_version == BAML_API_V1_ABI_VERSION &&
         api->struct_size >= BAML_API_V1_MIN_SIZE;
}

#endif
