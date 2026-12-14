//! An `implements` block's rule: what the block provides, lowered directly into
//! `baml_bcu::mir::ImplRule` (`TypeDefId` / `FuncId` / `TyTemplate`).

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    file_package::file_package,
    item_data::{
        AssociatedTypeBindingData, InterfaceFieldLinkData, class_data, function_data,
        impl_block_data, impl_enclosing_class,
    },
    loc::{DeclRef, ImplLoc},
    package::{located_head, owns_no_slot},
    type_ref::{TypeRefId, TypeRefStore},
};
use baml_compiler2_hir_ty::{extern_loc::InterfaceRef, layout};
use baml_type::{DeclName, ParamTy, PathName, Ty, TypeName};

use crate::{
    BcuLookup, ImplRule, ModuleInterner, RuntimeInterfaceBound, RuntimeLowering, tir2_to_template,
};

/// Generic-parameter bound sets, keyed by the declared parameter.
type ImplBoundsMap = rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>;

/// A lowered interface type split into its head plus its args / associated
/// bindings as `DeclName`-headed templates (generic params → `TypeArgRef`).
struct IfaceParts {
    head: DeclName,
    wire: TypeName,
    args: Vec<baml_type::TyTemplate<DeclName>>,
    assoc: Vec<(Name, baml_type::TyTemplate<DeclName>)>,
}

/// `None` when `iface_ty` is not an interface type.
fn split_interface(
    iface_ty: &Ty,
    resolved: &RuntimeLowering<'_>,
    generics: &[ParamTy],
) -> Option<IfaceParts> {
    let Ty::Interface(head, args, assoc) = iface_ty else {
        return None;
    };
    let template = |t: &Ty| tir2_to_template(t, resolved, generics);
    Some(IfaceParts {
        head: head.clone(),
        wire: resolved.wire(head),
        args: args.iter().map(template).collect(),
        assoc: assoc
            .iter()
            .map(|(name, t)| (name.clone(), template(t)))
            .collect(),
    })
}

/// A bound located from the block's package: the form its conjunction is
/// ordered by. Its `Debug` rendering is the sort key, so it has the shape of
/// the wire's spelled bound.
#[derive(Debug)]
struct SpelledBound {
    #[expect(dead_code, reason = "read through the derived `Debug` sort key")]
    interface: PathName,
    #[expect(dead_code, reason = "read through the derived `Debug` sort key")]
    args: Vec<baml_type::TyTemplate<PathName>>,
    #[expect(dead_code, reason = "read through the derived `Debug` sort key")]
    assoc: Vec<(Name, baml_type::TyTemplate<PathName>)>,
}

/// Canonical sort key for a `DeclName`-headed bound conjunction, located from
/// `body_root`.
#[doc(hidden)]
pub fn bound_sort_key_decl(
    db: &dyn crate::Db,
    body_root: SourceRoot,
    interface: &DeclName,
    args: &[baml_type::TyTemplate<DeclName>],
    assoc: &[(Name, baml_type::TyTemplate<DeclName>)],
) -> String {
    let mut locate = |decl: &DeclName| located_head(db, body_root, decl);
    format!(
        "{:?}",
        SpelledBound {
            interface: locate(interface),
            args: args.iter().map(|arg| arg.map_heads(&mut locate)).collect(),
            assoc: assoc
                .iter()
                .map(|(name, ty)| (name.clone(), ty.map_heads(&mut locate)))
                .collect(),
        }
    )
}

/// The key a bound conjunction is sorted by: the `Debug` rendering of the
/// bound located from `body_root`.
#[doc(hidden)]
pub fn bound_sort_key<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body_root: SourceRoot,
    bound: &RuntimeInterfaceBound,
) -> String {
    let interface = lookup
        .resolve_type_def(bound.interface)
        .expect("bound interface TypeDefId resolves");
    let args: Vec<_> = bound
        .args
        .iter()
        .map(|arg| lookup.resolve_template(arg))
        .collect();
    let assoc: Vec<_> = bound
        .assoc
        .iter()
        .map(|(name, ty)| (name.clone(), lookup.resolve_template(ty)))
        .collect();
    bound_sort_key_decl(lookup.db(), body_root, &interface, &args, &assoc)
}

/// Build the [`ImplRule`] of one `implements` block, interning all type and
/// function references into `interner`.
///
/// `None` drops the rule whole, never a partial one, and every such case is
/// a diagnosed program that never reaches a runnable artifact.
pub(crate) fn build_impl_rule<'db>(
    db: &'db dyn crate::Db,
    impl_loc: ImplLoc<'db>,
    interner: &mut ModuleInterner<'db>,
) -> Option<ImplRule> {
    let body_root = file_package(db, impl_loc.file(db)).root;
    let resolved = RuntimeLowering::of(db, body_root);
    let block = impl_block_data(db, impl_loc);
    let store = &block.type_refs;
    let impl_params = baml_compiler2_hir_ty::lower::impl_frame(db, impl_loc);
    let impl_bounds = baml_compiler2_hir_ty::lower::impl_generic_bounds(db, impl_loc);
    let iface_ty = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, impl_loc.file(db))
        .with_frame(impl_params.clone())
        .with_bounds(impl_bounds.clone())
        .lower_type_ref_at(
            store,
            block.interface_target,
            baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
        );
    let iface_ty = baml_compiler2_hir_ty::lower::reject_holes(&iface_ty);
    let target = split_interface(&iface_ty, &resolved, &impl_params)?;
    let interface_ref = layout::interface_ref_of(db, &target.head).unwrap_or_else(|| {
        unreachable!(
            "the lowered target `{}` names an interface no lane declares",
            target.wire
        )
    });
    let for_ty = baml_compiler2_hir_ty::lower::impl_self_ty(db, impl_loc);
    let for_ty_pattern_decl = tir2_to_template(&for_ty, &resolved, &impl_params);
    let (declared_generics, _) =
        baml_compiler2_hir::item_data::impl_declared_generics(db, impl_loc);
    let declared_bound_count: usize = declared_generics.iter().map(|g| g.bounds.len()).sum();
    let lowered_bound_count: usize = impl_params
        .iter()
        .map(|param| impl_bounds.get(param).map_or(0, Vec::len))
        .sum();
    if lowered_bound_count != declared_bound_count {
        return None;
    }
    let generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>> = impl_params
        .iter()
        .map(|param| {
            let mut decl_bounds: Vec<IfaceParts> = impl_bounds
                .get(param)
                .into_iter()
                .flatten()
                .map(|bound| split_interface(&bound.to_ty(), &resolved, &impl_params))
                .collect::<Option<_>>()?;
            decl_bounds.sort_by_cached_key(|parts| {
                bound_sort_key_decl(db, body_root, &parts.head, &parts.args, &parts.assoc)
            });
            let bounds = decl_bounds
                .into_iter()
                .map(|parts| RuntimeInterfaceBound {
                    interface: interner.intern_type_def(&parts.head),
                    args: parts
                        .args
                        .iter()
                        .map(|t| interner.intern_template(t))
                        .collect(),
                    assoc: parts
                        .assoc
                        .iter()
                        .map(|(n, t)| (n.clone(), interner.intern_template(t)))
                        .collect(),
                })
                .collect();
            Some(bounds)
        })
        .collect::<Option<_>>()?;
    let mut interface_assoc_decl = target.assoc;
    interface_assoc_decl.extend(block_associated_bindings(
        db,
        impl_loc,
        &block.type_refs,
        &block.associated_type_bindings,
        &impl_params,
        &impl_bounds,
        &resolved,
    ));
    let Ty::Interface(_, iface_arg_tys, _) = &iface_ty else {
        unreachable!("split_interface matched an interface")
    };
    complete_interface_assoc(
        db,
        interface_ref,
        &mut interface_assoc_decl,
        iface_arg_tys,
        &for_ty,
        &impl_params,
        &resolved,
    );
    let field_links = field_links(
        db,
        impl_loc,
        interface_ref,
        &target.wire,
        &block.field_links,
    )?;

    let interface = interner.intern_interface(interface_ref);
    let for_ty_pattern = interner.intern_template(&for_ty_pattern_decl);
    let interface_args = target
        .args
        .iter()
        .map(|arg| interner.intern_template(arg))
        .collect();
    let interface_assoc = interface_assoc_decl
        .iter()
        .map(|(name, ty)| (name.clone(), interner.intern_template(ty)))
        .collect();
    let methods = block
        .methods
        .iter()
        .copied()
        .filter(|&method| !owns_no_slot(db, method))
        .map(|method| {
            (
                function_data(db, method).name.clone(),
                interner.intern_func(DeclRef::Source(method)),
            )
        })
        .collect();

    Some(ImplRule {
        interface,
        for_ty_pattern,
        generic_param_bounds,
        interface_args,
        interface_assoc,
        generic_arity: impl_params.len(),
        methods,
        field_links,
    })
}

fn block_associated_bindings<'db>(
    db: &'db dyn crate::Db,
    impl_loc: ImplLoc<'db>,
    store: &TypeRefStore,
    bindings: &[AssociatedTypeBindingData],
    generics: &[ParamTy],
    bounds: &ImplBoundsMap,
    resolved: &RuntimeLowering<'_>,
) -> Vec<(Name, baml_type::TyTemplate<DeclName>)> {
    let canonical = baml_compiler2_hir_ty::interfaces::impl_data(db, impl_loc)
        .as_ref()
        .ok();
    let loc_free = baml_compiler2_hir_ty::impls::impl_facts(db, impl_loc).for_display();
    let lower = |id: TypeRefId| -> Ty {
        baml_compiler2_hir_ty::lower::reject_holes(
            &baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, impl_loc.file(db))
                .with_frame(generics.to_vec())
                .with_bounds(bounds.clone())
                .lower_type_ref(store, id),
        )
    };
    bindings
        .iter()
        .filter_map(|binding| {
            let ty = canonical
                .and_then(|data| {
                    data.associated_types
                        .iter()
                        .find(|(name, _)| *name == binding.name)
                        .map(|(_, ty)| ty.clone())
                })
                .or_else(|| {
                    loc_free.and_then(|facts| {
                        facts
                            .associated_types
                            .iter()
                            .find(|(name, _)| *name == binding.name)
                            .map(|(_, ty)| ty.to_plain())
                    })
                })
                .or_else(|| binding.type_ref.map(lower))?;
            Some((
                binding.name.clone(),
                tir2_to_template(&ty, resolved, generics),
            ))
        })
        .collect()
}

fn complete_interface_assoc<'db>(
    db: &'db dyn crate::Db,
    interface: InterfaceRef<'db>,
    interface_assoc: &mut Vec<(Name, baml_type::TyTemplate<DeclName>)>,
    iface_arg_tys: &[Ty],
    for_ty: &Ty,
    generics: &[ParamTy],
    resolved: &RuntimeLowering<'_>,
) {
    let decls = layout::interface_assoc_decls(db, interface);
    for (name, default) in &decls.members {
        if interface_assoc.iter().any(|(bound, _)| bound == name) {
            continue;
        }
        let Some(default) = default else {
            continue;
        };
        let mut bindings: rustc_hash::FxHashMap<ParamTy, Ty> = rustc_hash::FxHashMap::default();
        bindings.insert(decls.self_param.clone(), for_ty.clone());
        for (param, arg) in decls.params.iter().zip(iface_arg_tys) {
            bindings.insert(param.clone(), arg.clone());
        }
        let completed = baml_type::unify::substitute_ty(default, &bindings);
        interface_assoc.push((
            name.clone(),
            tir2_to_template(&completed, resolved, generics),
        ));
    }
}

fn field_links<'db>(
    db: &'db dyn crate::Db,
    impl_loc: ImplLoc<'db>,
    interface: InterfaceRef<'db>,
    iface_tn: &TypeName,
    links: &[InterfaceFieldLinkData],
) -> Option<Box<[u32]>> {
    let declared = layout::interface_field_names(db, interface);
    if declared.is_empty() {
        return Some(Box::default());
    }
    let Some(class) = impl_enclosing_class(db, impl_loc) else {
        debug_assert!(
            false,
            "out-of-body impl of field-bearing interface `{iface_tn}` should be rejected by E0126",
        );
        return None;
    };
    declared
        .iter()
        .map(|iface_field| {
            let class_field = links
                .iter()
                .find(|link| link.interface_field == *iface_field)
                .map_or(iface_field, |link| &link.class_field);
            let slot = layout::class_field_index(db, DeclRef::Source(class), class_field);
            debug_assert!(
                slot.is_some(),
                "interface `{iface_tn}` field `{iface_field}` links to `{}.{class_field}`, which \
                 has no runtime slot",
                class_data(db, class).name,
            );
            slot
        })
        .collect()
}
