//! Dynamic linking against source-less mounted [`BcuMeta`] (`PackageInterface`)
//! dependencies — zero dependency MIR bodies compiled or linked!
//!
//! Each mounted dependency package (both built-in stdlib packages and
//! previously loaded user/dynamic packages) is converted into a lightweight stub
//! [`BcuModule`] synthesized solely from its [`BcuMeta`], then linked with the
//! newly compiled root package's [`BcuModule`] through the standard
//! [`crate::link`] pipeline.

use baml_base::{LangPackage, Name};
use baml_bcu::{
    BcuMeta, BcuModule, BcuModuleTables, COMPILER_VERSION, ExportedClassBody, ExportedFunction,
    ExportedType, FuncId, FuncKey, LocalClassDecl, LocalClassField, LocalEnumDecl,
    LocalEnumVariant, LocalFunc, LocalGlobal, LocalInterfaceDecl, LocalInterfaceField,
    LocalInterfaceMethod, LocalTypeDecl, LocalTypeDef, RustClassMeta, SymbolTable, TypeDefId,
    WellKnownType, WireRef,
    mir::{
        FunctionOrigin, ImplKey, MirFunction, MirFunctionKind, RealizedTy, RuntimeInterfaceBound,
        RuntimeTy, TyTemplate, TyTemplateInterface,
    },
};
use baml_type::{
    BuiltinKind, CallLayout, ClassCrossing, Interface, ParamTy, Ty, TyTemplateFunctionParamTy,
    WireName, wire::DepSlot,
};
use rustc_hash::FxHashMap;

use crate::{
    LinkedMirProgram, MirLinkError, MirPackageInput, PackageEdge, PackageIdx, PackageKind,
};

/// One source-less mounted dependency package (stdlib or user/dynamic) handed
/// to [`link_dynamic`].
#[derive(Clone, Debug)]
pub struct MountedPackageInput<'a> {
    pub display_name: Name,
    pub kind: PackageKind,
    pub edges: Vec<PackageEdge>,
    pub meta: &'a BcuMeta,
}

/// Output of [`link_dynamic`]: a [`LinkedMirProgram`] where `root_package`
/// carries real MIR bodies and all other packages are interface-only stubs,
/// plus side maps for resolving external `implements`-block method calls.
#[derive(Clone, Debug)]
pub struct LinkedDynamicProgram {
    pub program: LinkedMirProgram,
    /// For each stub `FuncId` corresponding to an `ExportedImpl` method on a
    /// mounted package: `(owning_pkg_idx, impl_idx_in_meta, method_name)`.
    pub external_impl_methods: FxHashMap<FuncId, (PackageIdx, u32, String)>,
}

/// Links a single newly compiled package (`root_meta`, `root_bcu`) against
/// source-less mounted dependencies (`mounted`), synthesizing lightweight stub
/// [`BcuModule`]s directly from each dependency's [`BcuMeta`].
pub fn link_dynamic(
    mounted: &[MountedPackageInput<'_>],
    root_name: Name,
    root_edges: Vec<PackageEdge>,
    root_meta: &BcuMeta,
    root_bcu: &BcuModule,
) -> Result<LinkedDynamicProgram, MirLinkError> {
    let mut stub_modules: Vec<BcuModule> = Vec::with_capacity(mounted.len());
    let mut per_pkg_impl_methods: Vec<Vec<(u32, u32, String)>> = Vec::with_capacity(mounted.len());

    for pkg in mounted {
        let (stub, impl_methods) = stub_bcu_from_meta(pkg.meta, pkg.kind);
        stub_modules.push(stub);
        per_pkg_impl_methods.push(impl_methods);
    }

    let mut inputs: Vec<MirPackageInput<'_>> = Vec::with_capacity(mounted.len() + 1);
    for (pkg, stub) in mounted.iter().zip(&stub_modules) {
        inputs.push(MirPackageInput {
            display_name: pkg.display_name.clone(),
            kind: pkg.kind,
            edges: pkg.edges.clone(),
            symbol_suffix: None,
            // Not used: a stub never names a Rust symbol.
            rust_digest: stub.meta_digest,
            meta: pkg.meta,
            module: stub,
        });
    }
    let root_package = PackageIdx::of(inputs.len());
    inputs.push(MirPackageInput {
        display_name: root_name,
        kind: PackageKind::Ordinary,
        edges: root_edges,
        symbol_suffix: None,
        rust_digest: root_bcu.meta_digest,
        meta: root_meta,
        module: root_bcu,
    });

    let program = crate::link(&inputs, root_package)?;

    let mut external_impl_methods = FxHashMap::default();
    for (pkg_idx_usize, impl_methods) in per_pkg_impl_methods.into_iter().enumerate() {
        let pkg_idx = PackageIdx::of(pkg_idx_usize);
        let func_base = program.package(pkg_idx).func_range.start;
        for (local_func_idx, impl_idx, method_name) in impl_methods {
            let global_fid = FuncId::new(func_base + local_func_idx);
            external_impl_methods.insert(global_fid, (pkg_idx, impl_idx, method_name));
        }
    }

    Ok(LinkedDynamicProgram {
        program,
        external_impl_methods,
    })
}

/// Synthesizes a minimal, valid stub [`BcuModule`] from a [`BcuMeta`] so the
/// standard MIR linker can bind imports from a consumer package without ever
/// compiling or carrying the dependency's MIR bodies.
///
/// Returns `(stub_module, impl_methods)` where each `impl_methods` entry is
/// `(local_func_index, impl_index_in_meta, method_name)`.
pub fn stub_bcu_from_meta(
    meta: &BcuMeta,
    kind: PackageKind,
) -> (BcuModule, Vec<(u32, u32, String)>) {
    let mut type_defs = SymbolTable::new();
    let mut globals = SymbolTable::new();
    let mut funcs = SymbolTable::new();
    let mut local_type_index: FxHashMap<(Vec<Name>, Name), TypeDefId> = FxHashMap::default();
    let mut import_type_index: FxHashMap<WireName, TypeDefId> = FxHashMap::default();
    let mut impl_methods: Vec<(u32, u32, String)> = Vec::new();

    // 1. Pre-populate all local nominal type definitions in deterministic `meta.rows.types` order.
    let mut class_method_work: Vec<(TypeDefId, &[ExportedFunction<WireName>])> = Vec::new();
    let mut iface_default_work: Vec<(TypeDefId, &[ExportedFunction<WireName>])> = Vec::new();

    for (ns, items) in &meta.rows.types {
        for (name, exp_ty) in items {
            let decl = match exp_ty {
                ExportedType::Class {
                    body,
                    methods,
                    generic_params,
                    is_panic,
                    ..
                } => {
                    let (fields, rust_type, rust) = match body {
                        ExportedClassBody::Fields(fs) => {
                            let fields = fs
                                .iter()
                                .map(|(fname, _fty, attrs)| LocalClassField {
                                    name: fname.clone(),
                                    ty: RuntimeTy::Unknown,
                                    template: TyTemplate::Unknown,
                                    description: attrs.description.clone(),
                                    alias: attrs.alias.clone(),
                                    docstring: attrs.docstring.clone(),
                                    skip: false,
                                    stream_done: false,
                                    must_exist: false,
                                    json_rename: None,
                                    json_flatten: false,
                                    json_fallback: false,
                                    json_omit_null: false,
                                    redact: false,
                                    tags: Vec::new(),
                                })
                                .collect();
                            (fields, None, None)
                        }
                        ExportedClassBody::RustType(payload) => (
                            Vec::new(),
                            Some(*payload),
                            Some(RustClassMeta { crate_name: None }),
                        ),
                    };
                    let tid = type_defs.push_local(LocalTypeDef {
                        namespace: ns.clone(),
                        name: name.clone(),
                        decl: LocalTypeDecl::Class(LocalClassDecl {
                            fields,
                            description: None,
                            alias: None,
                            docstring: None,
                            stream_done: false,
                            redact: false,
                            is_panic: *is_panic,
                            declared_crossing: ClassCrossing::Fields,
                            media: None,
                            rust_type__vm_only: rust_type,
                            rust,
                            generic_param_count: u32::try_from(generic_params.len())
                                .expect("generic param count fits u32"),
                            methods: Vec::new(),
                            cleanup: None,
                            tags: Vec::new(),
                        }),
                    });
                    local_type_index.insert((ns.clone(), name.clone()), tid);
                    class_method_work.push((tid, methods.as_slice()));
                    continue;
                }
                ExportedType::Enum { variants, .. } => LocalTypeDecl::Enum(LocalEnumDecl {
                    variants: variants
                        .iter()
                        .map(|v| LocalEnumVariant {
                            name: v.clone(),
                            description: None,
                            alias: None,
                            docstring: None,
                            skip: false,
                            json_rename: None,
                            tags: Vec::new(),
                        })
                        .collect(),
                    description: None,
                    alias: None,
                    docstring: None,
                    tags: Vec::new(),
                }),
                ExportedType::Interface {
                    generic_params,
                    associated_types,
                    fields,
                    required_methods,
                    default_methods,
                    in_class_only,
                    ..
                } => {
                    let mut all_methods: Vec<LocalInterfaceMethod> =
                        Vec::with_capacity(required_methods.len() + default_methods.len());
                    for m in required_methods {
                        all_methods.push(stub_interface_method(m));
                    }
                    for m in default_methods {
                        all_methods.push(stub_interface_method(m));
                    }
                    let tid = type_defs.push_local(LocalTypeDef {
                        namespace: ns.clone(),
                        name: name.clone(),
                        decl: LocalTypeDecl::Interface(LocalInterfaceDecl {
                            args: generic_params
                                .iter()
                                .map(|p| (p.name().clone(), Vec::new()))
                                .collect(),
                            requires: Vec::new(),
                            assoc: associated_types
                                .iter()
                                .map(|a| (a.name.clone(), None))
                                .collect(),
                            fields: fields
                                .iter()
                                .map(|(fname, _, _)| LocalInterfaceField {
                                    name: fname.clone(),
                                    ty: RuntimeTy::Unknown,
                                    docstring: None,
                                })
                                .collect(),
                            methods: all_methods,
                            structural_default: None,
                            in_class_only: *in_class_only,
                        }),
                    });
                    local_type_index.insert((ns.clone(), name.clone()), tid);
                    iface_default_work.push((tid, default_methods.as_slice()));
                    continue;
                }
                ExportedType::TypeAlias { .. } => LocalTypeDecl::RecursiveTypeAlias {
                    definition: RealizedTy::Unknown,
                },
            };
            let tid = type_defs.push_local(LocalTypeDef {
                namespace: ns.clone(),
                name: name.clone(),
                decl,
            });
            local_type_index.insert((ns.clone(), name.clone()), tid);
        }
    }

    // 2. Globals (`meta.rows.values`).
    for (ns, items) in &meta.rows.values {
        for (name, _val) in items {
            globals.push_local(LocalGlobal {
                namespace: ns.clone(),
                name: name.clone(),
                ty: RuntimeTy::Unknown,
                span: None,
            });
        }
    }

    // 3. Free functions (`meta.rows.functions`).
    for (ns, items) in &meta.rows.functions {
        for (name, func) in items {
            let key = FuncKey::Free(WireName::qualified(DepSlot::SELF, ns.clone(), name.clone()));
            funcs.push_local(stub_local_func(key, func));
        }
    }

    // 4. Class inherent methods (and attach FuncIds onto each stub `LocalClassDecl::methods`).
    for (class_tid, methods) in class_method_work {
        let mut method_ids = Vec::with_capacity(methods.len());
        for m in methods {
            let fid = funcs.push_local(stub_local_func(
                FuncKey::Method {
                    class: class_tid,
                    name: m.name.clone(),
                },
                m,
            ));
            method_ids.push((m.name.clone(), fid));
        }
        if let Some(LocalTypeDef {
            decl: LocalTypeDecl::Class(cls),
            ..
        }) = type_defs.locals_mut().get_mut(class_tid.as_usize())
        {
            cls.methods = method_ids;
        }
    }

    // 5. Interface default methods.
    for (iface_tid, defaults) in iface_default_work {
        let mut default_ids: Vec<(Name, FuncId)> = Vec::with_capacity(defaults.len());
        for m in defaults {
            let fid = funcs.push_local(stub_local_func(
                FuncKey::InterfaceDefault {
                    interface: iface_tid,
                    name: m.name.clone(),
                },
                m,
            ));
            default_ids.push((m.name.clone(), fid));
        }
        if let Some(LocalTypeDef {
            decl: LocalTypeDecl::Interface(iface),
            ..
        }) = type_defs.locals_mut().get_mut(iface_tid.as_usize())
        {
            for (mname, fid) in default_ids {
                if let Some(entry) = iface.methods.iter_mut().find(|m| m.name == mname) {
                    entry.default = Some(fid);
                }
            }
        }
    }

    // 6. Exported `implements`-block methods (so consumers calling e.g. `dep.Maker.make(5)`
    //    bind cleanly to the stub `FuncKey::ImplMethod`).
    let mut intern_wire_type = |wn: &WireName| -> TypeDefId {
        if wn.slot() == DepSlot::SELF
            && let Some(&tid) = local_type_index.get(&(wn.namespace().clone(), wn.name().clone()))
        {
            return tid;
        }
        if let Some(&tid) = import_type_index.get(wn) {
            return tid;
        }
        let tid = type_defs.push_import(WireRef::new(wn.clone()));
        import_type_index.insert(wn.clone(), tid);
        tid
    };

    let mut per_iface_rule_count: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    for exp_impl in &meta.rows.impls {
        let iface_tid = intern_wire_type(&exp_impl.interface.name);
        let rule_idx_slot = per_iface_rule_count.entry(iface_tid).or_insert(0);
        let rule_index_for_iface = *rule_idx_slot;
        *rule_idx_slot += 1;
        let for_ty_pattern = wire_ty_to_template(
            &exp_impl.for_ty_pattern,
            &exp_impl.generic_params,
            &mut intern_wire_type,
        );
        let interface_args: Vec<TyTemplate> = exp_impl
            .interface
            .generics
            .iter()
            .map(|t| wire_ty_to_template(t, &exp_impl.generic_params, &mut intern_wire_type))
            .collect();
        let generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>> = exp_impl
            .param_bounds
            .iter()
            .map(|bounds| {
                bounds
                    .iter()
                    .map(|b| {
                        wire_iface_to_bound(b, &exp_impl.generic_params, &mut intern_wire_type)
                    })
                    .collect()
            })
            .collect();
        let impl_key = ImplKey {
            interface: iface_tid,
            for_ty_pattern,
            interface_args,
            generic_param_bounds,
        };
        for m in &exp_impl.methods {
            let local_idx = u32::try_from(funcs.local_len()).expect("func count fits u32");
            funcs.push_local(stub_local_func(
                FuncKey::ImplMethod {
                    slot: DepSlot::SELF,
                    impl_key: Box::new(impl_key.clone()),
                    name: m.name.clone(),
                },
                m,
            ));
            impl_methods.push((local_idx, rule_index_for_iface, m.name.as_str().to_owned()));
        }
    }

    // 7. Well-known types for `LangPackage::Baml`.
    let well_known_types = if kind == PackageKind::Language(LangPackage::Baml) {
        collect_stub_well_known_types(&local_type_index)
    } else {
        Vec::new()
    };

    let module = BcuModuleTables {
        meta_digest: meta.payload_digest(),
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: None,
        dependencies: meta.dependencies.clone(),
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs,
        globals,
        funcs,
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types,
    }
    .finish()
    .expect("stub BcuModuleTables is in deterministic form");

    (module, impl_methods)
}

fn stub_interface_method(m: &ExportedFunction<WireName>) -> LocalInterfaceMethod {
    LocalInterfaceMethod {
        name: m.name.clone(),
        args: vec![RuntimeTy::Unknown; m.params.len()],
        kwargs: Vec::new(),
        returns: RuntimeTy::Unknown,
        errors: RuntimeTy::Unknown,
        default: None,
    }
}

fn stub_local_func(key: FuncKey, func: &ExportedFunction<WireName>) -> LocalFunc {
    let arity = func.params.len();
    let layout = CallLayout(
        func.params
            .iter()
            .map(|p| {
                if matches!(p.mode, baml_type::FunctionParamMode::Optional) {
                    p.name.clone()
                } else {
                    None
                }
            })
            .collect(),
    );
    LocalFunc {
        key,
        file: None,
        body: MirFunction {
            arity,
            span: None,
            kind: MirFunctionKind::Builtin {
                kind: func.builtin_kind.unwrap_or(BuiltinKind::Vm),
                native_key__vm_only: None,
                rust: None,
            },
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout,
            signature: None,
            origin: FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        },
    }
}

fn wire_iface_to_bound(
    iface: &Interface<WireName>,
    generic_params: &[ParamTy],
    intern: &mut impl FnMut(&WireName) -> TypeDefId,
) -> RuntimeInterfaceBound {
    RuntimeInterfaceBound {
        interface: intern(&iface.name),
        args: iface
            .generics
            .iter()
            .map(|t| wire_ty_to_template(t, generic_params, intern))
            .collect(),
        assoc: iface
            .associated_types
            .iter()
            .map(|(n, t)| (n.clone(), wire_ty_to_template(t, generic_params, intern)))
            .collect(),
    }
}

fn wire_ty_to_template(
    ty: &Ty<WireName>,
    generic_params: &[ParamTy],
    intern: &mut impl FnMut(&WireName) -> TypeDefId,
) -> TyTemplate {
    match ty {
        Ty::Null => TyTemplate::Null,
        Ty::Bool => TyTemplate::Bool,
        Ty::Int => TyTemplate::Int,
        Ty::Float => TyTemplate::Float,
        Ty::String => TyTemplate::String,
        Ty::Uint8Array => TyTemplate::Uint8Array,
        Ty::Bigint => TyTemplate::Bigint,
        Ty::Class(wn, args) => {
            let tid = intern(wn);
            let args: Box<[TyTemplate]> = args
                .iter()
                .map(|a| wire_ty_to_template(a, generic_params, intern))
                .collect::<Vec<_>>()
                .into_boxed_slice();
            TyTemplate::Class(tid, args)
        }
        Ty::Enum(wn) => TyTemplate::Enum(intern(wn)),
        Ty::EnumVariant(wn, v) => TyTemplate::EnumVariant(intern(wn), v.clone()),
        Ty::Interface(wn, generics, associated_types) => {
            let tid = intern(wn);
            let args = generics
                .iter()
                .map(|a| wire_ty_to_template(a, generic_params, intern))
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let assoc = associated_types
                .iter()
                .map(|(n, t)| (n.clone(), wire_ty_to_template(t, generic_params, intern)))
                .collect::<Vec<_>>()
                .into_boxed_slice();
            TyTemplate::Interface(tid, args, assoc)
        }
        Ty::TypeAlias(wn) => TyTemplate::TypeAlias(intern(wn)),
        Ty::List(e) => TyTemplate::List(Box::new(wire_ty_to_template(e, generic_params, intern))),
        Ty::Map { key, value } => TyTemplate::Map {
            key: Box::new(wire_ty_to_template(key, generic_params, intern)),
            value: Box::new(wire_ty_to_template(value, generic_params, intern)),
        },
        Ty::Tuple(elems) => TyTemplate::Tuple(
            elems
                .iter()
                .map(|e| wire_ty_to_template(e, generic_params, intern))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
        Ty::Union(members) => TyTemplate::Union(
            members
                .iter()
                .map(|m| wire_ty_to_template(m, generic_params, intern))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
        Ty::Literal(lit, fresh) => TyTemplate::Literal(lit.clone(), *fresh),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => TyTemplate::Function {
            params: params
                .iter()
                .map(|p| TyTemplateFunctionParamTy {
                    name: p.name.clone(),
                    ty: wire_ty_to_template(&p.ty, generic_params, intern),
                    mode: p.mode,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            ret: Box::new(wire_ty_to_template(ret, generic_params, intern)),
            throws: Box::new(wire_ty_to_template(throws, generic_params, intern)),
        },
        Ty::Future(ok, throws) => TyTemplate::Future(
            Box::new(wire_ty_to_template(ok, generic_params, intern)),
            Box::new(wire_ty_to_template(throws, generic_params, intern)),
        ),
        Ty::Resource => TyTemplate::Resource,
        Ty::PromptAst => TyTemplate::PromptAst,
        Ty::Type => TyTemplate::Type,
        Ty::Never => TyTemplate::Never,
        Ty::TypeVar(p) => {
            let slot = generic_params
                .iter()
                .position(|gp| gp.name() == p.name())
                .unwrap_or(0);
            TyTemplate::TypeArgRef(u32::try_from(slot).expect("type param index fits u32"))
        }
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => TyTemplate::AssociatedTypeProjection {
            base: Box::new(wire_ty_to_template(base, generic_params, intern)),
            interface: Box::new(TyTemplateInterface {
                name: intern(&interface.name),
                generics: interface
                    .generics
                    .iter()
                    .map(|g| wire_ty_to_template(g, generic_params, intern))
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
                associated_types: interface
                    .associated_types
                    .iter()
                    .map(|(n, t)| (n.clone(), wire_ty_to_template(t, generic_params, intern)))
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
            }),
            member: member.clone(),
        },
        _ => TyTemplate::Unknown,
    }
}

fn collect_stub_well_known_types(
    local_type_index: &FxHashMap<(Vec<Name>, Name), TypeDefId>,
) -> Vec<(WellKnownType, TypeDefId)> {
    const MAP: &[(&[&str], &str, WellKnownType)] = &[
        (&["panics"], "DivisionByZero", WellKnownType::DivisionByZero),
        (
            &["panics"],
            "IndexOutOfBounds",
            WellKnownType::IndexOutOfBounds,
        ),
        (
            &["panics"],
            "InvalidFieldAccess",
            WellKnownType::InvalidFieldAccess,
        ),
        (&["panics"], "MapKeyNotFound", WellKnownType::MapKeyNotFound),
        (&["panics"], "StackOverflow", WellKnownType::StackOverflow),
        (
            &["panics"],
            "AssertionFailed",
            WellKnownType::AssertionFailed,
        ),
        (&["panics"], "Unreachable", WellKnownType::Unreachable),
        (&["panics"], "Cancelled", WellKnownType::Cancelled),
        (&["panics"], "UserPanic", WellKnownType::UserPanic),
        (&["panics"], "Exit", WellKnownType::Exit),
        (&["panics"], "AllocFailure", WellKnownType::AllocFailure),
        (
            &["panics"],
            "HostUnavailable",
            WellKnownType::HostUnavailable,
        ),
        (
            &["panics"],
            "NegativeBitShift",
            WellKnownType::NegativeBitShift,
        ),
        (&["panics"], "SdkPanic", WellKnownType::SdkPanic),
        (
            &["panics"],
            "HostContractViolation",
            WellKnownType::HostContractViolation,
        ),
        (&["panics"], "Todo", WellKnownType::Todo),
        (
            &["errors"],
            "InvalidArgument",
            WellKnownType::InvalidArgument,
        ),
        (&["errors"], "Context", WellKnownType::ErrorContext),
        (&["errors"], "StackTrace", WellKnownType::StackTrace),
        (&["errors"], "StackFrame", WellKnownType::StackFrame),
        (&["json"], "ParseError", WellKnownType::JsonParseError),
        (&["json"], "DecodeError", WellKnownType::JsonDecodeError),
        (
            &["json"],
            "SerializationError",
            WellKnownType::JsonSerializationError,
        ),
        (&["hash"], "DefaultHasher", WellKnownType::DefaultHasher),
        (&["sys"], "OsThread", WellKnownType::OsThread),
        (&["ops"], "Ordering", WellKnownType::OrderingEnum),
    ];

    let mut out = Vec::new();
    for &(ns, name, wk) in MAP {
        let ns_vec: Vec<Name> = ns.iter().map(|s| Name::new(*s)).collect();
        if let Some(&tid) = local_type_index.get(&(ns_vec, Name::new(name))) {
            out.push((wk, tid));
        }
    }
    out
}
