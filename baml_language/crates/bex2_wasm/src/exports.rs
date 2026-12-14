//! Host entry points of the runtime module (`baml_wasm_*` exports).
//!
//! The host calls these from one JavaScript thread and never re-enters the
//! module from an import, so the state lives in a thread-local `RefCell`.

#![allow(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    reason = "wasm32 only: addresses, lengths, and table words are 32-bit"
)]

use std::{cell::RefCell, collections::HashMap, fmt::Write as _};

use baml_native_rt::host;
use bex2_abi::{
    ExportTable, ExportedFunc, PACK_MODE_LIBRARY, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS,
    PackDispatch, PackTarget, StaticRuntimeTables, TrampolineFn,
};
use bex2_runtime::embed::{
    self, CallId, CallOutcome, EmbedConfig, EmbedError, Embedding, Failure, FailureKind,
    ProgramDesc, StaticMetadataDesc,
};
use bex2_scheduler::{DriverStatus, StacklessConfig};
use serde_json::json;
// The standard-library crates are reached only through their exported
// `__baml_rust_*` symbols, so nothing else names them. Naming each crate here
// makes rustc link it into the cdylib, which keeps those exports.
#[cfg(feature = "archive")]
use std_archive as _;
use std_core as _;
#[cfg(feature = "crypto")]
use std_crypto as _;
#[cfg(feature = "data-formats")]
use std_csv as _;
use std_env as _;
use std_fs as _;
use std_glob as _;
#[cfg(feature = "http")]
use std_http as _;
use std_io as _;
use std_json as _;
use std_net as _;
use std_process as _;
use std_random as _;
#[cfg(feature = "regex")]
use std_regex as _;
use std_sap as _;
use std_sys as _;
use std_time as _;
#[cfg(feature = "data-formats")]
use std_toml as _;
use std_url as _;
#[cfg(feature = "ws")]
use std_ws as _;
#[cfg(feature = "data-formats")]
use std_yaml as _;

use crate::{descriptor as d, status};

/// A call handle: a running call, or a call that failed before it started.
enum Handle {
    Running(CallId),
    Finished(CallOutcome),
}

#[derive(Default)]
struct State {
    initialized: bool,
    embedding: Option<Embedding>,
    handles: HashMap<u32, Handle>,
    next_handle: u32,
    last_error: Option<String>,
    /// The registered program's `PackDispatch` and `ExportTable` (0 if none).
    pack_dispatch: usize,
    export_table: usize,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn fail(state: &mut State, code: i32, message: impl Into<String>) -> i32 {
    state.last_error = Some(message.into());
    code
}

/// Reads a host-provided byte range.
unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: the host passes a range inside linear memory.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// Copies `data` into a new host buffer and writes its pointer and length as
/// two `u32` values at `out`.
unsafe fn write_result(out: *mut u32, data: &[u8]) -> i32 {
    let Some((ptr, len)) = host::host_buffer_from(data) else {
        return status::NO_MEMORY;
    };
    // SAFETY: the host passes 8 writable bytes at `out`.
    unsafe {
        out.write_unaligned(ptr as u32);
        out.add(1).write_unaligned(len as u32);
    }
    status::OK
}

// ── Clock and output ─────────────────────────────────────────────────────────

fn host_clock() -> u64 {
    u64::try_from(host::now_ns()).unwrap_or(0)
}

unsafe extern "C" fn host_output(stream: u32, ptr: *const u8, len: usize) {
    // SAFETY: the runtime passes a valid byte range.
    host::write(stream, unsafe { bytes(ptr, len) });
}

// ── Initialization ───────────────────────────────────────────────────────────

/// Configuration accepted by `baml_wasm_init`, as a JSON object. Every field
/// is optional.
#[derive(Default)]
struct Config {
    max_heap_bytes: Option<usize>,
    initial_heap_size: Option<usize>,
    task_stack_size: Option<usize>,
    time_slice_ns: Option<u64>,
    fuel: Option<i32>,
    gc_stress: bool,
    args: Vec<String>,
}

fn parse_config(text: &[u8]) -> Result<Config, String> {
    if text.iter().all(u8::is_ascii_whitespace) {
        return Ok(Config::default());
    }
    let value: serde_json::Value =
        serde_json::from_slice(text).map_err(|e| format!("invalid configuration JSON: {e}"))?;
    let serde_json::Value::Object(map) = value else {
        return Err("configuration must be a JSON object".into());
    };
    let mut cfg = Config::default();
    for (key, v) in &map {
        let uint = || {
            v.as_u64()
                .ok_or_else(|| format!("`{key}` must be a non-negative integer"))
        };
        let size = || uint().and_then(|n| usize::try_from(n).map_err(|e| format!("`{key}`: {e}")));
        match key.as_str() {
            "max_heap_bytes" => cfg.max_heap_bytes = Some(size()?),
            "initial_heap_size" => cfg.initial_heap_size = Some(size()?),
            "task_stack_size" => cfg.task_stack_size = Some(size()?),
            "time_slice_ns" => cfg.time_slice_ns = Some(uint()?),
            "fuel" => {
                cfg.fuel = Some(
                    i32::try_from(uint()?)
                        .map_err(|e| format!("`fuel`: {e}"))?
                        .max(1),
                );
            }
            "gc_stress" => {
                cfg.gc_stress = v
                    .as_bool()
                    .ok_or_else(|| "`gc_stress` must be a boolean".to_string())?;
            }
            "args" => {
                let items = v
                    .as_array()
                    .ok_or_else(|| "`args` must be an array of strings".to_string())?;
                cfg.args = items
                    .iter()
                    .map(|a| {
                        a.as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| "`args` must be an array of strings".to_string())
                    })
                    .collect::<Result<_, _>>()?;
            }
            other => return Err(format!("unknown configuration key `{other}`")),
        }
    }
    Ok(cfg)
}

/// `baml_wasm_init(config_ptr, config_len) -> i32`: applies the
/// configuration (a JSON object, or empty for defaults) and registers the
/// host clock and output writer. Call once, before
/// `baml_wasm_register_program`.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_init(config_ptr: *const u8, config_len: usize) -> i32 {
    // SAFETY: the host passes a range inside linear memory.
    let text = unsafe { bytes(config_ptr, config_len) };
    with_state(|state| {
        if state.initialized {
            return fail(state, status::BUSY, "baml_wasm_init was already called");
        }
        let cfg = match parse_config(text) {
            Ok(c) => c,
            Err(e) => return fail(state, status::INVALID, e),
        };
        if let Some(bytes) = cfg.max_heap_bytes {
            bex2_heap::set_max_heap_bytes(bytes);
        }
        let mut stackless = StacklessConfig::default();
        if let Some(n) = cfg.task_stack_size {
            stackless.task_stack_size = n;
        }
        if let Some(n) = cfg.time_slice_ns {
            stackless.time_slice_ns = n;
        }
        if let Some(n) = cfg.fuel {
            stackless.fuel = n;
        }
        embed::init(&EmbedConfig {
            initial_heap_size: cfg.initial_heap_size.unwrap_or(0),
            stackless,
            clock: Some(host_clock),
            output: Some(host_output),
            gc_stress: cfg.gc_stress,
        });
        embed::set_argv(cfg.args);
        std::panic::set_hook(Box::new(panic_hook));
        state.initialized = true;
        status::OK
    })
}

// ── Program registration ─────────────────────────────────────────────────────

/// Builds the embedding's program description from a descriptor.
///
/// # Safety
/// `desc` must point at a descriptor whose addresses lie in linear memory and
/// stay valid for the life of the instance.
unsafe fn program_desc(desc: *const u32) -> Result<ProgramDesc, String> {
    if desc.is_null() {
        return Ok(ProgramDesc::default());
    }
    // SAFETY: the caller guarantees `d::WORDS` readable words.
    let w = unsafe { std::slice::from_raw_parts(desc, d::WORDS) };
    // Version 2 appends words (flags, link keys, host image) that
    // `runtime_compile::enable_for_host` reads; the first `d::WORDS` words
    // are the same in both versions.
    if bex2_abi::ProgramDescriptor::words_for(w[d::W_VERSION]).is_none() {
        return Err(format!(
            "unsupported program descriptor version {} (expected {} or {})",
            w[d::W_VERSION],
            d::VERSION,
            bex2_abi::PROGRAM_DESCRIPTOR_VERSION_2
        ));
    }
    let addr = |i: usize| w[i] as usize;
    let static_metadata = if w[d::W_META_LEN] != 0 && w[d::W_TABLES] != 0 {
        // The descriptor's function-pointer array has 8-byte slots (table
        // index in the low four bytes); the metadata loader takes pointers.
        let count = w[d::W_FN_PTR_COUNT] as usize;
        let slots = addr(d::W_FN_PTRS) as *const u64;
        let fn_ptrs: Vec<*const u8> = (0..count)
            // SAFETY: the descriptor lists `count` slots at `slots`.
            .map(|i| unsafe { slots.add(i).read_unaligned() } as u32 as usize as *const u8)
            .collect();
        Some(StaticMetadataDesc {
            meta_ptr: addr(d::W_META_PTR) as *const u8,
            meta_len: w[d::W_META_LEN] as usize,
            fn_ptrs: Vec::leak(fn_ptrs),
            tables: addr(d::W_TABLES) as *const StaticRuntimeTables,
        })
    } else {
        None
    };
    let init_trampoline = if w[d::W_INIT] == 0 {
        None
    } else {
        // SAFETY: on wasm a function pointer is its table index, and the
        // descriptor names a `TrampolineFn`.
        Some(unsafe { std::mem::transmute::<usize, TrampolineFn>(addr(d::W_INIT)) })
    };
    Ok(ProgramDesc {
        export_table: addr(d::W_EXPORT_TABLE) as *const ExportTable,
        static_metadata,
        init_fn: None,
        init_trampoline,
        global_count: w[d::W_GLOBAL_COUNT] as usize,
        site_table: addr(d::W_SITE_TABLE) as *const u32,
        site_base: w[d::W_SITE_BASE],
    })
}

/// `baml_wasm_register_program(descriptor) -> i32`: creates the heap, the
/// worker, and the scheduler for the program described at `descriptor` (the
/// value of the program module's `BAML_PROGRAM` global), materializes its
/// static metadata, and starts program initialization. `descriptor = 0`
/// registers an empty program (no exports), which creates the runtime only.
/// One program can be registered per instance.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_register_program(descriptor: *const u32) -> i32 {
    with_state(|state| {
        if !state.initialized {
            return fail(state, status::BUSY, "call baml_wasm_init first");
        }
        if state.embedding.is_some() {
            return fail(state, status::BUSY, "a program is already registered");
        }
        // SAFETY: the host passes the module's descriptor.
        let desc = match unsafe { program_desc(descriptor) } {
            Ok(d) => d,
            Err(e) => return fail(state, status::INVALID, e),
        };
        // SAFETY: the descriptor describes a loaded module that lives as long
        // as the instance.
        match unsafe { Embedding::register_program(&desc) } {
            Ok(emb) => {
                if let Some(meta) = desc.static_metadata {
                    // SAFETY: registration materialized this metadata into
                    // `meta.tables`.
                    unsafe {
                        crate::class_slots::fill_from_metadata(
                            bytes(meta.meta_ptr, meta.meta_len),
                            meta.tables,
                        );
                    }
                }
                let mut emb = emb;
                if !descriptor.is_null() {
                    // Runtime compilation (`reflect.Package.compile`): record
                    // the host program's id extents, link keys, and image,
                    // and route instantiation completions to `_finish`.
                    // SAFETY: `program_desc` checked the descriptor, which
                    // describes the program just registered on this worker.
                    if let Err(e) = unsafe {
                        bex2_runtime::runtime_compile::enable_for_host(
                            emb.worker(),
                            descriptor as usize,
                        )
                    } {
                        return fail(state, status::INVALID, e.to_string());
                    }
                    host::set_foreign_completion_handler(
                        bex2_runtime::runtime_compile::complete_foreign,
                    );
                    #[cfg(feature = "compiler")]
                    if let Some(install) = compiler_install() {
                        install();
                    }
                }
                state.embedding = Some(emb);
                if !descriptor.is_null() {
                    // SAFETY: `program_desc` checked the descriptor.
                    let w = unsafe { std::slice::from_raw_parts(descriptor, d::WORDS) };
                    state.pack_dispatch = w[d::W_PACK_DISPATCH] as usize;
                    state.export_table = w[d::W_EXPORT_TABLE] as usize;
                }
                status::OK
            }
            Err(e) => fail(state, status::INVALID, e.to_string()),
        }
    })
}

// ── Calls ────────────────────────────────────────────────────────────────────

/// `baml_wasm_call(name_ptr, name_len, args_ptr, args_len, mode) -> handle`:
/// starts exported function `name` as a root task. With `mode = 0` the
/// arguments are a JSON object keyed by parameter name (or an array in
/// parameter order); with `mode = 1` they are a JSON array of command-line
/// strings, parsed like a packed executable's arguments. Returns a nonzero
/// handle for `baml_wasm_poll`, or 0 if the function does not exist or no
/// program is registered (see `baml_wasm_last_error`). Arguments that do not
/// match the parameters give a handle whose outcome is an `arguments`
/// failure.
///
/// With `mode = 2` the call is the program's packed entry point, chosen as a
/// packed executable chooses it: `args` is a JSON array of the command-line
/// arguments after the program name, `name` is the program name used in
/// messages, and the program's pack dispatch table selects the function (and,
/// for a program with subcommands, consumes the subcommand argument). A
/// missing or unknown subcommand gives an `arguments` failure carrying the
/// usage text (exit code 2); `--help` in place of a subcommand returns the
/// usage text as the display value.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_call(
    name_ptr: *const u8,
    name_len: usize,
    args_ptr: *const u8,
    args_len: usize,
    mode: u32,
) -> u32 {
    // SAFETY: the host passes ranges inside linear memory.
    let (name, args) = unsafe { (bytes(name_ptr, name_len), bytes(args_ptr, args_len)) };
    with_state(|state| {
        let (Ok(name), Ok(args)) = (std::str::from_utf8(name), std::str::from_utf8(args)) else {
            fail(
                state,
                status::INVALID,
                "function name and arguments must be UTF-8",
            );
            return 0;
        };
        let Some(emb) = state.embedding.as_mut() else {
            fail(state, status::BUSY, "no program is registered");
            return 0;
        };
        let started = match mode {
            0 => emb.start_call_json(name, args),
            1 | 2 => match serde_json::from_str::<Vec<String>>(args) {
                Ok(argv) if mode == 1 => emb.start_call_cli(name, &argv),
                // SAFETY: the addresses come from the registered descriptor.
                Ok(argv) => match unsafe {
                    resolve_packed(state.pack_dispatch, state.export_table, name, &argv)
                } {
                    Packed::Call { function, rest } => emb.start_call_cli(&function, &rest),
                    Packed::Done(outcome) => {
                        state.next_handle = state.next_handle.wrapping_add(1).max(1);
                        let h = state.next_handle;
                        state.handles.insert(h, Handle::Finished(outcome));
                        return h;
                    }
                },
                Err(e) => Err(EmbedError::BadArguments(format!(
                    "command-line arguments must be a JSON array of strings: {e}"
                ))),
            },
            other => {
                fail(state, status::INVALID, format!("unknown call mode {other}"));
                return 0;
            }
        };
        let handle = match started {
            Ok(id) => Handle::Running(id),
            Err(EmbedError::BadArguments(msg)) => Handle::Finished(CallOutcome::Failed(Failure {
                kind: FailureKind::Arguments,
                message: msg,
                context: None,
                exit_code: 2,
            })),
            Err(e) => {
                fail(state, status::INVALID, e.to_string());
                return 0;
            }
        };
        state.next_handle = state.next_handle.wrapping_add(1).max(1);
        let h = state.next_handle;
        state.handles.insert(h, handle);
        h
    })
}

/// What the packed entry point does with a command line.
enum Packed {
    /// Call `function` with the remaining arguments.
    Call { function: String, rest: Vec<String> },
    /// Finish at once (usage text or a usage error).
    Done(CallOutcome),
}

/// Reads `len` bytes at `ptr` as UTF-8 (empty when null or invalid).
unsafe fn raw_str<'a>(ptr: *const u8, len: u64) -> &'a str {
    // SAFETY: the tables hold valid ranges.
    std::str::from_utf8(unsafe { bytes(ptr, len as usize) }).unwrap_or("")
}

fn usage_error(message: String) -> Packed {
    Packed::Done(CallOutcome::Failed(Failure {
        kind: FailureKind::Arguments,
        message,
        context: None,
        exit_code: 2,
    }))
}

/// Chooses the packed entry point for `argv`, as `cli_entry::run_packed_cli`
/// does natively.
///
/// # Safety
/// `dispatch` and `table` are 0 or the addresses of the registered program's
/// tables.
unsafe fn resolve_packed(dispatch: usize, table: usize, prog: &str, argv: &[String]) -> Packed {
    if dispatch == 0 || table == 0 {
        return usage_error(format!(
            "`{prog}` was built as a library (no CLI entrypoint)"
        ));
    }
    // SAFETY: per the contract.
    let (dispatch, table) = unsafe {
        (
            &*(dispatch as *const PackDispatch),
            &*(table as *const ExportTable),
        )
    };
    let targets: &[PackTarget] = if dispatch.target_count == 0 {
        &[]
    } else {
        // SAFETY: the dispatch table lists `target_count` targets.
        unsafe {
            std::slice::from_raw_parts(dispatch.targets_ptr.get(), dispatch.target_count as usize)
        }
    };
    let funcs: &[ExportedFunc] = if table.func_count == 0 {
        &[]
    } else {
        // SAFETY: the export table lists `func_count` functions.
        unsafe { std::slice::from_raw_parts(table.funcs_ptr.get(), table.func_count as usize) }
    };
    // SAFETY: names in the export table are valid ranges.
    let func_name = |i: u64| {
        funcs
            .get(i as usize)
            .map(|f| unsafe { raw_str(f.name_ptr.get(), f.name_len) }.to_owned())
    };
    let usage = || {
        let mut u = format!("Usage: {prog} <subcommand> [OPTIONS]\n\nSubcommands:\n");
        for t in targets {
            // SAFETY: subcommand names are valid ranges.
            let sub = unsafe { raw_str(t.subcommand_ptr.get(), t.subcommand_len) };
            let doc = funcs
                .get(t.func_index as usize)
                // SAFETY: doc strings are valid ranges.
                .map_or("", |f| unsafe { raw_str(f.doc_ptr.get(), f.doc_len) });
            if doc.is_empty() {
                let _ = writeln!(u, "  {sub}");
            } else {
                let _ = writeln!(u, "  {sub:<20} {doc}");
            }
        }
        let _ = write!(
            u,
            "\nRun `{prog} <subcommand> --help` for parameter details."
        );
        u
    };
    match dispatch.mode {
        PACK_MODE_SINGLE => {
            let Some(t) = targets.first() else {
                return usage_error(format!("`{prog}` has no configured entry target"));
            };
            match func_name(t.func_index) {
                Some(function) => Packed::Call {
                    function,
                    rest: argv.to_vec(),
                },
                None => usage_error(format!("invalid entry function index {}", t.func_index)),
            }
        }
        PACK_MODE_SUBCOMMANDS => {
            let Some(sub) = argv.first() else {
                return Packed::Done(CallOutcome::Returned {
                    json: "null".into(),
                    display: Some(usage()),
                });
            };
            if sub == "--help" || sub == "-h" {
                return Packed::Done(CallOutcome::Returned {
                    json: "null".into(),
                    display: Some(usage()),
                });
            }
            let matched = targets.iter().find(|t| {
                // SAFETY: subcommand names are valid ranges.
                let name = unsafe { raw_str(t.subcommand_ptr.get(), t.subcommand_len) };
                name == sub
            });
            let Some(t) = matched else {
                return usage_error(format!("unknown subcommand `{sub}`\n{}", usage()));
            };
            match func_name(t.func_index) {
                Some(function) => Packed::Call {
                    function,
                    rest: argv[1..].to_vec(),
                },
                None => usage_error(format!("invalid function index {}", t.func_index)),
            }
        }
        PACK_MODE_LIBRARY => usage_error(format!(
            "`{prog}` was built as a library (no CLI entrypoint)"
        )),
        other => usage_error(format!("unsupported pack dispatch mode `{other}`")),
    }
}

fn outcome_json(outcome: &CallOutcome) -> serde_json::Value {
    match outcome {
        CallOutcome::Pending => json!({ "status": "pending" }),
        CallOutcome::Returned { json, display } => json!({
            "status": "returned",
            "json": json,
            "display": display,
        }),
        CallOutcome::Failed(f) => json!({
            "status": "failed",
            "kind": f.kind.as_str(),
            "message": f.message,
            "context": f.context,
            "exit_code": f.exit_code,
        }),
    }
}

/// `baml_wasm_poll(handle, out) -> i32`: returns 0 while the call runs. When
/// it has finished, writes a result buffer (pointer and length as two `u32`
/// values at `out`; free it with `baml_wasm_free`) holding the outcome as a
/// JSON object, forgets the handle, and returns 1. Returns -1 for an unknown
/// handle.
///
/// The outcome is `{"status": "returned", "json": <result as JSON text>,
/// "display": <what a packed executable prints, or null>}` or
/// `{"status": "failed", "kind": "uncaught" | "init" | "exit" | "arguments" |
/// "render", "message": <text>, "context": <text or null>, "exit_code": <n>}`.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_poll(handle: u32, out: *mut u32) -> i32 {
    with_state(|state| {
        let outcome = match state.handles.get(&handle) {
            None => return status::NOT_FOUND,
            Some(Handle::Finished(o)) => o.clone(),
            Some(Handle::Running(id)) => {
                let id = *id;
                let Some(emb) = state.embedding.as_mut() else {
                    return status::NOT_FOUND;
                };
                match emb.call_outcome(id) {
                    CallOutcome::Pending => return status::PENDING,
                    o => o,
                }
            }
        };
        let text = outcome_json(&outcome).to_string();
        // SAFETY: the host passes 8 writable bytes at `out`.
        let rc = unsafe { write_result(out, text.as_bytes()) };
        if rc == status::OK {
            state.handles.remove(&handle);
            status::DONE
        } else {
            // Keep the outcome so the host can poll again.
            state.handles.insert(handle, Handle::Finished(outcome));
            rc
        }
    })
}

// ── Driver ───────────────────────────────────────────────────────────────────

/// `baml_wasm_tick(budget_ns, deadline_out) -> i32`: runs ready tasks. Returns
/// 0 when nothing is ready, after writing the next timer deadline (monotonic
/// nanoseconds, the clock of the `now_ns` import) at `deadline_out`, or -1 if
/// no timer is armed. Returns 1 when `budget_ns` (negative for no budget) ran
/// out with tasks still ready; the host should call again after giving its
/// event loop a turn.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_tick(budget_ns: i64, deadline_out: *mut i64) -> i32 {
    let status_ = with_state(|state| {
        let Some(emb) = state.embedding.as_mut() else {
            return DriverStatus::Idle {
                next_deadline_ns: None,
            };
        };
        emb.run(u64::try_from(budget_ns).ok())
    });
    match status_ {
        DriverStatus::Yielded => status::YIELDED,
        DriverStatus::Idle { next_deadline_ns } => {
            if !deadline_out.is_null() {
                let d = next_deadline_ns.map_or(-1, |n| i64::try_from(n).unwrap_or(i64::MAX));
                // SAFETY: the host passes 8 writable bytes.
                unsafe { deadline_out.write_unaligned(d) };
            }
            status::OK
        }
    }
}

/// `baml_wasm_last_error(out) -> i32`: writes the message of the last failed
/// entry point as a result buffer at `out` (as for `baml_wasm_poll`) and
/// returns 0, or returns -1 if there is none.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_last_error(out: *mut u32) -> i32 {
    with_state(|state| match state.last_error.take() {
        None => status::NOT_FOUND,
        // SAFETY: the host passes 8 writable bytes at `out`.
        Some(msg) => unsafe { write_result(out, msg.as_bytes()) },
    })
}

// ── Rust panics ──────────────────────────────────────────────────────────────

/// The message of the Rust panic that aborted the module, for the host to
/// read after the trap (see `baml_wasm_panic_message`).
struct PanicMessage {
    len: std::cell::Cell<usize>,
    buf: std::cell::UnsafeCell<[u8; PANIC_MESSAGE_CAP]>,
}

const PANIC_MESSAGE_CAP: usize = 1024;

// SAFETY: the module runs on one thread.
unsafe impl Sync for PanicMessage {}

static PANIC_MESSAGE: PanicMessage = PanicMessage {
    len: std::cell::Cell::new(0),
    buf: std::cell::UnsafeCell::new([0; PANIC_MESSAGE_CAP]),
};

/// Formats into [`PANIC_MESSAGE`] without allocating (the panic may be an
/// allocation failure), truncating at its capacity.
struct PanicWriter;

impl std::fmt::Write for PanicWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let len = PANIC_MESSAGE.len.get();
        let n = s.len().min(PANIC_MESSAGE_CAP - len);
        // SAFETY: single-threaded; no reference to the buffer is live.
        unsafe {
            let buf = &mut *PANIC_MESSAGE.buf.get();
            buf[len..len + n].copy_from_slice(&s.as_bytes()[..n]);
        }
        PANIC_MESSAGE.len.set(len + n);
        Ok(())
    }
}

/// Records a Rust panic and writes it to standard error. On wasm a panic
/// aborts the module with a trap whose message is only `unreachable`; this
/// keeps the reason (for example an exhausted heap).
fn panic_hook(info: &std::panic::PanicHookInfo<'_>) {
    PANIC_MESSAGE.len.set(0);
    let _ = write!(PanicWriter, "runtime panic: {info}");
    let len = PANIC_MESSAGE.len.get();
    // SAFETY: single-threaded; the slice ends before the next write.
    let bytes = unsafe { &(&*PANIC_MESSAGE.buf.get())[..len] };
    host::write(2, bytes);
    host::write(2, b"\n");
}

/// `baml_wasm_panic_message(out) -> i32`: after a trap, writes the address
/// and length of the message of the Rust panic that caused it as two `u32`
/// values at `out` and returns 0, or returns -1 if no panic was recorded. The
/// buffer belongs to the module; the host does not free it.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_panic_message(out: *mut u32) -> i32 {
    let len = PANIC_MESSAGE.len.get();
    if len == 0 {
        return status::NOT_FOUND;
    }
    #[allow(clippy::cast_possible_truncation)]
    // SAFETY: the host passes 8 writable bytes at `out`.
    unsafe {
        out.write_unaligned(PANIC_MESSAGE.buf.get() as usize as u32);
        out.add(1).write_unaligned(len as u32);
    }
    status::OK
}

/// The global allocator: the system allocator, recording a failed
/// allocation in the panic message first. The standard library aborts on a
/// failed allocation without running the panic hook, so without this the
/// host would see only `unreachable`.
struct RecordingAlloc;

impl RecordingAlloc {
    fn record(layout: std::alloc::Layout, p: *mut u8) -> *mut u8 {
        if p.is_null() {
            PANIC_MESSAGE.len.set(0);
            let _ = write!(
                PanicWriter,
                "out of memory: allocation of {} bytes failed",
                layout.size()
            );
        }
        p
    }
}

// SAFETY: forwards to `System`, which upholds the `GlobalAlloc` contract.
unsafe impl std::alloc::GlobalAlloc for RecordingAlloc {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        Self::record(layout, unsafe { std::alloc::System.alloc(layout) })
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        Self::record(layout, unsafe { std::alloc::System.alloc_zeroed(layout) })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        let new_layout =
            std::alloc::Layout::from_size_align(new_size, layout.align()).unwrap_or(layout);
        Self::record(new_layout, p)
    }
}

#[global_allocator]
static GLOBAL: RecordingAlloc = RecordingAlloc;

/// The compiler's install function, held as a weak reference (the
/// `__BAML_WEAK_` name marker, see `baml_wasm::link::WEAK_MARKER`), as
/// `bex2_runtime::embed` holds the argument decoder. The compiler is most of
/// a compiler-flavoured runtime module, and only a program that calls
/// `reflect.Package.compile` needs it. When a module is linked, this
/// reference does not keep the compiler; the feature export
/// [`baml_feature_compiler`] does. If the linker removes the compiler, it
/// zeroes this static, and `Package._compile` then throws
/// `E_RUNTIME_COMPILER_UNAVAILABLE`.
#[cfg(feature = "compiler")]
static __BAML_WEAK_COMPILER_INSTALL: Option<fn()> =
    Some(baml_native_compile::emit::install_compiler_hooks);

#[cfg(feature = "compiler")]
fn compiler_install() -> Option<fn()> {
    // SAFETY: reads an initialized static. The volatile read keeps the
    // compiler from folding the load into a direct reference.
    unsafe { std::ptr::read_volatile(&raw const __BAML_WEAK_COMPILER_INSTALL) }
}

/// Feature export that keeps the compiler ([`compiler_install`]) in a linked
/// module. Present only in a runtime module built with `--features compiler`.
/// `baml pack --wasm` keeps it when the program reaches
/// `reflect.Package.compile`.
#[cfg(feature = "compiler")]
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_feature_compiler() -> usize {
    std::hint::black_box(baml_native_compile::emit::install_compiler_hooks as fn()) as usize
}
