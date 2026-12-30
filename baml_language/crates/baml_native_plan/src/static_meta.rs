//! Target-independent static metadata planning (`StaticProgramMetadata` ->
//! Borsh bytes) and runtime pointer-table index maps shared by Cranelift and
//! WebAssembly backends.

use std::{hash::Hash, mem::offset_of};

use baml_bcu::{
    FuncId, FuncKey, LocalTypeDecl, TypeDefId, WellKnownType, mangle_class_symbol,
    mangle_enum_symbol, mangle_package_id,
    mir::{FunctionOrigin, TyTemplate},
};
use baml_mir_linker::{LinkedMirProgram, LinkedPackage, PackageKind};
use baml_type::typetag;
use bex2_abi::{
    PANIC_BIT, STATIC_WELL_KNOWN_NONE, StaticClassDesc, StaticEnumDesc, StaticEnumVariantDesc,
    StaticFieldDesc, StaticFnParamTypeDesc, StaticFuncDesc, StaticGlobalDesc, StaticImplRuleDesc,
    StaticInterfaceBoundDesc, StaticInterfaceDesc, StaticLangPackage, StaticPackageDesc,
    StaticPackageKind, StaticParamDesc, StaticProgramMetadata, StaticRuntimeTables, StaticTagDesc,
    StaticTypeAliasDesc, StaticTypeDesc, StaticWellKnown, WellKnownClass, truncate_class_tag,
};
use bex2_heap_types::{SmallStringObject, TypeTag};
use rustc_hash::FxHashMap;

use crate::{
    reach::{
        CompiledFuncId, HASHER_FNS, HookKind, Hooks, ReachableSet, TypeKey,
        format_func_display_name, interface_req_ty_to_type_key, template_to_type_key,
    },
    reloc::IdRelocation,
};

/// A writable `.bss` pointer table populated at startup by
/// `baml_rt_init_static_metadata` and described by [`StaticRuntimeTables`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeTable {
    Classes,
    Enums,
    Variants,
    Interfaces,
    Types,
    Funcs,
    Strings,
}

impl RuntimeTable {
    /// Declaration, definition, and `StaticRuntimeTables` write order.
    pub const ALL: [Self; 7] = [
        Self::Classes,
        Self::Enums,
        Self::Variants,
        Self::Interfaces,
        Self::Types,
        Self::Funcs,
        Self::Strings,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Classes => "classes",
            Self::Enums => "enums",
            Self::Variants => "variants",
            Self::Interfaces => "interfaces",
            Self::Types => "types",
            Self::Funcs => "funcs",
            Self::Strings => "strings",
        }
    }

    /// `(ptr, count)` field offsets in [`StaticRuntimeTables`].
    pub const fn fields(self) -> (usize, usize) {
        type T = StaticRuntimeTables;
        match self {
            Self::Classes => (offset_of!(T, classes_ptr), offset_of!(T, class_count)),
            Self::Enums => (offset_of!(T, enums_ptr), offset_of!(T, enum_count)),
            Self::Variants => (offset_of!(T, variants_ptr), offset_of!(T, variant_count)),
            Self::Interfaces => (
                offset_of!(T, interfaces_ptr),
                offset_of!(T, interface_count),
            ),
            Self::Types => (offset_of!(T, types_ptr), offset_of!(T, type_count)),
            Self::Funcs => (offset_of!(T, funcs_ptr), offset_of!(T, func_count)),
            Self::Strings => (offset_of!(T, strings_ptr), offset_of!(T, string_count)),
        }
    }
}

/// Pre-declared C-ABI hook adapter function handles for a reachable class.
pub type ClassHookFuncs<F> = Hooks<(CompiledFuncId, F)>;

/// Pre-built Borsh-serialized [`StaticProgramMetadata`] and deterministic table
/// index maps shared between symbol declaration, MIR lowering, and static-data
/// emission. Generic over backend function handle `F`.
#[derive(Debug, Clone)]
pub struct StaticMetadataPlan<F> {
    pub meta_bytes: Vec<u8>,
    pub fn_ptrs: Vec<F>,
    /// Slot count of each [`RuntimeTable`], indexed by `RuntimeTable as usize`.
    pub table_lens: [usize; RuntimeTable::ALL.len()],
    /// Linker-resolved `__baml_class_*` symbol name per class.
    pub class_symbols: Vec<String>,
    /// Linker-resolved `__baml_enum_*` symbol name per enum.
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

impl<F> StaticMetadataPlan<F> {
    pub fn table_len(&self, t: RuntimeTable) -> usize {
        self.table_lens[t as usize]
    }
}

/// Converts a `baml_mir_linker::PackageKind` into `bex2_abi::StaticPackageKind`.
const fn convert_package_kind(kind: PackageKind) -> StaticPackageKind {
    match kind {
        PackageKind::Ordinary => StaticPackageKind::Ordinary,
        PackageKind::Language(lp) => StaticPackageKind::Language(match lp {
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
            baml_base::LangPackage::Codex => StaticLangPackage::Codex,
            baml_base::LangPackage::Sap => StaticLangPackage::Sap,
            baml_base::LangPackage::Ast => StaticLangPackage::Ast,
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
/// holds.
#[inline]
pub fn instance_value_header(tid: TypeDefId, is_panic: bool) -> u64 {
    let trunc_tag = u64::from(truncate_class_tag(TypeTag::from_raw(nominal_type_tag(tid))).raw());
    if is_panic {
        trunc_tag | PANIC_BIT
    } else {
        trunc_tag
    }
}

/// Canonical mangled package identifier for a linked package.
pub fn package_symbol_id(pkg: &LinkedPackage) -> String {
    let lang = match pkg.kind {
        PackageKind::Language(lp) => Some(lp),
        PackageKind::Ordinary => None,
    };
    mangle_package_id(lang, &pkg.rust_digest, pkg.symbol_suffix.as_deref())
}

fn format_namespace_path(namespace: &[baml_base::Name]) -> Option<String> {
    (!namespace.is_empty()).then(|| {
        let segments: Vec<&str> = namespace.iter().map(baml_base::Name::as_str).collect();
        segments.join(".")
    })
}

fn push_indexed<T>(items: &mut Vec<T>, item: T) -> u32 {
    let idx = u32::try_from(items.len()).expect("static table index fits u32");
    items.push(item);
    idx
}

fn type_idx(reach: &ReachableSet, key: &TypeKey) -> u32 {
    u32::try_from(reach.static_types.index(key)).expect("type index fits u32")
}

fn type_idx_or(reach: &ReachableSet, key: &TypeKey, unknown: u32) -> u32 {
    reach
        .static_types
        .get(key)
        .map_or(unknown, |i| u32::try_from(i).expect("type index fits u32"))
}

/// Builds and Borsh-serializes [`StaticProgramMetadata`] for a static program
/// (identity relocation, without embedded `PackageInterface` surfaces).
pub fn prepare_static_metadata<F: Copy + Eq + Hash>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, F>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs<F>>,
    bep092_rust_fn_handles: &FxHashMap<FuncId, F>,
) -> StaticMetadataPlan<F> {
    prepare_static_metadata_with_options(
        program,
        reach,
        trampolines,
        class_hook_funcs,
        bep092_rust_fn_handles,
        &IdRelocation::identity(),
        false,
    )
}

/// Builds and Borsh-serializes [`StaticProgramMetadata`] for a host program
/// that enables runtime `reflect.Package.compile`, embedding every package's
/// `PackageInterface` compile surface directly on its [`bex2_heap_types::PackageObject`].
pub fn prepare_static_metadata_with_surfaces<F: Copy + Eq + Hash>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, F>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs<F>>,
    bep092_rust_fn_handles: &FxHashMap<FuncId, F>,
) -> StaticMetadataPlan<F> {
    prepare_static_metadata_with_options(
        program,
        reach,
        trampolines,
        class_hook_funcs,
        bep092_rust_fn_handles,
        &IdRelocation::identity(),
        true,
    )
}

/// Builds and Borsh-serializes [`StaticProgramMetadata`], relocating nominal
/// type tags and global slots according to `reloc`.
pub fn prepare_static_metadata_relocated<F: Copy + Eq + Hash>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, F>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs<F>>,
    bep092_rust_fn_handles: &FxHashMap<FuncId, F>,
    reloc: &IdRelocation,
) -> StaticMetadataPlan<F> {
    prepare_static_metadata_with_options(
        program,
        reach,
        trampolines,
        class_hook_funcs,
        bep092_rust_fn_handles,
        reloc,
        false,
    )
}

fn prepare_static_metadata_with_options<F: Copy + Eq + Hash>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    trampolines: &FxHashMap<CompiledFuncId, F>,
    class_hook_funcs: &FxHashMap<TypeDefId, ClassHookFuncs<F>>,
    bep092_rust_fn_handles: &FxHashMap<FuncId, F>,
    reloc: &IdRelocation,
    include_surfaces: bool,
) -> StaticMetadataPlan<F> {
    let mut fn_ptrs: Vec<F> = Vec::new();
    let mut fn_ptr_map: FxHashMap<F, u32> = FxHashMap::default();
    let mut intern_fn_ptr = |handle: F| -> u32 {
        if let Some(&idx) = fn_ptr_map.get(&handle) {
            return idx;
        }
        let idx = u32::try_from(fn_ptrs.len()).expect("static fn_ptr count fits u32");
        fn_ptrs.push(handle);
        fn_ptr_map.insert(handle, idx);
        idx
    };

    // 1. Packages (1-to-1 with `program.packages`).
    let packages: Vec<StaticPackageDesc> = program
        .packages
        .iter()
        .map(|pkg| {
            let edges = pkg
                .edges
                .iter()
                .map(|edge| (edge.name.as_str().to_owned(), edge.target.raw()))
                .collect();
            let surface = if include_surfaces {
                Some(
                    pkg.meta
                        .encode_artifact()
                        .expect("linked package BcuMeta encodes as PackageInterface artifact"),
                )
            } else {
                None
            };
            StaticPackageDesc {
                kind: convert_package_kind(pkg.kind),
                name: pkg.display_name.as_str().to_owned(),
                version: String::new(),
                edges,
                surface,
            }
        })
        .collect();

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
        let mapped_tid = reloc.type_def(tid);
        match &td.decl {
            LocalTypeDecl::Class(cls) => {
                let ci = u32::try_from(classes.len()).expect("class count fits u32");
                class_idx.insert(tid, ci);
                class_symbols.push(mangle_class_symbol(&pkg_sym_id, &ns_strs, td.name.as_str()));

                let fields: Vec<StaticFieldDesc> = cls
                    .fields
                    .iter()
                    .map(|field| {
                        let fty_key = template_to_type_key(&field.template);
                        let ty_idx = type_idx(reach, &fty_key);
                        StaticFieldDesc {
                            name: field.name.as_str().to_owned(),
                            alias: field.alias.clone(),
                            docstring: field.docstring.clone(),
                            json_rename: field.json_rename.clone(),
                            skip: field.skip,
                            json_flatten: field.json_flatten,
                            json_fallback: field.json_fallback,
                            json_omit_null: field.json_omit_null,
                            ty_idx,
                            tags: Vec::new(),
                        }
                    })
                    .collect();

                let mut methods: Vec<(String, u32)> = Vec::new();
                let mut push_method = |method_name: &str, fn_ptr: F| -> u32 {
                    let entry_fn_ptr_idx = intern_fn_ptr(fn_ptr);
                    let func_idx = push_indexed(
                        &mut functions,
                        StaticFuncDesc {
                            pkg_idx: pkg_idx.raw(),
                            name: format!("{}.{method_name}", td.name),
                            namespace: namespace_path.clone(),
                            entry_fn_ptr_idx,
                            ..StaticFuncDesc::default()
                        },
                    );
                    push_indexed(&mut methods, (method_name.to_owned(), func_idx))
                };
                let mut cleanup: Option<u32> = None;
                if let Some(h) = class_hook_funcs.get(&tid) {
                    for (kind, hook) in HookKind::ALL.into_iter().zip(h) {
                        if let Some((_, adapter_fn)) = *hook {
                            let method_pos = push_method(kind.method(), adapter_fn);
                            if kind == HookKind::Cleanup {
                                cleanup = Some(method_pos);
                            }
                        }
                    }
                }
                if Some(tid) == reach.lang.well_known(WellKnownType::DefaultHasher) {
                    // Store the raw 3-arg BEP-092 C-ABI handles under internal
                    // `$hasher.*` names so step 3b can attach the uniform 6-arg
                    // `TrampolineFn` entries under `"new"`, `"_write"`, `"_finish"`
                    // for reflection and grafted scion calls.
                    for (method_name, fid_opt) in
                        HASHER_FNS.into_iter().zip(reach.lang.hasher_fns())
                    {
                        if let Some(fid) = fid_opt
                            && let Some(&handle) = bep092_rust_fn_handles.get(&fid)
                        {
                            push_method(&format!("$hasher.{method_name}"), handle);
                        }
                    }
                }

                classes.push(StaticClassDesc {
                    pkg_idx: pkg_idx.raw(),
                    name: td.name.as_str().to_owned(),
                    namespace_path,
                    docstring: cls.docstring.clone(),
                    type_tag: nominal_type_tag(mapped_tid),
                    type_args: u16::try_from(cls.generic_param_count)
                        .expect("generic_param_count fits u16"),
                    is_rust: cls.rust.is_some()
                        || cls.rust_type__vm_only.is_some()
                        || cls.declared_crossing.runtime_owned(),
                    is_panic: cls.is_panic,
                    fields,
                    methods,
                    cleanup,
                    tags: Vec::new(),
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
                        alias: var.alias.clone(),
                        docstring: var.docstring.clone(),
                        json_rename: var.json_rename.clone(),
                        skip: var.skip,
                        tags: Vec::new(),
                    });
                }

                enums.push(StaticEnumDesc {
                    pkg_idx: pkg_idx.raw(),
                    name: td.name.as_str().to_owned(),
                    namespace_path,
                    docstring: en.docstring.clone(),
                    type_tag: nominal_type_tag(mapped_tid),
                    variants,
                    tags: Vec::new(),
                });
            }
            LocalTypeDecl::Interface(_) | LocalTypeDecl::RecursiveTypeAlias { .. } => {}
        }
    }

    let unknown_ty_idx = type_idx(reach, &TypeKey::Unknown);
    let lookup_template_ty = |tmpl: &TyTemplate| -> u32 {
        type_idx_or(reach, &template_to_type_key(tmpl), unknown_ty_idx)
    };

    // 2b. Recursive TypeAliases.
    let mut type_aliases: Vec<StaticTypeAliasDesc> = Vec::new();
    let mut type_alias_idx: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    for &tid in &reach.types {
        let (pkg_idx, td) = program.type_def(tid);
        let LocalTypeDecl::RecursiveTypeAlias { definition } = &td.decl else {
            continue;
        };
        let ai = u32::try_from(type_aliases.len()).expect("type alias count fits u32");
        type_alias_idx.insert(tid, ai);
        let def_ty_idx = lookup_template_ty(definition.as_ty_template());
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

    // 3. Static RawFunctionObjects.
    let mut intern_static_func = |fid: FuncId| -> Option<u32> {
        if let Some(&idx) = raw_func_idx.get(&fid) {
            return Some(idx);
        }
        let compiled_func_id = reach.compiled_func_id(fid)?;
        let &tramp_fn = trampolines.get(&compiled_func_id)?;
        let entry_fn_ptr_idx = intern_fn_ptr(tramp_fn);
        let (pkg_idx, lf) = program.func(fid);
        let spec = &reach.funcs[compiled_func_id.as_usize()];
        let (name, ns, is_free_export) = match &lf.key {
            FuncKey::Free(wn) => (
                wn.name().as_str().to_owned(),
                format_namespace_path(wn.namespace()),
                lf.body.origin.is_exported(),
            ),
            FuncKey::Method { name, .. }
            | FuncKey::InterfaceDefault { name, .. }
            | FuncKey::DefaultImplMethod { name, .. }
            | FuncKey::ImplMethod { name, .. } => (name.as_str().to_owned(), None, false),
            _ => (
                format_func_display_name(program, *pkg_idx, &lf.key),
                None,
                false,
            ),
        };
        let (docstring, params, ret_ty_idx, throws_ty_idx) = extract_sig(&lf.body);
        let idx = push_indexed(
            &mut functions,
            StaticFuncDesc {
                pkg_idx: pkg_idx.raw(),
                name,
                namespace: ns,
                docstring,
                entry_fn_ptr_idx,
                type_arg_count: u32::try_from(spec.type_arity).expect("type_arity fits u32"),
                capture_count: 0,
                body_required_type_args: spec.body_required_type_args,
                is_free_export,
                is_macro: lf.body.origin == FunctionOrigin::Macro,
                params,
                ret_ty_idx,
                throws_ty_idx,
                tags: Vec::new(),
            },
        );
        raw_func_idx.insert(fid, idx);
        Some(idx)
    };

    for &fid in &reach.raw_func_values {
        let _ = intern_static_func(fid);
    }

    // 3b. Attach reachable inherent class methods to their `StaticClassDesc::methods`
    //     so `ClassObject::methods` exposes them for reflection and grafted scion
    //     `DependencyItemKind::ClassMethod` / `ClassMethodEntry` resolution.
    for (&tid, &ci) in &class_idx {
        let LocalTypeDecl::Class(cls) = &program.type_def(tid).1.decl else {
            continue;
        };
        let cls_desc = &mut classes[ci as usize];
        for (mname, mfid) in &cls.methods {
            if cls_desc.methods.iter().any(|(n, _)| n == mname.as_str()) {
                continue;
            }
            if let Some(func_idx) = intern_static_func(*mfid) {
                cls_desc.methods.push((mname.as_str().to_owned(), func_idx));
            }
        }
    }

    // 3c. Attach baked typed tag entries (`StaticTagDesc`) onto classes, fields,
    //     enums, and variants now that both `class_idx` and `intern_static_func`
    //     are populated.
    let mut resolve_tags = |entries: &[baml_bcu::LocalTagEntry]| -> Vec<StaticTagDesc> {
        entries
            .iter()
            .filter_map(|entry| {
                let &tag_class_idx = class_idx.get(&entry.tag_class)?;
                let build_func_idx = intern_static_func(entry.thunk)?;
                Some(StaticTagDesc {
                    tag_class_idx,
                    build_func_idx,
                })
            })
            .collect()
    };
    for (&tid, &ci) in &class_idx {
        let LocalTypeDecl::Class(cls) = &program.type_def(tid).1.decl else {
            continue;
        };
        let cls_desc = &mut classes[ci as usize];
        cls_desc.tags = resolve_tags(&cls.tags);
        for (field_desc, field) in cls_desc.fields.iter_mut().zip(&cls.fields) {
            field_desc.tags = resolve_tags(&field.tags);
        }
    }
    for (&tid, &ei) in &enum_idx {
        let LocalTypeDecl::Enum(en) = &program.type_def(tid).1.decl else {
            continue;
        };
        let en_desc = &mut enums[ei as usize];
        en_desc.tags = resolve_tags(&en.tags);
        for (var_desc, var) in en_desc.variants.iter_mut().zip(&en.variants) {
            var_desc.tags = resolve_tags(&var.tags);
        }
    }

    // 4. Interfaces and ImplRules.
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
            .map(|m| iface.method_default(m).and_then(&mut intern_static_func))
            .collect();

        let default_impl_fn_indices: Option<Vec<Option<u32>>> =
            iface.default_impl.as_ref().map(|_| {
                iface
                    .methods
                    .iter()
                    .map(|m| {
                        iface
                            .default_impl_method(m)
                            .and_then(&mut intern_static_func)
                    })
                    .collect()
            });

        let mut rule_indices: Vec<usize> = reach
            .interface_rules
            .get(&tid)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        rule_indices.sort_unstable();
        let mut impl_rules: Vec<StaticImplRuleDesc> = Vec::new();

        for rule_idx in rule_indices {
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
                    type_idx_or(reach, &k, unknown_ty_idx)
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
            type_idx_or(
                reach,
                &interface_req_ty_to_type_key(tid, iface, ty),
                unknown_ty_idx,
            )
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
            is_tuple_compare: iface.tuple_compare_default.is_some(),
            default_impl_fn_indices,
            method_names,
            default_fn_indices,
            impl_rules,
        });
    }

    // Reachable closure lambdas.
    for spec in &reach.funcs {
        if !spec.is_closure() {
            continue;
        }
        let Some(&tramp_fn) = trampolines.get(&spec.id) else {
            continue;
        };
        let entry_fn_ptr_idx = intern_fn_ptr(tramp_fn);
        let mir_fn = spec.key.resolve(program);
        let capture_count = u32::try_from(spec.mir_body(program).captures.len())
            .expect("lambda capture_count fits u32");
        let type_arg_count = u32::try_from(spec.type_arity).expect("type_arity fits u32");
        let (pkg_idx, _) = program.func(spec.key.root());
        let (docstring, params, ret_ty_idx, throws_ty_idx) = extract_sig(mir_fn);
        let idx = push_indexed(
            &mut functions,
            StaticFuncDesc {
                pkg_idx: pkg_idx.raw(),
                name: spec.display_name.clone(),
                namespace: None,
                docstring,
                entry_fn_ptr_idx,
                type_arg_count,
                capture_count,
                body_required_type_args: spec.body_required_type_args,
                is_free_export: false,
                is_macro: false,
                params,
                ret_ty_idx,
                throws_ty_idx,
                tags: Vec::new(),
            },
        );
        lambda_func_idx.insert(spec.id, idx);
    }

    // 4c. Tags of every interned function. `reach` made each thunk a function
    //     value, so step 3 has interned them all.
    for (&fid, &idx) in &raw_func_idx {
        functions[idx as usize].tags = program
            .func(fid)
            .1
            .tags
            .iter()
            .filter_map(|entry| {
                Some(StaticTagDesc {
                    tag_class_idx: *class_idx.get(&entry.tag_class)?,
                    build_func_idx: *raw_func_idx.get(&entry.thunk)?,
                })
            })
            .collect();
    }

    // 5. Deduplicated StaticTypeDescs.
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
                Some(&ci) => {
                    StaticTypeDesc::Class(ci, args.iter().map(|a| type_idx(reach, a)).collect())
                }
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
                    args.iter().map(|a| type_idx(reach, a)).collect(),
                    assoc
                        .iter()
                        .map(|(n, t)| (n.clone(), type_idx(reach, t)))
                        .collect(),
                ),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::TypeAlias(tid) => match type_alias_idx.get(tid) {
                Some(&ai) => StaticTypeDesc::TypeAlias(ai),
                None => StaticTypeDesc::Unknown,
            },
            TypeKey::Array(inner) => StaticTypeDesc::Array(type_idx(reach, inner)),
            TypeKey::Map(k, v) => StaticTypeDesc::Map(type_idx(reach, k), type_idx(reach, v)),
            TypeKey::Tuple(elems) => {
                StaticTypeDesc::Tuple(elems.iter().map(|e| type_idx(reach, e)).collect())
            }
            TypeKey::Optional(inner) => StaticTypeDesc::Optional(type_idx(reach, inner)),
            TypeKey::Union(members) => {
                StaticTypeDesc::Union(members.iter().map(|m| type_idx(reach, m)).collect())
            }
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
                        ty_idx: type_idx(reach, pty),
                        mode: *mode,
                    })
                    .collect(),
                ret: type_idx(reach, ret),
                throws: type_idx(reach, throws),
            },
            TypeKey::Future(ok, err) => {
                StaticTypeDesc::Future(type_idx(reach, ok), type_idx(reach, err))
            }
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
                    base: type_idx(reach, base),
                    iface_idx: ii,
                    iface_args: iface_args.iter().map(|a| type_idx(reach, a)).collect(),
                    iface_assoc: iface_assoc
                        .iter()
                        .map(|(n, t)| (n.clone(), type_idx(reach, t)))
                        .collect(),
                    member: member.clone(),
                },
                None => StaticTypeDesc::Unknown,
            },
        })
        .collect();

    // 5b. Package globals (relocated).
    let globals: Vec<StaticGlobalDesc> = program
        .globals
        .iter()
        .enumerate()
        .map(|(slot, (pkg_idx, lg))| StaticGlobalDesc {
            pkg_idx: pkg_idx.raw(),
            namespace_path: format_namespace_path(&lg.namespace),
            name: lg.name.as_str().to_owned(),
            slot: u32::try_from(reloc.global_slot(baml_bcu::GlobalId::new(
                u32::try_from(slot).expect("global slot fits u32"),
            )))
            .expect("global slot fits u32"),
        })
        .collect();

    // 6. Long string literals.
    let mut strings: Vec<String> = Vec::new();
    let mut long_string_idx: FxHashMap<usize, u32> = FxHashMap::default();
    for (idx, text) in reach.strings.iter().enumerate() {
        if text.len() > SmallStringObject::MAX_LEN {
            let li = u32::try_from(strings.len()).expect("long string count fits u32");
            strings.push(text.clone());
            long_string_idx.insert(idx, li);
        }
    }

    let table_lens = RuntimeTable::ALL.map(|t| match t {
        RuntimeTable::Classes => classes.len(),
        RuntimeTable::Enums => enums.len(),
        RuntimeTable::Variants => next_variant_idx as usize,
        RuntimeTable::Interfaces => interfaces.len(),
        RuntimeTable::Types => types.len(),
        RuntimeTable::Funcs => functions.len(),
        RuntimeTable::Strings => strings.len(),
    });

    let mut well_known = StaticWellKnown::default();
    for wk in WellKnownClass::ALL {
        well_known.classes[wk.index()] = reach
            .lang
            .class(wk)
            .and_then(|tid| class_idx.get(&tid).copied())
            .unwrap_or(STATIC_WELL_KNOWN_NONE);
    }
    well_known.ordering_enum = reach
        .lang
        .well_known(WellKnownType::OrderingEnum)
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
        table_lens,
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
