//! Async filesystem builtins (`baml.fs.*` and `baml.fs.File.*`) backed by `tokio::fs`
//! with zero-copy `ExternalStringObject` and `BytesObject` results.

use std::{ffi::c_void, io::SeekFrom, sync::Arc};

use bex2_heap::{EXTERNAL_STRING_THRESHOLD, OSWorker};
use bex2_heap_types::{
    object::{ClassObject, OSWorkerHeader},
    value::Value,
};
use bex2_scheduler::extract_instance_handle_arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::{
    operation::{ErrorClasses, IoError, IoPayload, fail_start, start_operation},
    value_conv::{drop_boxed_arc, extract_bytes_arc, extract_string, read_instance_slot},
};

/// Native handle stored in slot 0 (`_handle`) of `baml.fs.File`.
pub struct FileHandle {
    pub file: tokio::sync::Mutex<Option<tokio::fs::File>>,
}

impl FileHandle {
    fn new(file: tokio::fs::File) -> Arc<Self> {
        Arc::new(Self {
            file: tokio::sync::Mutex::new(Some(file)),
        })
    }
}

/// `baml.fs.open(path: string, mode: string) -> File`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_open_start(
    worker_header: *mut OSWorkerHeader,
    file_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    invalid_arg_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
    mode_hdr: usize,
    mode_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        invalid_arg: invalid_arg_cls,
        ..ErrorClasses::default()
    };

    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.fs.open: path must be a string".to_string()),
        );
    };
    let Some(mode) = extract_string(Value::from_parts(mode_hdr, mode_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.fs.open: mode must be a string".to_string()),
        );
    };

    let mut opts = tokio::fs::OpenOptions::new();
    match mode.as_str() {
        "r" => {
            opts.read(true);
        }
        "r+" => {
            opts.read(true).write(true);
        }
        "w" => {
            opts.write(true).create(true).truncate(true);
        }
        "w+" => {
            opts.read(true).write(true).create(true).truncate(true);
        }
        "a" => {
            opts.append(true).create(true);
        }
        "a+" => {
            opts.read(true).append(true).create(true);
        }
        other => {
            return fail_start(
                worker,
                classes,
                IoError::InvalidArgument(format!("baml.fs.open: invalid mode `{other}`")),
            );
        }
    }

    let file_cls_addr = file_cls as usize;
    start_operation(worker, classes, async move {
        let file = opts
            .open(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to open '{path}': {e}")))?;
        let handle = FileHandle::new(file);
        let raw = Box::into_raw(Box::new(handle)).cast::<c_void>();
        Ok(IoPayload::HandleInstance {
            class: file_cls_addr as *const ClassObject,
            owned_data: raw,
            drop_fn: drop_boxed_arc::<FileHandle>,
        })
    })
}

/// `baml.fs.read(path: string) -> string`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_read_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    parse_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        parse_error: parse_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.read: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to read '{path}': {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| IoError::ParseError(format!("File '{path}' is not valid UTF-8: {e}")))?;
        if text.len() >= EXTERNAL_STRING_THRESHOLD {
            let arc: Arc<[u8]> = Arc::from(text.into_bytes().into_boxed_slice());
            Ok(IoPayload::ExternalUtf8(arc))
        } else {
            Ok(IoPayload::String(text))
        }
    })
}

/// `baml.fs.write(path: string, content: string) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_write_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
    content_hdr: usize,
    content_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.write: path must be a string".to_string()),
        );
    };
    let Some(content) = extract_bytes_arc(Value::from_parts(content_hdr, content_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.write: content must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let n = content.len();
        tokio::fs::write(&path, content.as_ref())
            .await
            .map_err(|e| IoError::Io(format!("Failed to write '{path}': {e}")))?;
        Ok(IoPayload::Int(n as i64))
    })
}

/// `baml.fs.write_bytes(path: string, content: uint8array) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_write_bytes_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
    content_hdr: usize,
    content_pay: usize,
) -> *mut c_void {
    unsafe {
        baml_io_fs_write_start(
            worker_header,
            io_err_cls,
            path_hdr,
            path_pay,
            content_hdr,
            content_pay,
        )
    }
}

/// `baml.fs.exists(path: string) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_exists_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.exists: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let exists = tokio::fs::try_exists(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to check '{path}': {e}")))?;
        Ok(IoPayload::Bool(exists))
    })
}

/// `baml.fs.remove(path: string) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_remove_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.remove: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        tokio::fs::remove_file(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to remove '{path}': {e}")))?;
        Ok(IoPayload::Null)
    })
}

/// `baml.fs.size(path: string) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_size_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.size: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to stat '{path}': {e}")))?;
        Ok(IoPayload::Int(meta.len() as i64))
    })
}

/// `baml.fs.mkdir(path: string, options: MkdirOptions) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_mkdir_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
    opts_hdr: usize,
    opts_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.mkdir: path must be a string".to_string()),
        );
    };
    let opts_val = Value::from_parts(opts_hdr, opts_pay);
    let recursive = read_instance_slot(opts_val, 0).as_bool().unwrap_or(false);

    start_operation(worker, classes, async move {
        let res = if recursive {
            tokio::fs::create_dir_all(&path).await
        } else {
            tokio::fs::create_dir(&path).await
        };
        res.map_err(|e| IoError::Io(format!("Failed to create directory '{path}': {e}")))?;
        Ok(IoPayload::Null)
    })
}

/// `baml.fs.remove_dir(path: string) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_remove_dir_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.remove_dir: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        tokio::fs::remove_dir(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to remove directory '{path}': {e}")))?;
        Ok(IoPayload::Null)
    })
}

/// `baml.fs.remove_dir_all(path: string) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_remove_dir_all_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.remove_dir_all: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        match tokio::fs::remove_dir_all(&path).await {
            Ok(()) => Ok(IoPayload::Null),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(IoPayload::Null),
            Err(e) => Err(IoError::Io(format!(
                "Failed to remove directory '{path}': {e}"
            ))),
        }
    })
}

/// `baml.fs.rename(source: string, destination: string) -> void`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_rename_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    src_hdr: usize,
    src_pay: usize,
    dst_hdr: usize,
    dst_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(src) = extract_string(Value::from_parts(src_hdr, src_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.rename: source must be a string".to_string()),
        );
    };
    let Some(dst) = extract_string(Value::from_parts(dst_hdr, dst_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.rename: destination must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        tokio::fs::rename(&src, &dst)
            .await
            .map_err(|e| IoError::Io(format!("Failed to rename '{src}' to '{dst}': {e}")))?;
        Ok(IoPayload::Null)
    })
}

/// `baml.fs.canonicalize(path: string) -> string`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_canonicalize_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    path_hdr: usize,
    path_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(path) = extract_string(Value::from_parts(path_hdr, path_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.canonicalize: path must be a string".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let canon = tokio::fs::canonicalize(&path)
            .await
            .map_err(|e| IoError::Io(format!("Failed to canonicalize '{path}': {e}")))?;
        Ok(IoPayload::String(canon.to_string_lossy().into_owned()))
    })
}

/// `baml.fs.File.read(self, limit: int) -> uint8array?`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_file_read_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    file_hdr: usize,
    file_pay: usize,
    limit: i64,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<FileHandle>(Value::from_parts(file_hdr, file_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.read: invalid file handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.file.lock().await;
        let Some(file) = guard.as_mut() else {
            return Err(IoError::Io("File handle is closed".to_string()));
        };
        if limit <= 0 {
            return Ok(IoPayload::OptBytes(Some(Arc::from(&[][..]))));
        }
        let cap = usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(16 * 1024 * 1024);
        let mut buf = vec![0u8; cap];
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| IoError::Io(format!("Failed to read file: {e}")))?;
        if n == 0 {
            Ok(IoPayload::OptBytes(None))
        } else {
            buf.truncate(n);
            let arc: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
            Ok(IoPayload::OptBytes(Some(arc)))
        }
    })
}

/// `baml.fs.File.bytes(self) -> uint8array`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_file_bytes_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    file_hdr: usize,
    file_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<FileHandle>(Value::from_parts(file_hdr, file_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.bytes: invalid file handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.file.lock().await;
        let Some(file) = guard.as_mut() else {
            return Err(IoError::Io("File handle is closed".to_string()));
        };
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)
            .await
            .map_err(|e| IoError::Io(format!("Failed to read file: {e}")))?;
        let arc: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
        Ok(IoPayload::Bytes(arc))
    })
}

/// `baml.fs.File.write_some(self, data: uint8array) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_file_write_some_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    file_hdr: usize,
    file_pay: usize,
    data_hdr: usize,
    data_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<FileHandle>(Value::from_parts(file_hdr, file_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.write_some: invalid file handle".to_string()),
        );
    };
    let Some(data) = extract_bytes_arc(Value::from_parts(data_hdr, data_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.write_some: data must be bytes".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.file.lock().await;
        let Some(file) = guard.as_mut() else {
            return Err(IoError::Io("File handle is closed".to_string()));
        };
        let n = file
            .write(data.as_ref())
            .await
            .map_err(|e| IoError::Io(format!("Failed to write file: {e}")))?;
        Ok(IoPayload::Int(n as i64))
    })
}

/// `baml.fs.File.flush(self) -> void`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_file_flush_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    file_hdr: usize,
    file_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<FileHandle>(Value::from_parts(file_hdr, file_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.flush: invalid file handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.file.lock().await;
        let Some(file) = guard.as_mut() else {
            return Err(IoError::Io("File handle is closed".to_string()));
        };
        file.flush()
            .await
            .map_err(|e| IoError::Io(format!("Failed to flush file: {e}")))?;
        Ok(IoPayload::Null)
    })
}

/// `baml.fs.File.close(self) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_file_close_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    file_hdr: usize,
    file_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<FileHandle>(Value::from_parts(file_hdr, file_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.close: invalid file handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.file.lock().await;
        if let Some(mut file) = guard.take() {
            file.flush()
                .await
                .map_err(|e| IoError::Io(format!("Failed to flush file on close: {e}")))?;
        }
        Ok(IoPayload::Null)
    })
}

/// `baml.fs.File.seek_from(self, whence, offset: int) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_fs_file_seek_from_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    invalid_arg_cls: *const ClassObject,
    file_hdr: usize,
    file_pay: usize,
    whence_hdr: usize,
    whence_pay: usize,
    offset: i64,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        invalid_arg: invalid_arg_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<FileHandle>(Value::from_parts(file_hdr, file_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.fs.File.seek_from: invalid file handle".to_string()),
        );
    };
    let Some(whence) = extract_string(Value::from_parts(whence_hdr, whence_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.fs.File.seek_from: whence must be a string".to_string()),
        );
    };
    let seek_pos = match whence.as_str() {
        "start" => {
            if offset < 0 {
                return fail_start(
                    worker,
                    classes,
                    IoError::InvalidArgument(
                        "baml.fs.File.seek_from: offset cannot be negative for whence=\"start\""
                            .to_string(),
                    ),
                );
            }
            SeekFrom::Start(offset as u64)
        }
        "current" => SeekFrom::Current(offset),
        "end" => SeekFrom::End(offset),
        other => {
            return fail_start(
                worker,
                classes,
                IoError::InvalidArgument(format!(
                    "baml.fs.File.seek_from: invalid whence `{other}`"
                )),
            );
        }
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.file.lock().await;
        let Some(file) = guard.as_mut() else {
            return Err(IoError::Io("File handle is closed".to_string()));
        };
        let pos = file
            .seek(seek_pos)
            .await
            .map_err(|e| IoError::Io(format!("Failed to seek file: {e}")))?;
        Ok(IoPayload::Int(pos as i64))
    })
}
