use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Once, OnceLock},
};

use bex_project::{ConcreteMediaKind, MediaValue};
use bridge_cffi::handle_cffi::media_kind_from_proto;
use bridge_ctypes::{CffiHandleTableEntry, HANDLE_TABLE, TableKey};
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue},
    sys::{jboolean, jint, jlong},
};

fn call_sync_to_bytes(args_proto: &[u8]) -> Vec<u8> {
    let request = (|| -> Result<_, bridge_cffi::BridgeError> {
        let request = bridge_cffi::decode_invocation_request(args_proto)?;
        let rt = bridge_cffi::get_tokio_runtime()?;
        Ok((request, rt))
    })();

    let (request, rt) = match request {
        Ok(v) => v,
        Err(e) => return bridge_cffi::error_to_outbound(e),
    };

    rt.block_on(bridge_cffi::execute_invocation(request))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeInitFromBytecode(
    mut env: JNIEnv<'_>,
    class: JClass<'_>,
    bytecode: JByteArray<'_>,
    embedded_baml_toml: JString<'_>,
    bridge_runtime_version: JString<'_>,
    toolchain_version: JString<'_>,
) {
    if let Err(e) = ensure_completion_route(&mut env, &class) {
        throw_runtime_exception(
            &mut env,
            &format!("failed to wire host-callback route: {e}"),
        );
        return;
    }
    REGISTER_HOST_CALLBACKS.call_once(|| {
        bridge_cffi::register_host_dispatch_v2(host_dispatch_trampoline);
        bridge_cffi::register_host_cancel_callback(host_cancel_trampoline);
        bridge_cffi::register_host_release_callback(host_release_trampoline);
        bridge_cffi::register_unhandled_spawn_error_callback(unhandled_spawn_error_trampoline);
    });

    let bridge_runtime_version: String = match env.get_string(&bridge_runtime_version) {
        Ok(value) => value.into(),
        Err(e) => {
            throw_runtime_exception(
                &mut env,
                &format!("failed to read bridge runtime version: {e}"),
            );
            return;
        }
    };
    let toolchain_version: String = match env.get_string(&toolchain_version) {
        Ok(value) => value.into(),
        Err(e) => {
            throw_runtime_exception(&mut env, &format!("failed to read toolchain version: {e}"));
            return;
        }
    };
    if let Err(e) = bridge_cffi::register_bridge(bridge_cffi::BridgeInfo {
        language: bridge_cffi::BridgeLanguage::Java,
        bridge_runtime_name: BRIDGE_RUNTIME_NAME.to_string(),
        bridge_runtime_version,
        toolchain_version,
    }) {
        throw_runtime_exception(&mut env, &format!("BAML bridge registration failed: {e}"));
        return;
    }
    let bytes = match env.convert_byte_array(&bytecode) {
        Ok(b) => b,
        Err(e) => {
            throw_runtime_exception(&mut env, &format!("failed to read bytecode array: {e}"));
            return;
        }
    };
    let embedded_baml_toml: Option<String> = if embedded_baml_toml.is_null() {
        None
    } else {
        match env.get_string(&embedded_baml_toml) {
            Ok(value) => Some(value.into()),
            Err(e) => {
                throw_runtime_exception(
                    &mut env,
                    &format!("failed to read embedded baml.toml: {e}"),
                );
                return;
            }
        }
    };

    if let Err(e) = bridge_cffi::initialize_runtime_from_blob(&bytes, embedded_baml_toml.as_deref())
    {
        throw_runtime_exception_exact(&mut env, &e.to_string());
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeShutdownRuntime(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    let result = bridge_cffi::get_tokio_runtime()
        .and_then(|runtime| runtime.block_on(bridge_cffi::shutdown_runtime(None)));
    if let Err(error) = result {
        throw_runtime_exception(&mut env, &format!("runtime shutdown failed: {error}"));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeCallSync<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    encoded_args: JByteArray<'local>,
) -> JByteArray<'local> {
    let args_proto = match env.convert_byte_array(&encoded_args) {
        Ok(b) => b,
        Err(e) => {
            throw_runtime_exception(&mut env, &format!("failed to read args array: {e}"));
            return JByteArray::default();
        }
    };

    let out = call_sync_to_bytes(&args_proto);

    match env.byte_array_from_slice(&out) {
        Ok(arr) => arr,
        Err(e) => {
            throw_runtime_exception(&mut env, &format!("failed to allocate result array: {e}"));
            JByteArray::default()
        }
    }
}

static JVM: OnceLock<JavaVM> = OnceLock::new();

static BAML_FFI_CLASS: OnceLock<GlobalRef> = OnceLock::new();

const COMPLETE_CALL_METHOD: &str = "completeCall";
const COMPLETE_CALL_SIG: &str = "(J[B)V";

const HOST_DISPATCH_METHOD: &str = "hostDispatch";
const HOST_DISPATCH_SIG: &str = "(JJ[BJ[B)V";
const HOST_RELEASE_METHOD: &str = "hostRelease";
const HOST_RELEASE_SIG: &str = "(JJ)V";
const UNHANDLED_SPAWN_ERROR_METHOD: &str = "unhandledSpawnError";
const UNHANDLED_SPAWN_ERROR_SIG: &str = "([BZ)V";

static REGISTER_HOST_CALLBACKS: Once = Once::new();
const BRIDGE_RUNTIME_NAME: &str = "com.boundaryml:baml-bridge";

fn ensure_completion_route(
    env: &mut JNIEnv<'_>,
    class: &JClass<'_>,
) -> Result<(), jni::errors::Error> {
    if JVM.get().is_none() {
        let _ = JVM.set(env.get_java_vm()?);
    }
    if BAML_FFI_CLASS.get().is_none() {
        let _ = BAML_FFI_CLASS.set(env.new_global_ref(class)?);
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeCallAsync<'local>(
    mut env: JNIEnv<'local>,
    class: JClass<'local>,
    call_id: jlong,
    encoded_args: JByteArray<'local>,
) {
    if let Err(e) = ensure_completion_route(&mut env, &class) {
        throw_runtime_exception(
            &mut env,
            &format!("failed to wire async completion route: {e}"),
        );
        return;
    }

    let args_proto = match env.convert_byte_array(&encoded_args) {
        Ok(b) => b,
        Err(e) => {
            throw_runtime_exception(&mut env, &format!("failed to read args array: {e}"));
            return;
        }
    };

    spawn_async_call(call_id as u64, args_proto);
}

fn spawn_async_call(call_id: u64, args_proto: Vec<u8>) {
    let request = (|| -> Result<_, bridge_cffi::BridgeError> {
        let request = bridge_cffi::decode_invocation_request(&args_proto)?;
        let rt = bridge_cffi::get_tokio_runtime()?;
        Ok((request, rt))
    })();

    let (request, rt) = match request {
        Ok(v) => v,
        Err(e) => {
            deliver_completion(call_id, bridge_cffi::error_to_outbound(e));
            return;
        }
    };

    rt.spawn(async move {
        let inner = tokio::spawn(bridge_cffi::execute_invocation(request));
        let bytes = match inner.await {
            Ok(bytes) => bytes,
            Err(join_err) => encode_task_failure(join_err),
        };
        deliver_completion(call_id, bytes);
    });
}

fn encode_task_failure(err: tokio::task::JoinError) -> Vec<u8> {
    if err.is_panic() {
        bridge_cffi::baml_to_host::panic_to_outbound(err.into_panic().as_ref())
    } else {
        let msg = String::from("BAML async call task ended without producing a result");
        bridge_cffi::baml_to_host::panic_to_outbound(&msg)
    }
}

fn deliver_completion(call_id: u64, bytes: Vec<u8>) {
    if let Err(e) = deliver_completion_inner(call_id, &bytes) {
        eprintln!("bridge_java: failed to deliver async completion for call {call_id}: {e}");
    }
}

fn with_java_callback(
    context: &str,
    callback: impl FnOnce(&mut JNIEnv<'_>, &GlobalRef) -> Result<(), String>,
) -> Result<(), String> {
    let vm = JVM
        .get()
        .ok_or_else(|| format!("JavaVM was not captured before {context}"))?;
    let class = BAML_FFI_CLASS
        .get()
        .ok_or_else(|| format!("BamlFfi class ref was not captured before {context}"))?;
    let mut env = vm
        .attach_current_thread_as_daemon()
        .map_err(|error| format!("attach failed: {error}"))?;
    let result = callback(&mut env, class);
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result
}

fn deliver_completion_inner(call_id: u64, bytes: &[u8]) -> Result<(), String> {
    with_java_callback("completion", |env, class| {
        let payload = env
            .byte_array_from_slice(bytes)
            .map_err(|error| format!("result array alloc failed: {error}"))?;
        env.call_static_method(
            class,
            COMPLETE_CALL_METHOD,
            COMPLETE_CALL_SIG,
            &[JValue::Long(call_id as jlong), JValue::from(&payload)],
        )
        .map(|_| ())
        .map_err(|error| format!("completeCall invocation failed: {error}"))
    })
}

extern "C" fn unhandled_spawn_error_trampoline(content: *const i8, length: usize, cancelled: i32) {
    let bytes = if content.is_null() || length == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(content.cast::<u8>(), length) }.to_vec()
    };
    if let Err(error) = deliver_unhandled_spawn_error(&bytes, cancelled != 0) {
        eprintln!("bridge_java: failed to deliver unhandled spawn error: {error}");
    }
}

fn deliver_unhandled_spawn_error(bytes: &[u8], cancelled: bool) -> Result<(), String> {
    with_java_callback("unhandled spawn error", |env, class| {
        let payload = env
            .byte_array_from_slice(bytes)
            .map_err(|error| format!("error array allocation failed: {error}"))?;
        env.call_static_method(
            class,
            UNHANDLED_SPAWN_ERROR_METHOD,
            UNHANDLED_SPAWN_ERROR_SIG,
            &[
                JValue::from(&payload),
                JValue::Bool(if cancelled { 1 } else { 0 }),
            ],
        )
        .map(|_| ())
        .map_err(|error| format!("unhandledSpawnError invocation failed: {error}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeNewCallId(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jlong {
    bridge_cffi::new_function_call_id() as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeCancelFunctionCall(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    call_id: jlong,
) -> jboolean {
    jboolean::from(bridge_cffi::cancel_function_call_by_id(call_id as u64))
}

static HOST_FRAMES: std::sync::LazyLock<Mutex<HashMap<u32, bridge_ctypes::OwnedHostInvocation>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

extern "C" fn host_dispatch_trampoline(request: *const u8, length: usize) {
    if request.is_null() || length > isize::MAX as usize {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(request, length) };
    let Ok(wire) = bridge_cffi::invocation_protocol::decode_host_invocation(bytes) else {
        return;
    };
    let id = wire.callback_id;
    let key = wire.host_value_key;
    let args = wire.application_args.clone();
    let cancel = match wire
        .cancel
        .as_ref()
        .map(bridge_cffi::control_projection::clone_outbound)
        .transpose()
    {
        Ok(Some(cancel)) => cancel,
        _ => {
            drop(bridge_ctypes::OwnedHostInvocation(wire));
            complete_host_call_bridge_failure(id);
            return;
        }
    };
    let cancel_bytes = prost::Message::encode_to_vec(&cancel);
    let Some(state) =
        TableKey::new(wire.effective_state).and_then(|state| HANDLE_TABLE.clone_handle(state))
    else {
        drop(bridge_ctypes::OwnedHostInvocation(wire));
        complete_host_call_bridge_failure(id);
        return;
    };
    HOST_FRAMES
        .lock()
        .unwrap()
        .insert(id, bridge_ctypes::OwnedHostInvocation(wire));
    if let Err(error) = dispatch_into_java(key, id, &args, state.get(), &cancel_bytes) {
        eprintln!("bridge_java: host dispatch failed: {error}");
        HANDLE_TABLE.release(state);
        complete_host_call_bridge_failure(id);
    }
}

extern "C" fn host_cancel_trampoline(callback_id: u32) {
    let _ = with_java_callback("host cancellation", |env, class| {
        env.call_static_method(
            class,
            "hostCancel",
            "(J)V",
            &[JValue::Long(i64::from(callback_id))],
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    });
}

fn dispatch_into_java(
    host_value_key: u64,
    call_id: u32,
    bytes: &[u8],
    state: u64,
    cancel: &[u8],
) -> Result<(), String> {
    with_java_callback("host dispatch", |env, class| {
        let payload = env
            .byte_array_from_slice(bytes)
            .map_err(|error| format!("args array alloc failed: {error}"))?;
        let cancel = env
            .byte_array_from_slice(cancel)
            .map_err(|error| error.to_string())?;
        env.call_static_method(
            class,
            HOST_DISPATCH_METHOD,
            HOST_DISPATCH_SIG,
            &[
                JValue::Long(host_value_key as jlong),
                JValue::Long(u64::from(call_id) as jlong),
                JValue::from(&payload),
                JValue::Long(state as jlong),
                JValue::from(&cancel),
            ],
        )
        .map(|_| ())
        .map_err(|error| format!("hostDispatch invocation failed: {error}"))
    })
}

extern "C" fn host_release_trampoline(host_value_key: u64, count: u64) {
    if let Err(e) = release_into_java(host_value_key, count) {
        eprintln!("bridge_java: host release of {count} for key {host_value_key} failed: {e}");
    }
}

fn release_into_java(host_value_key: u64, count: u64) -> Result<(), String> {
    with_java_callback("host release", |env, class| {
        env.call_static_method(
            class,
            HOST_RELEASE_METHOD,
            HOST_RELEASE_SIG,
            &[
                JValue::Long(host_value_key as jlong),
                JValue::Long(count as jlong),
            ],
        )
        .map(|_| ())
        .map_err(|error| format!("hostRelease invocation failed: {error}"))
    })
}

fn complete_host_call_bridge_failure(call_id: u32) {
    use bridge_ctypes::baml_bridge::cffi::{HostCallCompletion, host_call_completion::Outcome};
    let bytes = prost::Message::encode_to_vec(&HostCallCompletion {
        outcome: Some(Outcome::BridgeFailure(
            "the Java bridge could not run the host callable".to_string(),
        )),
    });
    bridge_cffi::complete_host_call(call_id, bytes.as_ptr().cast(), bytes.len());
    HOST_FRAMES.lock().unwrap().remove(&call_id);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeCompleteHostCall<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    call_id: jlong,
    content: JByteArray<'local>,
) {
    let bytes = match env.convert_byte_array(&content) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("bridge_java: nativeCompleteHostCall failed to read content: {e}");
            complete_host_call_bridge_failure(call_id as u32);
            return;
        }
    };
    bridge_cffi::complete_host_call(call_id as u32, bytes.as_ptr().cast(), bytes.len());
    HOST_FRAMES.lock().unwrap().remove(&(call_id as u32));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeReleaseCallId(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    call_id: jlong,
) -> jboolean {
    jboolean::from(bridge_cffi::release_function_call_by_id(call_id as u64))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeInvocationClockNs(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    call_id: jlong,
) -> jlong {
    match bridge_cffi::invocation_clock_by_id(call_id as u64) {
        Ok(now) => now as jlong,
        Err(error) => {
            throw_runtime_exception(&mut env, &error.to_string());
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeTraceSelection<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    call: jlong,
    key: jlong,
) -> JObject<'local> {
    let (bytes, owner) =
        match bridge_cffi::control_projection::trace_selection(call as u64, key as u64) {
            Ok(value) => value,
            Err(error) => {
                throw_runtime_exception(&mut env, &error.to_string());
                return JObject::default();
            }
        };
    let result = (|| -> jni::errors::Result<JObject<'local>> {
        let payload = env.byte_array_from_slice(&bytes)?;
        env.new_object(
            "baml_bridge/InvocationOptions$TracePayload",
            "([BJ)V",
            &[
                JValue::from(&payload),
                JValue::Long(owner.unwrap_or(0) as jlong),
            ],
        )
    })();
    match result {
        Ok(value) => value,
        Err(error) => {
            if let Some(owner) = owner.and_then(TableKey::new) {
                HANDLE_TABLE.release(owner);
            }
            throw_runtime_exception(&mut env, &error.to_string());
            JObject::default()
        }
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeInvocationContext<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    key: jlong,
) -> JByteArray<'local> {
    match bridge_cffi::control_projection::invocation_context(key as u64) {
        Ok(bytes) => match env.byte_array_from_slice(&bytes) {
            Ok(array) => array,
            Err(error) => {
                throw_runtime_exception(&mut env, &error.to_string());
                JByteArray::default()
            }
        },
        Err(error) => {
            throw_runtime_exception(&mut env, &error.to_string());
            JByteArray::default()
        }
    }
}

fn read_required_string(env: &mut JNIEnv<'_>, s: &JString<'_>, ctx: &str) -> Option<String> {
    if s.as_raw().is_null() {
        throw_runtime_exception(env, &format!("{ctx}: required string argument was null"));
        return None;
    }
    match env.get_string(s) {
        Ok(js) => Some(String::from(js)),
        Err(e) => {
            throw_runtime_exception(env, &format!("{ctx}: failed to read string argument: {e}"));
            None
        }
    }
}

fn read_optional_string(
    env: &mut JNIEnv<'_>,
    s: &JString<'_>,
    ctx: &str,
) -> Result<Option<String>, ()> {
    if s.as_raw().is_null() {
        return Ok(None);
    }
    match env.get_string(s) {
        Ok(js) => Ok(Some(String::from(js))),
        Err(e) => {
            throw_runtime_exception(env, &format!("{ctx}: failed to read mime string: {e}"));
            Err(())
        }
    }
}

fn optional_string_to_jstring<'local>(
    env: &mut JNIEnv<'local>,
    value: Option<String>,
    ctx: &str,
) -> JString<'local> {
    match value {
        None => JString::default(),
        Some(s) => match env.new_string(s) {
            Ok(js) => js,
            Err(e) => {
                throw_runtime_exception(env, &format!("{ctx}: failed to allocate string: {e}"));
                JString::default()
            }
        },
    }
}

fn resolve_media(key: jlong) -> Option<Arc<MediaValue>> {
    let entry = HANDLE_TABLE.resolve(TableKey::new(key as u64)?)?;
    match &*entry {
        CffiHandleTableEntry::Adt(bridge_ctypes::TableAdt::Media(media)) => Some(media.clone()),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaFromUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    kind: jint,
    url: JString<'local>,
    mime: JString<'local>,
) -> jlong {
    media_from(
        &mut env,
        kind,
        url,
        mime,
        "nativeMediaFromUrl",
        MediaValue::from_url,
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaFromBase64<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    kind: jint,
    base64: JString<'local>,
    mime: JString<'local>,
) -> jlong {
    media_from(
        &mut env,
        kind,
        base64,
        mime,
        "nativeMediaFromBase64",
        |kind, base64, mime| MediaValue::from_base64(kind, base64.into(), mime),
    )
}

fn media_from<'local>(
    env: &mut JNIEnv<'local>,
    kind: jint,
    value: JString<'local>,
    mime: JString<'local>,
    ctx: &str,
    make: impl FnOnce(ConcreteMediaKind, &str, Option<&str>) -> Arc<MediaValue>,
) -> jlong {
    let Some(media_kind) = media_kind_from_proto(kind) else {
        throw_runtime_exception(env, &format!("{ctx}: unsupported media kind {kind}"));
        return 0;
    };
    let Some(value) = read_required_string(env, &value, ctx) else {
        return 0;
    };
    let mime = match read_optional_string(env, &mime, ctx) {
        Ok(m) => m,
        Err(()) => return 0,
    };
    let media = make(media_kind, &value, mime.as_deref());
    HANDLE_TABLE
        .insert(CffiHandleTableEntry::Adt(bridge_ctypes::TableAdt::Media(
            media,
        )))
        .get() as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    key: jlong,
) -> JString<'local> {
    match resolve_media(key) {
        Some(media) => optional_string_to_jstring(&mut env, media.url(), "nativeMediaUrl"),
        None => {
            throw_runtime_exception(&mut env, "nativeMediaUrl: invalid media handle key");
            JString::default()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaName<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    key: jlong,
) -> JString<'local> {
    match resolve_media(key) {
        Some(media) => optional_string_to_jstring(&mut env, media.name(), "nativeMediaName"),
        None => {
            throw_runtime_exception(&mut env, "nativeMediaName: invalid media handle key");
            JString::default()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaFromFileContent<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    kind: jint,
    file: JString<'local>,
    base64: JString<'local>,
    mime: JString<'local>,
) -> jlong {
    let ctx = "nativeMediaFromFileContent";
    let Some(base64) = read_required_string(&mut env, &base64, ctx) else {
        return 0;
    };
    media_from(&mut env, kind, file, mime, ctx, |kind, file, mime| {
        MediaValue::from_file_content(kind, file, base64.into(), mime)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaBase64<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    key: jlong,
) -> JString<'local> {
    match resolve_media(key) {
        Some(media) => optional_string_to_jstring(
            &mut env,
            Some(media.base64().as_str().to_owned()),
            "nativeMediaBase64",
        ),
        None => {
            throw_runtime_exception(&mut env, "nativeMediaBase64: invalid media handle key");
            JString::default()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeMediaMimeType<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    key: jlong,
) -> JString<'local> {
    match resolve_media(key) {
        Some(media) => {
            optional_string_to_jstring(&mut env, media.mime_type(), "nativeMediaMimeType")
        }
        None => {
            throw_runtime_exception(&mut env, "nativeMediaMimeType: invalid media handle key");
            JString::default()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeHandleClone(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    key: jlong,
) -> jlong {
    match TableKey::new(key as u64).and_then(|key| HANDLE_TABLE.clone_handle(key)) {
        Some(new_key) => new_key.get() as jlong,
        None => {
            throw_runtime_exception(
                &mut env,
                &format!("nativeHandleClone: invalid handle key {key}"),
            );
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeHandleRelease(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    key: jlong,
) {
    if let Some(key) = TableKey::new(key as u64) {
        HANDLE_TABLE.release(key);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeEnvSet<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    name: JString<'local>,
    value: JString<'local>,
) {
    let Some(name) = read_required_string(&mut env, &name, "nativeEnvSet") else {
        return;
    };
    let Some(value) = read_required_string(&mut env, &value, "nativeEnvSet") else {
        return;
    };
    unsafe { std::env::set_var(name, value) };
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_baml_1bridge_BamlFfi_nativeEnvUnset<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    name: JString<'local>,
) {
    let Some(name) = read_required_string(&mut env, &name, "nativeEnvUnset") else {
        return;
    };
    unsafe { std::env::remove_var(name) };
}

fn throw_runtime_exception(env: &mut JNIEnv<'_>, message: &str) {
    let _ = env.throw_new(
        "java/lang/RuntimeException",
        format!("bridge_java: {message}"),
    );
}

fn throw_runtime_exception_exact(env: &mut JNIEnv<'_>, message: &str) {
    let _ = env.throw_new("java/lang/RuntimeException", message);
}
