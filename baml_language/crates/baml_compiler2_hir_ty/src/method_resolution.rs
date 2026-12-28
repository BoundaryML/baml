//! Method resolution: receiver type -> method candidate, the
//! rust-analyzer `method_resolution.rs` analog (S11). BAML's version has
//! no autoderef/autoref chains: a receiver resolves to exactly one owning
//! class - its own for nominal receivers, the language's builtin class for
//! structural ones (`int[]` methods live on `class baml.Array<T>`,
//! `string`'s on `class baml.String`, and so on) - and the receiver's
//! structure supplies the class generic arguments.
//!
//! The full ladder (the callers' order): class-inherent methods, then
//! interface members - existential and rigid-bounded receivers through
//! their bounds (I3), concrete receivers through the impls they match
//! (I6, the rust-analyzer trait-impl candidate tier) - then fields.
//! Not yet resolved here (later slices): union receivers and free-impl
//! method bodies as inference roots (their
//! member TYPES already resolve through the interface signature).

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

/// One resolved class-inherent method, wherever it is declared, plus the
/// receiver-driven instantiation of its owning class's generic params (the
/// frame prefix that `function_generic_frame` prepends for methods). The
/// owner is the method's own (`callable_owner_type`).
pub struct MethodCandidate<'db> {
    pub method: FunctionRef<'db>,
    pub class_args: Vec<Ty>,
}

/// Finds `name` among the methods of `receiver`'s owning class. The
/// receiver must already be structurally resolved (no top-level inference
/// var); aliases expand through the fact oracle.
pub fn lookup_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> Option<MethodCandidate<'db>> {
    if let Some((class, class_args)) = receiver_class(facts, receiver, 8) {
        // INHERENT methods only: post-erasure an implements-block method is
        // owned by its block (`MethodOwner::Impl`), never listed in
        // `class_data.methods`, and resolves through the impl tier
        // (`lookup_impl_member`). The AMBIGUITY rule - several implemented
        // interfaces declaring the name need `upcast<I>()` qualification even when
        // a candidate exists - is the callers' `concrete_member_ambiguity`
        // pre-check, not an exclusion here.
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

/// The member owner of `receiver`: its class declaration's name and the
/// generic arguments the receiver pins. Nominal classes own themselves; the
/// structural builtins (`int`, `T[]`, `image`, …) map through the compiler
/// alias registry to their carrier declaration, literals deferring to their
/// base primitive's class. Aliases are transparent: expand through the
/// oracle (fuel-bounded like every alias walk) and resolve on the expansion.
///
/// Source-backed and precompiled packages resolve the same owner; only the
/// declaration lookup differs ([`receiver_class`] vs the `PackageInterface`
/// row).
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
        // The language root is looked up here, for a BUILTIN receiver, and
        // not once up front: only a builtin needs it to name its carrier,
        // while a class receiver already carries its own head. Demanding it
        // eagerly made every class receiver unresolvable in a database with
        // no standard library installed, which is a state this database
        // supports.
        _ => {
            let (definition, args) = baml_type::compiler_aliases::member_owner(receiver)?;
            Some((definition.decl_name(facts.lang())?, args))
        }
    }
}

/// The class whose declaration owns `receiver`'s methods, with the generic
/// arguments the receiver pins (TIR: `resolve_builtin_member` call sites).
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

/// A resolved INTERFACE member (I3): the member's type, fully
/// instantiated for the receiver.
pub struct InterfaceMember<'db> {
    pub ty: Ty,
    /// Methods bind their receiver; fields do not take one.
    pub is_method: bool,
    /// Set when the member is a default method with OWN generic params:
    /// `ty` has the interface frame substituted but the own suffix still
    /// rigid, and the CALL SITE finishes the instantiation (turbofish or
    /// fresh vars) - rust-analyzer's `subst_for_def(parent_subst)` +
    /// `fill_with_inference_vars` split, the same discipline the
    /// class-method path applies through `MethodCandidate`.
    pub pending_own: Option<PendingOwnGenerics<'db>>,
    /// Where the member was found - the resolution's identity for the
    /// recorded tables. The resolver knows the declarer at the match; it
    /// returns what it computed (r-a's resolution fns hand back the
    /// target for `write_method_resolution` the same way).
    pub declarer: MemberDeclarer<'db>,
}

/// The declaration a resolved interface member came from, by dispatch
/// mode: symbolic receivers (existential, bounded var, rigid projection)
/// dispatch VIRTUALLY through the interface slot; concrete receivers
/// resolve through a specific impl block.
pub enum MemberDeclarer<'db> {
    /// A virtual FIELD read: the realized declaring-interface view (the
    /// runtime resolver's key) and the field's index in that interface's
    /// own declared field list.
    VirtualField {
        interface: InterfaceRef<'db>,
        realized: InferInterface,
        field_index: u32,
    },
    /// A virtual METHOD slot: only the interface and the member are
    /// statically known (a required method has no body; the default is
    /// one possible target).
    VirtualMethod {
        interface: InterfaceRef<'db>,
        /// The realized declaring-interface view the slot is reached
        /// through: the runtime resolver's key, recorded so no consumer
        /// derives it again from the receiver's type.
        realized: InferInterface,
        method: FunctionRef<'db>,
    },
    /// A concrete receiver's method through a matched impl: the method
    /// the impl provides when it does, else the interface's default body.
    ImplMethod {
        block: ImplRef<'db>,
        func: FunctionRef<'db>,
        /// The instantiation of `func`'s OWNER frame, realized by the impl
        /// match — carried so the call site never re-derives it: the impl's
        /// generic bindings (declaration order) for a method the impl
        /// provides (`func` impl-owned), `[Self = receiver, interface
        /// generics..]` for an adopted default (`func` interface-owned).
        /// The shape is `func`'s owner kind, never a separate fact.
        frame_type_args: Vec<Ty>,
    },
    /// A concrete receiver's interface FIELD through a matched impl.
    /// The backing class-field link is not resolved here yet, so
    /// consumers record nothing for this case (S16 follow-up).
    ImplField { block: ImplRef<'db> },
}

/// The pieces the call site needs to finish a method's instantiation: the
/// callable and the OWNER-frame prefix already pinned by the receiver
/// (`[Self, args..]` for an interface method — associated types are not
/// slots; the impl's realized generics for an impl-provided one). One shape
/// for both lanes: the call site asks the callable surface for the own
/// suffix.
pub struct PendingOwnGenerics<'db> {
    pub callable: FunctionRef<'db>,
    pub prefix: Vec<Ty>,
    /// The arms of a union receiver: the signature is instantiated once per
    /// arm (`instantiate_member_signature`). `None` for every other
    /// receiver.
    pub arms: Option<Vec<Ty>>,
}

/// The outcome of an interface-member lookup. Ambiguity is a DISTINCT
/// verdict from not-found (rustc's `MethodError::Ambiguity` next to
/// `NoMatch`): a member two realized-distinct interfaces declare must
/// report E0121/E0122 with its sources, never silently pick one or fall
/// through to an unrelated "no such member" report.
pub enum InterfaceMemberLookup<'db> {
    Found(InterfaceMember<'db>),
    /// Two or more realized-distinct interfaces declare the member.
    /// `sources` are the realized declaring interfaces, rendered
    /// qualified at report time for the `upcast<I>()` disambiguation hint.
    Ambiguous {
        sources: Vec<InferInterface>,
        is_field: bool,
    },
    /// A concrete receiver reached an interface FIELD: reachable only
    /// through an explicit `obj.upcast<I>().field` projection (TIR's rule -
    /// a class-owned field of the same name resolves earlier in the
    /// caller's ladder, so this is the interface-only case).
    FieldRequiresProjection {
        interface: InferInterface,
    },
    /// The member exists on the interface but uses `Self` outside the
    /// receiver position, so it is uncallable through an existential
    /// (or union) receiver - Rust's `dyn Trait` object-safety split.
    SelfRestricted {
        interface: InferInterface,
        position: crate::diagnostics::SelfCallPosition,
    },
    NotFound,
}

/// The interfaces a SYMBOLIC receiver resolves members through, and whether
/// the receiver is existential (which excludes members whose `Self` use makes
/// them uncallable through one).
///
/// `None` means the receiver is concrete: its members come from the impls it
/// matches, not from a bound list. This is the one derivation
/// [`lookup_interface_member`] and [`member_candidates`] share, so the
/// name-keyed lookup and the enumeration can never disagree about which
/// interfaces are in play.
pub(crate) fn member_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
) -> Option<(Vec<InferInterface>, bool)> {
    let (mut roots, existential) = declared_member_roots(db, facts, receiver)?;
    if !existential {
        for interface in
            crate::impls::applicable_default_interface_roots(db, viewer, facts, receiver)
        {
            if !roots.contains(&interface) {
                roots.push(interface);
            }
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
        // A rigid, irreducible projection: rustc's alias-bound
        // (`item_bounds`) candidates - the associated type's DECLARED
        // bound (`type Item extends Labeled`) is what its members
        // resolve through, realized for the projection's subject.
        InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } => Some((assoc_bound_roots(db, facts, base, interface, member), false)),
        _ => None,
    }
}

/// Resolves `name` as an interface member of `receiver` - an interface
/// existential (`Self` = the existential, one-`Self` gated) or a rigid
/// bounded var (`Self` = the variable; `Self`-typed params are sound).
/// A bounded var's bound list is a CONJUNCTION: every conjunct
/// contributes candidates. Within one conjunct the root shadows its
/// `requires` closure (root-wins); ACROSS the pool, declarers dedupe by
/// realized identity - a declarer two conjuncts both reach through
/// `requires` is one declarer, not an ambiguity (the associated-type
/// dedup discipline) - and two or more surviving declarers are
/// ambiguous. Concrete receivers' impl-provided members join with the
/// impls-for-receiver step (pinned pending).
pub fn lookup_interface_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> InterfaceMemberLookup<'db> {
    let Some((roots, existential)) = member_roots(db, viewer, facts, receiver) else {
        // Concrete receivers resolve through the impls they match - the
        // trait-impl candidate tier (I6).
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
    // A value receiver's members: `baml.Concrete`'s `type` is a static.
    let concrete_type = |interface: &InferInterface| {
        crate::impls::is_concrete_type_member(facts.lang(), &interface.name, name)
    };
    let collect_from_roots =
        |roots: &[InferInterface], declarers: &mut Vec<(InferInterface, InterfaceMember<'db>)>| {
            for root in roots {
                // Root-wins: the directly-named interface shadows its own closure.
                if !concrete_type(root)
                    && let Some(member) =
                        member_on_interface(db, facts, root, receiver, name, existential)
                {
                    push(declarers, root, member);
                    continue;
                }
                for required in crate::impls::direct_requires_closure(db, root, receiver, 8) {
                    if concrete_type(&required) {
                        continue;
                    }
                    if let Some(member) =
                        member_on_interface(db, facts, &required, receiver, name, existential)
                    {
                        push(declarers, &required, member);
                    }
                }
            }
        };
    collect_from_roots(&roots, &mut declarers);
    // An existential receiver (`x.upcast<I>()` or `v: I`) IS BAML's explicit
    // interface disambiguation view: if `I` (or its `requires` closure)
    // declares `name` — even if `name` is uncallable through an existential due
    // to the one-`Self` rule — resolve within `I` without falling through to an
    // unrelated `default implements`. Only when `I` does not declare `name` at
    // all do we fall back to directly visible `default implements` interfaces.
    let mut restricted_root: Option<(InferInterface, crate::diagnostics::SelfCallPosition)> = None;
    if existential && declarers.is_empty() {
        'check_restricted: for root in &roots {
            if let Some(position) = declared_method_self_restriction(db, facts, root, name) {
                restricted_root = Some((root.clone(), position));
                break;
            }
            for required in crate::impls::direct_requires_closure(db, root, receiver, 8) {
                if let Some(position) = declared_method_self_restriction(db, facts, &required, name)
                {
                    restricted_root = Some((required, position));
                    break 'check_restricted;
                }
            }
        }
    }
    let mut default_roots: Vec<InferInterface> = Vec::new();
    if existential && declarers.is_empty() && restricted_root.is_none() {
        default_roots =
            crate::impls::applicable_default_interface_roots(db, viewer, facts, receiver)
                .into_iter()
                .filter(|iface| !roots.contains(iface))
                .collect();
        collect_from_roots(&default_roots, &mut declarers);
    }
    // Root-wins across distinct roots (e.g. a declared bound `Sub` that
    // `requires` a default-impl interface `Base` shadows `Base`).
    if declarers.len() > 1 {
        let heads: Vec<InferInterface> =
            declarers.iter().map(|(target, _)| target.clone()).collect();
        declarers.retain(|(target, _)| {
            !heads.iter().any(|other| {
                other.name != target.name
                    && crate::impls::interface_requires(db, other, target, receiver, 8)
            })
        });
    }
    match declarers.len() {
        0 => {
            // No resolvable declarer - but an existential receiver may
            // have SKIPPED a declared method for using `Self` outside
            // the receiver position. Check explicit existential roots first,
            // then directly visible `default implements` roots so
            // `some_iface.eq(other)` keeps its `Self`-restricted diagnostic.
            if existential {
                if let Some((interface, position)) = restricted_root {
                    return InterfaceMemberLookup::SelfRestricted {
                        interface,
                        position,
                    };
                }
                for root in &default_roots {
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

/// Whether `target` declares method `name` with a `Self` use that makes it
/// uncallable through an existential receiver, and where that use sits.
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

/// The concrete-receiver impl tier's AMBIGUITY verdict alone - consulted
/// even when the class-inherent tier found a method, because:
/// 1. Two implemented interfaces declaring the name still need `upcast<I>()`
///    qualification (E0121, TIR's rule).
/// 2. BEP-104 Rule 4: an upstream inherent method colliding with a directly
///    visible `default implements` interface is also E0121-ambiguous,
///    disambiguated by UFCS `Type.method(x)` or `x.upcast<I>().method()`.
///
/// Returns `Some((sources, is_field, includes_inherent))`.
pub fn concrete_member_ambiguity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> Option<(Vec<InferInterface>, bool, bool)> {
    match lookup_impl_member(db, viewer, facts, receiver, name) {
        InterfaceMemberLookup::Ambiguous { sources, is_field } => {
            let includes_inherent = !is_field
                && sources
                    .iter()
                    .any(|iface| crate::impls::has_unconditional_default(db, iface));
            Some((sources, is_field, includes_inherent))
        }
        InterfaceMemberLookup::Found(member) if member.is_method => {
            let iface = match &member.declarer {
                MemberDeclarer::VirtualMethod { realized, .. } => Some(realized.clone()),
                MemberDeclarer::ImplMethod { block, .. } => {
                    crate::impls::impl_ref_interface(db, *block)
                }
                _ => None,
            };
            if let Some(iface) = iface
                && crate::impls::has_unconditional_default(db, &iface)
            {
                return Some((vec![iface], false, true));
            }
            None
        }
        _ => None,
    }
}

/// Concrete receivers: the rust-analyzer trait-impl candidate tier of
/// method resolution. Class-inherent methods were tried first (the
/// caller's ladder); here every impl the receiver matches contributes
/// its interface's members - fields, required signatures, and DEFAULT
/// methods realized at `Self` = the receiver, unpinned associated types
/// as symbolic projections the oracle reduces through the impl's
/// bindings (I5). Root-wins across providers (a provider another
/// provider `requires` is shadowed - the most-derived interface wins,
/// mirroring the symbolic receivers' tiering); distinct survivors are
/// ambiguous (None; S17 renders). Free-impl method BODIES as inference
/// roots are separate future work - the member TYPE here comes from the
/// interface signature either way.
fn lookup_impl_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> InterfaceMemberLookup<'db> {
    // An unsolved receiver instantiation cannot drive the impl matcher, but
    // an in-class or blanket impl is shaped at the class's OWN parameters,
    // so its match is decided by the head alone: probe at the rigid self
    // type and substitute the receiver's actual arguments back into the
    // result (the inherent tier tolerates unsolved class args the same
    // way — the argument rides along and unifies later). An impl whose
    // pattern pins the unsolved argument (`implements Foo for Bin<int>`)
    // genuinely depends on it and correctly stays unmatched until
    // inference solves the argument.
    //
    // The probe frame's rigid vars are PROBE-UNIQUE, never the class's own
    // `(index, name)` frame: `ParamTy` identity is index + name, and a
    // plain class frame can coincide with unrelated frames — the CALLER's
    // param env (`env_discharges_rigid_bounds` would discharge a bounded
    // blanket impl against an unrelated env var that happens to share the
    // identity — an over-match nothing re-checks) and a member's own
    // generics (an adopted default's own generic starts at
    // `1 + iface_generics`, inside the class frame's index range, and
    // `substitute_lookup_class_args` would capture it as a class arg). `$` is
    // unwritable in user identifiers, so `$probe$…` collides with nothing
    // a declaration produces; a bounded blanket therefore declines here
    // (fail closed) exactly like an argument-pinning impl.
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
    // A literal receiver resolves against its base primitive's impls, the
    // same widening `receiver_class` applies on the class-inherent rung
    // above ("literals defer to their base primitive's class") and
    // `impls_for_type` applies to the enumeration. `Self` widens with it:
    // bound to the literal, `cmp(self, other: Self)` on `"a"` would demand
    // a second `"a"` rather than any `string`.
    let receiver = &receiver.widen_literal();
    let mut providers: Vec<(InferInterface, InterfaceMember<'db>)> = Vec::new();
    let mut explicit_interfaces: Vec<InferInterface> = Vec::new();
    for resolved in impls_for_receiver(db, viewer, receiver) {
        if !env_discharges_rigid_bounds(db, facts, &resolved) {
            continue;
        }
        let implemented = resolved.implemented();
        if !explicit_interfaces.contains(&implemented) {
            explicit_interfaces.push(implemented.clone());
        }
        if crate::impls::is_concrete_type_member(facts.lang(), &implemented.name, name) {
            continue;
        }
        if let Some(mut member) =
            member_on_interface(db, facts, &implemented, receiver, name, false)
            && !providers.iter().any(|(seen, _)| *seen == implemented)
        {
            // Concrete dispatch. The interface answered the DECLARATION
            // question (the member exists, its kind, the one-`Self` gate);
            // the IMPL answers which function runs. Rust-trait semantics:
            // an impl PROVIDES a method — whose signature may legally
            // refine the interface's (narrower `throws`, effect-parametric
            // callback params; E0120's subtype check ratifies it) and is
            // what the call must type against — or leaves it to the
            // interface's default body, whose signature IS the
            // interface's.
            if member.is_method {
                match resolved.provided_method(db, name) {
                    Some(callable) => {
                        // The provided method's frame: the impl's generic
                        // params realized through the match, in declaration
                        // order. A matched impl binds every declared param
                        // (E0207: each appears in the for-type or the
                        // interface ref), so an absent binding is a resolver
                        // bug, never a state to paper over with a stand-in
                        // type. The own suffix (declared generics and
                        // synthetic effect params alike) stays rigid for the
                        // CALL SITE to finish, as on the class-method road.
                        // The same discipline whichever lane the method comes
                        // from: an exported row supplies its OWN refined
                        // signature, `linkability` and `builtin_kind` (a
                        // mounted `rust function` impl method stays reserved
                        // through this row, not the interface's).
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
                        // The interface's default body runs; the typing from
                        // `member_on_interface` already IS its signature.
                        // Only the declarer narrows to the matched impl.
                        member.declarer = match member.declarer {
                            MemberDeclarer::VirtualMethod {
                                interface,
                                realized,
                                method,
                            } => {
                                // Adoption names the interface's default
                                // body, source or served alike, so a
                                // consumer resolves one call the same way
                                // however its dependency was installed. An
                                // INCOMPLETE impl (required method not
                                // provided, already diagnosed) has no body
                                // to name and keeps the virtual declarer.
                                match crate::impls::interface_default_body(
                                    db,
                                    &implemented.name,
                                    name,
                                ) {
                                    Some(default) => {
                                        // The default's frame: `[Self =
                                        // receiver, iface args..]` —
                                        // associated types are not slots.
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
                // Interface FIELDS: a source block is the declarer (its
                // field links live there); mounted rows keep the
                // interface view.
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
    if !receiver.has_error() {
        // BEP-104 Rule 4: directly visible `default implements` interfaces
        // compete on equal footing with unrelated explicit interfaces —
        // excluding any interface `D` for which `receiver` already has an
        // explicit `implements D` (Rule 2: same-interface explicit replaces default).
        for interface in crate::impls::visible_default_interface_candidates(db, viewer) {
            if explicit_interfaces.contains(&interface)
                || providers.iter().any(|(seen, _)| *seen == interface)
            {
                continue;
            }
            if let Some(member) = member_on_interface(db, facts, &interface, receiver, name, false)
                && crate::impls::default_root_applies(db, facts, receiver, &interface)
            {
                providers.push((interface, member));
            }
        }
    }
    // Interface FIELDS on a concrete receiver are projection-only (TIR's
    // rule): a class-owned field of the same name resolved earlier in the
    // caller's ladder, so a field reached here needs `obj.upcast<I>().field` -
    // and two distinct declaring interfaces make even that ambiguous.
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

    // Interface methods: the most-derived provider shadows the ones it
    // `requires` (root-wins); distinct survivors are ambiguous (E0121).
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

/// The alias-bound roots of a projection receiver: the associated
/// type's declared bound, lowered in the interface frame and realized
/// with `Self` = the projection's base - the assoc's own slot realizes
/// to the projection itself, so a `Self.Item`-mentioning bound lands
/// back on the receiver.
fn assoc_bound_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    base: &Ty,
    interface_ref: &baml_type::interned::InferInterface,
    member: &Name,
) -> Vec<InferInterface> {
    // Empty is a real answer here, not a shrug: it must mean the projection
    // GENUINELY has no bound roots (an unbounded associated type, or a bound
    // whose declaration already failed with its own diagnostic). Every other
    // early exit is a construction-bug state the projection's own validation
    // excludes, asserted in debug and conservatively memberless in release.
    if let Some(crate::package_interface::ExportedType::Interface {
        associated_types, ..
    }) = crate::package_interface::mounted_type_row(db, &interface_ref.name)
    {
        let Some(assoc) = associated_types.iter().find(|assoc| assoc.name == *member) else {
            // Projections carry members validated against their qualifier
            // (lowering) or read off its declaration (engine construction).
            debug_assert!(
                false,
                "projection member `{member}` is not declared by its mounted qualifier"
            );
            return Vec::new();
        };
        if assoc.bound.is_none() {
            // The genuine no-roots answer: an unbounded associated type
            // gives a rigid projection nothing to resolve members through.
            return Vec::new();
        }
        return match crate::impls::realized_assoc_bound(db, interface_ref, base, member)
            .and_then(|ty| InferInterface::of_ty(&ty))
        {
            Some(bound) => vec![bound],
            // The export format keeps mounted bounds interface-shaped and
            // arity is pinned by construction (the instantiation's own
            // assert), so a DECLARED bound cannot fail to realize.
            None => {
                debug_assert!(false, "a declared mounted assoc bound failed to realize");
                Vec::new()
            }
        };
    }
    let Some(Definition::Interface(interface)) = facts.definition_of(&interface_ref.name) else {
        // A qualifier survives lowering only by resolving (an unresolved
        // name becomes the diagnosed Error sentinel, which projects
        // nothing), and this name is neither a mounted row nor local.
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
        // Same contract as the mounted arm's member lookup.
        debug_assert!(
            false,
            "projection member `{member}` is not declared by its qualifier"
        );
        return Vec::new();
    };
    let Some(bound) = assoc.bound else {
        // The genuine no-roots answer (rustc's alias-bound tier: an
        // associated type without item bounds contributes no candidates).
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
        // Asserted inside `interface_instantiation`.
        return Vec::new();
    };
    let realized = crate::lower::substitute_params(&bound_ty, &instantiation);
    match realized.kind() {
        InferTy::Interface(name, args, pins) => vec![InferInterface::new(
            name.clone(),
            args.clone(),
            pins.clone(),
        )],
        // A bound that realizes to a non-interface (`type Item extends
        // int`, `extends Self`) or to the Error sentinel was already
        // rejected where it was declared (`GenericBoundNotInterface`, or
        // the bound's own lowering diagnostics): the program is failing,
        // and no roots is the bounded degradation of that diagnosed
        // declaration, not a fresh verdict.
        _ => Vec::new(),
    }
}

/// The impl tier of a concrete type's member surface: the methods of the
/// interfaces its impls provide. A bare `C.member` also resolves as
/// `(C as I).member` with the qualifier inferred, so these belong to the
/// type's members (fields do not — see [`type_member_candidates`]). The impl
/// set is [`impls_of_type`] — the same one the IDE's listings show, so
/// completion and describe cannot disagree.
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
    // `baml.Concrete` last: a `type` another interface declares keeps the
    // name, as it does in `determine_concrete`.
    explicit.sort_by_key(|interface| {
        crate::impls::is_concrete_type_member(facts.lang(), &interface.name, &Name::new("type"))
    });
    for implemented in explicit
        .into_iter()
        .chain(crate::impls::applicable_default_interface_roots(
            db,
            viewer,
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

/// The impls a CONCRETE TYPE's member surface draws on — the ONE enumeration
/// behind completion ([`type_member_candidates`]) and the IDE's type listings
/// (describe, hover): every impl [`crate::impls::impls_for_type`] finds for
/// the type at its own generic params ([`crate::lower::declaration_self_ty`])
/// — in-body, out-of-body in any file, blanket, mounted or precompiled alike
/// (rustdoc parity) — kept only when an EMPTY param env discharges the
/// rigid-bound obligations the match leaves. A declaration's members do not
/// depend on where the reader stands, and an impl whose bounds an empty env
/// cannot discharge is one a bare qualifier cannot reach either.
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

/// [`crate::impls::impls_for_type`] for an ENGINE (interned) receiver.
///
/// Enumeration takes a plain goal, so the interned receiver states its
/// openness disposition here: an open receiver enumerates NOTHING. A goal
/// that can still change shape must not commit to an impl set (inference
/// variables are the method PROBE's candidate tier, not this one).
///
/// Only the two INFERENCE-side sites need this: both take their receiver
/// straight from `structurally_resolve`, which legitimately yields an
/// unsolved variable (`let x = []; x.foo()`). The IDE enumeration
/// ([`member_candidates`]) carries a [`ClosedTy`](baml_type::interned::ClosedTy)
/// from its entry point instead, so it converts totally and never reaches
/// this check.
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

/// Discharges the bounds `bounds_hold` skipped as vacuous - impl params
/// bound to RIGID vars - against the caller's param env: rustc's
/// caller-bound (`ParamCandidate`) tier, checked here because the env
/// exists at this layer and not inside the db-only impl search.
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
            // Pins are outputs, not part of the relation.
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

/// Whether the param env proves rigid `actual` implements `goal`: the
/// declared env clause for the var, or anything in its elaborated
/// `requires` closure, whose head matches the goal. Structured
/// rigid-carrying actuals fall back to the impl search (which admits
/// placeholders).
fn env_proves<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    actual: &Ty,
    goal: &InferInterface,
) -> bool {
    if crate::impls::has_unconditional_default(db, goal) {
        return true;
    }
    if let Some(eligible) = crate::impls::tuple_compare_verdict(db, facts, actual, goal) {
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

/// Trade the probe's rigid class vars for the receiver's actual (possibly
/// still-unsolved) arguments in every type a lookup result carries — the
/// member type, pending prefixes, declarer frames, and realized interface
/// views; the tail of `lookup_impl_member`'s rigid-probe road. Keyed by full
/// `ParamTy` identity (index AND name), never index alone: the probe's result
/// mixes the class frame's rigid vars with a method's own rigid generics,
/// whose frame indices can collide. A param the frame repeats takes the
/// argument at its first position.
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

/// A member declared DIRECTLY on `target`, instantiated for `receiver`.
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
        // The row lives in a served package (the loc above proved it), so
        // the ungated mint is the honest one here.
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

    // Fields first (mirroring the class path's field-before-method).
    if let Some(index) = data.fields.iter().position(|field| field.name == *name) {
        let field_ty = declared_interface_field_ty(db, DeclRef::Source(interface), index);
        return Some(InterfaceMember {
            ty: crate::lower::substitute_params(&field_ty, &instantiation),
            is_method: false,
            pending_own: None,
            declarer: MemberDeclarer::VirtualField {
                interface: DeclRef::Source(interface),
                realized: target.clone(),
                // The index space every implementation is baked against
                // is the interface's OWN declared field list, not the
                // requires-closure flattening (which dedups by name and
                // numbers differently).
                field_index: u32::try_from(index).expect("interface field count fits u32"),
            },
        });
    }

    // Methods - default and required alike: ONE item kind, one
    // signature road (r-a's shape; `body: None` is body lowering's
    // business, never resolution's).
    if let Some(&method) = data
        .methods
        .iter()
        .find(|&&method| baml_compiler2_hir::item_data::function_data(db, method).name == *name)
    {
        let callable = DeclRef::Source(method);
        if existential && callable_breaks_one_self(db, callable) {
            return None;
        }
        // The interface frame is the receiver's business; the method's
        // OWN generics (frame suffix, `map<R, E2>`, `seen<U>`) are the
        // call site's - hand them back for turbofish/fresh-var filling.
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

/// The declared type of the field at `index` in an interface's own field
/// list, over the interface frame (`Self`, then its generics).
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

// ── Enumeration: the completion counterpart of the lookups above ────────────

/// One member a receiver exposes, as ENUMERATION sees it.
///
/// Deliberately name-shaped: the member's TYPE comes from running the name
/// back through [`lookup_method`] / [`lookup_interface_member`], so a caller
/// can never offer a member that resolution would not find, and the two can
/// never disagree about what it means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberCandidate<'db> {
    pub name: Name,
    /// A method (call it) rather than a field (read it).
    pub is_method: bool,
    /// Declared without a `self` receiver, so it is reached through the TYPE
    /// (`int.parse("3")`), never through a value. Fields are never static.
    pub is_static: bool,
    pub source: MemberSource,
    /// Where the member is declared, as the walk that found it already knew.
    /// Handing this back costs nothing and saves every consumer a second
    /// by-name search through the same data to render a signature.
    pub decl: MemberDecl<'db>,
}

/// The declaration an enumerated member came from, wherever it lives: a
/// source item this database type-checks, or the identity of a served
/// package's exported row (whose facts every consumer reads through the
/// `extern_loc` row reads).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberDecl<'db> {
    /// A method: class-inherent, or an interface's required/default method.
    Method(crate::extern_loc::FunctionRef<'db>),
    /// A field of a class, by index into its declared field list.
    ClassField {
        class: crate::extern_loc::ClassRef<'db>,
        index: usize,
    },
    /// A field of an interface, by index into its declared field list.
    InterfaceField {
        interface: crate::extern_loc::InterfaceRef<'db>,
        index: usize,
    },
    /// An enum variant, by index into its declared variant list.
    EnumVariant {
        enum_loc: crate::extern_loc::EnumRef<'db>,
        index: usize,
    },
}

/// The tier an enumerated member came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberSource {
    /// The receiver's own class declares it — the class-inherent tier.
    Inherent,
    /// An interface the receiver reaches declares it: through a bound, an
    /// existential, an assoc-type bound, or an impl the receiver matches.
    Interface(InferInterface),
}

/// Every member name `receiver` exposes, in the resolution ladder's own
/// order: class-inherent first, then the interfaces the receiver reaches.
///
/// This walks exactly the tiers [`lookup_method`] and
/// [`lookup_interface_member`] walk, sharing `member_roots` with them, and
/// the first spelling of a name wins — which is the ladder's precedence, so
/// what is enumerated is what would resolve. Members two interfaces declare
/// ambiguously (E0121) are still enumerated once: the fix for an ambiguous
/// member is to qualify it, and a completion that hid the name could not
/// lead anyone there.
///
/// Language-internal members are omitted. That is not presentation: they are
/// "outside BAML's user-facing language surface" (`FunctionMetadata`), so no
/// source position can name one.
pub fn member_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &baml_type::interned::ClosedTy,
) -> Vec<MemberCandidate<'db>> {
    let mut out: Vec<MemberCandidate<'db>> = Vec::new();

    // Tier 1: the receiver's own class (`lookup_method`'s two branches).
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

    // Tier 2: the interfaces the receiver reaches — the same split the
    // lookups make between symbolic receivers (bounds) and concrete ones
    // (the impls they match).
    match member_roots(db, viewer, facts, receiver) {
        Some((roots, existential)) => {
            for root in &roots {
                extend_from_interface(db, facts, &mut out, root, existential);
                for required in crate::impls::direct_requires_closure(db, root, receiver, 8) {
                    extend_from_interface(db, facts, &mut out, &required, existential);
                }
            }
            if existential {
                for interface in
                    crate::impls::applicable_default_interface_roots(db, viewer, facts, receiver)
                {
                    if !roots.contains(&interface) {
                        extend_from_interface(db, facts, &mut out, &interface, true);
                    }
                }
            }
        }
        None => {
            // Total: the receiver arrived closed, so enumeration needs no
            // disposition here (contrast `impls_for_receiver`, whose
            // inference-side callers can still be open).
            for resolved in crate::impls::impls_for_type(db, viewer, &receiver.to_plain()) {
                if !env_discharges_rigid_bounds(db, facts, &resolved) {
                    continue;
                }
                let implemented = resolved.implemented();
                extend_from_interface(db, facts, &mut out, &implemented, false);
            }
            for interface in
                crate::impls::applicable_default_interface_roots(db, viewer, facts, receiver)
            {
                extend_from_interface(db, facts, &mut out, &interface, false);
            }
        }
    }

    out
}

/// The members a TYPE exposes to a qualified access: `int.parse("3")`,
/// `Range.new(0, 10)`, `baml.ops.Compare.cmp(a, b)`.
///
/// Keyed on the DECLARATION rather than a `Ty` because a type qualifier
/// names a declaration, not a value of it — `Range` is not `Range<int>`, and
/// synthesizing generic arguments to ask the value-side question would be
/// inventing a type nobody wrote. Both static members and instance members
/// come back: BAML has UFCS, so `int.min(a, b)` is the same call as
/// `a.min(b)`, and `is_static` is what tells the two forms apart.
///
/// FIELDS are not members of a type. UFCS turns a `self` receiver into an
/// argument, and a field has no argument to become — `Point.x` and
/// `Greet.field` are both `unresolved name`, so neither is enumerated here.
/// Enum variants are the opposite case: `Status.Active` is the only way to
/// name one, so they are the type's members and nothing else's.
///
// NOTE: carrier UFCS (`int.abs(a)`, `string.includes(s, "x")`) type-checks
// via the B-1080 bridging: a carrier class effectively does not exist as a
// type (`class_ty` reads `baml.Int` as `int`, …), so a carrier method's
// `self` compares against the primitive directly. TYPE_SYSTEM.md
// ("Concrete Types") records the rule and the two canonical-spelling
// exceptions (`reflect.Type`, `baml.future.Future`).
pub fn type_member_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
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
            // Impl-provided members: a bare `C.member` also resolves as
            // `(C as I).member` with the qualifier inferred, so the methods of
            // the interfaces C's impls provide belong to the type's member
            // surface (fields do not — see above). Enumerated in an empty
            // param env and from the VIEWER package's viewpoint so BEP-104
            // `default implements` visibility matches typechecking (direct
            // dependencies of `viewer`, never transitive or sibling packages).
            extend_from_impls(
                db,
                viewer,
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
            // An enum is a concrete type like any other: it cannot carry an
            // in-body block, but in-body is not special.
            extend_from_impls(
                db,
                viewer,
                &mut out,
                &crate::lower::enum_self_ty(db, enum_loc),
            );
        }
        Definition::Interface(interface) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            // No one-`Self` exclusion here: a type qualifier names `Self`
            // explicitly (`(T as Iface).m` or inferred), so every method is
            // reachable — the exclusion is the EXISTENTIAL receiver's.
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
        // Only a type declaration has members to qualify into.
        _ => {}
    }
    out
}

/// The user-facing methods among a declaration's method list, with their
/// staticness — the one walk behind every enumeration of what a class or
/// interface declares, so the value rung and the type rung cannot disagree
/// about it. Language-internal members are dropped here, once: they are
/// "outside BAML's user-facing language surface" (`FunctionMetadata`), so no
/// source position can name one.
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
        // A value receiver's members: `baml.Concrete`'s `type` is a static.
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

/// The member rows `target` declares, as `(name, is_method)`.
///
/// The row SOURCES are [`member_on_interface`]'s, branch for branch — a
/// mounted interface row, else the source declaration — including its
/// one-`Self` exclusion for existential receivers. Keep the two in step: this
/// answers "what can be written", that one answers "what does it mean".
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

/// The interface frame's instantiation vector for a receiver:
/// `[Self, args..]` - `Self` is the receiver, args come from the
/// reference. Associated types are not frame slots: interface-scoped
/// types reference them as projections over the `Self` slot, which
/// substitution turns into projections over the receiver - the oracle
/// then reduces each through the reference's pin, the receiver's
/// param-env bound, an existential's pins/defaults, or the matched impl
/// (`Facts::project`'s candidate order).
///
/// `None` only on a reference whose generic arity diverges from the
/// declaration - a state lowering makes unrepresentable (`enforce_arity`
/// pins written references to declared arity; engine-built references
/// copy the declaration's own frame), so it is asserted as a
/// construction bug and answered conservatively in release; padding the
/// frame instead would fabricate `Error` slots no diagnostic has
/// vouched for. `declared_arity` is the interface's own declared generic
/// count, from its source data or its exported row — one contract for both
/// lanes.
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

/// Whether frame slot 0 (`Self`) occurs illegally: any occurrence in a
/// non-top position, or a top occurrence when `top_ok` is false.
/// Projection bases are exempt.
pub(crate) fn self_occurs(ty: &Ty, top_ok: bool) -> bool {
    match ty.kind() {
        InferTy::TypeVar(param) if param.index() == 0 && param.as_str() == "Self" => !top_ok,
        InferTy::AssociatedTypeProjection { .. } => false,
        // Unions and optionals are covariant-transparent.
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

// ── Union member resolution (TIR's `resolve_union_member`) ─────────────

/// The outcome of resolving a member on a UNION receiver. A union behaves
/// as the intersection existential over the interfaces every arm
/// provides: the member resolves through the SINGLE shared interface that
/// declares it - inference sugar for `union.upcast<I>().member`. Class-owned
/// fields/methods of the arms are never reachable (they need not agree
/// across arms).
pub enum UnionMemberLookup<'db> {
    Found(InterfaceMember<'db>),
    /// Two or more shared interfaces declare the member.
    Ambiguous {
        sources: Vec<InferInterface>,
        is_field: bool,
    },
    /// The single shared declarer's method uses `Self` outside the
    /// receiver position - uncallable through the union view.
    SelfRestricted {
        interface: InferInterface,
        position: crate::diagnostics::SelfCallPosition,
    },
    /// No interface shared by every arm declares the member.
    NoCommonInterface,
    /// The member needs one type at a position where the arms bind an
    /// associated type differently: a method parameter, or a field (read
    /// and written). `types` are the arms' types for that position.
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
    // Root-wins across shared interfaces (a sub-interface shadows one it
    // `requires`). BEP-104: no `prefer_explicit_members` tie-breaking across
    // unrelated interfaces; distinct surviving providers are E0121 Ambiguous.
    if declarers.len() > 1 {
        let heads: Vec<InferInterface> =
            declarers.iter().map(|(target, _)| target.clone()).collect();
        declarers.retain(|(target, _)| {
            !heads.iter().any(|other| {
                other.name != target.name
                    && crate::impls::interface_requires(db, other, target, union_ty, 8)
            })
        });
    }
    match declarers.len() {
        0 => UnionMemberLookup::NoCommonInterface,
        1 => {
            let (iface, _) = declarers.pop().expect("len checked");
            // The virtual dispatch goes through the shared interface, but
            // `Self` binds to the union itself (the subtype of the
            // interface existential), so a `Self`-returning method yields
            // the union rather than the erased interface. One-`Self`
            // object safety applies exactly as for an existential.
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

/// A union member's type, instantiated once per arm. `Self` is the union,
/// but `Self.X` is whatever the arm holding the value binds, and two values
/// of one union can bind it differently, so no single type over the whole
/// union stands for it. What flows OUT (a method's return and throws) is the
/// union of the arms' types. What flows in (a method's parameters), or both
/// ways (a field), needs one type every arm agrees on.
fn type_union_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    mut member: InterfaceMember<'db>,
    interface: &InferInterface,
    union_ty: &Ty,
    arms: &[Ty],
) -> UnionMemberLookup<'db> {
    // The owner frame only: a method's own generics stay rigid for the call
    // site, which instantiates per arm again through `pending_own`.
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

/// A callable's signature at `instantiation`, per arm when the receiver is a
/// union (`arms`): the one instantiation a call site finishes with, whatever
/// the receiver. A union's parameters were proven to agree when the member
/// was looked up, so a disagreement here cannot arise and the first arm's
/// are the answer.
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

/// [`instantiate_member_signature`] for a union, checking that every arm
/// agrees on each parameter. `Err` carries the arms' types for the first
/// parameter they disagree on.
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

/// `declared` instantiated once per arm of a union `Self`
/// (`instantiation[0]`), each arm's projections reduced.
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

/// The one type every arm gives, when they all give the same one: identical
/// spellings, or closed types the oracle proves equivalent.
fn agreed(facts: &Facts<'_>, per_arm: &[Ty]) -> Option<Ty> {
    let (first, rest) = per_arm.split_first()?;
    rest.iter()
        .all(|other| other == first || crate::impls::eq_admitted(other, first, facts))
        .then(|| first.clone())
}

/// The realized interfaces one union arm provides: an interface
/// existential contributes itself plus its `requires` closure; a bounded
/// type variable contributes each conjunct's contribution; a concrete arm
/// contributes its matched impls' realized interfaces.
/// Structural roots are included only when they declare `name`.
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
    // Only default roots declaring `name` can matter to the caller, and
    // proving a conditional one (`Compare`) can walk the arm's whole type graph.
    for interface in crate::impls::visible_default_interface_candidates(db, viewer) {
        if !interfaces.contains(&interface)
            && interface_declares_member(db, &interface, name).is_some()
            && crate::impls::default_root_applies(db, facts, arm, &interface)
        {
            interfaces.push(interface);
        }
    }
    interfaces
}

/// Whether the interface declares `name`, and as which kind
/// (`Some(true)` = field). Side-effect-free - used to count shared
/// declarers before committing to a virtual resolution.
///
/// A thin reading of the shared declaration oracle: value-namespace
/// membership is one question, asked here and by item-projection
/// determination alike.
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
