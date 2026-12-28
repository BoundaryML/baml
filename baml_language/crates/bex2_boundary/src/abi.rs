//! The `baml_lib_*` C functions. The C declarations are in `baml_lib.h` at
//! the crate root, written by hand; `tests/header.rs` fails when the two
//! disagree (functions, records, constants).
//!
//! Every function may be called from any host thread. None of them hands out
//! a pointer into BAML memory: results are copied into buffers the host passes.
//! A Rust panic never crosses the boundary; it becomes `BAML_LIB_ERR_INTERNAL`.

use std::{
    collections::HashMap,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicPtr, AtomicUsize, Ordering},
    },
};

use bex2_abi::{ExportTable, SysopPolicyTable, UnwindTable};

use crate::{
    engine::ProgramTables,
    library::{Config, EventHeader, Library, ReplyError, SyncOutcome},
    sysops::SYSOP_POLICY_SET,
};

pub const BAML_LIB_OK: i32 = 0;
pub const BAML_LIB_TOO_SMALL: i32 = 1;
pub const BAML_LIB_EMPTY: i32 = 2;
pub const BAML_LIB_ALREADY: i32 = 3;
pub const BAML_LIB_UNKNOWN_CALL: i32 = 4;
pub const BAML_LIB_UNKNOWN_HANDLE: i32 = 5;
pub const BAML_LIB_HOST_CALL: i32 = 6;
pub const BAML_LIB_UNKNOWN_REPLY: i32 = 7;
pub const BAML_LIB_WRONG_REPLY: i32 = 8;
pub const BAML_LIB_NOT_INSTANTIABLE: i32 = 9;
pub const BAML_LIB_ERR_NOT_INITIALIZED: i32 = -1;
pub const BAML_LIB_ERR_INVALID_ARGUMENT: i32 = -2;
pub const BAML_LIB_ERR_INIT_FAILED: i32 = -3;
pub const BAML_LIB_ERR_INTERNAL: i32 = -4;

pub use crate::library::{
    EVENT_FINISHED as BAML_LIB_EVENT_FINISHED, EVENT_HOST_CALL as BAML_LIB_EVENT_HOST_CALL,
};

/// `baml_lib_config`.
#[repr(C)]
pub struct BamlLibConfig {
    /// `sizeof(baml_lib_config)`, for future extension.
    pub size: u32,
    /// Worker threads; 0 = one per core (at most 64), or `BAML_WORKERS`.
    pub workers: u32,
    /// Cap on calls in flight; 0 = 16,384. Read only when `size` covers it.
    pub max_calls: u32,
    /// Bit flags for sysop configuration (bit 0 = `BAML_LIB_SYSOP_POLICY_SET`).
    pub sysop_flags: u32,
    /// 2-bit-per-capability sysop policy mask (`SysopPolicyTable::policy_mask`).
    pub sysop_policy_mask: u64,
    /// Optional UTF-8 JSON object `{"KEY": "VALUE"}` for fast Rust-side env overrides.
    pub env_overrides: *const u8,
    /// Byte length of `env_overrides` (0 = none).
    pub env_overrides_len: usize,
}

/// `baml_lib_result`.
#[repr(C)]
pub struct BamlLibResult {
    pub call: u64,
    pub status: u32,
    /// `BAML_LIB_EVENT_FINISHED` or `BAML_LIB_EVENT_HOST_CALL`.
    pub kind: u32,
    pub len: u64,
    /// For a host call: the id to answer with `baml_lib_reply_sync`.
    pub reply: u64,
    /// For a host call: the host function id the host passed.
    pub host_fn: u64,
}

impl BamlLibResult {
    const ZERO: Self = Self {
        call: 0,
        status: 0,
        kind: 0,
        len: 0,
        reply: 0,
        host_fn: 0,
    };
}

/// `baml_lib_event`.
#[repr(C)]
pub struct BamlLibEvent {
    pub call: u64,
    pub kind: u32,
    pub status: u32,
    pub len: u64,
    /// `BAML_LIB_EVENT_HOST_CALL`: the id to answer with `baml_lib_host_reply`.
    pub reply: u64,
    /// `BAML_LIB_EVENT_HOST_CALL` / `BAML_LIB_EVENT_HOST_FN_DROPPED`: the host function id.
    pub host_fn: u64,
}

#[allow(improper_ctypes)]
unsafe extern "C" {
    static baml_export_table: ExportTable;
    static baml_boundary_manifest: u8;
    static baml_boundary_manifest_len: usize;
    static baml_stack_maps: usize;
    static baml_unwind_table: UnwindTable;
    static baml_global_count: usize;
    fn baml_program_init(worker: *mut c_void);
}

/// The running library (`Arc::into_raw`), until `baml_lib_shutdown`.
static LIB: AtomicPtr<Library> = AtomicPtr::new(ptr::null_mut());
/// Threads between loading `LIB` and counting their reference (`lib_arc`).
static ENTERING: AtomicUsize = AtomicUsize::new(0);
/// Serializes `init` and `shutdown`.
static LIFECYCLE: Mutex<()> = Mutex::new(());

/// A counted reference to the library, taken by every C function, so it is
/// safe while `baml_lib_shutdown` runs on another thread: shutdown
/// unpublishes the library, then waits until no thread is between loading
/// the pointer and counting its reference; the memory goes with the last one.
fn lib_arc() -> Option<Arc<Library>> {
    ENTERING.fetch_add(1, Ordering::SeqCst);
    let p = LIB.load(Ordering::SeqCst);
    let out = (!p.is_null()).then(|| {
        // SAFETY: `p` came from `Arc::into_raw` and its count is still held:
        // shutdown releases it only after `ENTERING` drops back to zero.
        unsafe {
            Arc::increment_strong_count(p);
            Arc::from_raw(p)
        }
    });
    ENTERING.fetch_sub(1, Ordering::SeqCst);
    out
}

/// Bytes the host passed in. `None` for a null pointer with a non-zero length.
///
/// # Safety
/// A non-null `p` must point to `len` readable bytes for the call's duration.
unsafe fn input<'a>(p: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        Some(&[])
    } else if p.is_null() {
        None
    } else {
        // SAFETY: caller contract.
        Some(unsafe { std::slice::from_raw_parts(p, len) })
    }
}

/// A buffer the host passed for output. `None` for a null pointer with a non-zero capacity.
///
/// # Safety
/// A non-null `p` must point to `cap` writable bytes for the call's duration.
unsafe fn output<'a>(p: *mut u8, cap: usize) -> Option<&'a mut [u8]> {
    if cap == 0 {
        Some(&mut [])
    } else if p.is_null() {
        None
    } else {
        // SAFETY: caller contract.
        Some(unsafe { std::slice::from_raw_parts_mut(p, cap) })
    }
}

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Starts the library: creates the runtime, runs program init on the calling
/// thread, and starts the workers.
///
/// # Safety
/// `config` is null or a valid `baml_lib_config`; `err` is null or `err_cap`
/// writable bytes; `err_len` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_init(
    config: *const BamlLibConfig,
    err: *mut u8,
    err_cap: usize,
    err_len: *mut usize,
) -> i32 {
    if !err_len.is_null() {
        // SAFETY: caller contract.
        unsafe { *err_len = 0 };
    }
    guard(BAML_LIB_ERR_INTERNAL, || {
        let _lock = LIFECYCLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !LIB.load(Ordering::Acquire).is_null() {
            return BAML_LIB_ALREADY;
        }
        let mut cfg = Config::default();
        if !config.is_null() {
            // SAFETY: caller contract; legacy 12-byte callers may align the
            // struct to 4 bytes rather than 8, so every field is read via
            // `ptr::read_unaligned` and only when `size` covers it.
            unsafe {
                let base = config.cast::<u8>();
                let size = std::ptr::read_unaligned(base.cast::<u32>()) as usize;
                let workers_off = std::mem::offset_of!(BamlLibConfig, workers);
                if size >= workers_off + std::mem::size_of::<u32>() {
                    cfg.workers = std::ptr::read_unaligned(base.add(workers_off).cast::<u32>());
                }
                let max_calls_off = std::mem::offset_of!(BamlLibConfig, max_calls);
                if size >= max_calls_off + std::mem::size_of::<u32>() {
                    cfg.max_calls = std::ptr::read_unaligned(base.add(max_calls_off).cast::<u32>());
                }
                let flags_off = std::mem::offset_of!(BamlLibConfig, sysop_flags);
                let mask_off = std::mem::offset_of!(BamlLibConfig, sysop_policy_mask);
                if size >= mask_off + std::mem::size_of::<u64>() {
                    let sysop_flags = std::ptr::read_unaligned(base.add(flags_off).cast::<u32>());
                    if (sysop_flags & SYSOP_POLICY_SET) != 0 {
                        let mask = std::ptr::read_unaligned(base.add(mask_off).cast::<u64>());
                        cfg.sysop_policy = Some(SysopPolicyTable::from_policy_mask(mask));
                    }
                }
                let env_ptr_off = std::mem::offset_of!(BamlLibConfig, env_overrides);
                let env_len_off = std::mem::offset_of!(BamlLibConfig, env_overrides_len);
                if size >= env_len_off + std::mem::size_of::<usize>() {
                    let env_len = std::ptr::read_unaligned(base.add(env_len_off).cast::<usize>());
                    if env_len > 0 {
                        let env_ptr =
                            std::ptr::read_unaligned(base.add(env_ptr_off).cast::<*const u8>());
                        let Some(raw) = input(env_ptr, env_len) else {
                            return BAML_LIB_ERR_INVALID_ARGUMENT;
                        };
                        match serde_json::from_slice::<HashMap<String, String>>(raw) {
                            Ok(map) => {
                                cfg.env_overrides = Some(
                                    map.into_iter().map(|(k, v)| (k, v.into_bytes())).collect(),
                                );
                            }
                            Err(e) => {
                                let msg = format!("invalid env_overrides JSON: {e}");
                                write_message(&msg, err, err_cap, err_len);
                                return BAML_LIB_ERR_INIT_FAILED;
                            }
                        }
                    }
                }
            }
        }
        let tables = ProgramTables {
            stack_maps: &raw const baml_stack_maps,
            unwind_table: &raw const baml_unwind_table,
            init: baml_program_init,
            // SAFETY: defined by the program object linked into this library.
            global_count: unsafe { baml_global_count },
        };
        // SAFETY: the manifest symbols are emitted by `baml pack --shared`.
        let manifest = unsafe {
            std::slice::from_raw_parts(
                &raw const baml_boundary_manifest,
                baml_boundary_manifest_len,
            )
        };
        // SAFETY: defined by the program object linked into this library.
        let table: &'static ExportTable = unsafe { &baml_export_table };
        match Library::start(tables, table, manifest, cfg) {
            Ok(lib) => {
                LIB.store(Arc::into_raw(lib).cast_mut(), Ordering::SeqCst);
                BAML_LIB_OK
            }
            Err(msg) => {
                // SAFETY: caller contract for `err` / `err_len`.
                unsafe { write_message(&msg, err, err_cap, err_len) };
                BAML_LIB_ERR_INIT_FAILED
            }
        }
    })
}

/// # Safety
/// See [`baml_lib_init`].
unsafe fn write_message(msg: &str, out: *mut u8, cap: usize, len: *mut usize) {
    let bytes = msg.as_bytes();
    if !len.is_null() {
        // SAFETY: caller contract.
        unsafe { *len = bytes.len() };
    }
    // SAFETY: caller contract.
    if let Some(buf) = unsafe { output(out, cap) } {
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
    }
}

/// Stops the workers and frees the runtime. Any other `baml_lib_*` function
/// may run on another thread meanwhile (as the header says): each holds a
/// counted reference (`lib_arc`), and the ones that use the scheduler
/// (calls, `cancel`, the reply functions) are counted in `Library::active`,
/// which `stop` waits for before it frees the scheduler. Threads inside
/// `baml_lib_call_sync` or `baml_lib_reply_sync`: shutdown waits until each
/// one is waiting or done (a call that computes without waiting finishes
/// first), and a waiting one returns `Cancelled`.
#[unsafe(no_mangle)]
pub extern "C" fn baml_lib_shutdown() {
    guard((), || {
        let _lock = LIFECYCLE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let p = LIB.swap(ptr::null_mut(), Ordering::SeqCst);
        if p.is_null() {
            return;
        }
        // Threads that loaded `p` before the swap finish counting their reference.
        while ENTERING.load(Ordering::SeqCst) != 0 {
            std::thread::yield_now();
        }
        // SAFETY: `p` came from `Arc::into_raw` in `baml_lib_init` and its count is
        // released once, here. Threads still finishing a call hold their own count.
        let lib = unsafe { Arc::from_raw(p) };
        lib.stop();
    });
}

/// Copies `doc` into `out` when `out` is non-null and it fits; returns its length.
///
/// # Safety
/// `out` is null or `cap` writable bytes.
unsafe fn copy_doc(doc: &[u8], out: *mut u8, cap: usize) -> usize {
    // SAFETY: caller contract.
    if let Some(buf) = unsafe { output(out, cap) }
        && !out.is_null()
        && doc.len() <= buf.len()
    {
        buf[..doc.len()].copy_from_slice(doc);
    }
    doc.len()
}

/// Copies the `describe` JSON into `out` when it fits; returns its length
/// (0 when the library is not initialized).
///
/// # Safety
/// `out` is null or `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_describe(out: *mut u8, cap: usize) -> usize {
    guard(0, || {
        let Some(lib) = lib_arc() else { return 0 };
        // SAFETY: caller contract.
        unsafe { copy_doc(lib.describe(), out, cap) }
    })
}

/// Copies counters (calls in flight, sync calls run inline or handed to a
/// worker, refusals, ...) as JSON into `out` when it fits; returns its length.
///
/// # Safety
/// `out` is null or `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_stats(out: *mut u8, cap: usize) -> usize {
    guard(0, || {
        let Some(lib) = lib_arc() else { return 0 };
        // SAFETY: caller contract.
        unsafe { copy_doc(&lib.stats(), out, cap) }
    })
}

/// Starts an async call; its result arrives as an event. Returns the call id,
/// or 0 when the library is not initialized or `args` is invalid.
///
/// # Safety
/// `args` is null (with `args_len == 0`) or `args_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_call(
    target_kind: u32,
    target: u64,
    args: *const u8,
    args_len: usize,
    timeout_ms: u64,
) -> u64 {
    guard(0, || {
        let Some(lib) = lib_arc() else { return 0 };
        // SAFETY: caller contract.
        let Some(bytes) = (unsafe { input(args, args_len) }) else {
            return 0;
        };
        lib.call(target_kind, target, bytes, timeout_ms)
    })
}

/// Runs a call on the calling thread until it finishes or first waits, then
/// waits for it. Fills `result`; copies the bytes into `out` when they fit
/// (`BAML_LIB_OK`), else keeps them for `baml_lib_take` (`BAML_LIB_TOO_SMALL`).
///
/// # Safety
/// `args` / `out` as in [`baml_lib_call`] / [`baml_lib_describe`]; `result` is writable.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_lib_call_sync(
    target_kind: u32,
    target: u64,
    args: *const u8,
    args_len: usize,
    timeout_ms: u64,
    out: *mut u8,
    out_cap: usize,
    result: *mut BamlLibResult,
) -> i32 {
    if !result.is_null() {
        // Defined contents on every error return.
        // SAFETY: caller contract.
        unsafe { *result = BamlLibResult::ZERO };
    }
    guard(BAML_LIB_ERR_INTERNAL, || {
        // Counted: shutdown may run while this thread computes or waits.
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        if result.is_null() {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        }
        // SAFETY: caller contract.
        let (Some(bytes), Some(buf)) = (unsafe { input(args, args_len) }, unsafe {
            output(out, out_cap)
        }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        let outcome = lib.call_sync(target_kind, target, bytes, timeout_ms);
        // SAFETY: caller contract.
        unsafe { report_sync(&lib, outcome, buf, result) }
    })
}

/// Fills `*result` and `out` for a `call_sync` / `reply_sync` outcome.
///
/// # Safety
/// `result` is writable.
unsafe fn report_sync(
    lib: &Library,
    outcome: SyncOutcome,
    buf: &mut [u8],
    result: *mut BamlLibResult,
) -> i32 {
    let (res, data, holds, keep_id, ok) = match outcome {
        SyncOutcome::Finished {
            call,
            status,
            bytes,
            holds,
        } => (
            BamlLibResult {
                call,
                status: status as u32,
                kind: BAML_LIB_EVENT_FINISHED,
                len: bytes.len() as u64,
                reply: 0,
                host_fn: 0,
            },
            bytes,
            holds,
            call,
            BAML_LIB_OK,
        ),
        SyncOutcome::HostCall(msg) => (
            BamlLibResult {
                call: msg.call,
                status: 0,
                kind: BAML_LIB_EVENT_HOST_CALL,
                len: msg.bytes.len() as u64,
                reply: msg.reply,
                host_fn: msg.host_fn,
            },
            msg.bytes,
            Vec::new(),
            msg.reply,
            BAML_LIB_HOST_CALL,
        ),
    };
    // SAFETY: caller contract.
    unsafe { *result = res };
    if data.len() <= buf.len() {
        buf[..data.len()].copy_from_slice(&data);
        // The host has the bytes: the host values they name may now be dropped.
        drop(holds);
        ok
    } else {
        lib.keep(keep_id, data, holds);
        BAML_LIB_TOO_SMALL
    }
}

/// Answers a host call (a `BAML_LIB_EVENT_HOST_CALL` event) from any thread:
/// `status` 0 = the host function returned, 1 = it threw; `bytes` is one
/// self-describing value (the result, or the error to throw in BAML).
/// `BAML_LIB_UNKNOWN_REPLY` when the id is unknown or already answered (for
/// example, the call was cancelled meanwhile); the answer is then dropped.
///
/// # Safety
/// `bytes` is null (with `len == 0`) or `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_host_reply(
    reply: u64,
    status: u32,
    bytes: *const u8,
    len: usize,
) -> i32 {
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        // SAFETY: caller contract.
        let Some(data) = (unsafe { input(bytes, len) }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        match lib.host_reply(reply, status, data) {
            Ok(()) => BAML_LIB_OK,
            Err(e) => reply_error(e),
        }
    })
}

/// Answers a host call that `baml_lib_call_sync` returned (`BAML_LIB_HOST_CALL`),
/// then keeps waiting for that call: returns like `baml_lib_call_sync`.
/// `BAML_LIB_UNKNOWN_REPLY` when the id is unknown or its call no longer waits.
///
/// # Safety
/// As [`baml_lib_host_reply`] and [`baml_lib_call_sync`].
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn baml_lib_reply_sync(
    reply: u64,
    status: u32,
    bytes: *const u8,
    len: usize,
    out: *mut u8,
    out_cap: usize,
    result: *mut BamlLibResult,
) -> i32 {
    if !result.is_null() {
        // SAFETY: caller contract.
        unsafe { *result = BamlLibResult::ZERO };
    }
    guard(BAML_LIB_ERR_INTERNAL, || {
        // Counted, as in `call_sync`: this thread keeps waiting for that call.
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        if result.is_null() {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        }
        // SAFETY: caller contract.
        let (Some(data), Some(buf)) = (unsafe { input(bytes, len) }, unsafe {
            output(out, out_cap)
        }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        match lib.reply_sync(reply, status, data) {
            // SAFETY: caller contract.
            Ok(outcome) => unsafe { report_sync(&lib, outcome, buf, result) },
            Err(e) => reply_error(e),
        }
    })
}

fn reply_error(e: ReplyError) -> i32 {
    match e {
        ReplyError::Unknown => BAML_LIB_UNKNOWN_REPLY,
        ReplyError::Wrong => BAML_LIB_WRONG_REPLY,
    }
}

/// Copies a result kept by `baml_lib_call_sync` into `out` and forgets it.
/// `BAML_LIB_TOO_SMALL` keeps it and sets `*len` to the needed length.
///
/// # Safety
/// `out` is null or `cap` writable bytes; `len` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_take(
    call: u64,
    out: *mut u8,
    cap: usize,
    len: *mut usize,
) -> i32 {
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        // SAFETY: caller contract.
        let Some(buf) = (unsafe { output(out, cap) }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        let (code, n) = match lib.take(call, buf) {
            None => (BAML_LIB_UNKNOWN_CALL, 0),
            Some(Ok(n)) => (BAML_LIB_OK, n),
            Some(Err(n)) => (BAML_LIB_TOO_SMALL, n),
        };
        if !len.is_null() {
            // SAFETY: caller contract.
            unsafe { *len = n };
        }
        code
    })
}

/// Requests cancellation of an async call. The call ends with `Cancelled`
/// where it next waits. `BAML_LIB_UNKNOWN_CALL` when it already finished.
#[unsafe(no_mangle)]
pub extern "C" fn baml_lib_cancel(call: u64) -> i32 {
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        if lib.cancel(call) {
            BAML_LIB_OK
        } else {
            BAML_LIB_UNKNOWN_CALL
        }
    })
}

/// A file descriptor that is readable exactly while an event is queued.
/// Never read it yourself; `baml_lib_next_event` drains it. -1 when not initialized.
#[unsafe(no_mangle)]
pub extern "C" fn baml_lib_wake_fd() -> i32 {
    guard(-1, || lib_arc().map_or(-1, |lib| lib.wake_fd()))
}

/// Pops the next event into `ev` and copies its bytes into `out`.
/// `BAML_LIB_EMPTY`: no event. `BAML_LIB_TOO_SMALL`: `ev` is filled (with the
/// needed `len`) and the event stays queued.
///
/// # Safety
/// `ev` is writable; `out` is null or `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_next_event(
    ev: *mut BamlLibEvent,
    out: *mut u8,
    cap: usize,
) -> i32 {
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        if ev.is_null() {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        }
        // SAFETY: caller contract.
        let Some(buf) = (unsafe { output(out, cap) }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        let fill = |h: EventHeader| {
            // SAFETY: caller contract.
            unsafe {
                *ev = BamlLibEvent {
                    call: h.call,
                    kind: h.kind,
                    status: h.status,
                    len: h.len,
                    reply: h.reply,
                    host_fn: h.host_fn,
                };
            }
        };
        match lib.events.next(buf) {
            Ok(None) => BAML_LIB_EMPTY,
            Ok(Some(h)) => {
                fill(h);
                BAML_LIB_OK
            }
            Err(h) => {
                fill(h);
                BAML_LIB_TOO_SMALL
            }
        }
    })
}

/// Forgets a handle the library gave the host. The object it named may then
/// be collected. `BAML_LIB_UNKNOWN_HANDLE` for an unknown or released handle.
#[unsafe(no_mangle)]
pub extern "C" fn baml_lib_release(handle: u64) -> i32 {
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        if lib.handles.release(handle) {
            BAML_LIB_OK
        } else {
            BAML_LIB_UNKNOWN_HANDLE
        }
    })
}

/// Completes or streams a chunk for a host-delegated sysop (`BAML_LIB_EVENT_SYSOP`).
///
/// # Safety
/// `data` is null (with `data_len == 0`) or `data_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_sysop_complete(
    op_id: u32,
    status: u32,
    data: *const u8,
    data_len: usize,
) -> i32 {
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        // SAFETY: caller contract.
        let Some(bytes) = (unsafe { input(data, data_len) }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        lib.sysop_bridge.complete(op_id, status, bytes);
        BAML_LIB_OK
    })
}

/// Copies the 32-byte interface digest into `out` when `out` is non-null and
/// `cap >= 32`; returns 32 (0 when not initialized). It changes whenever
/// anything a host relies on changes (ids, names, types, field order,
/// defaults, flags), and not for doc comments. Generated code compares it at load.
///
/// # Safety
/// `out` is null or `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_interface_digest(out: *mut u8, cap: usize) -> usize {
    guard(0, || {
        let Some(lib) = lib_arc() else { return 0 };
        // SAFETY: caller contract.
        unsafe { copy_doc(lib.digest(), out, cap) }
    })
}

/// Derives a function from generic function `func` with the type arguments
/// in `type_args` (a JSON array of types in `describe`'s form). On
/// `BAML_LIB_OK`, `*derived` is the derived function's id (a call target
/// like any function id) and `out` holds its `describe` entry (JSON);
/// `BAML_LIB_TOO_SMALL`: `*derived` is set, `*out_len` is the entry's length,
/// nothing copied (ask again with a bigger buffer: the id is the same);
/// `BAML_LIB_NOT_INSTANTIABLE`: `*derived` is 0 and `out` holds a UTF-8
/// message (truncated to `out_cap`; `*out_len` is its full length).
///
/// # Safety
/// `type_args` is null (with `type_args_len == 0`) or that many readable
/// bytes; `derived` and `out_len` are writable; `out` is null (with
/// `out_cap == 0`) or `out_cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_lib_instantiate(
    func: u64,
    type_args: *const u8,
    type_args_len: usize,
    derived: *mut u64,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if !derived.is_null() {
        // SAFETY: caller contract.
        unsafe { *derived = 0 };
    }
    if !out_len.is_null() {
        // SAFETY: caller contract.
        unsafe { *out_len = 0 };
    }
    guard(BAML_LIB_ERR_INTERNAL, || {
        let Some(lib) = lib_arc() else {
            return BAML_LIB_ERR_NOT_INITIALIZED;
        };
        if derived.is_null() || out_len.is_null() {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        }
        // SAFETY: caller contract.
        let (Some(json), Some(buf)) = (unsafe { input(type_args, type_args_len) }, unsafe {
            output(out, out_cap)
        }) else {
            return BAML_LIB_ERR_INVALID_ARGUMENT;
        };
        match lib.instantiate(func, json) {
            Ok((id, entry)) => {
                // SAFETY: caller contract.
                unsafe {
                    *derived = id;
                    *out_len = entry.len();
                }
                if entry.len() <= buf.len() {
                    buf[..entry.len()].copy_from_slice(&entry);
                    BAML_LIB_OK
                } else {
                    BAML_LIB_TOO_SMALL
                }
            }
            Err(msg) => {
                // SAFETY: caller contract.
                unsafe { write_message(&msg, out, out_cap, out_len) };
                BAML_LIB_NOT_INSTANTIABLE
            }
        }
    })
}
