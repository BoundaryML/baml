//! Canonical bridge export visibility planner (`Proposal 2c`).
//!
//! Computes the single [`BridgeExportPlan`] and shaped [`SymbolPool`] from a
//! program's `.bmeta` interfaces and `[bridge.<name>.export]` configuration:
//! - Root package declarations require `@baml.bridge.Export` (functions,
//!   methods, classes, enums).
//! - Interfaces and type aliases auto-export on reach (with `_`-prefixed
//!   non-recursive aliases inlined at use sites).
//! - Non-root packages require listing in `export_packages` (`"baml"` is always
//!   auto-appended); reached 3p classes default to `fields = false` unless
//!   tagged `@baml.bridge.Export(fields = true)`, 3p methods export iff tagged
//!   `@baml.bridge.Export` (silently omitted if referencing an unlisted 3p
//!   package), and 3p enums export normally.
//! - Resolves explicit SDK renames (`name > rename > rename_all`) and checks
//!   mutual exclusion, identifier validity, collisions, and Go capitalization.

use std::collections::{HashMap, HashSet, VecDeque};

use baml_base::{MediaKind, Name};
use baml_bcu::{BridgeExportAttrs, BridgeRenameCase, ExportedType, mir::FunctionOrigin};
use baml_sdkgen_types::{self as cg, Case, ClassCrossing, Symbol, SymbolPool};
use baml_type::{Package, WireName};

use crate::{PoolError, PoolPackage, Program, is_prelude_internal, raw_pool_from_bmeta};

#[derive(Debug, Clone, Default)]
pub struct BridgeExportOptions {
    /// Non-root packages configured in `[bridge.<name>.export].export_packages`.
    /// `"baml"` is always automatically appended.
    pub export_packages: Vec<String>,
    /// True for Go bridges: any explicit `name`/`rename`/`rename_all` producing
    /// a lowercase-initial identifier is a hard build error.
    pub require_uppercase_exports: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedClassLayout {
    /// Physical 0-based field slots in the runtime `ClassObject` corresponding
    /// to each exported field (in declaration order).
    pub field_slots: Vec<usize>,
    /// True iff all fields of the class are exported and it is not a `rust class`.
    pub constructible: bool,
    /// True iff the class crosses as an opaque handle (0 exported fields,
    /// non-generic, non-media — or `rust class`).
    pub opaque: bool,
}

/// Canonical identity of an exported `implements` specialization, preserving
/// both the `for_ty` pattern and `interface_args` (normalized to positional
/// type parameters `$T0`, `$T1`, ..., normalized media classes, and expanded
/// non-recursive type aliases) so distinct specializations such as
/// `C implements Into<int>` and `C implements Into<Secret>` never collide.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImplEdgeKey {
    pub class: cg::Name,
    pub interface: cg::Name,
    pub for_ty: cg::Ty,
    pub interface_args: Vec<cg::Ty>,
}

/// Canonical export set shared by both SDK codegen (`SymbolPool`) and the
/// native boundary manifest (`boundary_manifest` + `CompileRoots`).
#[derive(Debug, Clone, Default)]
pub struct BridgeExportPlan {
    pub exported_free_funcs: HashSet<cg::Name>,
    pub exported_methods: HashMap<cg::Name, HashSet<Name>>,
    pub exported_classes: HashMap<cg::Name, ExportedClassLayout>,
    pub exported_enums: HashSet<cg::Name>,
    pub exported_interfaces: HashSet<cg::Name>,
    pub exported_aliases: HashSet<cg::Name>,
    /// Surviving `(ExportedClass, ExportedInterface, for_ty, interface_args)`
    /// implementation edges.
    pub exported_impl_edges: HashSet<ImplEdgeKey>,
}

#[derive(Debug)]
pub struct BridgeExportResult {
    pub pool: SymbolPool,
    pub plan: BridgeExportPlan,
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum BridgeExportError {
    #[error(transparent)]
    Pool(#[from] PoolError),
    #[error(
        "no symbols are marked with `@baml.bridge.Export`; annotate the functions, classes, \
         and enums you want to export to host SDKs"
    )]
    NoExports,
    #[error("{}", .0.join("\n"))]
    Visibility(Vec<String>),
}

#[derive(Debug, Clone)]
struct ClassMeta {
    is_root: bool,
    is_rust_type: bool,
    crossing: ClassCrossing,
    total_fields: usize,
    generic_arity: usize,
    class_export: Option<BridgeExportAttrs>,
    field_names: Vec<Name>,
    field_exports: Vec<Option<BridgeExportAttrs>>,
    method_exports: HashMap<Name, BridgeExportAttrs>,
    generic_bounds: Vec<cg::Ty>,
    method_generic_bounds: HashMap<Name, Vec<cg::Ty>>,
}

#[derive(Debug, Clone)]
struct EnumMeta {
    is_root: bool,
    enum_export: Option<BridgeExportAttrs>,
    variants: Vec<Name>,
    variant_exports: Vec<Option<BridgeExportAttrs>>,
}

#[derive(Debug, Clone)]
struct InterfaceMeta {
    generic_bounds: Vec<cg::Ty>,
    method_generic_bounds: HashMap<Name, Vec<cg::Ty>>,
}

#[derive(Debug, Clone)]
struct FreeFuncMeta {
    export: Option<BridgeExportAttrs>,
    generic_bounds: Vec<cg::Ty>,
}

#[derive(Debug, Clone)]
struct RawMetaIndex {
    classes: HashMap<cg::Name, ClassMeta>,
    enums: HashMap<cg::Name, EnumMeta>,
    interfaces: HashMap<cg::Name, InterfaceMeta>,
    root_free_funcs: HashMap<cg::Name, FreeFuncMeta>,
    /// `(class_name, iface_name, method_name)` for root `implements` methods
    /// carrying `@baml.bridge.Export`.
    root_tagged_impl_methods: Vec<(cg::Name, cg::Name, Name)>,
    prelude_packages: HashSet<Package>,
}

pub fn pool_from_bmeta_for_bridge(
    packages: &[PoolPackage<'_>],
    root: usize,
    options: &BridgeExportOptions,
) -> Result<BridgeExportResult, BridgeExportError> {
    let (program, mut pool) = raw_pool_from_bmeta(packages, root)?;
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    // Phase 0: Validate `export_packages` & build allowed package set.
    let root_label = packages[root].label.as_str();
    let known_dep_packages: HashSet<String> = program
        .labels
        .iter()
        .enumerate()
        .filter(|&(idx, _)| idx != root)
        .filter_map(|(_, label)| match label {
            Package::Dep(name) => Some(name.to_string()),
            Package::Local => None,
        })
        .collect();

    let mut allowed_packages: HashSet<String> = HashSet::new();
    allowed_packages.insert("baml".to_string());
    for pkg in &options.export_packages {
        if pkg == root_label || pkg == "user" {
            errors.push(format!(
                "root package `{pkg}` cannot be listed in `[bridge.<name>.export].export_packages`; \
                 annotate root declarations with `@baml.bridge.Export` instead"
            ));
            continue;
        }
        if pkg == "baml" {
            // Idempotent no-op (`baml` is always auto-appended).
            continue;
        }
        if !known_dep_packages.contains(pkg) {
            errors.push(format!(
                "unknown package `{pkg}` in `[bridge.<name>.export].export_packages`"
            ));
            continue;
        }
        allowed_packages.insert(pkg.clone());
    }

    // Build metadata index across all packages.
    let meta = build_meta_index(&program, packages, root);

    // Phase 1: Validate root-package tags, orphan tags, field visibility, & renames.
    let mut root_exported_free_funcs: HashSet<cg::Name> = HashSet::new();
    let mut root_exported_classes: HashMap<cg::Name, ExportedClassLayout> = HashMap::new();
    let mut root_exported_enums: HashSet<cg::Name> = HashSet::new();
    let mut exported_methods: HashMap<cg::Name, HashSet<Name>> = HashMap::new();

    let mut explicit_symbol_names: HashMap<cg::Name, String> = HashMap::new();
    let mut explicit_field_names: HashMap<(cg::Name, Name), String> = HashMap::new();
    let mut explicit_method_names: HashMap<(cg::Name, Name), String> = HashMap::new();
    let mut explicit_variant_names: HashMap<(cg::Name, Name), String> = HashMap::new();

    // 1a. Root free functions.
    let mut sorted_root_fns: Vec<(&cg::Name, &FreeFuncMeta)> =
        meta.root_free_funcs.iter().collect();
    sorted_root_fns.sort_by_key(|(k, _)| *k);
    for (name, fmeta) in sorted_root_fns {
        if let Some(attrs) = &fmeta.export {
            if let Some(renamed) = validate_and_resolve_name(
                &format!("function `{name}`"),
                name.name().as_str(),
                attrs,
                None,
                options.require_uppercase_exports,
                &mut errors,
            ) {
                explicit_symbol_names.insert(name.clone(), renamed);
            }
            root_exported_free_funcs.insert(name.clone());
        }
    }

    // 1b. Root classes.
    let mut sorted_classes: Vec<(&cg::Name, &ClassMeta)> = meta.classes.iter().collect();
    sorted_classes.sort_by_key(|(k, _)| *k);
    for (name, cmeta) in &sorted_classes {
        if !cmeta.is_root {
            continue;
        }
        let Some(class_attrs) = &cmeta.class_export else {
            // Q4: orphan member tags on an unexported class -> hard error.
            for (fname, fexp) in cmeta.field_names.iter().zip(&cmeta.field_exports) {
                if fexp.is_some() {
                    errors.push(format!(
                        "`@baml.bridge.Export` on field `{name}.{fname}` requires \
                         `class {name}` to also have `@baml.bridge.Export`"
                    ));
                }
            }
            let mut mnames: Vec<&Name> = cmeta.method_exports.keys().collect();
            mnames.sort();
            for mname in mnames {
                errors.push(format!(
                    "`@baml.bridge.Export` on method `{name}.{mname}` requires \
                     `class {name}` to also have `@baml.bridge.Export`"
                ));
            }
            continue;
        };

        if let Some(renamed) = validate_and_resolve_name(
            &format!("class `{name}`"),
            name.name().as_str(),
            class_attrs,
            None,
            options.require_uppercase_exports,
            &mut errors,
        ) {
            explicit_symbol_names.insert((*name).clone(), renamed);
        }

        let effective_fields_default = class_attrs.fields.unwrap_or(true);
        let mut field_slots = Vec::new();
        for (idx, (fname, fexp)) in cmeta
            .field_names
            .iter()
            .zip(&cmeta.field_exports)
            .enumerate()
        {
            let visible = if let Some(fe) = fexp {
                let eff = fe.visible.unwrap_or(effective_fields_default);
                // Q3 warnings:
                if !eff && fe.visible.is_none() {
                    warnings.push(format!(
                        "field `{name}.{fname}` has `@baml.bridge.Export`, but `{name}` sets \
                         `fields = false` so `{fname}` is still hidden; add `visible = true` to export it"
                    ));
                }
                if fe.visible == Some(false) && (fe.name.is_some() || fe.rename.is_some()) {
                    warnings.push(format!(
                        "field `{name}.{fname}` sets `visible = false` alongside `name`/`rename`, \
                         which has no effect"
                    ));
                }
                if eff
                    && let Some(renamed) = validate_and_resolve_name(
                        &format!("field `{name}.{fname}`"),
                        fname.as_str(),
                        fe,
                        class_attrs.rename_all,
                        options.require_uppercase_exports,
                        &mut errors,
                    )
                {
                    explicit_field_names.insert(((*name).clone(), fname.clone()), renamed);
                }
                eff
            } else {
                if effective_fields_default
                    && let Some(renamed) = resolve_rename_all_only(
                        &format!("field `{name}.{fname}`"),
                        fname.as_str(),
                        class_attrs.rename_all,
                        options.require_uppercase_exports,
                        &mut errors,
                    )
                {
                    explicit_field_names.insert(((*name).clone(), fname.clone()), renamed);
                }
                effective_fields_default
            };
            if visible {
                field_slots.push(idx);
            }
        }

        let mut mnames: Vec<&Name> = cmeta.method_exports.keys().collect();
        mnames.sort();
        for mname in mnames {
            let mattrs = &cmeta.method_exports[mname];
            if let Some(renamed) = validate_and_resolve_name(
                &format!("method `{name}.{mname}`"),
                mname.as_str(),
                mattrs,
                None, // Q2: ClassTag.rename_all applies to fields only
                options.require_uppercase_exports,
                &mut errors,
            ) {
                explicit_method_names.insert(((*name).clone(), mname.clone()), renamed);
            }
            exported_methods
                .entry((*name).clone())
                .or_default()
                .insert(mname.clone());
        }

        let constructible = !cmeta.is_rust_type
            && !matches!(
                cmeta.crossing,
                ClassCrossing::Opaque | ClassCrossing::HostValue
            )
            && field_slots.len() == cmeta.total_fields
            && (cmeta.total_fields > 0 || effective_fields_default);
        let opaque = !matches!(
            cmeta.crossing,
            ClassCrossing::HostValue | ClassCrossing::Media(_)
        ) && (matches!(cmeta.crossing, ClassCrossing::Opaque)
            || cmeta.is_rust_type
            || (field_slots.is_empty()
                && cmeta.generic_arity == 0
                && (cmeta.total_fields > 0 || !effective_fields_default)));
        root_exported_classes.insert(
            (*name).clone(),
            ExportedClassLayout {
                field_slots,
                constructible,
                opaque,
            },
        );
    }

    // 1c. Root enums.
    let mut sorted_enums: Vec<(&cg::Name, &EnumMeta)> = meta.enums.iter().collect();
    sorted_enums.sort_by_key(|(k, _)| *k);
    for (name, emeta) in &sorted_enums {
        if !emeta.is_root {
            continue;
        }
        let Some(enum_attrs) = &emeta.enum_export else {
            // Q4: orphan VariantTag on an unexported enum -> hard error.
            for (vname, vexp) in emeta.variants.iter().zip(&emeta.variant_exports) {
                if vexp.is_some() {
                    errors.push(format!(
                        "`@baml.bridge.Export` on variant `{name}.{vname}` requires \
                         `enum {name}` to also have `@baml.bridge.Export`"
                    ));
                }
            }
            continue;
        };

        if let Some(renamed) = validate_and_resolve_name(
            &format!("enum `{name}`"),
            name.name().as_str(),
            enum_attrs,
            None,
            options.require_uppercase_exports,
            &mut errors,
        ) {
            explicit_symbol_names.insert((*name).clone(), renamed);
        }

        for (vname, vexp) in emeta.variants.iter().zip(&emeta.variant_exports) {
            if let Some(ve) = vexp {
                if let Some(renamed) = validate_and_resolve_name(
                    &format!("variant `{name}.{vname}`"),
                    vname.as_str(),
                    ve,
                    enum_attrs.rename_all,
                    options.require_uppercase_exports,
                    &mut errors,
                ) {
                    explicit_variant_names.insert(((*name).clone(), vname.clone()), renamed);
                }
            } else if let Some(renamed) = resolve_rename_all_only(
                &format!("variant `{name}.{vname}`"),
                vname.as_str(),
                enum_attrs.rename_all,
                options.require_uppercase_exports,
                &mut errors,
            ) {
                explicit_variant_names.insert(((*name).clone(), vname.clone()), renamed);
            }
        }
        root_exported_enums.insert((*name).clone());
    }

    // 1d. Empty export set check (Q12).
    if errors.is_empty()
        && root_exported_free_funcs.is_empty()
        && root_exported_classes.is_empty()
        && root_exported_enums.is_empty()
        && meta.root_tagged_impl_methods.is_empty()
    {
        return Err(BridgeExportError::NoExports);
    }

    // Phase 2: Transitive visibility closure worklist.
    let mut exported_classes: HashMap<cg::Name, ExportedClassLayout> =
        root_exported_classes.clone();
    let mut exported_enums: HashSet<cg::Name> = root_exported_enums.clone();
    let mut exported_interfaces: HashSet<cg::Name> = HashSet::new();
    let mut exported_aliases: HashSet<cg::Name> = HashSet::new();
    let mut inlined_aliases: HashSet<cg::Name> = HashSet::new();

    let mut visited_work: HashSet<(u8, cg::Name)> = HashSet::new();
    let mut queue: VecDeque<(WorkItem, String)> = VecDeque::new();

    let enqueue = |queue: &mut VecDeque<(WorkItem, String)>,
                   visited: &mut HashSet<(u8, cg::Name)>,
                   item: WorkItem,
                   prov: String| {
        let key = match &item {
            WorkItem::FreeFunc(n) => (0, n.clone()),
            WorkItem::Class(n) => (1, n.clone()),
            WorkItem::Interface(n) => (2, n.clone()),
            WorkItem::Alias(n) => (3, n.clone()),
        };
        if visited.insert(key) {
            queue.push_back((item, prov));
        }
    };

    let mut sorted_root_fn_names: Vec<cg::Name> =
        root_exported_free_funcs.iter().cloned().collect();
    sorted_root_fn_names.sort();
    for fname in &sorted_root_fn_names {
        enqueue(
            &mut queue,
            &mut visited_work,
            WorkItem::FreeFunc(fname.clone()),
            format!("exported function `{fname}`"),
        );
    }
    let mut sorted_root_cls_names: Vec<cg::Name> = root_exported_classes.keys().cloned().collect();
    sorted_root_cls_names.sort();
    for cname in &sorted_root_cls_names {
        enqueue(
            &mut queue,
            &mut visited_work,
            WorkItem::Class(cname.clone()),
            format!("exported class `{cname}`"),
        );
    }

    let mut ctx = ClosureCtx {
        pool: &pool,
        meta: &meta,
        allowed_packages: &allowed_packages,
        require_uppercase_exports: options.require_uppercase_exports,
        root_exported_classes: &root_exported_classes,
        root_exported_enums: &root_exported_enums,
        exported_classes: &mut exported_classes,
        exported_enums: &mut exported_enums,
        exported_interfaces: &mut exported_interfaces,
        exported_aliases: &mut exported_aliases,
        inlined_aliases: &mut inlined_aliases,
        exported_methods: &mut exported_methods,
        explicit_symbol_names: &mut explicit_symbol_names,
        explicit_field_names: &mut explicit_field_names,
        explicit_method_names: &mut explicit_method_names,
        explicit_variant_names: &mut explicit_variant_names,
        visited_work: &mut visited_work,
        queue: &mut queue,
        errors: &mut errors,
    };

    while let Some((item, prov)) = ctx.queue.pop_front() {
        match item {
            WorkItem::FreeFunc(fname) => {
                if let Some(Symbol::Function(func)) = ctx.pool.get(&fname) {
                    ctx.visit_function(func, &prov);
                }
                if let Some(fmeta) = ctx.meta.root_free_funcs.get(&fname) {
                    for bound in &fmeta.generic_bounds {
                        ctx.visit_ty(bound, &format!("{prov} -> generic bound"));
                    }
                }
            }
            WorkItem::Class(cname) => {
                let layout = ctx.exported_classes.get(&cname).cloned();
                let cmeta = ctx.meta.classes.get(&cname).cloned();
                if let (Some(layout), Some(Symbol::Class(cls))) = (layout, ctx.pool.get(&cname)) {
                    if let Some(cm) = &cmeta {
                        for bound in &cm.generic_bounds {
                            ctx.visit_ty(bound, &format!("{prov} -> generic bound"));
                        }
                    }
                    // Visit only effectively visible fields.
                    for &slot in &layout.field_slots {
                        if let Some(prop) = cls.properties.get(slot) {
                            ctx.visit_ty(&prop.ty, &format!("{prov} -> field `{}`", prop.name));
                        }
                    }
                    // Visit exported own methods and their generic bounds.
                    if let Some(mset) = ctx.exported_methods.get(&cname).cloned() {
                        for method in cls.static_methods.iter().chain(&cls.instance_methods) {
                            if mset.contains(&method.name) {
                                let mprov = format!("{prov} -> method `{}`", method.name);
                                ctx.visit_function(method, &mprov);
                                if let Some(bounds) = cmeta
                                    .as_ref()
                                    .and_then(|cm| cm.method_generic_bounds.get(&method.name))
                                {
                                    for bound in bounds {
                                        ctx.visit_ty(bound, &format!("{mprov} -> generic bound"));
                                    }
                                }
                            }
                        }
                    }
                    // Auto-export non-internal interfaces implemented by an
                    // exported class whenever the interface (and this impl's
                    // type args / associated types) can be exported without
                    // referencing unexported root classes or unlisted packages.
                    let mut impl_ifaces: Vec<(cg::Name, Vec<cg::Ty>, Vec<cg::Ty>)> = Vec::new();
                    for (iname, sym) in ctx.pool {
                        if let Symbol::Interface(iface) = sym {
                            for imp in &iface.implementations {
                                if let cg::Ty::Class(impl_cls, _) = &imp.for_ty
                                    && impl_cls == &cname
                                {
                                    impl_ifaces.push((
                                        iname.clone(),
                                        imp.interface_args.clone(),
                                        imp.associated_types
                                            .iter()
                                            .map(|(_, ty)| ty.clone())
                                            .collect(),
                                    ));
                                }
                            }
                        }
                    }
                    impl_ifaces.sort_by(|a, b| a.0.cmp(&b.0));
                    for (iname, iargs, iassoc) in impl_ifaces {
                        if iname.name().as_str().starts_with('_') {
                            continue;
                        }
                        if ctx.impl_interface_is_exportable(&iname, &iargs, &iassoc) {
                            ctx.visit_interface_head(&iname, &format!("{prov} -> implements"));
                            for arg in &iargs {
                                ctx.visit_ty(arg, &format!("{prov} -> implements `{iname}` arg"));
                            }
                            for aty in &iassoc {
                                ctx.visit_ty(
                                    aty,
                                    &format!("{prov} -> implements `{iname}` associated type"),
                                );
                            }
                        }
                    }
                }
            }
            WorkItem::Interface(iname) => {
                if let Some(imeta) = ctx.meta.interfaces.get(&iname) {
                    for bound in &imeta.generic_bounds {
                        ctx.visit_ty(bound, &format!("{prov} -> generic bound"));
                    }
                }
                if let Some(Symbol::Interface(iface)) = ctx.pool.get(&iname) {
                    for req in &iface.requires {
                        ctx.visit_interface_head(&req.name, &format!("{prov} -> requires"));
                        for arg in &req.args {
                            ctx.visit_ty(arg, &format!("{prov} -> requires `{}`", req.name));
                        }
                    }
                    for assoc in &iface.associated_types {
                        if let Some(bound) = &assoc.bound {
                            ctx.visit_interface_head(
                                &bound.name,
                                &format!("{prov} -> associated type `{}` bound", assoc.name),
                            );
                            for g in &bound.generics {
                                ctx.visit_ty(
                                    g,
                                    &format!("{prov} -> associated type `{}` bound", assoc.name),
                                );
                            }
                            for (_, aty) in &bound.associated_types {
                                ctx.visit_ty(
                                    aty,
                                    &format!("{prov} -> associated type `{}` bound", assoc.name),
                                );
                            }
                        }
                        if let Some(def) = &assoc.default {
                            ctx.visit_ty(
                                def,
                                &format!("{prov} -> associated type `{}` default", assoc.name),
                            );
                        }
                    }
                    for field in &iface.fields {
                        ctx.visit_ty(&field.ty, &format!("{prov} -> field `{}`", field.name));
                    }
                    for method in &iface.methods {
                        let mprov = format!("{prov} -> method `{}`", method.function.name);
                        ctx.visit_function(&method.function, &mprov);
                        if let Some(bounds) = ctx
                            .meta
                            .interfaces
                            .get(&iname)
                            .and_then(|im| im.method_generic_bounds.get(&method.function.name))
                        {
                            for bound in bounds {
                                ctx.visit_ty(bound, &format!("{mprov} -> generic bound"));
                            }
                        }
                    }
                }
            }
            WorkItem::Alias(aname) => {
                if let Some(Symbol::TypeAlias(alias)) = ctx.pool.get(&aname) {
                    ctx.visit_ty(&alias.resolves_to, &format!("{prov} -> alias `{aname}`"));
                }
            }
        }
    }

    // Phase 3: Reconcile `implements` edges (strip hidden implementors & 3-way leaks)
    // and check orphan `@baml.bridge.Export` inside `implements UnexportedInterface`.
    for (cls, iface, mname) in &meta.root_tagged_impl_methods {
        if !exported_interfaces.contains(iface) {
            errors.push(format!(
                "`@baml.bridge.Export` on impl method `{cls}.{mname}` cannot be exported \
                 because interface `{iface}` is not exported"
            ));
        }
    }

    // Snapshot non-recursive aliases so `ImplEdgeKey` normalization matches
    // MIR `ImplRule` (which expands non-recursive aliases).
    let non_rec_aliases: HashMap<cg::Name, cg::Ty> = pool
        .iter()
        .filter_map(|(name, sym)| match sym {
            Symbol::TypeAlias(alias) if !alias.recursive => {
                Some((name.clone(), alias.resolves_to.clone()))
            }
            _ => None,
        })
        .collect();

    let mut exported_impl_edges: HashSet<ImplEdgeKey> = HashSet::new();
    let exported_iface_list: Vec<cg::Name> = exported_interfaces.iter().cloned().collect();
    for iname in &exported_iface_list {
        if let Some(Symbol::Interface(iface)) = pool.get_mut(iname) {
            iface.implementations.retain(|imp| {
                let cg::Ty::Class(cls_name, _) = &imp.for_ty else {
                    return false;
                };
                if !exported_classes.contains_key(cls_name) {
                    return false;
                }
                // Check for 3-way leaks in interface type args & associated types.
                let args_ok = imp.interface_args.iter().all(|ty| {
                    ty_is_already_exportable(
                        ty,
                        &exported_classes,
                        &exported_enums,
                        &exported_interfaces,
                        &exported_aliases,
                        &inlined_aliases,
                    )
                });
                let assoc_ok = imp.associated_types.iter().all(|(_, ty)| {
                    ty_is_already_exportable(
                        ty,
                        &exported_classes,
                        &exported_enums,
                        &exported_interfaces,
                        &exported_aliases,
                        &inlined_aliases,
                    )
                });
                if args_ok && assoc_ok {
                    exported_impl_edges.insert(ImplEdgeKey {
                        class: cls_name.clone(),
                        interface: iname.clone(),
                        for_ty: normalize_impl_ty(
                            &imp.for_ty,
                            &imp.generic_params,
                            &non_rec_aliases,
                            &mut HashSet::new(),
                        ),
                        interface_args: imp
                            .interface_args
                            .iter()
                            .map(|arg| {
                                normalize_impl_ty(
                                    arg,
                                    &imp.generic_params,
                                    &non_rec_aliases,
                                    &mut HashSet::new(),
                                )
                            })
                            .collect(),
                    });
                    true
                } else {
                    false
                }
            });
        }
    }

    if !errors.is_empty() {
        return Err(BridgeExportError::Visibility(errors));
    }

    // Retain the runtime invocation-control facade classes expected by all
    // four SDKs' `BamlOptions` (`baml.spawn.CancelToken`, `trace.Options`,
    // `trace.ReservedSpan`). Inserted AFTER visibility closure so user
    // signatures referencing `trace.*` without `export_packages = ["trace"]`
    // are still rejected; `CancelToken` also keeps its `@baml.bridge.Export`
    // methods so host code can construct and cancel tokens.
    let cancel_token_name = cg::Name::qualified(
        Package::Dep(Name::new("baml")),
        vec![Name::new("spawn")],
        Name::new("CancelToken"),
    );
    if pool.contains_key(&cancel_token_name) {
        exported_classes
            .entry(cancel_token_name.clone())
            .or_insert(ExportedClassLayout {
                field_slots: Vec::new(),
                constructible: false,
                opaque: true,
            });
        if let Some(cmeta) = meta.classes.get(&cancel_token_name) {
            let entry = exported_methods.entry(cancel_token_name).or_default();
            for mname in cmeta.method_exports.keys() {
                entry.insert(mname.clone());
            }
        }
    }
    for trace_cls in ["Options", "ReservedSpan"] {
        let name = cg::Name::qualified(
            Package::Dep(Name::new("trace")),
            Vec::new(),
            Name::new(trace_cls),
        );
        if pool.contains_key(&name) {
            exported_classes.entry(name).or_insert(ExportedClassLayout {
                field_slots: Vec::new(),
                constructible: false,
                opaque: true,
            });
        }
    }

    // Phase 4: Build inlined-alias bodies, filter & shape `SymbolPool`,
    // check explicit rename collisions, and run `resolve_method_access`.
    let inlined_bodies: HashMap<cg::Name, cg::Ty> = inlined_aliases
        .iter()
        .filter_map(|name| match pool.get(name) {
            Some(Symbol::TypeAlias(a)) => Some((name.clone(), a.resolves_to.clone())),
            _ => None,
        })
        .collect();

    pool.retain(|name, sym| match sym {
        Symbol::Function(_) => root_exported_free_funcs.contains(name),
        Symbol::Class(_) => exported_classes.contains_key(name),
        Symbol::Enum(_) => exported_enums.contains(name),
        Symbol::Interface(_) => exported_interfaces.contains(name),
        Symbol::TypeAlias(_) => exported_aliases.contains(name),
    });

    for (name, sym) in &mut pool {
        match sym {
            Symbol::Function(func) => {
                inline_aliases_in_fn(func, &inlined_bodies);
                func.explicit_name = explicit_symbol_names.get(name).cloned();
            }
            Symbol::Class(cls) => {
                let layout = &exported_classes[name];
                let old_props = std::mem::take(&mut cls.properties);
                cls.properties = layout
                    .field_slots
                    .iter()
                    .filter_map(|&slot| old_props.get(slot).cloned())
                    .map(|mut prop| {
                        prop.ty = inline_aliases_in_ty(&prop.ty, &inlined_bodies, 0);
                        prop.explicit_name = explicit_field_names
                            .get(&(name.clone(), prop.name.clone()))
                            .cloned();
                        prop
                    })
                    .collect();
                cls.constructible = layout.constructible;
                cls.explicit_name = explicit_symbol_names.get(name).cloned();

                let allowed_methods = exported_methods.get(name);
                cls.static_methods
                    .retain(|m| allowed_methods.is_some_and(|set| set.contains(&m.name)));
                cls.instance_methods
                    .retain(|m| allowed_methods.is_some_and(|set| set.contains(&m.name)));
                for m in cls
                    .static_methods
                    .iter_mut()
                    .chain(&mut cls.instance_methods)
                {
                    inline_aliases_in_fn(m, &inlined_bodies);
                    m.explicit_name = explicit_method_names
                        .get(&(name.clone(), m.name.clone()))
                        .cloned();
                }
            }
            Symbol::Enum(enm) => {
                enm.explicit_name = explicit_symbol_names.get(name).cloned();
                for v in &mut enm.variants {
                    v.explicit_name = explicit_variant_names
                        .get(&(name.clone(), v.name.clone()))
                        .cloned();
                }
            }
            Symbol::Interface(iface) => {
                for req in &mut iface.requires {
                    for arg in &mut req.args {
                        *arg = inline_aliases_in_ty(arg, &inlined_bodies, 0);
                    }
                }
                for assoc in &mut iface.associated_types {
                    if let Some(bound) = &mut assoc.bound {
                        for g in &mut bound.generics {
                            *g = inline_aliases_in_ty(g, &inlined_bodies, 0);
                        }
                        for (_, ty) in &mut bound.associated_types {
                            *ty = inline_aliases_in_ty(ty, &inlined_bodies, 0);
                        }
                    }
                    if let Some(def) = &mut assoc.default {
                        *def = inline_aliases_in_ty(def, &inlined_bodies, 0);
                    }
                }
                for field in &mut iface.fields {
                    field.ty = inline_aliases_in_ty(&field.ty, &inlined_bodies, 0);
                }
                for method in &mut iface.methods {
                    inline_aliases_in_fn(&mut method.function, &inlined_bodies);
                }
                for imp in &mut iface.implementations {
                    imp.for_ty = inline_aliases_in_ty(&imp.for_ty, &inlined_bodies, 0);
                    for arg in &mut imp.interface_args {
                        *arg = inline_aliases_in_ty(arg, &inlined_bodies, 0);
                    }
                    for (_, ty) in &mut imp.associated_types {
                        *ty = inline_aliases_in_ty(ty, &inlined_bodies, 0);
                    }
                    for method in &mut imp.methods {
                        inline_aliases_in_fn(&mut method.function, &inlined_bodies);
                    }
                }
            }
            Symbol::TypeAlias(alias) => {
                alias.resolves_to = inline_aliases_in_ty(&alias.resolves_to, &inlined_bodies, 0);
            }
        }
    }

    // Check explicit rename collisions within each scope (Q1).
    check_explicit_rename_collisions(&pool, &mut errors);
    if !errors.is_empty() {
        return Err(BridgeExportError::Visibility(errors));
    }

    cg::resolve_method_access(&mut pool);

    let plan = BridgeExportPlan {
        exported_free_funcs: root_exported_free_funcs,
        exported_methods,
        exported_classes,
        exported_enums,
        exported_interfaces,
        exported_aliases,
        exported_impl_edges,
    };

    Ok(BridgeExportResult {
        pool,
        plan,
        warnings,
    })
}

struct ClosureCtx<'a> {
    pool: &'a SymbolPool,
    meta: &'a RawMetaIndex,
    allowed_packages: &'a HashSet<String>,
    require_uppercase_exports: bool,
    root_exported_classes: &'a HashMap<cg::Name, ExportedClassLayout>,
    root_exported_enums: &'a HashSet<cg::Name>,
    exported_classes: &'a mut HashMap<cg::Name, ExportedClassLayout>,
    exported_enums: &'a mut HashSet<cg::Name>,
    exported_interfaces: &'a mut HashSet<cg::Name>,
    exported_aliases: &'a mut HashSet<cg::Name>,
    inlined_aliases: &'a mut HashSet<cg::Name>,
    exported_methods: &'a mut HashMap<cg::Name, HashSet<Name>>,
    explicit_symbol_names: &'a mut HashMap<cg::Name, String>,
    explicit_field_names: &'a mut HashMap<(cg::Name, Name), String>,
    explicit_method_names: &'a mut HashMap<(cg::Name, Name), String>,
    explicit_variant_names: &'a mut HashMap<(cg::Name, Name), String>,
    visited_work: &'a mut HashSet<(u8, cg::Name)>,
    queue: &'a mut VecDeque<(WorkItem, String)>,
    errors: &'a mut Vec<String>,
}

// Re-export WorkItem cleanly at module scope for ClosureCtx.
#[derive(Clone)]
enum WorkItem {
    FreeFunc(cg::Name),
    Class(cg::Name),
    Interface(cg::Name),
    Alias(cg::Name),
}

impl ClosureCtx<'_> {
    fn enqueue(&mut self, item: WorkItem, prov: String) {
        let key = match &item {
            WorkItem::FreeFunc(n) => (0, n.clone()),
            WorkItem::Class(n) => (1, n.clone()),
            WorkItem::Interface(n) => (2, n.clone()),
            WorkItem::Alias(n) => (3, n.clone()),
        };
        if self.visited_work.insert(key) {
            self.queue.push_back((item, prov));
        }
    }

    fn visit_function(&mut self, func: &cg::Function, prov: &str) {
        for arg in &func.arguments {
            self.visit_ty(&arg.ty, &format!("{prov} -> param `{}`", arg.name));
        }
        self.visit_ty(&func.return_type, &format!("{prov} -> return type"));
        if let Some(throws) = &func.throws {
            self.visit_ty(throws, &format!("{prov} -> throws"));
        }
    }

    fn visit_ty(&mut self, ty: &cg::Ty, prov: &str) {
        match ty {
            cg::Ty::Class(name, args) => {
                for arg in args {
                    self.visit_ty(arg, &format!("{prov} -> type arg of `{name}`"));
                }
                self.visit_class_head(name, prov);
            }
            cg::Ty::Media(kind) => {
                let media_name = media_class_name(*kind);
                self.visit_class_head(&media_name, prov);
            }
            cg::Ty::Enum(name) | cg::Ty::EnumVariant(name, _) => {
                self.visit_enum_head(name, prov);
            }
            cg::Ty::Interface(name, args, assoc) => {
                for arg in args {
                    self.visit_ty(arg, &format!("{prov} -> interface `{name}` arg"));
                }
                for (aname, aty) in assoc {
                    self.visit_ty(aty, &format!("{prov} -> interface `{name}.{aname}`"));
                }
                self.visit_interface_head(name, prov);
            }
            cg::Ty::TypeAlias(name) => {
                self.visit_alias_head(name, prov);
            }
            cg::Ty::List(inner) => self.visit_ty(inner, prov),
            cg::Ty::Map { key, value } => {
                self.visit_ty(key, prov);
                self.visit_ty(value, prov);
            }
            cg::Ty::Tuple(items) | cg::Ty::Union(items) => {
                for item in items {
                    self.visit_ty(item, prov);
                }
            }
            cg::Ty::Function {
                params,
                ret,
                throws,
            } => {
                for p in params {
                    self.visit_ty(&p.ty, &format!("{prov} -> callback param"));
                }
                self.visit_ty(ret, &format!("{prov} -> callback return"));
                self.visit_ty(throws, &format!("{prov} -> callback throws"));
            }
            cg::Ty::Future(value, error) => {
                self.visit_ty(value, &format!("{prov} -> Future value"));
                self.visit_ty(error, &format!("{prov} -> Future error"));
            }
            cg::Ty::AssociatedTypeProjection {
                base, interface, ..
            } => {
                self.visit_ty(base, prov);
                self.visit_interface_head(&interface.name, prov);
                for g in &interface.generics {
                    self.visit_ty(g, prov);
                }
                for (_, aty) in &interface.associated_types {
                    self.visit_ty(aty, prov);
                }
            }
            _ => {}
        }
    }

    fn visit_class_head(&mut self, name: &cg::Name, prov: &str) {
        if name.package().as_str() == "baml"
            && name.namespace().len() == 1
            && name.namespace()[0].as_str() == "future"
            && name.name().as_str() == "Future"
        {
            return;
        }
        if name.is_local() {
            if !self.root_exported_classes.contains_key(name) {
                self.errors.push(format!(
                    "{prov}: class `{name}` is not exported; add `@baml.bridge.Export` to `{name}`"
                ));
            } else {
                self.enqueue(WorkItem::Class(name.clone()), format!("class `{name}`"));
            }
            return;
        }
        let pkg = name.package().as_str();
        if is_prelude_internal(name, &self.meta.prelude_packages) {
            self.errors.push(format!(
                "{prov}: internal stdlib class `{name}` cannot be exported"
            ));
            return;
        }
        if !self.allowed_packages.contains(pkg) {
            self.errors.push(format!(
                "{prov}: class `{name}` is from package `{pkg}`, which is not listed in \
                 `[bridge.<name>.export].export_packages`"
            ));
            return;
        }
        if self.exported_classes.contains_key(name) {
            return;
        }
        let Some(cmeta) = self.meta.classes.get(name).cloned() else {
            return;
        };
        // 3p package default for `fields` is `false`; explicit `fields = true` overrides.
        let effective_fields_default = cmeta
            .class_export
            .as_ref()
            .and_then(|e| e.fields)
            .unwrap_or(false);
        let class_rename_all = cmeta.class_export.as_ref().and_then(|e| e.rename_all);

        if let Some(ca) = &cmeta.class_export
            && let Some(renamed) = validate_and_resolve_name(
                &format!("class `{name}`"),
                name.name().as_str(),
                ca,
                None,
                self.require_uppercase_exports,
                self.errors,
            )
        {
            self.explicit_symbol_names.insert(name.clone(), renamed);
        }

        let mut field_slots = Vec::new();
        for (idx, (fname, fexp)) in cmeta
            .field_names
            .iter()
            .zip(&cmeta.field_exports)
            .enumerate()
        {
            let visible = if let Some(fe) = fexp {
                let eff = fe.visible.unwrap_or(effective_fields_default);
                if eff
                    && let Some(renamed) = validate_and_resolve_name(
                        &format!("field `{name}.{fname}`"),
                        fname.as_str(),
                        fe,
                        class_rename_all,
                        self.require_uppercase_exports,
                        self.errors,
                    )
                {
                    self.explicit_field_names
                        .insert((name.clone(), fname.clone()), renamed);
                }
                eff
            } else {
                if effective_fields_default
                    && let Some(renamed) = resolve_rename_all_only(
                        &format!("field `{name}.{fname}`"),
                        fname.as_str(),
                        class_rename_all,
                        self.require_uppercase_exports,
                        self.errors,
                    )
                {
                    self.explicit_field_names
                        .insert((name.clone(), fname.clone()), renamed);
                }
                effective_fields_default
            };
            if visible {
                field_slots.push(idx);
            }
        }

        // Foreign methods: exported iff tagged `@baml.bridge.Export` in that package.
        // Q5: if a foreign tagged method references a type from an unlisted package
        // or unexported root class/enum, silently omit that method.
        if let Some(Symbol::Class(cls)) = self.pool.get(name) {
            let mut mnames: Vec<&Name> = cmeta.method_exports.keys().collect();
            mnames.sort();
            for mname in mnames {
                let Some(method) = cls
                    .static_methods
                    .iter()
                    .chain(&cls.instance_methods)
                    .find(|m| &m.name == mname)
                else {
                    continue;
                };
                let method_bounds = cmeta
                    .method_generic_bounds
                    .get(mname)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if !self.foreign_fn_is_exportable(method, method_bounds) {
                    continue;
                }
                let mattrs = &cmeta.method_exports[mname];
                if let Some(renamed) = validate_and_resolve_name(
                    &format!("method `{name}.{mname}`"),
                    mname.as_str(),
                    mattrs,
                    None,
                    self.require_uppercase_exports,
                    self.errors,
                ) {
                    self.explicit_method_names
                        .insert((name.clone(), mname.clone()), renamed);
                }
                self.exported_methods
                    .entry(name.clone())
                    .or_default()
                    .insert(mname.clone());
            }
        }

        let constructible = !cmeta.is_rust_type
            && !matches!(
                cmeta.crossing,
                ClassCrossing::Opaque | ClassCrossing::HostValue
            )
            && field_slots.len() == cmeta.total_fields
            && (cmeta.total_fields > 0 || effective_fields_default);
        let opaque = !matches!(
            cmeta.crossing,
            ClassCrossing::HostValue | ClassCrossing::Media(_)
        ) && (matches!(cmeta.crossing, ClassCrossing::Opaque)
            || cmeta.is_rust_type
            || (field_slots.is_empty()
                && cmeta.generic_arity == 0
                && (cmeta.total_fields > 0 || !effective_fields_default)));
        self.exported_classes.insert(
            name.clone(),
            ExportedClassLayout {
                field_slots,
                constructible,
                opaque,
            },
        );
        self.enqueue(WorkItem::Class(name.clone()), format!("class `{name}`"));
    }

    fn visit_enum_head(&mut self, name: &cg::Name, prov: &str) {
        if name.is_local() {
            if !self.root_exported_enums.contains(name) {
                self.errors.push(format!(
                    "{prov}: enum `{name}` is not exported; add `@baml.bridge.Export` to `{name}`"
                ));
            }
            return;
        }
        let pkg = name.package().as_str();
        if is_prelude_internal(name, &self.meta.prelude_packages) {
            self.errors.push(format!(
                "{prov}: internal stdlib enum `{name}` cannot be exported"
            ));
            return;
        }
        if !self.allowed_packages.contains(pkg) {
            self.errors.push(format!(
                "{prov}: enum `{name}` is from package `{pkg}`, which is not listed in \
                 `[bridge.<name>.export].export_packages`"
            ));
            return;
        }
        if !self.exported_enums.insert(name.clone()) {
            return;
        }
        if let Some(emeta) = self.meta.enums.get(name) {
            let rename_all = emeta.enum_export.as_ref().and_then(|e| e.rename_all);
            if let Some(ea) = &emeta.enum_export
                && let Some(renamed) = validate_and_resolve_name(
                    &format!("enum `{name}`"),
                    name.name().as_str(),
                    ea,
                    None,
                    self.require_uppercase_exports,
                    self.errors,
                )
            {
                self.explicit_symbol_names.insert(name.clone(), renamed);
            }
            for (vname, vexp) in emeta.variants.iter().zip(&emeta.variant_exports) {
                if let Some(ve) = vexp {
                    if let Some(renamed) = validate_and_resolve_name(
                        &format!("variant `{name}.{vname}`"),
                        vname.as_str(),
                        ve,
                        rename_all,
                        self.require_uppercase_exports,
                        self.errors,
                    ) {
                        self.explicit_variant_names
                            .insert((name.clone(), vname.clone()), renamed);
                    }
                } else if let Some(renamed) = resolve_rename_all_only(
                    &format!("variant `{name}.{vname}`"),
                    vname.as_str(),
                    rename_all,
                    self.require_uppercase_exports,
                    self.errors,
                ) {
                    self.explicit_variant_names
                        .insert((name.clone(), vname.clone()), renamed);
                }
            }
        }
    }

    fn visit_interface_head(&mut self, name: &cg::Name, prov: &str) {
        if !name.is_local() {
            let pkg = name.package().as_str();
            if is_prelude_internal(name, &self.meta.prelude_packages) {
                self.errors.push(format!(
                    "{prov}: internal stdlib interface `{name}` cannot be exported"
                ));
                return;
            }
            if !self.allowed_packages.contains(pkg) {
                self.errors.push(format!(
                    "{prov}: interface `{name}` is from package `{pkg}`, which is not listed in \
                     `[bridge.<name>.export].export_packages`"
                ));
                return;
            }
        }
        if self.exported_interfaces.insert(name.clone()) {
            self.enqueue(
                WorkItem::Interface(name.clone()),
                format!("interface `{name}`"),
            );
        }
    }

    fn visit_alias_head(&mut self, name: &cg::Name, prov: &str) {
        if !name.is_local() {
            let pkg = name.package().as_str();
            if is_prelude_internal(name, &self.meta.prelude_packages) {
                self.errors.push(format!(
                    "{prov}: internal stdlib type alias `{name}` cannot be exported"
                ));
                return;
            }
            if !self.allowed_packages.contains(pkg) {
                self.errors.push(format!(
                    "{prov}: type alias `{name}` is from package `{pkg}`, which is not listed in \
                     `[bridge.<name>.export].export_packages`"
                ));
                return;
            }
        }
        let Some(Symbol::TypeAlias(alias)) = self.pool.get(name) else {
            return;
        };
        if !alias.recursive && name.name().as_str().starts_with('_') {
            if self.inlined_aliases.insert(name.clone()) {
                self.enqueue(WorkItem::Alias(name.clone()), format!("alias `{name}`"));
            }
        } else if self.exported_aliases.insert(name.clone()) {
            self.enqueue(WorkItem::Alias(name.clone()), format!("alias `{name}`"));
        }
    }

    /// Pre-check for Q5 silent omission of a foreign `@Export` method whose
    /// signature or generic bounds reach an unlisted package or an unexported
    /// root type.
    fn foreign_fn_is_exportable(&self, func: &cg::Function, generic_bounds: &[cg::Ty]) -> bool {
        let mut seen = HashSet::new();
        let ok_ty =
            |ty: &cg::Ty, seen: &mut HashSet<cg::Name>| self.ty_can_be_exported_silently(ty, seen);
        func.arguments.iter().all(|a| ok_ty(&a.ty, &mut seen))
            && ok_ty(&func.return_type, &mut seen)
            && func.throws.as_ref().is_none_or(|t| ok_ty(t, &mut seen))
            && generic_bounds.iter().all(|b| ok_ty(b, &mut seen))
    }

    fn impl_interface_is_exportable(
        &self,
        iname: &cg::Name,
        iargs: &[cg::Ty],
        iassoc: &[cg::Ty],
    ) -> bool {
        let mut seen = HashSet::new();
        let iface_ty = cg::Ty::Interface(
            iname.clone(),
            iargs.to_vec().into_boxed_slice(),
            Box::new([]),
        );
        self.ty_can_be_exported_silently(&iface_ty, &mut seen)
            && iassoc
                .iter()
                .all(|ty| self.ty_can_be_exported_silently(ty, &mut seen))
    }

    fn ty_can_be_exported_silently(&self, ty: &cg::Ty, seen: &mut HashSet<cg::Name>) -> bool {
        match ty {
            cg::Ty::Class(name, args) => {
                if !args
                    .iter()
                    .all(|a| self.ty_can_be_exported_silently(a, seen))
                {
                    return false;
                }
                if is_wire_intrinsic(name) {
                    return true;
                }
                if name.is_local() {
                    return self.root_exported_classes.contains_key(name);
                }
                if is_prelude_internal(name, &self.meta.prelude_packages)
                    || !self.allowed_packages.contains(name.package().as_str())
                {
                    return false;
                }
                if !seen.insert(name.clone()) {
                    return true;
                }
                if let Some(cmeta) = self.meta.classes.get(name) {
                    if !cmeta
                        .generic_bounds
                        .iter()
                        .all(|b| self.ty_can_be_exported_silently(b, seen))
                    {
                        return false;
                    }
                    let effective_fields_default = cmeta
                        .class_export
                        .as_ref()
                        .and_then(|e| e.fields)
                        .unwrap_or(false);
                    if let Some(Symbol::Class(cls)) = self.pool.get(name) {
                        for (idx, fexp) in cmeta.field_exports.iter().enumerate() {
                            let visible = fexp
                                .as_ref()
                                .and_then(|fe| fe.visible)
                                .unwrap_or(effective_fields_default);
                            if visible
                                && let Some(prop) = cls.properties.get(idx)
                                && !self.ty_can_be_exported_silently(&prop.ty, seen)
                            {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            cg::Ty::Enum(name) | cg::Ty::EnumVariant(name, _) => {
                if name.is_local() {
                    return self.root_exported_enums.contains(name);
                }
                !is_prelude_internal(name, &self.meta.prelude_packages)
                    && self.allowed_packages.contains(name.package().as_str())
            }
            cg::Ty::Interface(name, args, assoc) => {
                if !args
                    .iter()
                    .all(|a| self.ty_can_be_exported_silently(a, seen))
                    || !assoc
                        .iter()
                        .all(|(_, a)| self.ty_can_be_exported_silently(a, seen))
                {
                    return false;
                }
                if !name.is_local()
                    && (is_prelude_internal(name, &self.meta.prelude_packages)
                        || !self.allowed_packages.contains(name.package().as_str()))
                {
                    return false;
                }
                if !seen.insert(name.clone()) {
                    return true;
                }
                if let Some(imeta) = self.meta.interfaces.get(name)
                    && !imeta
                        .generic_bounds
                        .iter()
                        .all(|b| self.ty_can_be_exported_silently(b, seen))
                {
                    return false;
                }
                if let Some(Symbol::Interface(iface)) = self.pool.get(name) {
                    let requires_ok = iface.requires.iter().all(|req| {
                        let req_ty = cg::Ty::Interface(
                            req.name.clone(),
                            req.args.clone().into_boxed_slice(),
                            Box::new([]),
                        );
                        self.ty_can_be_exported_silently(&req_ty, seen)
                    });
                    let assoc_ok = iface.associated_types.iter().all(|assoc| {
                        let bound_ok = assoc.bound.as_ref().is_none_or(|b| {
                            let bty = cg::Ty::Interface(
                                b.name.clone(),
                                b.generics.clone(),
                                b.associated_types.clone(),
                            );
                            self.ty_can_be_exported_silently(&bty, seen)
                        });
                        let def_ok = assoc
                            .default
                            .as_ref()
                            .is_none_or(|d| self.ty_can_be_exported_silently(d, seen));
                        bound_ok && def_ok
                    });
                    requires_ok
                        && assoc_ok
                        && iface
                            .fields
                            .iter()
                            .all(|f| self.ty_can_be_exported_silently(&f.ty, seen))
                        && iface.methods.iter().all(|m| {
                            let mbounds_ok = self
                                .meta
                                .interfaces
                                .get(name)
                                .and_then(|im| im.method_generic_bounds.get(&m.function.name))
                                .is_none_or(|bs| {
                                    bs.iter().all(|b| self.ty_can_be_exported_silently(b, seen))
                                });
                            mbounds_ok
                                && m.function
                                    .arguments
                                    .iter()
                                    .all(|a| self.ty_can_be_exported_silently(&a.ty, seen))
                                && self.ty_can_be_exported_silently(&m.function.return_type, seen)
                                && m.function
                                    .throws
                                    .as_ref()
                                    .is_none_or(|t| self.ty_can_be_exported_silently(t, seen))
                        })
                } else {
                    true
                }
            }
            cg::Ty::AssociatedTypeProjection {
                base, interface, ..
            } => {
                let iface_ty = cg::Ty::Interface(
                    interface.name.clone(),
                    interface.generics.clone(),
                    interface.associated_types.clone(),
                );
                self.ty_can_be_exported_silently(base, seen)
                    && self.ty_can_be_exported_silently(&iface_ty, seen)
            }
            cg::Ty::TypeAlias(name) => {
                if !name.is_local()
                    && (is_prelude_internal(name, &self.meta.prelude_packages)
                        || !self.allowed_packages.contains(name.package().as_str()))
                {
                    return false;
                }
                if !seen.insert(name.clone()) {
                    return true;
                }
                if let Some(Symbol::TypeAlias(alias)) = self.pool.get(name) {
                    self.ty_can_be_exported_silently(&alias.resolves_to, seen)
                } else {
                    true
                }
            }
            cg::Ty::List(inner) => self.ty_can_be_exported_silently(inner, seen),
            cg::Ty::Map { key, value } => {
                self.ty_can_be_exported_silently(key, seen)
                    && self.ty_can_be_exported_silently(value, seen)
            }
            cg::Ty::Tuple(items) | cg::Ty::Union(items) => items
                .iter()
                .all(|i| self.ty_can_be_exported_silently(i, seen)),
            cg::Ty::Function {
                params,
                ret,
                throws,
            } => {
                params
                    .iter()
                    .all(|p| self.ty_can_be_exported_silently(&p.ty, seen))
                    && self.ty_can_be_exported_silently(ret, seen)
                    && self.ty_can_be_exported_silently(throws, seen)
            }
            cg::Ty::Future(value, error) => {
                self.ty_can_be_exported_silently(value, seen)
                    && self.ty_can_be_exported_silently(error, seen)
            }
            _ => true,
        }
    }
}

fn build_meta_index(
    program: &Program<'_, '_>,
    packages: &[PoolPackage<'_>],
    root: usize,
) -> RawMetaIndex {
    let mut classes = HashMap::new();
    let mut enums = HashMap::new();
    let mut interfaces = HashMap::new();
    let mut root_free_funcs = HashMap::new();
    let mut root_tagged_impl_methods = Vec::new();

    let key_of = |pkg_idx: usize, head: &WireName| -> cg::Name {
        let target = program.meta_slots[pkg_idx]
            .get(head.slot().0 as usize)
            .copied()
            .flatten()
            .unwrap_or(pkg_idx);
        cg::Name::qualified(
            program.labels[target].clone(),
            head.namespace().clone(),
            head.name().clone(),
        )
    };

    for (pkg_idx, pkg) in packages.iter().enumerate() {
        let is_root = pkg_idx == root;
        let scope = program.scope(pkg_idx);
        for types in pkg.meta.rows.types.values() {
            for row in types.values() {
                match row {
                    ExportedType::Class {
                        qtn,
                        body,
                        methods,
                        generic_params,
                        generic_param_bounds,
                        crossing,
                        bridge_export,
                        ..
                    } => {
                        let key = key_of(pkg_idx, qtn);
                        let fields = body.fields();
                        let field_names = fields.iter().map(|(n, _, _)| n.clone()).collect();
                        let field_exports = fields
                            .iter()
                            .map(|(_, _, a)| a.bridge_export.clone())
                            .collect();
                        let mut method_exports = HashMap::new();
                        let mut method_generic_bounds = HashMap::new();
                        for m in methods {
                            if let Some(be) = &m.bridge_export {
                                method_exports.insert(m.name.clone(), be.clone());
                            }
                            let mbounds: Vec<cg::Ty> = m
                                .generic_param_bounds
                                .iter()
                                .flatten()
                                .filter_map(|iface| {
                                    scope.lower_interface_bound(
                                        generic_params
                                            .iter()
                                            .chain(&m.generic_params)
                                            .map(|p| p.name().clone()),
                                        iface,
                                    )
                                })
                                .collect();
                            if !mbounds.is_empty() {
                                method_generic_bounds.insert(m.name.clone(), mbounds);
                            }
                        }
                        let generic_bounds = generic_param_bounds
                            .iter()
                            .flatten()
                            .filter_map(|iface| {
                                scope.lower_interface_bound(
                                    generic_params.iter().map(|p| p.name().clone()),
                                    iface,
                                )
                            })
                            .collect();
                        classes.insert(
                            key,
                            ClassMeta {
                                is_root,
                                is_rust_type: body.is_rust_type(),
                                crossing: *crossing,
                                total_fields: fields.len(),
                                generic_arity: generic_params.len(),
                                class_export: bridge_export.clone(),
                                field_names,
                                field_exports,
                                method_exports,
                                generic_bounds,
                                method_generic_bounds,
                            },
                        );
                    }
                    ExportedType::Enum {
                        qtn,
                        variants,
                        variant_attrs,
                        bridge_export,
                        ..
                    } => {
                        let key = key_of(pkg_idx, qtn);
                        let variant_exports = variants
                            .iter()
                            .enumerate()
                            .map(|(i, _)| {
                                variant_attrs.get(i).and_then(|a| a.bridge_export.clone())
                            })
                            .collect();
                        enums.insert(
                            key,
                            EnumMeta {
                                is_root,
                                enum_export: bridge_export.clone(),
                                variants: variants.clone(),
                                variant_exports,
                            },
                        );
                    }
                    ExportedType::Interface {
                        qtn,
                        self_param,
                        generic_params,
                        param_bounds,
                        required_methods,
                        default_methods,
                        ..
                    } => {
                        let key = key_of(pkg_idx, qtn);
                        let generic_bounds = param_bounds
                            .iter()
                            .flatten()
                            .filter_map(|iface| {
                                scope.lower_interface_bound(
                                    std::iter::once(self_param.name().clone())
                                        .chain(generic_params.iter().map(|p| p.name().clone())),
                                    iface,
                                )
                            })
                            .collect();
                        let mut method_generic_bounds = HashMap::new();
                        for m in required_methods.iter().chain(default_methods) {
                            let mbounds: Vec<cg::Ty> = m
                                .generic_param_bounds
                                .iter()
                                .flatten()
                                .filter_map(|iface| {
                                    scope.lower_interface_bound(
                                        std::iter::once(self_param.name().clone())
                                            .chain(generic_params.iter().map(|p| p.name().clone()))
                                            .chain(
                                                m.generic_params.iter().map(|p| p.name().clone()),
                                            ),
                                        iface,
                                    )
                                })
                                .collect();
                            if !mbounds.is_empty() {
                                method_generic_bounds.insert(m.name.clone(), mbounds);
                            }
                        }
                        interfaces.insert(
                            key,
                            InterfaceMeta {
                                generic_bounds,
                                method_generic_bounds,
                            },
                        );
                    }
                    ExportedType::TypeAlias { .. } => {}
                }
            }
        }

        if is_root {
            for (ns, funcs) in &pkg.meta.rows.functions {
                for (name, row) in funcs {
                    if row.is_language_internal
                        || matches!(row.origin, FunctionOrigin::Internal | FunctionOrigin::Macro)
                    {
                        continue;
                    }
                    let qtn = WireName::own(ns.clone(), name.clone());
                    let key = key_of(pkg_idx, &qtn);
                    let generic_bounds = row
                        .generic_param_bounds
                        .iter()
                        .flatten()
                        .filter_map(|iface| {
                            scope.lower_interface_bound(
                                row.generic_params.iter().map(|p| p.name().clone()),
                                iface,
                            )
                        })
                        .collect();
                    root_free_funcs.insert(
                        key,
                        FreeFuncMeta {
                            export: row.bridge_export.clone(),
                            generic_bounds,
                        },
                    );
                }
            }
            for imp in &pkg.meta.rows.impls {
                let iface_key = key_of(pkg_idx, &imp.interface.name);
                if let baml_type::Ty::Class(cls_head, _) = &imp.for_ty_pattern {
                    let cls_key = key_of(pkg_idx, cls_head);
                    for m in &imp.methods {
                        if m.bridge_export.is_some() {
                            root_tagged_impl_methods.push((
                                cls_key.clone(),
                                iface_key.clone(),
                                m.name.clone(),
                            ));
                        }
                    }
                }
            }
        }
    }

    let prelude_packages: HashSet<Package> = packages
        .iter()
        .enumerate()
        .filter_map(|(idx, pkg)| pkg.language.map(|_| program.labels[idx].clone()))
        .collect();

    RawMetaIndex {
        classes,
        enums,
        interfaces,
        root_free_funcs,
        root_tagged_impl_methods,
        prelude_packages,
    }
}

fn normalize_impl_ty(
    ty: &cg::Ty,
    generic_params: &[Name],
    non_rec_aliases: &HashMap<cg::Name, cg::Ty>,
    expanding_aliases: &mut HashSet<cg::Name>,
) -> cg::Ty {
    match ty {
        cg::Ty::TypeVar(param) => {
            if let Some(idx) = generic_params.iter().position(|g| g == param.name()) {
                cg::Ty::TypeVar(cg::ParamTy::new(0, Name::new(format!("$T{idx}"))))
            } else {
                ty.clone()
            }
        }
        cg::Ty::Media(kind) => cg::Ty::Class(media_class_name(*kind), Box::new([])),
        cg::Ty::Literal(lit, _) => cg::Ty::Literal(lit.clone(), cg::Freshness::Regular),
        cg::Ty::TypeAlias(name) => match non_rec_aliases.get(name) {
            Some(resolved) if expanding_aliases.insert(name.clone()) => {
                let out =
                    normalize_impl_ty(resolved, generic_params, non_rec_aliases, expanding_aliases);
                expanding_aliases.remove(name);
                out
            }
            _ => ty.clone(),
        },
        cg::Ty::Class(name, args) => cg::Ty::Class(
            name.clone(),
            args.iter()
                .map(|a| normalize_impl_ty(a, generic_params, non_rec_aliases, expanding_aliases))
                .collect(),
        ),
        cg::Ty::Interface(name, args, assoc) => {
            let mut norm_assoc: Vec<(Name, cg::Ty)> = assoc
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        normalize_impl_ty(v, generic_params, non_rec_aliases, expanding_aliases),
                    )
                })
                .collect();
            norm_assoc.sort_by(|a, b| a.0.cmp(&b.0));
            cg::Ty::Interface(
                name.clone(),
                args.iter()
                    .map(|a| {
                        normalize_impl_ty(a, generic_params, non_rec_aliases, expanding_aliases)
                    })
                    .collect(),
                norm_assoc.into_boxed_slice(),
            )
        }
        cg::Ty::List(inner) => cg::Ty::List(Box::new(normalize_impl_ty(
            inner,
            generic_params,
            non_rec_aliases,
            expanding_aliases,
        ))),
        cg::Ty::Map { key, value } => cg::Ty::Map {
            key: Box::new(normalize_impl_ty(
                key,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
            value: Box::new(normalize_impl_ty(
                value,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
        },
        cg::Ty::Tuple(items) => cg::Ty::Tuple(
            items
                .iter()
                .map(|i| normalize_impl_ty(i, generic_params, non_rec_aliases, expanding_aliases))
                .collect(),
        ),
        cg::Ty::Union(items) => cg::Ty::Union(
            items
                .iter()
                .map(|i| normalize_impl_ty(i, generic_params, non_rec_aliases, expanding_aliases))
                .collect(),
        )
        .canonicalize(),
        cg::Ty::Function {
            params,
            ret,
            throws,
        } => cg::Ty::Function {
            params: params
                .iter()
                .map(|p| cg::CallableParam {
                    name: None,
                    ty: normalize_impl_ty(
                        &p.ty,
                        generic_params,
                        non_rec_aliases,
                        expanding_aliases,
                    ),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(normalize_impl_ty(
                ret,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
            throws: Box::new(normalize_impl_ty(
                throws,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
        },
        cg::Ty::Future(v, e) => cg::Ty::Future(
            Box::new(normalize_impl_ty(
                v,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
            Box::new(normalize_impl_ty(
                e,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
        ),
        cg::Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => cg::Ty::AssociatedTypeProjection {
            base: Box::new(normalize_impl_ty(
                base,
                generic_params,
                non_rec_aliases,
                expanding_aliases,
            )),
            interface: Box::new(cg::InterfaceBound::new(
                interface.name.clone(),
                interface
                    .generics
                    .iter()
                    .map(|g| {
                        normalize_impl_ty(g, generic_params, non_rec_aliases, expanding_aliases)
                    })
                    .collect(),
                interface
                    .associated_types
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            normalize_impl_ty(
                                v,
                                generic_params,
                                non_rec_aliases,
                                expanding_aliases,
                            ),
                        )
                    })
                    .collect(),
            )),
            member: member.clone(),
        },
        _ => ty.clone(),
    }
}

fn is_wire_intrinsic(name: &cg::Name) -> bool {
    if name.package().as_str() != "baml" {
        return false;
    }
    let ns: Vec<&str> = name.namespace().iter().map(Name::as_str).collect();
    let ident = name.name().as_str();
    matches!(
        (ns.as_slice(), ident),
        (["future"], "Future")
            | (["host"], "Value")
            | (["spawn"], "CancelToken")
            | (["errors"], "HostCallable")
            | (["panics"], _)
    )
}

fn media_class_name(kind: MediaKind) -> cg::Name {
    let ident = match kind {
        MediaKind::Image => "Image",
        MediaKind::Audio => "Audio",
        MediaKind::Video => "Video",
        MediaKind::Pdf => "Pdf",
        MediaKind::Generic => "Media",
    };
    cg::Name::qualified(
        Package::Dep(Name::new("baml")),
        vec![Name::new("media")],
        Name::new(ident),
    )
}

fn apply_rename_case(raw: &str, case: BridgeRenameCase) -> String {
    match case {
        BridgeRenameCase::CamelCase => Case::LowerCamel.apply(raw).into_owned(),
        BridgeRenameCase::PascalCase => Case::UpperCamel.apply(raw).into_owned(),
        BridgeRenameCase::SnakeCase => Case::Snake.apply(raw).into_owned(),
    }
}

fn check_go_uppercase(
    item_desc: &str,
    resolved: &str,
    require_uppercase: bool,
    errors: &mut Vec<String>,
) {
    if require_uppercase && !resolved.chars().next().is_some_and(char::is_uppercase) {
        errors.push(format!(
            "{item_desc}: explicit rename `{resolved}` starts with a lowercase letter, \
             which cannot be exported in Go"
        ));
    }
}

fn validate_and_resolve_name(
    item_desc: &str,
    raw: &str,
    attrs: &BridgeExportAttrs,
    enclosing_rename_all: Option<BridgeRenameCase>,
    require_uppercase: bool,
    errors: &mut Vec<String>,
) -> Option<String> {
    if attrs.name.is_some() && attrs.rename.is_some() {
        errors.push(format!(
            "{item_desc}: `@baml.bridge.Export` cannot specify both `name` and `rename`"
        ));
        return None;
    }
    if let Some(explicit) = &attrs.name {
        if !cg::is_valid_bridge_identifier(explicit) {
            errors.push(format!(
                "{item_desc}: invalid `@baml.bridge.Export` `name = \"{explicit}\"` \
                 (must be a single identifier matching `[A-Za-z_][A-Za-z0-9_]*`)"
            ));
            return None;
        }
        check_go_uppercase(item_desc, explicit, require_uppercase, errors);
        return Some(explicit.clone());
    }
    if let Some(case) = attrs.rename.or(enclosing_rename_all) {
        let resolved = apply_rename_case(raw, case);
        check_go_uppercase(item_desc, &resolved, require_uppercase, errors);
        return Some(resolved);
    }
    None
}

fn resolve_rename_all_only(
    item_desc: &str,
    raw: &str,
    enclosing_rename_all: Option<BridgeRenameCase>,
    require_uppercase: bool,
    errors: &mut Vec<String>,
) -> Option<String> {
    let case = enclosing_rename_all?;
    let resolved = apply_rename_case(raw, case);
    check_go_uppercase(item_desc, &resolved, require_uppercase, errors);
    Some(resolved)
}

fn ty_is_already_exportable(
    ty: &cg::Ty,
    classes: &HashMap<cg::Name, ExportedClassLayout>,
    enums: &HashSet<cg::Name>,
    interfaces: &HashSet<cg::Name>,
    aliases: &HashSet<cg::Name>,
    inlined_aliases: &HashSet<cg::Name>,
) -> bool {
    let mut ok = true;
    cg::visit_type(ty, &mut |node| match node {
        cg::Ty::Class(name, _) => {
            if !is_wire_intrinsic(name) && !classes.contains_key(name) {
                ok = false;
            }
        }
        cg::Ty::Enum(name) | cg::Ty::EnumVariant(name, _) => {
            if !enums.contains(name) {
                ok = false;
            }
        }
        cg::Ty::Interface(name, _, _) => {
            if !interfaces.contains(name) {
                ok = false;
            }
        }
        cg::Ty::TypeAlias(name) => {
            if !aliases.contains(name) && !inlined_aliases.contains(name) {
                ok = false;
            }
        }
        cg::Ty::AssociatedTypeProjection { interface, .. }
            if !interfaces.contains(&interface.name) =>
        {
            ok = false;
        }
        _ => {}
    });
    ok
}

fn inline_aliases_in_fn(func: &mut cg::Function, inlined: &HashMap<cg::Name, cg::Ty>) {
    if inlined.is_empty() {
        return;
    }
    for arg in &mut func.arguments {
        arg.ty = inline_aliases_in_ty(&arg.ty, inlined, 0);
    }
    func.return_type = inline_aliases_in_ty(&func.return_type, inlined, 0);
    if let Some(t) = &mut func.throws {
        *t = inline_aliases_in_ty(t, inlined, 0);
    }
}

fn inline_aliases_in_ty(ty: &cg::Ty, inlined: &HashMap<cg::Name, cg::Ty>, depth: usize) -> cg::Ty {
    if inlined.is_empty() || depth > 64 {
        return ty.clone();
    }
    match ty {
        cg::Ty::TypeAlias(name) => match inlined.get(name) {
            Some(target) => inline_aliases_in_ty(target, inlined, depth + 1),
            None => ty.clone(),
        },
        cg::Ty::Class(name, args) => cg::Ty::Class(
            name.clone(),
            args.iter()
                .map(|a| inline_aliases_in_ty(a, inlined, depth + 1))
                .collect(),
        ),
        cg::Ty::Interface(name, args, assoc) => cg::Ty::Interface(
            name.clone(),
            args.iter()
                .map(|a| inline_aliases_in_ty(a, inlined, depth + 1))
                .collect(),
            assoc
                .iter()
                .map(|(k, v)| (k.clone(), inline_aliases_in_ty(v, inlined, depth + 1)))
                .collect(),
        ),
        cg::Ty::List(inner) => {
            cg::Ty::List(Box::new(inline_aliases_in_ty(inner, inlined, depth + 1)))
        }
        cg::Ty::Map { key, value } => cg::Ty::Map {
            key: Box::new(inline_aliases_in_ty(key, inlined, depth + 1)),
            value: Box::new(inline_aliases_in_ty(value, inlined, depth + 1)),
        },
        cg::Ty::Tuple(items) => cg::Ty::Tuple(
            items
                .iter()
                .map(|i| inline_aliases_in_ty(i, inlined, depth + 1))
                .collect(),
        ),
        cg::Ty::Union(items) => cg::Ty::Union(
            items
                .iter()
                .map(|i| inline_aliases_in_ty(i, inlined, depth + 1))
                .collect(),
        )
        .canonicalize(),
        cg::Ty::Function {
            params,
            ret,
            throws,
        } => cg::Ty::Function {
            params: params
                .iter()
                .map(|p| cg::CallableParam {
                    name: p.name.clone(),
                    ty: inline_aliases_in_ty(&p.ty, inlined, depth + 1),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(inline_aliases_in_ty(ret, inlined, depth + 1)),
            throws: Box::new(inline_aliases_in_ty(throws, inlined, depth + 1)),
        },
        cg::Ty::Future(value, error) => cg::Ty::Future(
            Box::new(inline_aliases_in_ty(value, inlined, depth + 1)),
            Box::new(inline_aliases_in_ty(error, inlined, depth + 1)),
        ),
        _ => ty.clone(),
    }
}

fn check_explicit_rename_collisions(pool: &SymbolPool, errors: &mut Vec<String>) {
    type ScopeKey = (Package, Vec<Name>);
    type ScopeEntries = Vec<(String, String, bool)>;
    // 1. Top-level / namespace scope collisions.
    let mut by_scope: HashMap<ScopeKey, ScopeEntries> = HashMap::new();
    let mut entries: Vec<(&cg::Name, &Symbol)> = pool.iter().collect();
    entries.sort_by_key(|(k, _)| *k);

    for (name, sym) in &entries {
        let explicit = match sym {
            Symbol::Function(f) => f.explicit_name.as_deref(),
            Symbol::Class(c) => c.explicit_name.as_deref(),
            Symbol::Enum(e) => e.explicit_name.as_deref(),
            Symbol::Interface(_) | Symbol::TypeAlias(_) => None,
        };
        let eff = explicit.unwrap_or(name.name().as_str()).to_string();
        by_scope
            .entry((name.key().clone(), name.namespace().clone()))
            .or_default()
            .push((eff, name.to_string(), explicit.is_some()));
    }
    for items in by_scope.values() {
        report_scope_collisions("symbol", items, errors);
    }

    // 2. Class member collisions (exported fields + exported own methods).
    for (name, sym) in &entries {
        if let Symbol::Class(cls) = sym {
            let mut members = Vec::new();
            for prop in &cls.properties {
                let eff = prop
                    .explicit_name
                    .as_deref()
                    .unwrap_or(prop.name.as_str())
                    .to_string();
                members.push((
                    eff,
                    format!("{name}.{}", prop.name),
                    prop.explicit_name.is_some(),
                ));
            }
            for method in cls.static_methods.iter().chain(&cls.instance_methods) {
                let eff = method
                    .explicit_name
                    .as_deref()
                    .unwrap_or(method.name.as_str())
                    .to_string();
                members.push((
                    eff,
                    format!("{name}.{}", method.name),
                    method.explicit_name.is_some(),
                ));
            }
            report_scope_collisions(&format!("member of `{name}`"), &members, errors);
        }
        if let Symbol::Enum(enm) = sym {
            let mut variants = Vec::new();
            for v in &enm.variants {
                let eff = v
                    .explicit_name
                    .as_deref()
                    .unwrap_or(v.name.as_str())
                    .to_string();
                variants.push((eff, format!("{name}.{}", v.name), v.explicit_name.is_some()));
            }
            report_scope_collisions(&format!("variant of `{name}`"), &variants, errors);
        }
    }
}

fn report_scope_collisions(kind: &str, items: &[(String, String, bool)], errors: &mut Vec<String>) {
    let mut seen: HashMap<&str, (&str, bool)> = HashMap::new();
    for (eff, orig, is_explicit) in items {
        if let Some(&(prev_orig, prev_explicit)) = seen.get(eff.as_str()) {
            if *is_explicit || prev_explicit {
                errors.push(format!(
                    "explicit rename collision: {kind} `{orig}` and `{prev_orig}` both map to `{eff}`"
                ));
            }
        } else {
            seen.insert(eff.as_str(), (orig.as_str(), *is_explicit));
        }
    }
}

#[cfg(test)]
mod tests {
    use baml_base::ClaimedIdentity;
    use baml_bcu::{
        BcuMeta, BridgeExportAttrs, BridgeRenameCase, COMPILER_VERSION, ExportedClassBody,
        ExportedEnumVariantAttrs, ExportedFieldAttrs, ExportedFunction, ExportedImpl, ExportedType,
        InlineMirSection, PackageInterface,
    };
    use baml_type::{
        ClassCrossing, FunctionParamMode, FunctionParamTy, Interface, Package, ParamTy, Ty,
        WireName, wire::Dependencies,
    };

    use super::*;

    fn empty_meta(name: &str) -> BcuMeta {
        BcuMeta {
            claimed: ClaimedIdentity {
                registry: None,
                organization: None,
                name: Some(name.to_string()),
            },
            compiler_version: COMPILER_VERSION.to_string(),
            dependencies: Dependencies::default(),
            rows: PackageInterface::default(),
            inline_mir: InlineMirSection::default(),
            quote_files: Vec::new(),
        }
    }

    fn fn_row(
        name: &str,
        params: Vec<(&str, Ty<WireName>)>,
        ret: Ty<WireName>,
        export: Option<BridgeExportAttrs>,
    ) -> ExportedFunction<WireName> {
        ExportedFunction {
            name: Name::new(name),
            docstring: None,
            params: params
                .into_iter()
                .map(|(n, ty)| FunctionParamTy {
                    name: Some(Name::new(n)),
                    ty,
                    mode: FunctionParamMode::Required,
                })
                .collect(),
            return_type: ret,
            callable_throws: Ty::Never,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            builtin_kind: None,
            is_language_internal: false,
            is_tagged_template_tag: false,
            origin: FunctionOrigin::UserDefined,
            inline: None,
            bridge_export: export,
        }
    }

    fn class_row(
        name: &str,
        fields: Vec<(&str, Ty<WireName>, Option<BridgeExportAttrs>)>,
        methods: Vec<ExportedFunction<WireName>>,
        export: Option<BridgeExportAttrs>,
    ) -> ExportedType<WireName> {
        ExportedType::Class {
            qtn: WireName::own(Vec::new(), Name::new(name)),
            docstring: None,
            body: ExportedClassBody::Fields(
                fields
                    .into_iter()
                    .map(|(n, ty, be)| {
                        (
                            Name::new(n),
                            ty,
                            ExportedFieldAttrs {
                                bridge_export: be,
                                ..Default::default()
                            },
                        )
                    })
                    .collect(),
            ),
            methods,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: false,
            crossing: ClassCrossing::Fields,
            json_omit_nulls: false,
            bridge_export: export,
        }
    }

    fn enum_row(
        name: &str,
        variants: Vec<(&str, Option<BridgeExportAttrs>)>,
        export: Option<BridgeExportAttrs>,
    ) -> ExportedType<WireName> {
        ExportedType::Enum {
            qtn: WireName::own(Vec::new(), Name::new(name)),
            docstring: None,
            variants: variants.iter().map(|(n, _)| Name::new(*n)).collect(),
            variant_attrs: variants
                .into_iter()
                .map(|(_, be)| ExportedEnumVariantAttrs {
                    bridge_export: be,
                    ..Default::default()
                })
                .collect(),
            bridge_export: export,
        }
    }

    fn single_pkg(meta: &BcuMeta) -> Vec<PoolPackage<'_>> {
        vec![PoolPackage {
            meta,
            language: None,
            edges: Vec::new(),
            label: Name::new("app"),
        }]
    }

    #[test]
    fn empty_export_set_errors() {
        let mut meta = empty_meta("app");
        meta.rows
            .functions
            .entry(Vec::new())
            .or_default()
            .insert(Name::new("helper"), fn_row("helper", vec![], Ty::Int, None));
        let err =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .unwrap_err()
                .to_string();
        assert!(
            err.contains("no symbols are marked with `@baml.bridge.Export`"),
            "{err}"
        );
    }

    #[test]
    fn partial_field_visibility_and_warnings() {
        let mut meta = empty_meta("app");
        let types = meta.rows.types.entry(Vec::new()).or_default();
        types.insert(
            Name::new("Secret"),
            class_row("Secret", vec![("k", Ty::String, None)], vec![], None),
        );
        // `Session` hides `secret` (slot 0) and exposes `user_id` (slot 1) -> constructible = false, field_slots = [1]
        types.insert(
            Name::new("Session"),
            class_row(
                "Session",
                vec![
                    (
                        "secret",
                        Ty::Class(WireName::own(Vec::new(), Name::new("Secret")), Box::new([])),
                        Some(BridgeExportAttrs {
                            visible: Some(false),
                            name: Some("ignored".into()),
                            ..Default::default()
                        }),
                    ),
                    ("user_id", Ty::String, None),
                ],
                vec![],
                Some(BridgeExportAttrs {
                    rename_all: Some(BridgeRenameCase::CamelCase),
                    ..Default::default()
                }),
            ),
        );
        // `Workspace` sets fields = false, bare `@Export` on `bad` warns, `visible = true` on `slug` exports!
        types.insert(
            Name::new("Workspace"),
            class_row(
                "Workspace",
                vec![
                    ("bad", Ty::String, Some(BridgeExportAttrs::default())),
                    (
                        "slug",
                        Ty::String,
                        Some(BridgeExportAttrs {
                            visible: Some(true),
                            ..Default::default()
                        }),
                    ),
                ],
                vec![],
                Some(BridgeExportAttrs {
                    fields: Some(false),
                    ..Default::default()
                }),
            ),
        );
        let res =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .expect("should succeed with warnings");

        assert_eq!(res.warnings.len(), 2, "{:?}", res.warnings);
        assert!(res.warnings.iter().any(|w| w.contains("Workspace.bad")));
        assert!(res.warnings.iter().any(|w| w.contains("Session.secret")));

        let sess_key = cg::Name::qualified(Package::Local, Vec::new(), Name::new("Session"));
        let sess_layout = &res.plan.exported_classes[&sess_key];
        assert_eq!(sess_layout.field_slots, vec![1]);
        assert!(!sess_layout.constructible);
        assert!(!sess_layout.opaque);
        let Symbol::Class(sess) = &res.pool[&sess_key] else {
            panic!("expected Session class");
        };
        assert_eq!(sess.properties.len(), 1);
        assert_eq!(sess.properties[0].name.as_str(), "user_id");
        assert_eq!(sess.properties[0].explicit_name.as_deref(), Some("userId"));
        assert!(!sess.constructible);
        assert!(!res.pool.contains_key(&cg::Name::qualified(
            Package::Local,
            Vec::new(),
            Name::new("Secret"),
        )));
    }

    #[test]
    fn orphan_member_tags_are_hard_errors() {
        let mut meta = empty_meta("app");
        let types = meta.rows.types.entry(Vec::new()).or_default();
        types.insert(
            Name::new("Hidden"),
            class_row(
                "Hidden",
                vec![(
                    "x",
                    Ty::Int,
                    Some(BridgeExportAttrs {
                        visible: Some(true),
                        ..Default::default()
                    }),
                )],
                vec![fn_row(
                    "ping",
                    vec![],
                    Ty::Int,
                    Some(BridgeExportAttrs::default()),
                )],
                None,
            ),
        );
        types.insert(
            Name::new("HiddenEnum"),
            enum_row(
                "HiddenEnum",
                vec![(
                    "A",
                    Some(BridgeExportAttrs {
                        name: Some("Alpha".into()),
                        ..Default::default()
                    }),
                )],
                None,
            ),
        );
        meta.rows.functions.entry(Vec::new()).or_default().insert(
            Name::new("ok"),
            fn_row("ok", vec![], Ty::Int, Some(BridgeExportAttrs::default())),
        );
        let err =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .unwrap_err()
                .to_string();
        assert!(err.contains("Hidden.x"), "{err}");
        assert!(err.contains("Hidden.ping"), "{err}");
        assert!(err.contains("HiddenEnum.A"), "{err}");
    }

    #[test]
    fn go_lowercase_rename_and_collisions_are_hard_errors() {
        let mut meta = empty_meta("app");
        let fns = meta.rows.functions.entry(Vec::new()).or_default();
        fns.insert(
            Name::new("get_user"),
            fn_row(
                "get_user",
                vec![],
                Ty::Int,
                Some(BridgeExportAttrs {
                    rename: Some(BridgeRenameCase::CamelCase),
                    ..Default::default()
                }),
            ),
        );
        fns.insert(
            Name::new("getUser"),
            fn_row(
                "getUser",
                vec![],
                Ty::Int,
                Some(BridgeExportAttrs::default()),
            ),
        );
        let err = pool_from_bmeta_for_bridge(
            &single_pkg(&meta),
            0,
            &BridgeExportOptions {
                export_packages: Vec::new(),
                require_uppercase_exports: true,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("starts with a lowercase letter"), "{err}");

        // Non-Go still rejects explicit rename collision (`get_user` -> `getUser` collides with `getUser`)
        let err2 =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .unwrap_err()
                .to_string();
        assert!(err2.contains("explicit rename collision"), "{err2}");
    }

    #[test]
    fn third_party_export_packages_opaque_default_fields_true_and_silent_method_omit() {
        // dep_b (unlisted)
        let mut dep_b = empty_meta("dep_b");
        dep_b.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Transport"),
            class_row("Transport", vec![("fd", Ty::Int, None)], vec![], None),
        );

        // dep_a (listed in export_packages) depends on dep_b
        let mut dep_a = empty_meta("dep_a");
        let dep_b_slot = dep_a.dependencies.add_direct(Name::new("dep_b"), [0u8; 32]);
        let dep_a_types = dep_a.rows.types.entry(Vec::new()).or_default();
        dep_a_types.insert(
            Name::new("Customer"),
            class_row(
                "Customer",
                vec![("raw_key", Ty::String, None)],
                vec![
                    fn_row("id", vec![], Ty::String, Some(BridgeExportAttrs::default())),
                    fn_row(
                        "raw_transport",
                        vec![],
                        Ty::Class(
                            WireName::qualified(dep_b_slot, Vec::new(), Name::new("Transport")),
                            Box::new([]),
                        ),
                        Some(BridgeExportAttrs::default()),
                    ),
                ],
                None,
            ),
        );
        dep_a_types.insert(
            Name::new("Address"),
            class_row(
                "Address",
                vec![("street", Ty::String, None)],
                vec![],
                Some(BridgeExportAttrs {
                    fields: Some(true),
                    ..Default::default()
                }),
            ),
        );
        dep_a_types.insert(
            Name::new("Currency"),
            enum_row("Currency", vec![("USD", None), ("EUR", None)], None),
        );

        // root app depends on dep_a
        let mut app = empty_meta("app");
        let dep_a_slot = app.dependencies.add_direct(Name::new("dep_a"), [0u8; 32]);
        let fns = app.rows.functions.entry(Vec::new()).or_default();
        fns.insert(
            Name::new("get_cust"),
            fn_row(
                "get_cust",
                vec![],
                Ty::Class(
                    WireName::qualified(dep_a_slot, Vec::new(), Name::new("Customer")),
                    Box::new([]),
                ),
                Some(BridgeExportAttrs::default()),
            ),
        );
        fns.insert(
            Name::new("get_addr"),
            fn_row(
                "get_addr",
                vec![],
                Ty::Class(
                    WireName::qualified(dep_a_slot, Vec::new(), Name::new("Address")),
                    Box::new([]),
                ),
                Some(BridgeExportAttrs::default()),
            ),
        );
        fns.insert(
            Name::new("get_curr"),
            fn_row(
                "get_curr",
                vec![],
                Ty::Enum(WireName::qualified(
                    dep_a_slot,
                    Vec::new(),
                    Name::new("Currency"),
                )),
                Some(BridgeExportAttrs::default()),
            ),
        );

        let pkgs = vec![
            PoolPackage {
                meta: &app,
                language: None,
                edges: vec![(Name::new("dep_a"), 1)],
                label: Name::new("app"),
            },
            PoolPackage {
                meta: &dep_a,
                language: None,
                edges: vec![(Name::new("dep_b"), 2)],
                label: Name::new("dep_a"),
            },
            PoolPackage {
                meta: &dep_b,
                language: None,
                edges: Vec::new(),
                label: Name::new("dep_b"),
            },
        ];

        // Without dep_a in export_packages -> build error
        let err = pool_from_bmeta_for_bridge(&pkgs, 0, &BridgeExportOptions::default())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not listed in `[bridge.<name>.export].export_packages`"),
            "{err}"
        );

        // With dep_a in export_packages -> succeeds!
        let res = pool_from_bmeta_for_bridge(
            &pkgs,
            0,
            &BridgeExportOptions {
                export_packages: vec!["dep_a".into()],
                require_uppercase_exports: false,
            },
        )
        .expect("dep_a listed");

        let cust_key = cg::Name::qualified(
            Package::Dep(Name::new("dep_a")),
            Vec::new(),
            Name::new("Customer"),
        );
        let addr_key = cg::Name::qualified(
            Package::Dep(Name::new("dep_a")),
            Vec::new(),
            Name::new("Address"),
        );
        let curr_key = cg::Name::qualified(
            Package::Dep(Name::new("dep_a")),
            Vec::new(),
            Name::new("Currency"),
        );

        // Customer: default fields=false (opaque), `id` exported, `raw_transport` silently omitted!
        assert!(res.plan.exported_classes[&cust_key].opaque);
        assert!(res.plan.exported_classes[&cust_key].field_slots.is_empty());
        assert!(res.plan.exported_methods[&cust_key].contains(&Name::new("id")));
        assert!(!res.plan.exported_methods[&cust_key].contains(&Name::new("raw_transport")));

        // Address: explicit fields=true -> constructible with street field
        assert!(!res.plan.exported_classes[&addr_key].opaque);
        assert_eq!(res.plan.exported_classes[&addr_key].field_slots, vec![0]);
        assert!(res.plan.exported_classes[&addr_key].constructible);

        // Currency: 3p enum exported normally
        assert!(res.plan.exported_enums.contains(&curr_key));
    }

    #[test]
    fn interfaces_auto_export_hidden_implementors_pruned_and_3way_leak_stripped() {
        let mut meta = empty_meta("app");
        let types = meta.rows.types.entry(Vec::new()).or_default();
        types.insert(
            Name::new("Secret"),
            class_row("Secret", vec![("k", Ty::String, None)], vec![], None),
        );
        types.insert(
            Name::new("HiddenImpl"),
            class_row("HiddenImpl", vec![("n", Ty::String, None)], vec![], None),
        );
        types.insert(
            Name::new("Vault"),
            class_row(
                "Vault",
                vec![("id", Ty::String, None)],
                vec![],
                Some(BridgeExportAttrs::default()),
            ),
        );
        let t_param = ParamTy::new(1, Name::new("T"));
        types.insert(
            Name::new("Container"),
            ExportedType::Interface {
                qtn: WireName::own(Vec::new(), Name::new("Container")),
                docstring: None,
                self_param: ParamTy::new(0, Name::new("Self")),
                generic_params: vec![t_param.clone()],
                param_bounds: vec![Vec::new()],
                requires: Vec::new(),
                associated_types: Vec::new(),
                fields: Vec::new(),
                required_methods: vec![fn_row(
                    "peek",
                    vec![("self", Ty::TypeVar(ParamTy::new(0, Name::new("Self"))))],
                    Ty::TypeVar(t_param),
                    None,
                )],
                default_methods: Vec::new(),
                in_class_only: false,
                default_impl: None,
            },
        );
        // HiddenImpl implements Container<int>
        meta.rows.impls.push(ExportedImpl {
            interface: Interface {
                name: WireName::own(Vec::new(), Name::new("Container")),
                generics: Box::new([Ty::Int]),
                associated_types: Box::new([]),
            },
            for_ty_pattern: Ty::Class(
                WireName::own(Vec::new(), Name::new("HiddenImpl")),
                Box::new([]),
            ),
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            associated_types: Vec::new(),
            field_links: Vec::new(),
            methods: Vec::new(),
        });
        // Vault (exported) implements Container<Secret> (3-way leak -> silently stripped!)
        meta.rows.impls.push(ExportedImpl {
            interface: Interface {
                name: WireName::own(Vec::new(), Name::new("Container")),
                generics: Box::new([Ty::Class(
                    WireName::own(Vec::new(), Name::new("Secret")),
                    Box::new([]),
                )]),
                associated_types: Box::new([]),
            },
            for_ty_pattern: Ty::Class(WireName::own(Vec::new(), Name::new("Vault")), Box::new([])),
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            associated_types: Vec::new(),
            field_links: Vec::new(),
            methods: Vec::new(),
        });
        // Exported function returns Container<int> -> auto-exports Container!
        meta.rows.functions.entry(Vec::new()).or_default().insert(
            Name::new("get_container"),
            fn_row(
                "get_container",
                vec![],
                Ty::Interface(
                    WireName::own(Vec::new(), Name::new("Container")),
                    Box::new([Ty::Int]),
                    Box::new([]),
                ),
                Some(BridgeExportAttrs::default()),
            ),
        );
        // Also test `_`-prefixed non-recursive alias inlining!
        meta.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("_AliasInt"),
            ExportedType::TypeAlias {
                qtn: WireName::own(Vec::new(), Name::new("_AliasInt")),
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                resolved: Ty::Int,
            },
        );
        meta.rows.functions.entry(Vec::new()).or_default().insert(
            Name::new("get_num"),
            fn_row(
                "get_num",
                vec![],
                Ty::TypeAlias(WireName::own(Vec::new(), Name::new("_AliasInt"))),
                Some(BridgeExportAttrs::default()),
            ),
        );

        let res =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .expect("should auto-export Container and strip 3-way leak");

        let iface_key = cg::Name::qualified(Package::Local, Vec::new(), Name::new("Container"));
        assert!(res.plan.exported_interfaces.contains(&iface_key));
        let Symbol::Interface(iface) = &res.pool[&iface_key] else {
            panic!("expected Container interface");
        };
        assert!(
            iface.implementations.is_empty(),
            "both HiddenImpl and 3-way-leaking Vault must be stripped"
        );

        let fn_key = cg::Name::qualified(Package::Local, Vec::new(), Name::new("get_num"));
        let Symbol::Function(f) = &res.pool[&fn_key] else {
            panic!("expected get_num");
        };
        assert_eq!(f.return_type, cg::Ty::Int, "_AliasInt should be inlined");
        assert!(!res.pool.contains_key(&cg::Name::qualified(
            Package::Local,
            Vec::new(),
            Name::new("_AliasInt"),
        )));
    }

    #[test]
    fn generic_bound_concrete_type_arg_requires_export() {
        let mut meta = empty_meta("app");
        meta.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Secret"),
            class_row("Secret", vec![("tok", Ty::String, None)], vec![], None),
        );
        meta.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Container"),
            ExportedType::Interface {
                qtn: WireName::own(Vec::new(), Name::new("Container")),
                docstring: None,
                self_param: ParamTy::new(0, Name::new("Self")),
                generic_params: vec![ParamTy::new(1, Name::new("T"))],
                param_bounds: vec![vec![]],
                requires: Vec::new(),
                associated_types: Vec::new(),
                fields: Vec::new(),
                required_methods: Vec::new(),
                default_methods: Vec::new(),
                in_class_only: false,
                default_impl: None,
            },
        );
        let mut f = fn_row(
            "leak_bound",
            vec![("x", Ty::TypeVar(ParamTy::new(0, Name::new("T"))))],
            Ty::Int,
            Some(BridgeExportAttrs::default()),
        );
        f.generic_params = vec![ParamTy::new(0, Name::new("T"))];
        f.generic_param_bounds = vec![vec![Interface {
            name: WireName::own(Vec::new(), Name::new("Container")),
            generics: Box::new([Ty::Class(
                WireName::own(Vec::new(), Name::new("Secret")),
                Box::new([]),
            )]),
            associated_types: Box::new([]),
        }]];
        meta.rows
            .functions
            .entry(Vec::new())
            .or_default()
            .insert(Name::new("leak_bound"), f);

        let err =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .expect_err("bound referencing unexported Secret must fail");
        let msg = err.to_string();
        assert!(msg.contains("Secret"), "expected Secret in error: {msg}");
    }

    #[test]
    fn specialized_impl_edges_distinguish_interface_args() {
        let mut meta = empty_meta("app");
        meta.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Secret"),
            class_row("Secret", vec![("v", Ty::Int, None)], vec![], None),
        );
        meta.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Val"),
            class_row(
                "Val",
                vec![("x", Ty::Int, None)],
                vec![],
                Some(BridgeExportAttrs::default()),
            ),
        );
        meta.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Into"),
            ExportedType::Interface {
                qtn: WireName::own(Vec::new(), Name::new("Into")),
                docstring: None,
                self_param: ParamTy::new(0, Name::new("Self")),
                generic_params: vec![ParamTy::new(1, Name::new("T"))],
                param_bounds: vec![vec![]],
                requires: Vec::new(),
                associated_types: Vec::new(),
                fields: Vec::new(),
                required_methods: Vec::new(),
                default_methods: Vec::new(),
                in_class_only: false,
                default_impl: None,
            },
        );
        // Val implements Into<int> (valid) AND Val implements Into<Secret> (3-way leak -> stripped)
        meta.rows.impls.push(ExportedImpl {
            interface: Interface {
                name: WireName::own(Vec::new(), Name::new("Into")),
                generics: Box::new([Ty::Int]),
                associated_types: Box::new([]),
            },
            for_ty_pattern: Ty::Class(WireName::own(Vec::new(), Name::new("Val")), Box::new([])),
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            associated_types: Vec::new(),
            field_links: Vec::new(),
            methods: Vec::new(),
        });
        meta.rows.impls.push(ExportedImpl {
            interface: Interface {
                name: WireName::own(Vec::new(), Name::new("Into")),
                generics: Box::new([Ty::Class(
                    WireName::own(Vec::new(), Name::new("Secret")),
                    Box::new([]),
                )]),
                associated_types: Box::new([]),
            },
            for_ty_pattern: Ty::Class(WireName::own(Vec::new(), Name::new("Val")), Box::new([])),
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            associated_types: Vec::new(),
            field_links: Vec::new(),
            methods: Vec::new(),
        });

        let res =
            pool_from_bmeta_for_bridge(&single_pkg(&meta), 0, &BridgeExportOptions::default())
                .expect("Val implements Into<int> should survive while Into<Secret> is stripped");

        let val_name = cg::Name::qualified(Package::Local, Vec::new(), Name::new("Val"));
        let into_name = cg::Name::qualified(Package::Local, Vec::new(), Name::new("Into"));
        let secret_name = cg::Name::qualified(Package::Local, Vec::new(), Name::new("Secret"));
        let int_edge = ImplEdgeKey {
            class: val_name.clone(),
            interface: into_name.clone(),
            for_ty: cg::Ty::Class(val_name.clone(), Box::new([])),
            interface_args: vec![cg::Ty::Int],
        };
        let secret_edge = ImplEdgeKey {
            class: val_name.clone(),
            interface: into_name,
            for_ty: cg::Ty::Class(val_name, Box::new([])),
            interface_args: vec![cg::Ty::Class(secret_name, Box::new([]))],
        };
        assert!(res.plan.exported_impl_edges.contains(&int_edge));
        assert!(!res.plan.exported_impl_edges.contains(&secret_edge));
    }

    #[test]
    fn foreign_method_returning_interface_with_unlisted_requires_is_silently_omitted() {
        let mut unlisted = empty_meta("unlisted");
        unlisted.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("SecretIface"),
            ExportedType::Interface {
                qtn: WireName::own(Vec::new(), Name::new("SecretIface")),
                docstring: None,
                self_param: ParamTy::new(0, Name::new("Self")),
                generic_params: Vec::new(),
                param_bounds: Vec::new(),
                requires: Vec::new(),
                associated_types: Vec::new(),
                fields: Vec::new(),
                required_methods: Vec::new(),
                default_methods: Vec::new(),
                in_class_only: false,
                default_impl: None,
            },
        );

        let mut dep = empty_meta("dep");
        dep.dependencies = baml_type::wire::Dependencies {
            entries: vec![baml_type::wire::Locator::Package {
                digest: [0; 32],
                edges: Vec::new(),
            }],
            own: vec![baml_type::wire::Edge {
                name: Name::new("unlisted"),
                to: baml_type::wire::DepSlot(1),
            }],
        };
        // PublicIface in `dep` requires `unlisted.SecretIface`.
        dep.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("PublicIface"),
            ExportedType::Interface {
                qtn: WireName::own(Vec::new(), Name::new("PublicIface")),
                docstring: None,
                self_param: ParamTy::new(0, Name::new("Self")),
                generic_params: Vec::new(),
                param_bounds: Vec::new(),
                requires: vec![Interface {
                    name: WireName::qualified(
                        baml_type::wire::DepSlot(1),
                        Vec::new(),
                        Name::new("SecretIface"),
                    ),
                    generics: Box::new([]),
                    associated_types: Box::new([]),
                }],
                associated_types: Vec::new(),
                fields: Vec::new(),
                required_methods: Vec::new(),
                default_methods: Vec::new(),
                in_class_only: false,
                default_impl: None,
            },
        );
        dep.rows.types.entry(Vec::new()).or_default().insert(
            Name::new("Client"),
            class_row(
                "Client",
                vec![],
                vec![
                    fn_row(
                        "ok_method",
                        vec![],
                        Ty::Int,
                        Some(BridgeExportAttrs::default()),
                    ),
                    fn_row(
                        "leaky_iface",
                        vec![],
                        Ty::Interface(
                            WireName::own(Vec::new(), Name::new("PublicIface")),
                            Box::new([]),
                            Box::new([]),
                        ),
                        Some(BridgeExportAttrs::default()),
                    ),
                ],
                None,
            ),
        );

        let mut root = empty_meta("app");
        root.dependencies = baml_type::wire::Dependencies {
            entries: vec![baml_type::wire::Locator::Package {
                digest: [0; 32],
                edges: Vec::new(),
            }],
            own: vec![baml_type::wire::Edge {
                name: Name::new("dep"),
                to: baml_type::wire::DepSlot(1),
            }],
        };
        root.rows.functions.entry(Vec::new()).or_default().insert(
            Name::new("get_client"),
            fn_row(
                "get_client",
                vec![],
                Ty::Class(
                    WireName::qualified(
                        baml_type::wire::DepSlot(1),
                        Vec::new(),
                        Name::new("Client"),
                    ),
                    Box::new([]),
                ),
                Some(BridgeExportAttrs::default()),
            ),
        );

        let packages = vec![
            PoolPackage {
                meta: &root,
                language: None,
                edges: vec![(Name::new("dep"), 1)],
                label: Name::new("app"),
            },
            PoolPackage {
                meta: &dep,
                language: None,
                edges: vec![(Name::new("unlisted"), 2)],
                label: Name::new("dep"),
            },
            PoolPackage {
                meta: &unlisted,
                language: None,
                edges: vec![],
                label: Name::new("unlisted"),
            },
        ];
        let res = pool_from_bmeta_for_bridge(
            &packages,
            0,
            &BridgeExportOptions {
                export_packages: vec!["dep".to_string()],
                require_uppercase_exports: false,
            },
        )
        .expect(
            "foreign method returning interface with unlisted requires must be silently omitted",
        );

        let client_key = cg::Name::qualified(
            Package::Dep(Name::new("dep")),
            Vec::new(),
            Name::new("Client"),
        );
        let methods = &res.plan.exported_methods[&client_key];
        assert!(methods.contains(&Name::new("ok_method")));
        assert!(
            !methods.contains(&Name::new("leaky_iface")),
            "leaky_iface should be silently omitted, got {methods:?}"
        );
    }
}
