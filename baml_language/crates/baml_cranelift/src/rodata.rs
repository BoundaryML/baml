//! Static metadata serialization (`StaticProgramMetadata` -> Borsh `.rodata`),
//! writable `.bss` runtime pointer tables (`StaticRuntimeTables`), inline
//! `SmallStringObject` literals, export tables with startup type-pointer
//! patches, `baml pack` dispatch tables, unwind tables, and GC stack maps.

use std::mem::{offset_of, size_of};

use baml_bcu::{
    FuncId, FuncKey, LocalTypeDecl, TypeDefId, WellKnownType, mangle_class_symbol,
    mangle_enum_symbol, mangle_package_id,
    mir::{RuntimeTy, TyTemplate},
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use baml_type::typetag;
use bex2_abi::{
    EXPORT_TABLE_VERSION, ExportTable, ExportTypePatch, ExportedFunc, ExportedGlobal,
    ExportedParam, ExportedType, OBJECT_HEADER_LAYOUT_OFFSET, PACK_MODE_LIBRARY, PACK_MODE_SINGLE,
    PACK_MODE_SUBCOMMANDS, PANIC_BIT, PackDispatch, PackTarget, STATIC_WELL_KNOWN_NONE,
    StaticClassDesc, StaticEnumDesc, StaticEnumVariantDesc, StaticFieldDesc, StaticFnParamTypeDesc,
    StaticFuncDesc, StaticGlobalDesc, StaticImplRuleDesc, StaticInterfaceBoundDesc,
    StaticInterfaceDesc, StaticLangPackage, StaticPackageDesc, StaticPackageKind, StaticParamDesc,
    StaticProgramMetadata, StaticRuntimeTables, StaticTypeAliasDesc, StaticTypeDesc,
    StaticWellKnown, UnwindTable, WellKnownClass, truncate_class_tag,
};
use bex2_heap_types::{ObjectLayout, SmallStringObject, TypeTag};
use cranelift_module::{DataDescription, DataId, FuncId as CraneliftFuncId, Linkage, Module};
use rustc_hash::FxHashMap;

use crate::{
    CompileError, CompileRoots, PackMode,
    reach::{
        CompiledFuncId, HASHER_FNS, HookKind, ReachableSet, TypeKey, format_func_display_name,
        interface_req_ty_to_type_key, runtime_ty_to_type_key, template_to_type_key,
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

/// A writable `.bss` pointer table populated at startup by
/// `baml_rt_init_static_metadata` and described by [`StaticRuntimeTables`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeTable {
    Classes,
    Enums,
    Variants,
    Interfaces,
    Types,
    Funcs,
    Strings,
}

impl RuntimeTable {
    /// Declaration, definition and `StaticRuntimeTables` write order.
    pub(crate) const ALL: [Self; 7] = [
        Self::Classes,
        Self::Enums,
        Self::Variants,
        Self::Interfaces,
        Self::Types,
        Self::Funcs,
        Self::Strings,
    ];

    pub(crate) const fn name(self) -> &'static str {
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
    const fn fields(self) -> (usize, usize) {
        type T = StaticRuntimeTables;
        match self {
            Self::Classes => (at!(T, classes_ptr), at!(T, class_count)),
            Self::Enums => (at!(T, enums_ptr), at!(T, enum_count)),
            Self::Variants => (at!(T, variants_ptr), at!(T, variant_count)),
            Self::Interfaces => (at!(T, interfaces_ptr), at!(T, interface_count)),
            Self::Types => (at!(T, types_ptr), at!(T, type_count)),
            Self::Funcs => (at!(T, funcs_ptr), at!(T, func_count)),
            Self::Strings => (at!(T, strings_ptr), at!(T, string_count)),
        }
    }
}

/// Pre-built Borsh-serialized [`StaticProgramMetadata`] and deterministic table
/// index maps shared between symbol declaration, MIR lowering, `baml_program_init`,
/// and `.rodata`/`.bss` emission.
#[derive(Debug, Clone)]
pub(crate) struct StaticMetadataPlan {
    pub meta_bytes: Vec<u8>,
    pub fn_ptrs: Vec<CraneliftFuncId>,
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

impl StaticMetadataPlan {
    pub(crate) fn table_len(&self, t: RuntimeTable) -> usize {
        self.table_lens[t as usize]
    }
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
    (!namespace.is_empty()).then(|| {
        let segments: Vec<&str> = namespace.iter().map(baml_base::Name::as_str).collect();
        segments.join(".")
    })
}

/// Appends `item` to a static metadata table, returning its `u32` index.
fn push_indexed<T>(items: &mut Vec<T>, item: T) -> u32 {
    let idx = u32::try_from(items.len()).expect("static table index fits u32");
    items.push(item);
    idx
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
fn type_idx(reach: &ReachableSet, key: &TypeKey) -> u32 {
    u32::try_from(reach.static_types.index(key)).expect("type index fits u32")
}

fn type_idx_or(reach: &ReachableSet, key: &TypeKey, unknown: u32) -> u32 {
    reach
        .static_types
        .get(key)
        .map_or(unknown, |i| u32::try_from(i).expect("type index fits u32"))
}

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
                        let fty_key = template_to_type_key(&field.template);
                        let ty_idx = type_idx(reach, &fty_key);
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
                // Adds a method backed by the entry point `fn_ptr`, returning its position.
                let mut push_method = |method_name: &str, fn_ptr: CraneliftFuncId| -> u32 {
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
                let hash_fields = class_hook_funcs
                    .get(&tid)
                    .and_then(|h| h[HookKind::Hash as usize])
                    .and_then(|(cfid, _)| {
                        let hook = reach.funcs[cfid.as_usize()].key.resolve(program);
                        baml_mir_linker::hash_hook_fields(hook, |i| {
                            cls.fields
                                .get(i)
                                .is_some_and(|f| matches!(f.ty, RuntimeTy::Int | RuntimeTy::String))
                        })
                    });
                if let Some(h) = class_hook_funcs.get(&tid) {
                    for (kind, hook) in HookKind::ALL.into_iter().zip(h) {
                        if let Some((_, adapter_cl_id)) = *hook {
                            let method_pos = push_method(kind.method(), adapter_cl_id);
                            if kind == HookKind::Cleanup {
                                cleanup = Some(method_pos);
                            }
                        }
                    }
                }
                if Some(tid) == reach.lang.well_known(WellKnownType::DefaultHasher) {
                    for (method_name, fid_opt) in
                        HASHER_FNS.into_iter().zip(reach.lang.hasher_fns())
                    {
                        if let Some(fid) = fid_opt
                            && let Some(spec) = bep092_rust_funcs.get(&fid)
                        {
                            push_method(method_name, spec.rt_func_id);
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
                    hash_fields,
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

    let unknown_ty_idx = type_idx(reach, &TypeKey::Unknown);
    let lookup_template_ty = |tmpl: &TyTemplate| -> u32 {
        type_idx_or(reach, &template_to_type_key(tmpl), unknown_ty_idx)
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
        let def_ty_idx = lookup_template_ty(definition.as_ty_template());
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
                params,
                ret_ty_idx,
                throws_ty_idx,
            },
        );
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
            .map(|m| iface.method_default(m).and_then(&mut intern_static_func))
            .collect();

        let rule_indices = reach.interface_rules.get(&tid).into_iter().flatten();
        let mut impl_rules: Vec<StaticImplRuleDesc> = Vec::new();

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
        if !spec.is_closure() {
            continue;
        }
        let Some(&tramp_cl_id) = trampolines.get(&spec.id) else {
            continue;
        };
        let entry_fn_ptr_idx = intern_fn_ptr(tramp_cl_id);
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
                params,
                ret_ty_idx,
                throws_ty_idx,
            },
        );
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

    let (exported_funcs, export_patches) =
        emit_export_table(module, &mut raw_bytes, program, roots, reach, symbols)?;
    emit_static_runtime_tables(module, symbols, &export_patches)?;

    emit_pack_dispatch(
        module,
        &mut raw_bytes,
        program,
        pack,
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
    let bytes = symbols.static_meta_plan.meta_bytes.as_slice().into();
    define_bytes(module, symbols.static_meta_data, bytes)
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
    for t in RuntimeTable::ALL {
        if let Some(did) = symbols.table(t) {
            define_zeroed(module, did, symbols.static_meta_plan.table_len(t) * 8)?;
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
    let plan = &symbols.static_meta_plan;
    let mut w = StructWriter::array::<T>(1);

    for t in RuntimeTable::ALL {
        if let Some(did) = symbols.table(t) {
            let (ptr_at, count_at) = t.fields();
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

    table.define(module, symbols.export_table_data, 8)?;
    Ok((exported_funcs, patches))
}

/// Emits `baml_pack_dispatch` (`PackDispatch` + `PackTarget[]`).
fn emit_pack_dispatch<M: Module>(
    module: &mut M,
    raw_bytes: &mut RawBytesPool,
    program: &LinkedMirProgram,
    pack: Option<&PackMode>,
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

/// Emits `baml_unwind_table`, an empty `UnwindTable`.
fn emit_unwind_table<M: Module>(module: &mut M, symbols: &CompiledSymbols) -> EmitResult<()> {
    StructWriter::array::<UnwindTable>(1).define(module, symbols.unwind_table_data, 8)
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
    w.define(module, symbols.stack_maps_data, 8)
}
