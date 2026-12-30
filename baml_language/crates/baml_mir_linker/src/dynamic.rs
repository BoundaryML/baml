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

/// How a mounted package of a [`LinkedDynamicProgram`] is reached from the newly
/// compiled package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynamicPackageOrigin {
    /// Built-in language package (`baml`, `reflect`, etc.).
    Language(LangPackage),
    /// Direct mount edge on the newly compiled package.
    Direct { edge: String },
    /// Transitive dependency reached by walking `edge` out of `parent`, which comes
    /// before it.
    Transitive { parent: PackageIdx, edge: String },
}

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
    let slot_maps: Vec<Vec<Option<usize>>> = mounted
        .iter()
        .enumerate()
        .map(|(i, pkg)| resolve_mounted_dep_slots(i, pkg.meta, mounted))
        .collect();
    let mut stub_modules: Vec<BcuModule> = Vec::with_capacity(mounted.len());
    let mut per_pkg_impl_methods: Vec<Vec<(u32, u32, String)>> = Vec::with_capacity(mounted.len());

    for (i, pkg) in mounted.iter().enumerate() {
        let (stub, impl_methods) = stub_bcu_from_meta_in(
            Some(MountedGraph {
                pkg_idx: i,
                mounted,
                slot_maps: &slot_maps,
            }),
            pkg.meta,
            pkg.kind,
        );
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

    let mut program = crate::link(&inputs, root_package)?;
    program.has_stub_packages = true;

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
    stub_bcu_from_meta_in(None, meta, kind)
}

fn stub_bcu_from_meta_in(
    ctx: Option<MountedGraph<'_>>,
    meta: &BcuMeta,
    kind: PackageKind,
) -> (BcuModule, Vec<(u32, u32, String)>) {
    type IfaceDefaultWork<'a> = (
        TypeDefId,
        &'a [ExportedFunction<WireName>],
        Option<&'a [ExportedFunction<WireName>]>,
    );
    let mut type_defs = SymbolTable::new();
    let mut globals = SymbolTable::new();
    let mut funcs = SymbolTable::new();
    let mut local_type_index: FxHashMap<(Vec<Name>, Name), TypeDefId> = FxHashMap::default();
    let mut import_type_index: FxHashMap<WireName, TypeDefId> = FxHashMap::default();
    let mut impl_methods: Vec<(u32, u32, String)> = Vec::new();

    // 1. Pre-populate all local nominal type definitions in deterministic `meta.rows.types` order.
    let mut class_method_work: Vec<(TypeDefId, &[ExportedFunction<WireName>])> = Vec::new();
    let mut iface_default_work: Vec<IfaceDefaultWork<'_>> = Vec::new();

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
                    default_impl,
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
                            tuple_compare_default: None,
                            default_impl: None,
                            in_class_only: *in_class_only,
                        }),
                    });
                    local_type_index.insert((ns.clone(), name.clone()), tid);
                    iface_default_work.push((
                        tid,
                        default_methods.as_slice(),
                        default_impl.as_ref().map(|imp| imp.methods.as_slice()),
                    ));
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
    // Call-site-sensitive `inline` functions (`uses_call_site == true`) have
    // no standalone `.bcu` slot in their defining package (BEP-105), so omit
    // them from the stub table too.
    let mut existing_free_keys: rustc_hash::FxHashSet<(Vec<Name>, Name)> =
        rustc_hash::FxHashSet::default();
    for (ns, items) in &meta.rows.functions {
        for (name, func) in items {
            if func.inline.as_ref().is_some_and(|i| i.uses_call_site) {
                continue;
            }
            existing_free_keys.insert((ns.clone(), name.clone()));
            let key = FuncKey::Free(WireName::qualified(DepSlot::SELF, ns.clone(), name.clone()));
            funcs.push_local(stub_local_func(key, func));
        }
    }
    // Also stub any package-private free helper referenced by `meta.inline_mir`
    // that isn't already in `meta.rows.functions` so a dynamically compiled
    // scion that expands an inline function can resolve the private helper with
    // its exact call arity.
    let inline_call_arities = infer_inline_helper_arities(&meta.inline_mir);
    for (idx, key) in meta.inline_mir.funcs.iter().enumerate() {
        let arity = inline_call_arities.get(&idx).copied().unwrap_or(0);
        if let FuncKey::Free(wire) = key
            && wire.slot() == DepSlot::SELF
            && existing_free_keys.insert((wire.namespace().clone(), wire.name().clone()))
        {
            funcs.push_local(stub_local_func_private(key.clone(), arity));
        }
    }

    // 4. Class inherent methods (and attach FuncIds onto each stub `LocalClassDecl::methods`).
    let mut existing_class_methods: FxHashMap<TypeDefId, rustc_hash::FxHashSet<Name>> =
        FxHashMap::default();
    for (class_tid, methods) in class_method_work {
        let mut method_ids = Vec::with_capacity(methods.len());
        let seen = existing_class_methods.entry(class_tid).or_default();
        for m in methods {
            if m.inline.as_ref().is_some_and(|i| i.uses_call_site) {
                continue;
            }
            seen.insert(m.name.clone());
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
    // Also stub any package-private class methods referenced by `meta.inline_mir`.
    for (idx, key) in meta.inline_mir.funcs.iter().enumerate() {
        if let FuncKey::Method { class, name } = key
            && let Some(td_ref) = meta.inline_mir.type_defs.get(class.as_usize())
            && td_ref.wire_name().slot() == DepSlot::SELF
            && let Some(&stub_class_tid) = local_type_index.get(&(
                td_ref.wire_name().namespace().clone(),
                td_ref.wire_name().name().clone(),
            ))
            && existing_class_methods
                .entry(stub_class_tid)
                .or_default()
                .insert(name.clone())
        {
            let arity = inline_call_arities.get(&idx).copied().unwrap_or(0);
            let fid = funcs.push_local(stub_local_func_private(
                FuncKey::Method {
                    class: stub_class_tid,
                    name: name.clone(),
                },
                arity,
            ));
            if let Some(LocalTypeDef {
                decl: LocalTypeDecl::Class(cls),
                ..
            }) = type_defs.locals_mut().get_mut(stub_class_tid.as_usize())
            {
                cls.methods.push((name.clone(), fid));
            }
        }
    }

    // 5. Interface default methods + `default implements` methods (BEP-104).
    for (iface_tid, defaults, default_impl_methods) in iface_default_work {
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
        let default_impl_ids: Option<Vec<(Name, FuncId)>> = default_impl_methods.map(|methods| {
            methods
                .iter()
                .map(|m| {
                    let fid = funcs.push_local(stub_local_func(
                        FuncKey::DefaultImplMethod {
                            interface: iface_tid,
                            name: m.name.clone(),
                        },
                        m,
                    ));
                    (m.name.clone(), fid)
                })
                .collect()
        });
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
            iface.default_impl = default_impl_ids;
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
    let alias_ctx = AliasContext {
        root_meta: meta,
        mounted: ctx,
    };
    for exp_impl in &meta.rows.impls {
        let iface_tid = intern_wire_type(&exp_impl.interface.name);
        let rule_idx_slot = per_iface_rule_count.entry(iface_tid).or_insert(0);
        let rule_index_for_iface = *rule_idx_slot;
        *rule_idx_slot += 1;
        let for_ty_pattern = wire_ty_to_template(
            &exp_impl.for_ty_pattern,
            &exp_impl.generic_params,
            &alias_ctx,
            None,
            None,
            0,
            &mut intern_wire_type,
        );
        let interface_args: Vec<TyTemplate> = exp_impl
            .interface
            .generics
            .iter()
            .map(|t| {
                wire_ty_to_template(
                    t,
                    &exp_impl.generic_params,
                    &alias_ctx,
                    None,
                    None,
                    0,
                    &mut intern_wire_type,
                )
            })
            .collect();
        let generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>> = exp_impl
            .param_bounds
            .iter()
            .map(|bounds| {
                bounds
                    .iter()
                    .map(|b| {
                        wire_iface_to_bound(
                            b,
                            &exp_impl.generic_params,
                            &alias_ctx,
                            &mut intern_wire_type,
                        )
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

fn infer_inline_helper_arities(section: &baml_bcu::InlineMirSection) -> FxHashMap<usize, usize> {
    fn scan_func(func: &MirFunction, out: &mut FxHashMap<usize, usize>) {
        if let MirFunctionKind::Bytecode(body) = &func.kind {
            for block in &body.blocks {
                if let Some(baml_bcu::mir::Terminator::Call {
                    callee: baml_bcu::mir::Operand::Constant(baml_bcu::mir::Constant::Function(fid)),
                    args,
                    ntypeargs,
                    has_trace,
                    ..
                }) = &block.terminator
                {
                    let val_arity = args
                        .len()
                        .saturating_sub(*ntypeargs)
                        .saturating_sub(usize::from(*has_trace));
                    out.entry(fid.as_usize()).or_insert(val_arity);
                }
            }
        }
        for lam in &func.lambdas {
            scan_func(lam, out);
        }
    }
    let mut out = FxHashMap::default();
    for body in &section.bodies {
        scan_func(body, &mut out);
    }
    out
}

fn stub_local_func_private(key: FuncKey, arity: usize) -> LocalFunc {
    LocalFunc {
        key,
        file: None,
        body: MirFunction {
            arity,
            span: None,
            kind: MirFunctionKind::Builtin {
                kind: BuiltinKind::Vm,
                native_key__vm_only: None,
                rust: None,
            },
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::default(),
            signature: None,
            origin: FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        },
        tags: Vec::new(),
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
        tags: Vec::new(),
    }
}

#[derive(Clone, Copy)]
struct MountedGraph<'a> {
    pkg_idx: usize,
    mounted: &'a [MountedPackageInput<'a>],
    slot_maps: &'a [Vec<Option<usize>>],
}

struct AliasContext<'a> {
    root_meta: &'a BcuMeta,
    mounted: Option<MountedGraph<'a>>,
}

fn resolve_mounted_dep_slots(
    pkg_idx: usize,
    meta: &BcuMeta,
    mounted: &[MountedPackageInput<'_>],
) -> Vec<Option<usize>> {
    let mut slots: Vec<Option<usize>> = vec![None; meta.dependencies.len() + 1];
    slots[0] = Some(pkg_idx);
    // BFS over `meta.dependencies` edges starting from slot 0 (SELF).
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(DepSlot::SELF);
    while let Some(slot) = queue.pop_front() {
        let Some(cur_pkg) = slots[slot.0 as usize] else {
            continue;
        };
        for edge in meta.dependencies.edges_of(slot) {
            let target_slot = edge.to.0 as usize;
            if target_slot >= slots.len() || slots[target_slot].is_some() {
                continue;
            }
            if let Some(pkg_edge) = mounted[cur_pkg]
                .edges
                .iter()
                .find(|e| e.name.as_str() == edge.name.as_str())
            {
                let target_idx = pkg_edge.target.raw() as usize;
                if target_idx < mounted.len() {
                    slots[target_slot] = Some(target_idx);
                    queue.push_back(edge.to);
                }
            }
        }
    }
    slots
}

impl<'a> AliasContext<'a> {
    fn resolve_pkg(&self, cur_pkg: Option<usize>, slot: DepSlot) -> Option<usize> {
        let graph = self.mounted?;
        let cur = cur_pkg.unwrap_or(graph.pkg_idx);
        graph
            .slot_maps
            .get(cur)
            .and_then(|m| m.get(slot.0 as usize))
            .copied()
            .flatten()
    }

    fn meta_of(&self, pkg: Option<usize>) -> Option<&'a BcuMeta> {
        match (pkg, self.mounted) {
            (Some(idx), Some(graph)) => graph.mounted.get(idx).map(|m| m.meta),
            (None, _) => Some(self.root_meta),
            _ => None,
        }
    }

    fn remap_to_root(&self, cur_pkg: Option<usize>, wn: &WireName) -> Option<WireName> {
        let Some(graph) = self.mounted else {
            return Some(wn.clone());
        };
        let cur = cur_pkg.unwrap_or(graph.pkg_idx);
        if cur == graph.pkg_idx {
            return Some(wn.clone());
        }
        let target_pkg = self.resolve_pkg(Some(cur), *wn.key())?;
        let root_slot = graph.slot_maps[graph.pkg_idx]
            .iter()
            .position(|s| *s == Some(target_pkg))?;
        let slot = DepSlot(u32::try_from(root_slot).ok()?);
        Some(WireName::qualified(
            slot,
            wn.namespace().clone(),
            wn.name().clone(),
        ))
    }

    fn lookup_generic_alias(
        &self,
        cur_pkg: Option<usize>,
        wn: &WireName,
    ) -> Option<(Option<usize>, &'a [ParamTy], &'a Ty<WireName>)> {
        let target_pkg = if self.mounted.is_some() {
            Some(self.resolve_pkg(cur_pkg, *wn.key())?)
        } else if *wn.key() == DepSlot::SELF {
            None
        } else {
            return None;
        };
        let meta = self.meta_of(target_pkg)?;
        let items = meta.rows.types.get(wn.namespace())?;
        let exp = items.get(wn.name())?;
        match exp {
            ExportedType::TypeAlias {
                generic_params,
                resolved,
                ..
            } => Some((target_pkg, generic_params.as_slice(), resolved)),
            _ => None,
        }
    }
}

fn wire_iface_to_bound(
    iface: &Interface<WireName>,
    generic_params: &[ParamTy],
    alias_ctx: &AliasContext<'_>,
    intern: &mut impl FnMut(&WireName) -> TypeDefId,
) -> RuntimeInterfaceBound {
    RuntimeInterfaceBound {
        interface: intern(&iface.name),
        args: iface
            .generics
            .iter()
            .map(|t| wire_ty_to_template(t, generic_params, alias_ctx, None, None, 0, intern))
            .collect(),
        assoc: iface
            .associated_types
            .iter()
            .map(|(n, t)| {
                (
                    n.clone(),
                    wire_ty_to_template(t, generic_params, alias_ctx, None, None, 0, intern),
                )
            })
            .collect(),
    }
}

fn intern_in_pkg(
    alias_ctx: &AliasContext<'_>,
    cur_pkg: Option<usize>,
    wn: &WireName,
    intern: &mut impl FnMut(&WireName) -> TypeDefId,
) -> TypeDefId {
    let mapped = alias_ctx
        .remap_to_root(cur_pkg, wn)
        .unwrap_or_else(|| wn.clone());
    intern(&mapped)
}

#[allow(clippy::too_many_arguments)]
fn wire_ty_to_template(
    ty: &Ty<WireName>,
    generic_params: &[ParamTy],
    alias_ctx: &AliasContext<'_>,
    cur_pkg: Option<usize>,
    subst: Option<&[TyTemplate]>,
    depth: u8,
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
            let tid = intern_in_pkg(alias_ctx, cur_pkg, wn, intern);
            let args: Box<[TyTemplate]> = args
                .iter()
                .map(|a| {
                    wire_ty_to_template(a, generic_params, alias_ctx, cur_pkg, subst, depth, intern)
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            TyTemplate::Class(tid, args)
        }
        Ty::Enum(wn) => TyTemplate::Enum(intern_in_pkg(alias_ctx, cur_pkg, wn, intern)),
        Ty::EnumVariant(wn, v) => {
            TyTemplate::EnumVariant(intern_in_pkg(alias_ctx, cur_pkg, wn, intern), v.clone())
        }
        Ty::Interface(wn, generics, associated_types) => {
            let tid = intern_in_pkg(alias_ctx, cur_pkg, wn, intern);
            let args = generics
                .iter()
                .map(|a| {
                    wire_ty_to_template(a, generic_params, alias_ctx, cur_pkg, subst, depth, intern)
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let assoc = associated_types
                .iter()
                .map(|(n, t)| {
                    (
                        n.clone(),
                        wire_ty_to_template(
                            t,
                            generic_params,
                            alias_ctx,
                            cur_pkg,
                            subst,
                            depth,
                            intern,
                        ),
                    )
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            TyTemplate::Interface(tid, args, assoc)
        }
        Ty::TypeAlias(wn) => TyTemplate::TypeAlias(intern_in_pkg(alias_ctx, cur_pkg, wn, intern)),
        Ty::GenericTypeAlias(wn, args) => {
            if depth < 32
                && let Some((alias_pkg, alias_params, resolved)) =
                    alias_ctx.lookup_generic_alias(cur_pkg, wn)
            {
                let expanded_args: Vec<TyTemplate> = args
                    .iter()
                    .map(|a| {
                        wire_ty_to_template(
                            a,
                            generic_params,
                            alias_ctx,
                            cur_pkg,
                            subst,
                            depth + 1,
                            intern,
                        )
                    })
                    .collect();
                return wire_ty_to_template(
                    resolved,
                    alias_params,
                    alias_ctx,
                    alias_pkg,
                    Some(&expanded_args),
                    depth + 1,
                    intern,
                );
            }
            TyTemplate::TypeAlias(intern_in_pkg(alias_ctx, cur_pkg, wn, intern))
        }
        Ty::List(e) => TyTemplate::List(Box::new(wire_ty_to_template(
            e,
            generic_params,
            alias_ctx,
            cur_pkg,
            subst,
            depth,
            intern,
        ))),
        Ty::Map { key, value } => TyTemplate::Map {
            key: Box::new(wire_ty_to_template(
                key,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
            value: Box::new(wire_ty_to_template(
                value,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
        },
        Ty::Tuple(elems) => TyTemplate::Tuple(
            elems
                .iter()
                .map(|e| {
                    wire_ty_to_template(e, generic_params, alias_ctx, cur_pkg, subst, depth, intern)
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
        Ty::Union(members) => TyTemplate::Union(
            members
                .iter()
                .map(|m| {
                    wire_ty_to_template(m, generic_params, alias_ctx, cur_pkg, subst, depth, intern)
                })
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
                    ty: wire_ty_to_template(
                        &p.ty,
                        generic_params,
                        alias_ctx,
                        cur_pkg,
                        subst,
                        depth,
                        intern,
                    ),
                    mode: p.mode,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            ret: Box::new(wire_ty_to_template(
                ret,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
            throws: Box::new(wire_ty_to_template(
                throws,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
        },
        Ty::Future(ok, throws) => TyTemplate::Future(
            Box::new(wire_ty_to_template(
                ok,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
            Box::new(wire_ty_to_template(
                throws,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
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
            if let Some(args) = subst
                && let Some(arg) = args.get(slot)
            {
                return arg.clone();
            }
            TyTemplate::TypeArgRef(u32::try_from(slot).expect("type param index fits u32"))
        }
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => TyTemplate::AssociatedTypeProjection {
            base: Box::new(wire_ty_to_template(
                base,
                generic_params,
                alias_ctx,
                cur_pkg,
                subst,
                depth,
                intern,
            )),
            interface: Box::new(TyTemplateInterface {
                name: intern_in_pkg(alias_ctx, cur_pkg, &interface.name, intern),
                generics: interface
                    .generics
                    .iter()
                    .map(|g| {
                        wire_ty_to_template(
                            g,
                            generic_params,
                            alias_ctx,
                            cur_pkg,
                            subst,
                            depth,
                            intern,
                        )
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
                associated_types: interface
                    .associated_types
                    .iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            wire_ty_to_template(
                                t,
                                generic_params,
                                alias_ctx,
                                cur_pkg,
                                subst,
                                depth,
                                intern,
                            ),
                        )
                    })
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
