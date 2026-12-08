//! Conversion from the compiler2 HIR/TIR to `SymbolPool`.
//!
//! Walks each user-defined file via the HIR item-data firewall (enumeration
//! queries plus `*_data` lookups), resolves types via TIR, and populates a
//! codegen-ready `SymbolPool` suitable for language-specific code generators
//! such as `sdkgen_python_pydantic2`.

use std::collections::HashMap;

use baml_base::SourceRoot;
use baml_compiler2_ast::{self as ast, FunctionOrigin};
use baml_compiler2_hir::{compiler2_all_files, file_package, loc::FunctionLoc};
use baml_db::{Name, ProjectDatabase};
use baml_sdkgen_types::{self as cg, Origin, SymbolPool};
use baml_type::{DeclName, Freshness, ParamTy, Ty as TirTy};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Build a `cg::Name` from a `DeclName`: the package's display label
/// ([`crate::render::package_label`]), the full namespace path, and the bare
/// name.
fn name_from_qtn(db: &ProjectDatabase, viewer: SourceRoot, qtn: &DeclName) -> cg::Name {
    crate::render::wire_head(db, viewer, qtn)
}

/// Is this lowered type function-shaped (directly or through union arms)?
/// Used to keep the `injected` provenance mark off user parameters that merely
/// reuse the `on_event` NAME: the compiler-injected listener is always
/// function-typed, so an `on_event: string` param stays a public user
/// parameter.
fn ty_is_function_shaped(ty: &cg::Ty) -> bool {
    match ty {
        cg::Ty::Function { .. } => true,
        cg::Ty::Union(members) => members.iter().any(ty_is_function_shaped),
        _ => false,
    }
}

fn lower_codegen_default(
    default_ref: Option<&baml_compiler2_hir::item_tree::DefaultExprRef>,
    defaults: &ast::FunctionDefaults,
) -> Option<cg::FunctionArgumentDefault> {
    let default_ref = default_ref?;
    let expr = defaults.expr(default_ref.expr);
    match expr {
        ast::Expr::Null => Some(cg::FunctionArgumentDefault::Null),
        ast::Expr::Literal(lit) => Some(cg::FunctionArgumentDefault::Literal(
            cg::DefaultLiteral::Scalar(lit.clone()),
        )),
        ast::Expr::Array { elements } if elements.is_empty() => Some(
            cg::FunctionArgumentDefault::Literal(cg::DefaultLiteral::EmptyList),
        ),
        ast::Expr::Map { members } if members.is_empty() => Some(
            cg::FunctionArgumentDefault::Literal(cg::DefaultLiteral::EmptyMap),
        ),
        // Only empty array/map defaults become structured
        // cg::FunctionArgumentDefault::Literal values
        // (cg::DefaultLiteral::EmptyList / cg::DefaultLiteral::EmptyMap).
        // Non-empty array/map AST literals intentionally fall through here and
        // are emitted via defaults.exprs.display_expr(DEFAULT_REF_EXPR), because
        // downstream backends treat non-empty
        // literal defaults as opaque source expressions.
        _ => Some(cg::FunctionArgumentDefault::Expression {
            source: Some(defaults.exprs.display_expr(default_ref.expr.expr())),
        }),
    }
}

/// If `name` contains an `@`, return `(parent_part, companion_suffix)`.
/// For example `"extract_resume@build_request"` → `Some(("extract_resume", "build_request"))`.
/// If there's no `@`, returns `None`.
#[cfg(test)]
fn split_companion(name: &str) -> Option<(&str, &str)> {
    let pos = name.find('@')?;
    Some((&name[..pos], &name[pos + 1..]))
}

/// `baml.sync` has no host surface: its functions and methods are not part of
/// generated SDKs, and its classes cross only as opaque handles. Every host
/// call is its own task, so a key `atomic` held for it would be released as
/// the call returned, and a host callback run inside `atomic` could deadlock
/// re-entering BAML for the same key.
fn host_has_no_operations(pkg: &baml_type::Package, ns_path: &[Name]) -> bool {
    matches!(pkg, baml_type::Package::Dep(label) if label.as_str() == "baml")
        && matches!(ns_path, [ns] if ns.as_str() == "sync")
}

/// Only the spec and stream callable companions are part of generated host
/// SDKs. The remaining companions stay available inside BAML through their
/// ordinary `@...` function symbols.
fn hide_from_host_sdk(name: &str) -> bool {
    name.split_once('@')
        .is_some_and(|(_, suffix)| !matches!(suffix, "spec" | "stream"))
}

/// A parameter or return type as the package's interface exports it: ground
/// associated-type projections reduced (`T.Item` with `T extends
/// Src<Item = string>` is `string`), as `exported_function` reduces them.
fn exported(db: &ProjectDatabase, ty: &TirTy) -> TirTy {
    baml_compiler2_hir_ty::impls::reduce_ground_projections_plain(db, ty, 8)
}

/// A builtin lowered where it is called (an intrinsic, `$await_any`, the
/// spawn terminal) has no function a host could call by name: it owns no
/// slot, so the engine has nothing to resolve.
fn lowers_at_call_site(db: &ProjectDatabase, function: FunctionLoc<'_>) -> bool {
    matches!(
        baml_compiler2_hir::body::function_body(db, function).as_ref(),
        baml_compiler2_hir::body::FunctionBody::Builtin(kind) if kind.lowers_at_call_site()
    )
}

// ---------------------------------------------------------------------------
// Build SymbolPool
// ---------------------------------------------------------------------------

/// Build a codegen `SymbolPool` from the compiler database.
///
/// Walks every file visible to compiler2 (user files + stdlib stubs),
/// extracts classes/enums/type aliases/functions/methods, resolves their
/// types, and converts to codegen types.
pub fn build_symbol_pool(db: &ProjectDatabase, viewer: SourceRoot) -> SymbolPool {
    enum MethodKind {
        Static,
        Instance,
    }

    struct PendingMethod {
        /// Pool key of the owning class.
        parent_key: cg::Name,
        kind: MethodKind,
        func: cg::Function,
    }

    let mut pool = SymbolPool::new();

    // Per-package alias and recursive-alias maps. A type alias only resolves
    // within its own package, so we cache one map per package the first time
    // we see a file from that package.
    let mut alias_caches: HashMap<
        SourceRoot,
        (
            HashMap<DeclName, TirTy>,
            std::collections::HashSet<DeclName>,
        ),
    > = HashMap::new();

    let mut pending_methods: Vec<PendingMethod> = Vec::new();

    for source_file in compiler2_all_files(db) {
        let pkg_info = file_package::file_package(db, source_file);
        // The package of every key this file contributes, by the rule the
        // pool's type references use (`wire_head`): `Local` for the viewer by
        // identity — never decoded from the label.
        let pkg = crate::render::pool_package(db, viewer, pkg_info.root);
        let ns_path: Vec<Name> = pkg_info.namespace_path.clone();

        let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);

        // Keyed by the package's identity: two packages may share a label.
        let (alias_map, recursive_aliases) =
            alias_caches.entry(pkg_info.root).or_insert_with(|| {
                let mut aliases = HashMap::new();
                for ns in pkg_items.namespaces.values() {
                    for (name, def) in &ns.types {
                        if let baml_compiler2_hir::contributions::Definition::TypeAlias(loc) = def {
                            aliases.insert(
                                baml_compiler2_hir_ty::lower::qualify_def(db, *def, name),
                                baml_compiler2_hir_ty::lower::type_alias_value(db, *loc),
                            );
                        }
                    }
                }
                let resolved = baml_type::ResolvedAliases::from_aliases(aliases);
                (resolved.aliases, resolved.recursive)
            });
        let alias_map: &HashMap<DeclName, TirTy> = alias_map;
        let recursive_aliases: &std::collections::HashSet<DeclName> = recursive_aliases;

        let source_file_path: String = source_file.path(db).to_string_lossy().into_owned();

        // Collect function locs that are not package-level functions so the
        // free-function walk below can skip them. Class methods, interface
        // default methods, and out-of-body implements methods are all functions,
        // but none of them are directly callable as `<pkg>.<ns>.<method>` from
        // generated SDKs.
        let mut non_free_function_locs: std::collections::HashSet<FunctionLoc> =
            std::collections::HashSet::new();
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, source_file) {
            for &m in &baml_compiler2_hir::item_data::class_data(db, class_loc).methods {
                non_free_function_locs.insert(m);
            }
        }
        for &iface_loc in baml_compiler2_hir::item_data::file_interfaces(db, source_file) {
            // ALL interface methods: default (with a body) and required
            // (bodyless items under the unified method model) alike - a
            // required signature is an interface slot, not a callable.
            for &m in &baml_compiler2_hir::item_data::interface_data(db, iface_loc).methods {
                non_free_function_locs.insert(m);
            }
        }
        // ALL implements blocks, in-class and out-of-body alike: their
        // methods are Impl-owned (never in `class_data.methods`).
        for &impl_loc in baml_compiler2_hir::item_data::file_impls(db, source_file) {
            for &m in &baml_compiler2_hir::item_data::impl_block_data(db, impl_loc).methods {
                non_free_function_locs.insert(m);
            }
        }

        // Classes
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, source_file) {
            let class = baml_compiler2_hir::item_data::class_data(db, class_loc);
            let cg_name = cg::Name::qualified(pkg.clone(), ns_path.clone(), class.name.clone());
            let class_generic_params =
                baml_compiler2_hir_ty::lower::class_generic_frame(db, class_loc);
            let properties = class
                .fields
                .iter()
                .filter_map(|field| {
                    let ty = resolve_type_ref(
                        db,
                        viewer,
                        &class.type_refs,
                        Some(field.type_ref),
                        source_file,
                        &class_generic_params,
                        alias_map,
                    )?;
                    Some(cg::ClassProperty {
                        name: field.name.clone(),
                        docstring: field.docstring.clone(),
                        ty,
                        json_rename: field.attrs.json_rename.clone(),
                        json_flatten: field.attrs.json_flatten,
                        json_fallback: field.attrs.json_fallback,
                    })
                })
                .collect();

            // Methods — lower each into a `cg::Function`. Static vs.
            // instance is dispatched structurally on whether the first
            // parameter is named `self`. Companion methods (e.g.
            // `@build_request`) are independent `Function` entries that
            // sit alongside their parent method in the same vec; their
            // shared span keeps them adjacent after sorting.
            for &method_loc in &class.methods {
                let method = baml_compiler2_hir::item_data::function_data(db, method_loc);

                // Auto-derived methods (`to_json` / `from_json` synthesized
                // by `auto_derive_json`) are language-level plumbing, not
                // user-facing API. Skip them so client SDKs don't surface
                // them as static / instance methods on every class.
                if method.metadata.is_language_internal
                    || matches!(method.metadata.origin, FunctionOrigin::AutoDerive)
                {
                    continue;
                }

                if hide_from_host_sdk(method.name.as_str())
                    || host_has_no_operations(&pkg, &ns_path)
                {
                    continue;
                }

                // Interface-impl methods are not part of the generated surface.
                // Interfaces themselves are never emitted — host languages differ
                // too much on trait/protocol/interface semantics — so a method
                // that only exists to satisfy one has nothing to attach to.
                // `class.methods` already excludes them: an `implements`-block
                // method (in-body or out-of-body) is Impl-owned and never lands
                // here.
                debug_assert!(
                    baml_compiler2_hir::item_data::method_interface_target(db, method_loc)
                        .is_none(),
                    "interface targets are recorded on impl-block methods, which never appear \
                     in `class.methods`",
                );

                if lowers_at_call_site(db, method_loc) {
                    continue;
                }

                let is_instance = method
                    .params
                    .first()
                    .is_some_and(|p| p.name.as_str() == "self");
                let kind = if is_instance {
                    MethodKind::Instance
                } else {
                    MethodKind::Static
                };

                // The checker's own signature (see the free-function path):
                // parameter and return types are read from it, not lowered
                // again here.
                let signature = baml_compiler2_hir_ty::lower::function_signature(db, method_loc);
                let to_codegen = |ty: &TirTy| convert_tir_to_codegen_ty(db, viewer, ty, alias_map);
                // Emitted generics are the method's *user* params only; effect
                // params (see the free-function path) are part of the
                // signature's frame, not of the SDK surface.
                let method_own_generics: Vec<Name> =
                    baml_compiler2_hir::item_data::elaborated_function_data(db, method_loc)
                        .user_generic_params
                        .clone();
                let method_defaults =
                    baml_compiler2_hir::signature::function_parameter_defaults(db, method_loc);

                // The compiler injects a `client` override on LLM methods and
                // on the `@build_request`/`@stream` companions. It is an
                // interface-typed BAML implementation detail and must not leak
                // into generated host SDK method signatures. Strip it BY NAME
                // (the injected `on_event` listener sits after it, so it is no
                // longer the last param); `on_event` stays — its function type
                // is representable and part of the SDK surface.
                let strips_injected_client =
                    baml_compiler2_hir::item_data::function_llm_meta(db, method_loc).is_some()
                        || method.name.as_str().ends_with("@stream")
                        || method.name.as_str().ends_with("@build_request");

                let arguments: Vec<cg::FunctionArgument> = signature
                    .params
                    .iter()
                    .enumerate()
                    .skip(usize::from(is_instance))
                    .filter(|(_, param)| {
                        !(strips_injected_client && param.name.as_str() == "client")
                    })
                    .map(|(index, param)| {
                        let ty = to_codegen(&exported(db, &param.ty));
                        cg::FunctionArgument {
                            injected: strips_injected_client
                                && param.name.as_str() == "on_event"
                                && ty_is_function_shaped(&ty),
                            name: param.name.clone(),
                            docstring: None,
                            ty,
                            default: lower_codegen_default(
                                method_defaults.param_default(index),
                                &method_defaults.defaults,
                            ),
                        }
                    })
                    .collect();

                let return_type = to_codegen(&exported(db, &signature.ret));

                let cg_method = cg::Function {
                    name: method.name.clone(),
                    generic_params: method_own_generics,
                    docstring: method.docstring.clone(),
                    arguments,
                    return_type,
                    throws: resolve_throws(db, viewer, method_loc, alias_map),
                    watchers: Vec::new(),
                    origin: Origin {
                        source_file_path: source_file_path.clone(),
                        span_start: u32::from(
                            baml_compiler2_hir::item_data::function_source_map(db, method_loc)
                                .span
                                .start(),
                        ),
                    },
                };

                pending_methods.push(PendingMethod {
                    parent_key: cg_name.clone(),
                    kind,
                    func: cg_method,
                });
            }

            pool.insert(
                cg_name.clone(),
                cg::Symbol::Class(cg::Class {
                    name: cg_name,
                    generic_params: class
                        .generic_params
                        .iter()
                        .map(|param| param.name.clone())
                        .collect(),
                    docstring: class.docstring.clone(),
                    properties,
                    json_omit_nulls: class.attrs.json_omit_nulls,
                    crossing: baml_compiler2_hir_ty::layout::class_crossing(
                        db,
                        baml_compiler2_hir::loc::DeclRef::Source(class_loc),
                    ),
                    static_methods: Vec::new(),
                    instance_methods: Vec::new(),
                    origin: Origin {
                        source_file_path: source_file_path.clone(),
                        span_start: u32::from(
                            baml_compiler2_hir::item_data::class_source_map(db, class_loc)
                                .span
                                .start(),
                        ),
                    },
                }),
            );
        }

        // Enums
        for &enum_loc in baml_compiler2_hir::item_data::file_enums(db, source_file) {
            let enum_def = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
            let cg_name = cg::Name::qualified(pkg.clone(), ns_path.clone(), enum_def.name.clone());
            let variants = enum_def
                .variants
                .iter()
                .map(|v| cg::EnumVariant {
                    name: v.name.clone(),
                    docstring: v.docstring.clone(),
                    value: v.name.to_string(),
                    json_rename: v.attrs.json_rename.clone(),
                })
                .collect();
            pool.insert(
                cg_name.clone(),
                cg::Symbol::Enum(cg::Enum {
                    name: cg_name,
                    docstring: enum_def.docstring.clone(),
                    variants,
                    origin: Origin {
                        source_file_path: source_file_path.clone(),
                        span_start: u32::from(
                            baml_compiler2_hir::item_data::enum_source_map(db, enum_loc)
                                .span
                                .start(),
                        ),
                    },
                }),
            );
        }

        // Type aliases
        for &alias_loc in baml_compiler2_hir::item_data::file_type_aliases(db, source_file) {
            let alias = baml_compiler2_hir::item_data::type_alias_data(db, alias_loc);
            if let Some(resolved) = resolve_type_ref(
                db,
                viewer,
                &alias.type_refs,
                alias.value,
                source_file,
                &[],
                alias_map,
            ) {
                let cg_name = cg::Name::qualified(pkg.clone(), ns_path.clone(), alias.name.clone());

                let qtn = DeclName::in_root(
                    pkg_info.root,
                    pkg_info.namespace_path.clone(),
                    alias.name.clone(),
                );
                let is_recursive = recursive_aliases.contains(&qtn);

                pool.insert(
                    cg_name.clone(),
                    cg::Symbol::TypeAlias(cg::TypeAlias {
                        name: cg_name,
                        resolves_to: resolved,
                        recursive: is_recursive,
                        origin: Origin {
                            source_file_path: source_file_path.clone(),
                            span_start: u32::from(
                                baml_compiler2_hir::item_data::type_alias_source_map(db, alias_loc)
                                    .span
                                    .start(),
                            ),
                        },
                    }),
                );
            }
        }

        // Top-level functions — methods are skipped via `non_free_function_locs`
        // so they don't double-emit. Companion functions (names containing `$`)
        // flow through as their own pool entries; parent and companion alike are
        // inserted directly, keyed on the suffixed name.
        for &func_loc in baml_compiler2_hir::item_data::file_functions(db, source_file) {
            if non_free_function_locs.contains(&func_loc) {
                continue;
            }
            let func = baml_compiler2_hir::item_data::function_data(db, func_loc);

            // Internal-origin functions (e.g. `<Client>$new` synthesized for
            // primitive clients) are runtime plumbing, not user-callable —
            // skip them so they don't end up as Python factory bindings.
            if func.metadata.is_language_internal
                || matches!(func.metadata.origin, FunctionOrigin::Internal)
            {
                continue;
            }

            if hide_from_host_sdk(func.name.as_str()) || host_has_no_operations(&pkg, &ns_path) {
                continue;
            }

            if lowers_at_call_site(db, func_loc) {
                continue;
            }

            // Companion functions arrive as their own pool entries (names
            // containing `$`); they share the parent's span so
            // `group_and_sort` keeps them contiguous. No further
            // parent-vs-companion gating needed: companion validity is
            // encoded by the suffix; non-LLM parents (pure-expression
            // bodies, etc.) are valid too. `FunctionOrigin::Internal` is
            // already filtered above.

            // The signature is the checker's own (`function_signature`, the one
            // signature road), read rather than lowered again here. It is the
            // *elaborated* signature: elaboration mints a synthetic effect param
            // for every callback parameter that omits a `throws` clause and
            // rewrites that parameter's `throws` to the fresh param. Both must
            // reach the codegen type — the inferred outer `throws` (from
            // `callable_throws`) references the effect param, so a raw lowering
            // would leave it a dangling, undeclared typevar and collapse the
            // callback's own `throws` to `Never`.
            let signature = baml_compiler2_hir_ty::lower::function_signature(db, func_loc);
            let to_codegen = |ty: &TirTy| convert_tir_to_codegen_ty(db, viewer, ty, alias_map);
            // Effect params are inferred from the callback, not user-bound, so
            // they are NOT emitted as user-facing generics: an SDK that binds
            // generics by name (e.g. Python's `_types=`) must not see them — a
            // consumer that needs the throws type recovers it from the callback
            // parameter (the Rust SDK, via each callback's associated error
            // type).
            let func_generic_params: Vec<Name> =
                baml_compiler2_hir::item_data::elaborated_function_data(db, func_loc)
                    .user_generic_params
                    .clone();
            let func_defaults =
                baml_compiler2_hir::signature::function_parameter_defaults(db, func_loc);
            // The compiler injects a `client: ai.Client? = null` override onto
            // every LLM function (and its `@stream`/`@build_request`
            // companions, where it is retyped `ai.stream.StreamingClient?`).
            // It is a BAML-side concern typed as an INTERFACE, which no target
            // language can represent — leaving it in makes the whole function
            // "unsupported" and the generator drops it, so the SDK would
            // expose no LLM functions at all. Strip it BY NAME (the injected
            // `on_event` listener now sits after it, so it is no longer the
            // last param; a user param cannot be named `client` on these
            // functions — the compiler reserves it). `on_event` stays: its
            // function type is representable and it is part of the SDK
            // surface.
            let strips_injected_client =
                baml_compiler2_hir::item_data::function_llm_meta(db, func_loc).is_some()
                    || func.name.as_str().ends_with("@stream")
                    || func.name.as_str().ends_with("@build_request");
            let arguments: Vec<cg::FunctionArgument> = signature
                .params
                .iter()
                .enumerate()
                .filter(|(_, param)| !(strips_injected_client && param.name.as_str() == "client"))
                .map(|(index, param)| {
                    let ty = to_codegen(&exported(db, &param.ty));
                    cg::FunctionArgument {
                        injected: strips_injected_client
                            && param.name.as_str() == "on_event"
                            && ty_is_function_shaped(&ty),
                        name: param.name.clone(),
                        docstring: None,
                        ty,
                        default: lower_codegen_default(
                            func_defaults.param_default(index),
                            &func_defaults.defaults,
                        ),
                    }
                })
                .collect();

            let return_type = to_codegen(&exported(db, &signature.ret));

            let cg_func = cg::Function {
                name: func.name.clone(),
                generic_params: func_generic_params,
                docstring: func.docstring.clone(),
                arguments,
                return_type,
                throws: resolve_throws(db, viewer, func_loc, alias_map),
                watchers: Vec::new(),
                origin: Origin {
                    source_file_path: source_file_path.clone(),
                    span_start: u32::from(
                        baml_compiler2_hir::item_data::function_source_map(db, func_loc)
                            .span
                            .start(),
                    ),
                },
            };

            let cg_name = cg::Name::qualified(pkg.clone(), ns_path.clone(), func.name.clone());
            pool.insert(cg_name, cg::Symbol::Function(cg_func));
        }
    }

    // Methods land on the owning class's `static_methods` /
    // `instance_methods` vec. Companion methods sit alongside their parents
    // in the same vec; span-based ordering at fan-out time keeps them
    // contiguous.
    for pm in pending_methods {
        if let Some(cg::Symbol::Class(class)) = pool.get_mut(&pm.parent_key) {
            match pm.kind {
                MethodKind::Static => class.static_methods.push(pm.func),
                MethodKind::Instance => class.instance_methods.push(pm.func),
            }
        }
    }

    pool
}

// ---------------------------------------------------------------------------
// Type resolution
// ---------------------------------------------------------------------------

/// Resolve an optional type reference (from an item's firewall `type_refs`
/// arena) to a codegen `Ty`.
///
/// Returns `None` if `id` is `None` (the annotation was omitted).
fn resolve_type_ref(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: Option<baml_compiler2_hir::type_ref::TypeRefId>,
    file: baml_base::SourceFile,
    generic_params: &[ParamTy],
    alias_map: &HashMap<DeclName, TirTy>,
) -> Option<cg::Ty> {
    let id = id?;
    let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
        .with_frame(generic_params.to_vec());
    let tir_ty = baml_compiler2_hir_ty::lower::reject_holes(&ctx.lower_type_ref(store, id));
    Some(convert_tir_to_codegen_ty(db, viewer, &tir_ty, alias_map))
}

/// Resolve a function's **inferred** throws contract to a codegen `Ty`.
///
/// Sources from `callable_throws` (not the syntactic `throws` clause): a
/// declared clause wins over inference inside that query, and a function that
/// throws *without* a written clause still surfaces its inferred escaping
/// throws. `None` when the function throws nothing (`Ty::Never`) or the
/// contract can't be resolved. Used for the `Raises:`
/// docstring block (32d).
fn resolve_throws<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    func_loc: FunctionLoc<'db>,
    alias_map: &HashMap<DeclName, TirTy>,
) -> Option<cg::Ty> {
    match &baml_compiler2_hir_ty::callable::callable_throws(db, func_loc).0 {
        TirTy::Never => None,
        ty => Some(convert_tir_to_codegen_ty(db, viewer, ty, alias_map)),
    }
}

/// Convert a TIR type to the compiler-owned codegen family.
///
/// Public alias references remain nominal. The corresponding `TypeAlias`
/// symbol stores the separately resolved target, so alias chains survive all
/// the way to generators. Canonicalization is centralized on `CodegenTy` and
/// recursively normalizes every container.
///
/// The one exception is the unit type: any type equivalent to it — an alias
/// of `void`/`null`, `null | null`, `never | null`, or `void` itself — becomes
/// `Null`, so a generator's `is_unit` (which looks for `Null`) gives the same
/// answer the checker does for the shorthand rules.
fn convert_tir_to_codegen_ty(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    ty: &TirTy,
    alias_map: &HashMap<DeclName, TirTy>,
) -> cg::Ty {
    let unit = UnitCtx(baml_type::unify::AliasEquivCtx {
        aliases: alias_map,
        lang: baml_compiler2_hir::package::lang_roots(db),
    });
    convert_tir_leaf(db, viewer, ty, &unit).canonicalize()
}

/// Decides which types are the unit type, with the package's aliases in view.
struct UnitCtx<'a>(baml_type::unify::AliasEquivCtx<'a>);

impl UnitCtx<'_> {
    fn is_unit(&self, ty: &TirTy) -> bool {
        use baml_type::normalize::TypeContext;
        self.0.equivalent(ty, &TirTy::Null)
    }
}

fn convert_tir_leaf(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    ty: &TirTy,
    unit: &UnitCtx<'_>,
) -> cg::Ty {
    let convert = |ty: &TirTy| convert_tir_leaf(db, viewer, ty, unit);
    // Only an alias or a union can denote the unit type without being
    // spelled `null`/`void`; everything else is decided by its own arm.
    if matches!(ty, TirTy::TypeAlias(_) | TirTy::Union(_)) && unit.is_unit(ty) {
        return cg::Ty::Null;
    }
    match ty {
        TirTy::Int => cg::Ty::Int,
        TirTy::Bigint => cg::Ty::Bigint,
        TirTy::Float => cg::Ty::Float,
        TirTy::String => cg::Ty::String,
        TirTy::Bool => cg::Ty::Bool,
        TirTy::Null => cg::Ty::Null,
        TirTy::Uint8Array => cg::Ty::Uint8Array,
        TirTy::Literal(literal, _) => cg::Ty::Literal(literal.clone(), Freshness::Regular),
        // A host knows a `baml.media` class's values as media.
        TirTy::Class(qtn, _)
            if let Some(kind) = baml_type::compiler_aliases::media_class(
                baml_compiler2_hir::package::lang_roots(db),
                qtn,
            ) =>
        {
            cg::Ty::Media(kind)
        }
        TirTy::Class(qtn, type_args) => cg::Ty::Class(
            name_from_qtn(db, viewer, qtn),
            type_args.iter().map(convert).collect(),
        ),
        TirTy::Interface(qtn, generics, associated_types) => cg::Ty::Interface(
            name_from_qtn(db, viewer, qtn),
            generics.iter().map(convert).collect(),
            associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), convert(ty)))
                .collect(),
        ),
        TirTy::Enum(qtn) => cg::Ty::Enum(name_from_qtn(db, viewer, qtn)),
        TirTy::EnumVariant(qtn, variant) => {
            cg::Ty::EnumVariant(name_from_qtn(db, viewer, qtn), variant.clone())
        }
        TirTy::TypeAlias(qtn) => cg::Ty::TypeAlias(name_from_qtn(db, viewer, qtn)),
        TirTy::List(inner) => cg::Ty::List(Box::new(convert(inner))),
        TirTy::Map {
            key: k, value: v, ..
        } => cg::Ty::Map {
            key: Box::new(convert(k)),
            value: Box::new(convert(v)),
        },
        TirTy::Union(members) => cg::Ty::Union(members.iter().map(convert).collect()),
        TirTy::Tuple(elements) => cg::Ty::Tuple(elements.iter().map(convert).collect()),
        TirTy::Function {
            params,
            ret,
            throws,
            ..
        } => cg::Ty::Function {
            params: params
                .iter()
                .map(|param| cg::CallableParam {
                    name: param.name.clone(),
                    ty: convert(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(convert(ret)),
            throws: Box::new(convert(throws)),
        },
        TirTy::Future(value, error) => {
            cg::Ty::Future(Box::new(convert(value)), Box::new(convert(error)))
        }
        TirTy::Type => cg::Ty::Type,
        TirTy::Resource => cg::Ty::Resource,
        TirTy::PromptAst => cg::Ty::PromptAst,
        TirTy::TypeVar(name) => cg::Ty::TypeVar(name.clone()),
        TirTy::Unknown => cg::Ty::Unknown,
        TirTy::Never => cg::Ty::Never,

        // These are compiler recovery/inference states, not public API types.
        // Diagnostics have already been emitted; retain the historical opaque
        // fallback so code generation remains total in error-tolerant flows.
        TirTy::AssociatedTypeProjection { .. } | TirTy::Error => cg::Ty::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::path::Path;

    use baml_compiler2_hir::ids::{FunctionMarker, LocalItemId};

    use super::*;
    use crate::test_support::TestDbExt;

    fn workspace_diagnostics(db: &ProjectDatabase) -> Vec<baml_compiler_diagnostics::Diagnostic> {
        let files: std::collections::HashSet<_> = db
            .workspace_files()
            .iter()
            .map(|file| file.file_id(db))
            .collect();
        baml_db::collect_compiler2_diagnostics(db)
            .into_iter()
            .filter(|diagnostic| {
                diagnostic
                    .primary_span()
                    .is_some_and(|span| files.contains(&span.file_id))
            })
            .collect()
    }

    fn codegen_alias(name: cg::Name) -> cg::Ty {
        cg::Ty::TypeAlias(name)
    }

    fn codegen_list(inner: cg::Ty) -> cg::Ty {
        cg::Ty::List(Box::new(inner))
    }

    fn codegen_union(members: Vec<cg::Ty>) -> cg::Ty {
        cg::Ty::Union(members.into())
    }

    // ── Unit tests for pure helpers ─────────────────────────────────────────

    #[test]
    fn test_split_companion_with_at() {
        assert_eq!(
            split_companion("extract_resume@build_request"),
            Some(("extract_resume", "build_request"))
        );
        assert_eq!(split_companion("Foo@parse"), Some(("Foo", "parse")));
        assert_eq!(
            split_companion("extract_resume@render_prompt"),
            Some(("extract_resume", "render_prompt"))
        );
    }

    #[test]
    fn test_split_companion_no_at() {
        assert_eq!(split_companion("extract_resume"), None);
        assert_eq!(split_companion("Foo"), None);
        assert_eq!(split_companion(""), None);
    }

    #[test]
    fn test_split_companion_at_stream_suffix() {
        assert_eq!(split_companion("Resume@stream"), Some(("Resume", "stream")));
    }

    #[test]
    fn test_name_from_qtn_preserves_full_path() {
        let mut db = ProjectDatabase::new();
        let root = db.workspace(Path::new("/tmp/symbol_pool_qtn_path"));
        let qtn = DeclName::in_root(root, vec![Name::new("foo")], Name::new("Sentiment"));
        let cg_name = name_from_qtn(&db, root, &qtn);
        assert_eq!(cg_name.package().as_str(), "user");
        assert_eq!(
            cg_name.namespace(),
            &vec![Name::new("foo")],
            "namespace_path mismatch: {:?}",
            cg_name.namespace(),
        );
        assert_eq!(cg_name.name().as_str(), "Sentiment");
    }

    // ── Integration tests using ProjectDatabase ─────────────────────────────

    /// Verifies that companions land in the pool as their own
    /// `Symbol::Function` entries keyed on the suffixed name. A BAML
    /// declarative function causes `@spec`, `@build_request`, `@render_prompt`,
    /// `@parse`, and `@stream` companion functions to be synthesized by the
    /// companion expander.
    #[test]
    fn test_companions_inserted_as_independent_pool_entries() {
        let root = Path::new("/tmp/bep030_companions");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            "class Resume { name string }\nfunction extract_resume(resume: string) -> Resume {\n    client: \"openai/gpt-4o\"\n    prompt: `extract resume from ${resume} ${ctx.output_format()}`\n}\n",
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        // Only the parent, spec, and stream functions cross into generated
        // host SDKs. The remaining companions stay internal BAML callables.
        for expected in [
            "extract_resume",
            "extract_resume@spec",
            "extract_resume@stream",
        ] {
            let key = pool
                .keys()
                .find(|k| k.name().as_str() == expected)
                .unwrap_or_else(|| panic!("{expected} must be in the pool"));
            assert!(
                matches!(pool.get(key), Some(cg::Symbol::Function(_))),
                "{expected} must be a Function symbol",
            );
        }
    }

    /// A builtin lowered at its call site has no function a host can call,
    /// so no SDK exports it; a sibling with a body is exported.
    #[test]
    fn builtins_lowered_at_the_call_site_are_not_exported() {
        let root = Path::new("/tmp/call_site_builtins");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let exported = |namespace: &str, name: &str| {
            pool.keys().any(|key| {
                key.name().as_str() == name
                    && matches!(key.namespace().as_slice(), [ns] if ns.as_str() == namespace)
            })
        };
        assert!(!exported("spawn", "__spawn"));
        assert!(exported("future", "race"));
        // An ordinary function with a trusted body, not a call-site builtin.
        assert!(exported("future", "__await_any"));
    }

    /// Nothing in `baml.sync` is callable from a host SDK, and its classes
    /// reach hosts as opaque handles with no methods.
    #[test]
    fn sync_has_no_host_operations() {
        let root = Path::new("/tmp/sync_host_surface");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            "class Counter {\n    n int\n}\n",
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let in_sync = |name: &cg::Name| {
            name.package().as_str() == "baml"
                && name.namespace().iter().map(Name::as_str).eq(["sync"])
        };
        for (name, symbol) in &pool {
            if !in_sync(name) {
                continue;
            }
            match symbol {
                cg::Symbol::Class(class) => assert!(
                    class.static_methods.is_empty() && class.instance_methods.is_empty(),
                    "{name} must reach hosts without methods",
                ),
                cg::Symbol::Function(_) => panic!("{name} must not reach hosts"),
                _ => {}
            }
        }
    }

    /// The unit type reaches generators as `Null` however it is spelled, so a
    /// generator's "returns nothing" form agrees with the checker's shorthand
    /// rules: through an alias, a redundant union, or an uninhabited member.
    #[test]
    fn unit_equivalent_types_reach_generators_as_null() {
        let root = Path::new("/tmp/unit_equivalent_codegen");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r##"
type Nothing = null
type NothingAgain = Nothing

function via_alias() -> Nothing { null }
function via_alias_chain() -> NothingAgain { null }
function via_union() -> null | null { null }
function via_never() -> never | null { null }
function optional_int() -> int? { null }
function callback(cb: (x: int) -> Nothing throws never) -> null { null }
"##,
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let function = |name: &str| {
            let key = pool
                .keys()
                .find(|key| key.name().as_str() == name)
                .unwrap_or_else(|| panic!("{name} must be in the pool"));
            match pool.get(key) {
                Some(cg::Symbol::Function(function)) => function,
                _ => panic!("{name} must be a function"),
            }
        };
        for name in ["via_alias", "via_alias_chain", "via_union", "via_never"] {
            assert_eq!(function(name).return_type, cg::Ty::Null, "{name}");
        }
        assert!(!function("optional_int").return_type.is_unit());
        let cg::Ty::Function { ret, .. } = &function("callback").arguments[0].ty else {
            panic!("callback must take a function");
        };
        assert_eq!(**ret, cg::Ty::Null);
    }

    #[test]
    fn test_llm_functions_hide_the_injected_client_argument() {
        let root = Path::new("/tmp/llm_default_client_arg");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r##"
class Resume { name string }

function extract_resume(resume: string) -> Resume {
  client: "openai/gpt-4o"
  prompt: `extract resume from ${resume} ${ctx.output_format()}`
}
"##,
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        // The compiler injects `client: ai.Client? = null` and
        // `on_event: ((ai.events.Event) -> void)? = null` onto the LLM
        // function. `ai.Client` is an interface, which no target language can
        // represent — leaving it in the pool made every generator classify
        // the function as unsupported and drop it entirely. `on_event` is a
        // representable function type and IS part of the SDK surface, on the
        // function and its `@stream` companion only.
        for (bare, expected) in [
            ("extract_resume", &["resume", "on_event"][..]),
            ("extract_resume@spec", &["resume"][..]),
            ("extract_resume@stream", &["resume", "on_event"][..]),
        ] {
            let key = cg::Name::new(Name::new("user"), vec![], Name::new(bare));
            let Some(cg::Symbol::Function(func)) = pool.get(&key) else {
                panic!("missing function {bare}");
            };
            let arg_names: Vec<&str> = func.arguments.iter().map(|a| a.name.as_str()).collect();
            assert_eq!(arg_names, expected, "arguments for {bare}");
        }
    }

    #[test]
    fn test_llm_class_method_companions_hide_spec_and_injected_client() {
        let root = Path::new("/tmp/llm_class_method_companions");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r##"
class Extractor {
  function extract(self, text: string, suffix: string = "!") -> string {
    client: "openai/gpt-4o"
    prompt: `Extract ${text}${suffix} ${ctx.output_format()}`
  }
  function summarize(text: string, suffix: string = "!") -> string {
    client: "openai/gpt-4o"
    prompt: `Summarize ${text}${suffix} ${ctx.output_format()}`
  }
}
"##,
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let key = cg::Name::new(Name::new("user"), vec![], Name::new("Extractor"));
        let Some(cg::Symbol::Class(class)) = pool.get(&key) else {
            panic!("Extractor must be a Class");
        };

        let find_method = |name: &str| {
            class
                .instance_methods
                .iter()
                .chain(class.static_methods.iter())
                .find(|method| method.name.as_str() == name)
                .unwrap_or_else(|| panic!("missing class method {name}"))
        };

        assert!(
            class
                .instance_methods
                .iter()
                .any(|method| method.name.as_str() == "extract@stream")
        );
        assert!(
            class
                .static_methods
                .iter()
                .any(|method| method.name.as_str() == "summarize@stream")
        );

        for name in ["extract", "extract@spec"] {
            let method = find_method(name);
            assert!(
                method
                    .arguments
                    .iter()
                    .all(|arg| arg.name.as_str() != "client"),
                "injected client leaked into {name}: {:?}",
                method
                    .arguments
                    .iter()
                    .map(|arg| arg.name.as_str())
                    .collect::<Vec<_>>()
            );
        }
        assert!(
            class
                .instance_methods
                .iter()
                .chain(class.static_methods.iter())
                .all(|method| !method.name.as_str().contains("$spec")),
            "$spec must not appear in class SDK methods"
        );

        let expected = [
            ("extract", vec!["text", "suffix", "on_event"]),
            ("extract@spec", vec!["text", "suffix"]),
            ("extract@stream", vec!["text", "suffix", "on_event"]),
            ("summarize", vec!["text", "suffix", "on_event"]),
            ("summarize@spec", vec!["text", "suffix"]),
            ("summarize@stream", vec!["text", "suffix", "on_event"]),
        ];
        for (name, expected_args) in expected {
            let actual: Vec<&str> = find_method(name)
                .arguments
                .iter()
                .map(|arg| arg.name.as_str())
                .collect();
            assert_eq!(actual, expected_args, "arguments for {name}");
        }
    }

    #[test]
    fn test_user_on_event_params_are_never_marked_injected() {
        // A user may name a parameter `on_event`; only the compiler-injected
        // listener (function typed, on an LLM function or real companion)
        // carries provenance.
        let root = Path::new("/tmp/user_on_event_params");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r##"
function Notify(on_event: string) -> string {
  on_event
}

function Watch(on_event: ((string) -> void throws never)? = null) -> string {
  let _ = on_event;
  "ok"
}
"##,
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        for bare in ["Notify", "Watch"] {
            let key = cg::Name::new(Name::new("user"), vec![], Name::new(bare));
            let Some(cg::Symbol::Function(func)) = pool.get(&key) else {
                panic!("missing function {bare}");
            };
            let arg = func
                .arguments
                .iter()
                .find(|a| a.name.as_str() == "on_event")
                .unwrap_or_else(|| panic!("{bare} lost its user on_event parameter"));
            assert!(
                !arg.injected,
                "user-declared on_event on {bare} must not carry injected provenance"
            );
        }
    }

    #[test]
    fn test_llm_function_user_client_param_is_compiler_error() {
        let root = Path::new("/tmp/llm_reserved_client_arg");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r##"
const GPT4 = openai.ResponsesClient.new(model = "gpt-4o", api_key = "test");

function extract(client: string, text: string) -> string {
  client: GPT4
  prompt: `${text}`
}
"##,
        );

        let diagnostics = workspace_diagnostics(&db);
        assert!(
            diagnostics.iter().any(|diag| {
                diag.message
                    .contains("cannot declare a parameter named `client`")
                    && diag
                        .message
                        .contains("reserved for the compiler-injected LLM client override")
            }),
            "expected reserved `client` compiler error, got: {diagnostics:#?}"
        );
    }

    /// Smoke test: `///` on classes / fields / enums / variants must reach the
    /// `SymbolPool`. Pre-existing failure mode here was that the symbol pool
    /// was built but every `docstring` was `None` despite the AST carrying
    /// it — hence the codegen produced bodies with no `"""…"""`.
    #[test]
    fn test_doc_comments_reach_symbol_pool() {
        let root = Path::new("/tmp/docstrings_repro");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            "/// A document with a title.\nclass Doc {\n  /// Title shown in lists.\n  title string\n}\n\n/// Sentiment labels.\nenum Sentiment {\n  /// Smiling face.\n  HAPPY\n  SAD\n}\n",
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        let doc_key = pool
            .keys()
            .find(|k| k.name().as_str() == "Doc")
            .expect("Doc class missing from pool");
        let cg::Symbol::Class(doc) = &pool[doc_key] else {
            panic!("Doc must be a Class");
        };
        assert_eq!(
            doc.docstring.as_deref(),
            Some("A document with a title."),
            "class /// must reach pool",
        );
        let title = doc
            .properties
            .iter()
            .find(|p| p.name.as_str() == "title")
            .expect("title field missing");
        assert_eq!(
            title.docstring.as_deref(),
            Some("Title shown in lists."),
            "field /// must reach pool",
        );

        let enum_key = pool
            .keys()
            .find(|k| k.name().as_str() == "Sentiment")
            .expect("Sentiment enum missing");
        let cg::Symbol::Enum(en) = &pool[enum_key] else {
            panic!("Sentiment must be an Enum");
        };
        assert_eq!(
            en.docstring.as_deref(),
            Some("Sentiment labels."),
            "enum /// must reach pool",
        );
        let happy = en
            .variants
            .iter()
            .find(|v| v.name.as_str() == "HAPPY")
            .expect("HAPPY variant missing");
        assert_eq!(
            happy.docstring.as_deref(),
            Some("Smiling face."),
            "variant /// must reach pool",
        );
    }

    /// 32d: the inferred throws contract (`callable_throws`) must reach the
    /// `SymbolPool` as `Function.throws`. Covers both a declared union clause
    /// and a no-clause-but-throwing body (the inferred-contract case — the
    /// whole reason for sourcing from `callable_throws`, not the syntactic
    /// clause).
    #[test]
    fn test_throws_reaches_symbol_pool() {
        fn walk(ty: &cg::Ty, out: &mut Vec<String>) {
            match ty {
                cg::Ty::Class(n, _) | cg::Ty::Enum(n) | cg::Ty::TypeAlias(n) => {
                    out.push(n.name().as_str().to_string());
                }
                cg::Ty::Union(ms) => ms.iter().for_each(|m| walk(m, out)),
                _ => {}
            }
        }

        let root = Path::new("/tmp/throws_repro");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            concat!(
                "class E1 { message string }\n",
                "class E2 { code int }\n\n",
                "function f() -> int throws E1 | E2 {\n",
                "  throw E1 { message: \"x\" }\n",
                "}\n\n",
                "function g() -> int {\n",
                "  throw E1 { message: \"y\" }\n",
                "}\n",
            ),
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        let throws_names = |fn_name: &str| -> Vec<String> {
            let key = pool
                .keys()
                .find(|k| k.name().as_str() == fn_name)
                .unwrap_or_else(|| panic!("{fn_name} missing from pool"));
            let cg::Symbol::Function(f) = &pool[key] else {
                panic!("{fn_name} must be a Function");
            };
            let mut out = Vec::new();
            if let Some(t) = &f.throws {
                walk(t, &mut out);
            }
            out
        };

        // Declared union throws → both names, in declaration order.
        assert_eq!(
            throws_names("f"),
            vec!["E1".to_string(), "E2".to_string()],
            "declared union throws must reach pool in order",
        );
        // No `throws` clause but a throwing body → the inferred contract still
        // surfaces E1.
        assert_eq!(
            throws_names("g"),
            vec!["E1".to_string()],
            "inferred throws (no clause) must reach pool",
        );
    }

    #[test]
    fn test_function_defaults_populate_codegen_metadata() {
        fn alloc_default(
            defaults: &mut ast::FunctionDefaults,
            function: LocalItemId<FunctionMarker>,
            expr: ast::Expr,
        ) -> baml_compiler2_hir::item_tree::DefaultExprRef {
            let expr = ast::DefaultExprId::new(defaults.exprs.exprs.alloc(expr));
            baml_compiler2_hir::item_tree::DefaultExprRef { function, expr }
        }

        let function = LocalItemId::<FunctionMarker>::new(1, 0);
        let mut defaults = ast::FunctionDefaults::empty();

        let literal_int = alloc_default(
            &mut defaults,
            function,
            ast::Expr::Literal(ast::Literal::Int(10)),
        );
        let callee = defaults
            .exprs
            .exprs
            .alloc(ast::Expr::Path(baml_base::Path::bare(Name::new(
                "default_filter",
            ))));
        let expression = alloc_default(
            &mut defaults,
            function,
            ast::Expr::Call {
                callee,
                args: Vec::new(),
                type_args: Vec::new(),
            },
        );
        let empty_list = alloc_default(
            &mut defaults,
            function,
            ast::Expr::Array {
                elements: Vec::new(),
            },
        );
        let nullable_null = alloc_default(&mut defaults, function, ast::Expr::Null);

        assert_eq!(lower_codegen_default(None, &defaults), None);
        assert_eq!(
            lower_codegen_default(Some(&literal_int), &defaults),
            Some(cg::FunctionArgumentDefault::Literal(
                cg::DefaultLiteral::Scalar(ast::Literal::Int(10))
            ))
        );
        assert_eq!(
            lower_codegen_default(Some(&expression), &defaults),
            Some(cg::FunctionArgumentDefault::Expression {
                source: Some("default_filter()".to_string())
            })
        );
        assert_eq!(
            lower_codegen_default(Some(&empty_list), &defaults),
            Some(cg::FunctionArgumentDefault::Literal(
                cg::DefaultLiteral::EmptyList
            ))
        );
        assert_eq!(
            lower_codegen_default(Some(&nullable_null), &defaults),
            Some(cg::FunctionArgumentDefault::Null)
        );
    }

    /// Verifies that user-package classes with static and instance methods
    /// land on the owning class as `static_methods` / `instance_methods`,
    /// the receiver is dropped from instance-method `arguments`, and free
    /// functions on the same file route through the standard pool entry.
    #[test]
    fn test_user_class_methods_attach_to_class() {
        let root = Path::new("/tmp/12b_user_methods");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            "class Counter {\n  count int\n  function bump(self, by: int) -> int { self.count + by }\n  function zero() -> int { 0 }\n}\n",
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        let key = pool
            .keys()
            .find(|k| k.name().as_str() == "Counter")
            .expect("Counter class missing from pool");
        let Some(cg::Symbol::Class(class)) = pool.get(key) else {
            panic!("Counter must be a Class");
        };

        let static_names: Vec<&str> = class
            .static_methods
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        let instance_names: Vec<&str> = class
            .instance_methods
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(static_names, vec!["zero"], "static methods mismatch");
        assert_eq!(instance_names, vec!["bump"], "instance methods mismatch");

        // Instance method's `arguments` excludes the `self` receiver — it's
        // a Python convention prepended at render time.
        let bump = &class.instance_methods[0];
        let bump_args: Vec<&str> = bump.arguments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(bump_args, vec!["by"], "self should not be in arguments");
    }

    /// `Self` must be resolved by the compiler-owned type lowering before any
    /// host generator sees the signature. This pins bare and nested positions
    /// for both instance and static class methods.
    #[test]
    fn test_class_method_self_lowers_to_owning_codegen_class() {
        let root = Path::new("/tmp/12c_method_self");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r#"
class Mirror {
  value string
  function clone(self, other: Self?) -> map<string, Self> { {"value": self} }
  function pick(self, value: Self | int) -> Self | string { self }
  function wrap(value: Self[]) -> Self { value[0] }
}

class GenericMirror<T> {
  value T
  function nested(self, other: Self?) -> map<string, Self[]> { {"value": [self]} }
  function identity(value: Self) -> Self { value }
}
"#,
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let (owner, class) = pool
            .iter()
            .find_map(|(name, symbol)| match symbol {
                cg::Symbol::Class(class) if name.name().as_str() == "Mirror" => Some((name, class)),
                _ => None,
            })
            .expect("Mirror class missing from pool");

        let clone = class
            .instance_methods
            .iter()
            .find(|method| method.name.as_str() == "clone")
            .expect("clone instance method missing");
        assert!(matches!(
            &clone.arguments[0].ty,
            cg::Ty::Union(members)
                if members.iter().any(|ty| matches!(ty, cg::Ty::Class(name, args) if name == owner && args.is_empty()))
                    && members.iter().any(|ty| matches!(ty, cg::Ty::Null))
        ));
        assert!(matches!(
            &clone.return_type,
            cg::Ty::Map { key, value, .. }
                if matches!(key.as_ref(), cg::Ty::String)
                    && matches!(value.as_ref(), cg::Ty::Class(name, args) if name == owner && args.is_empty())
        ));

        let pick = class
            .instance_methods
            .iter()
            .find(|method| method.name.as_str() == "pick")
            .expect("pick instance method missing");
        assert!(matches!(
            &pick.arguments[0].ty,
            cg::Ty::Union(members)
                if members.iter().any(|ty| matches!(ty, cg::Ty::Class(name, args) if name == owner && args.is_empty()))
                    && members.iter().any(|ty| matches!(ty, cg::Ty::Int))
        ));
        assert!(matches!(
            &pick.return_type,
            cg::Ty::Union(members)
                if members.iter().any(|ty| matches!(ty, cg::Ty::Class(name, args) if name == owner && args.is_empty()))
                    && members.iter().any(|ty| matches!(ty, cg::Ty::String))
        ));

        let wrap = class
            .static_methods
            .iter()
            .find(|method| method.name.as_str() == "wrap")
            .expect("wrap static method missing");
        assert!(matches!(
            &wrap.arguments[0].ty,
            cg::Ty::List(inner)
                if matches!(inner.as_ref(), cg::Ty::Class(name, args) if name == owner && args.is_empty())
        ));
        assert!(matches!(
            &wrap.return_type,
            cg::Ty::Class(name, args) if name == owner && args.is_empty()
        ));

        let (generic_owner, generic_class) = pool
            .iter()
            .find_map(|(name, symbol)| match symbol {
                cg::Symbol::Class(class) if name.name().as_str() == "GenericMirror" => {
                    Some((name, class))
                }
                _ => None,
            })
            .expect("GenericMirror class missing from pool");
        let nested = generic_class
            .instance_methods
            .iter()
            .find(|method| method.name.as_str() == "nested")
            .expect("nested generic instance method missing");
        let is_instantiated_self = |ty: &cg::Ty| {
            matches!(
                ty,
                cg::Ty::Class(name, args)
                    if name == generic_owner
                        && matches!(&**args, [cg::Ty::TypeVar(name)] if name.as_str() == "T")
            )
        };
        assert!(matches!(
            &nested.arguments[0].ty,
            cg::Ty::Union(members)
                if members.iter().any(&is_instantiated_self)
                    && members.iter().any(|ty| matches!(ty, cg::Ty::Null))
        ));
        assert!(matches!(
            &nested.return_type,
            cg::Ty::Map { key, value, .. }
                if matches!(key.as_ref(), cg::Ty::String)
                    && matches!(value.as_ref(), cg::Ty::List(inner) if is_instantiated_self(inner))
        ));

        let identity = generic_class
            .static_methods
            .iter()
            .find(|method| method.name.as_str() == "identity")
            .expect("identity generic static method missing");
        assert!(is_instantiated_self(&identity.arguments[0].ty));
        assert!(is_instantiated_self(&identity.return_type));
    }

    /// Verifies that a class in a namespaced folder gets `namespace_path` populated.
    /// A type alias resolves within its own package: two packages each
    /// declaring `Id` reach the pool with their own expansion, the caches
    /// keyed by the packages' identity and never by what they are labelled.
    #[test]
    fn type_aliases_resolve_per_package_identity() {
        use baml_db::{SourceRootKind, SourceRootSpec};
        let mut db = ProjectDatabase::new();
        let workspace = db.workspace(Path::new("/alias-identity"));
        db.file(
            "/alias-identity/main.baml",
            "type Id = int\nfunction tag(x: Id) -> Id throws never { x }\n",
        );
        let lib = db
            .add_source_root(SourceRootSpec::new("/lib", SourceRootKind::Dependency))
            .expect("an unnamed dependency root");
        db.add_dependency(
            workspace,
            baml_base::Dependency {
                name: Name::new("lib"),
                root: lib,
            },
        )
        .expect("the workspace depends on it as `lib`");
        db.file(
            "/lib/main.baml",
            "type Id = string\nfunction tag(x: Id) -> Id throws never { x }\n",
        );

        let pool = build_symbol_pool(&db, workspace);
        let id = |package: &str| {
            let key = pool
                .keys()
                .find(|key| key.name().as_str() == "Id" && key.package().as_str() == package)
                .unwrap_or_else(|| panic!("`{package}.Id` must be in the pool"));
            match pool.get(key) {
                Some(cg::Symbol::TypeAlias(alias)) => alias.resolves_to.clone(),
                _ => panic!("`{package}.Id` must be a type alias"),
            }
        };
        assert_eq!(id("user"), cg::Ty::Int);
        assert_eq!(id("lib"), cg::Ty::String);
    }

    /// A file in the `ns_foo` subdirectory should produce a class with
    /// `namespace_path == ["foo"]` and `pkg == "user"`.
    #[test]
    fn test_namespaced_class_has_path() {
        let root = Path::new("/tmp/bep030_ns_path");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("ns_foo").join("sentiment.baml").as_path(),
            "class Sentiment { label string }\n",
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        let sentiment_key = pool.keys().find(|k| k.name().as_str() == "Sentiment");
        assert!(sentiment_key.is_some(), "Sentiment must be in the pool");

        let key = sentiment_key.unwrap();
        assert_eq!(key.package().as_str(), "user", "pkg mismatch: {key:?}");
        assert_eq!(
            key.namespace(),
            &vec![Name::new("foo")],
            "namespace_path mismatch: {:?}",
            key.namespace(),
        );
    }

    /// Pure-expression functions (no `llm` declarative meta) must reach the
    /// pool as `Symbol::Function` entries so Python codegen emits a factory
    /// binding for them. Regression for 18b §2 / 18c2: a non-LLM,
    /// non-internal parent function used to be filtered out, leaving the
    /// only emission path through synthetic class-field workarounds.
    #[test]
    fn test_pure_expression_function_reaches_pool() {
        let root = Path::new("/tmp/18c2_pure_expression_function");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            "function return_int() -> int { 42 }\n",
        );

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        let key = pool
            .keys()
            .find(|k| k.name().as_str() == "return_int")
            .expect("return_int must be in the pool");
        assert!(
            matches!(pool.get(key), Some(cg::Symbol::Function(_))),
            "return_int must be a Function symbol",
        );
    }

    #[test]
    fn test_interface_and_implements_methods_do_not_reach_free_function_pool() {
        let root = Path::new("/tmp/interface_methods_not_free_codegen_functions");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r#"
interface Callable {
  function run(self) -> int throws never { 1 }
}

class Box {
  implements Callable {}
}

implements Callable for int {
  function run(self) -> int throws never { self }
}

function top() -> int { 0 }
"#,
        );

        let diagnostics = workspace_diagnostics(&db);
        assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

        assert!(
            !pool
                .keys()
                .any(|k| k.name().as_str() == "run" && k.namespace().is_empty()),
            "interface/default-impl methods must not become free SDK functions"
        );
        let key = pool
            .keys()
            .find(|k| k.name().as_str() == "top")
            .expect("top must be in the pool");
        assert!(
            matches!(pool.get(key), Some(cg::Symbol::Function(_))),
            "ordinary free functions should still reach the pool"
        );
    }

    #[test]
    fn test_interface_typed_sdk_boundaries_preserve_compiler_type() {
        let root = Path::new("/tmp/interface_typed_sdk_boundaries_are_opaque");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r#"
interface Marker {}

class Box {
  implements Marker {}
}

function passthrough(x: Marker) -> Marker { x }
"#,
        );

        let diagnostics = workspace_diagnostics(&db);
        assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let key = pool
            .keys()
            .find(|k| k.name().as_str() == "passthrough")
            .expect("passthrough must be in the pool");
        let Some(cg::Symbol::Function(function)) = pool.get(key) else {
            panic!("passthrough must be a function");
        };

        for ty in [&function.arguments[0].ty, &function.return_type] {
            assert!(
                matches!(ty, cg::Ty::Interface(name, generics, associated)
                    if name.name().as_str() == "Marker"
                        && generics.is_empty()
                        && associated.is_empty()),
                "interface identity should survive in shared codegen IR: {ty:?}"
            );
        }
    }

    #[test]
    fn aliases_keep_identity_chains_and_canonical_targets_in_codegen() {
        let root = Path::new("/tmp/codegen_alias_identity");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("main.baml").as_path(),
            r#"
type Text = string
type TextChain = Text
type MaybeText = null | TextChain | null
type Rec = int | Rec[]

class Holder {
  direct Text
  chain TextChain
  maybe MaybeText
  nested MaybeText[]
  mapped map<string, TextChain[]>
}

function normalize(value: null | string | null) -> null | string | null { value }
"#,
        );

        let diagnostics = workspace_diagnostics(&db);
        assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let name = |name: &str| cg::Name::new(Name::new("user"), vec![], Name::new(name));
        let text = name("Text");
        let text_chain = name("TextChain");
        let maybe_text = name("MaybeText");
        let rec = name("Rec");

        let cg::Symbol::TypeAlias(text_decl) = &pool[&text] else {
            panic!("Text must be an alias")
        };
        assert_eq!(text_decl.resolves_to, cg::Ty::String);

        let cg::Symbol::TypeAlias(chain_decl) = &pool[&text_chain] else {
            panic!("TextChain must be an alias")
        };
        assert_eq!(chain_decl.resolves_to, codegen_alias(text.clone()));

        let cg::Symbol::TypeAlias(maybe_decl) = &pool[&maybe_text] else {
            panic!("MaybeText must be an alias")
        };
        assert_eq!(
            maybe_decl.resolves_to,
            codegen_union(vec![codegen_alias(text_chain.clone()), cg::Ty::Null])
        );

        let cg::Symbol::TypeAlias(rec_decl) = &pool[&rec] else {
            panic!("Rec must be an alias")
        };
        assert!(rec_decl.recursive);
        assert_eq!(
            rec_decl.resolves_to,
            codegen_union(vec![cg::Ty::Int, codegen_list(codegen_alias(rec.clone())),])
        );

        let cg::Symbol::Class(holder) = &pool[&name("Holder")] else {
            panic!("Holder must be a class")
        };
        let property = |property_name: &str| {
            &holder
                .properties
                .iter()
                .find(|property| property.name.as_str() == property_name)
                .unwrap_or_else(|| panic!("missing Holder.{property_name}"))
                .ty
        };
        assert_eq!(property("direct"), &codegen_alias(text));
        assert_eq!(property("chain"), &codegen_alias(text_chain.clone()));
        assert_eq!(property("maybe"), &codegen_alias(maybe_text.clone()));
        assert_eq!(property("nested"), &codegen_list(codegen_alias(maybe_text)));
        assert_eq!(
            property("mapped"),
            &cg::Ty::Map {
                key: Box::new(cg::Ty::String),
                value: Box::new(codegen_list(codegen_alias(text_chain))),
            }
        );

        let cg::Symbol::Function(normalize) = &pool[&name("normalize")] else {
            panic!("normalize must be a function")
        };
        let nullable_string = codegen_union(vec![cg::Ty::String, cg::Ty::Null]);
        assert_eq!(normalize.arguments[0].ty, nullable_string);
        assert_eq!(normalize.return_type, nullable_string);
        cg::validate_symbol_pool_map_keys(&pool).expect("canonical alias map keys must validate");
    }

    #[test]
    fn aliased_map_keys_are_checked_through_resolved_targets() {
        let legal_root = Path::new("/tmp/codegen_legal_alias_map_key");
        let mut legal_db = ProjectDatabase::new();
        legal_db.workspace(legal_root);
        legal_db.file(
            legal_root.join("main.baml").as_path(),
            "type Key = \"first\" | \"second\"\ntype KeyChain = Key\nclass Lookup { values map<KeyChain, int> }\n",
        );
        let diagnostics = workspace_diagnostics(&legal_db);
        assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
        let legal_pool = build_symbol_pool(&legal_db, legal_db.workspace_root().unwrap());
        let lookup_name = cg::Name::new(Name::new("user"), vec![], Name::new("Lookup"));
        let key_chain = cg::Name::new(Name::new("user"), vec![], Name::new("KeyChain"));
        let cg::Symbol::Class(lookup) = &legal_pool[&lookup_name] else {
            panic!("Lookup must be a class")
        };
        assert_eq!(
            lookup.properties[0].ty,
            cg::Ty::Map {
                key: Box::new(codegen_alias(key_chain)),
                value: Box::new(cg::Ty::Int)
            }
        );
        cg::validate_symbol_pool_map_keys(&legal_pool)
            .expect("string-denoting alias key must validate");

        let illegal_root = Path::new("/tmp/codegen_illegal_alias_map_key");
        let mut illegal_db = ProjectDatabase::new();
        illegal_db.workspace(illegal_root);
        illegal_db.file(
            illegal_root.join("main.baml").as_path(),
            "type BadKey = int\nclass Lookup { values map<BadKey, string> }\n",
        );
        let diagnostics = workspace_diagnostics(&illegal_db);
        assert!(
            diagnostics.is_empty(),
            "the compiler must accept a hashable alias map key: {diagnostics:#?}"
        );
        let illegal_pool = build_symbol_pool(&illegal_db, illegal_db.workspace_root().unwrap());
        assert!(matches!(
            cg::validate_symbol_pool_map_keys(&illegal_pool),
            Err(cg::CodegenTypeError::InvalidMapKey(key))
                if matches!(key.as_ref(), cg::Ty::TypeAlias(..))
        ));
    }

    #[test]
    fn same_alias_name_in_different_namespaces_stays_qualified() {
        let root = Path::new("/tmp/codegen_namespaced_alias_identity");
        let mut db = ProjectDatabase::new();
        db.workspace(root);
        db.file(
            root.join("ns_left/types.baml").as_path(),
            "type Shared = string\nclass Left { value Shared }\n",
        );
        db.file(
            root.join("ns_right/types.baml").as_path(),
            "type Shared = int\nclass Right { value Shared }\n",
        );

        let diagnostics = workspace_diagnostics(&db);
        assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
        let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
        let qualified = |namespace: &str, name: &str| {
            cg::Name::new(
                Name::new("user"),
                vec![Name::new(namespace)],
                Name::new(name),
            )
        };
        let left_alias = qualified("left", "Shared");
        let right_alias = qualified("right", "Shared");
        assert_ne!(left_alias, right_alias);
        assert!(matches!(
            &pool[&left_alias],
            cg::Symbol::TypeAlias(alias)
                if alias.resolves_to == cg::Ty::String
        ));
        assert!(matches!(
            &pool[&right_alias],
            cg::Symbol::TypeAlias(alias)
                if alias.resolves_to == cg::Ty::Int
        ));

        for (class_name, alias_name) in [
            (qualified("left", "Left"), left_alias),
            (qualified("right", "Right"), right_alias),
        ] {
            let cg::Symbol::Class(class) = &pool[&class_name] else {
                panic!("{class_name} must be a class")
            };
            assert_eq!(class.properties[0].ty, codegen_alias(alias_name));
        }
    }
}
