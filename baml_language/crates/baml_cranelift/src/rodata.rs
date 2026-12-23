//! Static metadata serialization (`StaticProgramMetadata` -> Borsh `.rodata`),
//! writable `.bss` runtime pointer tables (`StaticRuntimeTables`), inline
//! `SmallStringObject` literals, export tables with startup type-pointer
//! patches, `baml pack` dispatch tables, unwind tables, and GC stack maps.

use std::mem::{offset_of, size_of};

use baml_bcu::{FuncId, LocalTypeDecl};
use baml_mir_linker::LinkedMirProgram;
pub(crate) use baml_native_plan::static_meta::{
    RuntimeTable, instance_value_header, nominal_type_tag, prepare_static_metadata,
    prepare_static_metadata_with_surfaces,
};
use baml_native_plan::{
    debug_info::{DebugTableBuilder, span_to_line},
    reach::{CompiledFuncKey, format_baml_fn_qualified_name, func_display_name_includes_pkg},
};
use bex2_abi::{
    COMPILED_FN_SYMBOL_CODE_SIZE_OFFSET, COMPILED_FN_SYMBOL_NAME_LEN_OFFSET,
    COMPILED_FN_SYMBOL_NAME_PTR_OFFSET, COMPILED_FN_SYMBOL_SIZE,
    COMPILED_FN_SYMBOL_START_PC_OFFSET, EXPORT_TABLE_VERSION, ExportTable, ExportTypePatch,
    ExportedFunc, ExportedGlobal, ExportedParam, ExportedType, NativeFnDebug, NativeTraceSource,
    OBJECT_HEADER_LAYOUT_OFFSET, PACK_MODE_LIBRARY, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS,
    PackDispatch, PackTarget, PcRangeDebug, StaticRuntimeTables, UnwindTable,
};
use bex2_heap_types::{ObjectLayout, SmallStringObject};
use cranelift_module::{DataDescription, DataId, FuncId as CraneliftFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

use crate::{
    CompileError, CompileRoots, PackMode,
    reach::{
        ReachableSet, TypeKey, format_func_display_name, runtime_ty_to_type_key,
        template_to_type_key,
    },
    symbols::CompiledSymbols,
};

pub(crate) type StaticMetadataPlan =
    baml_native_plan::static_meta::StaticMetadataPlan<CraneliftFuncId>;

type EmitResult<T> = Result<T, CompileError>;

/// Collected per-function GC stack-map sites ready for encoding into `baml_stack_maps`.
#[derive(Debug, Clone)]
pub(crate) struct FuncStackMaps {
    pub func_id: CraneliftFuncId,
    /// `(return_address_offset_in_func, encoded_slot_words)` sorted by offset.
    pub sites: Vec<(u32, Vec<u32>)>,
}

/// Collected per-function `MachSrcLoc` ranges + MIR source-location table.
#[derive(Debug, Clone)]
pub(crate) struct FuncDebugInfo {
    /// Sorted `(start_off, end_off, source_loc_idx)` ranges relative to function start.
    pub src_ranges: Vec<(u32, u32, u32)>,
    pub source_locs: Vec<crate::lower::MirSourceLoc>,
}

/// The byte offset of field `$f` of a `$T`, or of the `$T` at index `$i` of
/// a `[$T]`.
macro_rules! at {
    ($T:ty, $f:ident) => {
        offset_of!($T, $f)
    };
    ($T:ty, $i:expr, $f:ident) => {
        $i * size_of::<$T>() + offset_of!($T, $f)
    };
}

/// `(ptr, count)` field offsets in [`StaticRuntimeTables`].
const fn runtime_table_fields(t: RuntimeTable) -> (usize, usize) {
    type T = StaticRuntimeTables;
    match t {
        RuntimeTable::Classes => (at!(T, classes_ptr), at!(T, class_count)),
        RuntimeTable::Enums => (at!(T, enums_ptr), at!(T, enum_count)),
        RuntimeTable::Variants => (at!(T, variants_ptr), at!(T, variant_count)),
        RuntimeTable::Interfaces => (at!(T, interfaces_ptr), at!(T, interface_count)),
        RuntimeTable::Types => (at!(T, types_ptr), at!(T, type_count)),
        RuntimeTable::Funcs => (at!(T, funcs_ptr), at!(T, func_count)),
        RuntimeTable::Strings => (at!(T, strings_ptr), at!(T, string_count)),
    }
}

fn type_idx(reach: &ReachableSet, key: &TypeKey) -> u32 {
    u32::try_from(reach.static_types.index(key)).expect("type index fits u32")
}

/// Helper for assembling fixed-layout C-ABI structs with relocations.
struct StructWriter {
    buf: Vec<u8>,
    data_relocs: Vec<(u32, DataId, i64)>,
    func_relocs: Vec<(u32, CraneliftFuncId)>,
}

impl StructWriter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0u8; size],
            data_relocs: Vec::new(),
            func_relocs: Vec::new(),
        }
    }

    /// A zeroed `[T; n]`.
    fn array<T>(n: usize) -> Self {
        Self::new(n * size_of::<T>())
    }

    fn write_u8(&mut self, offset: usize, val: u8) {
        self.buf[offset] = val;
    }

    fn write_u32(&mut self, offset: usize, val: u32) {
        self.buf[offset..offset + 4].copy_from_slice(&val.to_le_bytes());
    }

    fn write_u64(&mut self, offset: usize, val: u64) {
        self.buf[offset..offset + 8].copy_from_slice(&val.to_le_bytes());
    }

    fn write_usize(&mut self, offset: usize, val: usize) {
        self.write_u64(offset, val as u64);
    }

    fn write_data_ptr(&mut self, offset: usize, target: DataId) {
        self.write_data_ptr_offset(offset, target, 0);
    }

    fn write_data_ptr_offset(&mut self, offset: usize, target: DataId, addend: i64) {
        self.data_relocs.push((
            u32::try_from(offset).expect("offset fits u32"),
            target,
            addend,
        ));
    }

    fn write_func_ptr(&mut self, offset: usize, target: CraneliftFuncId) {
        self.func_relocs
            .push((u32::try_from(offset).expect("offset fits u32"), target));
    }

    fn define<M: Module>(self, module: &mut M, data_id: DataId, align: u64) -> EmitResult<()> {
        let mut desc = DataDescription::new();
        desc.define(self.buf.into_boxed_slice());
        desc.set_align(align);
        for (off, target, addend) in self.data_relocs {
            let gv = module.declare_data_in_data(target, &mut desc);
            desc.write_data_addr(off, gv, addend);
        }
        for (off, target) in self.func_relocs {
            let fref = module.declare_func_in_data(target, &mut desc);
            desc.write_function_addr(off, fref);
        }
        module.define_data(data_id, &desc)?;
        Ok(())
    }
}

/// Interning helper for raw read-only byte slices in `.rodata`.
struct RawBytesPool {
    cache: FxHashMap<Vec<u8>, DataId>,
    next_id: usize,
}

impl RawBytesPool {
    fn new() -> Self {
        Self {
            cache: FxHashMap::default(),
            next_id: 0,
        }
    }

    /// Defines (or reuses) a raw read-only byte slice in `.rodata`, returning `None` if empty.
    fn intern<M: Module>(&mut self, module: &mut M, bytes: &[u8]) -> EmitResult<Option<DataId>> {
        if bytes.is_empty() {
            return Ok(None);
        }
        if let Some(&existing) = self.cache.get(bytes) {
            return Ok(Some(existing));
        }
        let name = format!("__baml_bytes_{}", self.next_id);
        self.next_id += 1;
        let did = module.declare_data(&name, Linkage::Local, false, false)?;
        define_bytes(module, did, bytes.into())?;
        self.cache.insert(bytes.to_vec(), did);
        Ok(Some(did))
    }

    fn write_str_slice<M: Module>(
        &mut self,
        module: &mut M,
        writer: &mut StructWriter,
        ptr_offset: usize,
        len_offset: usize,
        text: &str,
    ) -> EmitResult<()> {
        self.write_slice(module, writer, ptr_offset, len_offset, text.as_bytes())
    }

    fn write_slice<M: Module>(
        &mut self,
        module: &mut M,
        writer: &mut StructWriter,
        ptr_offset: usize,
        len_offset: usize,
        bytes: &[u8],
    ) -> EmitResult<()> {
        if let Some(did) = self.intern(module, bytes)? {
            writer.write_data_ptr(ptr_offset, did);
        }
        writer.write_usize(len_offset, bytes.len());
        Ok(())
    }
}

/// One startup patch record for an `ExportTable` `*const TypeObject` slot.
struct PendingExportPatch {
    target_data: DataId,
    target_offset: i64,
    type_idx: u32,
}

impl PendingExportPatch {
    fn new(target_data: DataId, offset: usize, type_idx: u32) -> Self {
        Self {
            target_data,
            target_offset: i64::try_from(offset).expect("offset fits i64"),
            type_idx,
        }
    }
}

/// Emits all static `.rodata`, `.data`, and `.bss` descriptors (inline
/// `SmallStringObject`s, raw byte blobs, Borsh `StaticProgramMetadata`,
/// `__baml_static_fn_ptrs`, writable `.bss` runtime pointer tables,
/// `StaticRuntimeTables`, export tables, pack dispatch, global count, unwind table).
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_all_rodata<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    telemetry_payload: Option<&[u8]>,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fn_code_sizes: &FxHashMap<CraneliftFuncId, u32>,
    fn_debug_maps: &FxHashMap<CraneliftFuncId, FuncDebugInfo>,
) -> EmitResult<()> {
    let mut raw_bytes = RawBytesPool::new();

    emit_small_strings(module, reach, symbols)?;
    emit_raw_byte_blobs(module, reach, symbols)?;
    emit_static_metadata_blob(module, symbols)?;
    emit_static_fn_ptrs(module, symbols)?;
    emit_fn_symtab(module, program, reach, symbols, fn_code_sizes)?;
    emit_fn_debug_info(module, program, reach, symbols, fn_debug_maps)?;
    emit_bss_pointer_tables(module, symbols)?;

    let (exported_funcs, export_patches) =
        emit_export_table(module, &mut raw_bytes, program, roots, reach, symbols)?;
    emit_static_runtime_tables(module, symbols, &export_patches)?;

    emit_pack_dispatch(
        module,
        &mut raw_bytes,
        program,
        pack,
        telemetry_payload,
        &exported_funcs,
        symbols,
    )?;
    emit_global_count(module, program, symbols)?;
    emit_unwind_table(module, symbols)?;
    emit_abi_guard_ref(module)?;

    Ok(())
}

/// Link-time ABI guard symbol defined by `bex2_runtime/src/native_abi.rs` (`NB-76`).
///
/// Emits a read-only pointer anchor referencing `baml_abi_v8_ee761b45` so linking
/// a `program.o` produced by `baml_cranelift` against an ABI-mismatched
/// `libbex2_runtime.a` fails at link time.
const NATIVE_ABI_GUARD_SYMBOL: &str = "baml_abi_v8_ee761b45";

fn emit_abi_guard_ref<M: Module>(module: &mut M) -> EmitResult<()> {
    let guard_sym = module.declare_data(NATIVE_ABI_GUARD_SYMBOL, Linkage::Import, false, false)?;
    let anchor = module.declare_data("__baml_abi_guard_ref", Linkage::Local, false, false)?;
    let mut w = StructWriter::new(8);
    w.write_data_ptr(0, guard_sym);
    w.define(module, anchor, 8)
}

/// Emits static 32-byte `SmallStringObject` literals directly in `.rodata` for
/// every string in `reach.strings` with `s.len() <= SmallStringObject::MAX_LEN`.
fn emit_small_strings<M: Module>(
    module: &mut M,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for (idx, text) in reach.strings.iter().enumerate() {
        let Some(&did) = symbols.small_string_data.get(&idx) else {
            continue;
        };
        let bytes = text.as_bytes();
        debug_assert!(bytes.len() <= SmallStringObject::MAX_LEN);
        let mut w = StructWriter::array::<SmallStringObject>(1);
        w.write_u8(OBJECT_HEADER_LAYOUT_OFFSET, ObjectLayout::SmallString as u8);
        w.write_u8(
            at!(SmallStringObject, len),
            u8::try_from(bytes.len()).expect("SmallString len <= 29 fits u8"),
        );
        let text = at!(SmallStringObject, text);
        w.buf[text..text + bytes.len()].copy_from_slice(bytes);
        w.define(module, did, 16)?;
    }
    Ok(())
}

/// Defines `did` as the byte-aligned `bytes`.
fn define_bytes<M: Module>(module: &mut M, did: DataId, bytes: Box<[u8]>) -> EmitResult<()> {
    let mut desc = DataDescription::new();
    desc.define(bytes);
    desc.set_align(1);
    Ok(module.define_data(did, &desc)?)
}

/// Defines `did` as `size` 8-byte-aligned zero bytes.
fn define_zeroed<M: Module>(module: &mut M, did: DataId, size: usize) -> EmitResult<()> {
    let mut desc = DataDescription::new();
    desc.define_zeroinit(size);
    desc.set_align(8);
    Ok(module.define_data(did, &desc)?)
}

/// Emits raw read-only byte blobs for `reach.raw_bytes` (runtime panic messages
/// and `Rvalue::Uint8Array` literals).
fn emit_raw_byte_blobs<M: Module>(
    module: &mut M,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for (idx, bytes) in reach.raw_bytes.iter().enumerate() {
        define_bytes(module, symbols.raw_bytes_data[idx], bytes.as_slice().into())?;
    }
    Ok(())
}

/// Emits `__baml_static_meta` containing the Borsh-encoded [`StaticProgramMetadata`].
fn emit_static_metadata_blob<M: Module>(
    module: &mut M,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let bytes = symbols.static_meta_plan().meta_bytes.as_slice().into();
    define_bytes(
        module,
        symbols.static_meta_data.expect("static_meta_data"),
        bytes,
    )
}

/// Emits `__baml_static_fn_ptrs` (relocated compiled function pointer table).
fn emit_static_fn_ptrs<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    let Some(did) = symbols.static_fn_ptrs_data else {
        return Ok(());
    };
    let fn_ptrs = &symbols.static_meta_plan().fn_ptrs;
    let mut w = StructWriter::new(fn_ptrs.len() * 8);
    for (i, &cl_id) in fn_ptrs.iter().enumerate() {
        w.write_func_ptr(i * 8, cl_id);
    }
    w.define(module, did, 8)
}

/// Emits `__baml_fn_symtab` (`[CompiledFnSymbol; N]`) and one packed UTF-8 name
/// blob `__baml_fn_symtab_names` for lock-free, async-signal-safe crash backtrace
/// symbolication and cross-platform live `StackTrace` capture.
fn emit_fn_symtab<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fn_code_sizes: &FxHashMap<CraneliftFuncId, u32>,
) -> EmitResult<()> {
    let Some(symtab_did) = symbols.fn_symtab_data else {
        return Ok(());
    };
    let mut name_blob: Vec<u8> = Vec::new();
    let mut spans: Vec<(CraneliftFuncId, u32, usize, u32)> = Vec::with_capacity(reach.funcs.len());
    for spec in &reach.funcs {
        let cl_id = symbols.internal_func_id(spec.id);
        let code_size = fn_code_sizes.get(&cl_id).copied().unwrap_or(0);
        let root_fid = match &spec.key {
            CompiledFuncKey::TopLevel(fid)
            | CompiledFuncKey::RustValue(fid)
            | CompiledFuncKey::Lambda { root: fid, .. } => *fid,
        };
        let (pkg_idx, lf) = program.func(root_fid);
        let pkg_name = program.package(*pkg_idx).display_name.as_str();
        let qualified = format_baml_fn_qualified_name(
            pkg_name,
            &spec.display_name,
            func_display_name_includes_pkg(&lf.key),
        );
        let offset = name_blob.len();
        name_blob.extend_from_slice(qualified.as_bytes());
        let name_len = u32::try_from(qualified.len()).unwrap_or(u32::MAX);
        spans.push((cl_id, code_size, offset, name_len));
    }

    let names_did = if name_blob.is_empty() {
        None
    } else {
        let did = module.declare_data("__baml_fn_symtab_names", Linkage::Local, false, false)?;
        define_bytes(module, did, name_blob.into_boxed_slice())?;
        Some(did)
    };

    let mut w = StructWriter::new(spans.len() * COMPILED_FN_SYMBOL_SIZE);
    for (i, &(cl_id, code_size, name_off, name_len)) in spans.iter().enumerate() {
        let base = i * COMPILED_FN_SYMBOL_SIZE;
        w.write_func_ptr(base + COMPILED_FN_SYMBOL_START_PC_OFFSET, cl_id);
        w.write_u32(base + COMPILED_FN_SYMBOL_CODE_SIZE_OFFSET, code_size);
        w.write_u32(base + COMPILED_FN_SYMBOL_NAME_LEN_OFFSET, name_len);
        if let Some(did) = names_did
            && name_len > 0
        {
            w.write_data_ptr_offset(
                base + COMPILED_FN_SYMBOL_NAME_PTR_OFFSET,
                did,
                i64::try_from(name_off).expect("name offset fits i64"),
            );
        }
    }
    w.define(module, symtab_did, 8)
}

/// Emits `__baml_debug_info` (8-byte LE payload length prefix + Borsh
/// [`bex2_abi::NativeDebugInfo`]) parallel to `__baml_fn_symtab` for accurate
/// source-file, line-number, and inline-scope `baml.errors.StackTrace` capture.
fn emit_fn_debug_info<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fn_debug_maps: &FxHashMap<CraneliftFuncId, FuncDebugInfo>,
) -> EmitResult<()> {
    let Some(debug_did) = symbols.fn_debug_data else {
        return Ok(());
    };
    let mut builder = DebugTableBuilder::new();
    let mut funcs = Vec::with_capacity(reach.funcs.len());
    for spec in &reach.funcs {
        let cl_id = symbols.internal_func_id(spec.id);
        let mir_fn = spec.key.resolve(program);
        let default_chain =
            builder.intern_site_chain(program, spec, &mir_fn.inline_scopes, None, mir_fn.span);
        let mut ranges: Vec<PcRangeDebug> = Vec::new();
        let trace_source = |span: baml_bcu::BcuSpan| NativeTraceSource {
            file_id: span.file.raw(),
            start: span.start,
            end: span.end,
            line: span_to_line(program, span),
        };
        let mut trace_sites = Vec::new();
        if let Some(info) = fn_debug_maps.get(&cl_id) {
            let loc_chains: Vec<u32> = info
                .source_locs
                .iter()
                .map(|loc| {
                    builder.intern_site_chain(
                        program,
                        spec,
                        &mir_fn.inline_scopes,
                        loc.inline,
                        loc.span,
                    )
                })
                .collect();
            for &(start_off, end_off, loc_idx) in &info.src_ranges {
                let Some(&chain_idx) = loc_chains.get(loc_idx as usize) else {
                    continue;
                };
                let loc = info.source_locs[loc_idx as usize];
                let mut source = loc.span;
                let mut inline = loc.inline;
                while let Some(scope) =
                    inline.and_then(|id| mir_fn.inline_scopes.get(id.as_usize()))
                {
                    source = scope.call_span;
                    inline = scope.parent;
                }
                if let Some(source) = source.map(trace_source)
                    && trace_sites
                        .last()
                        .is_none_or(|&(_, previous)| previous != source)
                {
                    trace_sites.push((start_off, source));
                }
                if let Some(last) = ranges.last_mut()
                    && last.chain_idx == chain_idx
                    && last.end_off == start_off
                {
                    last.end_off = end_off;
                } else {
                    ranges.push(PcRangeDebug {
                        start_off,
                        end_off,
                        chain_idx,
                    });
                }
            }
        }
        funcs.push(NativeFnDebug {
            default_chain,
            ranges,
            parameters: mir_fn
                .signature
                .as_ref()
                .filter(|signature| signature.param_names.len() == spec.arity())
                .map(|signature| signature.param_names.clone()),
            type_parameters: mir_fn.signature.as_ref().map_or_else(Vec::new, |sig| {
                sig.type_param_names
                    .iter()
                    .take(spec.required_incoming_type_args)
                    .cloned()
                    .collect()
            }),
            trace_source: mir_fn.span.map(trace_source),
            trace_sites,
        });
    }
    let payload = borsh::to_vec(&builder.into_native(funcs))
        .expect("failed to Borsh-serialize NativeDebugInfo");
    let mut blob = Vec::with_capacity(8 + payload.len());
    let payload_len = u64::try_from(payload.len()).expect("debug info fits u64");
    blob.extend_from_slice(&payload_len.to_le_bytes());
    blob.extend_from_slice(&payload);
    let mut desc = DataDescription::new();
    desc.define(blob.into_boxed_slice());
    desc.set_align(8);
    Ok(module.define_data(debug_did, &desc)?)
}

/// Zero-initializes all writable `.bss` pointer tables populated at startup by
/// `baml_rt_init_static_metadata`.
fn emit_bss_pointer_tables<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    for t in RuntimeTable::ALL {
        if let Some(did) = symbols.table(t) {
            define_zeroed(module, did, symbols.static_meta_plan().table_len(t) * 8)?;
        }
    }

    // Exported writable `.bss` `*const ClassObject` / `*const EnumObject` descriptor
    // slots referenced directly by BEP-092 Rust crates via `extern "C" { static ... }`.
    for &did in symbols
        .class_symbol_data
        .iter()
        .chain(symbols.enum_symbol_data.iter())
    {
        define_zeroed(module, did, 8)?;
    }

    // Read-only relocated slot pointer arrays consumed by `materialize_static_metadata`.
    for (slots_did, sym_dids) in [
        (symbols.class_symbol_slots_data, &symbols.class_symbol_data),
        (symbols.enum_symbol_slots_data, &symbols.enum_symbol_data),
    ] {
        if let Some(slots_did) = slots_did {
            let mut sw = StructWriter::new(sym_dids.len() * 8);
            for (i, &sym_did) in sym_dids.iter().enumerate() {
                sw.write_data_ptr(i * 8, sym_did);
            }
            sw.define(module, slots_did, 8)?;
        }
    }
    Ok(())
}

/// Emits `__baml_export_type_patches` (if non-empty) and `__baml_static_tables`
/// (`StaticRuntimeTables`).
fn emit_static_runtime_tables<M: Module>(
    module: &mut M,
    symbols: &CompiledSymbols,
    export_patches: &[PendingExportPatch],
) -> EmitResult<()> {
    type T = StaticRuntimeTables;
    let plan = symbols.static_meta_plan();
    let mut w = StructWriter::array::<T>(1);

    for t in RuntimeTable::ALL {
        if let Some(did) = symbols.table(t) {
            let (ptr_at, count_at) = runtime_table_fields(t);
            w.write_data_ptr(ptr_at, did);
            w.write_usize(count_at, plan.table_len(t));
        }
    }

    if !export_patches.is_empty() {
        let patches_did =
            module.declare_data("__baml_export_type_patches", Linkage::Local, false, false)?;
        let mut pw = StructWriter::array::<ExportTypePatch>(export_patches.len());
        for (i, patch) in export_patches.iter().enumerate() {
            pw.write_data_ptr_offset(
                at!(ExportTypePatch, i, target_slot),
                patch.target_data,
                patch.target_offset,
            );
            pw.write_u32(at!(ExportTypePatch, i, type_idx), patch.type_idx);
        }
        pw.define(module, patches_did, 8)?;
        w.write_data_ptr(at!(T, export_type_patches_ptr), patches_did);
        w.write_usize(at!(T, export_type_patch_count), export_patches.len());
    }

    if let Some(did) = symbols.class_symbol_slots_data {
        w.write_data_ptr(at!(T, class_symbol_slots_ptr), did);
    }
    if let Some(did) = symbols.enum_symbol_slots_data {
        w.write_data_ptr(at!(T, enum_symbol_slots_ptr), did);
    }

    w.define(
        module,
        symbols.static_tables_data.expect("static_tables_data"),
        8,
    )
}

/// Emits `baml_export_table` (`ExportTable`, plus writable `.data` arrays for
/// `ExportedFunc[]`, `ExportedParam[]`, `ExportedType[]`, `ExportedGlobal[]`
/// whose `*const TypeObject` slots are patched at startup via [`ExportTypePatch`]).
fn emit_export_table<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<(Vec<FuncId>, Vec<PendingExportPatch>)> {
    type F = ExportedFunc;
    type P = ExportedParam;
    type Ty = ExportedType;
    type G = ExportedGlobal;
    let mut table = StructWriter::array::<ExportTable>(1);
    table.write_u32(at!(ExportTable, version), EXPORT_TABLE_VERSION);
    let mut patches: Vec<PendingExportPatch> = Vec::new();

    // 1. Exported functions, in `roots.funcs` order.
    let exported_funcs: Vec<_> = roots
        .funcs
        .iter()
        .copied()
        .filter(|fid| reach.compiled_func_id(*fid).is_some())
        .collect();

    if !exported_funcs.is_empty() {
        let funcs_did = module.declare_data("__baml_export_funcs", Linkage::Local, true, false)?;
        let mut fw = StructWriter::array::<F>(exported_funcs.len());

        for (i, &fid) in exported_funcs.iter().enumerate() {
            let (pkg_idx, lf) = program.func(fid);
            let sig = lf.body.signature.as_ref();
            let name = format_func_display_name(program, *pkg_idx, &lf.key);
            raw_bytes.write_str_slice(
                module,
                &mut fw,
                at!(F, i, name_ptr),
                at!(F, i, name_len),
                &name,
            )?;
            if let Some(doc) = sig.and_then(|sig| sig.docstring.as_ref()) {
                raw_bytes.write_str_slice(
                    module,
                    &mut fw,
                    at!(F, i, doc_ptr),
                    at!(F, i, doc_len),
                    doc,
                )?;
            }

            let tramp =
                symbols.trampolines[&reach.compiled_func_id(fid).expect("exports are compiled")];
            fw.write_func_ptr(at!(F, i, trampoline), tramp);

            if let Some(sig) = sig
                && !sig.param_names.is_empty()
            {
                let p_sym = format!("__baml_export_func_{i}_params");
                let p_did = module.declare_data(&p_sym, Linkage::Local, true, false)?;
                let mut pw = StructWriter::array::<P>(sig.param_names.len());
                for (p, pname) in sig.param_names.iter().enumerate() {
                    raw_bytes.write_str_slice(
                        module,
                        &mut pw,
                        at!(P, p, name_ptr),
                        at!(P, p, name_len),
                        pname,
                    )?;
                    let pty_key = sig
                        .param_types
                        .get(p)
                        .map_or(TypeKey::Unknown, template_to_type_key);
                    let pty_idx = type_idx(reach, &pty_key);
                    patches.push(PendingExportPatch::new(p_did, at!(P, p, ty), pty_idx));
                    let has_def = sig.param_has_default.get(p).copied().unwrap_or(false);
                    pw.write_u8(at!(P, p, has_default), u8::from(has_def));
                }
                pw.define(module, p_did, 8)?;
                fw.write_data_ptr(at!(F, i, params_ptr), p_did);
                fw.write_usize(at!(F, i, param_count), sig.param_names.len());
            }

            let ret_key = sig.map_or(TypeKey::Unknown, |sig| {
                template_to_type_key(&sig.return_type)
            });
            let ret_idx = type_idx(reach, &ret_key);
            patches.push(PendingExportPatch::new(
                funcs_did,
                at!(F, i, return_ty),
                ret_idx,
            ));
        }

        fw.define(module, funcs_did, 8)?;
        table.write_data_ptr(at!(ExportTable, funcs_ptr), funcs_did);
        table.write_usize(at!(ExportTable, func_count), exported_funcs.len());
    }

    // 2. Exported types.
    let exported_types: Vec<(String, u32)> = roots
        .types
        .iter()
        .filter_map(|&tid| {
            let (_, td) = program.type_def(tid);
            let key = match &td.decl {
                LocalTypeDecl::Class(_) => TypeKey::Class(tid, Vec::new()),
                LocalTypeDecl::Enum(_) => TypeKey::Enum(tid),
                LocalTypeDecl::Interface(_) => TypeKey::Interface(tid, Vec::new(), Vec::new()),
                LocalTypeDecl::RecursiveTypeAlias { .. } => TypeKey::TypeAlias(tid),
            };
            let ty_idx = u32::try_from(reach.static_types.get(&key)?).ok()?;
            Some((td.name.to_string(), ty_idx))
        })
        .collect();

    if !exported_types.is_empty() {
        let types_did = module.declare_data("__baml_export_types", Linkage::Local, true, false)?;
        let mut tw = StructWriter::array::<Ty>(exported_types.len());
        for (i, (name, ty_idx)) in exported_types.iter().enumerate() {
            raw_bytes.write_str_slice(
                module,
                &mut tw,
                at!(Ty, i, name_ptr),
                at!(Ty, i, name_len),
                name,
            )?;
            patches.push(PendingExportPatch::new(types_did, at!(Ty, i, ty), *ty_idx));
        }
        tw.define(module, types_did, 8)?;
        table.write_data_ptr(at!(ExportTable, types_ptr), types_did);
        table.write_usize(at!(ExportTable, type_count), exported_types.len());
    }

    // 3. Exported globals.
    if !roots.globals.is_empty() {
        let globals_did =
            module.declare_data("__baml_export_globals", Linkage::Local, true, false)?;
        let mut gw = StructWriter::array::<G>(roots.globals.len());
        for (i, &gid) in roots.globals.iter().enumerate() {
            let (_, lg) = program.global(gid);
            raw_bytes.write_str_slice(
                module,
                &mut gw,
                at!(G, i, name_ptr),
                at!(G, i, name_len),
                lg.name.as_str(),
            )?;
            gw.write_usize(at!(G, i, slot_index), gid.as_usize());
            let gty_idx = type_idx(reach, &runtime_ty_to_type_key(&lg.ty));
            patches.push(PendingExportPatch::new(globals_did, at!(G, i, ty), gty_idx));
        }
        gw.define(module, globals_did, 8)?;
        table.write_data_ptr(at!(ExportTable, globals_ptr), globals_did);
        table.write_usize(at!(ExportTable, global_count), roots.globals.len());
    }

    table.define(
        module,
        symbols.export_table_data.expect("export_table_data"),
        8,
    )?;
    Ok((exported_funcs, patches))
}

/// Emits `baml_pack_dispatch` (`PackDispatch` + `PackTarget[]`).
fn emit_pack_dispatch<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    pack: Option<&PackMode>,
    telemetry_payload: Option<&[u8]>,
    exported_funcs: &[FuncId],
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    type D = PackDispatch;
    type T = PackTarget;
    let root_pkg_name = program.package(program.root_package).display_name.as_str();
    // The export-table index of the packed root `func`.
    let export_index = |func: FuncId, target: &str| {
        exported_funcs
            .iter()
            .position(|&exported| exported == func)
            .ok_or_else(|| {
                CompileError::Module(format!(
                    "PackMode target `{target}` runs {func:?}, which is not an exported root (exported functions: {})",
                    exported_funcs.len()
                ))
            })
    };
    // `(mode, program name, (subcommand, export index) per target)`.
    let (mode, program_name, targets): (u32, &str, Vec<(&str, usize)>) = match pack {
        None => (PACK_MODE_LIBRARY, root_pkg_name, Vec::new()),
        Some(PackMode::Single { func, display_name }) => (
            PACK_MODE_SINGLE,
            display_name,
            vec![("", export_index(*func, display_name)?)],
        ),
        Some(PackMode::Subcommands(specs)) => (
            PACK_MODE_SUBCOMMANDS,
            root_pkg_name,
            specs
                .iter()
                .map(|spec| {
                    let index = export_index(spec.func, &spec.subcommand_name)?;
                    Ok((spec.subcommand_name.as_str(), index))
                })
                .collect::<EmitResult<_>>()?,
        ),
    };

    let mut w = StructWriter::array::<D>(1);
    w.write_u32(at!(D, mode), mode);
    raw_bytes.write_str_slice(
        module,
        &mut w,
        at!(D, program_name_ptr),
        at!(D, program_name_len),
        program_name,
    )?;
    if let Some(version) = program
        .package(program.root_package)
        .claimed_version
        .as_deref()
    {
        raw_bytes.write_str_slice(
            module,
            &mut w,
            at!(D, app_version_ptr),
            at!(D, app_version_len),
            version,
        )?;
    }
    if let Some(policy) = telemetry_payload {
        raw_bytes.write_slice(
            module,
            &mut w,
            at!(D, telemetry_ptr),
            at!(D, telemetry_len),
            policy,
        )?;
    }
    if !targets.is_empty() {
        let t_did = module.declare_data("__baml_pack_targets", Linkage::Local, false, false)?;
        let mut tw = StructWriter::array::<T>(targets.len());
        for (i, &(subcommand, func_index)) in targets.iter().enumerate() {
            raw_bytes.write_str_slice(
                module,
                &mut tw,
                at!(T, i, subcommand_ptr),
                at!(T, i, subcommand_len),
                subcommand,
            )?;
            tw.write_usize(at!(T, i, func_index), func_index);
        }
        tw.define(module, t_did, 8)?;
        w.write_data_ptr(at!(D, targets_ptr), t_did);
        w.write_usize(at!(D, target_count), targets.len());
    }
    w.define(
        module,
        symbols.pack_dispatch_data.expect("pack_dispatch_data"),
        8,
    )
}

/// Emits `baml_global_count` (`usize` = `program.globals.len()`).
fn emit_global_count<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let mut w = StructWriter::new(8);
    w.write_usize(0, program.globals.len());
    w.define(
        module,
        symbols.global_count_data.expect("global_count_data"),
        8,
    )
}

/// Emits `baml_unwind_table`, an empty `UnwindTable`.
fn emit_unwind_table<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    StructWriter::array::<UnwindTable>(1).define(
        module,
        symbols.unwind_table_data.expect("unwind_table_data"),
        8,
    )
}

/// Emits `baml_stack_maps` in the exact binary format decoded by
/// `bex2_heap::StackMaps::decode`:
/// `[func_count, (func_addr, site_count, (ret_offset, slot_count, slot_0, ...)*)*]`.
pub(crate) fn emit_stack_maps<M: Module>(
    module: &mut M,
    symbols: &CompiledSymbols,
    func_maps: &[FuncStackMaps],
) -> EmitResult<()> {
    /// One `u64` word of `baml_stack_maps`.
    enum Word {
        Val(usize),
        Func(CraneliftFuncId),
    }
    let non_empty: Vec<&FuncStackMaps> = func_maps.iter().filter(|m| !m.sites.is_empty()).collect();
    let mut words = vec![Word::Val(non_empty.len())];
    for fm in &non_empty {
        words.push(Word::Func(fm.func_id));
        words.push(Word::Val(fm.sites.len()));
        for (ret_offset, slots) in &fm.sites {
            words.push(Word::Val(*ret_offset as usize));
            words.push(Word::Val(slots.len()));
            words.extend(slots.iter().map(|&slot| Word::Val(slot as usize)));
        }
    }

    let mut w = StructWriter::array::<u64>(words.len());
    for (i, word) in words.into_iter().enumerate() {
        match word {
            Word::Val(val) => w.write_usize(i * 8, val),
            Word::Func(func_id) => w.write_func_ptr(i * 8, func_id),
        }
    }
    w.define(module, symbols.stack_maps_data.expect("stack_maps_data"), 8)
}
