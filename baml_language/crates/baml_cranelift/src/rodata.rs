//! Static metadata serialization (`StaticProgramMetadata` -> Borsh `.rodata`),
//! writable `.bss` runtime pointer tables (`StaticRuntimeTables`), inline
//! `SmallStringObject` literals, export tables with startup type-pointer
//! patches, `baml pack` dispatch tables, unwind tables, and GC stack maps.

use baml_bcu::{
    FuncId, FuncKey, LocalTypeDecl, TypeDefId, mangle_class_symbol, mangle_enum_symbol,
    mangle_package_id, mir::TyTemplate,
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use baml_type::typetag;
use bex2_abi::{
    CLASS_HOOK_CLEANUP, CLASS_HOOK_EQ, CLASS_HOOK_FROM_JSON, CLASS_HOOK_HASH, CLASS_HOOK_TO_JSON,
    CLASS_HOOK_TO_STRING, EXPORT_TABLE_FUNC_COUNT_OFFSET, EXPORT_TABLE_FUNCS_PTR_OFFSET,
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
    PACK_TARGET_SUBCOMMAND_PTR_OFFSET, PANIC_BIT, SMALL_STRING_HEADER_OFFSET,
    SMALL_STRING_LEN_OFFSET, SMALL_STRING_SIZE, SMALL_STRING_TEXT_OFFSET,
    STATIC_TABLES_CLASS_COUNT_OFFSET, STATIC_TABLES_CLASS_SYMBOL_SLOTS_PTR_OFFSET,
    STATIC_TABLES_CLASSES_PTR_OFFSET, STATIC_TABLES_ENUM_COUNT_OFFSET,
    STATIC_TABLES_ENUM_SYMBOL_SLOTS_PTR_OFFSET, STATIC_TABLES_ENUMS_PTR_OFFSET,
    STATIC_TABLES_EXPORT_PATCH_COUNT_OFFSET, STATIC_TABLES_EXPORT_PATCHES_PTR_OFFSET,
    STATIC_TABLES_FUNC_COUNT_OFFSET, STATIC_TABLES_FUNCS_PTR_OFFSET,
    STATIC_TABLES_INTERFACE_COUNT_OFFSET, STATIC_TABLES_INTERFACES_PTR_OFFSET, STATIC_TABLES_SIZE,
    STATIC_TABLES_STRING_COUNT_OFFSET, STATIC_TABLES_STRINGS_PTR_OFFSET,
    STATIC_TABLES_TYPE_COUNT_OFFSET, STATIC_TABLES_TYPES_PTR_OFFSET,
    STATIC_TABLES_VARIANT_COUNT_OFFSET, STATIC_TABLES_VARIANTS_PTR_OFFSET, STATIC_WELL_KNOWN_NONE,
    StaticClassDesc, StaticEnumDesc, StaticEnumVariantDesc, StaticFieldDesc, StaticFnParamTypeDesc,
    StaticFuncDesc, StaticGlobalDesc, StaticImplRuleDesc, StaticInterfaceBoundDesc,
    StaticInterfaceDesc, StaticLangPackage, StaticPackageDesc, StaticPackageKind, StaticParamDesc,
    StaticProgramMetadata, StaticTypeAliasDesc, StaticTypeDesc, StaticWellKnown,
    UNWIND_TABLE_ENTRIES_PTR_OFFSET, UNWIND_TABLE_ENTRY_COUNT_OFFSET, UNWIND_TABLE_SIZE,
    WellKnownClass, truncate_class_tag,
};
use bex2_heap_types::{ObjectLayout, SmallStringObject, TypeTag};
use cranelift_module::{DataDescription, DataId, FuncId as CraneliftFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

use crate::{
    CompileError, CompileRoots, PackMode,
    reach::{
        CompiledFuncId, ReachableSet, TypeKey, format_func_display_name,
        interface_req_ty_to_type_key, realized_ty_to_type_key, runtime_ty_to_type_key,
        template_to_type_key,
    },
    symbols::{ClassHookFuncs, CompiledSymbols},
};

type EmitResult<T> = Result<T, CompileError>;

/// Collected per-function GC stack-map sites ready for encoding into `baml_stack_maps`.
#[derive(Debug, Clone)]
pub(crate) struct FuncStackMaps {
    pub func_id: CraneliftFuncId,
    /// `(return_address_offset_in_func, encoded_slot_words)` sorted by offset.
    pub sites: Vec<(u32, Vec<u32>)>,
}

/// Pre-built Borsh-serialized [`StaticProgramMetadata`] and deterministic table
/// index maps shared between symbol declaration, MIR lowering, `baml_program_init`,
/// and `.rodata`/`.bss` emission.
#[derive(Debug, Clone)]
pub(crate) struct StaticMetadataPlan {
    pub meta_bytes: Vec<u8>,
    pub fn_ptrs: Vec<CraneliftFuncId>,
    pub class_count: usize,
    pub enum_count: usize,
    pub variant_count: usize,
    pub interface_count: usize,
    pub type_count: usize,
    pub func_count: usize,
    pub long_string_count: usize,
    /// Linker-resolved `__baml_class_*` symbol name per class (length == `class_count`).
    pub class_symbols: Vec<String>,
    /// Linker-resolved `__baml_enum_*` symbol name per enum (length == `enum_count`).
    pub enum_symbols: Vec<String>,
    pub class_idx: FxHashMap<TypeDefId, u32>,
    pub enum_idx: FxHashMap<TypeDefId, u32>,
    pub variant_idx: FxHashMap<(TypeDefId, u32), u32>,
    pub interface_idx: FxHashMap<TypeDefId, u32>,
    pub raw_func_idx: FxHashMap<FuncId, u32>,
    /// Maps each reachable lambda (`CompiledFuncId` with `is_closure`) to its
    /// `RawFunctionObject` slot index in `__baml_funcs_table`.
    pub lambda_func_idx: FxHashMap<CompiledFuncId, u32>,
    /// Maps `reach.strings` index (for strings `> SmallStringObject::MAX_LEN`) to
    /// its slot index in `__baml_strings_table`.
    pub long_string_idx: FxHashMap<usize, u32>,
}

/// Converts a `baml_mir_linker::PackageKind` into `bex2_abi::StaticPackageKind`.
const fn convert_package_kind(kind: baml_mir_linker::PackageKind) -> StaticPackageKind {
    match kind {
        // `bex2_heap_types::LangPackage` does not yet carry a `Codex` variant;
        // provider packages do not need special runtime `PackageKind` identity.
        baml_mir_linker::PackageKind::Ordinary
        | baml_mir_linker::PackageKind::Language(baml_base::LangPackage::Codex) => {
            StaticPackageKind::Ordinary
        }
        baml_mir_linker::PackageKind::Language(lp) => StaticPackageKind::Language(match lp {
            baml_base::LangPackage::Baml => StaticLangPackage::Baml,
            baml_base::LangPackage::Reflect => StaticLangPackage::Reflect,
            baml_base::LangPackage::Ai => StaticLangPackage::Ai,
            baml_base::LangPackage::Log => StaticLangPackage::Log,
            baml_base::LangPackage::Trace => StaticLangPackage::Trace,
            baml_base::LangPackage::Testing => StaticLangPackage::Testing,
            baml_base::LangPackage::Assert => StaticLangPackage::Assert,
            baml_base::LangPackage::Openai => StaticLangPackage::Openai,
            baml_base::LangPackage::Anthropic => StaticLangPackage::Anthropic,
            baml_base::LangPackage::Typesafeai => StaticLangPackage::Typesafeai,
            baml_base::LangPackage::Google => StaticLangPackage::Google,
            baml_base::LangPackage::Aws => StaticLangPackage::Aws,
            baml_base::LangPackage::Vercel => StaticLangPackage::Vercel,
            baml_base::LangPackage::ClaudeCode => StaticLangPackage::ClaudeCode,
            baml_base::LangPackage::Codex => unreachable!(),
        }),
    }
}

/// Computes the deterministic runtime `TypeTag` for a nominal `TypeDefId`.
#[inline]
#[allow(clippy::cast_sign_loss)]
pub(crate) fn nominal_type_tag(tid: TypeDefId) -> u64 {
    (typetag::CLASS_BASE as u64) + u64::from(tid.raw())
}

/// Computes the boxed `Value` header word for an instance of class `tid`,
/// carrying its truncated nominal class tag plus `IS_PANIC` when `is_panic`
/// holds (single source of truth shared by `lower.rs` and `trampoline.rs`).
#[inline]
pub(crate) fn instance_value_header(tid: TypeDefId, is_panic: bool) -> u64 {
    let trunc_tag = u64::from(truncate_class_tag(TypeTag::from_raw(nominal_type_tag(tid))).raw());
    if is_panic {
        trunc_tag | PANIC_BIT
    } else {
        trunc_tag
    }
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

/// Canonical mangled package identifier for a linked package.
///
/// Language prelude packages keep their manifest name so pre-generated `std_*`
/// glue links unchanged; ordinary packages use their `.bmeta` content digest
/// prefix (`h<16-hex>`), matching `baml_rust_workspace`.
pub(crate) fn package_symbol_id(pkg: &baml_mir_linker::LinkedPackage) -> String {
    let lang = match pkg.kind {
        PackageKind::Language(lp) => Some(lp),
        PackageKind::Ordinary => None,
    };
    mangle_package_id(lang, &pkg.meta_digest)
}

/// Builds and Borsh-serializes [`StaticProgramMetadata`], assigning every
/// class, enum, variant, interface, type, function, and long string its
/// deterministic slot index in `__baml_*_table`.
pub(crate) fn prepare_static_metadata(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, CraneliftFuncId>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs>,
    bep092_rust_funcs: &FxHashMap<FuncId, crate::symbols::RuntimeCallSpec>,
) -> StaticMetadataPlan {
    let mut fn_ptrs: Vec<CraneliftFuncId> = Vec::new();
    let mut fn_ptr_map: FxHashMap<CraneliftFuncId, u32> = FxHashMap::default();
    let mut intern_fn_ptr = |cl_id: CraneliftFuncId| -> u32 {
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

    // Static RawFunctionObject table shared by class hooks, first-class functions,
    // bound methods, interface methods, and closure lambdas.
    let mut functions: Vec<StaticFuncDesc> = Vec::new();
    let mut raw_func_idx: FxHashMap<FuncId, u32> = FxHashMap::default();
    let mut lambda_func_idx: FxHashMap<CompiledFuncId, u32> = FxHashMap::default();

    // 2. Classes & Enums (+ flattened EnumVariants).
    let mut classes: Vec<StaticClassDesc> = Vec::new();
    let mut class_symbols: Vec<String> = Vec::new();
    let mut class_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let mut enums: Vec<StaticEnumDesc> = Vec::new();
    let mut enum_symbols: Vec<String> = Vec::new();
    let mut enum_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let mut variant_idx: FxHashMap<(TypeDefId, u32), u32> = FxHashMap::default();
    let mut next_variant_idx = 0u32;

    for &tid in &reach.types {
        let (pkg_idx, td) = program.type_def(tid);
        let pkg_sym_id = package_symbol_id(program.package(*pkg_idx));
        let ns_strs: Vec<&str> = td.namespace.iter().map(baml_base::Name::as_str).collect();
        let namespace_path = format_namespace_path(&td.namespace);
        match &td.decl {
            LocalTypeDecl::Class(cls) => {
                let ci = u32::try_from(classes.len()).expect("class count fits u32");
                class_idx.insert(tid, ci);
                class_symbols.push(mangle_class_symbol(&pkg_sym_id, &ns_strs, td.name.as_str()));

                let fields: Vec<StaticFieldDesc> = cls
                    .fields
                    .iter()
                    .map(|field| {
                        // Use `field.template` (not `field.ty`) so generic class
                        // fields preserve `StaticTypeDesc::TypeArgRef(slot)` for
                        // runtime generic JSON decoding (`NB-46`).
                        let fty_key = template_to_type_key(program, &field.template);
                        let ty_idx = u32::try_from(reach.type_index(&fty_key))
                            .expect("field type index fits u32");
                        StaticFieldDesc {
                            name: field.name.as_str().to_owned(),
                            description: field.description.clone(),
                            alias: field.alias.clone(),
                            docstring: field.docstring.clone(),
                            json_rename: field.json_rename.clone(),
                            skip: field.skip,
                            stream_done: field.stream_done,
                            must_exist: field.must_exist,
                            json_flatten: field.json_flatten,
                            json_fallback: field.json_fallback,
                            json_omit_null: field.json_omit_null,
                            redact: field.redact,
                            ty_idx,
                        }
                    })
                    .collect();

                let mut methods: Vec<(String, u32)> = Vec::new();
                let mut cleanup: Option<u32> = None;
                if let Some(h) = class_hook_funcs.get(&tid) {
                    let hook_entries: [(&str, Option<CraneliftFuncId>, bool); 6] = [
                        (CLASS_HOOK_FROM_JSON, h.from_json.map(|(_, id)| id), false),
                        (CLASS_HOOK_TO_JSON, h.to_json.map(|(_, id)| id), false),
                        (CLASS_HOOK_EQ, h.eq.map(|(_, id)| id), false),
                        (CLASS_HOOK_HASH, h.hash.map(|(_, id)| id), false),
                        (CLASS_HOOK_TO_STRING, h.to_string.map(|(_, id)| id), false),
                        (CLASS_HOOK_CLEANUP, h.cleanup.map(|(_, id)| id), true),
                    ];
                    for (hook_name, cl_opt, is_cleanup) in hook_entries {
                        if let Some(adapter_cl_id) = cl_opt {
                            let entry_fn_ptr_idx = intern_fn_ptr(adapter_cl_id);
                            let func_idx =
                                u32::try_from(functions.len()).expect("static func count fits u32");
                            functions.push(StaticFuncDesc {
                                pkg_idx: pkg_idx.raw(),
                                name: format!("{}.{hook_name}", td.name),
                                namespace: namespace_path.clone(),
                                entry_fn_ptr_idx,
                                ..StaticFuncDesc::default()
                            });
                            let method_pos =
                                u32::try_from(methods.len()).expect("class method count fits u32");
                            methods.push((hook_name.to_owned(), func_idx));
                            if is_cleanup {
                                cleanup = Some(method_pos);
                            }
                        }
                    }
                }
                if Some(tid) == reach.ops_types.default_hasher_class {
                    for (method_name, fid_opt) in [
                        ("new", reach.ops_types.default_hasher_new),
                        ("_write", reach.ops_types.default_hasher_write),
                        ("_finish", reach.ops_types.default_hasher_finish),
                    ] {
                        if let Some(fid) = fid_opt
                            && let Some(spec) = bep092_rust_funcs.get(&fid)
                        {
                            let entry_fn_ptr_idx = intern_fn_ptr(spec.rt_func_id);
                            let func_idx =
                                u32::try_from(functions.len()).expect("static func count fits u32");
                            functions.push(StaticFuncDesc {
                                pkg_idx: pkg_idx.raw(),
                                name: format!("{}.{method_name}", td.name),
                                namespace: namespace_path.clone(),
                                entry_fn_ptr_idx,
                                ..StaticFuncDesc::default()
                            });
                            methods.push((method_name.to_owned(), func_idx));
                        }
                    }
                }

                classes.push(StaticClassDesc {
                    pkg_idx: pkg_idx.raw(),
                    name: td.name.as_str().to_owned(),
                    namespace_path,
                    docstring: cls.docstring.clone(),
                    type_tag: nominal_type_tag(tid),
                    type_args: u16::try_from(cls.generic_param_count)
                        .expect("generic_param_count fits u16"),
                    is_rust: cls.rust.is_some() || cls.rust_type__vm_only.is_some(),
                    is_panic: cls.is_panic,
                    description: cls.description.clone(),
                    alias: cls.alias.clone(),
                    stream_done: cls.stream_done,
                    redact: cls.redact,
                    fields,
                    methods,
                    cleanup,
                });
            }
            LocalTypeDecl::Enum(en) => {
                let ei = u32::try_from(enums.len()).expect("enum count fits u32");
                enum_idx.insert(tid, ei);
                enum_symbols.push(mangle_enum_symbol(&pkg_sym_id, &ns_strs, td.name.as_str()));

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
                        description: var.description.clone(),
                        alias: var.alias.clone(),
                        docstring: var.docstring.clone(),
                        json_rename: var.json_rename.clone(),
                        skip: var.skip,
                    });
                }

                enums.push(StaticEnumDesc {
                    pkg_idx: pkg_idx.raw(),
                    name: td.name.as_str().to_owned(),
                    namespace_path,
                    description: en.description.clone(),
                    alias: en.alias.clone(),
                    docstring: en.docstring.clone(),
                    type_tag: nominal_type_tag(tid),
                    variants,
                });
            }
            LocalTypeDecl::Interface(_) | LocalTypeDecl::RecursiveTypeAlias { .. } => {}
        }
    }

    let unknown_ty_idx =
        u32::try_from(reach.type_index(&TypeKey::Unknown)).expect("type index fits u32");
    let lookup_template_ty = |tmpl: &TyTemplate| -> u32 {
        let k = template_to_type_key(program, tmpl);
        reach.static_type_map.get(&k).map_or(unknown_ty_idx, |&i| {
            u32::try_from(i).expect("type idx fits u32")
        })
    };

    // 2b. Recursive TypeAliases (`TypeAliasObject`s in `PackageArena`).
    let mut type_aliases: Vec<StaticTypeAliasDesc> = Vec::new();
    let mut type_alias_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    for &tid in &reach.types {
        let (pkg_idx, td) = program.type_def(tid);
        let LocalTypeDecl::RecursiveTypeAlias { definition } = &td.decl else {
            continue;
        };
        let ai = u32::try_from(type_aliases.len()).expect("type alias count fits u32");
        type_alias_idx.insert(tid, ai);
        let def_key = realized_ty_to_type_key(program, definition);
        let def_ty_idx = reach
            .static_type_map
            .get(&def_key)
            .map_or(unknown_ty_idx, |&i| {
                u32::try_from(i).expect("type idx fits u32")
            });
        type_aliases.push(StaticTypeAliasDesc {
            pkg_idx: pkg_idx.raw(),
            name: td.name.as_str().to_owned(),
            namespace_path: format_namespace_path(&td.namespace),
            type_tag: nominal_type_tag(tid),
            def_ty_idx,
        });
    }

    let extract_sig = |mir_fn: &baml_bcu::mir::MirFunction| match &mir_fn.signature {
        Some(sig) => {
            let ps: Vec<StaticParamDesc> = sig
                .param_names
                .iter()
                .enumerate()
                .map(|(i, pname)| {
                    let is_kwarg = mir_fn.layout.0.get(i).map_or_else(
                        || sig.param_has_default.get(i).copied().unwrap_or(false),
                        Option::is_some,
                    );
                    StaticParamDesc {
                        name: pname.clone(),
                        is_kwarg,
                        ty_idx: sig
                            .param_types
                            .get(i)
                            .map_or(unknown_ty_idx, &lookup_template_ty),
                    }
                })
                .collect();
            let r = lookup_template_ty(&sig.return_type);
            let th = lookup_template_ty(&sig.throws_type);
            (sig.docstring.clone(), ps, Some(r), Some(th))
        }
        None => {
            let ps: Vec<StaticParamDesc> = if mir_fn.layout.0.is_empty() {
                vec![
                    StaticParamDesc {
                        name: String::new(),
                        is_kwarg: false,
                        ty_idx: unknown_ty_idx,
                    };
                    mir_fn.arity
                ]
            } else {
                mir_fn
                    .layout
                    .0
                    .iter()
                    .map(|slot| StaticParamDesc {
                        name: slot
                            .as_ref()
                            .map_or_else(String::new, |n| n.as_str().to_owned()),
                        is_kwarg: slot.is_some(),
                        ty_idx: unknown_ty_idx,
                    })
                    .collect()
            };
            (None, ps, None, None)
        }
    };

    // 3. Static RawFunctionObjects (first-class function values, bound-method
    // targets, closure lambdas, and interface default/impl methods).
    let mut intern_static_func = |fid: FuncId| -> Option<u32> {
        if let Some(&idx) = raw_func_idx.get(&fid) {
            return Some(idx);
        }
        let compiled_func_id = reach.compiled_func_id(fid)?;
        let &tramp_cl_id = trampolines.get(&compiled_func_id)?;
        let entry_fn_ptr_idx = intern_fn_ptr(tramp_cl_id);
        let (pkg_idx, lf) = program.func(fid);
        let spec = &reach.funcs[compiled_func_id.as_usize()];
        let (name, ns, is_free_export) = match &lf.key {
            FuncKey::Free(wn) => (
                wn.name().as_str().to_owned(),
                format_namespace_path(wn.namespace()),
                lf.body.origin != baml_bcu::mir::FunctionOrigin::Internal,
            ),
            FuncKey::Method { name, .. }
            | FuncKey::InterfaceDefault { name, .. }
            | FuncKey::ImplMethod { name, .. } => (name.as_str().to_owned(), None, false),
            _ => (
                format_func_display_name(program, *pkg_idx, &lf.key),
                None,
                false,
            ),
        };
        let (docstring, params, ret_ty_idx, throws_ty_idx) = extract_sig(&lf.body);
        let idx = u32::try_from(functions.len()).expect("static func count fits u32");
        functions.push(StaticFuncDesc {
            pkg_idx: pkg_idx.raw(),
            name,
            namespace: ns,
            docstring,
            entry_fn_ptr_idx,
            type_arg_count: u32::try_from(spec.type_arity).expect("type_arity fits u32"),
            capture_count: 0,
            body_required_type_args: spec.body_required_type_args,
            is_free_export,
            params,
            ret_ty_idx,
            throws_ty_idx,
        });
        raw_func_idx.insert(fid, idx);
        Some(idx)
    };

    for &fid in &reach.raw_func_values {
        let _ = intern_static_func(fid);
    }

    // 4. Interfaces and their static ImplRuleObjects.
    // Pre-assign interface indices so `generic_param_bounds` can cross-reference any interface.
    let mut interface_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let mut iface_tids: Vec<TypeDefId> = Vec::new();
    for &tid in &reach.types {
        let (_, td) = program.type_def(tid);
        if matches!(&td.decl, LocalTypeDecl::Interface(_)) {
            let ii = u32::try_from(iface_tids.len()).expect("interface count fits u32");
            interface_idx.insert(tid, ii);
            iface_tids.push(tid);
        }
    }

    let lookup_assoc_idx = |iface_tid: TypeDefId, member: &str| -> u32 {
        let (_, td) = program.type_def(iface_tid);
        if let LocalTypeDecl::Interface(decl) = &td.decl
            && let Some(pos) = decl.assoc.iter().position(|(n, _)| n.as_str() == member)
        {
            return u32::try_from(pos).expect("assoc index fits u32");
        }
        0
    };

    let mut interfaces: Vec<StaticInterfaceDesc> = Vec::with_capacity(iface_tids.len());
    for tid in iface_tids {
        let (pkg_idx, td) = program.type_def(tid);
        let LocalTypeDecl::Interface(iface) = &td.decl else {
            unreachable!();
        };

        let method_names: Vec<String> = iface
            .methods
            .iter()
            .map(|m| m.name.as_str().to_owned())
            .collect();

        let default_fn_indices: Vec<Option<u32>> = iface
            .methods
            .iter()
            .map(|m| {
                let def_fid = m.default.or_else(|| {
                    iface.structural_default.as_ref().and_then(|(_, methods)| {
                        methods
                            .iter()
                            .find(|(n, _)| n == &m.name)
                            .map(|(_, fid)| *fid)
                    })
                });
                def_fid.and_then(&mut intern_static_func)
            })
            .collect();

        let rule_indices = reach
            .interface_rules
            .get(&tid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut impl_rules: Vec<StaticImplRuleDesc> = Vec::with_capacity(rule_indices.len());

        for &rule_idx in rule_indices {
            let (owner_pkg_idx, rule) = &program.impl_rules[rule_idx];
            let generic_count = if let TyTemplate::Class(cid, _) = &rule.for_ty_pattern
                && let LocalTypeDecl::Class(cls) = &program.type_def(*cid).1.decl
            {
                cls.generic_param_count
            } else {
                0
            };

            let for_ty_idx = lookup_template_ty(&rule.for_ty_pattern);
            let interface_args_ty_indices: Vec<u32> = rule
                .interface_args
                .iter()
                .map(&lookup_template_ty)
                .collect();
            let interface_assoc: Vec<(u32, u32)> = rule
                .interface_assoc
                .iter()
                .map(|(member, ty)| {
                    (
                        lookup_assoc_idx(tid, member.as_str()),
                        lookup_template_ty(ty),
                    )
                })
                .collect();
            let generic_param_bounds: Vec<Vec<StaticInterfaceBoundDesc>> = rule
                .generic_param_bounds
                .iter()
                .map(|bounds| {
                    bounds
                        .iter()
                        .filter_map(|b| {
                            let &bi = interface_idx.get(&b.interface)?;
                            Some(StaticInterfaceBoundDesc {
                                iface_idx: bi,
                                args_ty_indices: b.args.iter().map(&lookup_template_ty).collect(),
                                assoc_bindings: b
                                    .assoc
                                    .iter()
                                    .map(|(m, t)| {
                                        (
                                            lookup_assoc_idx(b.interface, m.as_str()),
                                            lookup_template_ty(t),
                                        )
                                    })
                                    .collect(),
                            })
                        })
                        .collect()
                })
                .collect();

            let rule_frame_indices: Vec<u32> = (0..rule.generic_arity)
                .map(|slot| {
                    let k = TypeKey::TypeArgRef(u32::try_from(slot).expect("slot fits u32"));
                    reach.static_type_map.get(&k).map_or(unknown_ty_idx, |&i| {
                        u32::try_from(i).expect("type idx fits u32")
                    })
                })
                .collect();

            let mut method_fn_indices: Vec<Option<u32>> = Vec::with_capacity(iface.methods.len());
            let mut method_frames: Vec<Vec<u32>> = Vec::with_capacity(iface.methods.len());
            for iface_m in &iface.methods {
                let m_opt = rule
                    .methods
                    .iter()
                    .find(|(name, _)| name == &iface_m.name)
                    .and_then(|&(_, impl_fid)| intern_static_func(impl_fid));
                if m_opt.is_some() {
                    method_frames.push(rule_frame_indices.clone());
                } else {
                    method_frames.push(Vec::new());
                }
                method_fn_indices.push(m_opt);
            }

            let field_links: Vec<u32> = rule
                .field_links
                .iter()
                .map(|&slot| generic_count + slot)
                .collect();

            impl_rules.push(StaticImplRuleDesc {
                owner_pkg_idx: owner_pkg_idx.raw(),
                for_ty_idx,
                generic_param_bounds,
                interface_args_ty_indices,
                interface_assoc,
                method_fn_indices,
                method_frames,
                field_links,
            });
        }

        let assoc_names: Vec<String> = iface
            .assoc
            .iter()
            .map(|(n, _)| n.as_str().to_owned())
            .collect();
        let lookup_req_ty = |ty: &baml_bcu::mir::RuntimeTy| -> u32 {
            let k = interface_req_ty_to_type_key(tid, iface, ty);
            reach.static_type_map.get(&k).map_or(unknown_ty_idx, |&i| {
                u32::try_from(i).expect("type idx fits u32")
            })
        };
        let requires: Vec<StaticInterfaceBoundDesc> = iface
            .requires
            .iter()
            .filter_map(|req| {
                let &ri = interface_idx.get(&req.name)?;
                Some(StaticInterfaceBoundDesc {
                    iface_idx: ri,
                    args_ty_indices: req.generics.iter().map(&lookup_req_ty).collect(),
                    assoc_bindings: req
                        .associated_types
                        .iter()
                        .map(|(m, ty)| (lookup_assoc_idx(req.name, m.as_str()), lookup_req_ty(ty)))
                        .collect(),
                })
            })
            .collect();
        interfaces.push(StaticInterfaceDesc {
            pkg_idx: pkg_idx.raw(),
            name: td.name.as_str().to_owned(),
            namespace_path: format_namespace_path(&td.namespace),
            type_tag: nominal_type_tag(tid),
            type_args: u16::try_from(iface.args.len()).expect("interface type_args fits u16"),
            field_count: u16::try_from(iface.fields.len()).expect("interface field_count fits u16"),
            assoc_count: u16::try_from(assoc_names.len()).expect("interface assoc_count fits u16"),
            assoc_names,
            requires,
            structural_default: iface.structural_default.as_ref().map(|(kind, _)| *kind),
            method_names,
            default_fn_indices,
            impl_rules,
        });
    }

    // Materialize a `RawFunctionObject` for every reachable closure lambda so
    // `ClosureObject::function` is always a real arena-resident descriptor carrying
    // exact `(type_arg_count, capture_count)` for GC tracing.
    for spec in &reach.funcs {
        if !spec.is_closure {
            continue;
        }
        let Some(&tramp_cl_id) = trampolines.get(&spec.id) else {
            continue;
        };
        let entry_fn_ptr_idx = intern_fn_ptr(tramp_cl_id);
        let mir_fn = spec.mir_func(program);
        let capture_count = u32::try_from(spec.mir_body(program).captures.len())
            .expect("lambda capture_count fits u32");
        let type_arg_count = u32::try_from(spec.type_arity).expect("type_arity fits u32");
        let root_fid = match &spec.key {
            crate::reach::CompiledFuncKey::TopLevel(fid) => *fid,
            crate::reach::CompiledFuncKey::Lambda { root, .. } => *root,
        };
        let (pkg_idx, _) = program.func(root_fid);
        let (docstring, params, ret_ty_idx, throws_ty_idx) = extract_sig(mir_fn);
        let idx = u32::try_from(functions.len()).expect("static func count fits u32");
        functions.push(StaticFuncDesc {
            pkg_idx: pkg_idx.raw(),
            name: spec.display_name.clone(),
            namespace: None,
            docstring,
            entry_fn_ptr_idx,
            type_arg_count,
            capture_count,
            body_required_type_args: spec.body_required_type_args,
            is_free_export: false,
            params,
            ret_ty_idx,
            throws_ty_idx,
        });
        lambda_func_idx.insert(spec.id, idx);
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
            TypeKey::EnumVariant(tid, vname) => match enum_idx.get(tid) {
                Some(&ei) => StaticTypeDesc::EnumVariant(ei, vname.clone()),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::Interface(tid, args, assoc) => match interface_idx.get(tid) {
                Some(&ii) => StaticTypeDesc::Interface(
                    ii,
                    args.iter()
                        .map(|a| u32::try_from(reach.type_index(a)).expect("type index fits u32"))
                        .collect(),
                    assoc
                        .iter()
                        .map(|(n, t)| {
                            (
                                n.clone(),
                                u32::try_from(reach.type_index(t)).expect("type index fits u32"),
                            )
                        })
                        .collect(),
                ),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::TypeAlias(tid) => match type_alias_idx.get(tid) {
                Some(&ai) => StaticTypeDesc::TypeAlias(ai),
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
            TypeKey::LiteralBigint(s) => StaticTypeDesc::LiteralBigInt(s.clone()),
            TypeKey::Function(params, ret, throws) => StaticTypeDesc::Function {
                params: params
                    .iter()
                    .map(|(name, pty, mode)| StaticFnParamTypeDesc {
                        name: name.clone(),
                        ty_idx: u32::try_from(reach.type_index(pty)).expect("type index fits u32"),
                        mode: *mode,
                    })
                    .collect(),
                ret: u32::try_from(reach.type_index(ret)).expect("type index fits u32"),
                throws: u32::try_from(reach.type_index(throws)).expect("type index fits u32"),
            },
            TypeKey::Future(ok, err) => StaticTypeDesc::Future(
                u32::try_from(reach.type_index(ok)).expect("type index fits u32"),
                u32::try_from(reach.type_index(err)).expect("type index fits u32"),
            ),
            TypeKey::Resource => StaticTypeDesc::Resource,
            TypeKey::PromptAst => StaticTypeDesc::PromptAst,
            TypeKey::Unknown => StaticTypeDesc::Unknown,
            TypeKey::Never => StaticTypeDesc::Never,
            TypeKey::Type => StaticTypeDesc::Type,
            TypeKey::TypeArgRef(slot) => StaticTypeDesc::TypeArgRef(*slot),
            TypeKey::AssociatedTypeProjection {
                base,
                iface,
                iface_args,
                iface_assoc,
                member,
            } => match interface_idx.get(iface) {
                Some(&ii) => StaticTypeDesc::AssociatedTypeProjection {
                    base: u32::try_from(reach.type_index(base)).expect("type index fits u32"),
                    iface_idx: ii,
                    iface_args: iface_args
                        .iter()
                        .map(|a| u32::try_from(reach.type_index(a)).expect("type index fits u32"))
                        .collect(),
                    iface_assoc: iface_assoc
                        .iter()
                        .map(|(n, t)| {
                            (
                                n.clone(),
                                u32::try_from(reach.type_index(t)).expect("type index fits u32"),
                            )
                        })
                        .collect(),
                    member: member.clone(),
                },
                None => StaticTypeDesc::Unknown,
            },
        })
        .collect();

    // 5b. Package globals (`PackageObject::global_slots` -> `Runtime::globals[slot]`).
    let globals: Vec<StaticGlobalDesc> = program
        .globals
        .iter()
        .enumerate()
        .map(|(slot, (pkg_idx, lg))| StaticGlobalDesc {
            pkg_idx: pkg_idx.raw(),
            namespace_path: format_namespace_path(&lg.namespace),
            name: lg.name.as_str().to_owned(),
            slot: u32::try_from(slot).expect("global slot fits u32"),
        })
        .collect();

    // 6. Long string literals (`> SmallStringObject::MAX_LEN` bytes).
    let mut strings: Vec<String> = Vec::new();
    let mut long_string_idx: FxHashMap<usize, u32> = FxHashMap::default();
    for (idx, text) in reach.strings.iter().enumerate() {
        if text.len() > SmallStringObject::MAX_LEN {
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

    let mut well_known = StaticWellKnown::default();
    for wk in WellKnownClass::ALL {
        well_known.classes[wk.index()] = reach.well_known.classes[wk.index()]
            .and_then(|tid| class_idx.get(&tid).copied())
            .unwrap_or(STATIC_WELL_KNOWN_NONE);
    }
    well_known.ordering_enum = reach
        .well_known
        .ordering_enum
        .and_then(|tid| enum_idx.get(&tid).copied());

    let meta = StaticProgramMetadata {
        root_package_idx: program.root_package.raw(),
        packages,
        classes,
        enums,
        interfaces,
        type_aliases,
        types,
        functions,
        globals,
        strings,
        well_known,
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
        class_symbols,
        enum_symbols,
        class_idx,
        enum_idx,
        variant_idx,
        interface_idx,
        raw_func_idx,
        lambda_func_idx,
        long_string_idx,
    }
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
    emit_abi_guard_ref(module)?;

    Ok(())
}

/// Link-time ABI guard symbol defined by `bex2_runtime/src/native_abi.rs` (`NB-76`).
///
/// Emits a read-only pointer anchor referencing `baml_abi_v6_4a2e8c1b` so linking
/// a `program.o` produced by `baml_cranelift` against an ABI-mismatched
/// `libbex2_runtime.a` fails at link time.
const NATIVE_ABI_GUARD_SYMBOL: &str = "baml_abi_v6_4a2e8c1b";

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
