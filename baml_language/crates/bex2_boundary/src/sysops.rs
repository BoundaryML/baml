//! Bridges `bex2_embed::sysops::SysopHost` to `bex2_boundary`'s `EVENT_SYSOP`
//! queue and `baml_lib_sysop_complete` C entry point.
//!
//! When a host configures any sysop capability as `SysopPolicy::HostDelegated`,
//! `BoundarySysopHost` is installed as the runtime's process-wide [`SysopHost`].
//! Async sysops (`env`, `http`, `fs`, `ws`) emit [`crate::library::EVENT_SYSOP`]
//! events onto the library's `EventSink` (waking `baml_lib_wake_fd`) and receive
//! results via [`BoundarySysopHost::complete`] (`baml_lib_sysop_complete`).
//! Dynamic `env` lookups run asynchronously through `baml_native_rt`'s
//! `HostOp` table (without blocking a worker or `bex2_blocking` thread),
//! preserve host `Error` and `Timeout` payloads, and cancel immediately when
//! the BAML call is cancelled or timed out.

use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use bex2_embed::sysops::{FsHandle, OpId, SysopHost, SysopKind, SysopStatus, complete_sysop};

use crate::library::{EVENT_SYSOP, Event, EventSink, Status};

/// Flag bit 0 in `baml_lib_config.sysop_flags`: apply `sysop_policy_mask`.
pub const SYSOP_POLICY_SET: u32 = 1;

/// `status` values for `baml_lib_sysop_complete` (matching `baml_native_rt::host::Status`).
pub const SYSOP_STATUS_DATA: u32 = SysopStatus::Data as u32;
pub const SYSOP_STATUS_END: u32 = SysopStatus::End as u32;
pub const SYSOP_STATUS_ERROR: u32 = SysopStatus::Error as u32;
pub const SYSOP_STATUS_TIMEOUT: u32 = SysopStatus::Timeout as u32;

/// Verbs encoded in the upper 32 bits of `baml_lib_event.host_fn` for
/// `BAML_LIB_EVENT_SYSOP`. The lower 32 bits hold `SysopKind as u32`.
pub mod verb {
    pub const ENV_GET: u32 = 0;
    pub const ENV_CANCEL: u32 = 1;

    pub const FS_OP: u32 = 0;
    pub const FS_CANCEL: u32 = 1;
    pub const FS_CLOSE_HANDLE: u32 = 2;

    pub const HTTP_START: u32 = 0;
    pub const HTTP_PULL: u32 = 1;
    pub const HTTP_ABORT: u32 = 2;

    pub const WS_OPEN: u32 = 0;
    pub const WS_CANCEL: u32 = 1;
    pub const WS_RECV: u32 = 2;
    pub const WS_SEND: u32 = 3;
    pub const WS_CLOSE: u32 = 4;
    pub const WS_RELEASE: u32 = 5;
}

fn pack_sysop_tag(kind: SysopKind, verb: u32) -> u64 {
    u64::from(kind as u8) | (u64::from(verb) << 32)
}

pub struct BoundarySysopHost {
    events: Weak<EventSink>,
    active_env_ops: Mutex<HashSet<OpId>>,
    stopped: AtomicBool,
}

impl BoundarySysopHost {
    pub fn new(events: &Arc<EventSink>) -> Arc<Self> {
        Arc::new(Self {
            events: Arc::downgrade(events),
            active_env_ops: Mutex::new(HashSet::new()),
            stopped: AtomicBool::new(false),
        })
    }

    fn emit(&self, kind: SysopKind, verb: u32, op_id: OpId, bytes: Vec<u8>) -> bool {
        if self.stopped.load(Ordering::Acquire) {
            return false;
        }
        let Some(sink) = self.events.upgrade() else {
            return false;
        };
        sink.push(Event {
            call: 0,
            kind: EVENT_SYSOP,
            status: Status::Returned,
            bytes,
            reply: u64::from(op_id),
            host_fn: pack_sysop_tag(kind, verb),
            holds: Vec::new(),
        });
        true
    }

    /// Delivers a host completion for `op_id` from `baml_lib_sysop_complete`.
    pub fn complete(&self, op_id: OpId, status: u32, data: &[u8]) {
        self.active_env_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&op_id);
        complete_sysop(op_id, status, data.to_vec());
    }

    /// Fails any pending delegated `env` operations during `Library::stop`.
    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        let pending: Vec<OpId> = self
            .active_env_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .collect();
        for op in pending {
            complete_sysop(op, SYSOP_STATUS_ERROR, b"library is shutting down".to_vec());
        }
    }
}

impl SysopHost for BoundarySysopHost {
    fn env_get(&self, _key: &str) -> Option<Vec<u8>> {
        // Delegated env lookups always run via `env_start` / `env_get_async`;
        // never fall back to the process environment here.
        None
    }

    fn env_start(&self, op: OpId, key: &str) -> bool {
        {
            let mut active = self
                .active_env_ops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.stopped.load(Ordering::Acquire) {
                complete_sysop(op, SYSOP_STATUS_ERROR, b"library is shutting down".to_vec());
                return true;
            }
            active.insert(op);
        }
        if !self.emit(SysopKind::Env, verb::ENV_GET, op, key.as_bytes().to_vec()) {
            self.active_env_ops
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&op);
            complete_sysop(op, SYSOP_STATUS_ERROR, b"library is shutting down".to_vec());
        }
        true
    }

    fn env_cancel(&self, op: OpId) {
        self.active_env_ops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&op);
        let _ = self.emit(SysopKind::Env, verb::ENV_CANCEL, op, Vec::new());
    }

    fn http_start(&self, op: OpId, request: &[u8]) {
        if !self.emit(SysopKind::Http, verb::HTTP_START, op, request.to_vec()) {
            complete_sysop(op, SYSOP_STATUS_ERROR, b"library is shutting down".to_vec());
        }
    }

    fn http_pull(&self, op: OpId, credits: u32) {
        let _ = self.emit(
            SysopKind::Http,
            verb::HTTP_PULL,
            op,
            credits.to_le_bytes().to_vec(),
        );
    }

    fn http_abort(&self, op: OpId) {
        let _ = self.emit(SysopKind::Http, verb::HTTP_ABORT, op, Vec::new());
    }

    fn fs_op(&self, op: OpId, kind: u32, request: &[u8]) -> bool {
        let mut payload = Vec::with_capacity(4 + request.len());
        payload.extend_from_slice(&kind.to_le_bytes());
        payload.extend_from_slice(request);
        self.emit(SysopKind::Filesystem, verb::FS_OP, op, payload)
    }

    fn fs_cancel(&self, op: OpId) {
        let _ = self.emit(SysopKind::Filesystem, verb::FS_CANCEL, op, Vec::new());
    }

    fn fs_close_handle(&self, handle: FsHandle) {
        let _ = self.emit(
            SysopKind::Filesystem,
            verb::FS_CLOSE_HANDLE,
            0,
            handle.to_le_bytes().to_vec(),
        );
    }

    fn ws_open(&self, op: OpId, request: &[u8]) -> bool {
        self.emit(SysopKind::WebSocket, verb::WS_OPEN, op, request.to_vec())
    }

    fn ws_cancel(&self, op: OpId) {
        let _ = self.emit(SysopKind::WebSocket, verb::WS_CANCEL, op, Vec::new());
    }

    fn ws_recv(&self, op: OpId, socket: u32) {
        if !self.emit(
            SysopKind::WebSocket,
            verb::WS_RECV,
            op,
            socket.to_le_bytes().to_vec(),
        ) {
            complete_sysop(op, SYSOP_STATUS_ERROR, b"library is shutting down".to_vec());
        }
    }

    fn ws_send(&self, socket: u32, binary: bool, data: &[u8]) -> bool {
        let mut payload = Vec::with_capacity(5 + data.len());
        payload.extend_from_slice(&socket.to_le_bytes());
        payload.push(u8::from(binary));
        payload.extend_from_slice(data);
        self.emit(SysopKind::WebSocket, verb::WS_SEND, 0, payload)
    }

    fn ws_close(&self, socket: u32, code: u16, reason: &str) -> bool {
        let mut payload = Vec::with_capacity(6 + reason.len());
        payload.extend_from_slice(&socket.to_le_bytes());
        payload.extend_from_slice(&code.to_le_bytes());
        payload.extend_from_slice(reason.as_bytes());
        // An SDK does not say which codes it can send.
        let _ = self.emit(SysopKind::WebSocket, verb::WS_CLOSE, 0, payload);
        true
    }

    fn ws_release(&self, socket: u32) {
        let _ = self.emit(
            SysopKind::WebSocket,
            verb::WS_RELEASE,
            0,
            socket.to_le_bytes().to_vec(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_start_cancel_and_shutdown_lifecycle() {
        let sink = Arc::new(EventSink::for_test());
        let host = BoundarySysopHost::new(&sink);

        // 1. Dynamic env_start emits EVENT_SYSOP(Env, ENV_GET) and tracks active op.
        assert!(host.env_start(42, "API_KEY"));
        let mut buf = [0u8; 64];
        let hdr = sink
            .next(&mut buf)
            .unwrap()
            .expect("expected ENV_GET event");
        assert_eq!(hdr.kind, EVENT_SYSOP);
        assert_eq!(hdr.host_fn, pack_sysop_tag(SysopKind::Env, verb::ENV_GET));
        assert_eq!(hdr.reply, 42);
        assert_eq!(&buf[..hdr.len as usize], b"API_KEY");
        assert!(host.active_env_ops.lock().unwrap().contains(&42));

        // 2. Completing removes the op from active_env_ops.
        host.complete(42, SYSOP_STATUS_DATA, b"secret-123");
        assert!(!host.active_env_ops.lock().unwrap().contains(&42));

        // 3. Cancelling a pending env op removes it immediately and emits ENV_CANCEL.
        assert!(host.env_start(43, "SLOW_KEY"));
        let _ = sink
            .next(&mut buf)
            .unwrap()
            .expect("expected ENV_GET event");
        assert!(host.active_env_ops.lock().unwrap().contains(&43));
        host.env_cancel(43);
        assert!(!host.active_env_ops.lock().unwrap().contains(&43));
        let cancel_hdr = sink
            .next(&mut buf)
            .unwrap()
            .expect("expected ENV_CANCEL event");
        assert_eq!(cancel_hdr.kind, EVENT_SYSOP);
        assert_eq!(
            cancel_hdr.host_fn,
            pack_sysop_tag(SysopKind::Env, verb::ENV_CANCEL)
        );
        assert_eq!(cancel_hdr.reply, 43);

        // 4. Shutdown drains any pending env ops and stops emitting new ones.
        assert!(host.env_start(44, "PENDING_KEY"));
        let _ = sink
            .next(&mut buf)
            .unwrap()
            .expect("expected ENV_GET event");
        assert!(host.active_env_ops.lock().unwrap().contains(&44));
        host.shutdown();
        assert!(host.active_env_ops.lock().unwrap().is_empty());

        assert!(host.env_start(45, "AFTER_SHUTDOWN"));
        assert!(sink.next(&mut buf).unwrap().is_none());
        assert!(host.active_env_ops.lock().unwrap().is_empty());
    }
}
