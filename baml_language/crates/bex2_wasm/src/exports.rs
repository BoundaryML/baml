//! Host entry points of the wasm32 runtime (`baml_wasm_*` exports).
//!
//! Design highlights:
//! - Zero `build.rs` class-slot scraping and zero `class_slots.rs`: `wasm-ld`
//!   links `__baml_class_*` / `__baml_enum_*` directly from `program.o`.
//! - Zero `Vec::leak(fn_ptrs)` 8B->4B conversion: `program.o` emits 4-byte
//!   `FnPtr` entries in `__baml_static_fn_ptrs` directly.
//! - Exposes `baml_wasm_program_descriptor()` returning `&raw const BAML_PROGRAM`
//!   so the JS loader does not need separate program/runtime instantiation.
//! - `RecordingAlloc` tracks failed allocations separately from `PANIC_MESSAGE`
//!   so a handled `try_reserve` never poisons a later trap diagnostic.
//! - `baml_wasm_tick` releases the `STATE` borrow while running BAML tasks (never
//!   holding a `RefCell` borrow across host callbacks).
//! - Exports `baml_wasm_program_info` for JS `.d.ts` and dynamic introspection.

#![allow(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    reason = "wasm32 only: addresses, lengths, and table words are 32-bit"
)]

use std::{
    alloc::{GlobalAlloc, Layout},
    cell::{Cell, RefCell, UnsafeCell},
    collections::HashMap,
    fmt::Write as _,
};

use baml_native_rt::host;
use bex2_abi::{
    ExportTable, ExportedFunc, ExportedParam, PACK_MODE_LIBRARY, PACK_MODE_SINGLE,
    PACK_MODE_SUBCOMMANDS, PD_EXPORT_TABLE_ADDR, PD_FN_PTRS_ADDR, PD_FN_PTRS_COUNT,
    PD_GLOBAL_COUNT, PD_INIT_TRAMPOLINE, PD_PACK_DISPATCH_ADDR, PD_SITE_BASE, PD_SITE_TABLE_ADDR,
    PD_STATIC_META_ADDR, PD_STATIC_META_LEN, PD_STATIC_TABLES_ADDR, PD_VERSION,
    PROGRAM_DESCRIPTOR_VERSION, PROGRAM_DESCRIPTOR_VERSION_2, PROGRAM_DESCRIPTOR_WORDS,
    PackDispatch, PackTarget, ProgramDescriptor, StaticRuntimeTables, TrampolineFn,
};
use bex2_runtime::embed::{
    self, CallId, CallOutcome, EmbedConfig, EmbedError, Embedding, Failure, FailureKind, JsonVal,
    ProgramDesc, StaticMetadataDesc, parse_json, parse_json_bytes, write_escaped_str,
};
use bex2_scheduler::{DriverStatus, StacklessConfig};
use bex2_tokio_compat as _;

use crate::status;

// `BAML_PROGRAM` and `baml_wasm_register_hooks` are defined by `program.o`
// (emitted by `baml_wasm`). `baml_wasm_register_hooks` calls
// `baml_wasm_enable_full_embed_codec` and/or `baml_wasm_enable_runtime_compile`
// only when the program actually needs them, letting `wasm-ld --gc-sections`
// dead-strip both subsystems for ordinary programs.
unsafe extern "C" {
    static BAML_PROGRAM: u32;
    fn baml_wasm_register_hooks(descriptor: *const u32) -> i32;
}

/// Optional link-time hook called by `program.o`'s `baml_wasm_register_hooks`
/// only when the program defines custom JSON/Display hooks or enables dynamic
/// compilation. Not in `baml-lld`'s `--export` list, so `--gc-sections` strips
/// the entire resumable/normalization/reflect codec when unreferenced.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_enable_full_embed_codec() {
    embed::install_full_codec();
    bex2_runtime::ops::install_type_algebra_hooks();
}

/// Optional link-time hook enabling canonical `baml_type::normalize` hashing
/// and equivalence on first-class `TypeObject` values when the program uses
/// `baml.reflect`, `type` values, or runtime `is` checks.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_enable_type_algebra() {
    bex2_runtime::ops::install_type_algebra_hooks();
}

/// Returns the linear memory address of [`embed::BAML_WASM_WORKER`] so the JS
/// loader can synthesize the immutable `env.BAML_WASM_WORKER` `i32` global
/// imported by dynamically compiled packages (`reflect.Package.compile`).
/// Exported by `baml-lld` only for hosts that enable runtime compilation.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_worker_addr() -> u32 {
    embed::BAML_WASM_WORKER.as_ptr() as usize as u32
}

/// Trampoline matching `host::set_foreign_completion_handler` (`fn(u32, u32, &[u8])`)
/// for the unsafe `runtime_compile::complete_foreign` entry point.
fn complete_foreign_trampoline(op: u32, status: u32, data: &[u8]) {
    // SAFETY: invoked only by the JS loader's `baml_wasm_complete` after
    // `WebAssembly.instantiate` succeeds with the live module's `BAML_PROGRAM`
    // descriptor address (status 1) or with a UTF-8 error message (status 2).
    unsafe { bex2_runtime::runtime_compile::complete_foreign(op, status, data) };
}

/// Optional link-time hook called by `program.o`'s `baml_wasm_register_hooks`
/// only when the program uses `reflect.Package.compile`. Not exported, so
/// `--gc-sections` strips `runtime_compile`, `StaticLinkKeys`, and the sidecar
/// compiler bridge when unused.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_enable_runtime_compile(descriptor: *const u32) -> i32 {
    if descriptor.is_null() {
        return status::OK;
    }
    let res = EMBEDDING.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(emb) = borrow.as_mut() else {
            return Ok(());
        };
        unsafe { bex2_runtime::runtime_compile::enable_for_host(emb.worker(), descriptor as usize) }
    });
    match res {
        Ok(()) => {
            host::set_foreign_completion_handler(complete_foreign_trampoline);
            bex2_runtime::runtime_compile::set_compiler_hooks(
                bex2_runtime::runtime_compile::CompilerHooks {
                    compile: wasm_sidecar_compile,
                },
            );
            status::OK
        }
        Err(e) => with_state(|state| fail(state, status::INVALID, e.to_string())),
    }
}

#[link(wasm_import_module = "baml_host")]
unsafe extern "C" {
    /// Invokes the host's sidecar `compiler.wasm` (or JS compiler callback) with
    /// a JSON `SidecarCompileRequest` (`req_ptr[..req_len]`). Writes `(ptr, len)`
    /// allocated via `baml_wasm_alloc` into `out_pair` and returns `0` on success,
    /// `-1` when no compiler was supplied, or `-2` on host error.
    fn compile_package(req_ptr: *const u8, req_len: usize, out_pair: *mut u32) -> i32;
}

fn call_host_compiler(
    req_json: &str,
) -> Result<String, Vec<bex2_runtime::runtime_compile::CompileDiagnostic>> {
    use bex2_runtime::runtime_compile::CompileDiagnostic;
    let mut out_pair = [0u32; 2];
    // SAFETY: `req_json` is valid for reads; `out_pair` is valid for 2 `u32` writes.
    let rc = unsafe { compile_package(req_json.as_ptr(), req_json.len(), out_pair.as_mut_ptr()) };
    if rc == -1 {
        return Err(vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_UNAVAILABLE",
            "reflect.Package.compile is not available: pass `{ compiler }` to BamlRuntime.instantiate()",
        )]);
    }
    if rc != 0 || out_pair[0] == 0 {
        return Err(vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            format!("sidecar compiler invocation failed with status {rc}"),
        )]);
    }
    let ptr = out_pair[0] as usize as *mut u8;
    let len = out_pair[1] as usize;
    // SAFETY: host allocated `(ptr, len)` via `baml_wasm_alloc` and wrote valid UTF-8.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    unsafe { baml_wasm_free(ptr, len) };
    String::from_utf8(bytes).map_err(|e| {
        vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            format!("sidecar compiler returned invalid UTF-8: {e}"),
        )]
    })
}

fn json_obj_get<'a>(
    entries: &'a [(String, bex2_runtime::embed_json::JsonVal)],
    key: &str,
) -> Option<&'a bex2_runtime::embed_json::JsonVal> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn json_u32(val: Option<&bex2_runtime::embed_json::JsonVal>) -> Option<u32> {
    match val {
        Some(bex2_runtime::embed_json::JsonVal::Int(n)) => u32::try_from(*n).ok(),
        _ => None,
    }
}

fn json_str(val: Option<&bex2_runtime::embed_json::JsonVal>) -> Option<&str> {
    match val {
        Some(bex2_runtime::embed_json::JsonVal::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn decode_base64(input: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return Err("invalid base64 character"),
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            #[allow(clippy::cast_possible_truncation)]
            out.push((buf >> bits) as u8);
            buf &= (1u32 << bits) - 1;
        }
    }
    Ok(out)
}

fn normalize_sidecar_phase(raw: Option<&str>) -> Option<String> {
    match raw? {
        "Parse" | "parse" => Some("parse".to_owned()),
        "Hir" | "hir" => Some("hir".to_owned()),
        "Validation" | "validation" => Some("validation".to_owned()),
        "Type" | "type" => Some("type".to_owned()),
        _ => None,
    }
}

fn format_sidecar_request(
    package_name: &str,
    job: &bex2_runtime::runtime_compile::CompileJob<'_>,
    dry_run: bool,
    ids: Option<bex2_runtime::runtime_compile::IdPlacement>,
    placement: Option<bex2_runtime::runtime_compile::ModulePlacement>,
) -> String {
    use bex2_runtime::runtime_compile::PackageArg;
    let mut out = String::with_capacity(256 + job.host_image.len());
    out.push_str(r#"{"package_name":"#);
    write_escaped_str(&mut out, package_name);
    out.push_str(r#","files":["#);
    for (i, (path, content)) in job.files.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('[');
        write_escaped_str(&mut out, path);
        out.push(',');
        write_escaped_str(&mut out, content);
        out.push(']');
    }
    out.push(']');
    if !job.packages.is_empty() {
        out.push_str(r#","mounts":["#);
        for (i, (alias, arg)) in job.packages.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let id = match *arg {
                PackageArg::Host(id) | PackageArg::Dynamic(id) => id,
            };
            out.push('[');
            write_escaped_str(&mut out, alias);
            let _ = write!(out, ",{id}]");
        }
        out.push(']');
    }
    if !job.dynamic_packages.is_empty() {
        out.push_str(r#","dynamic_packages":["#);
        let mut first = true;
        for (_, surface) in &job.dynamic_packages {
            if let Ok(text) = std::str::from_utf8(surface) {
                let trimmed = text.trim();
                if trimmed.starts_with('{') && trimmed.ends_with('}') {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    out.push_str(trimmed);
                }
            }
        }
        out.push(']');
    }
    if let Ok(text) = std::str::from_utf8(job.host_image) {
        let trimmed = text.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            out.push_str(r#","host_image":"#);
            out.push_str(trimmed);
        }
    }
    out.push_str(r#","dry_run":"#);
    out.push_str(if dry_run { "true" } else { "false" });
    if let Some(ids) = ids {
        let _ = write!(
            out,
            r#","package_id":{},"type_def_base":{},"global_base":{}"#,
            ids.package, ids.type_def_base, ids.global_base
        );
    }
    if let Some(p) = placement {
        let _ = write!(
            out,
            r#","data_base":{},"table_base":{},"site_base":{},"type_index_base":{}"#,
            p.data_base, p.table_base, p.site_base, p.type_index_base
        );
    }
    out.push('}');
    out
}

struct ParsedSidecarResponse {
    wasm_b64: String,
    surface: String,
    type_def_count: u32,
    global_count: u32,
    data_len: u32,
    table_len: u32,
    site_count: u32,
    static_type_count: u32,
}

fn parse_sidecar_response(
    raw: &str,
) -> Result<ParsedSidecarResponse, Vec<bex2_runtime::runtime_compile::CompileDiagnostic>> {
    use bex2_runtime::runtime_compile::CompileDiagnostic;
    let parsed = parse_json(raw).map_err(|e| {
        vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            format!("invalid JSON from sidecar compiler: {e}"),
        )]
    })?;
    let bex2_runtime::embed_json::JsonVal::Object(entries) = parsed else {
        return Err(vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            "sidecar compiler response must be a JSON object",
        )]);
    };
    let ok = json_str(json_obj_get(&entries, "ok")) == Some("true");
    if !ok {
        let mut diags = Vec::new();
        if let Some(bex2_runtime::embed_json::JsonVal::Array(arr)) =
            json_obj_get(&entries, "diagnostics")
        {
            for item in arr {
                if let bex2_runtime::embed_json::JsonVal::Object(d) = item {
                    let span = match json_obj_get(d, "span") {
                        Some(bex2_runtime::embed_json::JsonVal::Object(sp)) => {
                            let file = json_str(json_obj_get(sp, "file")).map(str::to_owned);
                            let start = json_u32(json_obj_get(sp, "start")).unwrap_or(0) as usize;
                            let end = json_u32(json_obj_get(sp, "end")).unwrap_or(0) as usize;
                            Some(bex2_runtime::runtime_compile::CompileSpan { file, start, end })
                        }
                        _ => None,
                    };
                    diags.push(CompileDiagnostic {
                        code: json_str(json_obj_get(d, "code"))
                            .unwrap_or("E_COMPILE")
                            .to_owned(),
                        message: json_str(json_obj_get(d, "message"))
                            .unwrap_or("compilation failed")
                            .to_owned(),
                        severity: json_str(json_obj_get(d, "severity")).map(str::to_owned),
                        title: json_str(json_obj_get(d, "title")).map(str::to_owned),
                        phase: normalize_sidecar_phase(json_str(json_obj_get(d, "phase"))),
                        primary_label: json_str(json_obj_get(d, "primary_label"))
                            .map(str::to_owned),
                        span,
                    });
                }
            }
        }
        if diags.is_empty() {
            diags.push(CompileDiagnostic::error(
                "E_COMPILE",
                "sidecar compilation failed",
            ));
        }
        return Err(diags);
    }
    let wasm_b64 = json_str(json_obj_get(&entries, "wasm_b64"))
        .unwrap_or("")
        .to_owned();
    let surface = json_str(json_obj_get(&entries, "surface"))
        .unwrap_or("")
        .to_owned();
    let count = |key: &str| {
        json_u32(json_obj_get(&entries, key)).ok_or_else(|| {
            vec![CompileDiagnostic::error(
                "E_RUNTIME_COMPILER_HOST",
                format!("sidecar compiler response is missing `{key}`"),
            )]
        })
    };
    let type_def_count = count("type_def_count")?;
    let global_count = count("global_count")?;
    let data_len = count("data_len")?;
    let table_len = count("table_len")?;
    let site_count = count("site_count")?;
    let static_type_count = count("static_type_count")?;
    Ok(ParsedSidecarResponse {
        wasm_b64,
        surface,
        type_def_count,
        global_count,
        data_len,
        table_len,
        site_count,
        static_type_count,
    })
}

/// Validates that an emitted package surface matches `PackageSurfaceJson`
/// (required `id == expected_pkg_id`, required string `name`, and valid types
/// for optional fields) so forwarding it in subsequent compiles never breaks
/// sidecar deserialization.
fn validate_emitted_surface(raw: &str, expected_pkg_id: u32) -> bool {
    use std::collections::BTreeSet;

    use bex2_runtime::embed_json::JsonVal;

    let Ok(JsonVal::Object(entries)) = parse_json(raw) else {
        return false;
    };
    // Sidecar deserialization uses `serde_json` on `PackageSurfaceJson`, which
    // rejects duplicate struct keys; reject them here too so a malformed surface
    // can never poison subsequent compiles.
    let mut seen_keys = BTreeSet::new();
    for (k, _) in &entries {
        if !seen_keys.insert(k.as_str()) {
            return false;
        }
    }
    if json_u32(json_obj_get(&entries, "id")) != Some(expected_pkg_id) {
        return false;
    }
    if !matches!(json_obj_get(&entries, "name"), Some(JsonVal::String(_))) {
        return false;
    }
    if let Some(v) = json_obj_get(&entries, "is_lang")
        && !matches!(v, JsonVal::Bool(_))
    {
        return false;
    }
    if let Some(v) = json_obj_get(&entries, "exclude_tests")
        && !matches!(v, JsonVal::Bool(_))
    {
        return false;
    }
    if let Some(v) = json_obj_get(&entries, "files") {
        let JsonVal::Array(items) = v else {
            return false;
        };
        if !items.iter().all(|item| {
            matches!(
                item,
                JsonVal::Array(pair)
                    if pair.len() == 2
                        && matches!(pair[0], JsonVal::String(_))
                        && matches!(pair[1], JsonVal::String(_))
            )
        }) {
            return false;
        }
    }
    if let Some(v) = json_obj_get(&entries, "edges") {
        let JsonVal::Array(items) = v else {
            return false;
        };
        if !items.iter().all(|item| {
            matches!(
                item,
                JsonVal::Array(pair)
                    if pair.len() == 2
                        && matches!(pair[0], JsonVal::String(_))
                        && json_u32(Some(&pair[1])).is_some()
            )
        }) {
            return false;
        }
    }
    for map_field in ["type_defs", "globals"] {
        if let Some(v) = json_obj_get(&entries, map_field) {
            let JsonVal::Object(map) = v else {
                return false;
            };
            if !map.iter().all(|(_, mv)| json_u32(Some(mv)).is_some()) {
                return false;
            }
        }
    }
    true
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "signature required by CompilerHooks::compile function pointer"
)]
fn wasm_sidecar_compile(
    job: bex2_runtime::runtime_compile::CompileJob<'_>,
) -> Result<
    bex2_runtime::runtime_compile::CompiledModule,
    Vec<bex2_runtime::runtime_compile::CompileDiagnostic>,
> {
    use bex2_runtime::runtime_compile::{CompileDiagnostic, CompiledModule};
    let pkg_name = "dynamic_pkg";
    // Pass 1: dry-run to measure exact type/global/data/table/site counts.
    let probe_req = format_sidecar_request(pkg_name, &job, true, None, None);
    let probe_raw = call_host_compiler(&probe_req)?;
    let probe = parse_sidecar_response(&probe_raw)?;

    // Reserve exact runtime IDs and module placement in the host.
    let ids = job
        .reserve
        .ids(probe.type_def_count, probe.global_count)
        .map_err(|e| vec![CompileDiagnostic::error("E_RUNTIME_RESERVE", e)])?;
    let placement = job
        .reserve
        .module(
            probe.data_len,
            probe.table_len,
            probe.site_count,
            probe.static_type_count,
        )
        .map_err(|e| vec![CompileDiagnostic::error("E_RUNTIME_RESERVE", e)])?;

    // Pass 2: compile with the reserved bases.
    let emit_req = format_sidecar_request(pkg_name, &job, false, Some(ids), Some(placement));
    let emit_raw = call_host_compiler(&emit_req)?;
    let emitted = parse_sidecar_response(&emit_raw)?;
    if emitted.data_len > placement.data_size
        || emitted.table_len > probe.table_len
        || emitted.site_count > probe.site_count
        || emitted.static_type_count > probe.static_type_count
        || emitted.type_def_count > probe.type_def_count
        || emitted.global_count > probe.global_count
    {
        return Err(vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            "sidecar compiler emitted a module larger than its dry-run reservation",
        )]);
    }
    let bytes = decode_base64(&emitted.wasm_b64).map_err(|e| {
        vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            format!("invalid base64 wasm from sidecar compiler: {e}"),
        )]
    })?;
    if !validate_emitted_surface(&emitted.surface, ids.package) {
        return Err(vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_HOST",
            format!(
                "sidecar compiler emit response missing valid PackageSurfaceJson for package {}",
                ids.package
            ),
        )]);
    }

    Ok(CompiledModule {
        bytes,
        surface: emitted.surface.into_bytes(),
        ids,
        module: placement,
    })
}

/// A call handle: a running call, or a call that failed/finished synchronously.
enum Handle {
    Running(CallId),
    Finished(CallOutcome),
}

#[derive(Default)]
struct State {
    initialized: bool,
    handles: HashMap<u32, Handle>,
    next_handle: u32,
    last_error: Option<String>,
    /// The registered program's `PackDispatch` and `ExportTable` (0 if none).
    pack_dispatch: usize,
    export_table: usize,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// Stored separately from `STATE` so `baml_wasm_tick` can borrow `EMBEDDING`
    /// without holding a `STATE` borrow across host callbacks.
    static EMBEDDING: RefCell<Option<Embedding>> = const { RefCell::new(None) };
    /// Set when `baml_wasm_close` is invoked while `EMBEDDING` is already
    /// borrowed (e.g. from a synchronous host callback inside `baml_wasm_tick`)
    /// or while bounded close cleanup still has yielded tasks remaining.
    static PENDING_CLOSE: Cell<bool> = const { Cell::new(false) };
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

/// Allocates a host-owned buffer of `len` bytes (`0` returns null; OOM returns null).
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `len > 0` and alignment 1 is always valid.
    unsafe { std::alloc::alloc(layout) }
}

/// Frees a buffer previously allocated by [`baml_wasm_alloc`].
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        // SAFETY: caller matches `baml_wasm_alloc(len)` with alignment 1.
        unsafe { std::alloc::dealloc(ptr, layout) };
    }
}

/// Delivers a host async completion message for `op`.
/// Returns `1` if accepted, `0` if ignored (unknown or already completed op).
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_complete(
    op: u32,
    status_code: u32,
    ptr: *const u8,
    len: usize,
) -> i32 {
    clear_alloc_fail();
    // SAFETY: host passes a valid byte range in linear memory.
    let slice = unsafe { bytes(ptr, len) };
    let data = slice.to_vec();
    i32::from(host::complete(op, status_code, data))
}

/// Copies `data` into a freshly allocated host buffer and writes `(ptr, len)`
/// as two `u32` values at `out`.
unsafe fn write_result(out: *mut u32, data: &[u8]) -> i32 {
    let ptr = if data.is_empty() {
        std::ptr::null_mut()
    } else {
        let p = baml_wasm_alloc(data.len());
        if p.is_null() {
            return status::NO_MEMORY;
        }
        // SAFETY: `p` was just allocated for `data.len()` bytes.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()) };
        p
    };
    // SAFETY: the host passes 8 writable bytes at `out`.
    unsafe {
        out.write_unaligned(ptr as usize as u32);
        out.add(1).write_unaligned(data.len() as u32);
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
    max_turn_polls: Option<u32>,
    max_tick_polls: Option<u32>,
    gc_stress: bool,
    args: Vec<String>,
}

fn parse_config(text: &[u8]) -> Result<Config, String> {
    if text.iter().all(u8::is_ascii_whitespace) {
        return Ok(Config::default());
    }
    let value = parse_json_bytes(text).map_err(|e| format!("invalid configuration JSON: {e}"))?;
    let Some(entries) = value.as_object() else {
        return Err("configuration must be a JSON object".into());
    };
    let mut cfg = Config::default();
    for (key, v) in entries {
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
            "max_turn_polls" => {
                cfg.max_turn_polls =
                    Some(u32::try_from(uint()?).map_err(|e| format!("`max_turn_polls`: {e}"))?);
            }
            "max_tick_polls" => {
                cfg.max_tick_polls =
                    Some(u32::try_from(uint()?).map_err(|e| format!("`max_tick_polls`: {e}"))?);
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

/// `baml_wasm_init(config_ptr, config_len) -> i32`: applies JSON configuration
/// and installs the host clock, output writer, and panic hook.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_init(config_ptr: *const u8, config_len: usize) -> i32 {
    clear_alloc_fail();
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
        if let Some(n) = cfg.max_turn_polls {
            stackless.max_turn_polls = n;
        }
        if let Some(n) = cfg.max_tick_polls {
            stackless.max_tick_polls = n;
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

/// Returns the linear-memory address of the linked program's `BAML_PROGRAM` descriptor.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_program_descriptor() -> *const u32 {
    &raw const BAML_PROGRAM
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
    // SAFETY: the caller guarantees `PROGRAM_DESCRIPTOR_WORDS` readable words.
    let w = unsafe { std::slice::from_raw_parts(desc, PROGRAM_DESCRIPTOR_WORDS) };
    if ProgramDescriptor::words_for(w[PD_VERSION]).is_none() {
        return Err(format!(
            "unsupported program descriptor version {} (expected {} or {})",
            w[PD_VERSION], PROGRAM_DESCRIPTOR_VERSION, PROGRAM_DESCRIPTOR_VERSION_2
        ));
    }
    let addr = |i: usize| w[i] as usize;
    let static_metadata = if w[PD_STATIC_META_LEN] != 0 && w[PD_STATIC_TABLES_ADDR] != 0 {
        let count = w[PD_FN_PTRS_COUNT] as usize;
        let fn_ptrs_addr = addr(PD_FN_PTRS_ADDR);
        // `program.o` emits 4-byte `FnPtr` entries directly in `__baml_static_fn_ptrs` —
        // zero heap allocation or conversion needed.
        let fn_ptrs: &'static [*const u8] = if count == 0 || fn_ptrs_addr == 0 {
            &[]
        } else {
            // SAFETY: static data segment lives for the lifetime of the wasm instance.
            unsafe { std::slice::from_raw_parts(fn_ptrs_addr as *const *const u8, count) }
        };
        Some(StaticMetadataDesc {
            meta_ptr: addr(PD_STATIC_META_ADDR) as *const u8,
            meta_len: w[PD_STATIC_META_LEN] as usize,
            fn_ptrs,
            tables: addr(PD_STATIC_TABLES_ADDR) as *const StaticRuntimeTables,
        })
    } else {
        None
    };
    let init_trampoline = if w[PD_INIT_TRAMPOLINE] == 0 {
        None
    } else {
        // SAFETY: on wasm a function pointer is its table index, and the
        // descriptor names a `TrampolineFn`.
        Some(unsafe { std::mem::transmute::<usize, TrampolineFn>(addr(PD_INIT_TRAMPOLINE)) })
    };
    Ok(ProgramDesc {
        export_table: addr(PD_EXPORT_TABLE_ADDR) as *const ExportTable,
        static_metadata,
        init_fn: None,
        init_trampoline,
        global_count: w[PD_GLOBAL_COUNT] as usize,
        site_table: addr(PD_SITE_TABLE_ADDR) as *const u32,
        site_base: w[PD_SITE_BASE],
    })
}

/// `baml_wasm_register_program(descriptor) -> i32`: creates the heap, worker,
/// and scheduler for the program at `descriptor` (pass
/// `baml_wasm_program_descriptor()` for the statically linked program, or `0`
/// for an empty runtime-only instance).
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_register_program(descriptor: *const u32) -> i32 {
    clear_alloc_fail();
    let check = with_state(|state| {
        if !state.initialized {
            return Err(fail(state, status::BUSY, "call baml_wasm_init first"));
        }
        Ok(())
    });
    if let Err(code) = check {
        return code;
    }
    let already = EMBEDDING.with(|e| e.borrow().is_some());
    if already {
        return with_state(|state| fail(state, status::BUSY, "a program is already registered"));
    }

    // SAFETY: the host passes a valid descriptor pointer or null.
    let desc = match unsafe { program_desc(descriptor) } {
        Ok(d) => d,
        Err(e) => return with_state(|state| fail(state, status::INVALID, e)),
    };

    // SAFETY: the descriptor describes a loaded module that lives as long as the instance.
    match unsafe { Embedding::register_program(&desc) } {
        Ok(emb) => {
            EMBEDDING.with(|slot| *slot.borrow_mut() = Some(emb));
            if !descriptor.is_null() {
                // SAFETY: `baml_wasm_register_hooks` is defined by `program.o`.
                let rc = unsafe { baml_wasm_register_hooks(descriptor) };
                if rc != status::OK {
                    return rc;
                }
            }
            with_state(|state| {
                if !descriptor.is_null() {
                    // SAFETY: `program_desc` checked `PROGRAM_DESCRIPTOR_WORDS`.
                    let w =
                        unsafe { std::slice::from_raw_parts(descriptor, PROGRAM_DESCRIPTOR_WORDS) };
                    state.pack_dispatch = w[PD_PACK_DISPATCH_ADDR] as usize;
                    state.export_table = w[PD_EXPORT_TABLE_ADDR] as usize;
                }
                status::OK
            })
        }
        Err(e) => with_state(|state| fail(state, status::INVALID, e.to_string())),
    }
}

/// `baml_wasm_program_info(out) -> i32`: writes a JSON description of the
/// registered program's exported functions and pack dispatch mode to `out`.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_program_info(out: *mut u32) -> i32 {
    clear_alloc_fail();
    let (dispatch, table) = with_state(|s| (s.pack_dispatch, s.export_table));
    if table == 0 {
        return unsafe { write_result(out, br#"{"functions":[],"mode":"library"}"#) };
    }
    // SAFETY: `table` was validated at registration time.
    let et = unsafe { &*(table as *const ExportTable) };
    let funcs: &[ExportedFunc] = if et.func_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(et.funcs_ptr.get(), et.func_count as usize) }
    };
    let mode = if dispatch == 0 {
        "library"
    } else {
        let pd = unsafe { &*(dispatch as *const PackDispatch) };
        match pd.mode {
            PACK_MODE_SINGLE => "single",
            PACK_MODE_SUBCOMMANDS => "subcommands",
            _ => "library",
        }
    };
    let mut text = String::from(r#"{"mode":"#);
    write_escaped_str(&mut text, mode);
    text.push_str(r#","functions":["#);
    for (fi, f) in funcs.iter().enumerate() {
        if fi > 0 {
            text.push(',');
        }
        let name = unsafe { raw_str(f.name_ptr.get(), f.name_len) };
        let doc = unsafe { raw_str(f.doc_ptr.get(), f.doc_len) };
        let params: &[ExportedParam] = if f.param_count == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(f.params_ptr.get(), f.param_count as usize) }
        };
        text.push_str(r#"{"name":"#);
        write_escaped_str(&mut text, name);
        text.push_str(r#","doc":"#);
        write_escaped_str(&mut text, doc);
        text.push_str(r#","params":["#);
        for (pi, p) in params.iter().enumerate() {
            if pi > 0 {
                text.push(',');
            }
            let pname = unsafe { raw_str(p.name_ptr.get(), p.name_len) };
            text.push_str(r#"{"name":"#);
            write_escaped_str(&mut text, pname);
            text.push_str(r#","has_default":"#);
            text.push_str(if p.has_default != 0 { "true" } else { "false" });
            text.push('}');
        }
        text.push_str("]}");
    }
    text.push_str("]}");
    unsafe { write_result(out, text.as_bytes()) }
}

// ── Calls ────────────────────────────────────────────────────────────────────

/// `baml_wasm_call(name_ptr, name_len, args_ptr, args_len, mode) -> handle`:
/// starts exported function `name` as a root task (`mode = 0`: JSON args;
/// `mode = 1`: CLI argv JSON array; `mode = 2`: packed CLI entry dispatch).
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_call(
    name_ptr: *const u8,
    name_len: usize,
    args_ptr: *const u8,
    args_len: usize,
    mode: u32,
) -> u32 {
    clear_alloc_fail();
    // SAFETY: the host passes ranges inside linear memory.
    let (name_bytes, args_bytes) =
        unsafe { (bytes(name_ptr, name_len), bytes(args_ptr, args_len)) };
    let (Ok(name), Ok(args)) = (
        std::str::from_utf8(name_bytes),
        std::str::from_utf8(args_bytes),
    ) else {
        with_state(|state| {
            fail(
                state,
                status::INVALID,
                "function name and arguments must be UTF-8",
            );
        });
        return 0;
    };

    let (dispatch, table) = with_state(|state| (state.pack_dispatch, state.export_table));

    let started = EMBEDDING.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(emb) = borrow.as_mut() else {
            return Err(None);
        };
        let res = match mode {
            0 => emb.start_call_json(name, args).map(Handle::Running),
            1 | 2 => match parse_string_array(args) {
                Ok(argv) if mode == 1 => emb.start_call_cli(name, &argv).map(Handle::Running),
                // SAFETY: addresses come from the registered descriptor.
                Ok(argv) => match unsafe { resolve_packed(dispatch, table, name, &argv) } {
                    Packed::Call { function, rest } => {
                        emb.start_call_cli(&function, &rest).map(Handle::Running)
                    }
                    Packed::Done(outcome) => Ok(Handle::Finished(outcome)),
                },
                Err(e) => Err(EmbedError::BadArguments(format!(
                    "command-line arguments must be a JSON array of strings: {e}"
                ))),
            },
            other => {
                return Err(Some((
                    status::INVALID,
                    format!("unknown call mode {other}"),
                )));
            }
        };
        match res {
            Ok(h) => Ok(h),
            Err(EmbedError::BadArguments(msg)) => {
                Ok(Handle::Finished(CallOutcome::Failed(Failure {
                    kind: FailureKind::Arguments,
                    message: msg,
                    context: None,
                    exit_code: 2,
                })))
            }
            Err(e) => Err(Some((status::INVALID, e.to_string()))),
        }
    });

    match started {
        Ok(handle) => with_state(|state| {
            state.next_handle = state.next_handle.wrapping_add(1).max(1);
            let h = state.next_handle;
            state.handles.insert(h, handle);
            h
        }),
        Err(None) => {
            with_state(|state| {
                fail(state, status::BUSY, "no program is registered");
            });
            0
        }
        Err(Some((code, msg))) => {
            with_state(|state| {
                fail(state, code, msg);
            });
            0
        }
    }
}

enum Packed {
    Call { function: String, rest: Vec<String> },
    Done(CallOutcome),
}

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

unsafe fn resolve_packed(dispatch: usize, table: usize, prog: &str, argv: &[String]) -> Packed {
    if dispatch == 0 || table == 0 {
        return usage_error(format!(
            "`{prog}` was built as a library (no CLI entrypoint)"
        ));
    }
    let (dispatch, table) = unsafe {
        (
            &*(dispatch as *const PackDispatch),
            &*(table as *const ExportTable),
        )
    };
    let targets: &[PackTarget] = if dispatch.target_count == 0 {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(dispatch.targets_ptr.get(), dispatch.target_count as usize)
        }
    };
    let funcs: &[ExportedFunc] = if table.func_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(table.funcs_ptr.get(), table.func_count as usize) }
    };
    let usage = || {
        let mut u = format!("Usage: {prog} <subcommand> [OPTIONS]\n\nSubcommands:\n");
        for t in targets {
            let sub = unsafe { raw_str(t.subcommand_ptr.get(), t.subcommand_len) };
            let doc = funcs
                .get(t.func_index as usize)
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
    let dispatch_target = |func: &ExportedFunc, sub: Option<&str>, rest: &[String]| -> Packed {
        let function = unsafe { raw_str(func.name_ptr.get(), func.name_len) }.to_owned();
        if func.param_count == 0 {
            // Parameterless targets own their entire raw argv via `baml.sys.argv()`.
            return Packed::Call {
                function,
                rest: Vec::new(),
            };
        }
        if unsafe { embed::cli_requests_help(func, rest) } {
            let help = unsafe { embed::format_func_usage(prog, sub, func) };
            return Packed::Done(CallOutcome::Returned {
                json: "null".into(),
                display: Some(help),
            });
        }
        Packed::Call {
            function,
            rest: rest.to_vec(),
        }
    };
    match dispatch.mode {
        PACK_MODE_SINGLE => {
            let Some(t) = targets.first() else {
                return usage_error(format!("`{prog}` has no configured entry target"));
            };
            match funcs.get(t.func_index as usize) {
                Some(func) => dispatch_target(func, None, argv),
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
                let name = unsafe { raw_str(t.subcommand_ptr.get(), t.subcommand_len) };
                name == sub
            });
            let Some(t) = matched else {
                return usage_error(format!("unknown subcommand `{sub}`\n{}", usage()));
            };
            let sub_name = unsafe { raw_str(t.subcommand_ptr.get(), t.subcommand_len) };
            match funcs.get(t.func_index as usize) {
                Some(func) => dispatch_target(func, Some(sub_name), &argv[1..]),
                None => usage_error(format!("invalid function index {}", t.func_index)),
            }
        }
        PACK_MODE_LIBRARY => usage_error(format!(
            "`{prog}` was built as a library (no CLI entrypoint)"
        )),
        other => usage_error(format!("unsupported pack dispatch mode `{other}`")),
    }
}

fn parse_string_array(raw: &str) -> Result<Vec<String>, String> {
    let val = parse_json(raw)?;
    let JsonVal::Array(items) = val else {
        return Err("expected a JSON array".into());
    };
    items
        .into_iter()
        .map(|item| match item {
            JsonVal::String(s) => Ok(s),
            _ => Err("expected string element".into()),
        })
        .collect()
}

fn outcome_json(outcome: &CallOutcome) -> String {
    let mut out = String::new();
    match outcome {
        CallOutcome::Pending => out.push_str(r#"{"status":"pending"}"#),
        CallOutcome::Returned { json, display } => {
            out.push_str(r#"{"status":"returned","json":"#);
            write_escaped_str(&mut out, json);
            out.push_str(r#","display":"#);
            match display {
                Some(d) => write_escaped_str(&mut out, d),
                None => out.push_str("null"),
            }
            out.push('}');
        }
        CallOutcome::Failed(f) => {
            out.push_str(r#"{"status":"failed","kind":"#);
            write_escaped_str(&mut out, f.kind.as_str());
            out.push_str(r#","message":"#);
            write_escaped_str(&mut out, &f.message);
            out.push_str(r#","context":"#);
            match &f.context {
                Some(c) => write_escaped_str(&mut out, c),
                None => out.push_str("null"),
            }
            let _ = write!(out, r#","exit_code":{}}}"#, f.exit_code);
        }
    }
    out
}

/// Cancels all in-flight calls and runs one bounded turn of cancellation
/// cleanup hooks (such as dropping parked dynamic-load `_finish` operations so
/// deferred reservations are released once any late host instantiation settles).
///
/// Returns `1` if more cleanup work remains (the turn yielded, or `EMBEDDING`
/// was currently borrowed by an active `baml_wasm_tick` callback and cleanup
/// has been deferred until that tick unwinds), or `0` once cleanup is idle.
/// Exported by `baml-lld` for hosts that enable runtime compilation.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_close() -> i32 {
    with_state(|state| {
        state.handles.clear();
    });
    PENDING_CLOSE.with(|flag| flag.set(true));
    let more = EMBEDDING.with(|slot| {
        if let Ok(mut borrow) = slot.try_borrow_mut() {
            let yielded = borrow.as_mut().is_some_and(Embedding::cancel_all_calls);
            if !yielded {
                PENDING_CLOSE.with(|flag| flag.set(false));
            }
            yielded
        } else {
            // Re-entered from a synchronous host callback during `baml_wasm_tick`;
            // `baml_wasm_tick` will run cancellation cleanup before returning.
            true
        }
    });
    i32::from(more)
}

/// `baml_wasm_poll(handle, out) -> i32`: returns `0` while running, `1` once
/// finished (writing a JSON outcome buffer `(ptr, len)` to `out`), or `-1`.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_poll(handle: u32, out: *mut u32) -> i32 {
    clear_alloc_fail();
    let entry = with_state(|state| match state.handles.get(&handle) {
        None => None,
        Some(Handle::Finished(o)) => Some(Ok(o.clone())),
        Some(Handle::Running(id)) => Some(Err(*id)),
    });
    let outcome = match entry {
        None => return status::NOT_FOUND,
        Some(Ok(o)) => o,
        Some(Err(id)) => {
            let polled = EMBEDDING.with(|slot| {
                let mut borrow = slot.borrow_mut();
                let emb = borrow.as_mut()?;
                Some(emb.call_outcome(id))
            });
            match polled {
                None => return status::NOT_FOUND,
                Some(CallOutcome::Pending) => return status::PENDING,
                Some(o) => o,
            }
        }
    };
    let text = outcome_json(&outcome);
    // SAFETY: the host passes 8 writable bytes at `out`.
    let rc = unsafe { write_result(out, text.as_bytes()) };
    if rc == status::OK {
        with_state(|state| {
            state.handles.remove(&handle);
        });
        status::DONE
    } else {
        with_state(|state| {
            state.handles.insert(handle, Handle::Finished(outcome));
        });
        rc
    }
}

/// `baml_wasm_discard(handle)`: drops a retained `Handle::Finished` entry
/// (e.g. after `baml_wasm_poll` returned `ALLOC_FAIL` and the host gave up on
/// reading the outcome) so completed outcomes do not leak across calls.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn baml_wasm_discard(handle: u32) {
    with_state(|state| {
        if matches!(state.handles.get(&handle), Some(Handle::Finished(_))) {
            state.handles.remove(&handle);
        }
    });
}

// ── Driver ───────────────────────────────────────────────────────────────────

/// `baml_wasm_tick(budget_ns, deadline_out) -> i32`: runs ready tasks without
/// holding a `STATE` borrow across host callbacks.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_tick(budget_ns: i64, deadline_out: *mut i64) -> i32 {
    clear_alloc_fail();
    let status_ = EMBEDDING.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(emb) = borrow.as_mut() else {
            return DriverStatus::Idle {
                next_deadline_ns: None,
            };
        };
        let res = emb.run_or_stop(u64::try_from(budget_ns).ok(), &|| {
            PENDING_CLOSE.with(Cell::get)
        });
        if PENDING_CLOSE.with(Cell::get) {
            let yielded = emb.cancel_all_calls();
            if !yielded {
                PENDING_CLOSE.with(|flag| flag.set(false));
            }
            return if yielded {
                DriverStatus::Yielded
            } else {
                DriverStatus::Idle {
                    next_deadline_ns: None,
                }
            };
        }
        res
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

/// `baml_wasm_last_error(out) -> i32`: writes the last synchronous error string
/// into `out` and clears it, or returns `-1` if none.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_last_error(out: *mut u32) -> i32 {
    clear_alloc_fail();
    with_state(|state| match state.last_error.take() {
        None => status::NOT_FOUND,
        // SAFETY: the host passes 8 writable bytes at `out`.
        Some(msg) => unsafe { write_result(out, msg.as_bytes()) },
    })
}

// ── Rust panics & allocation diagnostics ─────────────────────────────────────

struct PanicMessage {
    len: Cell<usize>,
    last_alloc_fail: Cell<usize>,
    buf: UnsafeCell<[u8; PANIC_MESSAGE_CAP]>,
}

const PANIC_MESSAGE_CAP: usize = 1024;

// SAFETY: wasm32 runtime runs on a single thread.
unsafe impl Sync for PanicMessage {}

static PANIC_MESSAGE: PanicMessage = PanicMessage {
    len: Cell::new(0),
    last_alloc_fail: Cell::new(0),
    buf: UnsafeCell::new([0; PANIC_MESSAGE_CAP]),
};

fn clear_alloc_fail() {
    PANIC_MESSAGE.last_alloc_fail.set(0);
}

struct PanicWriter;

impl std::fmt::Write for PanicWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let len = PANIC_MESSAGE.len.get();
        let n = s.len().min(PANIC_MESSAGE_CAP - len);
        // SAFETY: single-threaded; no overlapping reference is live.
        unsafe {
            let buf = &mut *PANIC_MESSAGE.buf.get();
            buf[len..len + n].copy_from_slice(&s.as_bytes()[..n]);
        }
        PANIC_MESSAGE.len.set(len + n);
        Ok(())
    }
}

fn panic_hook(info: &std::panic::PanicHookInfo<'_>) {
    PANIC_MESSAGE.len.set(0);
    let _ = write!(PanicWriter, "runtime panic: {info}");
    let len = PANIC_MESSAGE.len.get();
    // SAFETY: single-threaded; slice ends before next write.
    let bytes = unsafe { &(&*PANIC_MESSAGE.buf.get())[..len] };
    host::write(2, bytes);
    host::write(2, b"\n");
}

/// `baml_wasm_panic_message(out) -> i32`: after a trap, returns `(ptr, len)`
/// of the recorded panic message (or falls back to the last failed allocation
/// size if Rust aborted in `handle_alloc_error` without running the panic hook).
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn baml_wasm_panic_message(out: *mut u32) -> i32 {
    let mut len = PANIC_MESSAGE.len.get();
    if len == 0 {
        let fail_bytes = PANIC_MESSAGE.last_alloc_fail.get();
        if fail_bytes == 0 {
            return status::NOT_FOUND;
        }
        let _ = write!(
            PanicWriter,
            "out of memory: allocation of {fail_bytes} bytes failed"
        );
        len = PANIC_MESSAGE.len.get();
    }
    // SAFETY: the host passes 8 writable bytes at `out`.
    unsafe {
        out.write_unaligned(PANIC_MESSAGE.buf.get() as usize as u32);
        out.add(1).write_unaligned(len as u32);
    }
    status::OK
}

/// Global allocator delegating to `System`, recording only the size of a failed
/// allocation in `last_alloc_fail` (cleared on every host entry point so a
/// handled `try_reserve` never poisons a later trap's panic message).
struct RecordingAlloc;

impl RecordingAlloc {
    #[inline]
    fn record(layout: Layout, p: *mut u8) -> *mut u8 {
        if p.is_null() {
            PANIC_MESSAGE.last_alloc_fail.set(layout.size());
        }
        p
    }
}

// SAFETY: forwards to `System`, upholding the `GlobalAlloc` contract.
unsafe impl GlobalAlloc for RecordingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::record(layout, unsafe { std::alloc::System.alloc(layout) })
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::record(layout, unsafe { std::alloc::System.alloc_zeroed(layout) })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        let new_layout = Layout::from_size_align(new_size, layout.align()).unwrap_or(layout);
        Self::record(new_layout, p)
    }
}

#[global_allocator]
static GLOBAL: RecordingAlloc = RecordingAlloc;
