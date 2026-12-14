//! Static data: the Borsh metadata blob, the function-pointer array, the
//! pointer tables the runtime fills in, small strings, raw byte blobs, the
//! export table, the pack dispatch table, and the program descriptor.
//!
//! The layouts are those of the native backend's `rodata.rs` with the wasm32
//! rule from `WASM_BACKEND.md` ("One layout for both pointer widths"): every
//! pointer is a `u32` absolute address in an 8-byte slot, and a function
//! pointer is a table index in an 8-byte slot. Every function referenced from
//! data is placed in the element segment.

use baml_bcu::{FuncId as MirFuncId, LocalTypeDecl, TypeDefId};
use baml_mir_linker::PackageIdx;
use baml_native_plan::{
    CompileRoots,
    reach::{TypeKey, format_func_display_name, runtime_ty_to_type_key, template_to_type_key},
    reloc::link_keys,
    static_meta::{ClassHookFuncs, StaticMetadataPlan, prepare_static_metadata_relocated},
};
use bex2_abi::{
    EXPORT_TABLE_VERSION, PACK_MODE_LIBRARY, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS, PD_DATA_BASE,
    PD_DATA_LEN, PD_EXPORT_TABLE_ADDR, PD_FLAG_CAN_COMPILE, PD_FLAG_DYNAMIC, PD_FLAGS,
    PD_FN_PTRS_ADDR, PD_FN_PTRS_COUNT, PD_GLOBAL_BASE, PD_GLOBAL_COUNT, PD_GLOBAL_DEF_COUNT,
    PD_HOST_IMAGE_ADDR, PD_HOST_IMAGE_LEN, PD_INIT_TRAMPOLINE, PD_LINK_KEYS_ADDR, PD_LINK_KEYS_LEN,
    PD_PACK_DISPATCH_ADDR, PD_PACKAGE_ID, PD_SITE_BASE, PD_SITE_COUNT, PD_SITE_TABLE_ADDR,
    PD_STATIC_META_ADDR, PD_STATIC_META_LEN, PD_STATIC_TABLES_ADDR, PD_TABLE_BASE, PD_TABLE_LEN,
    PD_TYPE_DEF_BASE, PD_TYPE_DEF_COUNT, PD_TYPE_INDEX_BASE, PD_TYPE_INDEX_COUNT, PD_VERSION,
    PROGRAM_DESCRIPTOR_V2_WORDS, PROGRAM_DESCRIPTOR_VERSION, PROGRAM_DESCRIPTOR_VERSION_2,
    PROGRAM_DESCRIPTOR_WORDS,
};
use bex2_heap_types::{ObjectLayout, SmallStringObject};
use rustc_hash::FxHashMap;

use super::{CompileError, ModCx, PackMode, Target, stubs::Stubs, u32_of};

/// Field offsets and sizes of the `bex2_abi` structs this module writes, taken
/// with `offset_of!` and `size_of` (`bex2_abi` keeps no offset constants).
mod abi_layout {
    use std::mem::{offset_of, size_of};

    use bex2_abi::{
        ExportTable, ExportTypePatch, ExportedFunc, ExportedGlobal, ExportedParam, ExportedType,
        PackDispatch, PackTarget, StaticRuntimeTables,
    };
    use bex2_heap_types::SmallStringObject;

    pub(super) const EXPORTED_FUNC_DOC_LEN_OFFSET: usize = offset_of!(ExportedFunc, doc_len);
    pub(super) const EXPORTED_FUNC_DOC_PTR_OFFSET: usize = offset_of!(ExportedFunc, doc_ptr);
    pub(super) const EXPORTED_FUNC_NAME_LEN_OFFSET: usize = offset_of!(ExportedFunc, name_len);
    pub(super) const EXPORTED_FUNC_NAME_PTR_OFFSET: usize = offset_of!(ExportedFunc, name_ptr);
    pub(super) const EXPORTED_FUNC_PARAMS_PTR_OFFSET: usize = offset_of!(ExportedFunc, params_ptr);
    pub(super) const EXPORTED_FUNC_PARAM_COUNT_OFFSET: usize =
        offset_of!(ExportedFunc, param_count);
    pub(super) const EXPORTED_FUNC_RETURN_TY_OFFSET: usize = offset_of!(ExportedFunc, return_ty);
    pub(super) const EXPORTED_FUNC_SIZE: usize = size_of::<ExportedFunc>();
    pub(super) const EXPORTED_FUNC_TRAMPOLINE_OFFSET: usize = offset_of!(ExportedFunc, trampoline);
    pub(super) const EXPORTED_GLOBAL_NAME_LEN_OFFSET: usize = offset_of!(ExportedGlobal, name_len);
    pub(super) const EXPORTED_GLOBAL_NAME_PTR_OFFSET: usize = offset_of!(ExportedGlobal, name_ptr);
    pub(super) const EXPORTED_GLOBAL_SIZE: usize = size_of::<ExportedGlobal>();
    pub(super) const EXPORTED_GLOBAL_SLOT_INDEX_OFFSET: usize =
        offset_of!(ExportedGlobal, slot_index);
    pub(super) const EXPORTED_GLOBAL_TY_OFFSET: usize = offset_of!(ExportedGlobal, ty);
    pub(super) const EXPORTED_PARAM_HAS_DEFAULT_OFFSET: usize =
        offset_of!(ExportedParam, has_default);
    pub(super) const EXPORTED_PARAM_NAME_LEN_OFFSET: usize = offset_of!(ExportedParam, name_len);
    pub(super) const EXPORTED_PARAM_NAME_PTR_OFFSET: usize = offset_of!(ExportedParam, name_ptr);
    pub(super) const EXPORTED_PARAM_SIZE: usize = size_of::<ExportedParam>();
    pub(super) const EXPORTED_PARAM_TY_OFFSET: usize = offset_of!(ExportedParam, ty);
    pub(super) const EXPORTED_TYPE_NAME_LEN_OFFSET: usize = offset_of!(ExportedType, name_len);
    pub(super) const EXPORTED_TYPE_NAME_PTR_OFFSET: usize = offset_of!(ExportedType, name_ptr);
    pub(super) const EXPORTED_TYPE_SIZE: usize = size_of::<ExportedType>();
    pub(super) const EXPORTED_TYPE_TY_OFFSET: usize = offset_of!(ExportedType, ty);
    pub(super) const EXPORT_TABLE_FUNCS_PTR_OFFSET: usize = offset_of!(ExportTable, funcs_ptr);
    pub(super) const EXPORT_TABLE_FUNC_COUNT_OFFSET: usize = offset_of!(ExportTable, func_count);
    pub(super) const EXPORT_TABLE_GLOBALS_PTR_OFFSET: usize = offset_of!(ExportTable, globals_ptr);
    pub(super) const EXPORT_TABLE_GLOBAL_COUNT_OFFSET: usize =
        offset_of!(ExportTable, global_count);
    pub(super) const EXPORT_TABLE_SIZE: usize = size_of::<ExportTable>();
    pub(super) const EXPORT_TABLE_TYPES_PTR_OFFSET: usize = offset_of!(ExportTable, types_ptr);
    pub(super) const EXPORT_TABLE_TYPE_COUNT_OFFSET: usize = offset_of!(ExportTable, type_count);
    pub(super) const EXPORT_TABLE_VERSION_OFFSET: usize = offset_of!(ExportTable, version);
    pub(super) const EXPORT_TYPE_PATCH_SIZE: usize = size_of::<ExportTypePatch>();
    pub(super) const EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET: usize =
        offset_of!(ExportTypePatch, target_slot);
    pub(super) const EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET: usize =
        offset_of!(ExportTypePatch, type_idx);
    pub(super) const PACK_DISPATCH_MODE_OFFSET: usize = offset_of!(PackDispatch, mode);
    pub(super) const PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET: usize =
        offset_of!(PackDispatch, program_name_len);
    pub(super) const PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET: usize =
        offset_of!(PackDispatch, program_name_ptr);
    pub(super) const PACK_DISPATCH_SIZE: usize = size_of::<PackDispatch>();
    pub(super) const PACK_DISPATCH_TARGETS_PTR_OFFSET: usize =
        offset_of!(PackDispatch, targets_ptr);
    pub(super) const PACK_DISPATCH_TARGET_COUNT_OFFSET: usize =
        offset_of!(PackDispatch, target_count);
    pub(super) const PACK_TARGET_FUNC_INDEX_OFFSET: usize = offset_of!(PackTarget, func_index);
    pub(super) const PACK_TARGET_SIZE: usize = size_of::<PackTarget>();
    pub(super) const PACK_TARGET_SUBCOMMAND_LEN_OFFSET: usize =
        offset_of!(PackTarget, subcommand_len);
    pub(super) const PACK_TARGET_SUBCOMMAND_PTR_OFFSET: usize =
        offset_of!(PackTarget, subcommand_ptr);
    pub(super) const SMALL_STRING_HEADER_OFFSET: usize = 0;
    pub(super) const SMALL_STRING_LEN_OFFSET: usize = offset_of!(SmallStringObject, len);
    pub(super) const SMALL_STRING_SIZE: usize = size_of::<SmallStringObject>();
    pub(super) const SMALL_STRING_TEXT_OFFSET: usize = offset_of!(SmallStringObject, text);
    pub(super) const STATIC_TABLES_CLASSES_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, classes_ptr);
    pub(super) const STATIC_TABLES_CLASS_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, class_count);
    pub(super) const STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, class_symbol_slots_ptr);
    pub(super) const STATIC_TABLES_ENUMS_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, enums_ptr);
    pub(super) const STATIC_TABLES_ENUM_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, enum_count);
    pub(super) const STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, enum_symbol_slots_ptr);
    pub(super) const STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, export_type_patches_ptr);
    pub(super) const STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, export_type_patch_count);
    pub(super) const STATIC_TABLES_FUNCS_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, funcs_ptr);
    pub(super) const STATIC_TABLES_FUNC_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, func_count);
    pub(super) const STATIC_TABLES_INTERFACES_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, interfaces_ptr);
    pub(super) const STATIC_TABLES_INTERFACE_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, interface_count);
    pub(super) const STATIC_TABLES_SIZE: usize = size_of::<StaticRuntimeTables>();
    pub(super) const STATIC_TABLES_STRINGS_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, strings_ptr);
    pub(super) const STATIC_TABLES_STRING_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, string_count);
    pub(super) const STATIC_TABLES_TYPES_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, types_ptr);
    pub(super) const STATIC_TABLES_TYPE_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, type_count);
    pub(super) const STATIC_TABLES_VARIANTS_PTR_OFFSET: usize =
        offset_of!(StaticRuntimeTables, variants_ptr);
    pub(super) const STATIC_TABLES_VARIANT_COUNT_OFFSET: usize =
        offset_of!(StaticRuntimeTables, variant_count);
}

#[allow(clippy::wildcard_imports)]
use abi_layout::*;

use crate::{ir::FuncId, module::FinishValue};

/// Addresses of the static data the lowering refers to. A table address of 0
/// means the table is empty and absent.
#[derive(Default)]
pub(crate) struct StaticLayout {
    pub(crate) classes: u32,
    pub(crate) enums: u32,
    pub(crate) variants: u32,
    pub(crate) interfaces: u32,
    pub(crate) types: u32,
    pub(crate) funcs: u32,
    pub(crate) strings: u32,
    /// Small string objects by `reach.strings` index.
    pub(crate) small_strings: FxHashMap<usize, u32>,
    /// Raw byte blobs by `reach.raw_bytes` index.
    pub(crate) raw_bytes: Vec<u32>,
    pub(crate) class_idx: FxHashMap<TypeDefId, u32>,
    pub(crate) enum_idx: FxHashMap<TypeDefId, u32>,
    pub(crate) variant_idx: FxHashMap<(TypeDefId, u32), u32>,
    pub(crate) interface_idx: FxHashMap<TypeDefId, u32>,
    pub(crate) raw_func_idx: FxHashMap<MirFuncId, u32>,
    pub(crate) lambda_func_idx: FxHashMap<baml_native_plan::reach::CompiledFuncId, u32>,
    pub(crate) long_string_idx: FxHashMap<usize, u32>,
}

/// A fixed-size structure under construction.
struct StructWriter {
    buf: Vec<u8>,
}

impl StructWriter {
    fn new(size: usize) -> Self {
        StructWriter { buf: vec![0; size] }
    }

    fn u8(&mut self, off: usize, v: u8) {
        self.buf[off] = v;
    }

    fn u32(&mut self, off: usize, v: u32) {
        self.buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, off: usize, v: u64) {
        self.buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }

    fn usize(&mut self, off: usize, v: usize) {
        self.u64(off, v as u64);
    }

    /// An absolute address or table index in an 8-byte slot.
    fn ptr(&mut self, off: usize, addr: u32) {
        self.u64(off, u64::from(addr));
    }
}

/// Interned byte strings referenced by the export and pack tables.
#[derive(Default)]
struct BytesPool {
    cache: FxHashMap<Vec<u8>, u32>,
}

impl BytesPool {
    fn intern(&mut self, cx: &mut ModCx<'_>, bytes: &[u8]) -> u32 {
        if bytes.is_empty() {
            return 0;
        }
        if let Some(&a) = self.cache.get(bytes) {
            return a;
        }
        let a = cx.mb.add_data(bytes, 1);
        self.cache.insert(bytes.to_vec(), a);
        a
    }

    fn str_slice(
        &mut self,
        cx: &mut ModCx<'_>,
        w: &mut StructWriter,
        ptr_off: usize,
        len_off: usize,
        text: &str,
    ) {
        let a = self.intern(cx, text.as_bytes());
        w.ptr(ptr_off, a);
        w.usize(len_off, text.len());
    }
}

/// Runs the backend-independent static metadata planner with wasm function
/// ids for trampolines, class hooks, and BEP-092 functions.
pub(crate) fn prepare_plan(cx: &mut ModCx<'_>, stubs: &Stubs) -> StaticMetadataPlan<FuncId> {
    let mut hooks: FxHashMap<TypeDefId, ClassHookFuncs<FuncId>> = FxHashMap::default();
    for h in &stubs.class_hooks {
        let e = hooks.entry(h.class).or_default();
        let slot = Some((h.target_fid, h.func));
        match h.kind {
            baml_native_plan::symbol_names::ClassHookKind::FromJson => e.from_json = slot,
            baml_native_plan::symbol_names::ClassHookKind::ToJson => e.to_json = slot,
            baml_native_plan::symbol_names::ClassHookKind::Eq => e.eq = slot,
            baml_native_plan::symbol_names::ClassHookKind::Hash => e.hash = slot,
            baml_native_plan::symbol_names::ClassHookKind::ToString => e.to_string = slot,
            baml_native_plan::symbol_names::ClassHookKind::Cleanup => e.cleanup = slot,
        }
    }
    let bep092: FxHashMap<MirFuncId, FuncId> =
        stubs.bep092.iter().map(|b| (b.fid, b.import)).collect();
    prepare_static_metadata_relocated(
        cx.program,
        cx.reach,
        &stubs.trampolines,
        &hooks,
        &bep092,
        &cx.reloc,
    )
}

/// Places all static data and the descriptor; returns the descriptor's
/// address.
#[allow(clippy::too_many_lines)]
pub(crate) fn emit_statics(
    cx: &mut ModCx<'_>,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    plan: &StaticMetadataPlan<FuncId>,
    stubs: &Stubs,
) -> Result<u32, CompileError> {
    let mut pool = BytesPool::default();

    let meta_addr = cx.mb.add_data(&plan.meta_bytes, 8);

    let fn_ptrs_addr = if plan.fn_ptrs.is_empty() {
        0
    } else {
        let mut w = StructWriter::new(plan.fn_ptrs.len() * 8);
        for (i, &f) in plan.fn_ptrs.iter().enumerate() {
            let idx = cx.mb.table_index(f);
            w.ptr(i * 8, idx);
        }
        cx.mb.add_data(&w.buf, 8)
    };

    let zeroed = |cx: &mut ModCx<'_>, count: usize| -> u32 {
        if count == 0 {
            0
        } else {
            cx.mb.add_data(&vec![0u8; count * 8], 8)
        }
    };
    let s = StaticLayout {
        classes: zeroed(cx, plan.class_count),
        enums: zeroed(cx, plan.enum_count),
        variants: zeroed(cx, plan.variant_count),
        interfaces: zeroed(cx, plan.interface_count),
        types: zeroed(cx, plan.type_count),
        funcs: zeroed(cx, plan.func_count),
        strings: zeroed(cx, plan.long_string_count),
        small_strings: FxHashMap::default(),
        raw_bytes: Vec::new(),
        class_idx: plan.class_idx.clone(),
        enum_idx: plan.enum_idx.clone(),
        variant_idx: plan.variant_idx.clone(),
        interface_idx: plan.interface_idx.clone(),
        raw_func_idx: plan.raw_func_idx.clone(),
        lambda_func_idx: plan.lambda_func_idx.clone(),
        long_string_idx: plan.long_string_idx.clone(),
    };
    cx.statics = s;

    // One zeroed 8-byte symbol slot per class and enum, and arrays of their
    // addresses, which the runtime fills in at registration.
    let symbol_slots = |cx: &mut ModCx<'_>, n: usize| -> u32 {
        if n == 0 {
            return 0;
        }
        let first = cx.mb.add_data(&vec![0u8; n * 8], 8);
        let mut w = StructWriter::new(n * 8);
        for i in 0..n {
            w.ptr(i * 8, first + u32_of(i * 8));
        }
        cx.mb.add_data(&w.buf, 8)
    };
    let class_slots = symbol_slots(cx, plan.class_symbols.len());
    let enum_slots = symbol_slots(cx, plan.enum_symbols.len());

    for (idx, text) in cx.reach.strings.iter().enumerate() {
        let bytes = text.as_bytes();
        if bytes.len() > SmallStringObject::MAX_LEN {
            continue;
        }
        let mut w = StructWriter::new(SMALL_STRING_SIZE);
        w.u8(SMALL_STRING_HEADER_OFFSET, ObjectLayout::SmallString as u8);
        w.u8(SMALL_STRING_HEADER_OFFSET + 1, 0);
        w.u8(
            SMALL_STRING_LEN_OFFSET,
            u8::try_from(bytes.len()).expect("small string length fits u8"),
        );
        w.buf[SMALL_STRING_TEXT_OFFSET..SMALL_STRING_TEXT_OFFSET + bytes.len()]
            .copy_from_slice(bytes);
        let a = cx.mb.add_data(&w.buf, 16);
        cx.statics.small_strings.insert(idx, a);
    }
    for bytes in &cx.reach.raw_bytes {
        let a = if bytes.is_empty() {
            cx.mb.add_data(&[0], 1)
        } else {
            cx.mb.add_data(bytes, 1)
        };
        cx.statics.raw_bytes.push(a);
    }

    // A dynamic package is reached through its package object, not through
    // the export table.
    let no_roots = CompileRoots::default();
    let export_roots = if matches!(cx.target, Target::Dynamic(_)) {
        &no_roots
    } else {
        roots
    };
    let (exported_count, export_table, patches) =
        emit_export_table(cx, &mut pool, export_roots, stubs);

    let mut t = StructWriter::new(STATIC_TABLES_SIZE);
    let st = &cx.statics;
    for (addr, ptr_off, count_off, count) in [
        (
            st.classes,
            STATIC_TABLES_CLASSES_PTR_OFFSET,
            STATIC_TABLES_CLASS_COUNT_OFFSET,
            plan.class_count,
        ),
        (
            st.enums,
            STATIC_TABLES_ENUMS_PTR_OFFSET,
            STATIC_TABLES_ENUM_COUNT_OFFSET,
            plan.enum_count,
        ),
        (
            st.variants,
            STATIC_TABLES_VARIANTS_PTR_OFFSET,
            STATIC_TABLES_VARIANT_COUNT_OFFSET,
            plan.variant_count,
        ),
        (
            st.interfaces,
            STATIC_TABLES_INTERFACES_PTR_OFFSET,
            STATIC_TABLES_INTERFACE_COUNT_OFFSET,
            plan.interface_count,
        ),
        (
            st.types,
            STATIC_TABLES_TYPES_PTR_OFFSET,
            STATIC_TABLES_TYPE_COUNT_OFFSET,
            plan.type_count,
        ),
        (
            st.funcs,
            STATIC_TABLES_FUNCS_PTR_OFFSET,
            STATIC_TABLES_FUNC_COUNT_OFFSET,
            plan.func_count,
        ),
        (
            st.strings,
            STATIC_TABLES_STRINGS_PTR_OFFSET,
            STATIC_TABLES_STRING_COUNT_OFFSET,
            plan.long_string_count,
        ),
    ] {
        if addr != 0 {
            t.ptr(ptr_off, addr);
            t.usize(count_off, count);
        }
    }
    if !patches.is_empty() {
        let mut pw = StructWriter::new(patches.len() * EXPORT_TYPE_PATCH_SIZE);
        for (i, &(target, ty)) in patches.iter().enumerate() {
            let base = i * EXPORT_TYPE_PATCH_SIZE;
            pw.ptr(base + EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET, target);
            pw.u32(base + EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET, ty);
        }
        let a = cx.mb.add_data(&pw.buf, 8);
        t.ptr(STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET, a);
        t.usize(STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET, patches.len());
    }
    if class_slots != 0 {
        t.ptr(STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET, class_slots);
    }
    if enum_slots != 0 {
        t.ptr(STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET, enum_slots);
    }
    let tables_addr = cx.mb.add_data(&t.buf, 8);

    let pack_addr = emit_pack_dispatch(cx, &mut pool, pack, exported_count)?;

    let init_index = match stubs.init_trampoline {
        Some(f) => cx.mb.table_index(f),
        None => 0,
    };
    let bases = cx.mb.bases();
    let mut words = [0u32; PROGRAM_DESCRIPTOR_WORDS];
    words[PD_VERSION] = PROGRAM_DESCRIPTOR_VERSION;
    words[PD_STATIC_META_ADDR] = meta_addr;
    words[PD_STATIC_META_LEN] = u32_of(plan.meta_bytes.len());
    words[PD_FN_PTRS_ADDR] = fn_ptrs_addr;
    words[PD_FN_PTRS_COUNT] = u32_of(plan.fn_ptrs.len());
    words[PD_STATIC_TABLES_ADDR] = tables_addr;
    words[PD_SITE_BASE] = bases.site_base;
    words[PD_INIT_TRAMPOLINE] = init_index;
    words[PD_EXPORT_TABLE_ADDR] = export_table;
    words[PD_PACK_DISPATCH_ADDR] = pack_addr;
    words[PD_GLOBAL_COUNT] = u32_of(cx.program.globals.len());
    words[PD_DATA_BASE] = bases.data_base;
    words[PD_TABLE_BASE] = bases.table_base;
    let v2 = descriptor_v2(cx, plan, words);
    let bytes: Vec<u8> = match &v2 {
        Some(v2) => v2.iter().flat_map(|w| w.to_le_bytes()).collect(),
        None => words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let desc = cx.mb.add_data(&bytes, 8);
    for (word, v) in [
        (PD_SITE_TABLE_ADDR, FinishValue::SiteTableAddr),
        (PD_SITE_COUNT, FinishValue::SiteCount),
        (PD_DATA_LEN, FinishValue::DataLen),
        (PD_TABLE_LEN, FinishValue::TableLen),
    ] {
        cx.mb.patch_on_finish(desc + u32_of(word * 4), v);
    }
    Ok(desc)
}

/// The version 2 descriptor words for a module that is not a plain static
/// program, or `None` for one (which keeps version 1).
fn descriptor_v2(
    cx: &mut ModCx<'_>,
    plan: &StaticMetadataPlan<FuncId>,
    v1: [u32; PROGRAM_DESCRIPTOR_WORDS],
) -> Option<[u32; PROGRAM_DESCRIPTOR_V2_WORDS]> {
    let mut w = [0u32; PROGRAM_DESCRIPTOR_V2_WORDS];
    w[..PROGRAM_DESCRIPTOR_WORDS].copy_from_slice(&v1);
    w[PD_VERSION] = PROGRAM_DESCRIPTOR_VERSION_2;
    let program = cx.program;
    let type_index_count = u32_of(cx.reach.static_types.len());
    let (defines, image) = match cx.target {
        Target::Static => return None,
        Target::StaticWithImage(image) => {
            w[PD_FLAGS] = PD_FLAG_CAN_COMPILE;
            w[PD_PACKAGE_ID] = cx.reloc.package(program.root_package);
            w[PD_TYPE_DEF_BASE] = 0;
            w[PD_TYPE_DEF_COUNT] = u32_of(program.type_defs.len());
            w[PD_GLOBAL_BASE] = 0;
            w[PD_GLOBAL_DEF_COUNT] = u32_of(program.globals.len());
            let all: Vec<PackageIdx> = program.packages.iter().map(|p| p.idx).collect();
            (all, Some(image.clone()))
        }
        Target::Dynamic(spec) => {
            w[PD_FLAGS] = PD_FLAG_DYNAMIC;
            w[PD_PACKAGE_ID] = cx.reloc.package(spec.package);
            w[PD_TYPE_DEF_BASE] = spec.type_def_base;
            w[PD_TYPE_DEF_COUNT] = spec.type_def_count;
            w[PD_GLOBAL_BASE] = spec.global_base;
            w[PD_GLOBAL_DEF_COUNT] = spec.global_count;
            // One past the last slot the module uses.
            let used = (0..program.globals.len())
                .map(|g| cx.reloc.global_slot(baml_bcu::GlobalId::new(u32_of(g))) + 1)
                .max()
                .unwrap_or(0);
            w[PD_GLOBAL_COUNT] = u32_of(used).max(spec.global_base + spec.global_count);
            (vec![spec.package], None)
        }
    };
    w[PD_TYPE_INDEX_BASE] = cx.reloc.type_index_base;
    w[PD_TYPE_INDEX_COUNT] = type_index_count;
    let keys = link_keys(program, cx.reach, plan, &cx.reloc, &defines);
    let key_bytes = borsh::to_vec(&keys).expect("link keys serialize");
    w[PD_LINK_KEYS_ADDR] = cx.mb.add_data(&key_bytes, 8);
    w[PD_LINK_KEYS_LEN] = u32_of(key_bytes.len());
    if let Some(image) = image {
        w[PD_HOST_IMAGE_ADDR] = cx.mb.add_data(&image, 8);
        w[PD_HOST_IMAGE_LEN] = u32_of(image.len());
    }
    Some(w)
}

/// Writes the export table. Returns the number of exported functions, the
/// table's address, and the type patches as (absolute slot address, type
/// index).
#[allow(clippy::too_many_lines)]
fn emit_export_table(
    cx: &mut ModCx<'_>,
    pool: &mut BytesPool,
    roots: &CompileRoots,
    stubs: &Stubs,
) -> (usize, u32, Vec<(u32, u32)>) {
    let program = cx.program;
    let reach = cx.reach;
    let mut table = StructWriter::new(EXPORT_TABLE_SIZE);
    table.u32(EXPORT_TABLE_VERSION_OFFSET, EXPORT_TABLE_VERSION);
    let mut patches = Vec::new();
    let type_idx = |k: &TypeKey| u32_of(reach.type_index(k));

    let exported_funcs: Vec<MirFuncId> = roots
        .funcs
        .iter()
        .copied()
        .filter(|fid| reach.compiled_func_id(*fid).is_some())
        .collect();
    if !exported_funcs.is_empty() {
        let mut fw = StructWriter::new(exported_funcs.len() * EXPORTED_FUNC_SIZE);
        // Patches into `fw` are relative until `fw` is placed.
        let mut fw_patches: Vec<(usize, u32)> = Vec::new();
        for (i, &fid) in exported_funcs.iter().enumerate() {
            let base = i * EXPORTED_FUNC_SIZE;
            let (pkg_idx, lf) = program.func(fid);
            let name = format_func_display_name(program, *pkg_idx, &lf.key);
            pool.str_slice(
                cx,
                &mut fw,
                base + EXPORTED_FUNC_NAME_PTR_OFFSET,
                base + EXPORTED_FUNC_NAME_LEN_OFFSET,
                &name,
            );
            if let Some(sig) = &lf.body.signature
                && let Some(doc) = &sig.docstring
            {
                pool.str_slice(
                    cx,
                    &mut fw,
                    base + EXPORTED_FUNC_DOC_PTR_OFFSET,
                    base + EXPORTED_FUNC_DOC_LEN_OFFSET,
                    doc,
                );
            }
            let cfid = reach.top_level_funcs[&fid];
            let tramp = stubs.trampolines[&cfid];
            let ti = cx.mb.table_index(tramp);
            fw.ptr(base + EXPORTED_FUNC_TRAMPOLINE_OFFSET, ti);
            if let Some(sig) = &lf.body.signature {
                let n = sig.param_names.len();
                if n > 0 {
                    let mut pw = StructWriter::new(n * EXPORTED_PARAM_SIZE);
                    let mut pw_patches = Vec::new();
                    for p in 0..n {
                        let pbase = p * EXPORTED_PARAM_SIZE;
                        pool.str_slice(
                            cx,
                            &mut pw,
                            pbase + EXPORTED_PARAM_NAME_PTR_OFFSET,
                            pbase + EXPORTED_PARAM_NAME_LEN_OFFSET,
                            &sig.param_names[p],
                        );
                        let key = sig
                            .param_types
                            .get(p)
                            .map_or(TypeKey::Unknown, |t| template_to_type_key(program, t));
                        pw_patches.push((pbase + EXPORTED_PARAM_TY_OFFSET, type_idx(&key)));
                        let has_def = sig.param_has_default.get(p).copied().unwrap_or(false);
                        pw.u8(pbase + EXPORTED_PARAM_HAS_DEFAULT_OFFSET, u8::from(has_def));
                    }
                    let pa = cx.mb.add_data(&pw.buf, 8);
                    patches.extend(pw_patches.into_iter().map(|(o, t)| (pa + u32_of(o), t)));
                    fw.ptr(base + EXPORTED_FUNC_PARAMS_PTR_OFFSET, pa);
                    fw.usize(base + EXPORTED_FUNC_PARAM_COUNT_OFFSET, n);
                }
                let rk = template_to_type_key(program, &sig.return_type);
                fw_patches.push((base + EXPORTED_FUNC_RETURN_TY_OFFSET, type_idx(&rk)));
            } else {
                fw_patches.push((
                    base + EXPORTED_FUNC_RETURN_TY_OFFSET,
                    type_idx(&TypeKey::Unknown),
                ));
            }
        }
        let fa = cx.mb.add_data(&fw.buf, 8);
        patches.extend(fw_patches.into_iter().map(|(o, t)| (fa + u32_of(o), t)));
        table.ptr(EXPORT_TABLE_FUNCS_PTR_OFFSET, fa);
        table.usize(EXPORT_TABLE_FUNC_COUNT_OFFSET, exported_funcs.len());
    }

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
            let idx = u32::try_from(*reach.static_type_map.get(&key)?).ok()?;
            Some((td.name.to_string(), idx))
        })
        .collect();
    if !exported_types.is_empty() {
        let mut tw = StructWriter::new(exported_types.len() * EXPORTED_TYPE_SIZE);
        let mut rel = Vec::new();
        for (i, (name, idx)) in exported_types.iter().enumerate() {
            let base = i * EXPORTED_TYPE_SIZE;
            pool.str_slice(
                cx,
                &mut tw,
                base + EXPORTED_TYPE_NAME_PTR_OFFSET,
                base + EXPORTED_TYPE_NAME_LEN_OFFSET,
                name,
            );
            rel.push((base + EXPORTED_TYPE_TY_OFFSET, *idx));
        }
        let ta = cx.mb.add_data(&tw.buf, 8);
        patches.extend(rel.into_iter().map(|(o, t)| (ta + u32_of(o), t)));
        table.ptr(EXPORT_TABLE_TYPES_PTR_OFFSET, ta);
        table.usize(EXPORT_TABLE_TYPE_COUNT_OFFSET, exported_types.len());
    }

    if !roots.globals.is_empty() {
        let mut gw = StructWriter::new(roots.globals.len() * EXPORTED_GLOBAL_SIZE);
        let mut rel = Vec::new();
        for (i, &gid) in roots.globals.iter().enumerate() {
            let base = i * EXPORTED_GLOBAL_SIZE;
            let (_, lg) = program.global(gid);
            pool.str_slice(
                cx,
                &mut gw,
                base + EXPORTED_GLOBAL_NAME_PTR_OFFSET,
                base + EXPORTED_GLOBAL_NAME_LEN_OFFSET,
                lg.name.as_str(),
            );
            gw.usize(
                base + EXPORTED_GLOBAL_SLOT_INDEX_OFFSET,
                cx.reloc.global_slot(gid),
            );
            let k = runtime_ty_to_type_key(program, &lg.ty);
            rel.push((base + EXPORTED_GLOBAL_TY_OFFSET, type_idx(&k)));
        }
        let ga = cx.mb.add_data(&gw.buf, 8);
        patches.extend(rel.into_iter().map(|(o, t)| (ga + u32_of(o), t)));
        table.ptr(EXPORT_TABLE_GLOBALS_PTR_OFFSET, ga);
        table.usize(EXPORT_TABLE_GLOBAL_COUNT_OFFSET, roots.globals.len());
    }

    let addr = cx.mb.add_data(&table.buf, 8);
    (exported_funcs.len(), addr, patches)
}

fn emit_pack_dispatch(
    cx: &mut ModCx<'_>,
    pool: &mut BytesPool,
    pack: Option<&PackMode>,
    exported: usize,
) -> Result<u32, CompileError> {
    let mut w = StructWriter::new(PACK_DISPATCH_SIZE);
    let root_name = cx
        .program
        .package(cx.program.root_package)
        .display_name
        .as_str()
        .to_string();
    match pack {
        None => {
            w.u32(PACK_DISPATCH_MODE_OFFSET, PACK_MODE_LIBRARY);
            pool.str_slice(
                cx,
                &mut w,
                PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
                PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
                &root_name,
            );
        }
        Some(PackMode::Single {
            func_index,
            display_name,
        }) => {
            if *func_index as usize >= exported {
                return Err(CompileError::Module(format!(
                    "PackMode::Single func_index {func_index} out of bounds (exported functions: {exported})"
                )));
            }
            w.u32(PACK_DISPATCH_MODE_OFFSET, PACK_MODE_SINGLE);
            pool.str_slice(
                cx,
                &mut w,
                PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
                PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
                display_name,
            );
            let mut tw = StructWriter::new(PACK_TARGET_SIZE);
            tw.usize(PACK_TARGET_FUNC_INDEX_OFFSET, *func_index as usize);
            let ta = cx.mb.add_data(&tw.buf, 8);
            w.ptr(PACK_DISPATCH_TARGETS_PTR_OFFSET, ta);
            w.usize(PACK_DISPATCH_TARGET_COUNT_OFFSET, 1);
        }
        Some(PackMode::Subcommands(specs)) => {
            for s in specs {
                if s.func_index as usize >= exported {
                    return Err(CompileError::Module(format!(
                        "PackMode::Subcommands `{}` func_index {} out of bounds (exported functions: {exported})",
                        s.subcommand_name, s.func_index
                    )));
                }
            }
            w.u32(PACK_DISPATCH_MODE_OFFSET, PACK_MODE_SUBCOMMANDS);
            pool.str_slice(
                cx,
                &mut w,
                PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
                PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
                &root_name,
            );
            if !specs.is_empty() {
                let mut tw = StructWriter::new(specs.len() * PACK_TARGET_SIZE);
                for (i, s) in specs.iter().enumerate() {
                    let base = i * PACK_TARGET_SIZE;
                    pool.str_slice(
                        cx,
                        &mut tw,
                        base + PACK_TARGET_SUBCOMMAND_PTR_OFFSET,
                        base + PACK_TARGET_SUBCOMMAND_LEN_OFFSET,
                        &s.subcommand_name,
                    );
                    tw.usize(base + PACK_TARGET_FUNC_INDEX_OFFSET, s.func_index as usize);
                }
                let ta = cx.mb.add_data(&tw.buf, 8);
                w.ptr(PACK_DISPATCH_TARGETS_PTR_OFFSET, ta);
                w.usize(PACK_DISPATCH_TARGET_COUNT_OFFSET, specs.len());
            }
        }
    }
    Ok(cx.mb.add_data(&w.buf, 8))
}
