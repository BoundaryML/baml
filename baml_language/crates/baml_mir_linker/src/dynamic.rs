//! Dynamic linking against source-less mounted [`BcuMeta`] (`PackageInterface`)
//! dependencies — zero dependency MIR bodies compiled or linked!
//!
//! Each mounted dependency package (both built-in stdlib packages and
//! previously loaded user/dynamic packages) is converted into a lightweight stub
//! [`BcuModule`] synthesized solely from its [`BcuMeta`], then linked with the
//! newly compiled root package's [`BcuModule`] through the standard
//! [`crate::link`] pipeline, which adds the functions the root imports.

use baml_base::{LangPackage, Name};
use baml_bcu::{
    BcuMeta, BcuModule, BcuModuleTables, COMPILER_VERSION, ExportedClassBody, ExportedFunction,
    ExportedType, FuncId, FuncKey, LocalClassDecl, LocalClassField, LocalEnumDecl,
    LocalEnumVariant, LocalFunc, LocalGlobal, LocalInterfaceDecl, LocalInterfaceField,
    LocalInterfaceMethod, LocalTypeDecl, LocalTypeDef, RustClassMeta, SymbolTable, TypeDefId,
    WellKnownType,
    mir::{FunctionOrigin, MirFunction, MirFunctionKind, RealizedTy, RuntimeTy, TyTemplate},
};
use baml_type::{
    BuiltinKind, CallLayout, ClassCrossing, FunctionParamMode, WireName, wire::DepSlot,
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
/// carries real MIR bodies and all other packages are interface-only stubs.
#[derive(Clone, Debug)]
pub struct LinkedDynamicProgram {
    pub program: LinkedMirProgram,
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
    let stub_modules: Vec<BcuModule> = mounted
        .iter()
        .map(|pkg| stub_bcu_from_meta(pkg.meta, pkg.kind))
        .collect();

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

    let program = crate::link_packages(&inputs, root_package, true)?;
    Ok(LinkedDynamicProgram { program })
}

/// Synthesizes a stub [`BcuModule`] from a [`BcuMeta`]: the package's types and
/// globals, and the default methods of its interfaces, which dispatch can reach
/// without the consumer importing them. Every other function a consumer uses is
/// added by [`extern_func`].
fn stub_bcu_from_meta(meta: &BcuMeta, kind: PackageKind) -> BcuModule {
    type IfaceDefaultWork<'a> = (
        TypeDefId,
        &'a [ExportedFunction<WireName>],
        Option<&'a [ExportedFunction<WireName>]>,
    );
    let mut type_defs = SymbolTable::new();
    let mut globals = SymbolTable::new();
    let mut funcs = SymbolTable::new();
    let mut local_type_index: FxHashMap<(Vec<Name>, Name), TypeDefId> = FxHashMap::default();

    // 1. Pre-populate all local nominal type definitions in deterministic `meta.rows.types` order.
    let mut iface_default_work: Vec<IfaceDefaultWork<'_>> = Vec::new();

    for (ns, items) in &meta.rows.types {
        for (name, exp_ty) in items {
            let decl = match exp_ty {
                ExportedType::Class {
                    body,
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

    // 3. Interface default methods + `default implements` methods (BEP-104).
    for (iface_tid, defaults, default_impl_methods) in iface_default_work {
        let mut default_ids: Vec<(Name, FuncId)> = Vec::with_capacity(defaults.len());
        for m in defaults {
            let fid = funcs.push_local(stub_local_func(
                FuncKey::InterfaceDefault {
                    interface: iface_tid,
                    name: m.name.clone(),
                },
                Some(m),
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
                        Some(m),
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

    // 4. Well-known types for `LangPackage::Baml`.
    let well_known_types = if kind == PackageKind::Language(LangPackage::Baml) {
        collect_stub_well_known_types(&local_type_index)
    } else {
        Vec::new()
    };

    BcuModuleTables {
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
    .expect("stub BcuModuleTables is in deterministic form")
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

/// The function `key` that a consumer imports from the mounted package of
/// `meta`, without its body. `None` if the package has no such function.
///
/// `key` is as the whole link spells it. `path_of` gives the namespace and name
/// of a type of the link, and `type_named` the type that `meta` calls a name.
pub(crate) fn extern_func<'a>(
    meta: &BcuMeta,
    key: &FuncKey,
    path_of: impl Fn(TypeDefId) -> (&'a [Name], &'a Name),
    type_named: impl Fn(&WireName) -> Option<TypeDefId>,
) -> Option<LocalFunc> {
    let mut own_key = key.clone();
    let exported = match &mut own_key {
        FuncKey::Free(wire) => {
            *wire = WireName::own(wire.namespace().clone(), wire.name().clone());
            meta.rows
                .functions
                .get(wire.namespace())
                .and_then(|items| items.get(wire.name()))
        }
        FuncKey::Method { class, name } => {
            let (namespace, class) = path_of(*class);
            match meta.rows.types.get(namespace)?.get(class)? {
                ExportedType::Class { methods, .. } => methods.iter().find(|m| m.name == *name),
                _ => None,
            }
        }
        FuncKey::ImplMethod {
            slot,
            impl_key,
            name,
        } => {
            *slot = DepSlot::SELF;
            meta.rows
                .impls
                .iter()
                .filter(|exp| type_named(&exp.interface.name) == Some(impl_key.interface))
                .flat_map(|exp| &exp.methods)
                .find(|m| m.name == *name)
        }
        _ => None,
    }
    // Such a function is only ever expanded in place (BEP-105).
    .filter(|func| !func.inline.as_ref().is_some_and(|i| i.uses_call_site));

    // An inline function that the consumer expanded can call private functions
    // of its package.
    let inline = &meta.inline_mir;
    let called_inline = || {
        inline.funcs.iter().any(|called| match (called, &own_key) {
            (FuncKey::Free(called), FuncKey::Free(wanted)) => called == wanted,
            (
                FuncKey::Method { class, name },
                FuncKey::Method {
                    class: wanted,
                    name: wanted_name,
                },
            ) => {
                name == wanted_name
                    && inline
                        .type_defs
                        .get(class.as_usize())
                        .is_some_and(|ty| type_named(ty.wire_name()) == Some(*wanted))
            }
            _ => false,
        })
    };
    (exported.is_some() || called_inline()).then(|| stub_local_func(own_key.clone(), exported))
}

/// `func` is `None` for a private function, of which only the name is known.
fn stub_local_func(key: FuncKey, func: Option<&ExportedFunction<WireName>>) -> LocalFunc {
    let params = func.map_or(&[][..], |func| &func.params[..]);
    LocalFunc {
        key,
        file: None,
        body: MirFunction {
            arity: params.len(),
            span: None,
            kind: MirFunctionKind::Builtin {
                kind: func
                    .and_then(|func| func.builtin_kind)
                    .unwrap_or(BuiltinKind::Vm),
                native_key__vm_only: None,
                rust: None,
            },
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout(
                params
                    .iter()
                    .map(|p| {
                        p.name
                            .clone()
                            .filter(|_| p.mode == FunctionParamMode::Optional)
                    })
                    .collect(),
            ),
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

#[cfg(test)]
mod tests {
    use baml_bcu::{ExternalCallTarget, ExternalLinkability};
    use baml_type::Ty;

    use super::*;
    use crate::testing::*;

    /// A signature-only row of `name() -> int`.
    fn exported_int_fn(name: &str) -> ExportedFunction<WireName> {
        ExportedFunction {
            name: Name::new(name),
            docstring: None,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            params: Vec::new(),
            return_type: Ty::Int,
            callable_throws: Ty::Never,
            builtin_kind: None,
            target: ExternalCallTarget::Free {
                function: WireName::own(Vec::new(), Name::new(name)),
            },
            linkability: ExternalLinkability::Linkable,
            is_language_internal: false,
            is_tagged_template_tag: false,
            inline: None,
            origin: FunctionOrigin::UserDefined,
        }
    }

    /// Link `app`, whose `main` calls the functions `imports` of the mounted
    /// package `dep`, which offers `used`, `unused` and the class `C` with the
    /// methods `get` and `skip`.
    fn link_against_mounted_dep(
        imports: impl FnOnce(&mut BcuModuleTables, DepSlot) -> Vec<FuncKey>,
    ) -> Result<LinkedMirProgram, MirLinkError> {
        let mut dep_meta = meta("dep");
        dep_meta.rows.functions.insert(
            Vec::new(),
            ["used", "unused"]
                .map(|name| (Name::new(name), exported_int_fn(name)))
                .into_iter()
                .collect(),
        );
        dep_meta.rows.types.insert(
            Vec::new(),
            [(
                Name::new("C"),
                ExportedType::Class {
                    qtn: WireName::own(Vec::new(), Name::new("C")),
                    docstring: None,
                    generic_params: Vec::new(),
                    generic_param_bounds: Vec::new(),
                    body: ExportedClassBody::Fields(Vec::new()),
                    methods: ["get", "skip"].map(exported_int_fn).to_vec(),
                    is_panic: false,
                    crossing: ClassCrossing::Fields,
                    json_omit_nulls: false,
                },
            )]
            .into_iter()
            .collect(),
        );

        let mut app_meta = meta("app");
        direct(&mut app_meta.dependencies, "dep", &dep_meta);
        let mut app = module(&app_meta, &["main.baml"]);
        let slot = direct(&mut app.dependencies, "dep", &dep_meta);
        let keys = imports(&mut app, slot);
        let blocks = (0..keys.len())
            .map(|i| {
                let callee = FuncId::new(u32::try_from(i).unwrap() + 1);
                block(i, vec![], call(callee, vec![], 0, i + 1))
            })
            .chain([ret(keys.len())])
            .collect();
        app.funcs.push_local(func(
            free("main"),
            bytecode(0, body(vec![tmp(RuntimeTy::Int)], blocks)),
        ));
        for key in keys {
            app.funcs.push_import(key);
        }
        let app = app.finish().unwrap();
        link_dynamic(
            &[MountedPackageInput {
                display_name: Name::new("dep"),
                kind: PackageKind::Ordinary,
                edges: Vec::new(),
                meta: &dep_meta,
            }],
            Name::new("app"),
            vec![PackageEdge {
                name: Name::new("dep"),
                target: PackageIdx::new(0),
            }],
            &app_meta,
            &app,
        )
        .map(|linked| linked.program)
    }

    #[test]
    fn dynamic_link_declares_only_the_functions_the_root_imports() {
        let program = link_against_mounted_dep(|app, slot| {
            let class = app.type_defs.push_import(dep_type(slot.0, "C"));
            vec![
                dep_free(slot.0, "used"),
                FuncKey::Method {
                    class,
                    name: Name::new("get"),
                },
            ]
        })
        .unwrap();

        let keys: Vec<&FuncKey> = program.funcs.iter().map(|(_, func)| &func.key).collect();
        assert_eq!(
            keys,
            [
                &free("used"),
                &FuncKey::Method {
                    class: TypeDefId::new(0),
                    name: Name::new("get"),
                },
                &free("main"),
            ]
        );
        let callees: Vec<_> = func_body(&program, 2)
            .blocks
            .iter()
            .filter_map(|block| called_func(block.terminator.as_ref()))
            .collect();
        assert_eq!(callees, [FuncId::new(0), FuncId::new(1)]);
    }

    #[test]
    fn dynamic_link_names_a_function_the_mounted_package_lacks() {
        let error = link_against_mounted_dep(|_, slot| vec![dep_free(slot.0, "gone")]).unwrap_err();
        assert!(matches!(error, MirLinkError::UnresolvedFuncImport { .. }));
        let message = error.to_string();
        assert!(
            message.contains("package `app`") && message.contains("gone"),
            "{message}"
        );
    }
}
