//! `reflect.Package._compile` and `reflect.Package._finish`: compiling a
//! package at run time and grafting its [`bex2_abi::Scion`] into the running
//! program.
//!
//! Both WebAssembly and Native (Cranelift) share this single pipeline:
//! - `_compile` walks the live `PackageObject` graph (stdlib language packages
//!   and mounted/transitive packages) by pointer identity, collects each
//!   package's precompiled `PackageInterface` bytes from `PackageObject::surface`,
//!   and calls [`CompilerHooks::compile`] with a [`DynamicCompileRequest`] to
//!   produce a relocatable [`Scion`] in a single pass.
//! - `_finish` verifies mount pointer identity, calls
//!   [`crate::graft::prepare_scion`] (allocating a [`bex2_heap_types::PackageArena`]
//!   and patching every fixup), runs async WASM instantiation against
//!   `(__baml_ro_base, __baml_data_base, __baml_table_base, __baml_site_base)`
//!   for `ScionCode::Wasm`, commits via [`crate::graft::commit_prepared_scion`],
//!   and runs `$init` with transactional publish/rollback.

use std::{
    any::TypeId,
    collections::{HashSet, VecDeque},
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use bex2_abi::{
    CompilerRequest, DiagnosticSeverity, DynamicCompileRequest, MacroRuns, MountedPackageNode, OSWorker, ProgramDescriptor,
    ProgramInitFn, Scion, ScionCode, ScionCompileResponse, UnitDiagnostic, rust_instance_to_value,
    value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    Object, ObjectLayout, PackageKind, PackageObject, RustInstanceData, RustInstanceObject,
    RustPayloadVTable, ThinPtr, Value,
};

use crate::{
    graft::{PreparedScion, commit_prepared_scion, prepare_scion},
    native_abi::{
        NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, baml_native_rt_async_start,
        baml_native_rt_set_async_fast_result, baml_native_rt_waker_clone,
        baml_native_rt_waker_drop, baml_native_rt_waker_wake,
    },
    ops::{array_get, array_len, array_push, map_keys, map_values, read_str},
    reflect::{
        arg_at,
        package::{alloc_package_val, read_package_ptr},
        program_of, throw_compilation_errors, throw_invalid_argument, throw_user_panic,
    },
};

// ============================================================================
// Reusable ID allocator (WASM safepoint site IDs) & function-table reuse
// ============================================================================

/// Reusable id range allocator for stackless WASM safepoint site IDs.
#[derive(Debug, Default)]
struct IdSpace {
    next: u32,
    /// Sorted, non-overlapping reclaimed `(base, len)` ranges with `len > 0`.
    free: Vec<(u32, u32)>,
}

impl IdSpace {
    const fn new() -> Self {
        Self {
            next: 1,
            free: Vec::new(),
        }
    }

    fn reset(&mut self, start: u32) {
        self.next = start.max(1);
        self.free.clear();
    }

    fn alloc(&mut self, count: u32) -> Option<u32> {
        if count == 0 {
            return Some(self.next);
        }
        if let Some(idx) = self.free.iter().position(|&(_, len)| len >= count) {
            let (base, len) = self.free[idx];
            if len == count {
                self.free.remove(idx);
            } else {
                self.free[idx] = (base + count, len - count);
            }
            return Some(base);
        }
        let base = self.next;
        self.next = base.checked_add(count)?;
        Some(base)
    }

    fn release(&mut self, base: u32, count: u32) {
        if count == 0 {
            return;
        }
        let Some(end) = base.checked_add(count) else {
            return;
        };
        let pos = self.free.partition_point(|&(b, _)| b < base);
        self.free.insert(pos, (base, count));
        if pos + 1 < self.free.len() {
            let (nb, nlen) = self.free[pos + 1];
            if end == nb {
                self.free[pos].1 += nlen;
                self.free.remove(pos + 1);
            }
        }
        if pos > 0 {
            let (pb, plen) = self.free[pos - 1];
            let (cb, clen) = self.free[pos];
            if pb + plen == cb {
                self.free[pos - 1].1 = plen + clen;
                self.free.remove(pos);
            }
        }
        if let Some(&(lb, llen)) = self.free.last()
            && lb + llen == self.next
        {
            self.next = lb;
            self.free.pop();
        }
    }
}

#[derive(Debug)]
struct SiteSpaceState {
    generation: u64,
    space: IdSpace,
}

impl SiteSpaceState {
    const fn new() -> Self {
        Self {
            generation: 0,
            space: IdSpace::new(),
        }
    }
}

static SITE_IDS: Mutex<SiteSpaceState> = Mutex::new(SiteSpaceState::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records the host program's safepoint site extent so dynamically loaded WASM
/// scions allocate non-overlapping site IDs.
///
/// # Safety
///
/// `desc` must be the registered host program's descriptor.
pub unsafe fn set_host_descriptor(_worker: &OSWorker, desc: &ProgramDescriptor) {
    set_host_site_end(desc.site_base.saturating_add(desc.site_count));
}

/// Reads the program descriptor at `descriptor_addr` and records its site extent.
///
/// # Errors
///
/// The descriptor's version is unknown.
///
/// # Safety
///
/// `descriptor_addr` must be the address of the registered host program's descriptor.
pub unsafe fn enable_for_host(
    worker: &OSWorker,
    descriptor_addr: usize,
) -> Result<(), bex2_abi::DescriptorError> {
    // SAFETY: the caller's contract.
    let desc = unsafe { ProgramDescriptor::read(descriptor_addr as *const u32) }?;
    // SAFETY: the caller's contract.
    unsafe { set_host_descriptor(worker, &desc) };
    Ok(())
}

/// Resets the WASM safepoint site ID allocator to start at `site_end.max(1)`.
pub fn set_host_site_end(site_end: u32) {
    let mut s = lock(&SITE_IDS);
    s.generation = s.generation.wrapping_add(1);
    s.space.reset(site_end);
}

struct FreeTableRange {
    host: Weak<dyn ModuleHost>,
    base: u32,
    len: u32,
}

static FREE_TABLE_RANGES: Mutex<Vec<FreeTableRange>> = Mutex::new(Vec::new());

fn same_live_host(weak: &Weak<dyn ModuleHost>, host: &Arc<dyn ModuleHost>) -> bool {
    weak.upgrade().is_some_and(|h| Arc::ptr_eq(&h, host))
}

fn alloc_free_table_range(host: &Arc<dyn ModuleHost>, len: u32) -> Option<u32> {
    let mut free = lock(&FREE_TABLE_RANGES);
    free.retain(|r| r.host.strong_count() > 0);
    let idx = free
        .iter()
        .position(|r| r.len >= len && same_live_host(&r.host, host))?;
    let base = free[idx].base;
    let avail = free[idx].len;
    if avail == len {
        free.swap_remove(idx);
    } else {
        free[idx].base = base + len;
        free[idx].len = avail - len;
    }
    Some(base)
}

fn return_free_table_range(host: &Arc<dyn ModuleHost>, base: u32, len: u32) {
    if len == 0 {
        return;
    }
    let mut free = lock(&FREE_TABLE_RANGES);
    free.retain(|r| r.host.strong_count() > 0);
    let mut start = base;
    let mut end = base.saturating_add(len);
    let mut i = 0;
    while i < free.len() {
        if same_live_host(&free[i].host, host) {
            let b = free[i].base;
            let l = free[i].len;
            let b_end = b.saturating_add(l);
            if b_end == start {
                start = b;
                free.swap_remove(i);
                continue;
            }
            if end == b {
                end = b_end;
                free.swap_remove(i);
                continue;
            }
        }
        i += 1;
    }
    free.push(FreeTableRange {
        host: Arc::downgrade(host),
        base: start,
        len: end - start,
    });
}

/// Owns a WASM scion's registered safepoint site table, allocated site ID range,
/// and reserved function-table slot range.
///
/// If dropped before `committed` is set (instantiation failed or cancelled),
/// it unregisters safepoint sites, releases the site ID range, and returns the
/// table range to [`FREE_TABLE_RANGES`]. Once committed, table slots and site
/// IDs are kept reserved for escaped callables while safepoints and site words
/// are still retired cleanly on runtime teardown.
struct WasmScionResource {
    host: Arc<dyn ModuleHost>,
    table_base: u32,
    table_len: u32,
    site_generation: u64,
    sites: Option<(u32, u32)>,
    _site_words: Box<[u32]>,
    committed: Arc<AtomicBool>,
}

impl Drop for WasmScionResource {
    fn drop(&mut self) {
        let was_committed = self.committed.load(Ordering::Acquire);
        if let Some((site_base, site_count)) = self.sites.take()
            && site_count != 0
        {
            bex2_heap::unregister_module_sites(site_base, site_count);
            if !was_committed {
                let mut s = lock(&SITE_IDS);
                if s.generation == self.site_generation {
                    s.space.release(site_base, site_count);
                }
            }
        }
        if !was_committed && self.table_len != 0 {
            return_free_table_range(&self.host, self.table_base, self.table_len);
        }
        // `_site_words` drops after `unregister_module_sites` completes.
    }
}

/// Reserves WASM table slots and patches + registers the scion's encoded
/// safepoint site table.
fn reserve_wasm_scion_code(
    host: &Arc<dyn ModuleHost>,
    committed: &Arc<AtomicBool>,
    table_len: u32,
    site_table_bytes: &[u8],
) -> Result<(u32, u32, Box<dyn std::any::Any + Send + Sync>), String> {
    let table_base = if table_len == 0 {
        1
    } else {
        match alloc_free_table_range(host, table_len) {
            Some(reused) => reused,
            None => host.grow_table(table_len)?,
        }
    };
    if table_len > 0 && table_base == 0 {
        return Err("host table_grow returned slot 0 (reserved null slot)".to_owned());
    }

    if site_table_bytes.is_empty() {
        let res = WasmScionResource {
            host: Arc::clone(host),
            table_base,
            table_len,
            site_generation: 0,
            sites: None,
            _site_words: Box::new([]),
            committed: Arc::clone(committed),
        };
        return Ok((table_base, 0, Box::new(res)));
    }

    if !site_table_bytes.len().is_multiple_of(4) || site_table_bytes.len() < 12 {
        if table_len != 0 {
            return_free_table_range(host, table_base, table_len);
        }
        return Err("malformed WASM scion site table".to_owned());
    }

    let mut words: Vec<u32> = site_table_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| u32::from_le_bytes(c))
        .collect();
    let declared_words = words[1] as usize;
    let declared_sites = words[2];
    let needed_words = 3usize.saturating_add((declared_sites as usize).saturating_mul(3));
    if words.len() < needed_words || declared_words < needed_words || declared_words > words.len() {
        if table_len != 0 {
            return_free_table_range(host, table_base, table_len);
        }
        return Err("truncated WASM scion site table".to_owned());
    }

    // Relocate each non-zero resume-thunk word from `(local_slot + 1)` to
    // `table_base + local_slot`.
    let table_shift = table_base.saturating_sub(1);
    for idx in 0..(declared_sites as usize) {
        let thunk_word = &mut words[3 + idx * 3 + 1];
        if *thunk_word != 0 {
            *thunk_word = thunk_word.checked_add(table_shift).ok_or_else(|| {
                if table_len != 0 {
                    return_free_table_range(host, table_base, table_len);
                }
                "WASM scion site table thunk index overflow".to_owned()
            })?;
        }
    }

    let (site_generation, site_base) = {
        let mut s = lock(&SITE_IDS);
        let Some(base) = s.space.alloc(declared_sites) else {
            if table_len != 0 {
                return_free_table_range(host, table_base, table_len);
            }
            return Err("site ids exhausted".to_owned());
        };
        (s.generation, base)
    };

    let site_words = words.into_boxed_slice();
    let registered_count = match unsafe {
        bex2_heap::register_module_sites_raw_counted(site_base, site_words.as_ptr())
    } {
        Ok(c) => c,
        Err(e) => {
            {
                let mut s = lock(&SITE_IDS);
                if s.generation == site_generation {
                    s.space.release(site_base, declared_sites);
                }
            }
            if table_len != 0 {
                return_free_table_range(host, table_base, table_len);
            }
            return Err(e.to_string());
        }
    };

    let res = WasmScionResource {
        host: Arc::clone(host),
        table_base,
        table_len,
        site_generation,
        sites: (registered_count != 0).then_some((site_base, registered_count)),
        _site_words: site_words,
        committed: Arc::clone(committed),
    };
    Ok((table_base, site_base, Box::new(res)))
}

// ============================================================================
// Hooks & Diagnostics
// ============================================================================

/// Source range attached to a compiler diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileSpan {
    pub file: Option<String>,
    pub start: usize,
    pub end: usize,
}

/// Styled byte range within a diagnostic headline, annotation label, or related info message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileDiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: String,
}

/// Primary or secondary source annotation on a [`CompileDiagnostic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileDiagnosticAnnotation {
    pub span: CompileSpan,
    pub message: Option<String>,
    pub message_highlights: Vec<CompileDiagnosticHighlight>,
    pub is_primary: bool,
}

/// Related source location attached to a [`CompileDiagnostic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileDiagnosticRelatedInfo {
    pub span: CompileSpan,
    pub message: String,
    pub message_highlights: Vec<CompileDiagnosticHighlight>,
    pub file_path: Option<String>,
}

/// One diagnostic of a compile (error, warning, or info).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: Option<String>,
    pub title: Option<String>,
    pub phase: Option<String>,
    pub primary_label: Option<String>,
    pub span: Option<CompileSpan>,
    pub message_highlights: Vec<CompileDiagnosticHighlight>,
    pub annotations: Vec<CompileDiagnosticAnnotation>,
    pub related_info: Vec<CompileDiagnosticRelatedInfo>,
}

impl CompileDiagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            severity: None,
            title: None,
            phase: None,
            primary_label: None,
            span: None,
            message_highlights: Vec::new(),
            annotations: Vec::new(),
            related_info: Vec::new(),
        }
    }
}

impl From<UnitDiagnostic> for CompileDiagnostic {
    fn from(d: UnitDiagnostic) -> Self {
        let map_highlight = |h: bex2_abi::DiagnosticHighlight| CompileDiagnosticHighlight {
            start: h.start,
            end: h.end,
            kind: h.kind,
        };
        let span = match (d.start, d.end) {
            (Some(start), Some(end)) => Some(CompileSpan {
                file: d.file,
                start: start as usize,
                end: end as usize,
            }),
            _ => None,
        };
        let severity = match d.severity {
            DiagnosticSeverity::Error => "error",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Info => "info",
        };
        Self {
            code: d.code,
            message: d.message,
            severity: Some(severity.to_owned()),
            title: d.title,
            phase: d.phase,
            primary_label: d.primary_label,
            span,
            message_highlights: d
                .message_highlights
                .into_iter()
                .map(map_highlight)
                .collect(),
            annotations: d
                .annotations
                .into_iter()
                .map(|a| CompileDiagnosticAnnotation {
                    span: CompileSpan {
                        file: a.file,
                        start: a.start as usize,
                        end: a.end as usize,
                    },
                    message: a.message,
                    message_highlights: a
                        .message_highlights
                        .into_iter()
                        .map(map_highlight)
                        .collect(),
                    is_primary: a.is_primary,
                })
                .collect(),
            related_info: d
                .related_info
                .into_iter()
                .map(|r| CompileDiagnosticRelatedInfo {
                    span: CompileSpan {
                        file: r.file,
                        start: r.start as usize,
                        end: r.end as usize,
                    },
                    message: r.message,
                    message_highlights: r
                        .message_highlights
                        .into_iter()
                        .map(map_highlight)
                        .collect(),
                    file_path: r.file_path,
                })
                .collect(),
        }
    }
}

/// The dynamic scion compiler, installed by the embedding (sidecar `.wasm` on
/// WebAssembly, prebuilt `libbaml_native_compiler.a` on Native).
#[derive(Clone, Copy)]
pub struct CompilerHooks {
    pub compile: fn(&CompilerRequest) -> ScionCompileResponse,
}

static COMPILER: Mutex<Option<CompilerHooks>> = Mutex::new(None);

/// Installs the dynamic scion compiler hook.
pub fn set_compiler_hooks(hooks: CompilerHooks) {
    *lock(&COMPILER) = Some(hooks);
}

#[cfg(not(target_family = "wasm"))]
pub use native_compiler_bridge::{NativeCompileFn, NativeFreeFn, baml_rt_register_native_compiler};

#[cfg(not(target_family = "wasm"))]
mod native_compiler_bridge {
    use std::sync::Mutex;

    use bex2_abi::{CompilerRequest, ScionCompileResponse, UnitDiagnostic};

    use super::{CompilerHooks, lock, set_compiler_hooks};

    /// C-ABI callback implemented by `libbaml_native_compiler.a`.
    ///
    /// Receives a Borsh-encoded [`CompilerRequest`] at `(req_ptr, req_len)`
    /// and writes an owned Borsh-encoded [`ScionCompileResponse`] buffer pointer
    /// and length into `(*out_ptr, *out_len)`. Returns `0` on success.
    pub type NativeCompileFn = unsafe extern "C" fn(
        req_ptr: *const u8,
        req_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;

    /// C-ABI callback freeing a buffer returned by [`NativeCompileFn`].
    pub type NativeFreeFn = unsafe extern "C" fn(ptr: *mut u8, len: usize);

    #[derive(Clone, Copy)]
    struct NativeCompilerFns {
        compile: NativeCompileFn,
        free: NativeFreeFn,
    }

    static NATIVE_FNS: Mutex<Option<NativeCompilerFns>> = Mutex::new(None);

    fn bridge_err(code: &str, message: impl Into<String>) -> ScionCompileResponse {
        ScionCompileResponse::Err(vec![UnitDiagnostic::error(code, message)])
    }

    fn invoke_native_compiler(req: &CompilerRequest) -> ScionCompileResponse {
        let Some(fns) = *lock(&NATIVE_FNS) else {
            return bridge_err(
                "E_NO_COMPILER",
                "native dynamic compiler bridge is not registered",
            );
        };
        let Ok(req_bytes) = borsh::to_vec(req) else {
            return bridge_err(
                "E_COMPILER_ENCODE",
                "failed to encode dynamic compilation request",
            );
        };
        let mut out_ptr: *mut u8 = std::ptr::null_mut();
        let mut out_len: usize = 0;
        // SAFETY: `req_bytes` is valid for reads of `req_bytes.len()` bytes;
        // `out_ptr` and `out_len` are valid writable pointers.
        let rc = unsafe {
            (fns.compile)(
                req_bytes.as_ptr(),
                req_bytes.len(),
                &raw mut out_ptr,
                &raw mut out_len,
            )
        };
        if rc != 0 || out_ptr.is_null() {
            if !out_ptr.is_null() && out_len != 0 {
                // SAFETY: buffer was returned by `fns.compile`.
                unsafe { (fns.free)(out_ptr, out_len) };
            }
            return bridge_err(
                "E_COMPILER_BRIDGE",
                format!("native dynamic compiler bridge failed (code {rc})"),
            );
        }
        // SAFETY: `out_ptr` is valid for `out_len` bytes until `fns.free` is called.
        let slice = unsafe { std::slice::from_raw_parts(out_ptr, out_len) };
        let resp = match borsh::from_slice::<ScionCompileResponse>(slice) {
            Ok(resp) => resp,
            Err(err) => bridge_err(
                "E_COMPILER_DECODE",
                format!("failed to decode native dynamic compiler response: {err}"),
            ),
        };
        // SAFETY: buffer was returned by `fns.compile` and is no longer borrowed.
        unsafe { (fns.free)(out_ptr, out_len) };
        resp
    }

    /// Registers the prebuilt `libbaml_native_compiler.a` callbacks with the
    /// live `bex2_runtime` instance. Called once from `baml_native_compiler_init`
    /// during `baml_program_init` for native binaries that reach
    /// `reflect.Package.compile`.
    #[unsafe(no_mangle)]
    pub extern "C" fn baml_rt_register_native_compiler(
        compile: NativeCompileFn,
        free: NativeFreeFn,
    ) {
        *lock(&NATIVE_FNS) = Some(NativeCompilerFns { compile, free });
        set_compiler_hooks(CompilerHooks {
            compile: invoke_native_compiler,
        });
    }
}

/// Completion of [`ModuleHost::instantiate_scion`].
pub type InstantiateDone = Box<dyn FnOnce(Result<(), String>) + Send>;

/// Instantiates relocatable WASM scion modules against the running program.
pub trait ModuleHost: Send + Sync {
    /// Grows `__indirect_function_table` by `n` slots and returns the first new slot.
    fn grow_table(&self, n: u32) -> Result<u32, String>;
    /// Instantiates `wasm_bytes` with the four immutable base globals
    /// `(__baml_ro_base, __baml_data_base, __baml_table_base, __baml_site_base)`
    /// and invokes `done` upon completion.
    fn instantiate_scion(
        &self,
        wasm_bytes: &[u8],
        ro_base: u32,
        data_base: u32,
        table_base: u32,
        site_base: u32,
        done: InstantiateDone,
    );
}

static MODULE_HOST: Mutex<Option<Arc<dyn ModuleHost>>> = Mutex::new(None);

/// Installs the WASM module host (on wasm32, `wasm_host::WasmModuleHost` is
/// installed automatically on first use).
pub fn set_module_host(host: Arc<dyn ModuleHost>) {
    *lock(&MODULE_HOST) = Some(host);
}

fn module_host() -> Option<Arc<dyn ModuleHost>> {
    let mut guard = lock(&MODULE_HOST);
    if guard.is_none() {
        *guard = host_platform::default_module_host();
    }
    guard.clone()
}

#[cfg(target_family = "wasm")]
mod host_platform {
    use std::sync::Arc;

    use super::{ModuleHost, wasm_host};

    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn default_module_host() -> Option<Arc<dyn ModuleHost>> {
        Some(Arc::new(wasm_host::WasmModuleHost))
    }
}

#[cfg(not(target_family = "wasm"))]
mod host_platform {
    use std::sync::Arc;

    use super::ModuleHost;

    pub(super) const fn default_module_host() -> Option<Arc<dyn ModuleHost>> {
        None
    }
}

// ============================================================================
// CompileArtifact payload
// ============================================================================

/// The payload of a `reflect.CompileArtifact`: the compiled [`Scion`] and the
/// exact live `PackageObject` mount pins it was compiled against.
struct Artifact {
    /// `None` when the program of `macro_step` is loaded.
    scion: Option<Scion>,
    /// The macros to run before the package can be compiled: the name of the
    /// program, which is `scion`, and its argument.
    macro_step: Option<[String; 2]>,
    mounts: Vec<(String, ThinPtr<PackageObject>)>,
}

struct ArtifactVTable;

impl ArtifactVTable {
    unsafe extern "C" fn drop_box(ptr: *mut c_void) {
        if !ptr.is_null() {
            // SAFETY: created by `Box::into_raw` in `alloc_artifact`.
            unsafe { drop(Box::from_raw(ptr.cast::<Option<Artifact>>())) };
        }
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<Option<Artifact>>,
        drop_fn: Self::drop_box,
        clone_fn: None,
        eq_fn: None,
        hash_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };
}

fn alloc_artifact(w: &mut OSWorker, artifact: Artifact) -> Value {
    let cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", "CompileArtifact"))
        .unwrap_or_else(|| w.runtime().anonymous_rust_class());
    let raw = Box::into_raw(Box::new(Some(artifact))).cast::<c_void>();
    let payload = unsafe { RustInstanceData::new(raw, Some(&ArtifactVTable::VTABLE)) };
    let ri = unsafe { w.alloc_rust_instance(cls, payload, &[]) };
    unsafe { rust_instance_to_value(ri) }
}

fn artifact_of(val: Value) -> Option<NonNull<Option<Artifact>>> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::RustInstance) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    let ri = unsafe { ThinPtr::<RustInstanceObject>::from_addr(NonNull::new(raw.cast())?) };
    let payload = unsafe { ri.as_ref().payload() };
    let vtable = payload.vtable()?;
    if (vtable.type_id)() != TypeId::of::<Option<Artifact>>() || payload.data().is_null() {
        return None;
    }
    NonNull::new(payload.data().cast())
}

fn take_artifact(val: Value) -> Option<Artifact> {
    // SAFETY: `val` is live, and nothing else uses its payload during the call.
    unsafe { artifact_of(val)?.as_mut() }.take()
}

// ============================================================================
// Argument decoding
// ============================================================================

/// Reads `map<string, string>` into pairs; `None` (with a panic set) on a
/// malformed map.
fn read_string_map(w: &mut OSWorker, map: Value) -> Option<Vec<(String, String)>> {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let keys = unsafe { map_keys(w, w.get_root(r_map)) };
    let r_keys = w.push_root(keys);
    let values = unsafe { map_values(w, w.get_root(r_map)) };
    let r_values = w.push_root(values);
    let n = unsafe { array_len(w.get_root(r_keys)) };
    let mut out = Vec::new();
    for i in 0..n {
        let k = unsafe { array_get(w, w.get_root(r_keys), i) };
        let v = unsafe { array_get(w, w.get_root(r_values), i) };
        let (Some(k), Some(v)) = (unsafe { read_str(k) }, unsafe { read_str(v) }) else {
            w.pop_roots_to(mark);
            throw_user_panic(
                w,
                "reflect.Package.compile: files must map strings to strings",
            );
            return None;
        };
        out.push((k.to_owned(), v.to_owned()));
    }
    w.pop_roots_to(mark);
    Some(out)
}

/// Reads a `string[]`.
fn read_strings(w: &mut OSWorker, array: Value) -> Vec<String> {
    let mark = w.root_mark();
    let r_array = w.push_root(array);
    let n = unsafe { array_len(array) };
    let mut out = Vec::new();
    for i in 0..n {
        let text = unsafe { array_get(w, w.get_root(r_array), i) };
        out.extend(unsafe { read_str(text) }.map(str::to_owned));
    }
    w.pop_roots_to(mark);
    out
}

/// Reads `map<string, Package>` into pairs of `(alias, ThinPtr<PackageObject>)`.
fn read_package_map(w: &mut OSWorker, map: Value) -> Option<Vec<(String, ThinPtr<PackageObject>)>> {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let keys = unsafe { map_keys(w, w.get_root(r_map)) };
    let r_keys = w.push_root(keys);
    let values = unsafe { map_values(w, w.get_root(r_map)) };
    let r_values = w.push_root(values);
    let n = unsafe { array_len(w.get_root(r_keys)) };
    let mut out = Vec::new();
    for i in 0..n {
        let k = unsafe { array_get(w, w.get_root(r_keys), i) };
        let Some(alias) = (unsafe { read_str(k) }).map(str::to_owned) else {
            w.pop_roots_to(mark);
            throw_user_panic(
                w,
                "reflect.Package.compile: package aliases must be strings",
            );
            return None;
        };
        let v = unsafe { array_get(w, w.get_root(r_values), i) };
        let Some(pkg) = read_package_ptr(w, v) else {
            w.pop_roots_to(mark);
            return None;
        };
        let Some(program) = program_of(w) else {
            w.pop_roots_to(mark);
            throw_user_panic(w, "reflect.Package.compile: no host program is registered");
            return None;
        };
        let is_live = program.packages().contains(&pkg)
            || program
                .dynamic_packages()
                .loaded_packages()
                .iter()
                .any(|(_, p)| *p == pkg);
        if !is_live {
            w.pop_roots_to(mark);
            throw_user_panic(w, "reflect.Package.compile: unknown package");
            return None;
        }
        out.push((alias, pkg));
    }
    w.pop_roots_to(mark);
    Some(out)
}

// ============================================================================
// `_compile`
// ============================================================================

/// `reflect.Package._compile(files, packages, programs, answers) -> CompileArtifact
/// throws reflect.errors.CompilationError`. Completes synchronously.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile")]
pub unsafe extern "C" fn reflect_package_compile(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    // Reading one can move the others.
    let [files, packages, programs, answers] =
        [0, 1, 2, 3].map(|at| w.push_root(unsafe { arg_at(argv, at) }));
    let loaded = read_strings(w, w.get_root(programs));
    let input = read_string_map(w, w.get_root(files)).and_then(|files| {
        let answers = read_string_map(w, w.get_root(answers))?;
        let mounts = read_package_map(w, w.get_root(packages))?;
        Some((files, MacroRuns { loaded, answers }, mounts))
    });
    w.pop_roots_to(mark);
    let Some((files, macros, mounts)) = input else {
        return ptr::null_mut();
    };
    match compile_job(w, files, mounts, macros) {
        Ok(artifact) => {
            let val = alloc_artifact(w, artifact);
            unsafe { baml_native_rt_set_async_fast_result(worker, &raw const val) }
        }
        Err(diags) => {
            throw_compilation_errors(w, &diags);
            ptr::null_mut()
        }
    }
}

fn pkg_ptr_id(pkg: ThinPtr<PackageObject>) -> u64 {
    pkg.addr().as_ptr().addr() as u64
}

struct CompileCall {
    compile: fn(&CompilerRequest) -> ScionCompileResponse,
    request: *const CompilerRequest,
    response: Option<ScionCompileResponse>,
}

unsafe extern "C" fn run_compile_on_thread_stack(data: *mut c_void) {
    let call = unsafe { &mut *data.cast::<CompileCall>() };
    let req = unsafe { &*call.request };
    let resp = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (call.compile)(req)))
    {
        Ok(resp) => resp,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "runtime compiler panicked".to_owned());
            let mut diag = bex2_abi::UnitDiagnostic::error("E_RUNTIME_COMPILER_PANIC", msg);
            diag.phase = Some("compile".to_owned());
            ScionCompileResponse::Err(vec![diag])
        }
    };
    call.response = Some(resp);
}

fn compile_job(
    w: &mut OSWorker,
    files: Vec<(String, String)>,
    mounts: Vec<(String, ThinPtr<PackageObject>)>,
    macros: MacroRuns,
) -> Result<Artifact, Vec<CompileDiagnostic>> {
    let unavailable = |what: &str| {
        vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_UNAVAILABLE",
            format!("reflect.Package.compile is not available: {what}"),
        )]
    };
    let hooks = (*lock(&COMPILER)).ok_or_else(|| unavailable("no compiler is installed"))?;
    let program = program_of(w).ok_or_else(|| unavailable("no program is registered"))?;

    // Collect all live stdlib language packages + transitive closure of direct mounts
    // by exact `PackageObject` pointer identity.
    let mut visited: HashSet<u64> = HashSet::new();
    let mut queue: VecDeque<ThinPtr<PackageObject>> = VecDeque::new();
    let enqueue = |pkg: ThinPtr<PackageObject>,
                   visited: &mut HashSet<u64>,
                   queue: &mut VecDeque<ThinPtr<PackageObject>>| {
        if visited.insert(pkg_ptr_id(pkg)) {
            queue.push_back(pkg);
        }
    };

    for &pkg in program.packages() {
        if matches!(unsafe { pkg.as_ref() }.kind, PackageKind::Language(_)) {
            enqueue(pkg, &mut visited, &mut queue);
        }
    }
    for (_, pkg) in &mounts {
        enqueue(*pkg, &mut visited, &mut queue);
    }

    let mut nodes: Vec<MountedPackageNode> = Vec::new();
    while let Some(pkg_ptr) = queue.pop_front() {
        let pkg = unsafe { pkg_ptr.as_ref() };
        let id = pkg_ptr_id(pkg_ptr);
        let name = (*pkg.claimed_name).to_owned();
        let lang_name = match pkg.kind {
            PackageKind::Language(lang) => Some(lang.manifest_name().to_owned()),
            PackageKind::Ordinary => None,
        };
        let interface_bytes = pkg
            .surface
            .get()
            .map(|s| s.bytes().to_vec())
            .unwrap_or_default();
        if lang_name.is_none() && interface_bytes.is_empty() {
            return Err(unavailable(&format!(
                "mounted package `{name}` carries no compile surface"
            )));
        }

        let mut edges = Vec::new();
        for edge in unsafe { pkg.dependencies.as_slice_unchecked() } {
            if unsafe { edge.target.as_ref().header().layout } == ObjectLayout::Package {
                let target_pkg = unsafe { edge.target.cast::<PackageObject>() };
                edges.push(((*edge.name).to_owned(), pkg_ptr_id(target_pkg)));
                enqueue(target_pkg, &mut visited, &mut queue);
            }
        }

        nodes.push(MountedPackageNode {
            id,
            name,
            lang_name,
            interface_bytes,
            edges,
        });
    }

    let direct_mounts: Vec<(String, u64)> = mounts
        .iter()
        .map(|(alias, pkg)| (alias.clone(), pkg_ptr_id(*pkg)))
        .collect();

    let request = CompilerRequest::Compile(DynamicCompileRequest {
        package_name: "user".to_owned(),
        files,
        nodes,
        direct_mounts,
        macros,
    });
    let (scion, macro_step) = match ask_compiler(w, hooks, &request) {
        ScionCompileResponse::Ok(scion) => (Some(*scion), None),
        ScionCompileResponse::Macros(step) => (
            step.package.map(|package| *package),
            Some([step.program, step.requests]),
        ),
        ScionCompileResponse::Err(diags) => {
            return Err(diags.into_iter().map(Into::into).collect());
        }
        ScionCompileResponse::Tree(_) => {
            return Err(vec![CompileDiagnostic::error(
                "E_COMPILER_DECODE",
                "the compiler answered another question",
            )]);
        }
    };
    Ok(Artifact {
        scion,
        macro_step,
        mounts,
    })
}

fn ask_compiler(
    w: &mut OSWorker,
    hooks: CompilerHooks,
    request: &CompilerRequest,
) -> ScionCompileResponse {
    // Compilation touches no GC heap values; enter `IN_NATIVE` so peer workers
    // can run STW GC freely, and switch onto the worker's 8 MiB thread/scheduler
    // stack so deep compiler recursion cannot overflow the 256 KiB task stack.
    let worker_ptr: *mut OSWorker = ptr::from_mut(w);
    let mut call = CompileCall {
        compile: hooks.compile,
        request: ptr::from_ref(request),
        response: None,
    };
    w.in_native(|| {
        // SAFETY: `worker_ptr` is the currently running worker, `call` outlives
        // the call, and `run_compile_on_thread_stack` catches panics so it never
        // unwinds across the stack-switch boundary.
        unsafe {
            bex2_scheduler::call_on_thread_stack(
                worker_ptr,
                run_compile_on_thread_stack,
                (&raw mut call).cast(),
            );
        }
    });
    call.response
        .expect("run_compile_on_thread_stack populates response")
}

/// `reflect.Package._macro_step(artifact) -> string[]? throws never`.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_13__umacro_ustep")]
pub unsafe extern "C" fn reflect_package_macro_step(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    // SAFETY: the argument is live, and nothing else uses its payload during the call.
    let step = artifact_of(unsafe { arg_at(argv, 0) })
        .and_then(|artifact| unsafe { artifact.as_ref() }.as_ref()?.macro_step.clone());
    let value = step.map_or(Value::NULL, |step| {
        let mark = w.root_mark();
        let array = w.alloc_array_val(step.len(), w.sentinels().string_type);
        let r_array = w.push_root(array);
        for text in step {
            let text = w.alloc_string_val(&text);
            unsafe { array_push(w, w.get_root(r_array), text) };
        }
        let array = w.get_root(r_array);
        w.pop_roots_to(mark);
        array
    });
    if !out.is_null() {
        unsafe { *out = value };
    }
}

/// `baml.ast._code_tree(question) -> string? throws never`. Completes synchronously.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_ast_12__ucode_utree")]
pub unsafe extern "C" fn ast_code_tree(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let question = unsafe { read_str(arg_at(argv, 0)) }.map(str::to_owned);
    let hooks = *lock(&COMPILER);
    let mut tree = None;
    if let Some((question, hooks)) = question.zip(hooks) {
        match ask_compiler(w, hooks, &CompilerRequest::Tree(question)) {
            ScionCompileResponse::Tree(answer) => tree = Some(answer),
            // A web page can leave the compiler out.
            ScionCompileResponse::Err(errors)
                if errors.iter().any(|error| error.code == "E_RUNTIME_COMPILER_UNAVAILABLE") => {}
            _ => {
                throw_user_panic(w, "baml.ast: the compiler failed to read the code");
                return ptr::null_mut();
            }
        }
    }
    let value = tree.map_or(Value::NULL, |tree| w.alloc_string_val(&tree));
    unsafe { baml_native_rt_set_async_fast_result(worker, &raw const value) }
}

// ============================================================================
// `_finish`
// ============================================================================

use init_driver::{InitCleanup, InitId, spawn_init, take_init_outcome};

enum Phase {
    Start,
    Instantiating,
    Settled,
    Initializing(InitId),
    Done,
}

#[derive(Default)]
struct Shared {
    instantiated: Option<Result<(), String>>,
    /// Held while async WASM `instantiate_scion` is in flight so cancelling
    /// `_finish` defers releasing the `PackageArena` and table/site guards
    /// until the host instantiation settles.
    pending_prepared: Option<(PreparedScion, Arc<AtomicBool>)>,
    init_done: bool,
    cancelled: bool,
    waker: Option<usize>,
    /// Cleanup metadata captured when `Phase::Initializing` starts so a dropped
    /// `_finish` future cancels `$init` and rolls back the staged package.
    cleanup_program: Option<usize>,
    cleanup_pkg_id: u32,
    init_cleanup: InitCleanup,
}

impl Shared {
    fn run_cancel_cleanup(&mut self) {
        self.init_cleanup.cancel();
        if let Some(prog_addr) = self.cleanup_program.take() {
            // SAFETY: `static_program` lives for the runtime's lifetime.
            let prog =
                unsafe { &*(prog_addr as *const crate::static_materialize::MaterializedProgram) };
            prog.dynamic_packages()
                .rollback_package(self.cleanup_pkg_id);
        }
    }

    fn wake(&mut self) {
        if let Some(w) = self.waker.take() {
            unsafe { baml_native_rt_waker_wake(w as *const c_void) };
        }
    }

    fn set_waker(&mut self, waker: *const c_void) {
        if let Some(old) = self.waker.take() {
            unsafe { baml_native_rt_waker_drop(old as *const c_void) };
        }
        self.waker = Some(unsafe { baml_native_rt_waker_clone(waker) } as usize);
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(old) = self.waker.take() {
            unsafe { baml_native_rt_waker_drop(old as *const c_void) };
        }
    }
}

struct FinishOp {
    phase: Phase,
    scion: Scion,
    mounts: Vec<(String, ThinPtr<PackageObject>)>,
    shared: Arc<Mutex<Shared>>,
    package: Option<ThinPtr<PackageObject>>,
    package_id: u32,
}

/// `reflect.Package._finish(artifact, packages) -> Package throws unknown`.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_8__ufinish")]
pub unsafe extern "C" fn reflect_package_finish(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let artifact_val = unsafe { arg_at(argv, 0) };
    let packages_val = unsafe { arg_at(argv, 1) };
    let mark = w.root_mark();
    let r_artifact = w.push_root(artifact_val);
    let pins = read_package_map(w, packages_val);
    let artifact_val = w.get_root(r_artifact);
    w.pop_roots_to(mark);
    let Some(pins) = pins else {
        return ptr::null_mut();
    };
    let Some(Artifact {
        scion: Some(scion),
        mounts,
        ..
    }) = take_artifact(artifact_val)
    else {
        throw_invalid_argument(
            w,
            "reflect.Package._finish: the artifact is not a CompileArtifact or was already used",
        );
        return ptr::null_mut();
    };
    let mut expected: Vec<(String, u64)> = mounts
        .iter()
        .map(|(a, p)| (a.clone(), pkg_ptr_id(*p)))
        .collect();
    let mut got: Vec<(String, u64)> = pins
        .iter()
        .map(|(a, p)| (a.clone(), pkg_ptr_id(*p)))
        .collect();
    expected.sort();
    got.sort();
    if expected != got {
        throw_invalid_argument(
            w,
            "reflect.Package._finish: packages differ from the ones the artifact was compiled \
             against",
        );
        return ptr::null_mut();
    }
    let op = Box::new(FinishOp {
        phase: Phase::Start,
        scion,
        mounts,
        shared: Arc::new(Mutex::new(Shared::default())),
        package: None,
        package_id: 0,
    });
    unsafe {
        baml_native_rt_async_start(worker, Box::into_raw(op).cast(), finish_poll, finish_drop)
    }
}

unsafe extern "C" fn finish_drop(fut: *mut c_void) {
    if !fut.is_null() {
        let op = unsafe { Box::from_raw(fut.cast::<FinishOp>()) };
        match op.phase {
            Phase::Instantiating => {
                let mut s = lock(&op.shared);
                s.cancelled = true;
                if s.instantiated.take().is_some() {
                    s.pending_prepared = None;
                }
            }
            Phase::Initializing(_) => {
                let mut s = lock(&op.shared);
                s.cancelled = true;
                s.run_cancel_cleanup();
            }
            Phase::Start | Phase::Settled | Phase::Done => {}
        }
        drop(op);
    }
}

fn init_entry_to_fn(init_entry: Option<u64>) -> Option<ProgramInitFn> {
    init_entry.and_then(|addr| {
        let raw = usize::try_from(addr).ok()?;
        if raw == 0 {
            return None;
        }
        // SAFETY: `init_entry` is either a valid native function address or a
        // valid WASM indirect table index matching the target's init convention.
        Some(unsafe { std::mem::transmute::<usize, ProgramInitFn>(raw) })
    })
}

fn commit_and_start_init(
    w: &mut OSWorker,
    op: &mut FinishOp,
    waker: *const c_void,
    prepared: PreparedScion,
    committed_flag: Option<&Arc<AtomicBool>>,
) -> Result<(), u64> {
    let init = init_entry_to_fn(prepared.init_entry);
    if init.is_some() && !init_driver::supports_init(w) {
        drop(prepared);
        throw_user_panic(
            w,
            "reflect.Package._finish: running package init needs the stackless runtime",
        );
        return Err(NATIVE_ASYNC_THREW);
    }
    let staged = init.is_some();
    let grafted = match unsafe { commit_prepared_scion(w, prepared, staged) } {
        Ok(g) => g,
        Err(e) => {
            throw_user_panic(
                w,
                &format!("reflect.Package._finish: committing the package: {e}"),
            );
            return Err(NATIVE_ASYNC_THREW);
        }
    };
    if let Some(flag) = committed_flag {
        flag.store(true, Ordering::Release);
    }
    let Some(&pkg) = grafted.packages.first() else {
        throw_user_panic(w, "reflect.Package._finish: scion defines no packages");
        return Err(NATIVE_ASYNC_THREW);
    };
    op.package = Some(pkg);
    op.package_id = grafted.package_id;

    match init {
        Some(init_fn) => {
            {
                let mut s = lock(&op.shared);
                s.cleanup_program = program_of(w).map(|p| std::ptr::from_ref(p) as usize);
                s.cleanup_pkg_id = grafted.package_id;
            }
            match unsafe { spawn_init(w, init_fn, &op.shared, waker) } {
                SpawnInitResult::Spawned(id) => {
                    op.phase = Phase::Initializing(id);
                    Ok(())
                }
                SpawnInitResult::Unsupported => {
                    {
                        let mut s = lock(&op.shared);
                        s.cleanup_program = None;
                    }
                    if let Some(program) = program_of(w) {
                        program
                            .dynamic_packages()
                            .rollback_package(grafted.package_id);
                        w.ext.virtual_cache.clear();
                    }
                    throw_user_panic(
                        w,
                        "reflect.Package._finish: running package init needs an active scheduler",
                    );
                    Err(NATIVE_ASYNC_THREW)
                }
                SpawnInitResult::ExceptionThrown => {
                    {
                        let mut s = lock(&op.shared);
                        s.cleanup_program = None;
                    }
                    if let Some(program) = program_of(w) {
                        program
                            .dynamic_packages()
                            .rollback_package(grafted.package_id);
                        w.ext.virtual_cache.clear();
                    }
                    if !w.has_exception() {
                        throw_user_panic(
                            w,
                            "reflect.Package._finish: failed to spawn package initializer",
                        );
                    }
                    Err(NATIVE_ASYNC_THREW)
                }
            }
        }
        None => {
            op.phase = Phase::Done;
            Ok(())
        }
    }
}

unsafe extern "C" fn finish_poll(
    fut: *mut c_void,
    waker: *const c_void,
    worker: *mut OSWorker,
    out: *mut Value,
) -> u64 {
    let op = unsafe { &mut *fut.cast::<FinishOp>() };
    let w = unsafe { &mut *worker };
    loop {
        match op.phase {
            Phase::Start => {
                let direct_mounts: Vec<(String, ThinPtr<Object>)> = op
                    .mounts
                    .iter()
                    .map(|(alias, pkg)| (alias.clone(), unsafe { pkg.cast::<Object>() }))
                    .collect();

                match &op.scion.code {
                    ScionCode::Native { .. } => {
                        let prepared = match unsafe {
                            prepare_scion(w, &op.scion, &direct_mounts, None)
                        } {
                            Ok(p) => p,
                            Err(e) => {
                                throw_user_panic(
                                    w,
                                    &format!("reflect.Package._finish: grafting the package: {e}"),
                                );
                                return NATIVE_ASYNC_THREW;
                            }
                        };
                        if let Err(rc) = commit_and_start_init(w, op, waker, prepared, None) {
                            return rc;
                        }
                    }
                    ScionCode::Wasm { wasm_bytes, .. } => {
                        let Some(host) = module_host() else {
                            throw_user_panic(
                                w,
                                "reflect.Package._finish: no module host is installed",
                            );
                            return NATIVE_ASYNC_THREW;
                        };
                        let committed = Arc::new(AtomicBool::new(false));
                        let mut reserve_cb = |table_len: u32, site_table: &[u8]| {
                            reserve_wasm_scion_code(&host, &committed, table_len, site_table)
                        };
                        let prepared = match unsafe {
                            prepare_scion(
                                w,
                                &op.scion,
                                &direct_mounts,
                                Some(&mut reserve_cb),
                            )
                        } {
                            Ok(p) => p,
                            Err(e) => {
                                throw_user_panic(
                                    w,
                                    &format!("reflect.Package._finish: grafting the package: {e}"),
                                );
                                return NATIVE_ASYNC_THREW;
                            }
                        };
                        let (Ok(ro_base), Ok(data_base)) = (
                            u32::try_from(prepared.ro_base),
                            u32::try_from(prepared.data_base),
                        ) else {
                            drop(prepared);
                            throw_user_panic(
                                w,
                                "reflect.Package._finish: scion arena address exceeds 32-bit wasm32 range",
                            );
                            return NATIVE_ASYNC_THREW;
                        };
                        let table_base = prepared.wasm_table_base;
                        let site_base = prepared.wasm_site_base;
                        {
                            let mut s = lock(&op.shared);
                            s.set_waker(waker);
                            s.pending_prepared = Some((prepared, committed));
                        }
                        op.phase = Phase::Instantiating;
                        let shared = Arc::clone(&op.shared);
                        host.instantiate_scion(
                            wasm_bytes,
                            ro_base,
                            data_base,
                            table_base,
                            site_base,
                            Box::new(move |result| {
                                let mut s = lock(&shared);
                                if s.cancelled {
                                    s.pending_prepared = None;
                                } else {
                                    s.instantiated = Some(result);
                                    s.wake();
                                }
                            }),
                        );
                    }
                }
            }
            Phase::Instantiating => {
                let (result, pending) = {
                    let mut s = lock(&op.shared);
                    let Some(r) = s.instantiated.take() else {
                        s.set_waker(waker);
                        return NATIVE_ASYNC_WAIT;
                    };
                    (r, s.pending_prepared.take())
                };
                op.phase = Phase::Settled;
                let Some((prepared, committed)) = pending else {
                    throw_user_panic(
                        w,
                        "reflect.Package._finish: missing prepared scion after instantiate",
                    );
                    return NATIVE_ASYNC_THREW;
                };
                if let Err(e) = result {
                    drop(prepared);
                    throw_user_panic(
                        w,
                        &format!("reflect.Package._finish: instantiating the package: {e}"),
                    );
                    return NATIVE_ASYNC_THREW;
                }
                if let Err(rc) = commit_and_start_init(w, op, waker, prepared, Some(&committed)) {
                    return rc;
                }
            }
            Phase::Settled => {
                throw_user_panic(
                    w,
                    "reflect.Package._finish: polled after settled instantiation error",
                );
                return NATIVE_ASYNC_THREW;
            }
            Phase::Initializing(id) => {
                {
                    let mut s = lock(&op.shared);
                    if !s.init_done {
                        s.set_waker(waker);
                        return NATIVE_ASYNC_WAIT;
                    }
                }
                match take_init_outcome(w, id) {
                    InitOutcome::Pending => return NATIVE_ASYNC_WAIT,
                    InitOutcome::Threw(value, context) => {
                        if let Some(program) = program_of(w) {
                            program.dynamic_packages().rollback_package(op.package_id);
                            w.ext.virtual_cache.clear();
                        }
                        op.phase = Phase::Done;
                        w.rethrow_exception(value, context);
                        return NATIVE_ASYNC_THREW;
                    }
                    InitOutcome::Cancelled => {
                        if let Some(program) = program_of(w) {
                            program.dynamic_packages().rollback_package(op.package_id);
                            w.ext.virtual_cache.clear();
                        }
                        op.phase = Phase::Done;
                        let (exc, ctx) = w.build_panic_with_cause(
                            bex2_abi::RtPanic::Cancelled("task cancelled"),
                            Value::NULL,
                        );
                        w.rethrow_exception(exc, ctx);
                        return NATIVE_ASYNC_THREW;
                    }
                    InitOutcome::Failed => {
                        if let Some(program) = program_of(w) {
                            program.dynamic_packages().rollback_package(op.package_id);
                            w.ext.virtual_cache.clear();
                        }
                        op.phase = Phase::Done;
                        if !w.has_exception() {
                            throw_user_panic(
                                w,
                                "reflect.Package._finish: package initializer failed to start",
                            );
                        }
                        return NATIVE_ASYNC_THREW;
                    }
                    InitOutcome::Ok => {
                        if let (Some(program), Some(pkg)) = (program_of(w), op.package) {
                            program
                                .dynamic_packages()
                                .publish_package(op.package_id, pkg);
                        }
                        op.phase = Phase::Done;
                    }
                }
            }
            Phase::Done => {
                let pkg = op.package.expect("a finished load has a package");
                let val = alloc_package_val(w, pkg);
                if !out.is_null() {
                    unsafe { *out = val };
                }
                return NATIVE_ASYNC_DONE;
            }
        }
    }
}

enum InitOutcome {
    Pending,
    Ok,
    #[cfg_attr(stackless, allow(dead_code))]
    Cancelled,
    Threw(Value, Value),
    #[cfg_attr(stackless, allow(dead_code))]
    Failed,
}

#[cfg_attr(stackless, allow(dead_code))]
enum SpawnInitResult<Id> {
    Spawned(Id),
    Unsupported,
    ExceptionThrown,
}

#[cfg(stackless)]
mod init_driver {
    use std::{
        ffi::c_void,
        sync::{Arc, Mutex},
    };

    use bex2_abi::{OSWorker, ProgramInitFn};
    use bex2_scheduler::RootTaskOutcome;

    use super::{InitOutcome, Shared, SpawnInitResult, lock};

    pub(super) type InitId = bex2_scheduler::RootTaskId;

    #[derive(Default)]
    pub(super) struct InitCleanup {
        init_id: Option<InitId>,
        scheduler: Option<usize>,
    }

    impl InitCleanup {
        pub(super) fn cancel(&mut self) {
            if let (Some(sched_addr), Some(id)) = (self.scheduler.take(), self.init_id.take()) {
                // SAFETY: scheduler lives for the runtime's lifetime.
                let sched = unsafe { &*(sched_addr as *const bex2_scheduler::Scheduler) };
                sched.cancel_root_task(id);
            }
        }
    }

    pub(super) fn supports_init(w: &OSWorker) -> bool {
        bex2_scheduler::Scheduler::from_worker(w).is_some()
    }

    pub(super) unsafe fn spawn_init(
        w: &mut OSWorker,
        init: ProgramInitFn,
        shared: &Arc<Mutex<Shared>>,
        waker: *const c_void,
    ) -> SpawnInitResult<InitId> {
        let Some(scheduler) = bex2_scheduler::Scheduler::from_worker(w) else {
            return SpawnInitResult::Unsupported;
        };
        {
            let mut s = lock(shared);
            s.set_waker(waker);
            s.init_cleanup.scheduler = Some(std::ptr::from_ref(scheduler) as usize);
        }
        let shared_cb = Arc::clone(shared);
        let on_done = Box::new(move || {
            let mut s = lock(&shared_cb);
            s.init_done = true;
            if s.cancelled {
                s.run_cancel_cleanup();
            } else {
                s.wake();
            }
        });
        #[cfg(target_family = "wasm")]
        let id = unsafe {
            scheduler.spawn_package_init_trampoline(
                std::mem::transmute::<ProgramInitFn, bex2_abi::TrampolineFn>(init),
                on_done,
            )
        };
        #[cfg(not(target_family = "wasm"))]
        let id = unsafe { scheduler.spawn_package_init(init, on_done) };
        {
            let mut s = lock(shared);
            s.init_cleanup.init_id = Some(id);
            if s.cancelled && s.init_done {
                s.run_cancel_cleanup();
            }
        }
        SpawnInitResult::Spawned(id)
    }

    pub(super) fn take_init_outcome(w: &OSWorker, id: InitId) -> InitOutcome {
        let Some(scheduler) = bex2_scheduler::Scheduler::from_worker(w) else {
            return InitOutcome::Pending;
        };
        match scheduler.take_root_outcome(id) {
            None | Some(RootTaskOutcome::Pending) => InitOutcome::Pending,
            Some(RootTaskOutcome::Returned(_)) => InitOutcome::Ok,
            Some(RootTaskOutcome::Threw { value, context }) => InitOutcome::Threw(value, context),
        }
    }
}

#[cfg(not(stackless))]
mod init_driver {
    use std::{
        ffi::c_void,
        sync::{Arc, Mutex},
    };

    use bex2_abi::{OSWorker, ProgramInitFn};
    use bex2_scheduler::{BexScheduler, StackfulInitOutcome};

    use super::{InitOutcome, Shared, SpawnInitResult, lock};

    pub(super) type InitId = u64;

    #[derive(Default)]
    pub(super) struct InitCleanup {
        pin_id: Option<u64>,
        task_handle: u64,
        scheduler: Option<usize>,
    }

    impl InitCleanup {
        pub(super) fn cancel(&mut self) {
            if let (Some(sched_addr), Some(pin_id)) = (self.scheduler.take(), self.pin_id.take()) {
                // SAFETY: scheduler lives for the runtime's lifetime.
                let sched = unsafe { &*(sched_addr as *const BexScheduler) };
                if self.task_handle != 0 {
                    sched.cancel_task(self.task_handle);
                }
                sched.release_package_init_pin(pin_id);
            }
        }
    }

    pub(super) fn supports_init(w: &OSWorker) -> bool {
        BexScheduler::from_worker(w).is_some()
    }

    pub(super) unsafe fn spawn_init(
        w: &mut OSWorker,
        init: ProgramInitFn,
        shared: &Arc<Mutex<Shared>>,
        waker: *const c_void,
    ) -> SpawnInitResult<InitId> {
        let Some(sched_ref) = BexScheduler::from_worker(w) else {
            return SpawnInitResult::Unsupported;
        };
        let sched_ptr = std::ptr::from_ref(sched_ref);
        {
            let mut s = lock(shared);
            s.set_waker(waker);
            s.init_cleanup.scheduler = Some(sched_ptr as usize);
        }
        let shared_cb = Arc::clone(shared);
        let on_done = Box::new(move || {
            let mut s = lock(&shared_cb);
            s.init_done = true;
            if s.cancelled {
                s.run_cancel_cleanup();
            } else {
                s.wake();
            }
        });
        // SAFETY: `sched_ptr` points to the live `BexScheduler` owning `w`.
        let Some((pin_id, task_handle)) =
            (unsafe { (*sched_ptr).spawn_package_init_stackful(w, init, on_done) })
        else {
            let mut s = lock(shared);
            s.init_cleanup.scheduler = None;
            return SpawnInitResult::ExceptionThrown;
        };
        {
            let mut s = lock(shared);
            s.init_cleanup.pin_id = Some(pin_id);
            s.init_cleanup.task_handle = task_handle;
            if s.cancelled && s.init_done {
                s.run_cancel_cleanup();
            }
        }
        SpawnInitResult::Spawned(pin_id)
    }

    pub(super) fn take_init_outcome(w: &OSWorker, id: InitId) -> InitOutcome {
        let Some(scheduler) = BexScheduler::from_worker(w) else {
            return InitOutcome::Pending;
        };
        // SAFETY: `finish_poll` runs on live worker `w` in `SAFEPOINT_RUNNING`.
        match unsafe { scheduler.take_package_init_outcome_stackful(w, id) } {
            StackfulInitOutcome::Pending => InitOutcome::Pending,
            StackfulInitOutcome::Ok => InitOutcome::Ok,
            StackfulInitOutcome::Cancelled => InitOutcome::Cancelled,
            StackfulInitOutcome::Threw { value, context } => InitOutcome::Threw(value, context),
            StackfulInitOutcome::Failed => InitOutcome::Failed,
        }
    }
}

// ============================================================================
// Wasm module host
// ============================================================================

/// Operation ids of instantiations the runtime starts. They are at or above
/// `0x8000_0000`, the range `baml_native_rt::host` routes to the foreign
/// completion handler.
pub const FOREIGN_OP_BASE: u32 = 0x8000_0000;

static PENDING: Mutex<Vec<(u32, InstantiateDone)>> = Mutex::new(Vec::new());
static NEXT_OP: Mutex<u32> = Mutex::new(FOREIGN_OP_BASE);

/// Registers a completion callback for an instantiation and returns its
/// operation id; [`complete_foreign`] with that id runs it.
pub fn start_foreign_op(done: InstantiateDone) -> u32 {
    let mut next = lock(&NEXT_OP);
    let op = *next;
    *next = if op == u32::MAX {
        FOREIGN_OP_BASE
    } else {
        op + 1
    };
    lock(&PENDING).push((op, done));
    op
}

/// The completion of an instantiation the runtime started.
///
/// `status == 1` (`End`) indicates `WebAssembly.instantiate` succeeded; any
/// other status carries a UTF-8 error message. Unknown ids are ignored.
///
/// # Safety
///
/// Caller must only pass `status == 1` after the dynamic WASM module has
/// finished instantiating its element segment into `__indirect_function_table`.
pub unsafe fn complete_foreign(op: u32, status: u32, data: &[u8]) {
    let done = {
        let mut pending = lock(&PENDING);
        let Some(i) = pending.iter().position(|(id, _)| *id == op) else {
            return;
        };
        pending.swap_remove(i).1
    };
    let result = match status {
        1 => Ok(()),
        _ => Err(String::from_utf8_lossy(data).into_owned()),
    };
    done(result);
}

#[cfg(target_family = "wasm")]
pub mod wasm_host {
    //! The [`ModuleHost`] of the wasm runtime.

    use super::{InstantiateDone, ModuleHost, start_foreign_op};

    #[link(wasm_import_module = "baml_host")]
    unsafe extern "C" {
        /// Starts instantiating the relocatable scion `.wasm` module
        /// `bytes_ptr[..bytes_len]` against the runtime instance with the four
        /// immutable base globals; completes `op` (see `complete_foreign`).
        fn instantiate(
            op: u32,
            bytes_ptr: *const u8,
            bytes_len: usize,
            ro_base: u32,
            data_base: u32,
            table_base: u32,
            site_base: u32,
        );
        /// Grows the runtime's function table by `delta` null slots and
        /// returns the previous length, or -1.
        fn table_grow(delta: u32) -> i32;
    }

    /// Instantiates relocatable WASM scions through the `baml_host` imports.
    pub struct WasmModuleHost;

    impl ModuleHost for WasmModuleHost {
        fn grow_table(&self, n: u32) -> Result<u32, String> {
            // SAFETY: host import.
            let old = unsafe { table_grow(n) };
            u32::try_from(old).map_err(|_| "the host could not grow the table".to_owned())
        }

        fn instantiate_scion(
            &self,
            wasm_bytes: &[u8],
            ro_base: u32,
            data_base: u32,
            table_base: u32,
            site_base: u32,
            done: InstantiateDone,
        ) {
            let op = start_foreign_op(done);
            // SAFETY: the host copies `wasm_bytes` synchronously before returning.
            unsafe {
                instantiate(
                    op,
                    wasm_bytes.as_ptr(),
                    wasm_bytes.len(),
                    ro_base,
                    data_base,
                    table_base,
                    site_base,
                );
            }
        }
    }
}

#[cfg(test)]
mod identity_reclaim_tests {
    use super::*;

    #[test]
    fn id_space_coalesces_and_reclaims_ranges() {
        let mut space = IdSpace::new();
        space.reset(10);
        let a = space.alloc(3).unwrap();
        let b = space.alloc(2).unwrap();
        let c = space.alloc(4).unwrap();
        assert_eq!((a, b, c), (10, 13, 15));
        // Release middle and tail; tail shrinks `next`, middle is reused cleanly.
        space.release(b, 2);
        space.release(c, 4);
        assert_eq!(space.next, 13);
        assert!(space.free.is_empty());
        // Release head while keeping a later live range.
        let d = space.alloc(5).unwrap();
        assert_eq!(d, 13);
        space.release(a, 3);
        assert_eq!(space.alloc(3), Some(10));
    }
}
