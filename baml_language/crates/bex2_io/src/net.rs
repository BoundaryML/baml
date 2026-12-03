//! Async TCP networking builtins (`baml.net.TcpStream.*`, `baml.net.TcpListener.*`)
//! backed by `tokio::net`.

use std::{ffi::c_void, sync::Arc, time::Duration};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{ClassObject, OSWorkerHeader},
    value::Value,
};
use bex2_scheduler::{extract_delay_nanos, extract_instance_handle_arc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{
    operation::{ErrorClasses, IoError, IoPayload, fail_start, start_operation},
    value_conv::{drop_boxed_arc, extract_bytes_arc, extract_string},
};

/// Native handle stored in slot 0 (`_handle`) of `baml.net.TcpStream`.
pub struct TcpStreamHandle {
    pub stream: tokio::sync::Mutex<Option<tokio::net::TcpStream>>,
}

impl TcpStreamHandle {
    fn new(stream: tokio::net::TcpStream) -> Arc<Self> {
        Arc::new(Self {
            stream: tokio::sync::Mutex::new(Some(stream)),
        })
    }
}

/// Native handle stored in slot 0 (`_handle`) of `baml.net.TcpListener`.
pub struct TcpListenerHandle {
    pub listener: tokio::sync::Mutex<Option<tokio::net::TcpListener>>,
}

impl TcpListenerHandle {
    fn new(listener: tokio::net::TcpListener) -> Arc<Self> {
        Arc::new(Self {
            listener: tokio::sync::Mutex::new(Some(listener)),
        })
    }
}

/// `baml.net.TcpStream._connect(addr: string, timeout_nanos: bigint) -> TcpStream`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_connect_start(
    worker_header: *mut OSWorkerHeader,
    stream_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    addr_hdr: usize,
    addr_pay: usize,
    timeout_hdr: usize,
    timeout_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        ..ErrorClasses::default()
    };
    let Some(addr) = extract_string(Value::from_parts(addr_hdr, addr_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpStream.connect: addr must be a string".to_string()),
        );
    };
    let timeout_ns = extract_delay_nanos(Value::from_parts(timeout_hdr, timeout_pay));
    let timeout = (timeout_ns > 0).then(|| Duration::from_nanos(timeout_ns));
    let stream_cls_addr = stream_cls as usize;

    start_operation(worker, classes, async move {
        let stream = if let Some(limit) = timeout {
            match tokio::time::timeout(limit, tokio::net::TcpStream::connect(&addr)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    return Err(IoError::Io(format!("Failed to connect to '{addr}': {e}")));
                }
                Err(_) => {
                    return Err(IoError::Timeout {
                        message: format!("TCP connect to '{addr}' timed out"),
                        timeout_type: "timeout",
                    });
                }
            }
        } else {
            tokio::net::TcpStream::connect(&addr)
                .await
                .map_err(|e| IoError::Io(format!("Failed to connect to '{addr}': {e}")))?
        };
        let handle = TcpStreamHandle::new(stream);
        let raw = Box::into_raw(Box::new(handle)).cast::<c_void>();
        Ok(IoPayload::HandleInstance {
            class: stream_cls_addr as *const ClassObject,
            owned_data: raw,
            drop_fn: drop_boxed_arc::<TcpStreamHandle>,
        })
    })
}

/// `baml.net.TcpStream.read(self, limit: int) -> uint8array?`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_read_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    stream_hdr: usize,
    stream_pay: usize,
    limit: i64,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<TcpStreamHandle>(Value::from_parts(stream_hdr, stream_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpStream.read: invalid stream handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.stream.lock().await;
        let Some(stream) = guard.as_mut() else {
            return Err(IoError::Io("TCP stream is closed".to_string()));
        };
        if limit <= 0 {
            return Ok(IoPayload::OptBytes(Some(Arc::from(&[][..]))));
        }
        let cap = usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(16 * 1024 * 1024);
        let mut buf = vec![0u8; cap];
        let n = stream
            .read(&mut buf)
            .await
            .map_err(|e| IoError::Io(format!("TCP read failed: {e}")))?;
        if n == 0 {
            Ok(IoPayload::OptBytes(None))
        } else {
            buf.truncate(n);
            let arc: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
            Ok(IoPayload::OptBytes(Some(arc)))
        }
    })
}

/// `baml.net.TcpStream.write_some(self, data: uint8array) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_write_some_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    stream_hdr: usize,
    stream_pay: usize,
    data_hdr: usize,
    data_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<TcpStreamHandle>(Value::from_parts(stream_hdr, stream_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpStream.write_some: invalid stream handle".to_string()),
        );
    };
    let Some(data) = extract_bytes_arc(Value::from_parts(data_hdr, data_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpStream.write_some: data must be bytes".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.stream.lock().await;
        let Some(stream) = guard.as_mut() else {
            return Err(IoError::Io("TCP stream is closed".to_string()));
        };
        let n = stream
            .write(data.as_ref())
            .await
            .map_err(|e| IoError::Io(format!("TCP write failed: {e}")))?;
        Ok(IoPayload::Int(n as i64))
    })
}

/// `baml.net.TcpStream.close(self) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_close_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    stream_hdr: usize,
    stream_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) =
        extract_instance_handle_arc::<TcpStreamHandle>(Value::from_parts(stream_hdr, stream_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpStream.close: invalid stream handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.stream.lock().await;
        if let Some(mut stream) = guard.take() {
            let _ = stream.shutdown().await;
        }
        Ok(IoPayload::Null)
    })
}

/// `baml.net.TcpListener.bind(addr: string) -> TcpListener`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_listener_bind_start(
    worker_header: *mut OSWorkerHeader,
    listener_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    addr_hdr: usize,
    addr_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(addr) = extract_string(Value::from_parts(addr_hdr, addr_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpListener.bind: addr must be a string".to_string()),
        );
    };
    let listener_cls_addr = listener_cls as usize;

    start_operation(worker, classes, async move {
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| IoError::Io(format!("Failed to bind TCP listener '{addr}': {e}")))?;
        let handle = TcpListenerHandle::new(listener);
        let raw = Box::into_raw(Box::new(handle)).cast::<c_void>();
        Ok(IoPayload::HandleInstance {
            class: listener_cls_addr as *const ClassObject,
            owned_data: raw,
            drop_fn: drop_boxed_arc::<TcpListenerHandle>,
        })
    })
}

/// `baml.net.TcpListener.accept(self) -> TcpStream`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_listener_accept_start(
    worker_header: *mut OSWorkerHeader,
    stream_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    listener_hdr: usize,
    listener_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) = extract_instance_handle_arc::<TcpListenerHandle>(Value::from_parts(
        listener_hdr,
        listener_pay,
    )) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpListener.accept: invalid listener handle".to_string()),
        );
    };
    let stream_cls_addr = stream_cls as usize;

    start_operation(worker, classes, async move {
        let guard = handle.listener.lock().await;
        let Some(listener) = guard.as_ref() else {
            return Err(IoError::Io("TCP listener is closed".to_string()));
        };
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| IoError::Io(format!("TCP accept failed: {e}")))?;
        let stream_handle = TcpStreamHandle::new(stream);
        let raw = Box::into_raw(Box::new(stream_handle)).cast::<c_void>();
        Ok(IoPayload::HandleInstance {
            class: stream_cls_addr as *const ClassObject,
            owned_data: raw,
            drop_fn: drop_boxed_arc::<TcpStreamHandle>,
        })
    })
}

/// `baml.net.TcpListener.close(self) -> null`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_net_tcp_listener_close_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    listener_hdr: usize,
    listener_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    let Some(handle) = extract_instance_handle_arc::<TcpListenerHandle>(Value::from_parts(
        listener_hdr,
        listener_pay,
    )) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.net.TcpListener.close: invalid listener handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let mut guard = handle.listener.lock().await;
        let _ = guard.take();
        Ok(IoPayload::Null)
    })
}
