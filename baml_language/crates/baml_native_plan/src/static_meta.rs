//! The static-metadata plan: the Borsh-encoded [`StaticProgramMetadata`]
//! blob and the table indices every backend needs to lay out its static data.
//!
//! [`prepare_static_metadata`] assigns each reachable class, enum, enum
//! variant, interface, type, static function object, and long string literal a
//! slot index in the runtime's pointer tables, and records every function
//! entry point the runtime calls through (trampolines, class hook adapters,
//! BEP-092 entry points) in [`StaticMetadataPlan::fn_ptrs`]. Function entry
//! points are opaque handles of type `F` chosen by the backend: the native
//! backend uses its Cranelift function id, and a backend that addresses
//! functions through a table can use its own index. The metadata blob refers
//! to functions only by position in `fn_ptrs`.
//!
//! The backend then emits:
//! - the blob itself,
//! - one function address per `fn_ptrs` entry, in order,
//! - zeroed pointer tables of `class_count`, `enum_count`, `variant_count`,
//!   `interface_count`, `type_count`, `func_count`, and `long_string_count`
//!   slots, which `baml_rt_init_static_metadata` fills at startup.

use std::hash::Hash;

use baml_bcu::{
    FuncId, FuncKey, GlobalId, LocalTypeDecl, TypeDefId, mangle_class_symbol, mangle_enum_symbol,
    mangle_package_id, mir::TyTemplate,
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use baml_type::typetag;
use bex2_abi::{
    CLASS_HOOK_CLEANUP, CLASS_HOOK_EQ, CLASS_HOOK_FROM_JSON, CLASS_HOOK_HASH, CLASS_HOOK_TO_JSON,
    CLASS_HOOK_TO_STRING, PANIC_BIT, STATIC_WELL_KNOWN_NONE, StaticClassDesc, StaticEnumDesc,
    StaticEnumVariantDesc, StaticFieldDesc, StaticFnParamTypeDesc, StaticFuncDesc,
    StaticGlobalDesc, StaticImplRuleDesc, StaticInterfaceBoundDesc, StaticInterfaceDesc,
    StaticLangPackage, StaticPackageDesc, StaticPackageKind, StaticParamDesc,
    StaticProgramMetadata, StaticTypeAliasDesc, StaticTypeDesc, StaticWellKnown, WellKnownClass,
    truncate_class_tag,
};
use bex2_heap_types::{SmallStringObject, TypeTag};
use rustc_hash::FxHashMap;

use crate::{
    reach::{
        CompiledFuncId, CompiledFuncKey, ReachableSet, TypeKey, format_func_display_name,
        interface_req_ty_to_type_key, realized_ty_to_type_key, template_to_type_key,
    },
    reloc::IdRelocation,
};

/// Class hook adapter entry points declared by the backend for one class.
///
/// Each entry pairs the BAML hook function with the backend's handle for the
/// adapter that the runtime calls. `from_json`, `to_json`, `eq`, `hash`, and
/// `to_string` adapters have the uniform trampoline signature; `cleanup` has
/// the cleanup-hook signature `(mutator, obj*)`.
#[derive(Debug, Clone)]
pub struct ClassHookFuncs<F> {
    pub from_json: Option<(FuncId, F)>,
    pub to_json: Option<(FuncId, F)>,
    pub eq: Option<(FuncId, F)>,
    pub hash: Option<(FuncId, F)>,
    pub to_string: Option<(FuncId, F)>,
    pub cleanup: Option<(FuncId, F)>,
}

impl<F> Default for ClassHookFuncs<F> {
    fn default() -> Self {
        Self {
            from_json: None,
            to_json: None,
            eq: None,
            hash: None,
            to_string: None,
            cleanup: None,
        }
    }
}

/// Pre-built Borsh-serialized [`StaticProgramMetadata`] and deterministic table
/// index maps shared between symbol declaration, MIR lowering, `baml_program_init`,
/// and static data emission. `F` is the backend's function handle type.
#[derive(Debug, Clone)]
pub struct StaticMetadataPlan<F> {
    pub meta_bytes: Vec<u8>,
    pub fn_ptrs: Vec<F>,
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
pub fn nominal_type_tag(tid: TypeDefId) -> u64 {
    (typetag::CLASS_BASE as u64) + u64::from(tid.raw())
}

/// Computes the boxed `Value` header word for an instance of class `tid`,
/// carrying its truncated nominal class tag plus `IS_PANIC` when `is_panic`
/// holds (single source of truth shared by `lower.rs` and `trampoline.rs`).
#[inline]
pub fn instance_value_header(tid: TypeDefId, is_panic: bool) -> u64 {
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
pub fn package_symbol_id(pkg: &baml_mir_linker::LinkedPackage) -> String {
    let lang = match pkg.kind {
        PackageKind::Language(lp) => Some(lp),
        PackageKind::Ordinary => None,
    };
    mangle_package_id(lang, &pkg.meta_digest)
}

/// Builds and Borsh-serializes [`StaticProgramMetadata`], assigning every
/// class, enum, variant, interface, type, function, and long string its
/// deterministic slot index in `__baml_*_table`.
pub fn prepare_static_metadata<F: Copy + Eq + Hash>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, F>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs<F>>,
    bep092_rust_funcs: &FxHashMap<FuncId, F>,
) -> StaticMetadataPlan<F> {
    prepare_static_metadata_relocated(
        program,
        reach,
        trampolines,
        class_hook_funcs,
        bep092_rust_funcs,
        &IdRelocation::identity(),
    )
}

/// [`prepare_static_metadata`] with type tags and global slots mapped through
/// `reloc`, for a module loaded into a running program.
pub fn prepare_static_metadata_relocated<F: Copy + Eq + Hash>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, F>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs<F>>,
    bep092_rust_funcs: &FxHashMap<FuncId, F>,
    reloc: &IdRelocation,
) -> StaticMetadataPlan<F> {
    let mut fn_ptrs: Vec<F> = Vec::new();
    let mut fn_ptr_map: FxHashMap<F, u32> = FxHashMap::default();
    let mut intern_fn_ptr = |cl_id: F| -> u32 {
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
                    let hook_entries: [(&str, Option<F>, bool); 6] = [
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
                            && let Some(&entry) = bep092_rust_funcs.get(&fid)
                        {
                            let entry_fn_ptr_idx = intern_fn_ptr(entry);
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
                    type_tag: nominal_type_tag(reloc.type_def(tid)),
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
                    type_tag: nominal_type_tag(reloc.type_def(tid)),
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
            type_tag: nominal_type_tag(reloc.type_def(tid)),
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
            type_tag: nominal_type_tag(reloc.type_def(tid)),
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
            CompiledFuncKey::TopLevel(fid) => *fid,
            CompiledFuncKey::Lambda { root, .. } => *root,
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
            slot: u32::try_from(reloc.global_slot(GlobalId::new(
                u32::try_from(slot).expect("global slot fits u32"),
            )))
            .expect("global slot fits u32"),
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
