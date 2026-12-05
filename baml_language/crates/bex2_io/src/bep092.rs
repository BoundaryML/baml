//! BEP-092 `//rust:async` C-ABI entrypoints for `baml.fs`, `baml.http`, `baml.net`,
//! and `baml.sys`, unified onto `baml_native_rt_async_start` / `baml_native_rt_async_poll` /
//! `baml_native_rt_async_drop`.
//!
//! Every exported function uses its exact BEP-092 mangled symbol name
//! (`__baml_rust_F_...` / `__baml_rust_M_...`) and the `Bep092CallAbi::Async` signature:
//! `pub unsafe extern "C" fn(worker: *mut OSWorker, argv: *const Value) -> *mut c_void`.

use std::{
    ffi::c_void,
    io::IsTerminal as _,
    path::PathBuf,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

use baml_heap2_types::{ClassObject, OSWorkerHeader, ThinPtr, Value};
use bex2_heap::OSWorker;
use bex2_scheduler::{extract_delay_nanos, extract_rust_handle_arc};
use tokio::io::AsyncWriteExt as _;

use crate::{
    fs::{
        baml_io_fs_canonicalize_start, baml_io_fs_exists_start, baml_io_fs_file_bytes_start,
        baml_io_fs_file_close_start, baml_io_fs_file_flush_start, baml_io_fs_file_read_start,
        baml_io_fs_file_seek_from_start, baml_io_fs_file_write_some_start, baml_io_fs_mkdir_start,
        baml_io_fs_open_start, baml_io_fs_read_start, baml_io_fs_remove_dir_all_start,
        baml_io_fs_remove_dir_start, baml_io_fs_remove_start, baml_io_fs_rename_start,
        baml_io_fs_size_start, baml_io_fs_write_bytes_start,
    },
    http::{
        baml_io_http_fetch_start, baml_io_http_response_bytes_start,
        baml_io_http_response_new_start, baml_io_http_response_text_start, baml_io_http_send_start,
    },
    net::{
        baml_io_net_tcp_close_start, baml_io_net_tcp_connect_start,
        baml_io_net_tcp_listener_accept_start, baml_io_net_tcp_listener_bind_start,
        baml_io_net_tcp_listener_close_start, baml_io_net_tcp_read_start,
        baml_io_net_tcp_write_some_start,
    },
    operation::{
        ErrorClasses, IoError, IoPayload, fail_start, start_native_async_operation,
        wrap_operation_for_native_async,
    },
    sys::{
        baml_io_sys_current_dir_start, baml_io_sys_pid_start, baml_io_sys_platform_start,
        baml_io_sys_run_start, baml_io_sys_shell_start,
    },
    value_conv::{drop_boxed_arc, extract_bytes_arc, extract_string},
};

#[allow(improper_ctypes)]
unsafe extern "C" {
    fn baml_native_rt_lookup_class(
        pkg_ptr: *const u8,
        pkg_len: usize,
        name_ptr: *const u8,
        name_len: usize,
    ) -> Option<ThinPtr<ClassObject>>;
}

fn lookup_baml_class(dotted_name: &str) -> Option<ThinPtr<ClassObject>> {
    const PKG: &str = "baml";
    unsafe {
        baml_native_rt_lookup_class(
            PKG.as_ptr(),
            PKG.len(),
            dotted_name.as_ptr(),
            dotted_name.len(),
        )
    }
}

#[inline]
unsafe fn arg(argv: *const Value, idx: usize) -> Value {
    if argv.is_null() {
        Value::NULL
    } else {
        unsafe { *argv.add(idx) }
    }
}

#[inline]
unsafe fn worker_header(worker: *mut OSWorker) -> *mut OSWorkerHeader {
    unsafe { (&raw mut (*worker).header).cast::<OSWorkerHeader>() }
}

static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Native handle stored directly in `baml.net.UdpSocket` (`RustInstanceObject`).
pub struct UdpSocketHandle {
    pub socket: tokio::sync::Mutex<Option<tokio::net::UdpSocket>>,
}

impl UdpSocketHandle {
    fn new(socket: tokio::net::UdpSocket) -> Arc<Self> {
        Arc::new(Self {
            socket: tokio::sync::Mutex::new(Some(socket)),
        })
    }
}

// ============================================================================
// baml.fs.* & baml.fs.File.*
// ============================================================================

/// `baml.fs.open(path: string, mode: "r" | "r+" | "w" | "w+" | "a" | "a+") -> File`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_4_open")]
pub unsafe extern "C" fn baml_fs_open(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (mode_hdr, mode_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_fs_open_start(
            worker_header(worker),
            lookup_baml_class("fs.File"),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.InvalidArgument"),
            path_hdr,
            path_pay,
            mode_hdr,
            mode_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.exists(path: string) -> bool`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_6_exists")]
pub unsafe extern "C" fn baml_fs_exists(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_exists_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.remove(path: string) -> null`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_6_remove")]
pub unsafe extern "C" fn baml_fs_remove(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_remove_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.size(path: string) -> int`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_4_size")]
pub unsafe extern "C" fn baml_fs_size(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_size_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.read(path: string) -> string`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_4_read")]
pub unsafe extern "C" fn baml_fs_read(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_read_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.ParseError"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.write_bytes(path: string, content: uint8array) -> int`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_12_write_ubytes")]
pub unsafe extern "C" fn baml_fs_write_bytes(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (content_hdr, content_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_fs_write_bytes_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
            content_hdr,
            content_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.read_dir(path: string) -> DirEntry[]`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_9_read_udir")]
pub unsafe extern "C" fn baml_fs_read_dir(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.fs.read_dir: path must be a string".to_string()),
        );
    };
    let entry_class = lookup_baml_class("fs.DirEntry");

    unsafe {
        start_native_async_operation(worker, classes, async move {
            let mut dir = tokio::fs::read_dir(&path)
                .await
                .map_err(|e| IoError::Io(format!("Failed to read directory '{path}': {e}")))?;
            let mut entries = Vec::new();
            while let Some(entry) = dir
                .next_entry()
                .await
                .map_err(|e| IoError::Io(format!("Failed to read directory '{path}': {e}")))?
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                let ft = entry
                    .file_type()
                    .await
                    .map_err(|e| IoError::Io(format!("Failed to inspect '{name}': {e}")))?;
                entries.push((name, ft.is_dir(), ft.is_file(), ft.is_symlink()));
            }
            Ok(IoPayload::DirEntries {
                entry_class,
                entries,
            })
        })
    }
}

/// `baml.fs.mkdir(path: string, options: MkdirOptions) -> null`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_5_mkdir")]
pub unsafe extern "C" fn baml_fs_mkdir(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (opts_hdr, opts_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_fs_mkdir_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
            opts_hdr,
            opts_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.remove_dir(path: string) -> null`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_11_remove_udir")]
pub unsafe extern "C" fn baml_fs_remove_dir(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_remove_dir_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.remove_dir_all(path: string) -> null`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_16_remove_udir_uall")]
pub unsafe extern "C" fn baml_fs_remove_dir_all(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_remove_dir_all_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.chmod(path: string, mode: int) -> void`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_5_chmod")]
pub unsafe extern "C" fn baml_fs_chmod(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        invalid_arg: lookup_baml_class("errors.InvalidArgument"),
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::InvalidArgument("baml.fs.chmod: path must be a string".to_string()),
        );
    };
    let mode = unsafe { arg(argv, 1) }.as_int().unwrap_or(-1);
    if !(0..=0o7777).contains(&mode) {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::InvalidArgument(format!(
                "baml.fs.chmod: mode {mode} out of range 0..=0o7777"
            )),
        );
    }

    unsafe {
        start_native_async_operation(worker, classes, async move {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode_u32 = u32::try_from(mode).unwrap_or(0);
                let perms = std::fs::Permissions::from_mode(mode_u32);
                tokio::fs::set_permissions(&path, perms)
                    .await
                    .map_err(|e| IoError::Io(format!("Failed to chmod '{path}': {e}")))?;
            }
            #[cfg(not(unix))]
            {
                let meta = tokio::fs::metadata(&path)
                    .await
                    .map_err(|e| IoError::Io(format!("Failed to stat '{path}': {e}")))?;
                let mut perms = meta.permissions();
                perms.set_readonly((mode & 0o200) == 0);
                tokio::fs::set_permissions(&path, perms)
                    .await
                    .map_err(|e| IoError::Io(format!("Failed to chmod '{path}': {e}")))?;
            }
            Ok(IoPayload::Null)
        })
    }
}

/// `baml.fs.symlink(target: string, path: string) -> void`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_7_symlink")]
pub unsafe extern "C" fn baml_fs_symlink(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let Some(target) = extract_string(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.fs.symlink: target must be a string".to_string()),
        );
    };
    let Some(path) = extract_string(unsafe { arg(argv, 1) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.fs.symlink: path must be a string".to_string()),
        );
    };

    unsafe {
        start_native_async_operation(worker, classes, async move {
            #[cfg(unix)]
            {
                tokio::fs::symlink(&target, &path).await.map_err(|e| {
                    IoError::Io(format!(
                        "Failed to create symlink '{path}' -> '{target}': {e}"
                    ))
                })?;
            }
            #[cfg(windows)]
            {
                let resolved = PathBuf::from(&path)
                    .parent()
                    .map_or_else(|| PathBuf::from(&target), |p| p.join(&target));
                let is_dir = tokio::fs::metadata(&resolved)
                    .await
                    .map_or(false, |m| m.is_dir());
                let res = if is_dir {
                    tokio::fs::symlink_dir(&target, &path).await
                } else {
                    tokio::fs::symlink_file(&target, &path).await
                };
                res.map_err(|e| {
                    IoError::Io(format!(
                        "Failed to create symlink '{path}' -> '{target}': {e}"
                    ))
                })?;
            }
            Ok(IoPayload::Null)
        })
    }
}

/// `baml.fs.metadata(path: string) -> Metadata`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_8_metadata")]
pub unsafe extern "C" fn baml_fs_metadata(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.fs.metadata: path must be a string".to_string()),
        );
    };
    let meta_cls = lookup_baml_class("fs.Metadata");

    unsafe {
        start_native_async_operation(worker, classes, async move {
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| IoError::Io(format!("Failed to stat '{path}': {e}")))?;
            let is_file = meta.is_file();
            let is_dir = meta.is_dir();
            #[cfg(unix)]
            let is_executable = {
                use std::os::unix::fs::PermissionsExt as _;
                (meta.permissions().mode() & 0o111) != 0
            };
            #[cfg(not(unix))]
            let is_executable = is_file;
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_millis()).ok());
            Ok(IoPayload::FsMetadata {
                class: meta_cls,
                is_file,
                is_dir,
                is_executable,
                modified_ms,
            })
        })
    }
}

/// `baml.fs.rename(source: string, destination: string) -> void`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_6_rename")]
pub unsafe extern "C" fn baml_fs_rename(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (src_hdr, src_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (dst_hdr, dst_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_fs_rename_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            src_hdr,
            src_pay,
            dst_hdr,
            dst_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.canonicalize(path: string) -> string`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_12_canonicalize")]
pub unsafe extern "C" fn baml_fs_canonicalize(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (path_hdr, path_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_canonicalize_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            path_hdr,
            path_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.write_atomic(path: string, content: uint8array) -> void`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_2_fs_13_write_uatomic")]
pub unsafe extern "C" fn baml_fs_write_atomic(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.fs.write_atomic: path must be a string".to_string()),
        );
    };
    let Some(content) = extract_bytes_arc(unsafe { arg(argv, 1) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.fs.write_atomic: content must be uint8array".to_string()),
        );
    };

    unsafe {
        start_native_async_operation(worker, classes, async move {
            let dest = PathBuf::from(&path);
            let parent = dest.parent().unwrap_or_else(|| std::path::Path::new("."));
            let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(".baml_tmp_{}_{seq}", std::process::id());
            let tmp_path = parent.join(tmp_name);

            let write_res: std::io::Result<()> = async {
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp_path)
                    .await?;
                f.write_all(content.as_ref()).await?;
                f.flush().await?;
                drop(f);
                tokio::fs::rename(&tmp_path, &dest).await?;
                Ok(())
            }
            .await;

            if let Err(e) = write_res {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(IoError::Io(format!(
                    "Failed to atomically write '{path}': {e}"
                )));
            }
            Ok(IoPayload::Null)
        })
    }
}

/// `baml.fs.File._read(self, limit: int) -> uint8array?`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_fs_4_File_6__uread")]
pub unsafe extern "C" fn baml_fs_file_read(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (file_hdr, file_pay) = unsafe { arg(argv, 0) }.to_parts();
    let limit = unsafe { arg(argv, 1) }.as_int().unwrap_or(0);
    let op = unsafe {
        baml_io_fs_file_read_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            file_hdr,
            file_pay,
            limit,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.File._bytes(self) -> uint8array`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_fs_4_File_7__ubytes")]
pub unsafe extern "C" fn baml_fs_file_bytes(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (file_hdr, file_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_file_bytes_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            file_hdr,
            file_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.File.close(self) -> null`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_fs_4_File_5_close")]
pub unsafe extern "C" fn baml_fs_file_close(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (file_hdr, file_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_file_close_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            file_hdr,
            file_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.File.seek_from(self, whence: "start" | "current" | "end", offset: int) -> int`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_fs_4_File_10_seek_ufrom")]
pub unsafe extern "C" fn baml_fs_file_seek_from(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (file_hdr, file_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (whence_hdr, whence_pay) = unsafe { arg(argv, 1) }.to_parts();
    let offset = unsafe { arg(argv, 2) }.as_int().unwrap_or(0);
    let op = unsafe {
        baml_io_fs_file_seek_from_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.InvalidArgument"),
            file_hdr,
            file_pay,
            whence_hdr,
            whence_pay,
            offset,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.File._write_some(self, data: uint8array) -> int`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_fs_4_File_13__uwrite_usome")]
pub unsafe extern "C" fn baml_fs_file_write_some(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (file_hdr, file_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (data_hdr, data_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_fs_file_write_some_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            file_hdr,
            file_pay,
            data_hdr,
            data_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.fs.File._flush(self) -> void`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_2_fs_4_File_7__uflush")]
pub unsafe extern "C" fn baml_fs_file_flush(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (file_hdr, file_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_fs_file_flush_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            file_hdr,
            file_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

// ============================================================================
// baml.http.* & baml.http.Response.* & baml.http._ResponseBody.*
// ============================================================================

/// `baml.http._fetch(url: string, timeout_nanos: bigint, connect_timeout_nanos: bigint) -> Response`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_http_7__ufetch")]
pub unsafe extern "C" fn baml_http_fetch(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (url_hdr, url_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (timeout_hdr, timeout_pay) = unsafe { arg(argv, 1) }.to_parts();
    let (conn_hdr, conn_pay) = unsafe { arg(argv, 2) }.to_parts();
    let op = unsafe {
        baml_io_http_fetch_start(
            worker_header(worker),
            lookup_baml_class("http.Response"),
            lookup_baml_class("http._ResponseBody"),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            url_hdr,
            url_pay,
            timeout_hdr,
            timeout_pay,
            conn_hdr,
            conn_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.http._send(request: Request, timeout_nanos: bigint, connect_timeout_nanos: bigint) -> Response`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_http_6__usend")]
pub unsafe extern "C" fn baml_http_send(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (req_hdr, req_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (timeout_hdr, timeout_pay) = unsafe { arg(argv, 1) }.to_parts();
    let (conn_hdr, conn_pay) = unsafe { arg(argv, 2) }.to_parts();
    let op = unsafe {
        baml_io_http_send_start(
            worker_header(worker),
            lookup_baml_class("http.Response"),
            lookup_baml_class("http._ResponseBody"),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            lookup_baml_class("errors.InvalidArgument"),
            req_hdr,
            req_pay,
            timeout_hdr,
            timeout_pay,
            conn_hdr,
            conn_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.http.Response.new(status_code: int, headers: map<string, string>, body: uint8array) -> Response`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_http_8_Response_3_new")]
pub unsafe extern "C" fn baml_http_response_new(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let status_code = unsafe { arg(argv, 0) }.as_int().unwrap_or(200);
    let (headers_hdr, headers_pay) = unsafe { arg(argv, 1) }.to_parts();
    let (body_hdr, body_pay) = unsafe { arg(argv, 2) }.to_parts();
    let op = unsafe {
        baml_io_http_response_new_start(
            worker_header(worker),
            lookup_baml_class("http.Response"),
            lookup_baml_class("http._ResponseBody"),
            status_code,
            headers_hdr,
            headers_pay,
            body_hdr,
            body_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.http._ResponseBody.text(self) -> string`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_http_14__uResponseBody_4_text")]
pub unsafe extern "C" fn baml_http_response_body_text(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (resp_hdr, resp_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_http_response_text_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            resp_hdr,
            resp_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.http._ResponseBody.bytes(self) -> uint8array`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_http_14__uResponseBody_5_bytes")]
pub unsafe extern "C" fn baml_http_response_body_bytes(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (resp_hdr, resp_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_http_response_bytes_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            resp_hdr,
            resp_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

// ============================================================================
// baml.net.TcpStream.*, baml.net.TcpListener.*, baml.net.UdpSocket.*
// ============================================================================

/// `baml.net.TcpStream._connect(addr: string, timeout_nanos: bigint) -> TcpStream`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_TcpStream_9__uconnect")]
pub unsafe extern "C" fn baml_net_tcp_connect(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (addr_hdr, addr_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (timeout_hdr, timeout_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_net_tcp_connect_start(
            worker_header(worker),
            lookup_baml_class("net.TcpStream"),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            addr_hdr,
            addr_pay,
            timeout_hdr,
            timeout_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.TcpStream._read(self, limit: int) -> uint8array?`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread")]
pub unsafe extern "C" fn baml_net_tcp_read(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (stream_hdr, stream_pay) = unsafe { arg(argv, 0) }.to_parts();
    let limit = unsafe { arg(argv, 1) }.as_int().unwrap_or(0);
    let op = unsafe {
        baml_io_net_tcp_read_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            stream_hdr,
            stream_pay,
            limit,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.TcpStream._write_some(self, data: uint8array) -> int`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome")]
pub unsafe extern "C" fn baml_net_tcp_write_some(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (stream_hdr, stream_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (data_hdr, data_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_net_tcp_write_some_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            stream_hdr,
            stream_pay,
            data_hdr,
            data_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.TcpStream.close(self) -> null`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_TcpStream_5_close")]
pub unsafe extern "C" fn baml_net_tcp_close(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (stream_hdr, stream_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_net_tcp_close_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            stream_hdr,
            stream_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.TcpListener.bind(addr: string) -> TcpListener`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_11_TcpListener_4_bind")]
pub unsafe extern "C" fn baml_net_tcp_listener_bind(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (addr_hdr, addr_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_net_tcp_listener_bind_start(
            worker_header(worker),
            lookup_baml_class("net.TcpListener"),
            lookup_baml_class("errors.Io"),
            addr_hdr,
            addr_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.TcpListener.accept(self) -> TcpStream`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_11_TcpListener_6_accept")]
pub unsafe extern "C" fn baml_net_tcp_listener_accept(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (listener_hdr, listener_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_net_tcp_listener_accept_start(
            worker_header(worker),
            lookup_baml_class("net.TcpStream"),
            lookup_baml_class("errors.Io"),
            listener_hdr,
            listener_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.TcpListener.close(self) -> null`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_11_TcpListener_5_close")]
pub unsafe extern "C" fn baml_net_tcp_listener_close(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (listener_hdr, listener_pay) = unsafe { arg(argv, 0) }.to_parts();
    let op = unsafe {
        baml_io_net_tcp_listener_close_start(
            worker_header(worker),
            lookup_baml_class("errors.Io"),
            listener_hdr,
            listener_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.net.UdpSocket.bind(addr: string) -> UdpSocket`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_UdpSocket_4_bind")]
pub unsafe extern "C" fn baml_net_udp_bind(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let Some(addr) = extract_string(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.net.UdpSocket.bind: addr must be a string".to_string()),
        );
    };
    let socket_cls = lookup_baml_class("net.UdpSocket");

    unsafe {
        start_native_async_operation(worker, classes, async move {
            let sock = tokio::net::UdpSocket::bind(&addr)
                .await
                .map_err(|e| IoError::Io(format!("Failed to bind UDP socket '{addr}': {e}")))?;
            let handle = UdpSocketHandle::new(sock);
            let raw = Box::into_raw(Box::new(handle)).cast::<c_void>();
            Ok(IoPayload::HandleInstance {
                class: socket_cls,
                owned_data: raw,
                drop_fn: drop_boxed_arc::<UdpSocketHandle>,
            })
        })
    }
}

/// `baml.net.UdpSocket._send_to(self, data: uint8array, addr: string, timeout_nanos: bigint) -> int`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_UdpSocket_10__usend_uto")]
pub unsafe extern "C" fn baml_net_udp_send_to(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        timeout: lookup_baml_class("errors.Timeout"),
        ..ErrorClasses::default()
    };
    let Some(handle) = extract_rust_handle_arc::<UdpSocketHandle>(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.net.UdpSocket.send_to: invalid socket handle".to_string()),
        );
    };
    let Some(data) = extract_bytes_arc(unsafe { arg(argv, 1) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.net.UdpSocket.send_to: data must be bytes".to_string()),
        );
    };
    let Some(addr) = extract_string(unsafe { arg(argv, 2) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.net.UdpSocket.send_to: addr must be a string".to_string()),
        );
    };
    let timeout_ns = extract_delay_nanos(unsafe { arg(argv, 3) });
    let timeout = (timeout_ns > 0).then(|| Duration::from_nanos(timeout_ns));

    unsafe {
        start_native_async_operation(worker, classes, async move {
            let guard = handle.socket.lock().await;
            let Some(sock) = guard.as_ref() else {
                return Err(IoError::Io("UDP socket is closed".to_string()));
            };
            let sent = if let Some(limit) = timeout {
                match tokio::time::timeout(limit, sock.send_to(data.as_ref(), &addr)).await {
                    Ok(Ok(n)) => n,
                    Ok(Err(e)) => {
                        return Err(IoError::Io(format!("UDP send_to '{addr}' failed: {e}")));
                    }
                    Err(_) => {
                        return Err(IoError::Timeout {
                            message: format!("UDP send_to '{addr}' timed out"),
                            timeout_type: "timeout",
                        });
                    }
                }
            } else {
                sock.send_to(data.as_ref(), &addr)
                    .await
                    .map_err(|e| IoError::Io(format!("UDP send_to '{addr}' failed: {e}")))?
            };
            Ok(IoPayload::Int(sent as i64))
        })
    }
}

/// `baml.net.UdpSocket._recv_from(self, timeout_nanos: bigint) -> Datagram`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_UdpSocket_12__urecv_ufrom")]
pub unsafe extern "C" fn baml_net_udp_recv_from(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        timeout: lookup_baml_class("errors.Timeout"),
        ..ErrorClasses::default()
    };
    let Some(handle) = extract_rust_handle_arc::<UdpSocketHandle>(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.net.UdpSocket.recv_from: invalid socket handle".to_string()),
        );
    };
    let timeout_ns = extract_delay_nanos(unsafe { arg(argv, 1) });
    let timeout = (timeout_ns > 0).then(|| Duration::from_nanos(timeout_ns));
    let datagram_cls = lookup_baml_class("net.Datagram");

    unsafe {
        start_native_async_operation(worker, classes, async move {
            let guard = handle.socket.lock().await;
            let Some(sock) = guard.as_ref() else {
                return Err(IoError::Io("UDP socket is closed".to_string()));
            };
            let mut buf = vec![0u8; 65_535];
            let (n, peer) = if let Some(limit) = timeout {
                match tokio::time::timeout(limit, sock.recv_from(&mut buf)).await {
                    Ok(Ok(res)) => res,
                    Ok(Err(e)) => {
                        return Err(IoError::Io(format!("UDP recv_from failed: {e}")));
                    }
                    Err(_) => {
                        return Err(IoError::Timeout {
                            message: "UDP recv_from timed out".to_string(),
                            timeout_type: "timeout",
                        });
                    }
                }
            } else {
                sock.recv_from(&mut buf)
                    .await
                    .map_err(|e| IoError::Io(format!("UDP recv_from failed: {e}")))?
            };
            buf.truncate(n);
            Ok(IoPayload::Datagram {
                class: datagram_cls,
                data: Arc::from(buf.into_boxed_slice()),
                addr: peer.to_string(),
            })
        })
    }
}

/// `baml.net.UdpSocket.close(self) -> null`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_net_9_UdpSocket_5_close")]
pub unsafe extern "C" fn baml_net_udp_close(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let Some(handle) = extract_rust_handle_arc::<UdpSocketHandle>(unsafe { arg(argv, 0) }) else {
        return fail_start(
            unsafe { &mut *worker },
            classes,
            IoError::Io("baml.net.UdpSocket.close: invalid socket handle".to_string()),
        );
    };
    unsafe {
        start_native_async_operation(worker, classes, async move {
            let mut guard = handle.socket.lock().await;
            let _ = guard.take();
            Ok(IoPayload::Null)
        })
    }
}

// ============================================================================
// baml.sys.*
// ============================================================================

/// `baml.sys._shell(command: string, options: _ProcessOptions) -> ProcessOutput`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_7__ushell")]
pub unsafe extern "C" fn baml_sys_shell(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (cmd_hdr, cmd_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (opts_hdr, opts_pay) = unsafe { arg(argv, 1) }.to_parts();
    let op = unsafe {
        baml_io_sys_shell_start(
            worker_header(worker),
            lookup_baml_class("sys.ProcessOutput"),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            lookup_baml_class("errors.InvalidArgument"),
            cmd_hdr,
            cmd_pay,
            opts_hdr,
            opts_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.sys._run(program: string, args: string[], options: _ProcessOptions) -> ProcessOutput`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_5__urun")]
pub unsafe extern "C" fn baml_sys_run(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let (prog_hdr, prog_pay) = unsafe { arg(argv, 0) }.to_parts();
    let (args_hdr, args_pay) = unsafe { arg(argv, 1) }.to_parts();
    let (opts_hdr, opts_pay) = unsafe { arg(argv, 2) }.to_parts();
    let op = unsafe {
        baml_io_sys_run_start(
            worker_header(worker),
            lookup_baml_class("sys.ProcessOutput"),
            lookup_baml_class("errors.Io"),
            lookup_baml_class("errors.Timeout"),
            lookup_baml_class("errors.InvalidArgument"),
            prog_hdr,
            prog_pay,
            args_hdr,
            args_pay,
            opts_hdr,
            opts_pay,
        )
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.sys.pid() -> int`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_3_pid")]
pub unsafe extern "C" fn baml_sys_pid(worker: *mut OSWorker, _argv: *const Value) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let op = unsafe { baml_io_sys_pid_start(worker_header(worker)) };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.sys.current_dir() -> string`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_12_current_udir")]
pub unsafe extern "C" fn baml_sys_current_dir(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let op = unsafe {
        baml_io_sys_current_dir_start(worker_header(worker), lookup_baml_class("errors.Io"))
    };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.sys.current_exe() -> string`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_12_current_uexe")]
pub unsafe extern "C" fn baml_sys_current_exe(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    unsafe {
        start_native_async_operation(worker, classes, async move {
            let exe = std::env::current_exe()
                .map_err(|e| IoError::Io(format!("Failed to get current_exe: {e}")))?;
            Ok(IoPayload::String(exe.to_string_lossy().into_owned()))
        })
    }
}

/// `baml.sys.home_dir() -> string?`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_9_home_udir")]
pub unsafe extern "C" fn baml_sys_home_dir(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    unsafe {
        start_native_async_operation(worker, classes, async move {
            #[cfg(windows)]
            let home = std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string_lossy().into_owned());
            #[cfg(not(windows))]
            let home = std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string_lossy().into_owned());
            Ok(IoPayload::OptString(home))
        })
    }
}

/// `baml.sys.platform() -> string`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_8_platform")]
pub unsafe extern "C" fn baml_sys_platform(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let op = unsafe { baml_io_sys_platform_start(worker_header(worker)) };
    unsafe { wrap_operation_for_native_async(worker, op) }
}

/// `baml.sys.host_info() -> HostInfo`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_sys_10_host_uinfo")]
pub unsafe extern "C" fn baml_sys_host_info(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let classes = ErrorClasses {
        io: lookup_baml_class("errors.Io"),
        ..ErrorClasses::default()
    };
    let host_info_cls = lookup_baml_class("sys.HostInfo");
    unsafe {
        start_native_async_operation(worker, classes, async move {
            let cpu_count =
                std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get) as i64;
            let stderr_is_terminal = std::io::stderr().is_terminal();
            Ok(IoPayload::HostInfo {
                class: host_info_cls,
                platform: std::env::consts::OS.to_string(),
                architecture: std::env::consts::ARCH.to_string(),
                cpu_count,
                stderr_is_terminal,
            })
        })
    }
}

// ============================================================================
// Uniform `UNIMPLEMENTED_NATIVE_STDLIB` stubs for remaining `baml.{fs,sys,http}`
// `//rust:async` declarations (ensures linking succeeds even when Cleanup impls
// reference unimplemented handle close methods, and panics uniformly on call).
// ============================================================================

#[allow(improper_ctypes)]
unsafe extern "C" {
    fn baml_rt_unimplemented_native_stdlib(
        worker: *mut OSWorkerHeader,
        name_ptr: *const u8,
        name_len: usize,
    ) -> Value;

    fn baml_native_rt_async_start(
        worker: *mut OSWorker,
        fut_ptr: *mut c_void,
        poll_fn: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut OSWorker, *mut Value) -> u64,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    ) -> *mut c_void;
}

const NATIVE_ASYNC_THREW: u64 = 2;

unsafe extern "C" fn poll_unimplemented_io_op(
    fut_ptr: *mut c_void,
    _waker_cx: *mut c_void,
    worker: *mut OSWorker,
    out_val: *mut Value,
) -> u64 {
    let name_box = unsafe { Box::from_raw(fut_ptr.cast::<&'static str>()) };
    let name = *name_box;
    let res = unsafe {
        baml_rt_unimplemented_native_stdlib(
            (&raw mut (*worker).header).cast::<OSWorkerHeader>(),
            name.as_ptr(),
            name.len(),
        )
    };
    if !out_val.is_null() {
        unsafe { *out_val = res };
    }
    NATIVE_ASYNC_THREW
}

unsafe extern "C" fn drop_unimplemented_io_op(fut_ptr: *mut c_void) {
    if !fut_ptr.is_null() {
        let _ = unsafe { Box::from_raw(fut_ptr.cast::<&'static str>()) };
    }
}

unsafe fn start_unimplemented_io(worker: *mut OSWorker, name: &'static str) -> *mut c_void {
    if worker.is_null() {
        return ptr::null_mut();
    }
    let fut_ptr = Box::into_raw(Box::new(name)).cast::<c_void>();
    unsafe {
        baml_native_rt_async_start(
            worker,
            fut_ptr,
            poll_unimplemented_io_op,
            drop_unimplemented_io_op,
        )
    }
}

macro_rules! unimplemented_io_async {
    ($( $fn_name:ident => $export:literal ($label:literal); )*) => {
        $(
            #[unsafe(export_name = $export)]
            pub unsafe extern "C" fn $fn_name(
                worker: *mut OSWorker,
                _argv: *const Value,
            ) -> *mut c_void {
                unsafe { start_unimplemented_io(worker, $label) }
            }
        )*
    };
}

unimplemented_io_async! {
    baml_fs_lock => "__baml_rust_F_4_baml_1_2_fs_4_lock" ("baml.fs.lock");
    baml_fs_lock_close => "__baml_rust_M_4_baml_1_2_fs_4_Lock_5_close" ("baml.fs.Lock.close");
    baml_sys_subprocess => "__baml_rust_F_4_baml_1_3_sys_12__usubprocess" ("baml.sys._subprocess");
    baml_sys_host_target => "__baml_rust_F_4_baml_1_3_sys_12_host_utarget" ("baml.sys.host_target");
    baml_sys_subprocess_state_wait => "__baml_rust_M_4_baml_1_3_sys_17__uSubprocessState_4_wait" ("baml.sys._SubprocessState.wait");
    baml_sys_subprocess_state_kill => "__baml_rust_M_4_baml_1_3_sys_17__uSubprocessState_4_kill" ("baml.sys._SubprocessState.kill");
    baml_sys_subprocess_state_close => "__baml_rust_M_4_baml_1_3_sys_17__uSubprocessState_5_close" ("baml.sys._SubprocessState.close");
    baml_sys_subprocess_read_pipe_close => "__baml_rust_M_4_baml_1_3_sys_20__uSubprocessReadPipe_5_close" ("baml.sys._SubprocessReadPipe.close");
    baml_sys_subprocess_read_pipe_read => "__baml_rust_M_4_baml_1_3_sys_20__uSubprocessReadPipe_6__uread" ("baml.sys._SubprocessReadPipe._read");
    baml_sys_subprocess_write_pipe_close => "__baml_rust_M_4_baml_1_3_sys_21__uSubprocessWritePipe_5_close" ("baml.sys._SubprocessWritePipe.close");
    baml_sys_subprocess_write_pipe_write_some => "__baml_rust_M_4_baml_1_3_sys_21__uSubprocessWritePipe_13__uwrite_usome" ("baml.sys._SubprocessWritePipe._write_some");
    baml_sys_subprocess_write_pipe_flush => "__baml_rust_M_4_baml_1_3_sys_21__uSubprocessWritePipe_7__uflush" ("baml.sys._SubprocessWritePipe._flush");
    baml_http_response_new_streaming => "__baml_rust_M_4_baml_1_4_http_8_Response_14_new_ustreaming" ("baml.http.Response.new_streaming");
    baml_http_response_body_write => "__baml_rust_M_4_baml_1_4_http_14__uResponseBody_5_write" ("baml.http._ResponseBody.write");
    baml_http_response_body_end => "__baml_rust_M_4_baml_1_4_http_14__uResponseBody_3_end" ("baml.http._ResponseBody.end");
    baml_http_sse_state_next => "__baml_rust_M_4_baml_1_4_http_10__uSseState_4_next" ("baml.http._SseState.next");
    baml_http_sse_state_close => "__baml_rust_M_4_baml_1_4_http_10__uSseState_5_close" ("baml.http._SseState.close");
    baml_http_send_sse => "__baml_rust_F_4_baml_1_4_http_11__usend_usse" ("baml.http._send_sse");
    baml_http_server_bind => "__baml_rust_M_4_baml_1_4_http_6_Server_4_bind" ("baml.http.Server.bind");
    baml_http_server_serve => "__baml_rust_M_4_baml_1_4_http_6_Server_7__userve" ("baml.http.Server._serve");
    baml_http_client_new => "__baml_rust_M_4_baml_1_4_http_6_Client_5__unew" ("baml.http.Client._new");
}
