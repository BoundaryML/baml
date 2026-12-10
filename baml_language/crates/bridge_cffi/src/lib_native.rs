//! Native runtime and C ABI implementation for `bridge_cffi`.

use std::{
    any::Any,
    collections::HashMap,
    panic::AssertUnwindSafe,
    sync::{Arc, RwLock},
};

use bex_project::Bex;
use futures::future::FutureExt;
use once_cell::sync::OnceCell;
use sys_native::SysOpsExt;
use tokio::runtime::Runtime;

use crate::{BridgeError, Buffer, baml_to_host, call_allocation::HostMetadata, error_to_outbound};

#[path = "api.rs"]
pub mod api;
#[path = "ffi/mod.rs"]
mod ffi;
#[path = "panic.rs"]
mod panic;

pub use api::{
    BAML_API_V1_ABI_VERSION, BamlApiV1, BamlCffiHandleType, BamlCffiMediaKind,
    BamlHostDispatchCallback, BamlHostReleaseCallback, BamlResultCallback, baml_get_api_v1,
};
use ffi::callbacks::send_outbound_result_to_callback;
pub use ffi::{
    callbacks::{CallbackFn, register_callback},
    handle::{
        __testonly_seed_heap_handle, __testonly_seed_media, BamlCffiStatus, baml_handle_clone,
        baml_handle_release, baml_media_base64, baml_media_file, baml_media_from_base64,
        baml_media_from_file, baml_media_from_file_content, baml_media_from_url,
        baml_media_mime_type, baml_media_name, baml_media_url,
    },
    host_value::{
        HostDispatchFn, complete_host_call, register_host_cancel_callback,
        register_host_dispatch_callback, register_host_dispatch_v2, register_host_release_callback,
    },
    runtime::{
        BamlBridgeInfoV1, create_baml_runtime, destroy_baml_runtime,
        initialize_runtime_from_blob as initialize_runtime_from_blob_ffi,
        initialize_runtime_from_blob_with_metadata, invoke_runtime_cli, register_bridge_ffi,
        shutdown_runtime as shutdown_runtime_ffi, version,
    },
    unhandled_spawn::register_unhandled_spawn_error_callback,
};

/// Source metadata is published and read with the corresponding runtime.
#[derive(Clone)]
struct InstalledRuntime {
    runtime: Arc<dyn Bex>,
    metadata: Option<HostMetadata>,
}

static RUNTIME_INSTANCE: RwLock<Option<InstalledRuntime>> = RwLock::new(None);

/// Global Tokio runtime for async execution.
static TOKIO_RUNTIME: OnceCell<Arc<Runtime>> = OnceCell::new();

/// Initialize the global Tokio runtime.
pub fn get_tokio_runtime() -> Result<Arc<Runtime>, BridgeError> {
    shared_tokio_runtime().map(Arc::clone)
}

/// The global Tokio runtime, borrowed for the life of the process. A host
/// binding hands it to libraries that want `&'static` (pyo3-async-runtimes),
/// so the process runs one worker pool instead of one per library.
pub fn shared_tokio_runtime() -> Result<&'static Arc<Runtime>, BridgeError> {
    TOKIO_RUNTIME.get_or_try_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("baml-worker")
            .build()
            .map_err(|e| BridgeError::Internal(format!("Failed to create Tokio runtime: {e}")))
            .map(Arc::new)
    })
}

pub(crate) fn get_runtime() -> Result<Arc<dyn Bex>, BridgeError> {
    Ok(installed_runtime()?.runtime)
}

fn installed_runtime() -> Result<InstalledRuntime, BridgeError> {
    RUNTIME_INSTANCE
        .read()
        .map_err(|_| BridgeError::LockPoisoned)?
        .clone()
        .ok_or(BridgeError::NotInitialized)
}

/// Allocate a call with the installed runtime's source metadata. A host can
/// supply its registered generated-program metadata for a bytecode runtime.
pub fn allocate_function_call_with_metadata<T: Any + Send + Sync>(
    fallback: Arc<T>,
) -> Result<u64, BridgeError> {
    let installed = installed_runtime()?;
    crate::CALL_ALLOCATIONS
        .allocate_with_metadata(installed.runtime, installed.metadata.or(Some(fallback)))
}

/// Read the installed runtime's source metadata, when provided by its host.
pub fn current_runtime_metadata<T: Any + Send + Sync>() -> Option<Arc<T>> {
    installed_runtime().ok()?.metadata?.downcast().ok()
}

/// Initialize the global runtime from BAML source files.
///
/// If a runtime is already initialized, it will be replaced with the new one.
///
/// # Arguments
/// * `root_path` - Root path for BAML files
/// * `src_files` - Map of filename to content
pub fn initialize_runtime(
    root_path: &str,
    src_files: HashMap<String, String>,
) -> Result<Arc<dyn Bex>, BridgeError> {
    initialize_source(root_path, src_files, |_, _| Ok(None))
}

/// Initialize a source runtime together with host metadata for that program.
pub fn initialize_runtime_with_source_metadata<T: Any + Send + Sync>(
    root_path: &str,
    src_files: HashMap<String, String>,
    read_metadata: impl FnOnce(
        &baml_db::ProjectDatabase,
        baml_db::SourceRoot,
    ) -> Result<T, bex_project::RuntimeError>,
) -> Result<Arc<dyn Bex>, BridgeError> {
    initialize_source(root_path, src_files, |db, root| {
        Ok(Some(Arc::new(read_metadata(db, root)?)))
    })
}

fn initialize_source(
    root_path: &str,
    src_files: HashMap<String, String>,
    read_metadata: impl FnOnce(
        &baml_db::ProjectDatabase,
        baml_db::SourceRoot,
    ) -> Result<Option<HostMetadata>, bex_project::RuntimeError>,
) -> Result<Arc<dyn Bex>, BridgeError> {
    let physical_fs = vfs::PhysicalFS::new("/");
    let vfs_root = vfs::VfsPath::new(physical_fs);
    // VFS rejects trailing slashes even though they name the same project directory.
    let vfs_path = vfs_root
        .join(root_path.trim_end_matches('/'))
        .map_err(|e| bex_project::RuntimeError::Other(e.to_string()))?;

    let files = src_files
        .into_iter()
        .map(|(k, v)| (bex_project::FsPath::from_str(k), v))
        .collect();

    let (prepared, metadata) = bex_project::prepare_with_source_metadata(
        vfs_path,
        bex_project::SysOps::native(),
        files,
        read_metadata,
    )?;
    let rt: Arc<dyn Bex> = prepared.build()?;
    crate::install_unhandled_spawn_error_handler(&rt);
    install_runtime(rt.clone(), metadata)?;
    Ok(rt)
}

pub(crate) fn replace_runtime(rt: Arc<dyn Bex>) -> Result<(), BridgeError> {
    install_runtime(rt, None)
}

fn install_runtime(
    runtime: Arc<dyn Bex>,
    metadata: Option<HostMetadata>,
) -> Result<(), BridgeError> {
    install_runtime_in(
        &RUNTIME_INSTANCE,
        InstalledRuntime { runtime, metadata },
        get_tokio_runtime,
    )
}

fn install_runtime_in(
    slot: &RwLock<Option<InstalledRuntime>>,
    next: InstalledRuntime,
    prepare_shutdown: impl FnOnce() -> Result<Arc<Runtime>, BridgeError>,
) -> Result<(), BridgeError> {
    let mut guard = slot.write().map_err(|_| BridgeError::LockPoisoned)?;
    // If replacement fails, the existing runtime and its metadata must
    // remain installed. Only a replacement needs a shutdown executor.
    let executor = guard.is_some().then(prepare_shutdown).transpose()?;
    let previous = guard.replace(next);
    drop(guard);
    if let Some((previous, executor)) = previous.zip(executor) {
        executor.spawn(previous.runtime.shutdown(None));
    }
    Ok(())
}

pub(crate) fn take_runtime() -> Result<Option<Arc<dyn Bex>>, BridgeError> {
    RUNTIME_INSTANCE
        .write()
        .map_err(|_| BridgeError::LockPoisoned)
        .map(|mut runtime| runtime.take().map(|installed| installed.runtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(value: i32) -> InstalledRuntime {
        let runtime = bex_project::new(
            vfs::VfsPath::new(vfs::MemoryFS::new()),
            bex_project::SysOps::native(),
            HashMap::from([(
                bex_project::FsPath::from_str("main.baml".into()),
                format!("function value() -> int throws never {{ {value} }}"),
            )]),
        )
        .unwrap();
        InstalledRuntime {
            runtime,
            metadata: Some(Arc::new(value)),
        }
    }

    #[test]
    fn shutdown_executor_failure_keeps_the_previously_installed_runtime() {
        let slot = RwLock::new(None);
        let original = installed(1);
        install_runtime_in(&slot, original.clone(), || {
            panic!("first installation does not need an executor")
        })
        .unwrap();

        let result = install_runtime_in(&slot, installed(2), || {
            Err(BridgeError::Internal("executor unavailable".into()))
        });
        assert!(matches!(result, Err(BridgeError::Internal(_))));

        let guard = slot.read().unwrap();
        let current = guard.as_ref().unwrap();
        assert!(Arc::ptr_eq(&current.runtime, &original.runtime));
        assert_eq!(
            current.metadata.as_deref().unwrap().downcast_ref::<i32>(),
            Some(&1),
        );
    }
}

pub(crate) fn dispatch_unhandled_spawn_error(content: Vec<u8>, cancelled: bool) {
    ffi::unhandled_spawn::dispatch(content, cancelled);
}

/// Call a BAML function asynchronously.
///
/// Returns immediately after spawning the async task. Result/error is delivered
/// via the registered callback as a `BamlOutboundResult` envelope.
#[unsafe(no_mangle)]
pub extern "C" fn call_function(encoded_args: *const u8, length: usize, id: u32) {
    if let Err(e) = call_function_inner(encoded_args, length, id) {
        send_outbound_result_to_callback(id, &error_to_outbound(e));
    }
}

fn call_function_inner(encoded_args: *const u8, length: usize, id: u32) -> Result<(), BridgeError> {
    let bytes: &[u8] = if encoded_args.is_null() || length == 0 {
        &[]
    } else {
        // SAFETY: the caller promises `encoded_args` is valid for `length` bytes.
        unsafe { std::slice::from_raw_parts(encoded_args, length) }
    };
    // Pin the target before yielding to the executor: the SDK may release the
    // callable's key as soon as this returns.
    let request = crate::decode_invocation_request(bytes)?;

    get_tokio_runtime()?.spawn(async move {
        let encoded = AssertUnwindSafe(crate::execute_invocation(request))
            .catch_unwind()
            .await;

        let bytes = match encoded {
            Ok(bytes) => bytes,
            Err(panic_info) => baml_to_host::panic_to_outbound(panic_info.as_ref()),
        };
        send_outbound_result_to_callback(id, &bytes);
    });

    Ok(())
}

/// Reports the fixed native invocation contract. Wire messages are unversioned.
#[unsafe(no_mangle)]
pub extern "C" fn invocation_protocol_version() -> u32 {
    1
}

/// Read the original runtime clock. The output is untouched on failure.
/// # Safety
/// `out_now` must point to writable u64 storage unless null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn invocation_clock_ns(call_id: u64, out_now: *mut u64) -> BamlCffiStatus {
    if out_now.is_null() {
        return BamlCffiStatus::UnexpectedNullptr;
    }
    match crate::invocation_clock_by_id(call_id) {
        Ok(now) => {
            unsafe {
                out_now.write(now);
            }
            BamlCffiStatus::Ok
        }
        Err(_) => BamlCffiStatus::InvalidHandle,
    }
}

/// Project a generated trace capability without executing a BAML call.
/// # Safety
/// Both outputs must point to writable storage. They remain untouched on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn trace_selection_ffi(
    call_id: u64,
    key: u64,
    out_selection: *mut Buffer,
    out_reservation: *mut u64,
) -> BamlCffiStatus {
    if out_selection.is_null() || out_reservation.is_null() {
        return BamlCffiStatus::UnexpectedNullptr;
    }
    match std::panic::catch_unwind(|| crate::control_projection::trace_selection(call_id, key)) {
        Ok(Ok((wire, owner))) => {
            unsafe {
                out_selection.write(Buffer::from(wire));
                out_reservation.write(owner.unwrap_or(0));
            }
            BamlCffiStatus::Ok
        }
        Ok(Err(_)) => BamlCffiStatus::TypeMismatch,
        Err(_) => BamlCffiStatus::InternalError,
    }
}

/// Inspect a retained callback context without executing a BAML call.
/// # Safety
/// The output must point to writable storage and remains untouched on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn invocation_context_ffi(
    key: u64,
    out_context: *mut Buffer,
) -> BamlCffiStatus {
    if out_context.is_null() {
        return BamlCffiStatus::UnexpectedNullptr;
    }
    match std::panic::catch_unwind(|| crate::control_projection::invocation_context(key)) {
        Ok(Ok(wire)) => {
            unsafe {
                out_context.write(Buffer::from(wire));
            }
            BamlCffiStatus::Ok
        }
        Ok(Err(_)) => BamlCffiStatus::InvalidHandle,
        Err(_) => BamlCffiStatus::InternalError,
    }
}
