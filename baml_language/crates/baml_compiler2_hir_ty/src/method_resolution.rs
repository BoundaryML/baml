use baml_compiler2_hir::{
    contributions::Definition,
    loc::{ClassLoc, DeclRef, FunctionLoc, InterfaceLoc},
};
use baml_type::{
    DeclName, Name, ParamTy,
    interned::{InferInterface, InferTy, InterfaceVocabulary, Ty, TyVocabulary},
    normalize::TypeContext as _,
};

use crate::{
    callable::{
        callable_breaks_one_self, callable_signature, callable_takes_self,
        instantiate_callable_signature,
    },
    extern_loc::{
        FunctionRef, ImplRef, InterfaceRef, extern_function_row, extern_interface_method,
        extern_interface_row, mounted_class_method, mounted_interface_loc,
        mounted_interface_method,
    },
    facts::Facts,
};

pub struct MethodCandidate<'db> {
    pub method: FunctionRef<'db>,
    pub class_args: Vec<Ty>,
}

pub fn lookup_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> Option<MethodCandidate<'db>> {
    if let Some((class, class_args)) = receiver_class(facts, receiver, 8) {
        let method = baml_compiler2_hir::item_data::class_data(db, class)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(db, method).name == *name
            })?;
        return Some(MethodCandidate {
            method: DeclRef::Source(method),
            class_args,
        });
    }
    let (qtn, class_args) = external_class_for_type(facts, receiver, 8)?;
    let method = mounted_class_method(db, &qtn, name)?;
    Some(MethodCandidate {
        method: DeclRef::External(method),
        class_args,
    })
}

pub(crate) fn external_class_for_type(
    facts: &Facts<'_>,
    receiver: &Ty,
    fuel: u32,
) -> Option<(DeclName, Vec<Ty>)> {
    match receiver.kind() {
        InferTy::Class(qtn, args) => Some((qtn.clone(), args.to_vec())),
        InferTy::TypeAlias(qtn) => {
            let expanded = facts.alias_def(qtn)?;
            external_class_for_type(facts, &Ty::from_plain(&expanded), fuel.checked_sub(1)?)
        }
        InferTy::GenericTypeAlias(qtn, args) => {
            let (params, body) = facts.generic_alias_template(qtn)?;
            let bindings: rustc_hash::FxHashMap<ParamTy, Ty> =
                params.into_iter().zip(args.iter().cloned()).collect();
            let expanded = Ty::from_plain(&body).substitute_bindings(&bindings);
            external_class_for_type(facts, &expanded, fuel.checked_sub(1)?)
        }
        _ => {
            let (definition, args) = baml_type::compiler_aliases::member_owner(receiver)?;
            Some((definition.decl_name(facts.lang())?, args))
        }
    }
}

pub(crate) fn receiver_class<'db>(
    facts: &Facts<'db>,
    receiver: &Ty,
    fuel: u32,
) -> Option<(ClassLoc<'db>, Vec<Ty>)> {
    let (name, args) = external_class_for_type(facts, receiver, fuel)?;
    match facts.definition_of(&name) {
        Some(Definition::Class(class)) => Some((class, args)),
        _ => None,
    }
}

pub struct InterfaceMember<'db> {
    pub ty: Ty,
    pub is_method: bool,
    pub pending_own: Option<PendingOwnGenerics<'db>>,
    pub declarer: MemberDeclarer<'db>,
}

pub enum MemberDeclarer<'db> {
    VirtualField {
        interface: InterfaceRef<'db>,
        realized: InferInterface,
        field_index: u32,
    },
    VirtualMethod {
        interface: InterfaceRef<'db>,
        realized: InferInterface,
        method: FunctionRef<'db>,
    },
    ImplMethod {
        block: ImplRef<'db>,
        func: FunctionRef<'db>,
        frame_type_args: Vec<Ty>,
    },
    ImplField { block: ImplRef<'db> },
}

pub struct PendingOwnGenerics<'db> {
    pub callable: FunctionRef<'db>,
    pub prefix: Vec<Ty>,
    pub arms: Option<Vec<Ty>>,
}

pub enum InterfaceMemberLookup<'db> {
    Found(InterfaceMember<'db>),
    Ambiguous {
        sources: Vec<InferInterface>,
        is_field: bool,
    },
    FieldRequiresProjection {
        interface: InferInterface,
    },
    SelfRestricted {
        interface: InferInterface,
        position: crate::diagnostics::SelfCallPosition,
    },
    NotFound,
}

pub(crate) fn member_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    receiver: &Ty,
) -> Option<(Vec<InferInterface>, bool)> {
    let (mut roots, existential) = declared_member_roots(db, facts, receiver)?;
    for interface in crate::impls::applicable_structural_interface_roots(db, facts, receiver) {
        if !roots.contains(&interface) {
            roots.push(interface);
        }
    }
    Some((roots, existential))
}

fn declared_member_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    receiver: &Ty,
) -> Option<(Vec<InferInterface>, bool)> {
    match receiver.kind() {
        InferTy::Interface(qtn, args, pins) => Some((
            vec![InferInterface::new(qtn.clone(), args.clone(), pins.clone())],
            true,
        )),
        InferTy::TypeVar(param) => Some((
            baml_type::normalize::TypeContext::type_var_bound(facts, param)
                .iter()
                .map(InferInterface::from_constraint)
                .collect(),
            false,
        )),
        InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } => Some((assoc_bound_roots(db, facts, base, interface, member), false)),
        _ => None,
    }
}

pub(crate) fn prefer_explicit_members<'db, T>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    candidates: &mut Vec<T>,
    interface: impl Fn(&T) -> InferInterface,
) {
    fn explicit<'db>(
        db: &'db dyn baml_compiler2_hir::Db,
        viewer: baml_base::SourceRoot,
        facts: &Facts<'db>,
        receiver: &Ty,
        interface: &InferInterface,
    ) -> bool {
        if let InferTy::Union(arms) = receiver.kind() {
            return arms
                .iter()
                .any(|arm| explicit(db, viewer, facts, arm, interface));
        }
        if let Some((roots, _)) = declared_member_roots(db, facts, receiver) {
            return roots.iter().any(|root| {
                root == interface
                    || crate::impls::direct_requires_closure(db, root, receiver, 8)
                        .contains(interface)
            });
        }
        impls_for_receiver(db, viewer, receiver)
            .iter()
            .any(|resolved| {
                env_discharges_rigid_bounds(db, facts, resolved)
                    && resolved.implemented() == *interface
            })
    }
    if candidates.len() < 2 {
        return;
    }
    let priorities: Vec<_> = candidates
        .iter()
        .map(|candidate| explicit(db, viewer, facts, receiver, &interface(candidate)))
        .collect();
    if priorities.iter().any(|explicit| *explicit) {
        let mut priorities = priorities.into_iter();
        candidates.retain(|_| priorities.next().expect("one priority per candidate"));
    }
}

pub fn lookup_interface_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> InterfaceMemberLookup<'db> {
    let Some((roots, existential)) = member_roots(db, facts, receiver) else {
        return lookup_impl_member(db, viewer, facts, receiver, name);
    };
    let mut declarers: Vec<(InferInterface, InterfaceMember<'db>)> = Vec::new();
    let push = |declarers: &mut Vec<(InferInterface, InterfaceMember<'db>)>,
                realized: &InferInterface,
                member: InterfaceMember<'db>| {
        if !declarers.iter().any(|(seen, _)| seen == realized) {
            declarers.push((realized.clone(), member));
        }
    };
    let concrete_type = |interface: &InferInterface| {
        crate::impls::is_concrete_type_member(facts.lang(), &interface.name, name)
    };
    for root in &roots {
        if !concrete_type(root)
            && let Some(member) = member_on_interface(db, facts, root, receiver, name, existential)
        {
            push(&mut declarers, root, member);
            continue;
        }
        for required in crate::impls::direct_requires_closure(db, root, receiver, 8) {
            if concrete_type(&required) {
                continue;
            }
            if let Some(member) =
                member_on_interface(db, facts, &required, receiver, name, existential)
            {
                push(&mut declarers, &required, member);
            }
        }
    }
    prefer_explicit_members(
        db,
        viewer,
        facts,
        receiver,
        &mut declarers,
        |(interface, _)| interface.clone(),
    );
    match declarers.len() {
        0 => {
            if existential {
                for root in &roots {
                    if let Some(position) = declared_method_self_restriction(db, facts, root, name)
                    {
                        return InterfaceMemberLookup::SelfRestricted {
                            interface: root.clone(),
                            position,
                        };
                    }
                }
            }
            InterfaceMemberLookup::NotFound
        }
        1 => {
            let (_, member) = declarers.pop().expect("len checked");
            InterfaceMemberLookup::Found(member)
        }
        _ => InterfaceMemberLookup::Ambiguous {
            is_field: !declarers[0].1.is_method,
            sources: declarers
                .iter()
                .map(|(realized, _)| realized.clone())
                .collect(),
        },
    }
}

pub(crate) fn declared_method_self_restriction<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    target: &InferInterface,
    name: &Name,
) -> Option<crate::diagnostics::SelfCallPosition> {
    let callable = if baml_compiler2_hir::package::is_served_from_interface(db, target.name.root())
    {
        DeclRef::External(mounted_interface_method(db, &target.name, name)?)
    } else {
        let Some(Definition::Interface(interface)) = facts.definition_of(&target.name) else {
            return None;
        };
        let data = baml_compiler2_hir::item_data::interface_data(db, interface);
        let method = data.methods.iter().copied().find(|&method| {
            baml_compiler2_hir::item_data::function_data(db, method).name == *name
        })?;
        DeclRef::Source(method)
    };
    match crate::callable::callable_self_dispatch(db, callable) {
        crate::callable::SelfDispatch::Breaks(position) => Some(position),
        crate::callable::SelfDispatch::OnParam(_) | crate::callable::SelfDispatch::NoSelfParam => {
            None
        }
    }
}

pub fn concrete_member_ambiguity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> Option<(Vec<InferInterface>, bool)> {
    match lookup_impl_member(db, viewer, facts, receiver, name) {
        InterfaceMemberLookup::Ambiguous { sources, is_field } => Some((sources, is_field)),
        _ => None,
    }
}

fn lookup_impl_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> InterfaceMemberLookup<'db> {
    if let InferTy::Class(qtn, args) = receiver.kind()
        && args.iter().any(Ty::has_infer)
        && let Some(Definition::Class(class)) = facts.definition_of(qtn)
    {
        let frame: Vec<ParamTy> = crate::lower::class_generic_frame(db, class)
            .iter()
            .map(|param| ParamTy::new(param.index(), Name::new(format!("$probe${}", param.name()))))
            .collect();
        let probe = crate::lower::class_ty(
            facts.lang(),
            crate::lower::class_qualified_name(db, class),
            frame
                .iter()
                .map(|param| Ty::intern(InferTy::TypeVar(param.clone())))
                .collect(),
        );
        let lookup = lookup_impl_member(db, viewer, facts, &probe, name);
        return substitute_lookup_class_args(lookup, &frame, args);
    }
    let widened;
    let receiver = match receiver.kind() {
        InferTy::Literal(literal, _) => {
            widened = Ty::intern(crate::infer::literal_base(literal));
            &widened
        }
        _ => receiver,
    };
    let mut providers: Vec<(InferInterface, InterfaceMember<'db>)> = Vec::new();
    for resolved in impls_for_receiver(db, viewer, receiver) {
        if !env_discharges_rigid_bounds(db, facts, &resolved) {
            continue;
        }
        let implemented = resolved.implemented();
        if crate::impls::is_concrete_type_member(facts.lang(), &implemented.name, name) {
            continue;
        }
        if let Some(mut member) =
            member_on_interface(db, facts, &implemented, receiver, name, false)
            && !providers.iter().any(|(seen, _)| *seen == implemented)
        {
            if member.is_method {
                match resolved.provided_method(db, name) {
                    Some(callable) => {
                        let frame_type_args = resolved.realized_frame();
                        member.ty = instantiate_callable_signature(db, callable, &frame_type_args);
                        member.pending_own = (!callable_signature(db, callable)
                            .generic_params
                            .is_empty())
                        .then(|| PendingOwnGenerics {
                            callable,
                            prefix: frame_type_args.clone(),
                            arms: None,
                        });
                        member.declarer = MemberDeclarer::ImplMethod {
                            block: resolved.block(),
                            func: callable,
                            frame_type_args,
                        };
                    }
                    None => {
                        member.declarer = match member.declarer {
                            MemberDeclarer::VirtualMethod {
                                interface,
                                realized,
                                method,
                            } => {
                                match crate::impls::interface_default_body(
                                    db,
                                    &implemented.name,
                                    name,
                                ) {
                                    Some(default) => {
                                        let mut frame_type_args =
                                            Vec::with_capacity(1 + implemented.generics.len());
                                        frame_type_args.push(receiver.clone());
                                        frame_type_args
                                            .extend(implemented.generics.iter().cloned());
                                        MemberDeclarer::ImplMethod {
                                            block: resolved.block(),
                                            func: default,
                                            frame_type_args,
                                        }
                                    }
                                    None => MemberDeclarer::VirtualMethod {
                                        interface,
                                        realized,
                                        method,
                                    },
                                }
                            }
                            other => other,
                        };
                    }
                }
            } else {
                member.declarer = match member.declarer {
                    field @ MemberDeclarer::VirtualField { .. } => match resolved.block() {
                        DeclRef::Source(block) => MemberDeclarer::ImplField {
                            block: DeclRef::Source(block),
                        },
                        DeclRef::External(_) => field,
                    },
                    other => other,
                };
            }
            providers.push((implemented, member));
        }
    }
    if providers.is_empty() && !receiver.has_error() {
        for interface in crate::impls::structural_interface_candidates(db) {
            if let Some(member) = member_on_interface(db, facts, &interface, receiver, name, false)
                && crate::impls::structural_root_applies(db, facts, receiver, &interface)
            {
                providers.push((interface, member));
            }
        }
    }
    let field_sources: Vec<InferInterface> = providers
        .iter()
        .filter(|(_, member)| !member.is_method)
        .map(|(target, _)| target.clone())
        .collect();
    if field_sources.len() >= 2 {
        return InterfaceMemberLookup::Ambiguous {
            sources: field_sources,
            is_field: true,
        };
    }
    if let Some(interface) = field_sources.into_iter().next() {
        return InterfaceMemberLookup::FieldRequiresProjection { interface };
    }

    if providers.len() > 1 {
        let heads: Vec<InferInterface> =
            providers.iter().map(|(target, _)| target.clone()).collect();
        providers.retain(|(target, _)| {
            !heads.iter().any(|other| {
                other.name != target.name
                    && crate::impls::interface_requires(db, other, target, receiver, 8)
            })
        });
    }
    match providers.len() {
        0 => InterfaceMemberLookup::NotFound,
        1 => {
            let (_, member) = providers.pop().expect("len checked");
            InterfaceMemberLookup::Found(member)
        }
        _ => InterfaceMemberLookup::Ambiguous {
            sources: providers.into_iter().map(|(target, _)| target).collect(),
            is_field: false,
        },
    }
}

fn assoc_bound_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    base: &Ty,
    interface_ref: &baml_type::interned::InferInterface,
    member: &Name,
) -> Vec<InferInterface> {
    if let Some(crate::package_interface::ExportedType::Interface {
        associated_types, ..
    }) = crate::package_interface::mounted_type_row(db, &interface_ref.name)
    {
        let Some(assoc) = associated_types.iter().find(|assoc| assoc.name == *member) else {
            debug_assert!(
                false,
                "projection member `{member}` is not declared by its mounted qualifier"
            );
            return Vec::new();
        };
        if assoc.bound.is_none() {
            return Vec::new();
        }
        return match crate::impls::realized_assoc_bound(db, interface_ref, base, member)
            .and_then(|ty| InferInterface::of_ty(&ty))
        {
            Some(bound) => vec![bound],
            None => {
                debug_assert!(false, "a declared mounted assoc bound failed to realize");
                Vec::new()
            }
        };
    }
    let Some(Definition::Interface(interface)) = facts.definition_of(&interface_ref.name) else {
        debug_assert!(
            false,
            "projection qualifier resolves to no interface definition"
        );
        return Vec::new();
    };
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let Some(assoc) = data
        .associated_types
        .iter()
        .find(|assoc| assoc.name == *member)
    else {
        debug_assert!(
            false,
            "projection member `{member}` is not declared by its qualifier"
        );
        return Vec::new();
    };
    let Some(bound) = assoc.bound else {
        return Vec::new();
    };
    let ctx = crate::lower::lower_ctx_for_file(db, interface.file(db))
        .with_frame(interface_frame(interface, db))
        .with_bounds(crate::lower::interface_scope_bounds(db, interface));
    let bound_ty = crate::impls::interned_ty(&crate::lower::reject_holes(&ctx.lower_type_ref_at(
        &data.type_refs,
        bound,
        crate::lower::TypePosition::ConstraintHead,
    )));
    let Some(instantiation) =
        interface_instantiation(base, interface_ref, data.generic_params.len())
    else {
        return Vec::new();
    };
    let realized = crate::lower::substitute_params(&bound_ty, &instantiation);
    match realized.kind() {
        InferTy::Interface(name, args, pins) => vec![InferInterface::new(
            name.clone(),
            args.clone(),
            pins.clone(),
        )],
        _ => Vec::new(),
    }
}

fn extend_from_impls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    out: &mut Vec<MemberCandidate<'db>>,
    self_ty: &baml_type::Ty,
) {
    let facts = Facts::new(db, viewer);
    let mut explicit: Vec<_> = impls_of_type(db, viewer, self_ty)
        .into_iter()
        .map(|resolved| resolved.implemented())
        .collect();
    explicit.sort_by_key(|interface| {
        crate::impls::is_concrete_type_member(facts.lang(), &interface.name, &Name::new("type"))
    });
    for implemented in
        explicit
            .into_iter()
            .chain(crate::impls::applicable_structural_interface_roots(
                db,
                &facts,
                &Ty::from_plain(self_ty),
            ))
    {
        for (name, is_method, is_static, decl) in
            interface_member_rows(db, &facts, &implemented, false)
        {
            if !is_method {
                continue;
            }
            push_candidate(
                out,
                name,
                true,
                is_static,
                MemberSource::Interface(implemented.clone()),
                decl,
            );
        }
    }
}

pub fn impls_of_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    self_ty: &baml_type::Ty,
) -> Vec<crate::impls::ResolvedImpl<'db>> {
    let facts = Facts::new(db, viewer);
    crate::impls::impls_for_type(db, viewer, self_ty)
        .into_iter()
        .filter(|resolved| env_discharges_rigid_bounds(db, &facts, resolved))
        .collect()
}

fn impls_for_receiver<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    receiver: &Ty,
) -> Vec<crate::impls::ResolvedImpl<'db>> {
    let Ok(closed) = baml_type::interned::ClosedTy::try_from(receiver) else {
        return Vec::new();
    };
    crate::impls::impls_for_type(db, viewer, &closed.to_plain())
}

fn env_discharges_rigid_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    resolved: &crate::impls::ResolvedImpl<'db>,
) -> bool {
    for (param, bounds) in &resolved.facts.generic_params {
        let Some(actual) = resolved.bindings.get(param) else {
            continue;
        };
        if !actual.has_typevar() {
            continue;
        }
        for bound in bounds {
            let goal = InferInterface::new(
                bound.name.clone(),
                bound
                    .generics
                    .iter()
                    .map(|arg| arg.substitute_bindings(&resolved.bindings))
                    .collect(),
                Box::new([]),
            );
            if !env_proves(db, facts, actual, &goal) {
                return false;
            }
        }
    }
    true
}

fn env_proves<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    actual: &Ty,
    goal: &InferInterface,
) -> bool {
    if crate::impls::is_structural_interface(db, goal) {
        return true;
    }
    if let Some(eligible) = crate::impls::conditional_structural_verdict(db, facts, actual, goal) {
        return eligible;
    }
    let InferTy::TypeVar(param) = actual.kind() else {
        return crate::impls::implements_interface(db, actual, goal);
    };
    let eq = crate::impls::AliasOnlyFacts::new(db);
    for bound in baml_type::normalize::TypeContext::type_var_bound(facts, param) {
        let root = InferInterface::from_constraint(&bound);
        let heads = crate::impls::requires_heads(db, &root, actual, 8);
        if heads
            .iter()
            .any(|head| crate::impls::head_matches(head, goal, &eq))
        {
            return true;
        }
    }
    false
}

fn substitute_lookup_class_args<'db>(
    lookup: InterfaceMemberLookup<'db>,
    frame: &[ParamTy],
    args: &[Ty],
) -> InterfaceMemberLookup<'db> {
    let bindings: rustc_hash::FxHashMap<ParamTy, Ty> = frame
        .iter()
        .zip(args)
        .rev()
        .map(|(param, arg)| (param.clone(), arg.clone()))
        .collect();
    let subst = |ty: &Ty| ty.substitute_bindings(&bindings);
    let subst_ref = |realized: &InferInterface| realized.substitute_bindings(&bindings);
    match lookup {
        InterfaceMemberLookup::Found(mut member) => {
            member.ty = subst(&member.ty);
            member.pending_own = member.pending_own.map(
                |PendingOwnGenerics {
                     callable,
                     prefix,
                     arms,
                 }| PendingOwnGenerics {
                    callable,
                    prefix: prefix.iter().map(subst).collect(),
                    arms: arms.map(|arms| arms.iter().map(subst).collect()),
                },
            );
            member.declarer = match member.declarer {
                MemberDeclarer::VirtualField {
                    interface,
                    realized,
                    field_index,
                } => MemberDeclarer::VirtualField {
                    interface,
                    realized: subst_ref(&realized),
                    field_index,
                },
                MemberDeclarer::ImplMethod {
                    block,
                    func,
                    frame_type_args,
                } => MemberDeclarer::ImplMethod {
                    block,
                    func,
                    frame_type_args: frame_type_args.iter().map(subst).collect(),
                },
                MemberDeclarer::VirtualMethod {
                    interface,
                    realized,
                    method,
                } => MemberDeclarer::VirtualMethod {
                    interface,
                    realized: subst_ref(&realized),
                    method,
                },
                other @ MemberDeclarer::ImplField { .. } => other,
            };
            InterfaceMemberLookup::Found(member)
        }
        InterfaceMemberLookup::Ambiguous { sources, is_field } => {
            InterfaceMemberLookup::Ambiguous {
                sources: sources.iter().map(subst_ref).collect(),
                is_field,
            }
        }
        InterfaceMemberLookup::FieldRequiresProjection { interface } => {
            InterfaceMemberLookup::FieldRequiresProjection {
                interface: subst_ref(&interface),
            }
        }
        InterfaceMemberLookup::SelfRestricted {
            interface,
            position,
        } => InterfaceMemberLookup::SelfRestricted {
            interface: subst_ref(&interface),
            position,
        },
        InterfaceMemberLookup::NotFound => InterfaceMemberLookup::NotFound,
    }
}

pub(crate) fn member_on_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    target: &InferInterface,
    receiver: &Ty,
    name: &Name,
    existential: bool,
) -> Option<InterfaceMember<'db>> {
    if let Some(interface) = mounted_interface_loc(db, &target.name) {
        let row = extern_interface_row(db, interface);
        let instantiation = interface_instantiation(receiver, target, row.generic_params.len())?;
        if let Some(index) = row.fields.iter().position(|(field, ..)| field == name) {
            let field_ty = declared_interface_field_ty(db, DeclRef::External(interface), index);
            return Some(InterfaceMember {
                ty: crate::lower::substitute_params(&field_ty, &instantiation),
                is_method: false,
                pending_own: None,
                declarer: MemberDeclarer::VirtualField {
                    interface: DeclRef::External(interface),
                    realized: target.clone(),
                    field_index: u32::try_from(index)
                        .expect("mounted interface field count fits u32"),
                },
            });
        }
        if let Some(method) = extern_interface_method(db, &target.name, name) {
            let callable = DeclRef::External(method);
            if existential && callable_breaks_one_self(db, callable) {
                return None;
            }
            let pending_own =
                (!callable_signature(db, callable).generic_params.is_empty()).then(|| {
                    PendingOwnGenerics {
                        callable,
                        prefix: instantiation.clone(),
                        arms: None,
                    }
                });
            return Some(InterfaceMember {
                ty: instantiate_callable_signature(db, callable, &instantiation),
                is_method: true,
                pending_own,
                declarer: MemberDeclarer::VirtualMethod {
                    interface: DeclRef::External(interface),
                    realized: target.clone(),
                    method: callable,
                },
            });
        }
        return None;
    }
    let Some(Definition::Interface(interface)) = facts.definition_of(&target.name) else {
        return None;
    };
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let instantiation = interface_instantiation(receiver, target, data.generic_params.len())?;

    if let Some(index) = data.fields.iter().position(|field| field.name == *name) {
        let field_ty = declared_interface_field_ty(db, DeclRef::Source(interface), index);
        return Some(InterfaceMember {
            ty: crate::lower::substitute_params(&field_ty, &instantiation),
            is_method: false,
            pending_own: None,
            declarer: MemberDeclarer::VirtualField {
                interface: DeclRef::Source(interface),
                realized: target.clone(),
                field_index: u32::try_from(index).expect("interface field count fits u32"),
            },
        });
    }

    if let Some(&method) = data
        .methods
        .iter()
        .find(|&&method| baml_compiler2_hir::item_data::function_data(db, method).name == *name)
    {
        let callable = DeclRef::Source(method);
        if existential && callable_breaks_one_self(db, callable) {
            return None;
        }
        let pending_own =
            (!callable_signature(db, callable).generic_params.is_empty()).then(|| {
                PendingOwnGenerics {
                    callable,
                    prefix: instantiation.clone(),
                    arms: None,
                }
            });
        return Some(InterfaceMember {
            ty: instantiate_callable_signature(db, callable, &instantiation),
            is_method: true,
            pending_own,
            declarer: MemberDeclarer::VirtualMethod {
                interface: DeclRef::Source(interface),
                realized: target.clone(),
                method: callable,
            },
        });
    }

    None
}

fn declared_interface_field_ty(
    db: &dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'_>,
    index: usize,
) -> Ty {
    match interface {
        DeclRef::Source(interface) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            let ctx = crate::lower::lower_ctx_for_file(db, interface.file(db))
                .with_frame(interface_frame(interface, db))
                .with_bounds(crate::lower::interface_scope_bounds(db, interface));
            crate::impls::interned_ty(&crate::lower::reject_holes(
                &ctx.lower_type_ref(&data.type_refs, data.fields[index].type_ref),
            ))
        }
        DeclRef::External(interface) => {
            let (_, field_ty, _) = &extern_interface_row(db, interface).fields[index];
            Ty::from_plain(field_ty)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberCandidate<'db> {
    pub name: Name,
    pub is_method: bool,
    pub is_static: bool,
    pub source: MemberSource,
    pub decl: MemberDecl<'db>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberDecl<'db> {
    Method(crate::extern_loc::FunctionRef<'db>),
    ClassField {
        class: crate::extern_loc::ClassRef<'db>,
        index: usize,
    },
    InterfaceField {
        interface: crate::extern_loc::InterfaceRef<'db>,
        index: usize,
    },
    EnumVariant {
        enum_loc: crate::extern_loc::EnumRef<'db>,
        index: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberSource {
    Inherent,
    Interface(InferInterface),
}

pub fn member_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &baml_type::interned::ClosedTy,
) -> Vec<MemberCandidate<'db>> {
    let mut out: Vec<MemberCandidate<'db>> = Vec::new();

    if let Some((class, _)) = receiver_class(facts, receiver, 8) {
        let data = baml_compiler2_hir::item_data::class_data(db, class);
        for (index, field) in data.fields.iter().enumerate() {
            push_candidate(
                &mut out,
                field.name.clone(),
                false,
                false,
                MemberSource::Inherent,
                MemberDecl::ClassField {
                    class: DeclRef::Source(class),
                    index,
                },
            );
        }
        for (name, is_static, method) in declared_methods(db, &data.methods) {
            push_candidate(
                &mut out,
                name,
                true,
                is_static,
                MemberSource::Inherent,
                MemberDecl::Method(DeclRef::Source(method)),
            );
        }
    } else if let Some((qtn, _)) = external_class_for_type(facts, receiver, 8)
        && let Some(class) = crate::extern_loc::mounted_class_loc(db, &qtn)
    {
        let row = crate::extern_loc::extern_class_row(db, class);
        for (index, (name, ..)) in row.body.fields().iter().enumerate() {
            push_candidate(
                &mut out,
                name.clone(),
                false,
                false,
                MemberSource::Inherent,
                MemberDecl::ClassField {
                    class: DeclRef::External(class),
                    index,
                },
            );
        }
        for exported in row.methods {
            let method = crate::extern_loc::extern_class_method(db, class.head(db), &exported.name)
                .unwrap_or_else(|| unreachable!("a method row of the class mints"));
            push_candidate(
                &mut out,
                exported.name.clone(),
                true,
                !crate::callable::callable_takes_self(db, DeclRef::External(method)),
                MemberSource::Inherent,
                MemberDecl::Method(DeclRef::External(method)),
            );
        }
    }

    match member_roots(db, facts, receiver) {
        Some((roots, existential)) => {
            for root in &roots {
                extend_from_interface(db, facts, &mut out, root, existential);
                for required in crate::impls::direct_requires_closure(db, root, receiver, 8) {
                    extend_from_interface(db, facts, &mut out, &required, existential);
                }
            }
        }
        None => {
            for resolved in crate::impls::impls_for_type(db, viewer, &receiver.to_plain()) {
                if !env_discharges_rigid_bounds(db, facts, &resolved) {
                    continue;
                }
                let implemented = resolved.implemented();
                extend_from_interface(db, facts, &mut out, &implemented, false);
            }
            for interface in
                crate::impls::applicable_structural_interface_roots(db, facts, receiver)
            {
                extend_from_interface(db, facts, &mut out, &interface, false);
            }
        }
    }

    out
}

pub fn type_member_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    definition: Definition<'db>,
) -> Vec<MemberCandidate<'db>> {
    let mut out = Vec::new();
    match definition {
        Definition::Class(class) => {
            let data = baml_compiler2_hir::item_data::class_data(db, class);
            for (name, is_static, method) in declared_methods(db, &data.methods) {
                push_candidate(
                    &mut out,
                    name,
                    true,
                    is_static,
                    MemberSource::Inherent,
                    MemberDecl::Method(DeclRef::Source(method)),
                );
            }
            let declaring = baml_compiler2_hir::file_package::file_package(db, class.file(db)).root;
            extend_from_impls(
                db,
                declaring,
                &mut out,
                &crate::lower::class_self_ty(db, class),
            );
        }
        Definition::Enum(enum_loc) => {
            let data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
            for (index, variant) in data.variants.iter().enumerate() {
                push_candidate(
                    &mut out,
                    variant.name.clone(),
                    false,
                    true,
                    MemberSource::Inherent,
                    MemberDecl::EnumVariant {
                        enum_loc: DeclRef::Source(enum_loc),
                        index,
                    },
                );
            }
            let declaring =
                baml_compiler2_hir::file_package::file_package(db, enum_loc.file(db)).root;
            extend_from_impls(
                db,
                declaring,
                &mut out,
                &crate::lower::enum_self_ty(db, enum_loc),
            );
        }
        Definition::Interface(interface) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            for (name, is_static, method) in declared_methods(db, &data.methods) {
                push_candidate(
                    &mut out,
                    name,
                    true,
                    is_static,
                    MemberSource::Inherent,
                    MemberDecl::Method(DeclRef::Source(method)),
                );
            }
        }
        _ => {}
    }
    out
}

fn declared_methods<'a, 'db: 'a>(
    db: &'db dyn baml_compiler2_hir::Db,
    methods: &'a [FunctionLoc<'db>],
) -> impl Iterator<Item = (Name, bool, FunctionLoc<'db>)> + 'a {
    methods.iter().filter_map(move |&method| {
        let function = baml_compiler2_hir::item_data::function_data(db, method);
        if function.metadata.is_language_internal {
            return None;
        }
        Some((
            function.name.clone(),
            !callable_takes_self(db, DeclRef::Source(method)),
            method,
        ))
    })
}

fn push_candidate<'db>(
    out: &mut Vec<MemberCandidate<'db>>,
    name: Name,
    is_method: bool,
    is_static: bool,
    source: MemberSource,
    decl: MemberDecl<'db>,
) {
    if out.iter().any(|candidate| candidate.name == name) {
        return;
    }
    out.push(MemberCandidate {
        name,
        is_method,
        is_static,
        source,
        decl,
    });
}

fn extend_from_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    out: &mut Vec<MemberCandidate<'db>>,
    target: &InferInterface,
    existential: bool,
) {
    for (name, is_method, is_static, decl) in interface_member_rows(db, facts, target, existential)
    {
        if crate::impls::is_concrete_type_member(facts.lang(), &target.name, &name) {
            continue;
        }
        push_candidate(
            out,
            name,
            is_method,
            is_static,
            MemberSource::Interface(target.clone()),
            decl,
        );
    }
}

fn interface_member_rows<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    target: &InferInterface,
    existential: bool,
) -> Vec<(Name, bool, bool, MemberDecl<'db>)> {
    let mut rows = Vec::new();
    if let Some(interface) = crate::extern_loc::mounted_interface_loc(db, &target.name) {
        let row = crate::extern_loc::extern_interface_row(db, interface);
        for (index, (name, ..)) in row.fields.iter().enumerate() {
            rows.push((
                name.clone(),
                false,
                false,
                MemberDecl::InterfaceField {
                    interface: DeclRef::External(interface),
                    index,
                },
            ));
        }
        for exported in row.required_methods.iter().chain(row.default_methods) {
            let method = extern_interface_method(db, interface.head(db), &exported.name)
                .unwrap_or_else(|| unreachable!("a row of the interface mints"));
            if existential && callable_breaks_one_self(db, DeclRef::External(method)) {
                continue;
            }
            rows.push((
                exported.name.clone(),
                true,
                !crate::package_interface::exported_takes_self(extern_function_row(db, method)),
                MemberDecl::Method(DeclRef::External(method)),
            ));
        }
        return rows;
    }
    let Some(Definition::Interface(interface)) = facts.definition_of(&target.name) else {
        return rows;
    };
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    for (index, field) in data.fields.iter().enumerate() {
        rows.push((
            field.name.clone(),
            false,
            false,
            MemberDecl::InterfaceField {
                interface: DeclRef::Source(interface),
                index,
            },
        ));
    }
    for (name, is_static, method) in declared_methods(db, &data.methods) {
        if existential && callable_breaks_one_self(db, DeclRef::Source(method)) {
            continue;
        }
        rows.push((
            name,
            true,
            is_static,
            MemberDecl::Method(DeclRef::Source(method)),
        ));
    }
    rows
}

pub(crate) fn interface_instantiation(
    receiver: &Ty,
    target: &InferInterface,
    declared_arity: usize,
) -> Option<Vec<Ty>> {
    if declared_arity != target.generics.len() {
        debug_assert!(
            false,
            "interface reference `{:?}` carries {} generic args; its declaration takes {}",
            target.name,
            target.generics.len(),
            declared_arity,
        );
        return None;
    }
    let mut out = vec![receiver.clone()];
    out.extend(target.generics.iter().cloned());
    Some(out)
}

fn interface_frame<'db>(
    interface: InterfaceLoc<'db>,
    db: &'db dyn baml_compiler2_hir::Db,
) -> Vec<ParamTy> {
    crate::lower::interface_frame(db, interface)
}

pub(crate) fn self_occurs(ty: &Ty, top_ok: bool) -> bool {
    match ty.kind() {
        InferTy::TypeVar(param) if param.index() == 0 && param.as_str() == "Self" => !top_ok,
        InferTy::AssociatedTypeProjection { .. } => false,
        InferTy::Union(members) => members.iter().any(|member| self_occurs(member, top_ok)),
        _ => {
            let mut found = false;
            let mut children = Vec::new();
            baml_type::interned::for_each_child(ty.kind(), |child| children.push(child.clone()));
            for child in children {
                if self_occurs(&child, false) {
                    found = true;
                }
            }
            found
        }
    }
}

pub enum UnionMemberLookup<'db> {
    Found(InterfaceMember<'db>),
    Ambiguous {
        sources: Vec<InferInterface>,
        is_field: bool,
    },
    SelfRestricted {
        interface: InferInterface,
        position: crate::diagnostics::SelfCallPosition,
    },
    NoCommonInterface,
    AssociatedTypeConflict {
        is_method: bool,
        types: Vec<Ty>,
    },
}

pub fn lookup_union_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    union_ty: &Ty,
    members: &[Ty],
    name: &Name,
) -> UnionMemberLookup<'db> {
    let mut shared: Option<Vec<InferInterface>> = None;
    for arm in members {
        let arm_ifaces = union_arm_interfaces(db, viewer, facts, arm, name, 4);
        shared = Some(match shared {
            None => arm_ifaces,
            Some(mut current) => {
                current.retain(|iface| arm_ifaces.iter().any(|other| other == iface));
                current
            }
        });
        if shared.as_ref().is_some_and(Vec::is_empty) {
            break;
        }
    }
    let mut declarers: Vec<(InferInterface, bool)> = Vec::new();
    for iface in shared.unwrap_or_default() {
        if crate::impls::is_concrete_type_member(facts.lang(), &iface.name, name) {
            continue;
        }
        if let Some(is_field) = interface_declares_member(db, &iface, name)
            && !declarers.iter().any(|(seen, _)| *seen == iface)
        {
            declarers.push((iface, is_field));
        }
    }
    prefer_explicit_members(
        db,
        viewer,
        facts,
        union_ty,
        &mut declarers,
        |(interface, _)| interface.clone(),
    );
    match declarers.len() {
        0 => UnionMemberLookup::NoCommonInterface,
        1 => {
            let (iface, _) = declarers.pop().expect("len checked");
            match member_on_interface(db, facts, &iface, union_ty, name, true) {
                Some(member) => type_union_member(db, facts, member, &iface, union_ty, members),
                None => match declared_method_self_restriction(db, facts, &iface, name) {
                    Some(position) => UnionMemberLookup::SelfRestricted {
                        interface: iface,
                        position,
                    },
                    None => UnionMemberLookup::NoCommonInterface,
                },
            }
        }
        _ => UnionMemberLookup::Ambiguous {
            is_field: declarers[0].1,
            sources: declarers.into_iter().map(|(iface, _)| iface).collect(),
        },
    }
}

fn type_union_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    mut member: InterfaceMember<'db>,
    interface: &InferInterface,
    union_ty: &Ty,
    arms: &[Ty],
) -> UnionMemberLookup<'db> {
    let mut instantiation = vec![union_ty.clone()];
    instantiation.extend(interface.generics.iter().cloned());
    let typed = match &member.declarer {
        MemberDeclarer::VirtualMethod { method, .. } => {
            union_method_signature(db, facts, *method, &instantiation, arms)
        }
        MemberDeclarer::VirtualField {
            interface: declaring,
            field_index,
            ..
        } => {
            let declared = declared_interface_field_ty(db, *declaring, *field_index as usize);
            let per_arm = instantiate_per_arm(facts, &declared, &instantiation, arms);
            agreed(facts, &per_arm).ok_or(per_arm)
        }
        MemberDeclarer::ImplMethod { .. } | MemberDeclarer::ImplField { .. } => {
            return UnionMemberLookup::Found(member);
        }
    };
    match typed {
        Ok(ty) => {
            member.ty = ty;
            if let Some(pending) = &mut member.pending_own {
                pending.arms = Some(arms.to_vec());
            }
            UnionMemberLookup::Found(member)
        }
        Err(types) => UnionMemberLookup::AssociatedTypeConflict {
            is_method: member.is_method,
            types,
        },
    }
}

pub(crate) fn instantiate_member_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    callable: FunctionRef<'db>,
    instantiation: &[Ty],
    arms: Option<&[Ty]>,
) -> Ty {
    match arms {
        None => instantiate_callable_signature(db, callable, instantiation),
        Some(arms) => {
            let signature = callable_signature(db, callable);
            let outward = |declared: &baml_type::Ty| {
                let per_arm =
                    instantiate_per_arm(facts, &Ty::from_plain(declared), instantiation, arms);
                agreed(facts, &per_arm)
                    .unwrap_or_else(|| crate::infer::union_of_tys(facts, &per_arm))
            };
            let first_arm = &arms[..1];
            Ty::intern(InferTy::Function {
                params: signature
                    .params
                    .iter()
                    .map(|param| baml_type::interned::InferFunctionParamTy {
                        name: param.name.clone(),
                        ty: instantiate_per_arm(
                            facts,
                            &Ty::from_plain(&param.ty),
                            instantiation,
                            first_arm,
                        )
                        .remove(0),
                        mode: param.mode,
                    })
                    .collect(),
                ret: outward(&signature.return_type),
                throws: outward(crate::callable::callable_throws_of(db, callable)),
            })
        }
    }
}

fn union_method_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    callable: FunctionRef<'db>,
    instantiation: &[Ty],
    arms: &[Ty],
) -> Result<Ty, Vec<Ty>> {
    for param in &callable_signature(db, callable).params {
        let per_arm = instantiate_per_arm(facts, &Ty::from_plain(&param.ty), instantiation, arms);
        if agreed(facts, &per_arm).is_none() {
            return Err(per_arm);
        }
    }
    Ok(instantiate_member_signature(
        db,
        facts,
        callable,
        instantiation,
        Some(arms),
    ))
}

fn instantiate_per_arm(
    facts: &Facts<'_>,
    declared: &Ty,
    instantiation: &[Ty],
    arms: &[Ty],
) -> Vec<Ty> {
    let mut arm_instantiation = instantiation.to_vec();
    arms.iter()
        .map(|arm| {
            arm_instantiation[0] = arm.clone();
            let instantiated = crate::lower::substitute_params_through_arm(
                declared,
                instantiation,
                &arm_instantiation,
            );
            crate::impls::reduce_closed_projections(
                facts,
                &instantiated,
                crate::infer::PROJECTION_FINALIZE_FUEL,
            )
        })
        .collect()
}

fn agreed(facts: &Facts<'_>, per_arm: &[Ty]) -> Option<Ty> {
    let (first, rest) = per_arm.split_first()?;
    rest.iter()
        .all(|other| other == first || crate::impls::eq_admitted(other, first, facts))
        .then(|| first.clone())
}

fn union_arm_interfaces<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    arm: &Ty,
    name: &Name,
    fuel: u32,
) -> Vec<InferInterface> {
    if fuel == 0 {
        return Vec::new();
    }
    let mut interfaces = match arm.kind() {
        InferTy::Interface(qtn, args, pins) => {
            let root = InferInterface::new(qtn.clone(), args.clone(), pins.clone());
            let mut out = vec![root.clone()];
            for required in crate::impls::direct_requires_closure(db, &root, arm, 8) {
                if !out.contains(&required) {
                    out.push(required);
                }
            }
            out
        }
        InferTy::TypeVar(param) => {
            let mut out = Vec::new();
            for bound in baml_type::normalize::TypeContext::type_var_bound(facts, param) {
                let root = InferInterface::from_constraint(&bound);
                if !out.contains(&root) {
                    out.push(root.clone());
                }
                for required in crate::impls::direct_requires_closure(db, &root, arm, 8) {
                    if !out.contains(&required) {
                        out.push(required);
                    }
                }
            }
            out
        }
        _ => {
            let mut out = Vec::new();
            for resolved in impls_for_receiver(db, viewer, arm) {
                if !env_discharges_rigid_bounds(db, facts, &resolved) {
                    continue;
                }
                let implemented = resolved.implemented();
                if !out.contains(&implemented) {
                    out.push(implemented);
                }
            }
            out
        }
    };
    for interface in crate::impls::structural_interface_candidates(db) {
        if !interfaces.contains(&interface)
            && interface_declares_member(db, &interface, name).is_some()
            && crate::impls::structural_root_applies(db, facts, arm, &interface)
        {
            interfaces.push(interface);
        }
    }
    interfaces
}

fn interface_declares_member(
    db: &dyn baml_compiler2_hir::Db,
    target: &InferInterface,
    name: &Name,
) -> Option<bool> {
    use crate::interfaces::{InterfaceMemberKind, MemberNamespace, ValueMemberKind};
    match crate::interfaces::interface_declared_kind(
        db,
        &target.name,
        name,
        MemberNamespace::Value,
    )? {
        InterfaceMemberKind::Value(ValueMemberKind::Field) => Some(true),
        InterfaceMemberKind::Value(ValueMemberKind::Method) => Some(false),
        InterfaceMemberKind::AssociatedType => None,
    }
}
