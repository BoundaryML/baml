//! An `implements` block's rule: what the block provides, with every
//! declaration it names kept as an identity, as one query every consumer of
//! MIR reads.

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    file_package::file_package,
    item_data::{
        AssociatedTypeBindingData, InterfaceFieldLinkData, class_data, function_data,
        impl_block_data, impl_enclosing_class,
    },
    loc::{DeclRef, FunctionLoc, ImplLoc},
    package::located_head,
    type_ref::{TypeRefId, TypeRefStore},
};
use baml_compiler2_hir_ty::{extern_loc::InterfaceRef, layout};
use baml_type::{DeclName, ParamTy, PathName, Ty, TypeName};

use crate::{RuntimeInterfaceBound, RuntimeLowering, TyTemplate, tir2_to_template};

/// One `implements` block's rule. ONE rule per block, whatever its spelling
/// (`TYPE_SYSTEM.md`: in-class and out-of-body impls are one form). The
/// subject decides only where the owner frame, bounds, and field table come
/// from: an in-class block borrows the enclosing CLASS's generics and links
/// its fields; a free block declares its own generics and never has fields
/// to link (E0126). A field-only (method-less) block still has a rule:
/// membership matters for reflection and bound checks even when there is
/// nothing to dispatch.
///
/// `(interface, for_ty_pattern, interface_args, generic_param_bounds)` is
/// the rule's coherence identity (unique per interface for accepted
/// programs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplRule<'db> {
    /// The implemented interface, wherever it is declared.
    pub interface: InterfaceRef<'db>,
    /// The implementor, as a template over the block's own generics.
    pub for_ty_pattern: TyTemplate,
    /// Each declared generic parameter's bound conjunction, in frame order,
    /// each conjunction canonically sorted so a written reorder cannot fork
    /// the rule's identity.
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
    /// The interface's arguments as the target writes them.
    pub interface_args: Vec<TyTemplate>,
    /// Every declared associated member: the target's written pins, the
    /// block's `type X = ..` bindings, and the interface's defaults
    /// completed at this implementor.
    pub interface_assoc: Vec<(Name, TyTemplate)>,
    /// How many type arguments every provided body is compiled against: the
    /// block's declared generics, which for an in-class block ARE the
    /// class's.
    pub generic_arity: usize,
    /// The block's provided methods, by name, in declaration order.
    pub methods: Vec<(Name, FunctionLoc<'db>)>,
    /// Per declared interface field, in the interface's field order, the
    /// class slot it reads.
    pub field_links: Box<[u32]>,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[expect(unsafe_code)]
unsafe impl salsa::SalsaValue for ImplRule<'_> {}

/// Generic-parameter bound sets, keyed by the declared parameter.
type ImplBoundsMap = rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>;

/// A lowered interface type split into its head plus its args / associated
/// bindings as templates (generic params → `TypeArgRef`).
struct IfaceParts {
    head: DeclName,
    wire: TypeName,
    args: Vec<TyTemplate>,
    assoc: Vec<(Name, TyTemplate)>,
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

/// The key a bound conjunction is sorted by: the `Debug` rendering of the
/// bound located from `body_root`. Public only so the emitter can test that
/// its wire form renders the same.
#[doc(hidden)]
pub fn bound_sort_key(
    db: &dyn crate::Db,
    body_root: SourceRoot,
    bound: &RuntimeInterfaceBound,
) -> String {
    let mut locate = |decl: &DeclName| located_head(db, body_root, decl);
    format!(
        "{:?}",
        SpelledBound {
            interface: locate(&bound.interface),
            args: bound
                .args
                .iter()
                .map(|arg| arg.map_heads(&mut locate))
                .collect(),
            assoc: bound
                .assoc
                .iter()
                .map(|(name, ty)| (name.clone(), ty.map_heads(&mut locate)))
                .collect(),
        }
    )
}

/// The rule of one `implements` block.
///
/// `None` drops the rule whole, never a partial one, and every such case is
/// a diagnosed program that never reaches a runnable artifact:
/// - the target does not lower to an interface;
/// - a declared bound failed to lower. The uniform bound surface
///   (`impl_generic_bounds`) keeps only bounds that lower to interfaces, so
///   a declared/lowered count mismatch means the declared rule is NARROWER
///   than anything expressible; a rule without the bound would WIDEN it,
///   while no rule loses a dispatch and can never over-match;
/// - the field table would be partial ([`field_links`]): a table whose
///   positions no longer line up with the interface would silently read the
///   wrong field, while a lost dispatch is an absence.
#[salsa::tracked(returns(ref))]
pub fn impl_rule<'db>(db: &'db dyn crate::Db, impl_loc: ImplLoc<'db>) -> Option<ImplRule<'db>> {
    let body_root = file_package(db, impl_loc.file(db)).root;
    let resolved = RuntimeLowering::of(db, body_root);
    let block = impl_block_data(db, impl_loc);
    let store = &block.type_refs;
    let impl_params = baml_compiler2_hir_ty::lower::impl_frame(db, impl_loc);
    let impl_bounds = baml_compiler2_hir_ty::lower::impl_generic_bounds(db, impl_loc);
    // The target is a constraint, not an existential: it carries only its
    // written inline pins (unwritten members take their declared defaults).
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
    // The checker resolved the written target to a declaration before it
    // lowered to an interface type, so the head names one on some lane.
    let interface = layout::interface_ref_of(db, &target.head).unwrap_or_else(|| {
        unreachable!(
            "the lowered target `{}` names an interface no lane declares",
            target.wire
        )
    });
    // The implementor: `Self` in `Ty` space, off the UNIFORM impl surface —
    // `impl_self_ty` (with `impl_frame`/`impl_generic_bounds` above) owns the
    // in-body-vs-free distinction; nothing here matches the subject.
    let for_ty = baml_compiler2_hir_ty::lower::impl_self_ty(db, impl_loc);
    let for_ty_pattern = tir2_to_template(&for_ty, &resolved, &impl_params);
    // Fail closed on a bound the LOWERING dropped (doc above).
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
    // Each declared param's bound conjunction, converted through the same
    // `split_interface` road as the target. The Option-collect is a second
    // belt on the same law (a bound that does not split drops the rule);
    // with the arity gate above it should never fire. Each conjunction is
    // sorted canonically so a written reorder cannot fork the identity.
    let generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>> = impl_params
        .iter()
        .map(|param| {
            let mut bounds: Vec<RuntimeInterfaceBound> = impl_bounds
                .get(param)
                .into_iter()
                .flatten()
                .map(|bound| {
                    split_interface(&bound.to_ty(), &resolved, &impl_params).map(|parts| {
                        RuntimeInterfaceBound {
                            interface: parts.head,
                            args: parts.args,
                            assoc: parts.assoc,
                        }
                    })
                })
                .collect::<Option<_>>()?;
            // Ordered by the located form, which is the same in every
            // database the package compiles in.
            bounds.sort_by_cached_key(|bound| bound_sort_key(db, body_root, bound));
            Some(bounds)
        })
        .collect::<Option<_>>()?;
    let mut interface_assoc = target.assoc;
    interface_assoc.extend(block_associated_bindings(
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
        interface,
        &mut interface_assoc,
        iface_arg_tys,
        &for_ty,
        &impl_params,
        &resolved,
    );
    let methods = block
        .methods
        .iter()
        .map(|&method| (function_data(db, method).name.clone(), method))
        .collect();
    let field_links = field_links(db, impl_loc, interface, &target.wire, &block.field_links)?;
    Some(ImplRule {
        interface,
        for_ty_pattern,
        generic_param_bounds,
        interface_args: target.args,
        interface_assoc,
        generic_arity: impl_params.len(),
        methods,
        field_links,
    })
}

/// Associated-type bindings written in an `implements` block body
/// (`type Item = int`) live beside the target, not in it (`split_interface`
/// only sees the target), so fold them into the implemented interface's
/// bindings. Prefer `impl_data`'s canonical checked value: it lowers
/// bindings in declaration order with `Self` carrying the pins resolved so
/// far, so `type Item = int; type Items = Self.Item[]` becomes `int[]`.
/// Mounted interfaces have no source `InterfaceLoc`; their equivalent
/// canonical values live in the loc-free `impl_facts` surface. Re-lowering
/// a raw binding in the plain impl scope loses the earlier witness and
/// leaves an error-recovery projection that `RuntimeTy` cannot represent.
fn block_associated_bindings<'db>(
    db: &'db dyn crate::Db,
    impl_loc: ImplLoc<'db>,
    store: &TypeRefStore,
    bindings: &[AssociatedTypeBindingData],
    generics: &[ParamTy],
    bounds: &ImplBoundsMap,
    resolved: &RuntimeLowering<'_>,
) -> Vec<(Name, TyTemplate)> {
    let canonical = baml_compiler2_hir_ty::interfaces::impl_data(db, impl_loc)
        .as_ref()
        .ok();
    let loc_free = baml_compiler2_hir_ty::impls::impl_facts(db, impl_loc).for_display();
    // Lower a type ref (in the block's `TypeRefStore`) in the block's own
    // scope, discarding diagnostics (these targets were already validated
    // upstream). `bounds` carries the impl's generic-param bounds so a
    // bound-typevar projection in a binding value — the `implements<T
    // extends Iface> Other for T[] { type E = T.Assoc }` shape — determines
    // its interface instead of erasing.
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

/// Complete a rule's associated bindings: every declared member the impl
/// leaves unpinned is baked from the interface's declared default,
/// substituted at this impl — `Self` := the for-type, the interface's params
/// := the target's arguments — so the registry answers every declared member
/// identically, pinned or defaulted. A Self-referencing default
/// (`type Items = Self.Item[]`) keeps its projections symbolic in the baked
/// template; the runtime reduces them back through this same rule at
/// realization time (fuel-bounded against cycles). A member with neither pin
/// nor default is a diagnosed incomplete impl and stays absent.
///
/// Associated types are NOT frame slots (an adopted default's frame is
/// `[Self ++ interface generic args]`; a body's `Self.Assoc` lowers as a
/// projection), so this table is the RULE's reduction source for those
/// projections, never a frame filler.
fn complete_interface_assoc<'db>(
    db: &'db dyn crate::Db,
    interface: InterfaceRef<'db>,
    interface_assoc: &mut Vec<(Name, TyTemplate)>,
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

/// The field table for one block, positional over the interface's own
/// declared fields. Each entry is the class slot the interface field reads:
/// the block's explicit `field as class_field` link, else the same-named
/// class field (the default that `concrete_interface_field_sources` applies
/// in TIR).
///
/// `None` when the table would be partial: an out-of-body impl of a
/// field-bearing interface (E0126), or a link to a field the class does not
/// declare (E0124) — both already diagnosed, so the program never reaches a
/// runnable artifact; the rule is dropped whole rather than baked with a
/// table whose positions no longer line up with the interface.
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
