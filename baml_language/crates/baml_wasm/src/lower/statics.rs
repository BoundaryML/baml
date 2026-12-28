//! Static data emission using relocatable [`DataSegId`] / [`DataReloc`] so BOTH
//! Option A `.o` (linked by `wasm-ld`) and dynamic `.wasm` share one code path.
//!
//! Key properties:
//! - 4-byte `FnPtr` entries in `__baml_static_fn_ptrs` (`R_WASM_TABLE_INDEX_I32`),
//!   usable directly without runtime conversion.
//! - Real exported `__baml_class_*` and `__baml_enum_*` 8-byte writable BSS slots
//!   (matching `baml_cranelift`).
//! - Real exported `BAML_PROGRAM` descriptor symbol (`no_strip: true`).

use baml_bcu::{FuncId as MirFuncId, LocalTypeDecl, TypeDefId};
use baml_mir_linker::PackageIdx;
use baml_native_plan::{
    CompileRoots,
    reach::{TypeKey, format_func_display_name, runtime_ty_to_type_key, template_to_type_key},
    reloc::link_keys,
    static_meta::{
        ClassHookFuncs, RuntimeTable, StaticMetadataPlan, prepare_static_metadata_relocated,
        prepare_static_metadata_with_surfaces,
    },
};
use bex2_abi::{
    EXPORT_TABLE_FUNC_COUNT_OFFSET, EXPORT_TABLE_FUNCS_PTR_OFFSET,
    EXPORT_TABLE_GLOBAL_COUNT_OFFSET, EXPORT_TABLE_GLOBALS_PTR_OFFSET, EXPORT_TABLE_SIZE,
    EXPORT_TABLE_TYPE_COUNT_OFFSET, EXPORT_TABLE_TYPES_PTR_OFFSET, EXPORT_TABLE_VERSION,
    EXPORT_TABLE_VERSION_OFFSET, EXPORT_TYPE_PATCH_SIZE, EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET,
    EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET, EXPORTED_FUNC_DOC_LEN_OFFSET, EXPORTED_FUNC_DOC_PTR_OFFSET,
    EXPORTED_FUNC_NAME_LEN_OFFSET, EXPORTED_FUNC_NAME_PTR_OFFSET, EXPORTED_FUNC_PARAM_COUNT_OFFSET,
    EXPORTED_FUNC_PARAMS_PTR_OFFSET, EXPORTED_FUNC_RETURN_TY_OFFSET, EXPORTED_FUNC_SIZE,
    EXPORTED_FUNC_THROWS_TY_OFFSET, EXPORTED_FUNC_TRAMPOLINE_OFFSET,
    EXPORTED_GLOBAL_NAME_LEN_OFFSET, EXPORTED_GLOBAL_NAME_PTR_OFFSET, EXPORTED_GLOBAL_SIZE,
    EXPORTED_GLOBAL_SLOT_INDEX_OFFSET, EXPORTED_GLOBAL_TY_OFFSET,
    EXPORTED_PARAM_HAS_DEFAULT_OFFSET, EXPORTED_PARAM_NAME_LEN_OFFSET,
    EXPORTED_PARAM_NAME_PTR_OFFSET, EXPORTED_PARAM_SIZE, EXPORTED_PARAM_TY_OFFSET,
    EXPORTED_TYPE_NAME_LEN_OFFSET, EXPORTED_TYPE_NAME_PTR_OFFSET, EXPORTED_TYPE_SIZE,
    EXPORTED_TYPE_TY_OFFSET, PACK_DISPATCH_MODE_OFFSET, PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
    PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET, PACK_DISPATCH_SIZE, PACK_DISPATCH_TARGET_COUNT_OFFSET,
    PACK_DISPATCH_TARGETS_PTR_OFFSET, PACK_MODE_LIBRARY, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS,
    PACK_TARGET_FUNC_INDEX_OFFSET, PACK_TARGET_SIZE, PACK_TARGET_SUBCOMMAND_LEN_OFFSET,
    PACK_TARGET_SUBCOMMAND_PTR_OFFSET, PD_DATA_BASE, PD_DATA_LEN, PD_EXPORT_TABLE_ADDR,
    PD_FLAG_CAN_COMPILE, PD_FLAG_DYNAMIC, PD_FLAGS, PD_FN_PTRS_ADDR, PD_FN_PTRS_COUNT,
    PD_GLOBAL_BASE, PD_GLOBAL_COUNT, PD_GLOBAL_DEF_COUNT, PD_HOST_IMAGE_ADDR, PD_HOST_IMAGE_LEN,
    PD_INIT_TRAMPOLINE, PD_LINK_KEYS_ADDR, PD_LINK_KEYS_LEN, PD_PACK_DISPATCH_ADDR, PD_PACKAGE_ID,
    PD_SITE_BASE, PD_SITE_COUNT, PD_SITE_TABLE_ADDR, PD_STATIC_META_ADDR, PD_STATIC_META_LEN,
    PD_STATIC_TABLES_ADDR, PD_TABLE_BASE, PD_TABLE_LEN, PD_TYPE_DEF_BASE, PD_TYPE_DEF_COUNT,
    PD_TYPE_INDEX_BASE, PD_TYPE_INDEX_COUNT, PD_VERSION, PROGRAM_DESCRIPTOR_EXPORT,
    PROGRAM_DESCRIPTOR_V2_WORDS, PROGRAM_DESCRIPTOR_VERSION, PROGRAM_DESCRIPTOR_VERSION_2,
    PROGRAM_DESCRIPTOR_WORDS, SMALL_STRING_HEADER_OFFSET, SMALL_STRING_LEN_OFFSET,
    SMALL_STRING_SIZE, SMALL_STRING_TEXT_OFFSET, STATIC_TABLES_CLASS_COUNT_OFFSET,
    STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET, STATIC_TABLES_CLASSES_PTR_OFFSET,
    STATIC_TABLES_ENUM_COUNT_OFFSET, STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET,
    STATIC_TABLES_ENUMS_PTR_OFFSET, STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET,
    STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET, STATIC_TABLES_FUNC_COUNT_OFFSET,
    STATIC_TABLES_FUNCS_PTR_OFFSET, STATIC_TABLES_INTERFACE_COUNT_OFFSET,
    STATIC_TABLES_INTERFACES_PTR_OFFSET, STATIC_TABLES_SIZE, STATIC_TABLES_STRING_COUNT_OFFSET,
    STATIC_TABLES_STRINGS_PTR_OFFSET, STATIC_TABLES_TYPE_COUNT_OFFSET,
    STATIC_TABLES_TYPES_PTR_OFFSET, STATIC_TABLES_VARIANT_COUNT_OFFSET,
    STATIC_TABLES_VARIANTS_PTR_OFFSET,
};
use bex2_heap_types::{ObjectLayout, SmallStringObject};
use rustc_hash::FxHashMap;

use super::{CompileError, ModCx, PackMode, Target, stubs::Stubs, u32_of};
use crate::{
    ir::{DataSegId, FuncId},
    module::{DataReloc, ExportedDataSym},
};

/// Segment ids of static data tables referenced by lowered code.
#[derive(Default)]
pub(crate) struct StaticLayout {
    pub(crate) classes: Option<DataSegId>,
    pub(crate) enums: Option<DataSegId>,
    pub(crate) variants: Option<DataSegId>,
    pub(crate) interfaces: Option<DataSegId>,
    pub(crate) types: Option<DataSegId>,
    pub(crate) funcs: Option<DataSegId>,
    pub(crate) strings: Option<DataSegId>,
    pub(crate) small_strings: FxHashMap<usize, DataSegId>,
    pub(crate) raw_bytes: Vec<DataSegId>,
    pub(crate) class_idx: FxHashMap<TypeDefId, u32>,
    pub(crate) enum_idx: FxHashMap<TypeDefId, u32>,
    pub(crate) variant_idx: FxHashMap<(TypeDefId, u32), u32>,
    pub(crate) interface_idx: FxHashMap<TypeDefId, u32>,
    pub(crate) raw_func_idx: FxHashMap<MirFuncId, u32>,
    pub(crate) lambda_func_idx: FxHashMap<baml_native_plan::reach::CompiledFuncId, u32>,
    pub(crate) long_string_idx: FxHashMap<usize, u32>,
}

/// Fixed-size data segment builder carrying relocations alongside raw bytes.
struct StructWriter {
    buf: Vec<u8>,
    relocs: Vec<DataReloc>,
}

impl StructWriter {
    fn new(size: usize) -> Self {
        Self {
            buf: vec![0; size],
            relocs: Vec::new(),
        }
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

    /// Writes a relocatable data pointer (`seg + addend`) into an 8-byte `AbiSlot`
    /// slot (relocation on the low 4 bytes; high 4 bytes stay 0).
    fn data_ptr(&mut self, off: usize, seg: DataSegId, addend: u32) {
        self.u64(off, 0);
        self.relocs.push(DataReloc::DataAddr {
            at: u32_of(off),
            target: seg,
            addend,
        });
    }

    /// Writes a relocatable 4-byte `u32` data address (e.g. inside `ProgramDescriptor`).
    fn data_addr_u32(&mut self, off: usize, seg: DataSegId, addend: u32) {
        self.u32(off, 0);
        self.relocs.push(DataReloc::DataAddr {
            at: u32_of(off),
            target: seg,
            addend,
        });
    }

    /// Writes a relocatable function pointer (`FuncTableIndex`) into an 8-byte `AbiSlot` slot.
    fn func_ptr_word64(&mut self, off: usize, func: FuncId) {
        self.u64(off, 0);
        self.relocs.push(DataReloc::FuncTableIndex {
            at: u32_of(off),
            func,
        });
    }

    /// Writes a relocatable 4-byte `FnPtr` (`FuncTableIndex`).
    fn func_ptr_u32(&mut self, off: usize, func: FuncId) {
        self.u32(off, 0);
        self.relocs.push(DataReloc::FuncTableIndex {
            at: u32_of(off),
            func,
        });
    }

    fn finish(self, cx: &mut ModCx<'_>, name: &str, align: u32) -> DataSegId {
        cx.mb
            .add_data_segment(name, align, self.buf, self.relocs, Vec::new())
    }
}

/// Interned byte strings referenced by the export and pack tables.
#[derive(Default)]
struct BytesPool {
    cache: FxHashMap<Vec<u8>, DataSegId>,
    counter: usize,
}

impl BytesPool {
    fn intern(&mut self, cx: &mut ModCx<'_>, bytes: &[u8]) -> Option<DataSegId> {
        if bytes.is_empty() {
            return None;
        }
        if let Some(&seg) = self.cache.get(bytes) {
            return Some(seg);
        }
        let id = self.counter;
        self.counter += 1;
        let seg = cx.mb.add_data_segment(
            format!(".rodata.baml_str_{id}"),
            1,
            bytes.to_vec(),
            Vec::new(),
            Vec::new(),
        );
        self.cache.insert(bytes.to_vec(), seg);
        Some(seg)
    }

    fn str_slice(
        &mut self,
        cx: &mut ModCx<'_>,
        w: &mut StructWriter,
        ptr_off: usize,
        len_off: usize,
        text: &str,
    ) {
        if let Some(seg) = self.intern(cx, text.as_bytes()) {
            w.data_ptr(ptr_off, seg, 0);
        }
        w.usize(len_off, text.len());
    }
}

/// Runs the backend-independent static metadata planner.
pub(crate) fn prepare_plan(cx: &mut ModCx<'_>, stubs: &Stubs) -> StaticMetadataPlan<FuncId> {
    let mut hooks: FxHashMap<TypeDefId, ClassHookFuncs<FuncId>> = FxHashMap::default();
    for h in &stubs.class_hooks {
        let e = hooks.entry(h.class).or_default();
        e[h.kind as usize] = Some((h.target, h.func));
    }
    let bep092: FxHashMap<MirFuncId, FuncId> =
        stubs.bep092.iter().map(|b| (b.fid, b.import)).collect();
    if matches!(cx.target, Target::StaticWithImage(_)) {
        prepare_static_metadata_with_surfaces(
            cx.program,
            cx.reach,
            &stubs.trampolines,
            &hooks,
            &bep092,
        )
    } else {
        prepare_static_metadata_relocated(
            cx.program,
            cx.reach,
            &stubs.trampolines,
            &hooks,
            &bep092,
            &cx.reloc,
        )
    }
}

/// Emits all static data segments and the `BAML_PROGRAM` descriptor; returns the
/// descriptor's [`DataSegId`].
#[allow(clippy::too_many_lines)]
pub(crate) fn emit_statics(
    cx: &mut ModCx<'_>,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    plan: &StaticMetadataPlan<FuncId>,
    stubs: &Stubs,
) -> Result<DataSegId, CompileError> {
    let mut pool = BytesPool::default();

    let meta_seg = cx.mb.add_data_segment(
        ".rodata.__baml_static_meta",
        8,
        plan.meta_bytes.clone(),
        Vec::new(),
        Vec::new(),
    );

    // Emit 4-byte `FnPtr` entries (`R_WASM_TABLE_INDEX_I32`) directly.
    let fn_ptrs_seg = if plan.fn_ptrs.is_empty() {
        None
    } else {
        let mut w = StructWriter::new(plan.fn_ptrs.len() * 4);
        for (i, &f) in plan.fn_ptrs.iter().enumerate() {
            w.func_ptr_u32(i * 4, f);
        }
        Some(w.finish(cx, ".rodata.__baml_static_fn_ptrs", 4))
    };

    let zeroed_table = |cx: &mut ModCx<'_>, name: &str, count: usize| -> Option<DataSegId> {
        if count == 0 {
            None
        } else {
            Some(
                cx.mb
                    .add_data_segment(name, 8, vec![0u8; count * 8], Vec::new(), Vec::new()),
            )
        }
    };

    let tlen = |rt: RuntimeTable| plan.table_lens[rt as usize];
    cx.statics = StaticLayout {
        classes: zeroed_table(
            cx,
            ".bss.__baml_static_classes",
            tlen(RuntimeTable::Classes),
        ),
        enums: zeroed_table(cx, ".bss.__baml_static_enums", tlen(RuntimeTable::Enums)),
        variants: zeroed_table(
            cx,
            ".bss.__baml_static_variants",
            tlen(RuntimeTable::Variants),
        ),
        interfaces: zeroed_table(
            cx,
            ".bss.__baml_static_interfaces",
            tlen(RuntimeTable::Interfaces),
        ),
        types: zeroed_table(cx, ".bss.__baml_static_types", tlen(RuntimeTable::Types)),
        funcs: zeroed_table(cx, ".bss.__baml_static_funcs", tlen(RuntimeTable::Funcs)),
        strings: zeroed_table(
            cx,
            ".bss.__baml_static_strings",
            tlen(RuntimeTable::Strings),
        ),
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

    // Emit one real exported 8-byte writable BSS symbol per class/enum
    // (`__baml_class_*` / `__baml_enum_*`), identical to `baml_cranelift`!
    // Each symbol is in its own data segment (or separate exported symbol) so
    // `wasm-ld` resolves every `std_*` and user BEP-092 crate reference directly,
    // and `materialize_static_metadata` fills every slot via `__baml_*_symbol_slots`.
    let emit_symbol_slots =
        |cx: &mut ModCx<'_>, kind: &str, names: &[String]| -> Option<DataSegId> {
            if names.is_empty() {
                return None;
            }
            let mut ptrs = StructWriter::new(names.len() * 8);
            for (i, sym_name) in names.iter().enumerate() {
                let slot_seg = cx.mb.add_data_segment(
                    format!(".bss.{sym_name}"),
                    8,
                    vec![0u8; 8],
                    Vec::new(),
                    vec![ExportedDataSym {
                        name: sym_name.clone(),
                        offset: 0,
                        size: 8,
                        no_strip: false,
                    }],
                );
                ptrs.data_ptr(i * 8, slot_seg, 0);
            }
            Some(ptrs.finish(cx, &format!(".rodata.__baml_{kind}_symbol_slots"), 8))
        };
    let class_slots = emit_symbol_slots(cx, "class", &plan.class_symbols);
    let enum_slots = emit_symbol_slots(cx, "enum", &plan.enum_symbols);

    // Inline static SmallStringObjects.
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
        let seg = w.finish(cx, &format!(".rodata.__baml_sstr_{idx}"), 16);
        cx.statics.small_strings.insert(idx, seg);
    }

    for (idx, bytes) in cx.reach.raw_bytes.iter().enumerate() {
        let data = if bytes.is_empty() {
            vec![0u8]
        } else {
            bytes.clone()
        };
        let seg = cx.mb.add_data_segment(
            format!(".rodata.__baml_bytes_{idx}"),
            1,
            data,
            Vec::new(),
            Vec::new(),
        );
        cx.statics.raw_bytes.push(seg);
    }

    let no_roots = CompileRoots::default();
    let export_roots = if matches!(cx.target, Target::Dynamic(_)) {
        &no_roots
    } else {
        roots
    };
    let (exported_count, export_table_seg, patches) =
        emit_export_table(cx, &mut pool, export_roots, stubs);

    let mut t = StructWriter::new(STATIC_TABLES_SIZE);
    let st = &cx.statics;
    for (seg_opt, ptr_off, count_off, count) in [
        (
            st.classes,
            STATIC_TABLES_CLASSES_PTR_OFFSET,
            STATIC_TABLES_CLASS_COUNT_OFFSET,
            tlen(RuntimeTable::Classes),
        ),
        (
            st.enums,
            STATIC_TABLES_ENUMS_PTR_OFFSET,
            STATIC_TABLES_ENUM_COUNT_OFFSET,
            tlen(RuntimeTable::Enums),
        ),
        (
            st.variants,
            STATIC_TABLES_VARIANTS_PTR_OFFSET,
            STATIC_TABLES_VARIANT_COUNT_OFFSET,
            tlen(RuntimeTable::Variants),
        ),
        (
            st.interfaces,
            STATIC_TABLES_INTERFACES_PTR_OFFSET,
            STATIC_TABLES_INTERFACE_COUNT_OFFSET,
            tlen(RuntimeTable::Interfaces),
        ),
        (
            st.types,
            STATIC_TABLES_TYPES_PTR_OFFSET,
            STATIC_TABLES_TYPE_COUNT_OFFSET,
            tlen(RuntimeTable::Types),
        ),
        (
            st.funcs,
            STATIC_TABLES_FUNCS_PTR_OFFSET,
            STATIC_TABLES_FUNC_COUNT_OFFSET,
            tlen(RuntimeTable::Funcs),
        ),
        (
            st.strings,
            STATIC_TABLES_STRINGS_PTR_OFFSET,
            STATIC_TABLES_STRING_COUNT_OFFSET,
            tlen(RuntimeTable::Strings),
        ),
    ] {
        if let Some(seg) = seg_opt {
            t.data_ptr(ptr_off, seg, 0);
            t.usize(count_off, count);
        }
    }
    if !patches.is_empty() {
        let mut pw = StructWriter::new(patches.len() * EXPORT_TYPE_PATCH_SIZE);
        for (i, &(target_seg, target_off, ty)) in patches.iter().enumerate() {
            let base = i * EXPORT_TYPE_PATCH_SIZE;
            pw.data_ptr(
                base + EXPORT_TYPE_PATCH_TARGET_SLOT_OFFSET,
                target_seg,
                target_off,
            );
            pw.u32(base + EXPORT_TYPE_PATCH_TYPE_IDX_OFFSET, ty);
        }
        let patch_seg = pw.finish(cx, ".rodata.__baml_export_patches", 8);
        t.data_ptr(STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET, patch_seg, 0);
        t.usize(STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET, patches.len());
    }
    if let Some(seg) = class_slots {
        t.data_ptr(STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET, seg, 0);
    }
    if let Some(seg) = enum_slots {
        t.data_ptr(STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET, seg, 0);
    }
    let tables_seg = t.finish(cx, ".rodata.__baml_static_tables", 8);

    let pack_seg = emit_pack_dispatch(cx, &mut pool, pack, exported_count)?;

    // Build `BAML_PROGRAM` descriptor (v1 for plain static, v2 for dynamic / runtime-compile).
    let is_v2 = !matches!(cx.target, Target::Static);
    let num_words = if is_v2 {
        PROGRAM_DESCRIPTOR_V2_WORDS
    } else {
        PROGRAM_DESCRIPTOR_WORDS
    };
    let mut dw = StructWriter::new(num_words * 4);
    let bases = cx.mb.bases();

    dw.u32(
        PD_VERSION * 4,
        if is_v2 {
            PROGRAM_DESCRIPTOR_VERSION_2
        } else {
            PROGRAM_DESCRIPTOR_VERSION
        },
    );
    dw.data_addr_u32(PD_STATIC_META_ADDR * 4, meta_seg, 0);
    dw.u32(PD_STATIC_META_LEN * 4, u32_of(plan.meta_bytes.len()));
    if let Some(seg) = fn_ptrs_seg {
        dw.data_addr_u32(PD_FN_PTRS_ADDR * 4, seg, 0);
    }
    dw.u32(PD_FN_PTRS_COUNT * 4, u32_of(plan.fn_ptrs.len()));
    dw.data_addr_u32(PD_STATIC_TABLES_ADDR * 4, tables_seg, 0);
    dw.relocs.push(DataReloc::SiteTableAddr {
        at: u32_of(PD_SITE_TABLE_ADDR * 4),
    });
    dw.u32(PD_SITE_BASE * 4, bases.site_base);
    dw.relocs.push(DataReloc::SiteCount {
        at: u32_of(PD_SITE_COUNT * 4),
    });
    if let Some(init_tramp) = stubs.init_trampoline {
        dw.func_ptr_u32(PD_INIT_TRAMPOLINE * 4, init_tramp);
    }
    dw.data_addr_u32(PD_EXPORT_TABLE_ADDR * 4, export_table_seg, 0);
    dw.data_addr_u32(PD_PACK_DISPATCH_ADDR * 4, pack_seg, 0);
    dw.u32(PD_GLOBAL_COUNT * 4, u32_of(cx.program.globals.len()));
    dw.u32(PD_DATA_BASE * 4, bases.data_base);
    dw.relocs.push(DataReloc::DataLen {
        at: u32_of(PD_DATA_LEN * 4),
    });
    dw.u32(PD_TABLE_BASE * 4, bases.table_base);
    dw.relocs.push(DataReloc::TableLen {
        at: u32_of(PD_TABLE_LEN * 4),
    });

    if is_v2 {
        fill_descriptor_v2(cx, plan, &mut dw);
    }

    let desc_size = u32_of(dw.buf.len());
    let desc_seg = cx.mb.add_data_segment(
        ".rodata.BAML_PROGRAM",
        8,
        dw.buf,
        dw.relocs,
        vec![ExportedDataSym {
            name: PROGRAM_DESCRIPTOR_EXPORT.to_string(),
            offset: 0,
            size: desc_size,
            no_strip: true,
        }],
    );
    Ok(desc_seg)
}

fn fill_descriptor_v2(
    cx: &mut ModCx<'_>,
    plan: &StaticMetadataPlan<FuncId>,
    dw: &mut StructWriter,
) {
    let program = cx.program;
    let type_index_count = u32_of(cx.reach.static_types.len());
    let (defines, image) = match cx.target {
        Target::Static => return,
        Target::StaticWithImage(image) => {
            dw.u32(PD_FLAGS * 4, PD_FLAG_CAN_COMPILE);
            dw.u32(PD_PACKAGE_ID * 4, cx.reloc.package(program.root_package));
            dw.u32(PD_TYPE_DEF_BASE * 4, 0);
            dw.u32(PD_TYPE_DEF_COUNT * 4, u32_of(program.type_defs.len()));
            dw.u32(PD_GLOBAL_BASE * 4, 0);
            dw.u32(PD_GLOBAL_DEF_COUNT * 4, u32_of(program.globals.len()));
            let all: Vec<PackageIdx> = program.packages.iter().map(|p| p.idx).collect();
            (all, Some(image.clone()))
        }
        Target::Dynamic(spec) => {
            dw.u32(PD_FLAGS * 4, PD_FLAG_DYNAMIC);
            dw.u32(PD_PACKAGE_ID * 4, cx.reloc.package(spec.package));
            dw.u32(PD_TYPE_DEF_BASE * 4, spec.type_def_base);
            dw.u32(PD_TYPE_DEF_COUNT * 4, spec.type_def_count);
            dw.u32(PD_GLOBAL_BASE * 4, spec.global_base);
            dw.u32(PD_GLOBAL_DEF_COUNT * 4, spec.global_count);
            let used = (0..program.globals.len())
                .map(|g| cx.reloc.global_slot(baml_bcu::GlobalId::new(u32_of(g))) + 1)
                .max()
                .unwrap_or(0);
            dw.u32(
                PD_GLOBAL_COUNT * 4,
                u32_of(used).max(spec.global_base + spec.global_count),
            );
            (vec![spec.package], None)
        }
    };
    dw.u32(PD_TYPE_INDEX_BASE * 4, cx.reloc.type_index_base);
    dw.u32(PD_TYPE_INDEX_COUNT * 4, type_index_count);
    let keys = link_keys(program, cx.reach, plan, &cx.reloc, &defines);
    let key_bytes = borsh::to_vec(&keys).expect("link keys serialize");
    let key_len = u32_of(key_bytes.len());
    let key_seg = cx.mb.add_data_segment(
        ".rodata.__baml_link_keys",
        8,
        key_bytes,
        Vec::new(),
        Vec::new(),
    );
    dw.data_addr_u32(PD_LINK_KEYS_ADDR * 4, key_seg, 0);
    dw.u32(PD_LINK_KEYS_LEN * 4, key_len);
    if let Some(image) = image {
        let img_len = u32_of(image.len());
        let img_seg = cx.mb.add_data_segment(
            ".rodata.__baml_host_image",
            8,
            image,
            Vec::new(),
            Vec::new(),
        );
        dw.data_addr_u32(PD_HOST_IMAGE_ADDR * 4, img_seg, 0);
        dw.u32(PD_HOST_IMAGE_LEN * 4, img_len);
    }
}

/// Writes the export table. Returns `(exported_func_count, export_table_seg, patches)`
/// where each patch is `(target_seg, byte_offset_in_seg, type_index)`.
#[allow(clippy::too_many_lines)]
fn emit_export_table(
    cx: &mut ModCx<'_>,
    pool: &mut BytesPool,
    roots: &CompileRoots,
    stubs: &Stubs,
) -> (usize, DataSegId, Vec<(DataSegId, u32, u32)>) {
    let program = cx.program;
    let reach = cx.reach;
    let mut table = StructWriter::new(EXPORT_TABLE_SIZE);
    table.u32(EXPORT_TABLE_VERSION_OFFSET, EXPORT_TABLE_VERSION);
    let mut patches: Vec<(DataSegId, u32, u32)> = Vec::new();
    let type_idx = |k: &TypeKey| u32_of(reach.static_types.index(k));

    let exported_funcs: Vec<MirFuncId> = roots
        .funcs
        .iter()
        .copied()
        .filter(|fid| reach.compiled_func_id(*fid).is_some())
        .collect();
    if !exported_funcs.is_empty() {
        let mut fw = StructWriter::new(exported_funcs.len() * EXPORTED_FUNC_SIZE);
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
            let cfid = reach
                .compiled_func_id(fid)
                .expect("filtered to compiled funcs");
            let tramp = stubs.trampolines[&cfid];
            fw.func_ptr_word64(base + EXPORTED_FUNC_TRAMPOLINE_OFFSET, tramp);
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
                            .map_or(TypeKey::Unknown, template_to_type_key);
                        pw_patches.push((pbase + EXPORTED_PARAM_TY_OFFSET, type_idx(&key)));
                        let has_def = sig.param_has_default.get(p).copied().unwrap_or(false);
                        pw.u8(pbase + EXPORTED_PARAM_HAS_DEFAULT_OFFSET, u8::from(has_def));
                    }
                    let pa = pw.finish(cx, &format!(".rodata.__baml_eparams_{i}"), 8);
                    patches.extend(pw_patches.into_iter().map(|(o, t)| (pa, u32_of(o), t)));
                    fw.data_ptr(base + EXPORTED_FUNC_PARAMS_PTR_OFFSET, pa, 0);
                    fw.usize(base + EXPORTED_FUNC_PARAM_COUNT_OFFSET, n);
                }
                let rk = template_to_type_key(&sig.return_type);
                fw_patches.push((base + EXPORTED_FUNC_RETURN_TY_OFFSET, type_idx(&rk)));
                let tk = template_to_type_key(&sig.throws_type);
                fw_patches.push((base + EXPORTED_FUNC_THROWS_TY_OFFSET, type_idx(&tk)));
            } else {
                fw_patches.push((
                    base + EXPORTED_FUNC_RETURN_TY_OFFSET,
                    type_idx(&TypeKey::Unknown),
                ));
                fw_patches.push((
                    base + EXPORTED_FUNC_THROWS_TY_OFFSET,
                    type_idx(&TypeKey::Unknown),
                ));
            }
        }
        let fa = fw.finish(cx, ".rodata.__baml_exported_funcs", 8);
        patches.extend(fw_patches.into_iter().map(|(o, t)| (fa, u32_of(o), t)));
        table.data_ptr(EXPORT_TABLE_FUNCS_PTR_OFFSET, fa, 0);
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
            let idx = u32::try_from(reach.static_types.get(&key)?).ok()?;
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
        let ta = tw.finish(cx, ".rodata.__baml_exported_types", 8);
        patches.extend(rel.into_iter().map(|(o, t)| (ta, u32_of(o), t)));
        table.data_ptr(EXPORT_TABLE_TYPES_PTR_OFFSET, ta, 0);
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
            let k = runtime_ty_to_type_key(&lg.ty);
            rel.push((base + EXPORTED_GLOBAL_TY_OFFSET, type_idx(&k)));
        }
        let ga = gw.finish(cx, ".rodata.__baml_exported_globals", 8);
        patches.extend(rel.into_iter().map(|(o, t)| (ga, u32_of(o), t)));
        table.data_ptr(EXPORT_TABLE_GLOBALS_PTR_OFFSET, ga, 0);
        table.usize(EXPORT_TABLE_GLOBAL_COUNT_OFFSET, roots.globals.len());
    }

    let table_seg = table.finish(cx, ".rodata.__baml_export_table", 8);
    (exported_funcs.len(), table_seg, patches)
}

fn emit_pack_dispatch(
    cx: &mut ModCx<'_>,
    pool: &mut BytesPool,
    pack: Option<&PackMode>,
    exported: usize,
) -> Result<DataSegId, CompileError> {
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
            let ta = tw.finish(cx, ".rodata.__baml_pack_targets", 8);
            w.data_ptr(PACK_DISPATCH_TARGETS_PTR_OFFSET, ta, 0);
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
                let ta = tw.finish(cx, ".rodata.__baml_pack_targets", 8);
                w.data_ptr(PACK_DISPATCH_TARGETS_PTR_OFFSET, ta, 0);
                w.usize(PACK_DISPATCH_TARGET_COUNT_OFFSET, specs.len());
            }
        }
    }
    Ok(w.finish(cx, ".rodata.__baml_pack_dispatch", 8))
}
