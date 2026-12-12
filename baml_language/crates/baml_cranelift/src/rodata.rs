//! Static metadata serialization (`StaticProgramMetadata` -> Borsh `.rodata`),
//! writable `.bss` runtime pointer tables (`StaticRuntimeTables`), inline
//! `SmallStringObject` literals, export tables with startup type-pointer
//! patches, `baml pack` dispatch tables, unwind tables, and GC stack maps.

use baml_bcu::LocalTypeDecl;
use baml_mir_linker::LinkedMirProgram;
use bex2_abi::{
    EXPORT_TABLE_FUNC_COUNT_OFFSET, EXPORT_TABLE_FUNCS_PTR_OFFSET,
    EXPORT_TABLE_GLOBAL_COUNT_OFFSET, EXPORT_TABLE_GLOBALS_PTR_OFFSET, EXPORT_TABLE_SIZE,
    EXPORT_TABLE_TYPE_COUNT_OFFSET, EXPORT_TABLE_TYPES_PTR_OFFSET, EXPORT_TABLE_VERSION,
    EXPORT_TABLE_VERSION_OFFSET, EXPORT_TYPE_PATCH_SIZE, EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET,
    EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET, EXPORTED_FUNC_DOC_LEN_OFFSET, EXPORTED_FUNC_DOC_PTR_OFFSET,
    EXPORTED_FUNC_NAME_LEN_OFFSET, EXPORTED_FUNC_NAME_PTR_OFFSET, EXPORTED_FUNC_PARAM_COUNT_OFFSET,
    EXPORTED_FUNC_PARAMS_PTR_OFFSET, EXPORTED_FUNC_RETURN_TY_OFFSET, EXPORTED_FUNC_SIZE,
    EXPORTED_FUNC_TRAMPOLINE_OFFSET, EXPORTED_GLOBAL_NAME_LEN_OFFSET,
    EXPORTED_GLOBAL_NAME_PTR_OFFSET, EXPORTED_GLOBAL_SIZE, EXPORTED_GLOBAL_SLOT_INDEX_OFFSET,
    EXPORTED_GLOBAL_TY_OFFSET, EXPORTED_PARAM_HAS_DEFAULT_OFFSET, EXPORTED_PARAM_NAME_LEN_OFFSET,
    EXPORTED_PARAM_NAME_PTR_OFFSET, EXPORTED_PARAM_SIZE, EXPORTED_PARAM_TY_OFFSET,
    EXPORTED_TYPE_NAME_LEN_OFFSET, EXPORTED_TYPE_NAME_PTR_OFFSET, EXPORTED_TYPE_SIZE,
    EXPORTED_TYPE_TY_OFFSET, PACK_DISPATCH_MODE_OFFSET, PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
    PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET, PACK_DISPATCH_SIZE, PACK_DISPATCH_TARGET_COUNT_OFFSET,
    PACK_DISPATCH_TARGETS_PTR_OFFSET, PACK_MODE_LIBRARY, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS,
    PACK_TARGET_FUNC_INDEX_OFFSET, PACK_TARGET_SIZE, PACK_TARGET_SUBCOMMAND_LEN_OFFSET,
    PACK_TARGET_SUBCOMMAND_PTR_OFFSET, SMALL_STRING_HEADER_OFFSET, SMALL_STRING_LEN_OFFSET,
    SMALL_STRING_SIZE, SMALL_STRING_TEXT_OFFSET, STATIC_TABLES_CLASS_COUNT_OFFSET,
    STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET, STATIC_TABLES_CLASSES_PTR_OFFSET,
    STATIC_TABLES_ENUM_COUNT_OFFSET, STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET,
    STATIC_TABLES_ENUMS_PTR_OFFSET, STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET,
    STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET, STATIC_TABLES_FUNC_COUNT_OFFSET,
    STATIC_TABLES_FUNCS_PTR_OFFSET, STATIC_TABLES_INTERFACE_COUNT_OFFSET,
    STATIC_TABLES_INTERFACES_PTR_OFFSET, STATIC_TABLES_SIZE, STATIC_TABLES_STRING_COUNT_OFFSET,
    STATIC_TABLES_STRINGS_PTR_OFFSET, STATIC_TABLES_TYPE_COUNT_OFFSET,
    STATIC_TABLES_TYPES_PTR_OFFSET, STATIC_TABLES_VARIANT_COUNT_OFFSET,
    STATIC_TABLES_VARIANTS_PTR_OFFSET, UNWIND_TABLE_ENTRIES_PTR_OFFSET,
    UNWIND_TABLE_ENTRY_COUNT_OFFSET, UNWIND_TABLE_SIZE,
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

type EmitResult<T> = Result<T, CompileError>;

/// Collected per-function GC stack-map sites ready for encoding into `baml_stack_maps`.
#[derive(Debug, Clone)]
pub(crate) struct FuncStackMaps {
    pub func_id: CraneliftFuncId,
    /// `(return_address_offset_in_func, encoded_slot_words)` sorted by offset.
    pub sites: Vec<(u32, Vec<u32>)>,
}

/// The static-metadata plan with Cranelift function ids as entry-point handles.
pub(crate) type StaticMetadataPlan =
    baml_native_plan::static_meta::StaticMetadataPlan<CraneliftFuncId>;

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

/// Interning helper for raw read-only UTF-8 byte slices in `.rodata`.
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
        let mut desc = DataDescription::new();
        desc.define(bytes.to_vec().into_boxed_slice());
        desc.set_align(1);
        module.define_data(did, &desc)?;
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
        if let Some(did) = self.intern(module, text.as_bytes())? {
            writer.write_data_ptr(ptr_offset, did);
        }
        writer.write_usize(len_offset, text.len());
        Ok(())
    }
}

/// One startup patch record for an `ExportTable` `*const TypeObject` slot.
struct PendingExportPatch {
    target_data: DataId,
    target_offset: i64,
    type_idx: u32,
}

/// Emits all static `.rodata`, `.data`, and `.bss` descriptors (inline
/// `SmallStringObject`s, raw byte blobs, Borsh `StaticProgramMetadata`,
/// `__baml_static_fn_ptrs`, writable `.bss` runtime pointer tables,
/// `StaticRuntimeTables`, export tables, pack dispatch, global count, unwind table).
pub(crate) fn emit_all_rodata<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let mut raw_bytes = RawBytesPool::new();

    emit_small_strings(module, reach, symbols)?;
    emit_raw_byte_blobs(module, reach, symbols)?;
    emit_static_metadata_blob(module, symbols)?;
    emit_static_fn_ptrs(module, symbols)?;
    emit_bss_pointer_tables(module, symbols)?;

    let (exported_func_count, export_patches) =
        emit_export_table(module, &mut raw_bytes, program, roots, reach, symbols)?;
    emit_static_runtime_tables(module, symbols, &export_patches)?;

    emit_pack_dispatch(
        module,
        &mut raw_bytes,
        program,
        pack,
        exported_func_count,
        symbols,
    )?;
    emit_global_count(module, program, symbols)?;
    emit_unwind_table(module, symbols)?;

    Ok(())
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
        let mut w = StructWriter::new(SMALL_STRING_SIZE);
        w.write_u8(SMALL_STRING_HEADER_OFFSET, ObjectLayout::SmallString as u8);
        w.write_u8(SMALL_STRING_HEADER_OFFSET + 1, 0);
        w.write_u8(
            SMALL_STRING_LEN_OFFSET,
            u8::try_from(bytes.len()).expect("SmallString len <= 29 fits u8"),
        );
        w.buf[SMALL_STRING_TEXT_OFFSET..SMALL_STRING_TEXT_OFFSET + bytes.len()]
            .copy_from_slice(bytes);
        w.define(module, did, 16)?;
    }
    Ok(())
}

/// Emits raw read-only byte blobs for `reach.raw_bytes` (runtime panic messages
/// and `Rvalue::Uint8Array` literals).
fn emit_raw_byte_blobs<M: Module>(
    module: &mut M,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for (idx, bytes) in reach.raw_bytes.iter().enumerate() {
        let mut desc = DataDescription::new();
        desc.define(bytes.clone().into_boxed_slice());
        desc.set_align(1);
        module.define_data(symbols.raw_bytes_data[idx], &desc)?;
    }
    Ok(())
}

/// Emits `__baml_static_meta` containing the Borsh-encoded [`StaticProgramMetadata`].
fn emit_static_metadata_blob<M: Module>(
    module: &mut M,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let mut desc = DataDescription::new();
    desc.define(
        symbols
            .static_meta_plan
            .meta_bytes
            .clone()
            .into_boxed_slice(),
    );
    desc.set_align(1);
    module.define_data(symbols.static_meta_data, &desc)?;
    Ok(())
}

/// Emits `__baml_static_fn_ptrs` (relocated compiled function pointer table).
fn emit_static_fn_ptrs<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    let Some(did) = symbols.static_fn_ptrs_data else {
        return Ok(());
    };
    let fn_ptrs = &symbols.static_meta_plan.fn_ptrs;
    let mut w = StructWriter::new(fn_ptrs.len() * 8);
    for (i, &cl_id) in fn_ptrs.iter().enumerate() {
        w.write_func_ptr(i * 8, cl_id);
    }
    w.define(module, did, 8)
}

/// Zero-initializes all writable `.bss` pointer tables populated at startup by
/// `baml_rt_init_static_metadata`.
fn emit_bss_pointer_tables<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    let plan = &symbols.static_meta_plan;
    let tables = [
        (symbols.classes_table_data, plan.class_count),
        (symbols.enums_table_data, plan.enum_count),
        (symbols.variants_table_data, plan.variant_count),
        (symbols.interfaces_table_data, plan.interface_count),
        (symbols.types_table_data, plan.type_count),
        (symbols.funcs_table_data, plan.func_count),
        (symbols.strings_table_data, plan.long_string_count),
    ];
    for (did_opt, count) in tables {
        if let Some(did) = did_opt {
            let mut desc = DataDescription::new();
            desc.define_zeroinit(count * 8);
            desc.set_align(8);
            module.define_data(did, &desc)?;
        }
    }

    // Exported writable `.bss` `*const ClassObject` / `*const EnumObject` descriptor
    // slots referenced directly by BEP-092 Rust crates via `extern "C" { static ... }`.
    for &did in symbols
        .class_symbol_data
        .iter()
        .chain(symbols.enum_symbol_data.iter())
    {
        let mut desc = DataDescription::new();
        desc.define_zeroinit(8);
        desc.set_align(8);
        module.define_data(did, &desc)?;
    }

    // Read-only relocated slot pointer arrays consumed by `materialize_static_metadata`.
    if let Some(slots_did) = symbols.class_symbol_slots_data {
        let mut sw = StructWriter::new(symbols.class_symbol_data.len() * 8);
        for (i, &sym_did) in symbols.class_symbol_data.iter().enumerate() {
            sw.write_data_ptr(i * 8, sym_did);
        }
        sw.define(module, slots_did, 8)?;
    }
    if let Some(slots_did) = symbols.enum_symbol_slots_data {
        let mut sw = StructWriter::new(symbols.enum_symbol_data.len() * 8);
        for (i, &sym_did) in symbols.enum_symbol_data.iter().enumerate() {
            sw.write_data_ptr(i * 8, sym_did);
        }
        sw.define(module, slots_did, 8)?;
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
    let plan = &symbols.static_meta_plan;
    let mut w = StructWriter::new(STATIC_TABLES_SIZE);

    if let Some(did) = symbols.classes_table_data {
        w.write_data_ptr(STATIC_TABLES_CLASSES_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_CLASS_COUNT_OFFSET, plan.class_count);
    }
    if let Some(did) = symbols.enums_table_data {
        w.write_data_ptr(STATIC_TABLES_ENUMS_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_ENUM_COUNT_OFFSET, plan.enum_count);
    }
    if let Some(did) = symbols.variants_table_data {
        w.write_data_ptr(STATIC_TABLES_VARIANTS_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_VARIANT_COUNT_OFFSET, plan.variant_count);
    }
    if let Some(did) = symbols.interfaces_table_data {
        w.write_data_ptr(STATIC_TABLES_INTERFACES_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_INTERFACE_COUNT_OFFSET, plan.interface_count);
    }
    if let Some(did) = symbols.types_table_data {
        w.write_data_ptr(STATIC_TABLES_TYPES_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_TYPE_COUNT_OFFSET, plan.type_count);
    }
    if let Some(did) = symbols.funcs_table_data {
        w.write_data_ptr(STATIC_TABLES_FUNCS_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_FUNC_COUNT_OFFSET, plan.func_count);
    }
    if let Some(did) = symbols.strings_table_data {
        w.write_data_ptr(STATIC_TABLES_STRINGS_PTR_OFFSET, did);
        w.write_usize(STATIC_TABLES_STRING_COUNT_OFFSET, plan.long_string_count);
    }

    if !export_patches.is_empty() {
        let patches_did =
            module.declare_data("__baml_export_type_patches", Linkage::Local, false, false)?;
        let mut pw = StructWriter::new(export_patches.len() * EXPORT_TYPE_PATCH_SIZE);
        for (i, patch) in export_patches.iter().enumerate() {
            let base = i * EXPORT_TYPE_PATCH_SIZE;
            pw.write_data_ptr_offset(
                base + EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET,
                patch.target_data,
                patch.target_offset,
            );
            pw.write_u32(base + EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET, patch.type_idx);
        }
        pw.define(module, patches_did, 8)?;
        w.write_data_ptr(STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET, patches_did);
        w.write_usize(
            STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET,
            export_patches.len(),
        );
    }

    if let Some(did) = symbols.class_symbol_slots_data {
        w.write_data_ptr(STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET, did);
    }
    if let Some(did) = symbols.enum_symbol_slots_data {
        w.write_data_ptr(STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET, did);
    }

    w.define(module, symbols.static_tables_data, 8)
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
) -> EmitResult<(usize, Vec<PendingExportPatch>)> {
    let mut table = StructWriter::new(EXPORT_TABLE_SIZE);
    table.write_u32(EXPORT_TABLE_VERSION_OFFSET, EXPORT_TABLE_VERSION);
    let mut patches: Vec<PendingExportPatch> = Vec::new();

    // 1. Exported functions (preserve exact `roots.funcs` order so `PackMode::func_index` matches!).
    let exported_funcs: Vec<_> = roots
        .funcs
        .iter()
        .copied()
        .filter(|fid| reach.compiled_func_id(*fid).is_some())
        .collect();

    if !exported_funcs.is_empty() {
        let funcs_did = module.declare_data("__baml_export_funcs", Linkage::Local, true, false)?;
        let mut fw = StructWriter::new(exported_funcs.len() * EXPORTED_FUNC_SIZE);

        for (i, &fid) in exported_funcs.iter().enumerate() {
            let base = i * EXPORTED_FUNC_SIZE;
            let (pkg_idx, lf) = program.func(fid);
            let name = format_func_display_name(program, *pkg_idx, &lf.key);
            raw_bytes.write_str_slice(
                module,
                &mut fw,
                base + EXPORTED_FUNC_NAME_PTR_OFFSET,
                base + EXPORTED_FUNC_NAME_LEN_OFFSET,
                &name,
            )?;

            if let Some(sig) = &lf.body.signature
                && let Some(doc) = &sig.docstring
            {
                raw_bytes.write_str_slice(
                    module,
                    &mut fw,
                    base + EXPORTED_FUNC_DOC_PTR_OFFSET,
                    base + EXPORTED_FUNC_DOC_LEN_OFFSET,
                    doc,
                )?;
            }

            let compiled_func_id = reach.top_level_funcs[&fid];
            let tramp = symbols.trampolines[&compiled_func_id];
            fw.write_func_ptr(base + EXPORTED_FUNC_TRAMPOLINE_OFFSET, tramp);

            if let Some(sig) = &lf.body.signature {
                let param_count = sig.param_names.len();
                if param_count > 0 {
                    let p_sym = format!("__baml_export_func_{i}_params");
                    let p_did = module.declare_data(&p_sym, Linkage::Local, true, false)?;
                    let mut pw = StructWriter::new(param_count * EXPORTED_PARAM_SIZE);
                    for p_idx in 0..param_count {
                        let pbase = p_idx * EXPORTED_PARAM_SIZE;
                        raw_bytes.write_str_slice(
                            module,
                            &mut pw,
                            pbase + EXPORTED_PARAM_NAME_PTR_OFFSET,
                            pbase + EXPORTED_PARAM_NAME_LEN_OFFSET,
                            &sig.param_names[p_idx],
                        )?;
                        let pty_key = sig
                            .param_types
                            .get(p_idx)
                            .map_or(TypeKey::Unknown, |t| template_to_type_key(program, t));
                        let pty_idx = u32::try_from(reach.type_index(&pty_key))
                            .expect("param type index fits u32");
                        patches.push(PendingExportPatch {
                            target_data: p_did,
                            target_offset: i64::try_from(pbase + EXPORTED_PARAM_TY_OFFSET)
                                .expect("offset fits i64"),
                            type_idx: pty_idx,
                        });
                        let has_def = sig.param_has_default.get(p_idx).copied().unwrap_or(false);
                        pw.write_u8(pbase + EXPORTED_PARAM_HAS_DEFAULT_OFFSET, u8::from(has_def));
                    }
                    pw.define(module, p_did, 8)?;
                    fw.write_data_ptr(base + EXPORTED_FUNC_PARAMS_PTR_OFFSET, p_did);
                    fw.write_usize(base + EXPORTED_FUNC_PARAM_COUNT_OFFSET, param_count);
                }

                let ret_key = template_to_type_key(program, &sig.return_type);
                let ret_idx =
                    u32::try_from(reach.type_index(&ret_key)).expect("return type index fits u32");
                patches.push(PendingExportPatch {
                    target_data: funcs_did,
                    target_offset: i64::try_from(base + EXPORTED_FUNC_RETURN_TY_OFFSET)
                        .expect("offset fits i64"),
                    type_idx: ret_idx,
                });
            } else {
                let unknown_idx = u32::try_from(reach.type_index(&TypeKey::Unknown))
                    .expect("type index fits u32");
                patches.push(PendingExportPatch {
                    target_data: funcs_did,
                    target_offset: i64::try_from(base + EXPORTED_FUNC_RETURN_TY_OFFSET)
                        .expect("offset fits i64"),
                    type_idx: unknown_idx,
                });
            }
        }

        fw.define(module, funcs_did, 8)?;
        table.write_data_ptr(EXPORT_TABLE_FUNCS_PTR_OFFSET, funcs_did);
        table.write_usize(EXPORT_TABLE_FUNC_COUNT_OFFSET, exported_funcs.len());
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
            let ty_idx = u32::try_from(*reach.static_type_map.get(&key)?).ok()?;
            Some((td.name.to_string(), ty_idx))
        })
        .collect();

    if !exported_types.is_empty() {
        let types_did = module.declare_data("__baml_export_types", Linkage::Local, true, false)?;
        let mut tw = StructWriter::new(exported_types.len() * EXPORTED_TYPE_SIZE);
        for (i, (name, ty_idx)) in exported_types.iter().enumerate() {
            let base = i * EXPORTED_TYPE_SIZE;
            raw_bytes.write_str_slice(
                module,
                &mut tw,
                base + EXPORTED_TYPE_NAME_PTR_OFFSET,
                base + EXPORTED_TYPE_NAME_LEN_OFFSET,
                name,
            )?;
            patches.push(PendingExportPatch {
                target_data: types_did,
                target_offset: i64::try_from(base + EXPORTED_TYPE_TY_OFFSET)
                    .expect("offset fits i64"),
                type_idx: *ty_idx,
            });
        }
        tw.define(module, types_did, 8)?;
        table.write_data_ptr(EXPORT_TABLE_TYPES_PTR_OFFSET, types_did);
        table.write_usize(EXPORT_TABLE_TYPE_COUNT_OFFSET, exported_types.len());
    }

    // 3. Exported globals.
    if !roots.globals.is_empty() {
        let globals_did =
            module.declare_data("__baml_export_globals", Linkage::Local, true, false)?;
        let mut gw = StructWriter::new(roots.globals.len() * EXPORTED_GLOBAL_SIZE);
        for (i, &gid) in roots.globals.iter().enumerate() {
            let base = i * EXPORTED_GLOBAL_SIZE;
            let (_, lg) = program.global(gid);
            raw_bytes.write_str_slice(
                module,
                &mut gw,
                base + EXPORTED_GLOBAL_NAME_PTR_OFFSET,
                base + EXPORTED_GLOBAL_NAME_LEN_OFFSET,
                lg.name.as_str(),
            )?;
            gw.write_usize(base + EXPORTED_GLOBAL_SLOT_INDEX_OFFSET, gid.as_usize());
            let gty_key = runtime_ty_to_type_key(program, &lg.ty);
            let gty_idx =
                u32::try_from(reach.type_index(&gty_key)).expect("global type index fits u32");
            patches.push(PendingExportPatch {
                target_data: globals_did,
                target_offset: i64::try_from(base + EXPORTED_GLOBAL_TY_OFFSET)
                    .expect("offset fits i64"),
                type_idx: gty_idx,
            });
        }
        gw.define(module, globals_did, 8)?;
        table.write_data_ptr(EXPORT_TABLE_GLOBALS_PTR_OFFSET, globals_did);
        table.write_usize(EXPORT_TABLE_GLOBAL_COUNT_OFFSET, roots.globals.len());
    }

    table.define(module, symbols.export_table_data, 8)?;
    Ok((exported_funcs.len(), patches))
}

/// Emits `baml_pack_dispatch` (`PackDispatch` + `PackTarget[]`).
fn emit_pack_dispatch<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    pack: Option<&PackMode>,
    exported_func_count: usize,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let mut w = StructWriter::new(PACK_DISPATCH_SIZE);
    let root_pkg_name = program.package(program.root_package).display_name.as_str();

    match pack {
        None => {
            w.write_u32(PACK_DISPATCH_MODE_OFFSET, PACK_MODE_LIBRARY);
            raw_bytes.write_str_slice(
                module,
                &mut w,
                PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
                PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
                root_pkg_name,
            )?;
        }
        Some(PackMode::Single {
            func_index,
            display_name,
        }) => {
            if (*func_index as usize) >= exported_func_count {
                return Err(CompileError::Module(format!(
                    "PackMode::Single func_index {func_index} out of bounds (exported functions: {exported_func_count})"
                )));
            }
            w.write_u32(PACK_DISPATCH_MODE_OFFSET, PACK_MODE_SINGLE);
            raw_bytes.write_str_slice(
                module,
                &mut w,
                PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
                PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
                display_name,
            )?;
            let t_did = module.declare_data("__baml_pack_targets", Linkage::Local, false, false)?;
            let mut tw = StructWriter::new(PACK_TARGET_SIZE);
            tw.write_usize(PACK_TARGET_FUNC_INDEX_OFFSET, *func_index as usize);
            tw.define(module, t_did, 8)?;
            w.write_data_ptr(PACK_DISPATCH_TARGETS_PTR_OFFSET, t_did);
            w.write_usize(PACK_DISPATCH_TARGET_COUNT_OFFSET, 1);
        }
        Some(PackMode::Subcommands(specs)) => {
            for spec in specs {
                if (spec.func_index as usize) >= exported_func_count {
                    return Err(CompileError::Module(format!(
                        "PackMode::Subcommands `{}` func_index {} out of bounds (exported functions: {exported_func_count})",
                        spec.subcommand_name, spec.func_index
                    )));
                }
            }
            w.write_u32(PACK_DISPATCH_MODE_OFFSET, PACK_MODE_SUBCOMMANDS);
            raw_bytes.write_str_slice(
                module,
                &mut w,
                PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
                PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
                root_pkg_name,
            )?;
            if !specs.is_empty() {
                let t_did =
                    module.declare_data("__baml_pack_targets", Linkage::Local, false, false)?;
                let mut tw = StructWriter::new(specs.len() * PACK_TARGET_SIZE);
                for (i, spec) in specs.iter().enumerate() {
                    let base = i * PACK_TARGET_SIZE;
                    raw_bytes.write_str_slice(
                        module,
                        &mut tw,
                        base + PACK_TARGET_SUBCOMMAND_PTR_OFFSET,
                        base + PACK_TARGET_SUBCOMMAND_LEN_OFFSET,
                        &spec.subcommand_name,
                    )?;
                    tw.write_usize(
                        base + PACK_TARGET_FUNC_INDEX_OFFSET,
                        spec.func_index as usize,
                    );
                }
                tw.define(module, t_did, 8)?;
                w.write_data_ptr(PACK_DISPATCH_TARGETS_PTR_OFFSET, t_did);
                w.write_usize(PACK_DISPATCH_TARGET_COUNT_OFFSET, specs.len());
            }
        }
    }

    w.define(module, symbols.pack_dispatch_data, 8)
}

/// Emits `baml_global_count` (`usize` = `program.globals.len()`).
fn emit_global_count<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let mut w = StructWriter::new(8);
    w.write_usize(0, program.globals.len());
    w.define(module, symbols.global_count_data, 8)
}

/// Emits `baml_unwind_table` (`UnwindTable`).
fn emit_unwind_table<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    let mut w = StructWriter::new(UNWIND_TABLE_SIZE);
    w.write_usize(UNWIND_TABLE_ENTRIES_PTR_OFFSET, 0);
    w.write_usize(UNWIND_TABLE_ENTRY_COUNT_OFFSET, 0);
    w.define(module, symbols.unwind_table_data, 8)
}

/// Emits `baml_stack_maps` in the exact binary format decoded by
/// `bex2_heap::StackMaps::decode`:
/// `[func_count, (func_addr, site_count, (ret_offset, slot_count, slot_0, ...)*)*]`.
pub(crate) fn emit_stack_maps<M: Module>(
    module: &mut M,
    symbols: &CompiledSymbols,
    func_maps: &[FuncStackMaps],
) -> EmitResult<()> {
    let non_empty: Vec<&FuncStackMaps> = func_maps.iter().filter(|m| !m.sites.is_empty()).collect();

    let mut total_words = 1usize; // func_count
    for fm in &non_empty {
        total_words += 2; // func_addr + site_count
        for (_, slots) in &fm.sites {
            total_words += 2 + slots.len(); // ret_offset + slot_count + slots
        }
    }

    let mut w = StructWriter::new(total_words * 8);
    let mut cursor = 0usize;
    let push_word = |w: &mut StructWriter, cursor: &mut usize, val: usize| {
        w.write_usize(*cursor * 8, val);
        *cursor += 1;
    };

    push_word(&mut w, &mut cursor, non_empty.len());
    for fm in &non_empty {
        w.write_func_ptr(cursor * 8, fm.func_id);
        cursor += 1;
        push_word(&mut w, &mut cursor, fm.sites.len());
        for (ret_offset, slots) in &fm.sites {
            push_word(&mut w, &mut cursor, *ret_offset as usize);
            push_word(&mut w, &mut cursor, slots.len());
            for &slot in slots {
                push_word(&mut w, &mut cursor, slot as usize);
            }
        }
    }

    debug_assert_eq!(cursor, total_words);
    w.define(module, symbols.stack_maps_data, 8)
}
