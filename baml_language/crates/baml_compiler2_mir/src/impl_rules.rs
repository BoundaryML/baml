//! An `implements` block's rule: what the block provides, lowered directly into
//! `baml_bcu::mir::ImplRule` (`TypeDefId` / `FuncId` / `TyTemplate`).

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    file_package::file_package,
    item_data::{
        InterfaceFieldLinkData, class_data, function_data, impl_block_data, impl_enclosing_class,
    },
    loc::{DeclRef, ImplLoc},
    package::{located_head, owns_no_slot},
};
use baml_compiler2_hir_ty::{
    extern_loc::InterfaceRef,
    impls::{associated_types, impl_facts},
    layout,
};
use baml_type::{DeclName, ParamTy, PathName, TypeName, interned::ClosedInterface};

use crate::{ImplRule, ModuleInterner, RuntimeInterfaceBound, RuntimeLowering, tir2_to_template};

/// An interface reference split into its head plus its args / associated
/// bindings as `DeclName`-headed templates (generic params → `TypeArgRef`).
struct IfaceParts {
    head: DeclName,
    wire: TypeName,
    args: Vec<baml_type::TyTemplate<DeclName>>,
    assoc: Vec<(Name, baml_type::TyTemplate<DeclName>)>,
}

fn split_interface(
    interface: &ClosedInterface,
    resolved: &RuntimeLowering<'_>,
    generics: &[ParamTy],
) -> IfaceParts {
    let interface = interface.to_plain();
    let template = |t: &baml_type::Ty| tir2_to_template(t, resolved, generics);
    IfaceParts {
        wire: resolved.wire(&interface.name),
        args: interface.generics.iter().map(template).collect(),
        assoc: interface
            .associated_types
            .iter()
            .map(|(name, t)| (name.clone(), template(t)))
            .collect(),
        head: interface.name,
    }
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
    let header = impl_facts(db, impl_loc).resolved()?;
    let impl_params: Vec<ParamTy> = header
        .generic_params
        .iter()
        .map(|(param, _)| param.clone())
        .collect();
    let target = split_interface(&header.interface, &resolved, &impl_params);
    let interface_ref = layout::interface_ref_of(db, &target.head).unwrap_or_else(|| {
        unreachable!(
            "the lowered target `{}` names an interface no lane declares",
            target.wire
        )
    });
    let for_ty_pattern_decl =
        tir2_to_template(&header.for_ty_pattern.to_plain(), &resolved, &impl_params);
    let (declared_generics, _) =
        baml_compiler2_hir::item_data::impl_declared_generics(db, impl_loc);
    let declared_bound_count: usize = declared_generics.iter().map(|g| g.bounds.len()).sum();
    let lowered_bound_count: usize = header
        .generic_params
        .iter()
        .map(|(_, bounds)| bounds.len())
        .sum();
    if lowered_bound_count != declared_bound_count {
        return None;
    }
    let generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>> = header
        .generic_params
        .iter()
        .map(|(_, bounds)| {
            let mut decl_bounds: Vec<IfaceParts> = bounds
                .iter()
                .map(|bound| split_interface(bound, &resolved, &impl_params))
                .collect();
            decl_bounds.sort_by_cached_key(|parts| {
                bound_sort_key_decl(db, body_root, &parts.head, &parts.args, &parts.assoc)
            });
            decl_bounds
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
                .collect()
        })
        .collect();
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
    let interface_assoc = associated_types(db, DeclRef::Source(impl_loc))
        .iter()
        .map(|(name, ty)| {
            let ty = tir2_to_template(&ty.to_plain(), &resolved, &impl_params);
            (name.clone(), interner.intern_template(&ty))
        })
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
