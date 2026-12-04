//! Byte-exact `.rodata` descriptor emission for `bex2_heap_types` structures,
//! export tables, `baml pack` dispatch tables, unwind tables, and GC stack maps.

use baml_bcu::{LocalTypeDecl, TypeDefId, mir::TyTemplate};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use bex2_heap_types::{
    exports::{
        EXPORT_TABLE_FUNC_COUNT_OFFSET, EXPORT_TABLE_FUNCS_PTR_OFFSET,
        EXPORT_TABLE_GLOBAL_COUNT_OFFSET, EXPORT_TABLE_GLOBALS_PTR_OFFSET, EXPORT_TABLE_SIZE,
        EXPORT_TABLE_TYPE_COUNT_OFFSET, EXPORT_TABLE_TYPES_PTR_OFFSET, EXPORT_TABLE_VERSION,
        EXPORT_TABLE_VERSION_OFFSET, EXPORTED_FUNC_DOC_LEN_OFFSET, EXPORTED_FUNC_DOC_PTR_OFFSET,
        EXPORTED_FUNC_NAME_LEN_OFFSET, EXPORTED_FUNC_NAME_PTR_OFFSET,
        EXPORTED_FUNC_PARAM_COUNT_OFFSET, EXPORTED_FUNC_PARAMS_PTR_OFFSET,
        EXPORTED_FUNC_RETURN_TY_OFFSET, EXPORTED_FUNC_SIZE, EXPORTED_FUNC_TRAMPOLINE_OFFSET,
        EXPORTED_GLOBAL_NAME_LEN_OFFSET, EXPORTED_GLOBAL_NAME_PTR_OFFSET, EXPORTED_GLOBAL_SIZE,
        EXPORTED_GLOBAL_SLOT_INDEX_OFFSET, EXPORTED_GLOBAL_TY_OFFSET,
        EXPORTED_PARAM_HAS_DEFAULT_OFFSET, EXPORTED_PARAM_NAME_LEN_OFFSET,
        EXPORTED_PARAM_NAME_PTR_OFFSET, EXPORTED_PARAM_SIZE, EXPORTED_PARAM_TY_OFFSET,
        EXPORTED_TYPE_NAME_LEN_OFFSET, EXPORTED_TYPE_NAME_PTR_OFFSET, EXPORTED_TYPE_SIZE,
        EXPORTED_TYPE_TY_OFFSET, PACK_DISPATCH_MODE_OFFSET, PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET,
        PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET, PACK_DISPATCH_SIZE,
        PACK_DISPATCH_TARGET_COUNT_OFFSET, PACK_DISPATCH_TARGETS_PTR_OFFSET, PACK_MODE_LIBRARY,
        PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS, PACK_TARGET_FUNC_INDEX_OFFSET, PACK_TARGET_SIZE,
        PACK_TARGET_SUBCOMMAND_LEN_OFFSET, PACK_TARGET_SUBCOMMAND_PTR_OFFSET,
        UNWIND_TABLE_ENTRIES_PTR_OFFSET, UNWIND_TABLE_ENTRY_COUNT_OFFSET, UNWIND_TABLE_SIZE,
    },
    layout::{
        CLASS_CLEANUP_FN_OFFSET, CLASS_EQ_FN_OFFSET, CLASS_FIELD_COUNT_OFFSET,
        CLASS_FIELDS_PTR_OFFSET, CLASS_FROM_JSON_FN_OFFSET, CLASS_GENERIC_COUNT_OFFSET,
        CLASS_HAS_CLEANUP_OFFSET, CLASS_HEADER_OFFSET, CLASS_IS_ENUM_OFFSET, CLASS_IS_PANIC_OFFSET,
        CLASS_JSON_OMIT_NULLS_OFFSET, CLASS_NAME_LEN_OFFSET, CLASS_NAME_PTR_OFFSET,
        CLASS_PACKAGE_LEN_OFFSET, CLASS_PACKAGE_PTR_OFFSET, CLASS_SIZE, CLASS_TO_JSON_FN_OFFSET,
        CLASS_TO_STRING_FN_OFFSET, CLASS_VARIANT_COUNT_OFFSET, CLASS_VARIANTS_PTR_OFFSET,
        ENUM_VARIANT_CLASS_OFFSET, ENUM_VARIANT_DISCRIMINANT_OFFSET, ENUM_VARIANT_HEADER_OFFSET,
        ENUM_VARIANT_JSON_NAME_LEN_OFFSET, ENUM_VARIANT_JSON_NAME_PTR_OFFSET,
        ENUM_VARIANT_NAME_LEN_OFFSET, ENUM_VARIANT_NAME_PTR_OFFSET, ENUM_VARIANT_SIZE,
        FIELD_DESC_FLAGS_OFFSET, FIELD_DESC_JSON_NAME_LEN_OFFSET, FIELD_DESC_JSON_NAME_PTR_OFFSET,
        FIELD_DESC_NAME_LEN_OFFSET, FIELD_DESC_NAME_PTR_OFFSET, FIELD_DESC_SIZE,
        FIELD_DESC_TY_OFFSET, FIELD_FLAG_FALLBACK, FIELD_FLAG_FLATTEN, FIELD_FLAG_JSON_OMIT_NULL,
        FIELD_FLAG_OPTIONAL, FIELD_FLAG_SKIP, IMPL_RULE_FIELD_COUNT_OFFSET,
        IMPL_RULE_FIELD_OFFSETS_PTR_OFFSET, IMPL_RULE_FOR_CLASS_OFFSET, IMPL_RULE_FOR_TY_OFFSET,
        IMPL_RULE_METHOD_COUNT_OFFSET, IMPL_RULE_METHODS_PTR_OFFSET, IMPL_RULE_SIZE,
        INTERFACE_DEFAULT_METHODS_PTR_OFFSET, INTERFACE_FIELD_COUNT_OFFSET,
        INTERFACE_HEADER_OFFSET, INTERFACE_METHOD_COUNT_OFFSET, INTERFACE_NAME_LEN_OFFSET,
        INTERFACE_NAME_PTR_OFFSET, INTERFACE_RULE_COUNT_OFFSET, INTERFACE_RULES_PTR_OFFSET,
        INTERFACE_SIZE, RAW_FUNCTION_FN_PTR_OFFSET, RAW_FUNCTION_HEADER_OFFSET,
        RAW_FUNCTION_NAME_LEN_OFFSET, RAW_FUNCTION_NAME_PTR_OFFSET, RAW_FUNCTION_SIZE,
        STRING_BYTE_LEN_OFFSET, STRING_DATA_OFFSET, STRING_HEADER_OFFSET, TYPE_ARGS_LEN_OFFSET,
        TYPE_ARGS_PTR_OFFSET, TYPE_CLASS_OFFSET, TYPE_FLAGS_OFFSET, TYPE_HEADER_OFFSET,
        TYPE_INTERFACE_OFFSET, TYPE_KIND_OFFSET, TYPE_LITERAL_PAYLOAD_OFFSET,
        TYPE_LITERAL_TAG_OFFSET, TYPE_SIZE,
    },
    object::{StringObject, TYPE_FLAG_ERASED, TYPE_FLAG_LITERAL_BIGINT, TypeKind},
    value::{ObjectHeader, fnv1a_27, tag},
};
use cranelift_module::{DataDescription, DataId, FuncId as ClFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

use crate::{
    CompileError, CompileRoots, PackMode,
    reach::{
        ReachableSet, TypeKey, compute_may_park, export_func_name, format_func_display_name,
        runtime_ty_to_type_key, template_to_type_key,
    },
    symbols::CompiledSymbols,
};

type EmitResult<T> = Result<T, CompileError>;

/// Collected per-function GC stack-map sites ready for encoding into `baml_stack_maps`.
#[derive(Debug, Clone)]
pub(crate) struct FuncStackMaps {
    pub func_id: ClFuncId,
    /// `(return_address_offset_in_func, encoded_slot_words)` sorted by offset.
    pub sites: Vec<(u32, Vec<u32>)>,
}

/// Helper for assembling fixed-layout C-ABI structs with relocations in `.rodata`.
struct StructWriter {
    buf: Vec<u8>,
    data_relocs: Vec<(u32, DataId)>,
    func_relocs: Vec<(u32, ClFuncId)>,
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
        self.data_relocs
            .push((u32::try_from(offset).expect("offset fits u32"), target));
    }

    fn write_func_ptr(&mut self, offset: usize, target: ClFuncId) {
        self.func_relocs
            .push((u32::try_from(offset).expect("offset fits u32"), target));
    }

    fn define<M: Module>(self, module: &mut M, data_id: DataId, align: u64) -> EmitResult<()> {
        let mut desc = DataDescription::new();
        desc.define(self.buf.into_boxed_slice());
        desc.set_align(align);
        for (off, target) in self.data_relocs {
            let gv = module.declare_data_in_data(target, &mut desc);
            desc.write_data_addr(off, gv, 0);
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

/// Emits all static `.rodata` descriptors (strings, classes, enums, interfaces,
/// types, raw functions, export tables, pack dispatch, global count, unwind table).
pub(crate) fn emit_all_rodata<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    let mut raw_bytes = RawBytesPool::new();

    emit_static_strings(module, reach, symbols)?;
    emit_static_types(module, &mut raw_bytes, reach, symbols)?;
    emit_classes_and_enums(module, &mut raw_bytes, program, reach, symbols)?;
    emit_interfaces(module, &mut raw_bytes, program, reach, symbols)?;
    emit_raw_functions(module, &mut raw_bytes, program, reach, symbols)?;
    let exported_func_count =
        emit_export_table(module, &mut raw_bytes, program, roots, reach, symbols)?;
    emit_export_ext(module, &mut raw_bytes, program, roots, reach, symbols)?;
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

/// Emits static `StringObject`s with precomputed `fnv1a_27` hash in header bits `32..58`.
fn emit_static_strings<M: Module>(
    module: &mut M,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for (idx, text) in reach.strings.iter().enumerate() {
        let bytes = text.as_bytes();
        let alloc_size = StringObject::alloc_size(bytes.len());
        let mut w = StructWriter::new(alloc_size);
        let hash = fnv1a_27(bytes);
        let header = ObjectHeader::with_payload(tag::STRING, hash);
        w.write_usize(STRING_HEADER_OFFSET, header.0);
        w.write_usize(STRING_BYTE_LEN_OFFSET, bytes.len());
        w.buf[STRING_DATA_OFFSET..STRING_DATA_OFFSET + bytes.len()].copy_from_slice(bytes);
        w.define(module, symbols.string_data[idx], 16)?;
    }
    Ok(())
}

/// Emits deduplicated static `TypeObject`s and any helper pointer arrays.
fn emit_static_types<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for (idx, key) in reach.static_types.iter().enumerate() {
        let mut w = StructWriter::new(TYPE_SIZE);
        w.write_usize(TYPE_HEADER_OFFSET, ObjectHeader::new(tag::TYPE).0);

        let kind = match key {
            TypeKey::Null => TypeKind::Null,
            TypeKey::Bool => TypeKind::Bool,
            TypeKey::Int => TypeKind::Int,
            TypeKey::Float => TypeKind::Float,
            TypeKey::String => TypeKind::String,
            TypeKey::Bytes => TypeKind::Bytes,
            TypeKey::Bigint => TypeKind::Bigint,
            TypeKey::Class(tid, args) => {
                if let Some(&cls_did) = symbols.class_data.get(tid) {
                    w.write_data_ptr(TYPE_CLASS_OFFSET, cls_did);
                }
                emit_type_args_array(module, &mut w, idx, args, reach, symbols)?;
                TypeKind::Class
            }
            TypeKey::Enum(tid) => {
                if let Some(&cls_did) = symbols.class_data.get(tid) {
                    w.write_data_ptr(TYPE_CLASS_OFFSET, cls_did);
                }
                TypeKind::Enum
            }
            TypeKey::Interface(tid, args) => {
                if let Some(&iface_did) = symbols.interface_data.get(tid) {
                    w.write_data_ptr(TYPE_INTERFACE_OFFSET, iface_did);
                }
                emit_type_args_array(module, &mut w, idx, args, reach, symbols)?;
                TypeKind::Interface
            }
            TypeKey::Array(inner) => {
                emit_type_args_array(
                    module,
                    &mut w,
                    idx,
                    std::slice::from_ref(inner.as_ref()),
                    reach,
                    symbols,
                )?;
                TypeKind::Array
            }
            TypeKey::Map(k, v) => {
                let pair = [k.as_ref().clone(), v.as_ref().clone()];
                emit_type_args_array(module, &mut w, idx, &pair, reach, symbols)?;
                TypeKind::Map
            }
            TypeKey::Tuple(elems) => {
                emit_type_args_array(module, &mut w, idx, elems, reach, symbols)?;
                TypeKind::Tuple
            }
            TypeKey::Optional(inner) => {
                emit_type_args_array(
                    module,
                    &mut w,
                    idx,
                    std::slice::from_ref(inner.as_ref()),
                    reach,
                    symbols,
                )?;
                TypeKind::Optional
            }
            TypeKey::Union(members) => {
                emit_type_args_array(module, &mut w, idx, members, reach, symbols)?;
                TypeKind::Union
            }
            TypeKey::LiteralInt(n) => {
                #[allow(clippy::cast_sign_loss)]
                w.write_u64(TYPE_LITERAL_PAYLOAD_OFFSET, *n as u64);
                TypeKind::LiteralInt
            }
            TypeKey::LiteralBool(b) => {
                w.write_u64(TYPE_LITERAL_PAYLOAD_OFFSET, u64::from(*b));
                TypeKind::LiteralBool
            }
            TypeKey::LiteralFloat(bits) => {
                w.write_u64(TYPE_LITERAL_PAYLOAD_OFFSET, *bits);
                TypeKind::LiteralFloat
            }
            TypeKey::LiteralString(s) => {
                w.write_usize(TYPE_LITERAL_TAG_OFFSET, s.len());
                if let Some(bytes_did) = raw_bytes.intern(module, s.as_bytes())? {
                    w.write_data_ptr(TYPE_LITERAL_PAYLOAD_OFFSET, bytes_did);
                }
                TypeKind::LiteralString
            }
            TypeKey::LiteralBigint(s) => {
                w.write_u32(TYPE_FLAGS_OFFSET, TYPE_FLAG_LITERAL_BIGINT);
                w.write_usize(TYPE_LITERAL_TAG_OFFSET, s.len());
                if let Some(bytes_did) = raw_bytes.intern(module, s.as_bytes())? {
                    w.write_data_ptr(TYPE_LITERAL_PAYLOAD_OFFSET, bytes_did);
                }
                TypeKind::Bigint
            }
            TypeKey::Function => TypeKind::Function,
            TypeKey::Future => TypeKind::Future,
            TypeKey::Unknown => TypeKind::Unknown,
            TypeKey::Erased => {
                w.write_u32(TYPE_FLAGS_OFFSET, TYPE_FLAG_ERASED);
                TypeKind::Unknown
            }
            TypeKey::Never => TypeKind::Never,
            TypeKey::Type => TypeKind::Type,
        };

        w.write_u32(TYPE_KIND_OFFSET, kind as u32);
        w.define(module, symbols.type_data[idx], 16)?;
    }
    Ok(())
}

fn emit_type_args_array<M: Module>(
    module: &mut M,
    parent: &mut StructWriter,
    owner_idx: usize,
    args: &[TypeKey],
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    if args.is_empty() {
        return Ok(());
    }
    let arr_sym = format!("__baml_ty_{owner_idx}_args");
    let arr_did = module.declare_data(&arr_sym, Linkage::Local, false, false)?;
    let mut arr = StructWriter::new(args.len() * 8);
    for (i, arg) in args.iter().enumerate() {
        let target_did = symbols.type_data[reach.type_index(arg)];
        arr.write_data_ptr(i * 8, target_did);
    }
    arr.define(module, arr_did, 8)?;
    parent.write_data_ptr(TYPE_ARGS_PTR_OFFSET, arr_did);
    parent.write_usize(TYPE_ARGS_LEN_OFFSET, args.len());
    Ok(())
}

/// Emits `ClassObject`, `FieldDesc[]`, and `EnumVariantObject[]` descriptors.
fn emit_classes_and_enums<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for &tid in &reach.types {
        let (pkg_idx, td) = program.type_def(tid);
        let pkg = program.package(*pkg_idx);
        let pkg_name = pkg.display_name.as_str();
        let is_panic_class = matches!(
            pkg.kind,
            PackageKind::Language(baml_base::LangPackage::Baml)
        ) && td.namespace.first().is_some_and(|n| n.as_str() == "panics");

        match &td.decl {
            LocalTypeDecl::Class(cls) => {
                let class_did = symbols.class_data[&tid];
                let mut w = StructWriter::new(CLASS_SIZE);
                // Store `tid.raw()` in the 27-bit header payload for fast `TypeTag` / `SwitchKey::Class`.
                let hdr = ObjectHeader::with_payload(tag::CLASS, tid.raw());
                w.write_usize(CLASS_HEADER_OFFSET, hdr.0);
                raw_bytes.write_str_slice(
                    module,
                    &mut w,
                    CLASS_NAME_PTR_OFFSET,
                    CLASS_NAME_LEN_OFFSET,
                    td.name.as_str(),
                )?;
                raw_bytes.write_str_slice(
                    module,
                    &mut w,
                    CLASS_PACKAGE_PTR_OFFSET,
                    CLASS_PACKAGE_LEN_OFFSET,
                    pkg_name,
                )?;
                // `@@rust_type` classes declare zero BAML fields (`cls.fields.is_empty()`)
                // and store their native `OwnedObject` handle in synthetic slot 0 so
                // `alloc_wrapper_instance` and Cheney GC properly store and trace it.
                let raw_field_count = if cls.rust_type.is_some() && cls.fields.is_empty() {
                    1
                } else {
                    cls.fields.len()
                };
                let field_count = u32::try_from(raw_field_count).expect("field count fits u32");
                w.write_u32(CLASS_FIELD_COUNT_OFFSET, field_count);
                w.write_u32(CLASS_GENERIC_COUNT_OFFSET, cls.generic_param_count);
                w.write_u8(CLASS_IS_ENUM_OFFSET, 0);

                let hooks = symbols.class_hook_funcs.get(&tid);
                let has_cleanup = hooks.is_some_and(|h| h.cleanup.is_some());
                w.write_u8(CLASS_HAS_CLEANUP_OFFSET, u8::from(has_cleanup));
                w.write_u8(CLASS_IS_PANIC_OFFSET, u8::from(is_panic_class));
                // Per-field null omission is encoded via `FIELD_FLAG_JSON_OMIT_NULL`.
                w.write_u8(CLASS_JSON_OMIT_NULLS_OFFSET, 0);

                if !cls.fields.is_empty() {
                    let fields_sym = format!("__baml_class_{}_fields", tid.raw());
                    let fields_did =
                        module.declare_data(&fields_sym, Linkage::Local, false, false)?;
                    let mut fw = StructWriter::new(cls.fields.len() * FIELD_DESC_SIZE);
                    for (i, field) in cls.fields.iter().enumerate() {
                        let base = i * FIELD_DESC_SIZE;
                        raw_bytes.write_str_slice(
                            module,
                            &mut fw,
                            base + FIELD_DESC_NAME_PTR_OFFSET,
                            base + FIELD_DESC_NAME_LEN_OFFSET,
                            field.name.as_str(),
                        )?;
                        let json_name = field
                            .json_rename
                            .as_deref()
                            .or(field.alias.as_deref())
                            .unwrap_or(field.name.as_str());
                        raw_bytes.write_str_slice(
                            module,
                            &mut fw,
                            base + FIELD_DESC_JSON_NAME_PTR_OFFSET,
                            base + FIELD_DESC_JSON_NAME_LEN_OFFSET,
                            json_name,
                        )?;
                        let fty_key = runtime_ty_to_type_key(program, &field.ty);
                        let fty_did = symbols.type_data[reach.type_index(&fty_key)];
                        fw.write_data_ptr(base + FIELD_DESC_TY_OFFSET, fty_did);

                        let mut flags = 0u32;
                        if matches!(fty_key, TypeKey::Optional(_) | TypeKey::Null) {
                            flags |= FIELD_FLAG_OPTIONAL;
                        }
                        if field.skip {
                            flags |= FIELD_FLAG_SKIP;
                        }
                        if field.json_flatten {
                            flags |= FIELD_FLAG_FLATTEN;
                        }
                        if field.json_fallback {
                            flags |= FIELD_FLAG_FALLBACK;
                        }
                        if field.json_omit_null {
                            flags |= FIELD_FLAG_JSON_OMIT_NULL;
                        }
                        fw.write_u32(base + FIELD_DESC_FLAGS_OFFSET, flags);
                    }
                    fw.define(module, fields_did, 8)?;
                    w.write_data_ptr(CLASS_FIELDS_PTR_OFFSET, fields_did);
                }

                if let Some(h) = hooks {
                    if let Some((_, fn_id)) = h.cleanup {
                        w.write_func_ptr(CLASS_CLEANUP_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.from_json {
                        w.write_func_ptr(CLASS_FROM_JSON_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.to_json {
                        w.write_func_ptr(CLASS_TO_JSON_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.eq {
                        w.write_func_ptr(CLASS_EQ_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.to_string {
                        w.write_func_ptr(CLASS_TO_STRING_FN_OFFSET, fn_id);
                    }
                }

                w.define(module, class_did, 16)?;
            }
            LocalTypeDecl::Enum(en) => {
                let class_did = symbols.class_data[&tid];
                let mut w = StructWriter::new(CLASS_SIZE);
                let hdr = ObjectHeader::with_payload(tag::CLASS, tid.raw());
                w.write_usize(CLASS_HEADER_OFFSET, hdr.0);
                raw_bytes.write_str_slice(
                    module,
                    &mut w,
                    CLASS_NAME_PTR_OFFSET,
                    CLASS_NAME_LEN_OFFSET,
                    td.name.as_str(),
                )?;
                raw_bytes.write_str_slice(
                    module,
                    &mut w,
                    CLASS_PACKAGE_PTR_OFFSET,
                    CLASS_PACKAGE_LEN_OFFSET,
                    pkg_name,
                )?;
                w.write_u8(CLASS_IS_ENUM_OFFSET, 1);

                if let Some(h) = symbols.class_hook_funcs.get(&tid) {
                    if let Some((_, fn_id)) = h.from_json {
                        w.write_func_ptr(CLASS_FROM_JSON_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.to_json {
                        w.write_func_ptr(CLASS_TO_JSON_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.eq {
                        w.write_func_ptr(CLASS_EQ_FN_OFFSET, fn_id);
                    }
                    if let Some((_, fn_id)) = h.to_string {
                        w.write_func_ptr(CLASS_TO_STRING_FN_OFFSET, fn_id);
                    }
                }

                // Emit each EnumVariantObject and the pointer array on ClassObject.
                if !en.variants.is_empty() {
                    let var_arr_sym = format!("__baml_enum_{}_variants", tid.raw());
                    let var_arr_did =
                        module.declare_data(&var_arr_sym, Linkage::Local, false, false)?;
                    let mut var_arr = StructWriter::new(en.variants.len() * 8);

                    for (v_idx, var) in en.variants.iter().enumerate() {
                        let v_idx_u32 = u32::try_from(v_idx).expect("variant index fits u32");
                        let v_did = symbols.enum_variant_data[&(tid, v_idx_u32)];
                        var_arr.write_data_ptr(v_idx * 8, v_did);

                        let mut vw = StructWriter::new(ENUM_VARIANT_SIZE);
                        vw.write_usize(
                            ENUM_VARIANT_HEADER_OFFSET,
                            ObjectHeader::new(tag::ENUM_VARIANT).0,
                        );
                        vw.write_data_ptr(ENUM_VARIANT_CLASS_OFFSET, class_did);
                        vw.write_u32(ENUM_VARIANT_DISCRIMINANT_OFFSET, v_idx_u32);
                        raw_bytes.write_str_slice(
                            module,
                            &mut vw,
                            ENUM_VARIANT_NAME_PTR_OFFSET,
                            ENUM_VARIANT_NAME_LEN_OFFSET,
                            var.name.as_str(),
                        )?;
                        let jname = var
                            .json_rename
                            .as_deref()
                            .or(var.alias.as_deref())
                            .unwrap_or(var.name.as_str());
                        raw_bytes.write_str_slice(
                            module,
                            &mut vw,
                            ENUM_VARIANT_JSON_NAME_PTR_OFFSET,
                            ENUM_VARIANT_JSON_NAME_LEN_OFFSET,
                            jname,
                        )?;
                        vw.define(module, v_did, 16)?;
                    }

                    var_arr.define(module, var_arr_did, 8)?;
                    w.write_data_ptr(CLASS_VARIANTS_PTR_OFFSET, var_arr_did);
                    w.write_usize(CLASS_VARIANT_COUNT_OFFSET, en.variants.len());
                }

                w.define(module, class_did, 16)?;
            }
            LocalTypeDecl::Interface(_) | LocalTypeDecl::RecursiveTypeAlias { .. } => {}
        }
    }
    Ok(())
}

/// Emits `InterfaceObject` and `ImplRuleDesc[]` open-world dispatch tables.
fn emit_interfaces<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for &tid in &reach.types {
        let (_, td) = program.type_def(tid);
        let LocalTypeDecl::Interface(iface) = &td.decl else {
            continue;
        };
        let iface_did = symbols.interface_data[&tid];
        let mut w = StructWriter::new(INTERFACE_SIZE);
        w.write_usize(INTERFACE_HEADER_OFFSET, ObjectHeader::new(tag::INTERFACE).0);
        raw_bytes.write_str_slice(
            module,
            &mut w,
            INTERFACE_NAME_PTR_OFFSET,
            INTERFACE_NAME_LEN_OFFSET,
            td.name.as_str(),
        )?;
        let method_count = u32::try_from(iface.methods.len()).expect("method count fits u32");
        let field_count = u32::try_from(iface.fields.len()).expect("field count fits u32");
        w.write_u32(INTERFACE_METHOD_COUNT_OFFSET, method_count);
        w.write_u32(INTERFACE_FIELD_COUNT_OFFSET, field_count);

        // Default method trampoline pointer array.
        let mut default_methods_did = None;
        if !iface.methods.is_empty() {
            let def_sym = format!("__baml_iface_{}_defaults", tid.raw());
            let def_did = module.declare_data(&def_sym, Linkage::Local, false, false)?;
            let mut dw = StructWriter::new(iface.methods.len() * 8);
            let structural_default_fid = iface.structural_default.map(|(_, fid)| fid);
            for (m_idx, m) in iface.methods.iter().enumerate() {
                let def_fid = m.default.or(if iface.methods.len() == 1 {
                    structural_default_fid
                } else {
                    None
                });
                if let Some(def_fid) = def_fid
                    && let Some(cfid) = reach.compiled_func_id(def_fid)
                    && let Some(&tramp) = symbols.trampolines.get(&cfid)
                {
                    dw.write_func_ptr(m_idx * 8, tramp);
                }
            }
            dw.define(module, def_did, 8)?;
            w.write_data_ptr(INTERFACE_DEFAULT_METHODS_PTR_OFFSET, def_did);
            default_methods_did = Some(def_did);
        }

        // ImplRuleDesc[] array.
        let rule_indices = reach
            .interface_rules
            .get(&tid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let has_structural_fallback =
            iface.structural_default.is_some() && default_methods_did.is_some();
        let total_rules = rule_indices.len() + usize::from(has_structural_fallback);

        if total_rules > 0 {
            let rules_sym = format!("__baml_iface_{}_rules", tid.raw());
            let rules_did = module.declare_data(&rules_sym, Linkage::Local, false, false)?;
            let mut rw = StructWriter::new(total_rules * IMPL_RULE_SIZE);

            for (r_pos, &rule_idx) in rule_indices.iter().enumerate() {
                let rule = &program.impl_rules[rule_idx].1;
                let base = r_pos * IMPL_RULE_SIZE;

                // Concrete class/enum pointer if target is nominal.
                let mut generic_count = 0u32;
                if let TyTemplate::Class(cid, _) | TyTemplate::Enum(cid) = &rule.for_ty_pattern {
                    if let Some(&cls_did) = symbols.class_data.get(cid) {
                        rw.write_data_ptr(base + IMPL_RULE_FOR_CLASS_OFFSET, cls_did);
                    }
                    if let LocalTypeDecl::Class(cls) = &program.type_def(*cid).1.decl {
                        generic_count = cls.generic_param_count;
                    }
                }

                // Target TypeObject pointer.
                let target_ty_key = template_to_type_key(program, &rule.for_ty_pattern);
                if let Some(&ty_idx) = reach.static_type_map.get(&target_ty_key) {
                    rw.write_data_ptr(base + IMPL_RULE_FOR_TY_OFFSET, symbols.type_data[ty_idx]);
                }

                // Method trampoline pointer table aligned with `iface.methods`.
                if !iface.methods.is_empty() {
                    let m_sym = format!("__baml_iface_{}_r{r_pos}_methods", tid.raw());
                    let m_did = module.declare_data(&m_sym, Linkage::Local, false, false)?;
                    let mut mw = StructWriter::new(iface.methods.len() * 8);
                    for (m_idx, iface_m) in iface.methods.iter().enumerate() {
                        if let Some(&(_, impl_fid)) =
                            rule.methods.iter().find(|(name, _)| name == &iface_m.name)
                            && let Some(cfid) = reach.compiled_func_id(impl_fid)
                            && let Some(&tramp) = symbols.trampolines.get(&cfid)
                        {
                            mw.write_func_ptr(m_idx * 8, tramp);
                        }
                    }
                    mw.define(module, m_did, 8)?;
                    rw.write_data_ptr(base + IMPL_RULE_METHODS_PTR_OFFSET, m_did);
                    rw.write_usize(base + IMPL_RULE_METHOD_COUNT_OFFSET, iface.methods.len());
                }

                // Field slot offset array (`generic_count + field_link`).
                if !rule.field_links.is_empty() {
                    let f_sym = format!("__baml_iface_{}_r{r_pos}_fields", tid.raw());
                    let f_did = module.declare_data(&f_sym, Linkage::Local, false, false)?;
                    let mut fw = StructWriter::new(rule.field_links.len() * 4);
                    for (fi, &slot) in rule.field_links.iter().enumerate() {
                        fw.write_u32(fi * 4, generic_count + slot);
                    }
                    fw.define(module, f_did, 4)?;
                    rw.write_data_ptr(base + IMPL_RULE_FIELD_OFFSETS_PTR_OFFSET, f_did);
                    rw.write_usize(base + IMPL_RULE_FIELD_COUNT_OFFSET, rule.field_links.len());
                }
            }

            // Append catch-all fallback rule for structural interfaces (`ToString`, `Equals`, `ToJson`).
            if has_structural_fallback {
                let base = rule_indices.len() * IMPL_RULE_SIZE;
                let unknown_ty_did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
                rw.write_data_ptr(base + IMPL_RULE_FOR_TY_OFFSET, unknown_ty_did);
                if let Some(def_did) = default_methods_did {
                    rw.write_data_ptr(base + IMPL_RULE_METHODS_PTR_OFFSET, def_did);
                    rw.write_usize(base + IMPL_RULE_METHOD_COUNT_OFFSET, iface.methods.len());
                }
            }

            rw.define(module, rules_did, 8)?;
            w.write_data_ptr(INTERFACE_RULES_PTR_OFFSET, rules_did);
            w.write_usize(INTERFACE_RULE_COUNT_OFFSET, total_rules);
        }

        w.define(module, iface_did, 16)?;
    }
    Ok(())
}

/// Emits static `RawFunctionObject` descriptors for first-class function values.
fn emit_raw_functions<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for &fid in &reach.raw_func_values {
        let cfid = reach.top_level_funcs[&fid];
        let tramp = symbols.trampolines[&cfid];
        let did = symbols.raw_func_data[&fid];
        let (pkg_idx, lf) = program.func(fid);
        let name = format_func_display_name(program, *pkg_idx, &lf.key);

        let mut w = StructWriter::new(RAW_FUNCTION_SIZE);
        w.write_usize(
            RAW_FUNCTION_HEADER_OFFSET,
            ObjectHeader::with_payload(tag::RAW_FUNCTION, 0).0,
        );
        w.write_func_ptr(RAW_FUNCTION_FN_PTR_OFFSET, tramp);
        raw_bytes.write_str_slice(
            module,
            &mut w,
            RAW_FUNCTION_NAME_PTR_OFFSET,
            RAW_FUNCTION_NAME_LEN_OFFSET,
            &name,
        )?;
        w.define(module, did, 16)?;
    }
    Ok(())
}

/// Emits `baml_export_table` (`ExportTable`, `ExportedFunc[]`, `ExportedParam[]`,
/// `ExportedType[]`, `ExportedGlobal[]`).
fn emit_export_table<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<usize> {
    let mut table = StructWriter::new(EXPORT_TABLE_SIZE);
    table.write_u32(EXPORT_TABLE_VERSION_OFFSET, EXPORT_TABLE_VERSION);

    // 1. Exported functions (preserve exact `roots.funcs` order so `PackMode::func_index` matches!).
    let exported_funcs: Vec<_> = roots
        .funcs
        .iter()
        .copied()
        .filter(|fid| reach.compiled_func_id(*fid).is_some())
        .collect();

    if !exported_funcs.is_empty() {
        let funcs_did = module.declare_data("__baml_export_funcs", Linkage::Local, false, false)?;
        let mut fw = StructWriter::new(exported_funcs.len() * EXPORTED_FUNC_SIZE);

        for (i, &fid) in exported_funcs.iter().enumerate() {
            let base = i * EXPORTED_FUNC_SIZE;
            let (pkg_idx, lf) = program.func(fid);
            let name = export_func_name(program, *pkg_idx, &lf.key);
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

            let cfid = reach.top_level_funcs[&fid];
            let tramp = symbols.trampolines[&cfid];
            fw.write_func_ptr(base + EXPORTED_FUNC_TRAMPOLINE_OFFSET, tramp);

            if let Some(sig) = &lf.body.signature {
                let param_count = sig.param_names.len();
                if param_count > 0 {
                    let p_sym = format!("__baml_export_func_{i}_params");
                    let p_did = module.declare_data(&p_sym, Linkage::Local, false, false)?;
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
                        let pty_did = symbols.type_data[reach.type_index(&pty_key)];
                        pw.write_data_ptr(pbase + EXPORTED_PARAM_TY_OFFSET, pty_did);
                        let has_def = sig.param_has_default.get(p_idx).copied().unwrap_or(false);
                        pw.write_u8(pbase + EXPORTED_PARAM_HAS_DEFAULT_OFFSET, u8::from(has_def));
                    }
                    pw.define(module, p_did, 8)?;
                    fw.write_data_ptr(base + EXPORTED_FUNC_PARAMS_PTR_OFFSET, p_did);
                    fw.write_usize(base + EXPORTED_FUNC_PARAM_COUNT_OFFSET, param_count);
                }

                let ret_key = template_to_type_key(program, &sig.return_type);
                let ret_did = symbols.type_data[reach.type_index(&ret_key)];
                fw.write_data_ptr(base + EXPORTED_FUNC_RETURN_TY_OFFSET, ret_did);
            } else {
                let unknown_did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
                fw.write_data_ptr(base + EXPORTED_FUNC_RETURN_TY_OFFSET, unknown_did);
            }
        }

        fw.define(module, funcs_did, 8)?;
        table.write_data_ptr(EXPORT_TABLE_FUNCS_PTR_OFFSET, funcs_did);
        table.write_usize(EXPORT_TABLE_FUNC_COUNT_OFFSET, exported_funcs.len());
    }

    // 2. Exported types.
    // The root package's types, then the classes a shared library builds from
    // host bytes (`ReachableSet::host_types`), so its `describe` lists them.
    let mut listed: Vec<TypeDefId> = roots.types.clone();
    for &tid in &reach.host_types {
        if !listed.contains(&tid) {
            listed.push(tid);
        }
    }
    let exported_types: Vec<(String, DataId)> = listed
        .iter()
        .filter_map(|&tid| {
            let (_, td) = program.type_def(tid);
            let key = match &td.decl {
                LocalTypeDecl::Class(_) => TypeKey::Class(tid, Vec::new()),
                LocalTypeDecl::Enum(_) => TypeKey::Enum(tid),
                LocalTypeDecl::Interface(_) => TypeKey::Interface(tid, Vec::new()),
                LocalTypeDecl::RecursiveTypeAlias { .. } => return None,
            };
            let ty_idx = *reach.static_type_map.get(&key)?;
            Some((td.name.to_string(), symbols.type_data[ty_idx]))
        })
        .collect();

    if !exported_types.is_empty() {
        let types_did = module.declare_data("__baml_export_types", Linkage::Local, false, false)?;
        let mut tw = StructWriter::new(exported_types.len() * EXPORTED_TYPE_SIZE);
        for (i, (name, ty_did)) in exported_types.iter().enumerate() {
            let base = i * EXPORTED_TYPE_SIZE;
            raw_bytes.write_str_slice(
                module,
                &mut tw,
                base + EXPORTED_TYPE_NAME_PTR_OFFSET,
                base + EXPORTED_TYPE_NAME_LEN_OFFSET,
                name,
            )?;
            tw.write_data_ptr(base + EXPORTED_TYPE_TY_OFFSET, *ty_did);
        }
        tw.define(module, types_did, 8)?;
        table.write_data_ptr(EXPORT_TABLE_TYPES_PTR_OFFSET, types_did);
        table.write_usize(EXPORT_TABLE_TYPE_COUNT_OFFSET, exported_types.len());
    }

    // 3. Exported globals.
    if !roots.globals.is_empty() {
        let globals_did =
            module.declare_data("__baml_export_globals", Linkage::Local, false, false)?;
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
            let gty_did = symbols.type_data[reach.type_index(&gty_key)];
            gw.write_data_ptr(base + EXPORTED_GLOBAL_TY_OFFSET, gty_did);
        }
        gw.define(module, globals_did, 8)?;
        table.write_data_ptr(EXPORT_TABLE_GLOBALS_PTR_OFFSET, globals_did);
        table.write_usize(EXPORT_TABLE_GLOBAL_COUNT_OFFSET, roots.globals.len());
    }

    table.define(module, symbols.export_table_data, 8)?;
    Ok(exported_funcs.len())
}

/// Emits `baml_export_ext` (`ExportExt`, `ExportedFuncExt[]`, `ExportedClassName[]`):
/// facts library hosts need beyond the export table. Executables ignore it.
fn emit_export_ext<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    use bex2_heap_types::exports::{
        CALLABLE_FLAG_CLOSURE, CALLABLE_FLAG_MAY_WAIT, EXPORT_EXT_CALLABLE_COUNT_OFFSET,
        EXPORT_EXT_CALLABLES_PTR_OFFSET, EXPORT_EXT_CLASS_COUNT_OFFSET,
        EXPORT_EXT_CLASSES_PTR_OFFSET, EXPORT_EXT_FUNC_COUNT_OFFSET, EXPORT_EXT_FUNCS_PTR_OFFSET,
        EXPORT_EXT_SIZE, EXPORT_EXT_SYMBOL, EXPORT_EXT_VERSION, EXPORT_EXT_VERSION_OFFSET,
        EXPORT_EXT_WAIT_HOOK_LEN_OFFSET, EXPORT_EXT_WAIT_HOOK_PTR_OFFSET, EXPORT_FLAG_MAY_WAIT,
        EXPORT_FLAG_METHOD, EXPORTED_CALLABLE_ARITY_OFFSET, EXPORTED_CALLABLE_FLAGS_OFFSET,
        EXPORTED_CALLABLE_FN_PTR_OFFSET, EXPORTED_CALLABLE_SIZE, EXPORTED_CLASS_NAME_CLASS_OFFSET,
        EXPORTED_CLASS_NAME_LEN_OFFSET, EXPORTED_CLASS_NAME_PTR_OFFSET, EXPORTED_CLASS_NAME_SIZE,
        EXPORTED_FUNC_EXT_FLAGS_OFFSET, EXPORTED_FUNC_EXT_NAME_LEN_OFFSET,
        EXPORTED_FUNC_EXT_NAME_PTR_OFFSET, EXPORTED_FUNC_EXT_PARAM_DEFAULTS_OFFSET,
        EXPORTED_FUNC_EXT_PARAM_HASHES_OFFSET, EXPORTED_FUNC_EXT_PARAM_MARKS_OFFSET,
        EXPORTED_FUNC_EXT_PARAM_SIGS_OFFSET, EXPORTED_FUNC_EXT_RETURN_HASH_OFFSET,
        EXPORTED_FUNC_EXT_RETURN_MARK_OFFSET, EXPORTED_FUNC_EXT_RETURN_SIG_OFFSET,
        EXPORTED_FUNC_EXT_SELF_CLASS_OFFSET, EXPORTED_FUNC_EXT_SIZE,
        EXPORTED_FUNC_EXT_THROWS_OFFSET, EXPORTED_FUNC_EXT_TYPE_PARAMS_OFFSET,
        TYPE_PARAM_MARK_NESTED, TYPE_PARAM_MARK_NONE,
    };
    fn mark(t: &TyTemplate) -> u32 {
        match t {
            TyTemplate::TypeArgRef(slot) => *slot,
            t if crate::reach::template_contains_type_arg_ref(t) => TYPE_PARAM_MARK_NESTED,
            _ => TYPE_PARAM_MARK_NONE,
        }
    }

    let ext_did = module.declare_data(EXPORT_EXT_SYMBOL, Linkage::Export, false, false)?;
    let mut ext = StructWriter::new(EXPORT_EXT_SIZE);
    ext.write_u32(EXPORT_EXT_VERSION_OFFSET, EXPORT_EXT_VERSION);

    // Same filter and order as `emit_export_table`.
    let exported: Vec<_> = roots
        .funcs
        .iter()
        .copied()
        .filter(|fid| reach.compiled_func_id(*fid).is_some())
        .collect();
    let (may_park, wait_hook) = compute_may_park(
        program,
        &reach.top_level_funcs,
        &reach.funcs,
        &reach.class_hooks,
    );
    if !exported.is_empty() {
        let did = module.declare_data("__baml_export_ext_funcs", Linkage::Local, false, false)?;
        let mut w = StructWriter::new(exported.len() * EXPORTED_FUNC_EXT_SIZE);
        for (i, &fid) in exported.iter().enumerate() {
            let base = i * EXPORTED_FUNC_EXT_SIZE;
            let (pkg_idx, lf) = program.func(fid);
            let name = export_func_name(program, *pkg_idx, &lf.key);
            raw_bytes.write_str_slice(
                module,
                &mut w,
                base + EXPORTED_FUNC_EXT_NAME_PTR_OFFSET,
                base + EXPORTED_FUNC_EXT_NAME_LEN_OFFSET,
                &name,
            )?;
            let mut flags = 0u32;
            if may_park[reach.top_level_funcs[&fid].as_usize()] {
                flags |= EXPORT_FLAG_MAY_WAIT;
            }
            if let baml_bcu::FuncKey::Method { class, .. } = &lf.key {
                flags |= EXPORT_FLAG_METHOD;
                if let Some(&cls) = symbols.class_data.get(class) {
                    w.write_data_ptr(base + EXPORTED_FUNC_EXT_SELF_CLASS_OFFSET, cls);
                }
            }
            if let Some(sig) = &lf.body.signature {
                let throws = template_to_type_key(program, &sig.throws_type);
                if let Some(&idx) = reach.static_type_map.get(&throws) {
                    w.write_data_ptr(
                        base + EXPORTED_FUNC_EXT_THROWS_OFFSET,
                        symbols.type_data[idx],
                    );
                }
                let arity = u32::try_from(sig.type_param_names.len()).unwrap_or(u32::MAX);
                w.write_u32(base + EXPORTED_FUNC_EXT_TYPE_PARAMS_OFFSET, arity);
                w.write_u32(
                    base + EXPORTED_FUNC_EXT_RETURN_MARK_OFFSET,
                    mark(&sig.return_type),
                );
                if !sig.param_types.is_empty() {
                    let m_did = module.declare_data(
                        &format!("__baml_export_ext_marks_{i}"),
                        Linkage::Local,
                        false,
                        false,
                    )?;
                    let mut mw = StructWriter::new(sig.param_types.len() * 4);
                    for (p_idx, t) in sig.param_types.iter().enumerate() {
                        mw.write_u32(p_idx * 4, mark(t));
                    }
                    mw.define(module, m_did, 4)?;
                    w.write_data_ptr(base + EXPORTED_FUNC_EXT_PARAM_MARKS_OFFSET, m_did);
                }
                w.write_u64(
                    base + EXPORTED_FUNC_EXT_RETURN_HASH_OFFSET,
                    type_hash(&sig.return_type),
                );
                if sig.param_default_digests.iter().any(|&d| d != 0) {
                    let d_did = module.declare_data(
                        &format!("__baml_export_ext_defaults_{i}"),
                        Linkage::Local,
                        false,
                        false,
                    )?;
                    let n = sig.param_types.len();
                    let mut dw = StructWriter::new(n * 8);
                    for (p_idx, &d) in sig.param_default_digests.iter().take(n).enumerate() {
                        dw.write_u64(p_idx * 8, d);
                    }
                    dw.define(module, d_did, 8)?;
                    w.write_data_ptr(base + EXPORTED_FUNC_EXT_PARAM_DEFAULTS_OFFSET, d_did);
                }
                let ret_name = format!("{i}_ret");
                if let Some(did) =
                    emit_fn_sig(module, program, reach, symbols, &sig.return_type, &ret_name)?
                {
                    w.write_data_ptr(base + EXPORTED_FUNC_EXT_RETURN_SIG_OFFSET, did);
                }
                let n = sig.param_types.len();
                if n > 0 {
                    let h_did = module.declare_data(
                        &format!("__baml_export_ext_hashes_{i}"),
                        Linkage::Local,
                        false,
                        false,
                    )?;
                    let mut hw = StructWriter::new(n * 8);
                    let s_did = module.declare_data(
                        &format!("__baml_export_ext_sigs_{i}"),
                        Linkage::Local,
                        false,
                        false,
                    )?;
                    let mut sw = StructWriter::new(n * 8);
                    for (p_idx, t) in sig.param_types.iter().enumerate() {
                        hw.write_u64(p_idx * 8, type_hash(t));
                        let p_name = format!("{i}_{p_idx}");
                        if let Some(did) = emit_fn_sig(module, program, reach, symbols, t, &p_name)?
                        {
                            sw.write_data_ptr(p_idx * 8, did);
                        }
                    }
                    hw.define(module, h_did, 8)?;
                    sw.define(module, s_did, 8)?;
                    w.write_data_ptr(base + EXPORTED_FUNC_EXT_PARAM_HASHES_OFFSET, h_did);
                    w.write_data_ptr(base + EXPORTED_FUNC_EXT_PARAM_SIGS_OFFSET, s_did);
                }
            } else {
                w.write_u32(
                    base + EXPORTED_FUNC_EXT_RETURN_MARK_OFFSET,
                    TYPE_PARAM_MARK_NONE,
                );
            }
            w.write_u32(base + EXPORTED_FUNC_EXT_FLAGS_OFFSET, flags);
        }
        w.define(module, did, 8)?;
        ext.write_data_ptr(EXPORT_EXT_FUNCS_PTR_OFFSET, did);
        ext.write_usize(EXPORT_EXT_FUNC_COUNT_OFFSET, exported.len());
        if let Some(hook) = wait_hook {
            let (pkg_idx, lf) = program.func(hook);
            let name = format_func_display_name(program, *pkg_idx, &lf.key);
            raw_bytes.write_str_slice(
                module,
                &mut ext,
                EXPORT_EXT_WAIT_HOOK_PTR_OFFSET,
                EXPORT_EXT_WAIT_HOOK_LEN_OFFSET,
                &name,
            )?;
        }
    }

    // Qualified names of every emitted class and enum.
    let mut classes: Vec<_> = symbols.class_data.iter().map(|(t, d)| (*t, *d)).collect();
    classes.sort_by_key(|(t, _)| t.raw());
    if !classes.is_empty() {
        let did = module.declare_data("__baml_export_ext_classes", Linkage::Local, false, false)?;
        let mut w = StructWriter::new(classes.len() * EXPORTED_CLASS_NAME_SIZE);
        for (i, (tid, cls)) in classes.iter().enumerate() {
            let base = i * EXPORTED_CLASS_NAME_SIZE;
            let (pkg_idx, td) = program.type_def(*tid);
            let pkg = program.package(*pkg_idx);
            let mut parts: Vec<&str> = Vec::new();
            if pkg_idx != &program.root_package {
                parts.push(pkg.display_name.as_str());
            }
            parts.extend(td.namespace.iter().map(baml_base::Name::as_str));
            parts.push(td.name.as_str());
            w.write_data_ptr(base + EXPORTED_CLASS_NAME_CLASS_OFFSET, *cls);
            raw_bytes.write_str_slice(
                module,
                &mut w,
                base + EXPORTED_CLASS_NAME_PTR_OFFSET,
                base + EXPORTED_CLASS_NAME_LEN_OFFSET,
                &parts.join("."),
            )?;
        }
        w.define(module, did, 8)?;
        ext.write_data_ptr(EXPORT_EXT_CLASSES_PTR_OFFSET, did);
        ext.write_usize(EXPORT_EXT_CLASS_COUNT_OFFSET, classes.len());
    }
    // Every trampoline a function value can point at, with its arity.
    let mut tramps: Vec<_> = symbols.trampolines.iter().map(|(c, f)| (*c, *f)).collect();
    tramps.sort_by_key(|(c, _)| c.as_usize());
    if !tramps.is_empty() {
        let did =
            module.declare_data("__baml_export_ext_callables", Linkage::Local, false, false)?;
        let mut w = StructWriter::new(tramps.len() * EXPORTED_CALLABLE_SIZE);
        for (i, (cfid, tramp)) in tramps.iter().enumerate() {
            let base = i * EXPORTED_CALLABLE_SIZE;
            let spec = &reach.funcs[cfid.as_usize()];
            w.write_func_ptr(base + EXPORTED_CALLABLE_FN_PTR_OFFSET, *tramp);
            w.write_u32(
                base + EXPORTED_CALLABLE_ARITY_OFFSET,
                u32::try_from(spec.arity).unwrap_or(u32::MAX),
            );
            let mut flags = 0;
            if spec.is_closure {
                flags |= CALLABLE_FLAG_CLOSURE;
            }
            if may_park[cfid.as_usize()] {
                flags |= CALLABLE_FLAG_MAY_WAIT;
            }
            w.write_u32(base + EXPORTED_CALLABLE_FLAGS_OFFSET, flags);
        }
        w.define(module, did, 8)?;
        ext.write_data_ptr(EXPORT_EXT_CALLABLES_PTR_OFFSET, did);
        ext.write_usize(EXPORT_EXT_CALLABLE_COUNT_OFFSET, tramps.len());
    }
    ext.define(module, ext_did, 8)?;
    Ok(())
}

/// A hash of a declared type's structure (parameter names left out), equal
/// within one build iff the declared types are equal. 0 when the type
/// mentions a type parameter, an associated-type projection or an alias:
/// such a type means different things in different places, so a library
/// never treats two of them as the same.
fn type_hash(t: &TyTemplate) -> u64 {
    let mut text = String::new();
    if !canonical_type(t, &mut text) {
        return 0;
    }
    fnv(&text)
}

/// [`type_hash`] of a function type with its own throws type left out (0 for
/// any other type).
fn loose_fn_hash(t: &TyTemplate) -> u64 {
    use std::fmt::Write as _;
    let TyTemplate::Function { params, ret, .. } = t else {
        return 0;
    };
    let mut text = String::from("fn(");
    let mut ok = true;
    for p in &**params {
        let _ = write!(text, "{:?} ", p.mode);
        ok &= canonical_type(&p.ty, &mut text);
        text.push(',');
    }
    text.push_str(")->");
    ok &= canonical_type(ret, &mut text);
    if ok { fnv(&text) } else { 0 }
}

fn fnv(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Writes `t`'s structure without parameter names; `false` when it mentions a
/// type parameter, an associated-type projection or an alias.
fn canonical_type(t: &TyTemplate, out: &mut String) -> bool {
    use std::fmt::Write as _;
    let all = |items: &[TyTemplate], out: &mut String| {
        let mut ok = true;
        for it in items {
            ok &= canonical_type(it, out);
            out.push(',');
        }
        ok
    };
    match t {
        TyTemplate::TypeArgRef(_)
        | TyTemplate::AssociatedTypeProjection { .. }
        | TyTemplate::TypeAlias(_) => false,
        // The throws type counts: a catch-all arm reads a caught value as
        // the declared throws type without checking it, so a function value
        // that throws something else is a different type.
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            out.push_str("fn(");
            let mut ok = true;
            for p in &**params {
                let _ = write!(out, "{:?} ", p.mode);
                ok &= canonical_type(&p.ty, out);
                out.push(',');
            }
            out.push_str(")->");
            ok &= canonical_type(ret, out);
            out.push_str(" throws ");
            ok & canonical_type(throws, out)
        }
        TyTemplate::Future(a, b) => {
            out.push_str("future(");
            let ok = canonical_type(a, out);
            out.push(',');
            let ok = ok & canonical_type(b, out);
            out.push(')');
            ok
        }
        TyTemplate::Class(name, args) => {
            let _ = write!(out, "class {name:?}<");
            let ok = all(args, out);
            out.push('>');
            ok
        }
        TyTemplate::Interface(name, args, assoc) => {
            let _ = write!(out, "interface {name:?}<");
            let mut ok = all(args, out);
            for (n, ty) in &**assoc {
                let _ = write!(out, "{n:?}=");
                ok &= canonical_type(ty, out);
                out.push(',');
            }
            out.push('>');
            ok
        }
        TyTemplate::List(inner) => {
            out.push_str("list<");
            let ok = canonical_type(inner, out);
            out.push('>');
            ok
        }
        TyTemplate::Map { key, value } => {
            out.push_str("map<");
            let ok = canonical_type(key, out);
            out.push(',');
            let ok = ok & canonical_type(value, out);
            out.push('>');
            ok
        }
        TyTemplate::Tuple(elems) => {
            out.push_str("tuple<");
            let ok = all(elems, out);
            out.push('>');
            ok
        }
        TyTemplate::Union(elems) => {
            out.push_str("union<");
            let ok = all(elems, out);
            out.push('>');
            ok
        }
        other => {
            let _ = write!(out, "{other:?}");
            true
        }
    }
}

/// Whether a declared type is exact at run time: no type parameter, no
/// function or future (their signatures and result types are erased), no
/// recursive alias or other type the compiler turns into `unknown`.
fn template_is_exact(t: &TyTemplate) -> bool {
    match t {
        TyTemplate::TypeArgRef(_)
        | TyTemplate::AssociatedTypeProjection { .. }
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::Function { .. }
        | TyTemplate::Future(..)
        | TyTemplate::TypeAlias(_) => false,
        TyTemplate::Class(_, args) | TyTemplate::Interface(_, args, _) => {
            args.iter().all(template_is_exact)
        }
        TyTemplate::List(inner) => template_is_exact(inner),
        TyTemplate::Map { key, value } => template_is_exact(key) && template_is_exact(value),
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => elems.iter().all(template_is_exact),
        _ => true,
    }
}

/// Emits the `FnSig` of a function type (`None` for any other type).
fn emit_fn_sig<M: Module>(
    module: &mut M,
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    t: &TyTemplate,
    name: &str,
) -> EmitResult<Option<DataId>> {
    use bex2_heap_types::exports::{
        FN_SIG_CHECKED_OFFSET, FN_SIG_LOOSE_HASH_OFFSET, FN_SIG_PARAM_COUNT_OFFSET,
        FN_SIG_PARAMS_PTR_OFFSET, FN_SIG_RET_OFFSET, FN_SIG_SIZE, FN_SIG_THROWS_OFFSET,
    };
    let TyTemplate::Function {
        params,
        ret,
        throws,
    } = t
    else {
        return Ok(None);
    };
    let mut checked = template_is_exact(ret)
        && template_is_exact(throws)
        && params.iter().all(|p| template_is_exact(&p.ty));
    let mut obj = |t: &TyTemplate| {
        let key = template_to_type_key(program, t);
        let found = reach
            .static_type_map
            .get(&key)
            .map(|&i| symbols.type_data[i]);
        if found.is_none() {
            checked = false;
        }
        found
    };
    let param_objs: Vec<Option<DataId>> = params.iter().map(|p| obj(&p.ty)).collect();
    let ret_obj = obj(ret);
    let throws_obj = obj(throws);
    let did = module.declare_data(
        &format!("__baml_fn_sig_{name}"),
        Linkage::Local,
        false,
        false,
    )?;
    let mut w = StructWriter::new(FN_SIG_SIZE);
    if !param_objs.is_empty() {
        let p_did = module.declare_data(
            &format!("__baml_fn_sig_{name}_params"),
            Linkage::Local,
            false,
            false,
        )?;
        let mut pw = StructWriter::new(param_objs.len() * 8);
        for (i, o) in param_objs.iter().enumerate() {
            if let Some(o) = o {
                pw.write_data_ptr(i * 8, *o);
            }
        }
        pw.define(module, p_did, 8)?;
        w.write_data_ptr(FN_SIG_PARAMS_PTR_OFFSET, p_did);
    }
    w.write_usize(FN_SIG_PARAM_COUNT_OFFSET, param_objs.len());
    if let Some(r) = ret_obj {
        w.write_data_ptr(FN_SIG_RET_OFFSET, r);
    }
    if let Some(t) = throws_obj {
        w.write_data_ptr(FN_SIG_THROWS_OFFSET, t);
    }
    w.write_u32(FN_SIG_CHECKED_OFFSET, u32::from(checked));
    w.write_u64(FN_SIG_LOOSE_HASH_OFFSET, loose_fn_hash(t));
    w.define(module, did, 8)?;
    Ok(Some(did))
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
