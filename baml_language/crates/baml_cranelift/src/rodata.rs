//! Static metadata serialization (`StaticProgramMetadata` -> Borsh `.rodata`),
//! writable `.bss` runtime pointer tables (`StaticRuntimeTables`), inline
//! `SmolStringObject` literals, export tables with startup type-pointer
//! patches, `baml pack` dispatch tables, unwind tables, and GC stack maps.

use baml_bcu::{FuncId, LocalTypeDecl, TypeDefId, mir::TyTemplate};
use baml_heap2_types::{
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
    EXPORTED_TYPE_TY_OFFSET, LangPackage, ObjectLayout, PACK_DISPATCH_MODE_OFFSET,
    PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET, PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET,
    PACK_DISPATCH_SIZE, PACK_DISPATCH_TARGET_COUNT_OFFSET, PACK_DISPATCH_TARGETS_PTR_OFFSET,
    PACK_MODE_LIBRARY, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS, PACK_TARGET_FUNC_INDEX_OFFSET,
    PACK_TARGET_SIZE, PACK_TARGET_SUBCOMMAND_LEN_OFFSET, PACK_TARGET_SUBCOMMAND_PTR_OFFSET,
    PackageKind, SMOL_STRING_HEADER_OFFSET, SMOL_STRING_LEN_OFFSET, SMOL_STRING_SIZE,
    SMOL_STRING_TEXT_OFFSET, STATIC_TABLES_CLASS_COUNT_OFFSET, STATIC_TABLES_CLASSES_PTR_OFFSET,
    STATIC_TABLES_ENUM_COUNT_OFFSET, STATIC_TABLES_ENUMS_PTR_OFFSET,
    STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET, STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET,
    STATIC_TABLES_FUNC_COUNT_OFFSET, STATIC_TABLES_FUNCS_PTR_OFFSET,
    STATIC_TABLES_INTERFACE_COUNT_OFFSET, STATIC_TABLES_INTERFACES_PTR_OFFSET, STATIC_TABLES_SIZE,
    STATIC_TABLES_STRING_COUNT_OFFSET, STATIC_TABLES_STRINGS_PTR_OFFSET,
    STATIC_TABLES_TYPE_COUNT_OFFSET, STATIC_TABLES_TYPES_PTR_OFFSET,
    STATIC_TABLES_VARIANT_COUNT_OFFSET, STATIC_TABLES_VARIANTS_PTR_OFFSET, SmolStringObject,
    StaticClassDesc, StaticClassHooks, StaticEnumDesc, StaticEnumVariantDesc, StaticFieldDesc,
    StaticFuncDesc, StaticImplRuleDesc, StaticInterfaceDesc, StaticPackageDesc,
    StaticProgramMetadata, StaticTypeDesc, UNWIND_TABLE_ENTRIES_PTR_OFFSET,
    UNWIND_TABLE_ENTRY_COUNT_OFFSET, UNWIND_TABLE_SIZE,
};
use baml_mir_linker::LinkedMirProgram;
use baml_type::typetag;
use cranelift_module::{DataDescription, DataId, FuncId as ClFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

use crate::{
    CompileError, CompileRoots, PackMode,
    reach::{
        CompiledFuncId, ReachableSet, TypeKey, format_func_display_name, runtime_ty_to_type_key,
        template_to_type_key,
    },
    symbols::{ClassHookFuncs, CompiledSymbols},
};

type EmitResult<T> = Result<T, CompileError>;

/// Collected per-function GC stack-map sites ready for encoding into `baml_stack_maps`.
#[derive(Debug, Clone)]
pub(crate) struct FuncStackMaps {
    pub func_id: ClFuncId,
    /// `(return_address_offset_in_func, encoded_slot_words)` sorted by offset.
    pub sites: Vec<(u32, Vec<u32>)>,
}

/// Pre-built Borsh-serialized [`StaticProgramMetadata`] and deterministic table
/// index maps shared between symbol declaration, MIR lowering, `baml_program_init`,
/// and `.rodata`/`.bss` emission.
#[derive(Debug, Clone)]
pub(crate) struct StaticMetadataPlan {
    pub meta_bytes: Vec<u8>,
    pub fn_ptrs: Vec<ClFuncId>,
    pub class_count: usize,
    pub enum_count: usize,
    pub variant_count: usize,
    pub interface_count: usize,
    pub type_count: usize,
    pub func_count: usize,
    pub long_string_count: usize,
    pub class_idx: FxHashMap<TypeDefId, u32>,
    pub enum_idx: FxHashMap<TypeDefId, u32>,
    pub variant_idx: FxHashMap<(TypeDefId, u32), u32>,
    pub interface_idx: FxHashMap<TypeDefId, u32>,
    pub raw_func_idx: FxHashMap<FuncId, u32>,
    /// Maps `reach.strings` index (for strings `> SmolStringObject::MAX_LEN`) to
    /// its slot index in `__baml_strings_table`.
    pub long_string_idx: FxHashMap<usize, u32>,
}

/// Converts a `baml_mir_linker::PackageKind` into `baml_heap2_types::PackageKind`.
const fn convert_package_kind(kind: baml_mir_linker::PackageKind) -> PackageKind {
    match kind {
        baml_mir_linker::PackageKind::Ordinary => PackageKind::Ordinary,
        baml_mir_linker::PackageKind::Language(lp) => PackageKind::Language(match lp {
            baml_base::LangPackage::Baml => LangPackage::Baml,
            baml_base::LangPackage::Reflect => LangPackage::Reflect,
            baml_base::LangPackage::Ai => LangPackage::Ai,
            baml_base::LangPackage::Log => LangPackage::Log,
            baml_base::LangPackage::Trace => LangPackage::Trace,
            baml_base::LangPackage::Testing => LangPackage::Testing,
            baml_base::LangPackage::Assert => LangPackage::Assert,
            baml_base::LangPackage::Openai => LangPackage::Openai,
            baml_base::LangPackage::Anthropic => LangPackage::Anthropic,
            baml_base::LangPackage::Typesafeai => LangPackage::Typesafeai,
            baml_base::LangPackage::Google => LangPackage::Google,
            baml_base::LangPackage::Aws => LangPackage::Aws,
            baml_base::LangPackage::Vercel => LangPackage::Vercel,
            baml_base::LangPackage::ClaudeCode => LangPackage::ClaudeCode,
        }),
    }
}

/// Computes the deterministic runtime `TypeTag` for a nominal `TypeDefId`.
#[inline]
#[allow(clippy::cast_sign_loss)]
pub(crate) fn nominal_type_tag(tid: TypeDefId) -> u64 {
    (typetag::CLASS_BASE as u64) + u64::from(tid.raw())
}

fn format_namespace_path(namespace: &[baml_base::Name]) -> Option<String> {
    if namespace.is_empty() {
        None
    } else {
        let mut s = String::new();
        for (i, seg) in namespace.iter().enumerate() {
            if i > 0 {
                s.push('.');
            }
            s.push_str(seg.as_str());
        }
        Some(s)
    }
}

/// Builds and Borsh-serializes [`StaticProgramMetadata`], assigning every
/// class, enum, variant, interface, type, function, and long string its
/// deterministic slot index in `__baml_*_table`.
pub(crate) fn prepare_static_metadata(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, ClFuncId>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs>,
) -> StaticMetadataPlan {
    let mut fn_ptrs: Vec<ClFuncId> = Vec::new();
    let mut fn_ptr_map: FxHashMap<ClFuncId, u32> = FxHashMap::default();
    let mut intern_fn_ptr = |cl_id: ClFuncId| -> u32 {
        if let Some(&idx) = fn_ptr_map.get(&cl_id) {
            return idx;
        }
        let idx = u32::try_from(fn_ptrs.len()).expect("static fn_ptr count fits u32");
        fn_ptrs.push(cl_id);
        fn_ptr_map.insert(cl_id, idx);
        idx
    };

    // 1. Packages (1-to-1 with `program.packages`).
    let packages: Vec<StaticPackageDesc> = program
        .packages
        .iter()
        .map(|pkg| StaticPackageDesc {
            kind: convert_package_kind(pkg.kind),
            name: pkg.display_name.as_str().to_owned(),
            version: String::new(),
        })
        .collect();

    // 2. Classes & Enums (+ flattened EnumVariants).
    let mut classes: Vec<StaticClassDesc> = Vec::new();
    let mut class_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let mut enums: Vec<StaticEnumDesc> = Vec::new();
    let mut enum_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let mut variant_idx: FxHashMap<(TypeDefId, u32), u32> = FxHashMap::default();
    let mut next_variant_idx = 0u32;

    for &tid in &reach.types {
        let (pkg_idx, td) = program.type_def(tid);
        let namespace_path = format_namespace_path(&td.namespace);
        match &td.decl {
            LocalTypeDecl::Class(cls) => {
                let ci = u32::try_from(classes.len()).expect("class count fits u32");
                class_idx.insert(tid, ci);

                let fields: Vec<StaticFieldDesc> = cls
                    .fields
                    .iter()
                    .map(|field| {
                        let fty_key = runtime_ty_to_type_key(program, &field.ty);
                        let ty_idx = u32::try_from(reach.type_index(&fty_key))
                            .expect("field type index fits u32");
                        StaticFieldDesc {
                            name: field.name.as_str().to_owned(),
                            alias: field.alias.clone(),
                            json_rename: field.json_rename.clone(),
                            skip: field.skip,
                            json_omit_null: field.json_omit_null,
                            ty_idx,
                        }
                    })
                    .collect();

                let hooks = class_hook_funcs
                    .get(&tid)
                    .map(|h| StaticClassHooks {
                        from_json: h.from_json.map(|(_, id)| intern_fn_ptr(id)),
                        to_json: h.to_json.map(|(_, id)| intern_fn_ptr(id)),
                        eq: h.eq.map(|(_, id)| intern_fn_ptr(id)),
                        to_string: h.to_string.map(|(_, id)| intern_fn_ptr(id)),
                        cleanup: h.cleanup.map(|(_, id)| intern_fn_ptr(id)),
                    })
                    .unwrap_or_default();

                classes.push(StaticClassDesc {
                    pkg_idx: pkg_idx.raw(),
                    name: td.name.as_str().to_owned(),
                    namespace_path,
                    type_tag: nominal_type_tag(tid),
                    type_args: u16::try_from(cls.generic_param_count)
                        .expect("generic_param_count fits u16"),
                    is_rust: cls.rust.is_some() || cls.rust_type__vm_only.is_some(),
                    is_panic: cls.is_panic,
                    fields,
                    hooks,
                });
            }
            LocalTypeDecl::Enum(en) => {
                let ei = u32::try_from(enums.len()).expect("enum count fits u32");
                enum_idx.insert(tid, ei);

                let mut variants = Vec::with_capacity(en.variants.len());
                for (v_idx, var) in en.variants.iter().enumerate() {
                    let v_idx_u32 = u32::try_from(v_idx).expect("variant index fits u32");
                    variant_idx.insert((tid, v_idx_u32), next_variant_idx);
                    next_variant_idx = next_variant_idx
                        .checked_add(1)
                        .expect("total variant count fits u32");
                    variants.push(StaticEnumVariantDesc {
                        index: v_idx_u32,
                        name: var.name.as_str().to_owned(),
                        alias: var.alias.clone(),
                        json_rename: var.json_rename.clone(),
                        skip: var.skip,
                    });
                }

                enums.push(StaticEnumDesc {
                    pkg_idx: pkg_idx.raw(),
                    name: td.name.as_str().to_owned(),
                    namespace_path,
                    type_tag: nominal_type_tag(tid),
                    variants,
                });
            }
            LocalTypeDecl::Interface(_) | LocalTypeDecl::RecursiveTypeAlias { .. } => {}
        }
    }

    // 3. Static RawFunctionObjects (first-class function values, bound-method
    // targets, and interface default/impl methods).
    let mut functions: Vec<StaticFuncDesc> = Vec::new();
    let mut raw_func_idx: FxHashMap<FuncId, u32> = FxHashMap::default();
    let mut intern_static_func = |fid: FuncId| -> Option<u32> {
        if let Some(&idx) = raw_func_idx.get(&fid) {
            return Some(idx);
        }
        let cfid = reach.compiled_func_id(fid)?;
        let &tramp_cl_id = trampolines.get(&cfid)?;
        let entry_fn_ptr_idx = intern_fn_ptr(tramp_cl_id);
        let (pkg_idx, lf) = program.func(fid);
        let name = format_func_display_name(program, *pkg_idx, &lf.key);
        let idx = u32::try_from(functions.len()).expect("static func count fits u32");
        functions.push(StaticFuncDesc {
            pkg_idx: pkg_idx.raw(),
            name,
            namespace: None,
            entry_fn_ptr_idx,
            capture_count: 0,
        });
        raw_func_idx.insert(fid, idx);
        Some(idx)
    };

    for &fid in &reach.raw_func_values {
        let _ = intern_static_func(fid);
    }

    // 4. Interfaces and their static ImplRuleObjects.
    let mut interfaces: Vec<StaticInterfaceDesc> = Vec::new();
    let mut interface_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let unknown_ty_idx =
        u32::try_from(reach.type_index(&TypeKey::Unknown)).expect("type index fits u32");

    for &tid in &reach.types {
        let (pkg_idx, td) = program.type_def(tid);
        let LocalTypeDecl::Interface(iface) = &td.decl else {
            continue;
        };
        let ii = u32::try_from(interfaces.len()).expect("interface count fits u32");
        interface_idx.insert(tid, ii);

        let method_names: Vec<String> = iface
            .methods
            .iter()
            .map(|m| m.name.as_str().to_owned())
            .collect();

        let structural_default_fid = iface.structural_default.map(|(_, fid)| fid);
        let default_fn_indices: Vec<Option<u32>> = iface
            .methods
            .iter()
            .map(|m| {
                let def_fid = m.default.or(if iface.methods.len() == 1 {
                    structural_default_fid
                } else {
                    None
                });
                def_fid.and_then(&mut intern_static_func)
            })
            .collect();

        let rule_indices = reach
            .interface_rules
            .get(&tid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut impl_rules: Vec<StaticImplRuleDesc> = Vec::with_capacity(rule_indices.len() + 1);

        for &rule_idx in rule_indices {
            let (owner_pkg_idx, rule) = &program.impl_rules[rule_idx];
            let generic_count = if let TyTemplate::Class(cid, _) = &rule.for_ty_pattern
                && let LocalTypeDecl::Class(cls) = &program.type_def(*cid).1.decl
            {
                cls.generic_param_count
            } else {
                0
            };

            let target_ty_key = template_to_type_key(program, &rule.for_ty_pattern);
            let for_ty_idx = reach
                .static_type_map
                .get(&target_ty_key)
                .map_or(unknown_ty_idx, |&i| {
                    u32::try_from(i).expect("type index fits u32")
                });

            let interface_args_ty_indices: Vec<u32> = rule
                .interface_args
                .iter()
                .map(|arg| {
                    let k = template_to_type_key(program, arg);
                    reach.static_type_map.get(&k).map_or(unknown_ty_idx, |&i| {
                        u32::try_from(i).expect("type index fits u32")
                    })
                })
                .collect();

            let method_fn_indices: Vec<Option<u32>> = iface
                .methods
                .iter()
                .map(|iface_m| {
                    rule.methods
                        .iter()
                        .find(|(name, _)| name == &iface_m.name)
                        .and_then(|&(_, impl_fid)| intern_static_func(impl_fid))
                })
                .collect();

            let field_links: Vec<u32> = rule
                .field_links
                .iter()
                .map(|&slot| generic_count + slot)
                .collect();

            impl_rules.push(StaticImplRuleDesc {
                owner_pkg_idx: owner_pkg_idx.raw(),
                for_ty_idx,
                interface_args_ty_indices,
                method_fn_indices,
                field_links,
            });
        }

        // Append catch-all fallback rule for structural interfaces (`ToString`, `Equals`, `ToJson`).
        if iface.structural_default.is_some() && default_fn_indices.iter().any(Option::is_some) {
            impl_rules.push(StaticImplRuleDesc {
                owner_pkg_idx: pkg_idx.raw(),
                for_ty_idx: unknown_ty_idx,
                interface_args_ty_indices: Vec::new(),
                method_fn_indices: default_fn_indices.clone(),
                field_links: Vec::new(),
            });
        }

        interfaces.push(StaticInterfaceDesc {
            pkg_idx: pkg_idx.raw(),
            name: td.name.as_str().to_owned(),
            namespace_path: format_namespace_path(&td.namespace),
            type_tag: nominal_type_tag(tid),
            type_args: u16::try_from(iface.args.len()).expect("interface type_args fits u16"),
            method_names,
            default_fn_indices,
            impl_rules,
        });
    }

    // 5. Deduplicated StaticTypeDescs parallel to `reach.static_types`.
    let types: Vec<StaticTypeDesc> = reach
        .static_types
        .iter()
        .map(|key| match key {
            TypeKey::Null => StaticTypeDesc::Null,
            TypeKey::Bool => StaticTypeDesc::Bool,
            TypeKey::Int => StaticTypeDesc::Int,
            TypeKey::Float => StaticTypeDesc::Float,
            TypeKey::String => StaticTypeDesc::String,
            TypeKey::Bytes => StaticTypeDesc::Bytes,
            TypeKey::Bigint => StaticTypeDesc::BigInt,
            TypeKey::Class(tid, args) => match class_idx.get(tid) {
                Some(&ci) => StaticTypeDesc::Class(
                    ci,
                    args.iter()
                        .map(|a| u32::try_from(reach.type_index(a)).expect("type index fits u32"))
                        .collect(),
                ),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::Enum(tid) => match enum_idx.get(tid) {
                Some(&ei) => StaticTypeDesc::Enum(ei),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::Interface(tid, args) => match interface_idx.get(tid) {
                Some(&ii) => StaticTypeDesc::Interface(
                    ii,
                    args.iter()
                        .map(|a| u32::try_from(reach.type_index(a)).expect("type index fits u32"))
                        .collect(),
                ),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::Array(inner) => StaticTypeDesc::Array(
                u32::try_from(reach.type_index(inner)).expect("type index fits u32"),
            ),
            TypeKey::Map(k, v) => StaticTypeDesc::Map(
                u32::try_from(reach.type_index(k)).expect("type index fits u32"),
                u32::try_from(reach.type_index(v)).expect("type index fits u32"),
            ),
            TypeKey::Tuple(elems) => StaticTypeDesc::Tuple(
                elems
                    .iter()
                    .map(|e| u32::try_from(reach.type_index(e)).expect("type index fits u32"))
                    .collect(),
            ),
            TypeKey::Optional(inner) => StaticTypeDesc::Optional(
                u32::try_from(reach.type_index(inner)).expect("type index fits u32"),
            ),
            TypeKey::Union(members) => StaticTypeDesc::Union(
                members
                    .iter()
                    .map(|m| u32::try_from(reach.type_index(m)).expect("type index fits u32"))
                    .collect(),
            ),
            TypeKey::LiteralInt(n) => StaticTypeDesc::LiteralInt(*n),
            TypeKey::LiteralBool(b) => StaticTypeDesc::LiteralBool(*b),
            TypeKey::LiteralString(s) => StaticTypeDesc::LiteralString(s.clone()),
            TypeKey::LiteralFloat(bits) => StaticTypeDesc::LiteralFloat(*bits),
            TypeKey::Function => StaticTypeDesc::Function,
            TypeKey::Future => StaticTypeDesc::Future,
            TypeKey::Unknown => StaticTypeDesc::Unknown,
            TypeKey::Never => StaticTypeDesc::Never,
            TypeKey::Type => StaticTypeDesc::Type,
        })
        .collect();

    // 6. Long string literals (`> SmolStringObject::MAX_LEN` bytes).
    let mut strings: Vec<String> = Vec::new();
    let mut long_string_idx: FxHashMap<usize, u32> = FxHashMap::default();
    for (idx, text) in reach.strings.iter().enumerate() {
        if text.len() > SmolStringObject::MAX_LEN {
            let li = u32::try_from(strings.len()).expect("long string count fits u32");
            strings.push(text.clone());
            long_string_idx.insert(idx, li);
        }
    }

    let class_count = classes.len();
    let enum_count = enums.len();
    let variant_count = next_variant_idx as usize;
    let interface_count = interfaces.len();
    let type_count = types.len();
    let func_count = functions.len();
    let long_string_count = strings.len();

    let meta = StaticProgramMetadata {
        packages,
        classes,
        enums,
        interfaces,
        types,
        functions,
        strings,
    };
    let meta_bytes = borsh::to_vec(&meta).expect("failed to Borsh-serialize StaticProgramMetadata");

    StaticMetadataPlan {
        meta_bytes,
        fn_ptrs,
        class_count,
        enum_count,
        variant_count,
        interface_count,
        type_count,
        func_count,
        long_string_count,
        class_idx,
        enum_idx,
        variant_idx,
        interface_idx,
        raw_func_idx,
        long_string_idx,
    }
}

/// Helper for assembling fixed-layout C-ABI structs with relocations.
struct StructWriter {
    buf: Vec<u8>,
    data_relocs: Vec<(u32, DataId, i64)>,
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
        self.write_data_ptr_offset(offset, target, 0);
    }

    fn write_data_ptr_offset(&mut self, offset: usize, target: DataId, addend: i64) {
        self.data_relocs.push((
            u32::try_from(offset).expect("offset fits u32"),
            target,
            addend,
        ));
    }

    fn write_func_ptr(&mut self, offset: usize, target: ClFuncId) {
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
/// `SmolStringObject`s, raw byte blobs, Borsh `StaticProgramMetadata`,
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

    emit_smol_strings(module, reach, symbols)?;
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

/// Emits static 32-byte `SmolStringObject` literals directly in `.rodata` for
/// every string in `reach.strings` with `s.len() <= SmolStringObject::MAX_LEN`.
fn emit_smol_strings<M: Module>(
    module: &mut M,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> EmitResult<()> {
    for (idx, text) in reach.strings.iter().enumerate() {
        let Some(&did) = symbols.smol_string_data.get(&idx) else {
            continue;
        };
        let bytes = text.as_bytes();
        debug_assert!(bytes.len() <= SmolStringObject::MAX_LEN);
        let mut w = StructWriter::new(SMOL_STRING_SIZE);
        w.write_u8(SMOL_STRING_HEADER_OFFSET, ObjectLayout::SmolString as u8);
        w.write_u8(SMOL_STRING_HEADER_OFFSET + 1, 0);
        w.write_u8(
            SMOL_STRING_LEN_OFFSET,
            u8::try_from(bytes.len()).expect("SmolString len <= 29 fits u8"),
        );
        w.buf[SMOL_STRING_TEXT_OFFSET..SMOL_STRING_TEXT_OFFSET + bytes.len()]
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

            let cfid = reach.top_level_funcs[&fid];
            let tramp = symbols.trampolines[&cfid];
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
                LocalTypeDecl::Interface(_) => TypeKey::Interface(tid, Vec::new()),
                LocalTypeDecl::RecursiveTypeAlias { .. } => return None,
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
