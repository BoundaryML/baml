//! Typed runtime panic, error, and `baml.errors.Context` construction API.
//!
//! Raw-string exceptions are unrepresentable at compile time: all runtime
//! faults enter through [`OSWorker::throw_panic`], [`OSWorker::throw_error`],
//! [`OSWorker::raise_exception`], or [`OSWorker::rethrow_exception`], each of
//! which guarantees a typed `InstanceObject` (with `IS_PANIC` set automatically
//! via `ClassKind::PANIC`) and a non-null `baml.errors.Context`.

use std::{
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicPtr, Ordering},
    },
};

use baml_type::RealizedTy;
#[cfg(not(target_arch = "wasm32"))]
use bex2_heap::{AnchorSegment, WORD_SIZE};
use bex2_heap_types::{ClassObject, Object, ObjectLayout, ThinPtr, TypeHead, Value};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{
    abi::{CompiledFnSymbol, TAG_OBJ_ARRAY, instance_slots_ptr, value_as_raw_ptr, value_layout},
    static_meta::WellKnownClass,
    worker::OSWorker,
};

pub type SymbolResolverFn = fn(usize) -> Option<String>;

static SYMBOL_RESOLVER: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// Immutable, `start_pc`-sorted table of compiled BAML function ranges published
/// once via a single `AtomicPtr` swap so readers (including fatal signal handlers)
/// perform zero allocations, zero locks, and zero dynamic-loader calls.
struct FnSymbolTable {
    ptr: *const CompiledFnSymbol,
    len: usize,
}

static FN_SYMBOL_TABLE: AtomicPtr<FnSymbolTable> = AtomicPtr::new(ptr::null_mut());
static FN_SYMBOL_REG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct DebugFrameEntry {
    pub file: u32,
    pub line: u32,
    pub function_name: u32,
}

/// Slice `[start .. start + len)` into a debug table's `frames`, ordered
/// outermost-first (enclosing compiled function, followed by each inlined callee).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct DebugFrameChain {
    pub start: u32,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct PcRangeDebug {
    pub start_off: u32,
    pub end_off: u32,
    pub chain_idx: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct NativeFnDebug {
    pub default_chain: u32,
    /// Sorted, non-overlapping `[start_off, end_off)` ranges relative to function `start_pc`.
    pub ranges: Vec<PcRangeDebug>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct NativeDebugInfo {
    pub strings: Vec<String>,
    pub frames: Vec<DebugFrameEntry>,
    pub chains: Vec<DebugFrameChain>,
    pub funcs: Vec<NativeFnDebug>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct WasmDebugInfo {
    pub strings: Vec<String>,
    pub frames: Vec<DebugFrameEntry>,
    pub chains: Vec<DebugFrameChain>,
    /// Indexed by module-local site index (`global_site_id - site_base`);
    /// `u32::MAX` means no debug chain for that site.
    pub site_chains: Vec<u32>,
}

/// One module's debug info. It is only read to capture a stack trace, so it is
/// decoded the first time one is, not when the program starts.
#[cfg(not(target_arch = "wasm32"))]
struct RegisteredNativeDebug {
    entries: &'static [CompiledFnSymbol],
    debug_bytes: &'static [u8],
    decoded: std::sync::OnceLock<DecodedNativeDebug>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct DecodedNativeDebug {
    strings: Vec<String>,
    frames: Vec<DebugFrameEntry>,
    chains: Vec<DebugFrameChain>,
    /// Sorted by `start_pc`: `(start_pc, code_size, fn_debug)`.
    funcs: Vec<(usize, u32, NativeFnDebug)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl RegisteredNativeDebug {
    fn decoded(&self) -> &DecodedNativeDebug {
        self.decoded.get_or_init(|| {
            let Ok(info) = borsh::from_slice::<NativeDebugInfo>(self.debug_bytes) else {
                return DecodedNativeDebug::default();
            };
            let mut funcs: Vec<(usize, u32, NativeFnDebug)> = self
                .entries
                .iter()
                .zip(info.funcs)
                .filter_map(|(sym, fn_dbg)| {
                    let start = sym.start_pc.get();
                    (start != 0 && sym.code_size != 0).then_some((start, sym.code_size, fn_dbg))
                })
                .collect();
            funcs.sort_by_key(|(start, code_size, _)| (*start, std::cmp::Reverse(*code_size)));
            funcs.dedup_by_key(|(start, _, _)| *start);
            DecodedNativeDebug {
                strings: info.strings,
                frames: info.frames,
                chains: info.chains,
                funcs,
            }
        })
    }
}

struct RegisteredWasmDebug {
    site_base: u32,
    info: WasmDebugInfo,
}

#[cfg(not(target_arch = "wasm32"))]
static NATIVE_DEBUG_MODULES: Mutex<Vec<RegisteredNativeDebug>> = Mutex::new(Vec::new());
static WASM_DEBUG_MODULES: Mutex<Vec<RegisteredWasmDebug>> = Mutex::new(Vec::new());

#[cfg(not(target_arch = "wasm32"))]
pub fn register_native_debug_info(
    entries: &'static [CompiledFnSymbol],
    debug_bytes: &'static [u8],
) {
    if entries.is_empty() || debug_bytes.is_empty() {
        return;
    }
    let Ok(mut modules) = NATIVE_DEBUG_MODULES.lock() else {
        return;
    };
    if modules.iter().any(|m| std::ptr::eq(m.entries, entries)) {
        return;
    }
    modules.push(RegisteredNativeDebug {
        entries,
        debug_bytes,
        decoded: std::sync::OnceLock::new(),
    });
}

#[cfg(target_arch = "wasm32")]
pub fn register_native_debug_info(_entries: &[CompiledFnSymbol], _debug_bytes: &[u8]) {}

pub fn register_wasm_debug_info(site_base: u32, debug_bytes: &[u8]) {
    if site_base == 0 || debug_bytes.is_empty() {
        return;
    }
    let Ok(info) = borsh::from_slice::<WasmDebugInfo>(debug_bytes) else {
        return;
    };
    let Ok(mut modules) = WASM_DEBUG_MODULES.lock() else {
        return;
    };
    if let Some(existing) = modules.iter_mut().find(|m| m.site_base == site_base) {
        existing.info = info;
    } else {
        modules.push(RegisteredWasmDebug { site_base, info });
    }
}

fn expand_debug_chain(
    strings: &[String],
    frames: &[DebugFrameEntry],
    chains: &[DebugFrameChain],
    chain_idx: u32,
    out: &mut Vec<(String, i64, String)>,
) -> bool {
    if chain_idx == u32::MAX {
        return false;
    }
    let Some(chain) = chains.get(chain_idx as usize) else {
        return false;
    };
    let start = chain.start as usize;
    let end = start.saturating_add(chain.len as usize);
    let Some(slice) = frames.get(start..end) else {
        return false;
    };
    for entry in slice {
        let file = strings.get(entry.file as usize).map_or("", String::as_str);
        if file.starts_with("<builtin>/") {
            continue;
        }
        let function_name = strings
            .get(entry.function_name as usize)
            .map_or("", String::as_str);
        out.push((
            file.to_owned(),
            i64::from(entry.line),
            function_name.to_owned(),
        ));
    }
    true
}

fn innermost_debug_fn_name(
    strings: &[String],
    frames: &[DebugFrameEntry],
    chains: &[DebugFrameChain],
    chain_idx: u32,
) -> Option<String> {
    if chain_idx == u32::MAX {
        return None;
    }
    let chain = chains.get(chain_idx as usize)?;
    let start = chain.start as usize;
    let end = start.saturating_add(chain.len as usize);
    let slice = frames.get(start..end)?;
    let last = slice.last()?;
    let name = strings.get(last.function_name as usize)?;
    (!name.is_empty()).then(|| name.clone())
}

#[cfg(not(target_arch = "wasm32"))]
fn lookup_native_debug_frames(pc: usize, out: &mut Vec<(String, i64, String)>) -> bool {
    let Ok(modules) = NATIVE_DEBUG_MODULES.lock() else {
        return false;
    };
    if modules.is_empty() {
        return false;
    }
    let lookup_pc = pc.saturating_sub(1);
    for m in modules.iter().rev().map(RegisteredNativeDebug::decoded) {
        let idx = m.funcs.partition_point(|(start, _, _)| *start <= lookup_pc);
        if idx == 0 {
            continue;
        }
        let (start, code_size, fn_dbg) = &m.funcs[idx - 1];
        let Some(offset) = lookup_pc.checked_sub(*start) else {
            continue;
        };
        if offset >= *code_size as usize {
            continue;
        }
        let off32 = u32::try_from(offset).unwrap_or(u32::MAX);
        let r_idx = fn_dbg.ranges.partition_point(|r| r.start_off <= off32);
        let chain_idx = if r_idx > 0 && off32 < fn_dbg.ranges[r_idx - 1].end_off {
            fn_dbg.ranges[r_idx - 1].chain_idx
        } else {
            fn_dbg.default_chain
        };
        if expand_debug_chain(&m.strings, &m.frames, &m.chains, chain_idx, out) {
            return true;
        }
    }
    false
}

/// Resolves an innermost-first list of native return PCs into outermost-first
/// `(file, line, function_name)` frames, omitting `<builtin>/...` stdlib frames.
///
/// When `include_unmapped_symbols` is `false` (for task introspection), frames
/// without a non-empty user source file are omitted (matching VM `task_report`).
/// When `true` (for exception tracebacks), unmapped PCs fall back to symbol names.
#[cfg(not(target_arch = "wasm32"))]
pub fn resolve_native_return_pcs(
    pcs: &[usize],
    include_unmapped_symbols: bool,
) -> Vec<(String, i64, String)> {
    let mut frames = Vec::with_capacity(pcs.len());
    for &pc in pcs.iter().rev() {
        if !lookup_native_debug_frames(pc, &mut frames) && include_unmapped_symbols {
            let name = resolve_symbol(pc).unwrap_or_else(|| format!("0x{pc:016x}"));
            frames.push((String::new(), 0, name));
        }
    }
    if !include_unmapped_symbols {
        frames.retain(|(file, _, _)| !file.is_empty());
    }
    frames
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resolve_native_pc_function_name(pc: usize) -> Option<String> {
    if pc == 0 {
        return None;
    }
    let lookup_pc = pc.saturating_sub(1);
    if let Ok(modules) = NATIVE_DEBUG_MODULES.lock() {
        for m in modules.iter().rev().map(RegisteredNativeDebug::decoded) {
            let idx = m.funcs.partition_point(|(start, _, _)| *start <= lookup_pc);
            if idx == 0 {
                continue;
            }
            let (start, code_size, fn_dbg) = &m.funcs[idx - 1];
            let Some(offset) = lookup_pc.checked_sub(*start) else {
                continue;
            };
            if offset >= *code_size as usize {
                continue;
            }
            let off32 = u32::try_from(offset).unwrap_or(u32::MAX);
            let r_idx = fn_dbg.ranges.partition_point(|r| r.start_off <= off32);
            let chain_idx = if r_idx > 0 && off32 < fn_dbg.ranges[r_idx - 1].end_off {
                fn_dbg.ranges[r_idx - 1].chain_idx
            } else {
                fn_dbg.default_chain
            };
            if let Some(name) = innermost_debug_fn_name(&m.strings, &m.frames, &m.chains, chain_idx)
            {
                return Some(name);
            }
        }
    }
    if let Some((name_bytes, _)) = lookup_compiled_fn_symbol(lookup_pc) {
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

fn lookup_wasm_debug_frames(site_id: u32, out: &mut Vec<(String, i64, String)>) {
    let Ok(modules) = WASM_DEBUG_MODULES.lock() else {
        return;
    };
    for m in modules.iter().rev() {
        let Some(local) = site_id.checked_sub(m.site_base) else {
            continue;
        };
        let Some(&chain_idx) = m.info.site_chains.get(local as usize) else {
            continue;
        };
        let _ = expand_debug_chain(
            &m.info.strings,
            &m.info.frames,
            &m.info.chains,
            chain_idx,
            out,
        );
        return;
    }
}

pub fn resolve_wasm_site_ids(
    site_ids: &[u32],
    omit_empty_file: bool,
) -> Vec<(String, i64, String)> {
    let mut frames = Vec::with_capacity(site_ids.len());
    for &site_id in site_ids.iter().rev() {
        lookup_wasm_debug_frames(site_id, &mut frames);
    }
    if omit_empty_file {
        frames.retain(|(file, _, _)| !file.is_empty());
    }
    frames
}

pub fn resolve_wasm_site_function_name(site_id: u32) -> Option<String> {
    if site_id == 0 {
        return None;
    }
    let Ok(modules) = WASM_DEBUG_MODULES.lock() else {
        return None;
    };
    for m in modules.iter().rev() {
        let Some(local) = site_id.checked_sub(m.site_base) else {
            continue;
        };
        let Some(&chain_idx) = m.info.site_chains.get(local as usize) else {
            continue;
        };
        if let Some(name) =
            innermost_debug_fn_name(&m.info.strings, &m.info.frames, &m.info.chains, chain_idx)
        {
            return Some(name);
        }
    }
    None
}

/// Registers static `.rodata` [`CompiledFnSymbol`] entries (called at startup from
/// `baml_rt_register_fn_symbols`, outside signal context). Entries are copied,
/// merged with any previously registered entries, sorted by `start_pc`, and
/// published atomically for lock-free binary search during crashes and panics.
///
/// Re-registering an identical or already-present set of symbols is a no-op and
/// skips allocating/leaking a new table snapshot.
///
/// # Safety
///
/// For every entry in `entries` with `start_pc != 0`, `code_size != 0`,
/// `name_len != 0`, and `!name_ptr.is_null()`, `entry.name_ptr` must point to
/// `entry.name_len` valid UTF-8 bytes that remain valid for the entire lifetime
/// of the process (`'static`, e.g., static `.rodata` emitted by `baml_cranelift`).
pub unsafe fn register_compiled_fn_symbols(entries: &[CompiledFnSymbol]) {
    if entries.is_empty() {
        return;
    }
    let Ok(_guard) = FN_SYMBOL_REG_LOCK.lock() else {
        return;
    };

    let prev = FN_SYMBOL_TABLE.load(Ordering::Acquire);
    let prev_slice: &[CompiledFnSymbol] = if prev.is_null() {
        &[]
    } else {
        // SAFETY: previously published tables are leaked for the process lifetime.
        unsafe { std::slice::from_raw_parts((*prev).ptr, (*prev).len) }
    };

    let mut merged: Vec<CompiledFnSymbol> = Vec::with_capacity(prev_slice.len() + entries.len());
    merged.extend_from_slice(prev_slice);

    for &entry in entries {
        if entry.start_pc.get() != 0
            && entry.code_size != 0
            && entry.name_len != 0
            && !entry.name_ptr.is_null()
        {
            merged.push(entry);
        }
    }
    if merged.is_empty() {
        return;
    }

    // Use stable sort so existing `prev_slice` entries win ties deterministically.
    merged.sort_by_key(|e| (e.start_pc.get(), std::cmp::Reverse(e.code_size)));
    merged.dedup_by_key(|e| e.start_pc.get());

    // Skip leaking/publishing a duplicate snapshot when registration adds no
    // new or changed records (e.g. repeated embedded `run_packed_cli` sessions).
    let unchanged = !prev.is_null()
        && merged.len() == prev_slice.len()
        && merged.iter().zip(prev_slice.iter()).all(|(a, b)| {
            a.start_pc.get() == b.start_pc.get()
                && a.code_size == b.code_size
                && a.name_len == b.name_len
                && a.name_ptr.get() == b.name_ptr.get()
        });
    if unchanged {
        return;
    }

    // Leak the sorted table for the lifetime of the process so lock-free readers
    // (including async signal handlers) can dereference it without hazard pointers.
    let leaked: &'static [CompiledFnSymbol] = Box::leak(merged.into_boxed_slice());
    let header = Box::into_raw(Box::new(FnSymbolTable {
        ptr: leaked.as_ptr(),
        len: leaked.len(),
    }));
    FN_SYMBOL_TABLE.store(header, Ordering::Release);
}

/// Lock-free, zero-allocation, async-signal-safe lookup of `pc` in the registered
/// compiled BAML function symbol table. Returns `(utf8_name_bytes, offset_from_start)`.
#[inline]
pub fn lookup_compiled_fn_symbol(pc: usize) -> Option<(&'static [u8], usize)> {
    let header = FN_SYMBOL_TABLE.load(Ordering::Acquire);
    if header.is_null() {
        return None;
    }
    // SAFETY: `header` and its backing slice are leaked `'static` and immutable.
    let entries = unsafe { std::slice::from_raw_parts((*header).ptr, (*header).len) };
    let idx = entries.partition_point(|e| e.start_pc.get() <= pc);
    if idx == 0 {
        return None;
    }
    let entry = &entries[idx - 1];
    let start = entry.start_pc.get();
    let offset = pc.checked_sub(start)?;
    if offset >= entry.code_size as usize {
        return None;
    }
    // SAFETY: `entry.name_ptr` points to `'static` `.rodata` UTF-8 bytes of `name_len`.
    let name = unsafe { std::slice::from_raw_parts(entry.name_ptr.get(), entry.name_len as usize) };
    Some((name, offset))
}

/// Installs a default process-wide PC symbol fallback resolver only when the
/// host has not already registered one (never overrides host-configured naming
/// or redaction policies).
pub fn register_default_symbol_resolver(resolver: SymbolResolverFn) {
    let _ = SYMBOL_RESOLVER.compare_exchange(
        ptr::null_mut(),
        resolver as *mut (),
        Ordering::AcqRel,
        Ordering::Acquire,
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn resolve_symbol(pc: usize) -> Option<String> {
    let lookup_pc = pc.saturating_sub(1);
    if let Some((name_bytes, offset)) = lookup_compiled_fn_symbol(lookup_pc) {
        let name = String::from_utf8_lossy(name_bytes);
        return Some(format!("{name} + 0x{offset:x}"));
    }
    let raw = SYMBOL_RESOLVER.load(Ordering::Acquire);
    if raw.is_null() {
        return None;
    }
    // SAFETY: `SYMBOL_RESOLVER` is only populated via `register_symbol_resolver`.
    let f: SymbolResolverFn = unsafe { std::mem::transmute(raw) };
    f(pc)
}

/// Walks a single contiguous chain of compiled BAML frames starting at `(pc, fp)`
/// up to `stop_fp`, appending up to `max_frames` return PCs (innermost-first) to `pcs`.
///
/// # Safety
/// The caller must guarantee that `fp..stop_fp` is a live or STW-paused compiled
/// BAML frame-pointer chain preserving `[saved_fp, saved_lr]`.
#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn collect_compiled_segment_pcs(
    mut pc: usize,
    mut fp: usize,
    stop_fp: usize,
    max_frames: usize,
    pcs: &mut Vec<usize>,
) {
    const MAX_FRAME_STEP: usize = 16 * 1024 * 1024;
    while fp != 0 && fp != stop_fp && pcs.len() < max_frames {
        if (fp & (WORD_SIZE - 1)) != 0 || fp < 0x10000 {
            break;
        }
        if pc != 0 {
            pcs.push(pc);
        }
        // SAFETY: compiled BAML frames preserve frame pointers (`[saved_fp, saved_lr]`).
        let next_fp = unsafe { *(fp as *const usize) };
        let next_pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
        if next_fp == 0 || next_fp <= fp || next_fp.saturating_sub(fp) > MAX_FRAME_STEP {
            break;
        }
        fp = next_fp;
        pc = next_pc;
    }
}

/// Walks an `AnchorSegment` chain (the same frame-pointer chain used by
/// Stop-The-World GC root scanning) to collect up to `max_frames` return PCs
/// ordered from innermost frame to outermost caller.
///
/// # Safety
/// `anchor_head` must be null or point to a live (current-thread or STW-paused)
/// chain of stack-allocated [`AnchorSegment`] records.
#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn collect_compiled_return_pcs(
    anchor_head: *const AnchorSegment,
    max_frames: usize,
) -> Vec<usize> {
    let mut pcs = Vec::new();
    let mut seg = anchor_head;
    let mut seg_guard = 0usize;
    while !seg.is_null() && pcs.len() < max_frames && seg_guard < 64 {
        seg_guard += 1;
        // SAFETY: `anchor_head` links live stack-allocated `AnchorSegment` frames.
        let (stop_fp, pc, fp, prev) = unsafe {
            (
                (*seg).stop_fp.get(),
                (*seg).anchor_pc.get(),
                (*seg).anchor_fp.get(),
                (*seg).prev.get().cast_const(),
            )
        };
        unsafe { collect_compiled_segment_pcs(pc, fp, stop_fp, max_frames, &mut pcs) };
        seg = prev;
    }
    pcs
}

#[derive(Debug, Clone, Copy)]
pub enum RtPanic<'a> {
    DivisionByZero {
        dividend: Value,
    },
    IndexOutOfBounds {
        index: i64,
        length: i64,
    },
    InvalidFieldAccess {
        field_index: i64,
        field_count: i64,
    },
    MapKeyNotFound {
        key: &'a str,
    },
    StackOverflow(&'a str),
    AssertionFailed(&'a str),
    Unreachable(&'a str),
    Cancelled(&'a str),
    UserPanic(&'a str),
    Exit {
        code: i64,
    },
    AllocFailure(&'a str),
    HostUnavailable {
        resource: &'a str,
        message: &'a str,
    },
    NegativeBitShift(&'a str),
    SdkPanic(&'a str),
    HostContractViolation {
        message: &'a str,
        class_name: Option<&'a str>,
        language: Option<&'a str>,
    },
    Todo(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub enum RtError<'a> {
    InvalidArgument(&'a str),
    JsonParseError(&'a str),
    JsonDecodeError {
        message: &'a str,
        path: &'a str,
    },
    JsonSerializationError {
        message: &'a str,
        path: &'a str,
        reason: &'a str,
    },
}

/// Compact trap codes emitted by Cranelift and Wasm for cold `baml_rt_trap(worker, code, arg0, arg1)`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtTrap {
    /// `arg0 = dividend (i64)`, `arg1 = 0`.
    DivisionByZero = 0,
    /// `arg0 = shift_count (i64)`, `arg1 = 0`.
    NegativeBitShift = 1,
    /// `arg0 = index (i64)`, `arg1 = length (i64)`.
    IndexOutOfBounds = 2,
    /// `arg0 = 0`, `arg1 = 0`.
    Unreachable = 3,
}

impl RtTrap {
    #[inline]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::DivisionByZero),
            1 => Some(Self::NegativeBitShift),
            2 => Some(Self::IndexOutOfBounds),
            3 => Some(Self::Unreachable),
            _ => None,
        }
    }
}

/// Reads field slot `field_idx` of a `ClassObject` instance if it is an `InstanceObject`
/// with at least `field_idx + 1` fields.
///
/// # Safety
/// `val` must be a live value.
#[inline]
pub unsafe fn read_instance_field(val: Value, field_idx: usize) -> Option<Value> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let obj = val.as_ptr()?;
    let inst = unsafe { obj.cast::<bex2_heap_types::InstanceObject>().as_ref() };
    let cls_ref = unsafe { inst.class().as_ref() };
    if field_idx >= usize::from(*cls_ref.field_count()) {
        return None;
    }
    let base = usize::from(*cls_ref.type_args());
    let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(val)) };
    Some(unsafe { (*slots.add(base + field_idx)).get_relaxed() })
}

impl OSWorker {
    pub fn alloc_instance_with_fields(
        &mut self,
        cls: ThinPtr<ClassObject>,
        fields: &[Value],
    ) -> Value {
        let mark = self.root_mark();
        let mut rooted = [0usize; 3];
        debug_assert!(fields.len() <= rooted.len());
        for (i, &v) in fields.iter().enumerate() {
            rooted[i] = self.push_root(v);
        }
        let inst = unsafe { self.alloc_instance_val(cls) };
        let cls_ref = unsafe { cls.as_ref() };
        let base = usize::from(*cls_ref.type_args());
        let field_count = usize::from(*cls_ref.field_count());
        let raw = value_as_raw_ptr(inst);
        let slots = unsafe { instance_slots_ptr(raw) };
        let no_gc = self.no_gc();
        for (i, &r_idx) in rooted[..fields.len()].iter().enumerate() {
            if i < field_count {
                let v = self.get_root(r_idx);
                self.heap()
                    .store_slot(no_gc, unsafe { &*slots.add(base + i) }, v);
            }
        }
        self.pop_roots_to(mark);
        inst
    }

    pub fn alloc_well_known_with_fields(
        &mut self,
        kind: WellKnownClass,
        fields: &[Value],
    ) -> Value {
        let cls = self.runtime().resolve_or_synth_well_known(kind);
        self.alloc_instance_with_fields(cls, fields)
    }

    fn alloc_well_known_strs(&mut self, kind: WellKnownClass, fields: &[Option<&str>]) -> Value {
        let mark = self.root_mark();
        let mut rooted = [0usize; 3];
        debug_assert!(fields.len() <= rooted.len());
        for (i, opt) in fields.iter().enumerate() {
            let v = match opt {
                Some(s) => self.alloc_string_val(s),
                None => Value::NULL,
            };
            rooted[i] = self.push_root(v);
        }
        let mut vals = [Value::NULL; 3];
        for (i, &r_idx) in rooted[..fields.len()].iter().enumerate() {
            vals[i] = self.get_root(r_idx);
        }
        let inst = self.alloc_well_known_with_fields(kind, &vals[..fields.len()]);
        self.pop_roots_to(mark);
        inst
    }

    pub fn alloc_panic(&mut self, panic: RtPanic<'_>) -> Value {
        match panic {
            RtPanic::DivisionByZero { dividend } => {
                self.alloc_well_known_with_fields(WellKnownClass::DivisionByZero, &[dividend])
            }
            RtPanic::IndexOutOfBounds { index, length } => self.alloc_well_known_with_fields(
                WellKnownClass::IndexOutOfBounds,
                &[Value::int(index), Value::int(length)],
            ),
            RtPanic::InvalidFieldAccess {
                field_index,
                field_count,
            } => self.alloc_well_known_with_fields(
                WellKnownClass::InvalidFieldAccess,
                &[Value::int(field_index), Value::int(field_count)],
            ),
            RtPanic::MapKeyNotFound { key } => {
                self.alloc_well_known_strs(WellKnownClass::MapKeyNotFound, &[Some(key)])
            }
            RtPanic::StackOverflow(msg) => {
                self.alloc_well_known_strs(WellKnownClass::StackOverflow, &[Some(msg)])
            }
            RtPanic::AssertionFailed(msg) => {
                self.alloc_well_known_strs(WellKnownClass::AssertionFailed, &[Some(msg)])
            }
            RtPanic::Unreachable(msg) => {
                self.alloc_well_known_strs(WellKnownClass::Unreachable, &[Some(msg)])
            }
            RtPanic::Cancelled(msg) => {
                self.alloc_well_known_strs(WellKnownClass::Cancelled, &[Some(msg)])
            }
            RtPanic::UserPanic(msg) => {
                self.alloc_well_known_strs(WellKnownClass::UserPanic, &[Some(msg)])
            }
            RtPanic::Exit { code } => {
                self.alloc_well_known_with_fields(WellKnownClass::Exit, &[Value::int(code)])
            }
            RtPanic::AllocFailure(msg) => {
                self.alloc_well_known_strs(WellKnownClass::AllocFailure, &[Some(msg)])
            }
            RtPanic::HostUnavailable { resource, message } => self.alloc_well_known_strs(
                WellKnownClass::HostUnavailable,
                &[Some(resource), Some(message)],
            ),
            RtPanic::NegativeBitShift(msg) => {
                self.alloc_well_known_strs(WellKnownClass::NegativeBitShift, &[Some(msg)])
            }
            RtPanic::SdkPanic(msg) => {
                self.alloc_well_known_strs(WellKnownClass::SdkPanic, &[Some(msg)])
            }
            RtPanic::HostContractViolation {
                message,
                class_name,
                language,
            } => self.alloc_well_known_strs(
                WellKnownClass::HostContractViolation,
                &[Some(message), class_name, language],
            ),
            RtPanic::Todo(msg) => self.alloc_well_known_strs(WellKnownClass::Todo, &[Some(msg)]),
        }
    }

    pub fn alloc_error(&mut self, err: RtError<'_>) -> Value {
        match err {
            RtError::InvalidArgument(msg) => {
                self.alloc_well_known_strs(WellKnownClass::InvalidArgument, &[Some(msg)])
            }
            RtError::JsonParseError(msg) => {
                self.alloc_well_known_strs(WellKnownClass::JsonParseError, &[Some(msg)])
            }
            RtError::JsonDecodeError { message, path } => self.alloc_well_known_strs(
                WellKnownClass::JsonDecodeError,
                &[Some(message), Some(path)],
            ),
            RtError::JsonSerializationError {
                message,
                path,
                reason,
            } => self.alloc_well_known_strs(
                WellKnownClass::JsonSerializationError,
                &[Some(message), Some(path), Some(reason)],
            ),
        }
    }

    pub fn alloc_stack_trace_val(&mut self, captured_frames: &[(String, i64, String)]) -> Value {
        let mark = self.root_mark();
        let frames = if captured_frames.is_empty() {
            let frame_ty = if let Some(cls) = self
                .ext
                .runtime
                .well_known_class(WellKnownClass::StackFrame)
            {
                let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
                self.alloc_type(None, RealizedTy::Class(head, Box::new([])))
            } else {
                self.sentinels().unknown_type
            };
            self.alloc_array_val(0, frame_ty)
        } else {
            let cls = self
                .ext
                .runtime
                .resolve_or_synth_well_known(WellKnownClass::StackFrame);
            let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
            // `alloc_type` returns an interned immortal `TypeObject` (never moved or collected),
            // and `alloc_array` roots all inputs across its own allocations.
            let frame_ty = self.alloc_type(None, RealizedTy::Class(head, Box::new([])));

            let mut frame_roots = Vec::with_capacity(captured_frames.len());
            for (file, line, func_name) in captured_frames {
                let iter_mark = self.root_mark();
                let file_val = self.alloc_string_val(file);
                let r_file = self.push_root(file_val);
                let fn_val = self.alloc_string_val(func_name);
                let live_file = self.get_root(r_file);
                let frame_obj = self.alloc_well_known_with_fields(
                    WellKnownClass::StackFrame,
                    &[live_file, Value::int(*line), fn_val],
                );
                self.pop_roots_to(iter_mark);
                frame_roots.push(self.push_root(frame_obj));
            }
            let live_frames: Vec<Value> =
                frame_roots.into_iter().map(|r| self.get_root(r)).collect();
            let arr = self.alloc_array(frame_ty, &live_frames);
            unsafe { Value::object(TAG_OBJ_ARRAY, arr.cast::<Object>()) }
        };

        let st = self.alloc_well_known_with_fields(WellKnownClass::StackTrace, &[frames]);
        self.pop_roots_to(mark);
        st
    }

    pub fn build_error_context(&mut self, error: Value, cause: Value) -> Value {
        // Walk the live frame chain BEFORE allocating any GC objects so no
        // collection can occur while reading raw frame pointers.
        #[cfg(not(target_arch = "wasm32"))]
        let captured_frames: Vec<(String, i64, String)> = {
            let anchor_head = self.header.anchor_head.get().cast_const();
            let has_symbols = !FN_SYMBOL_TABLE.load(Ordering::Acquire).is_null()
                || !SYMBOL_RESOLVER.load(Ordering::Acquire).is_null();
            if !anchor_head.is_null() && has_symbols {
                let pcs = unsafe { collect_compiled_return_pcs(anchor_head, 64) };
                resolve_native_return_pcs(&pcs, true)
            } else {
                Vec::new()
            }
        };
        #[cfg(target_arch = "wasm32")]
        let captured_frames: Vec<(String, i64, String)> = {
            if let Some(get_stack) = bex2_heap::frames::running_stack_fn() {
                let ext_ptr = (&raw mut self.ext).cast::<std::ffi::c_void>();
                let stack = unsafe { get_stack(ext_ptr) };
                if stack.top_fp != 0 && stack.top_fp < stack.stack_base {
                    let site_ids = unsafe {
                        bex2_heap::frames::collect_frame_site_ids(
                            stack.top_fp,
                            stack.stack_base,
                            64,
                        )
                    };
                    resolve_wasm_site_ids(&site_ids, false)
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        };

        let mark = self.root_mark();
        let r_err = self.push_root(error);
        let r_cause = self.push_root(cause);

        let st = self.alloc_stack_trace_val(&captured_frames);
        let live_err = self.get_root(r_err);
        let live_cause = self.get_root(r_cause);
        let ctx = self.alloc_well_known_with_fields(
            WellKnownClass::ErrorContext,
            &[live_err, st, live_cause],
        );
        self.pop_roots_to(mark);
        ctx
    }

    pub fn build_panic_with_cause(&mut self, panic: RtPanic<'_>, cause: Value) -> (Value, Value) {
        let mark = self.root_mark();
        let r_cause = self.push_root(cause);
        let exc = self.alloc_panic(panic);
        let r_exc = self.push_root(exc);
        let live_cause = self.get_root(r_cause);
        let ctx = self.build_error_context(exc, live_cause);
        let live_exc = self.get_root(r_exc);
        self.pop_roots_to(mark);
        (live_exc, ctx)
    }

    pub fn raise_exception(&mut self, value: Value) {
        let handling = self.ext.handling_ctx;
        let retarget_src = if !self.ext.transfer_ctx.is_null()
            && self.ext.transfer_ctx.to_words() == handling.to_words()
            && self.ext.transfer_target.to_words() == value.to_words()
        {
            let src = self.ext.transfer_ctx;
            self.ext.transfer_target = Value::NULL;
            self.ext.transfer_ctx = Value::NULL;
            Some(src)
        } else {
            if handling.is_null() && !self.ext.transfer_ctx.is_null() {
                self.ext.transfer_target = Value::NULL;
                self.ext.transfer_ctx = Value::NULL;
            }
            None
        };

        let mark = self.root_mark();
        let r_val = self.push_root(value);
        let ctx = if let Some(src_ctx) = retarget_src {
            let stack_trace = unsafe { read_instance_field(src_ctx, 1) }.unwrap_or(Value::NULL);
            let cause = unsafe { read_instance_field(src_ctx, 2) }.unwrap_or(Value::NULL);
            self.alloc_well_known_with_fields(
                WellKnownClass::ErrorContext,
                &[value, stack_trace, cause],
            )
        } else {
            self.build_error_context(value, handling)
        };
        let live_val = self.get_root(r_val);
        self.pop_roots_to(mark);
        self.set_exception_with_context(live_val, ctx);
    }

    /// Rethrows `value` with its existing `context` when `context` still describes
    /// `value` (matching BEP-042: a reassigned catch binding is a new throw).
    pub fn rethrow_exception(&mut self, value: Value, context: Value) {
        if !context.is_null() {
            let matches_ctx = unsafe { read_instance_field(context, 0) }
                .is_none_or(|ctx_err| ctx_err.to_words() == value.to_words());
            if matches_ctx {
                self.set_exception_with_context(value, context);
                return;
            }
        }
        self.raise_exception(value);
    }

    pub fn throw_panic(&mut self, panic: RtPanic<'_>) {
        let exc = self.alloc_panic(panic);
        self.raise_exception(exc);
    }

    pub fn throw_error(&mut self, err: RtError<'_>) {
        let exc = self.alloc_error(err);
        self.raise_exception(exc);
    }

    /// Records that `dst` is a conversion of `src` inside the active catch
    /// handler (`baml.errors.UnknownError._preserve_context`), so a subsequent
    /// `throw dst` from that handler preserves `src`'s stack trace and `cause`.
    pub fn preserve_error_context(&mut self, src: Value, dst: Value) {
        if src.to_words() == dst.to_words() {
            return;
        }
        let handling = self.ext.handling_ctx;
        if handling.is_null() {
            return;
        }
        let matches_handled = unsafe { read_instance_field(handling, 0) }
            .is_some_and(|handled_err| handled_err.to_words() == src.to_words());
        let matches_transfer = !self.ext.transfer_ctx.is_null()
            && self.ext.transfer_ctx.to_words() == handling.to_words()
            && self.ext.transfer_target.to_words() == src.to_words();
        if matches_handled || matches_transfer {
            self.ext.transfer_target = dst;
            self.ext.transfer_ctx = handling;
        }
    }
}

#[cfg(test)]
mod fn_symtab_tests {
    use bex2_heap_types::{AbiPtr, AbiUsize};

    use super::*;

    #[test]
    fn duplicate_registration_skips_republication() {
        static NAME: &[u8] = b"test_pkg::idempotent_fn";
        let entry = CompiledFnSymbol {
            start_pc: AbiUsize::new(0x7000_0000_1000),
            code_size: 64,
            #[allow(clippy::cast_possible_truncation)]
            name_len: NAME.len() as u32,
            name_ptr: AbiPtr::new(NAME.as_ptr()),
        };

        // SAFETY: `NAME` is `'static` UTF-8 bytes.
        unsafe { register_compiled_fn_symbols(&[entry]) };
        let first_header = FN_SYMBOL_TABLE.load(Ordering::Acquire);
        assert!(!first_header.is_null());

        // Re-registering the exact same entry must not publish a new leaked snapshot.
        // SAFETY: `NAME` is `'static` UTF-8 bytes.
        unsafe { register_compiled_fn_symbols(&[entry]) };
        let second_header = FN_SYMBOL_TABLE.load(Ordering::Acquire);
        assert_eq!(first_header, second_header);

        assert_eq!(
            lookup_compiled_fn_symbol(0x7000_0000_1010),
            Some((NAME, 0x10))
        );
    }
}
