//! Member lookup: what `receiver.name` names, and what a type's members are.
//!
//! BAML has no autoderef or autoref: a receiver has at most one owning class
//! (its own, or the carrier class of a builtin, so `int[]` methods live on
//! `class baml.Array<T>`), and beyond that its members come from interfaces.
//! [`lookup_member`] is the one road for a value receiver of any kind. It
//! first PROBES for the interfaces that declare the name ([`Declarer`]), which
//! reads declarations only, then picks one or says why none can be picked,
//! and only then instantiates the picked member for the receiver.
//!
//! Class FIELDS are the caller's (`InferenceContext::class_field_access`):
//! where they rank depends on whether the member is read or called.

use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{class_data, enum_data, function_data, interface_data},
    loc::{DeclRef, FunctionLoc},
};
use baml_type::{
    DeclName, Name, ParamTy,
    interned::{InferInterface, InferTy, InterfaceVocabulary, Ty, TyVocabulary},
    normalize::TypeContext as _,
};
use rustc_hash::FxHashMap;

use crate::{
    callable::{
        SelfDispatch, callable_display_name, callable_self_dispatch, callable_signature,
        callable_takes_self, callable_throws_of, instantiate_callable_signature,
    },
    diagnostics::SelfCallPosition,
    extern_loc::{
        ClassRef, EnumRef, FunctionRef, InterfaceRef, extern_class_method, extern_class_row,
        extern_function_row, extern_interface_method, extern_interface_row, mounted_class_loc,
        mounted_interface_loc,
    },
    facts::Facts,
    impls::{
        AliasOnlyFacts, REQUIRES_CLOSURE_FUEL, ResolvedImpl, applicable_default_interface_roots,
        default_root_applies, direct_requires_closure, eq_admitted, expand_alias_head,
        has_unconditional_default, head_matches, implements_interface, impls_for_type,
        interface_requires, interned_ty, is_concrete_type_member, realized_assoc_bound,
        reduce_closed_projections, requires_heads, tuple_compare_verdict,
        visible_default_interface_candidates,
    },
    infer::{MemberResolution, MethodCallee, Receiver},
};

/// The class that declares `receiver`'s inherent members, and the generic
/// arguments the receiver pins. A class owns itself; a builtin (`int`, `T[]`,
/// `image`, ...) has a carrier class in the compiler alias registry, and a
/// literal has its base type's. Aliases are transparent.
pub(crate) fn receiver_class<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    receiver: &Ty,
) -> Option<(ClassRef<'db>, Vec<Ty>)> {
    let receiver = expand_alias_head(receiver, facts);
    let (name, args) = match receiver.kind() {
        InferTy::Class(name, args) => (name.clone(), args.to_vec()),
        // Only a builtin needs the language root to name its carrier. Asking
        // for it before the match would leave every class receiver without
        // members in a database that has no standard library installed.
        _ => {
            let (definition, args) = baml_type::compiler_aliases::member_owner(&receiver)?;
            (definition.decl_name(facts.lang())?, args)
        }
    };
    Some((class_named(db, facts, &name)?, args))
}

// ── Declarations, wherever they live ────────────────────────────────────────

pub(crate) fn class_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    name: &DeclName,
) -> Option<ClassRef<'db>> {
    match facts.definition_of(name) {
        Some(Definition::Class(class)) => Some(DeclRef::Source(class)),
        Some(_) => None,
        None => mounted_class_loc(db, name).map(DeclRef::External),
    }
}

fn method_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    methods: &[FunctionLoc<'db>],
    name: &Name,
) -> Option<FunctionRef<'db>> {
    methods
        .iter()
        .copied()
        .find(|&method| function_data(db, method).name == *name)
        .map(DeclRef::Source)
}

pub(crate) fn class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
    name: &Name,
) -> Option<FunctionRef<'db>> {
    match class {
        DeclRef::Source(class) => method_named(db, &class_data(db, class).methods, name),
        DeclRef::External(class) => {
            extern_class_method(db, class.head(db), name).map(DeclRef::External)
        }
    }
}

/// The field names and methods a class declares.
fn class_members<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> (Vec<&'db Name>, Vec<FunctionRef<'db>>) {
    match class {
        DeclRef::Source(class) => {
            let data = class_data(db, class);
            (
                data.fields.iter().map(|field| &field.name).collect(),
                data.methods.iter().copied().map(DeclRef::Source).collect(),
            )
        }
        DeclRef::External(class) => {
            let row = extern_class_row(db, class);
            let method = |name| {
                extern_class_method(db, class.head(db), name)
                    .unwrap_or_else(|| unreachable!("a method row of the class mints"))
            };
            (
                row.body.fields().iter().map(|(name, ..)| name).collect(),
                row.methods
                    .iter()
                    .map(|row| DeclRef::External(method(&row.name)))
                    .collect(),
            )
        }
    }
}

pub(crate) fn interface_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    name: &DeclName,
) -> Option<InterfaceRef<'db>> {
    match facts.definition_of(name) {
        Some(Definition::Interface(interface)) => Some(DeclRef::Source(interface)),
        Some(_) => None,
        None => mounted_interface_loc(db, name).map(DeclRef::External),
    }
}

pub(crate) fn interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    name: &Name,
) -> Option<FunctionRef<'db>> {
    match interface {
        DeclRef::Source(interface) => {
            method_named(db, &interface_data(db, interface).methods, name)
        }
        DeclRef::External(interface) => {
            extern_interface_method(db, interface.head(db), name).map(DeclRef::External)
        }
    }
}

/// The names of an interface's own fields, in declared order: the index space
/// every implementation is baked against, which the flattened `requires`
/// closure numbers differently.
fn interface_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<&'db Name> {
    match interface {
        DeclRef::Source(interface) => interface_data(db, interface)
            .fields
            .iter()
            .map(|field| &field.name)
            .collect(),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .fields
            .iter()
            .map(|(name, ..)| name)
            .collect(),
    }
}

/// An interface's methods, required and default alike.
fn interface_methods<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<FunctionRef<'db>> {
    match interface {
        DeclRef::Source(interface) => interface_data(db, interface)
            .methods
            .iter()
            .copied()
            .map(DeclRef::Source)
            .collect(),
        DeclRef::External(interface) => {
            let row = extern_interface_row(db, interface);
            row.required_methods
                .iter()
                .chain(row.default_methods)
                .map(|row| {
                    extern_interface_method(db, interface.head(db), &row.name)
                        .map(DeclRef::External)
                        .unwrap_or_else(|| unreachable!("a method row of the interface mints"))
                })
                .collect()
        }
    }
}

fn interface_arity(db: &dyn baml_compiler2_hir::Db, interface: InterfaceRef<'_>) -> usize {
    match interface {
        DeclRef::Source(interface) => interface_data(db, interface).generic_params.len(),
        DeclRef::External(interface) => extern_interface_row(db, interface).generic_params.len(),
    }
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
            let data = interface_data(db, interface);
            let ctx = crate::lower::lower_ctx_for_file(db, interface.file(db))
                .with_frame(crate::lower::interface_frame(db, interface))
                .with_bounds(crate::lower::interface_scope_bounds(db, interface));
            interned_ty(&crate::lower::reject_holes(
                &ctx.lower_type_ref(&data.type_refs, data.fields[index].type_ref),
            ))
        }
        DeclRef::External(interface) => {
            let (_, field_ty, _) = &extern_interface_row(db, interface).fields[index];
            Ty::from_plain(field_ty)
        }
    }
}

// ── The interfaces a receiver reaches ───────────────────────────────────────

/// The interfaces a SYMBOLIC receiver's type names: an existential itself, a
/// rigid variable's bounds, a rigid projection's declared bound (`type Item
/// extends Labeled`). `None` for a concrete receiver, whose members come from
/// the impls it matches.
fn bound_roots(
    db: &dyn baml_compiler2_hir::Db,
    facts: &Facts<'_>,
    receiver: &Ty,
) -> Option<Vec<InferInterface>> {
    match receiver.kind() {
        InferTy::Interface(..) => Some(InferInterface::of_ty(receiver).into_iter().collect()),
        InferTy::TypeVar(param) => Some(
            facts
                .type_var_bound(param)
                .iter()
                .map(InferInterface::from_constraint)
                .collect(),
        ),
        InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } => Some(
            realized_assoc_bound(db, interface, base, member)
                .and_then(|bound| InferInterface::of_ty(&bound))
                .into_iter()
                .collect(),
        ),
        _ => None,
    }
}

fn without_pins(interface: &InferInterface) -> InferInterface {
    InferInterface::new(
        interface.name.clone(),
        interface.generics.clone(),
        Box::new([]),
    )
}

/// `roots`, each followed by its `requires` closure, keeping those `wanted`,
/// each interface once: an implementation determines its associated types, so
/// a reference that pins them and one that does not name the same interface.
/// The closure of a root that `hides` it is not walked.
fn with_required(
    db: &dyn baml_compiler2_hir::Db,
    facts: &Facts<'_>,
    receiver: &Ty,
    roots: impl IntoIterator<Item = InferInterface>,
    wanted: impl Fn(&InferInterface) -> bool,
    hides: impl Fn(&InferInterface) -> bool,
) -> Vec<InferInterface> {
    let mut reached: Vec<InferInterface> = Vec::new();
    for root in roots {
        let required = if hides(&root) {
            Vec::new()
        } else {
            direct_requires_closure(db, &root, receiver, REQUIRES_CLOSURE_FUEL)
        };
        for interface in std::iter::once(root).chain(required) {
            if !wanted(&interface) {
                continue;
            }
            match reached
                .iter_mut()
                .find(|seen| head_matches(seen, &interface, facts))
            {
                Some(seen) if seen.associated_types.is_empty() => *seen = interface,
                Some(_) => {}
                None => reached.push(interface),
            }
        }
    }
    reached
}

/// The interfaces `receiver`'s own type gives it, with the impl that provides
/// each: the impls a concrete receiver matches, or a symbolic receiver's
/// bounds and what they require ([`with_required`]). A visible `default
/// implements` is one more bound of a type variable or projection; for other
/// receivers it is the caller's to add, since when it applies differs.
///
/// An impl is matched only by a CLOSED receiver: a type that can still change
/// shape must not commit to an impl set.
fn reached_interfaces<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    wanted: impl Fn(&InferInterface) -> bool,
    hides: impl Fn(&InferInterface) -> bool,
) -> Vec<(InferInterface, Option<ResolvedImpl<'db>>)> {
    if let Some(mut roots) = bound_roots(db, facts, receiver) {
        if !matches!(receiver.kind(), InferTy::Interface(..)) {
            roots.extend(applicable_default_interface_roots(
                db, viewer, facts, receiver,
            ));
        }
        return with_required(db, facts, receiver, roots, wanted, hides)
            .into_iter()
            .map(|interface| (interface, None))
            .collect();
    }
    let mut reached: Vec<(InferInterface, Option<ResolvedImpl<'db>>)> = Vec::new();
    if let Ok(closed) = baml_type::interned::ClosedTy::try_from(receiver) {
        for resolved in impls_for_type(db, viewer, &closed.to_plain()) {
            // The declaration test comes before the proof of the bounds.
            if wanted(resolved.facts.interface.as_reference())
                && env_discharges_rigid_bounds(db, facts, &resolved)
            {
                let interface = resolved.implemented();
                if !reached.iter().any(|(seen, _)| *seen == interface) {
                    reached.push((interface, Some(resolved)));
                }
            }
        }
    }
    reached
}

/// The impls a TYPE's member surface draws on, for completion
/// ([`type_member_candidates`]) and the IDE's listings alike: every impl
/// found for the type at its own generic params
/// ([`crate::lower::declaration_self_ty`]), in-body or out, blanket, mounted
/// or precompiled, whose bounds hold in an EMPTY param env. A declaration's
/// members do not depend on where the reader stands.
pub fn impls_of_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    self_ty: &baml_type::Ty,
) -> Vec<ResolvedImpl<'db>> {
    let facts = Facts::new(db, viewer);
    impls_for_type(db, viewer, self_ty)
        .into_iter()
        .filter(|resolved| env_discharges_rigid_bounds(db, &facts, resolved))
        .collect()
}

/// Discharges the bounds `bounds_hold` skipped as vacuous - impl params
/// bound to RIGID vars - against the caller's param env: rustc's
/// caller-bound (`ParamCandidate`) tier, checked here because the env
/// exists at this layer and not inside the db-only impl search.
fn env_discharges_rigid_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    resolved: &ResolvedImpl<'db>,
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
            let goal = without_pins(bound.as_reference()).substitute_bindings(&resolved.bindings);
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
    if has_unconditional_default(db, goal) {
        return true;
    }
    if let Some(eligible) = tuple_compare_verdict(db, facts, actual, goal) {
        return eligible;
    }
    let InferTy::TypeVar(param) = actual.kind() else {
        return implements_interface(db, actual, goal);
    };
    let eq = AliasOnlyFacts::new(db);
    for bound in facts.type_var_bound(param) {
        let root = InferInterface::from_constraint(&bound);
        let heads = requires_heads(db, &root, actual, REQUIRES_CLOSURE_FUEL);
        if heads.iter().any(|head| head_matches(head, goal, &eq)) {
            return true;
        }
    }
    false
}

// ── Lookup ──────────────────────────────────────────────────────────────────

/// What a member access on a value resolves to.
pub(crate) enum MemberLookup<'db> {
    /// A method of the receiver's own class, and the class generic arguments
    /// the receiver pins (the method frame's owner prefix).
    Inherent {
        method: FunctionRef<'db>,
        class_args: Vec<Ty>,
    },
    Interface(Box<InterfaceMember<'db>>),
    /// Unrelated interfaces declare the member (E0121/E0122); `sources` are
    /// the views `upcast<I>()` can name. `includes_inherent` when a method of
    /// the receiver's own class is one of the contenders.
    Ambiguous {
        sources: Vec<InferInterface>,
        is_field: bool,
        includes_inherent: bool,
    },
    /// An interface FIELD on a concrete receiver, which only
    /// `obj.upcast<I>().field` reads.
    FieldRequiresProjection {
        interface: InferInterface,
    },
    /// The member uses `Self` where an erased receiver (an existential or a
    /// union) cannot supply it.
    SelfRestricted {
        interface: InferInterface,
        position: SelfCallPosition,
    },
    /// A union's arms bind an associated type differently where the member
    /// needs one type: a method parameter, or a field (read and written).
    /// `types` are the arms' types for that position.
    AssociatedTypeConflict {
        is_method: bool,
        types: Vec<Ty>,
    },
    NotFound,
}

/// A member an interface declares, instantiated for a receiver.
pub(crate) struct InterfaceMember<'db> {
    /// The member's type with its OWNER frame substituted. A method's own
    /// generics are still rigid; the use site instantiates those, on top of
    /// `frame` ([`instantiate_member_signature`]).
    pub(crate) ty: Ty,
    /// The access as a value receiver's: a slot dispatched at run time through
    /// the view the member is reached by, or the method a matched impl runs.
    pub(crate) resolution: MemberResolution<'db, Ty>,
    /// The method the signature is read from; `None` for a field.
    pub(crate) method: Option<FunctionRef<'db>>,
    /// The instantiation of the owner frame: `[Self, interface generics..]`
    /// for a method the interface declares, the matched impl's own generics
    /// for one the impl provides.
    pub(crate) frame: Vec<Ty>,
    /// The arms of a union receiver, over which the signature is
    /// instantiated one by one.
    pub(crate) arms: Option<Vec<Ty>>,
}

/// One item of an interface's value namespace.
#[derive(Clone, Copy)]
enum InterfaceItem<'db> {
    Field(usize),
    Method(FunctionRef<'db>),
}

impl InterfaceItem<'_> {
    /// The `Self` use that makes the member uncallable on an erased receiver.
    fn self_restriction(self, db: &dyn baml_compiler2_hir::Db) -> Option<SelfCallPosition> {
        let InterfaceItem::Method(method) = self else {
            return None;
        };
        match callable_self_dispatch(db, method) {
            SelfDispatch::Breaks(position) => Some(position),
            SelfDispatch::OnParam(_) | SelfDispatch::NoSelfParam => None,
        }
    }
}

/// The item `name` DIRECTLY declared by `interface`, fields first.
fn interface_item<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    name: &Name,
) -> Option<InterfaceItem<'db>> {
    let field = match interface {
        DeclRef::Source(interface) => interface_data(db, interface)
            .fields
            .iter()
            .position(|field| field.name == *name),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .fields
            .iter()
            .position(|(field, ..)| field == name),
    };
    field
        .map(InterfaceItem::Field)
        .or_else(|| interface_method(db, interface, name).map(InterfaceItem::Method))
}

/// A lookup candidate: an interface the receiver reaches that declares the
/// member. Nothing is instantiated until one candidate is picked.
struct Declarer<'db> {
    realized: InferInterface,
    interface: InterfaceRef<'db>,
    item: InterfaceItem<'db>,
    /// The impl a concrete receiver matched.
    provider: Option<ResolvedImpl<'db>>,
}

impl Declarer<'_> {
    fn is_field(&self) -> bool {
        matches!(self.item, InterfaceItem::Field(_))
    }
}

/// Which of the interfaces that declare a member a lookup collects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Declaring {
    /// Those a lookup on one receiver picks from: an interface that declares
    /// the member hides what it requires, and a view of `I` resolves within
    /// `I` whenever `I` or its closure declares the member, callable or not.
    /// Only then do visible `default implements` interfaces get a turn.
    Nearest,
    /// All of them, for a union to intersect with its other arms'.
    Every,
}

/// The interfaces `receiver` reaches that declare `name`.
fn declarers<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
    which: Declaring,
) -> Vec<Declarer<'db>> {
    let declaration = |interface: &InferInterface| {
        // `baml.Concrete`'s `type` is a static, never a value's member.
        if is_concrete_type_member(facts.lang(), &interface.name, name) {
            return None;
        }
        let interface = interface_named(db, facts, &interface.name)?;
        Some((interface, interface_item(db, interface, name)?))
    };
    let declares = |interface: &InferInterface| declaration(interface).is_some();
    let existential = matches!(receiver.kind(), InferTy::Interface(..));
    let hides = |root: &InferInterface| {
        which == Declaring::Nearest
            && declaration(root)
                .is_some_and(|(_, item)| !existential || item.self_restriction(db).is_none())
    };
    let mut found = reached_interfaces(db, viewer, facts, receiver, declares, hides);
    match (receiver.kind(), which) {
        // One more bound already.
        (InferTy::TypeVar(_) | InferTy::AssociatedTypeProjection { .. }, _) => {}
        (InferTy::Interface(..), Declaring::Nearest) => {
            if found.is_empty() {
                let defaults = applicable_default_interface_roots(db, viewer, facts, receiver);
                found = with_required(db, facts, receiver, defaults, declares, hides)
                    .into_iter()
                    .map(|interface| (interface, None))
                    .collect();
            }
        }
        (_, Declaring::Nearest) if receiver.has_error() => {}
        _ => {
            for interface in visible_default_interface_candidates(db, viewer) {
                // The declaration test comes first: proving that a conditional
                // default (`Compare`) applies can walk the receiver's whole
                // type graph.
                if declares(&interface)
                    && !found.iter().any(|(seen, _)| *seen == interface)
                    && default_root_applies(db, facts, receiver, &interface)
                {
                    found.push((interface, None));
                }
            }
        }
    }
    found
        .into_iter()
        .filter_map(|(realized, provider)| {
            let (interface, item) = declaration(&realized)?;
            Some(Declarer {
                realized,
                interface,
                item,
                provider,
            })
        })
        .collect()
}

/// The one candidate left after an interface shadows those it `requires`.
fn pick<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    receiver: &Ty,
    mut found: Vec<Declarer<'db>>,
) -> Result<Declarer<'db>, MemberLookup<'db>> {
    if found.len() > 1 {
        let shadowed: Vec<bool> = found
            .iter()
            .map(|target| {
                found.iter().any(|other| {
                    other.realized.name != target.realized.name
                        && interface_requires(
                            db,
                            &other.realized,
                            &without_pins(&target.realized),
                            receiver,
                            REQUIRES_CLOSURE_FUEL,
                        )
                })
            })
            .collect();
        let mut shadowed = shadowed.into_iter();
        found.retain(|_| !shadowed.next().unwrap_or(false));
    }
    match found.len() {
        0 => Err(MemberLookup::NotFound),
        1 => Ok(found.remove(0)),
        _ => Err(ambiguous(found)),
    }
}

fn ambiguous(found: Vec<Declarer<'_>>) -> MemberLookup<'_> {
    MemberLookup::Ambiguous {
        is_field: found[0].is_field(),
        sources: found.into_iter().map(|found| found.realized).collect(),
        includes_inherent: false,
    }
}

/// Resolves `receiver.name` for a structurally resolved value receiver.
pub(crate) fn lookup_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
) -> MemberLookup<'db> {
    if let InferTy::Union(arms) = receiver.kind() {
        return lookup_union_member(db, viewer, facts, receiver, arms, name);
    }
    let inherent = receiver_class(db, facts, receiver)
        .and_then(|(class, class_args)| Some((class_method(db, class, name)?, class_args)));
    // `Self` widens with a literal receiver: `cmp(self, other: Self)` on `"a"`
    // takes any `string`, not a second `"a"`.
    let receiver = &receiver.widen_literal();
    let picked = pick_interface_declarer(db, viewer, facts, receiver, name, inherent.is_some());
    let Some((method, class_args)) = inherent else {
        return picked
            .map(|declarer| {
                interface_member(db, declarer, receiver, name)
                    .map_or(MemberLookup::NotFound, |member| {
                        MemberLookup::Interface(Box::new(member))
                    })
            })
            .unwrap_or_else(|failure| failure);
    };
    // An inherent method settles neither a clash between interfaces (E0121)
    // nor one with a visible `default implements` (BEP-104 rule 4).
    let defaulted = |interface: &InferInterface| has_unconditional_default(db, interface);
    match picked {
        Err(MemberLookup::Ambiguous { sources, .. }) => MemberLookup::Ambiguous {
            includes_inherent: sources.iter().any(defaulted),
            sources,
            is_field: false,
        },
        Ok(declarer) if defaulted(&declarer.realized) => MemberLookup::Ambiguous {
            sources: vec![declarer.realized],
            is_field: false,
            includes_inherent: true,
        },
        _ => MemberLookup::Inherent { method, class_args },
    }
}

/// The interface tiers of [`lookup_member`], for every receiver but a union.
/// Interface fields do not contend with an `inherent` method: only a view
/// reads one.
fn pick_interface_declarer<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &Ty,
    name: &Name,
    inherent: bool,
) -> Result<Declarer<'db>, MemberLookup<'db>> {
    if let Some((probe, args)) = rigid_probe(db, facts, receiver) {
        return match pick_interface_declarer(db, viewer, facts, &probe, name, inherent) {
            Ok(mut declarer) => {
                declarer.realized = declarer.realized.substitute_bindings(&args);
                if let Some(resolved) = &mut declarer.provider {
                    for actual in resolved.bindings.values_mut() {
                        *actual = actual.substitute_bindings(&args);
                    }
                }
                Ok(declarer)
            }
            Err(MemberLookup::Ambiguous {
                sources, is_field, ..
            }) => Err(MemberLookup::Ambiguous {
                sources: sources
                    .iter()
                    .map(|source| source.substitute_bindings(&args))
                    .collect(),
                is_field,
                includes_inherent: false,
            }),
            Err(MemberLookup::FieldRequiresProjection { interface }) => {
                Err(MemberLookup::FieldRequiresProjection {
                    interface: interface.substitute_bindings(&args),
                })
            }
            Err(failure) => Err(failure),
        };
    }

    let mut found = declarers(db, viewer, facts, receiver, name, Declaring::Nearest);
    match receiver.kind() {
        InferTy::Interface(..) => {
            let mut restricted = None;
            found.retain(|found| match found.item.self_restriction(db) {
                Some(position) => {
                    restricted.get_or_insert_with(|| MemberLookup::SelfRestricted {
                        interface: found.realized.clone(),
                        position,
                    });
                    false
                }
                None => true,
            });
            if let (true, Some(restricted)) = (found.is_empty(), restricted) {
                return Err(restricted);
            }
        }
        InferTy::TypeVar(_) | InferTy::AssociatedTypeProjection { .. } => {}
        // A concrete receiver.
        _ => {
            if inherent {
                found.retain(|found| !found.is_field());
            } else if found.iter().any(Declarer::is_field) {
                found.retain(Declarer::is_field);
                return Err(match found.len() {
                    1 => MemberLookup::FieldRequiresProjection {
                        interface: found.remove(0).realized,
                    },
                    _ => ambiguous(found),
                });
            }
        }
    }
    pick(db, receiver, found)
}

/// A class receiver whose arguments are still being inferred cannot drive the
/// impl matcher, but an in-class or blanket impl is matched by the class alone:
/// probe with rigid stand-ins for the class parameters, then trade them for the
/// actual arguments (the returned bindings). An impl whose pattern pins an
/// argument (`implements Foo for Bin<int>`) depends on it and stays unmatched.
///
/// The stand-ins are named `$probe$...`, which nothing in source can be. Under
/// the class's own names they could coincide, by index and name, with the
/// caller's type parameters and borrow their bounds, or capture a method's own
/// generics when traded back.
fn rigid_probe(
    db: &dyn baml_compiler2_hir::Db,
    facts: &Facts<'_>,
    receiver: &Ty,
) -> Option<(Ty, FxHashMap<ParamTy, Ty>)> {
    let InferTy::Class(name, args) = receiver.kind() else {
        return None;
    };
    if !args.iter().any(Ty::has_infer) {
        return None;
    }
    let Some(Definition::Class(class)) = facts.definition_of(name) else {
        return None;
    };
    let frame: Vec<ParamTy> = crate::lower::class_generic_frame(db, class)
        .iter()
        .map(|param| ParamTy::new(param.index(), Name::new(format!("$probe${}", param.name()))))
        .collect();
    let probe = crate::lower::class_ty(
        facts.lang(),
        name.clone(),
        frame
            .iter()
            .map(|param| Ty::intern(InferTy::TypeVar(param.clone())))
            .collect(),
    );
    Some((probe, frame.into_iter().zip(args.iter().cloned()).collect()))
}

/// The picked member, instantiated for `receiver`.
fn interface_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    declarer: Declarer<'db>,
    receiver: &Ty,
    name: &Name,
) -> Option<InterfaceMember<'db>> {
    let Declarer {
        realized,
        interface,
        item,
        provider,
    } = declarer;
    // The interface answered whether the member exists; the impl answers which
    // function runs, and that function's signature may refine the interface's
    // (a narrower `throws`). An incomplete impl (already diagnosed) has none.
    if let Some(resolved) = provider
        && let InterfaceItem::Method(_) = item
        && let Some((func, frame)) = resolved.method_with_frame(db, receiver, name)
    {
        return Some(InterfaceMember {
            ty: instantiate_callable_signature(db, func, &frame),
            resolution: MemberResolution::Method {
                callee: MethodCallee::Concrete {
                    impl_block: resolved.block(),
                    func,
                    frame_type_args: frame.clone(),
                },
                receiver: Receiver::Bound,
            },
            method: Some(func),
            frame,
            arms: None,
        });
    }
    let frame = interface_instantiation(receiver, &realized, interface_arity(db, interface))?;
    let ty = match item {
        InterfaceItem::Field(index) => crate::lower::substitute_params(
            &declared_interface_field_ty(db, interface, index),
            &frame,
        ),
        InterfaceItem::Method(method) => instantiate_callable_signature(db, method, &frame),
    };
    Some(virtual_member(
        interface, &realized, item, name, ty, frame, None,
    ))
}

/// A member dispatched through the view `realized` at run time.
fn virtual_member<'db>(
    interface: InterfaceRef<'db>,
    realized: &InferInterface,
    item: InterfaceItem<'db>,
    name: &Name,
    ty: Ty,
    frame: Vec<Ty>,
    arms: Option<Vec<Ty>>,
) -> InterfaceMember<'db> {
    let view = realized.existential();
    let (method, resolution) = match item {
        InterfaceItem::Field(index) => (
            None,
            MemberResolution::InterfaceVirtualField {
                interface,
                view,
                field_index: u32::try_from(index).expect("interface field count fits u32"),
                field: name.clone(),
            },
        ),
        InterfaceItem::Method(method) => (
            Some(method),
            MemberResolution::Method {
                callee: MethodCallee::Virtual {
                    interface,
                    view,
                    method: name.clone(),
                },
                receiver: Receiver::Bound,
            },
        ),
    };
    InterfaceMember {
        ty,
        resolution,
        method,
        frame,
        arms,
    }
}

/// The member `target` DIRECTLY declares, instantiated for `receiver`; an
/// `existential` receiver has no member that breaks the one-`Self` rule.
pub(crate) fn member_on_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    target: &InferInterface,
    receiver: &Ty,
    name: &Name,
    existential: bool,
) -> Option<InterfaceMember<'db>> {
    let interface = interface_named(db, facts, &target.name)?;
    let declarer = Declarer {
        realized: target.clone(),
        interface,
        item: interface_item(db, interface, name)?,
        provider: None,
    };
    if existential && declarer.item.self_restriction(db).is_some() {
        return None;
    }
    interface_member(db, declarer, receiver, name)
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
/// declaration - a state lowering makes unrepresentable (`fit_arity`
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

// ── Union receivers ─────────────────────────────────────────────────────────

/// A union has the members of the interfaces EVERY arm provides, and nothing
/// of any arm's own class. The access dispatches through the shared interface
/// with `Self` bound to the union, so a `Self`-returning method yields the
/// union and not the erased interface. A literal arm stands for its base type,
/// which is what implements the interface: `bump` on `1 | 2` returns an `int`.
fn lookup_union_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    union_ty: &Ty,
    arms: &[Ty],
    name: &Name,
) -> MemberLookup<'db> {
    let widened: Vec<Ty> = arms.iter().map(Ty::widen_literal).collect();
    let (union_ty, arms) = if widened == arms {
        (union_ty.clone(), arms)
    } else {
        (crate::infer::union_of_tys(facts, &widened), &widened[..])
    };
    let union_ty = &union_ty;
    let declarers_of = |arm: &Ty| declarers(db, viewer, facts, arm, name, Declaring::Every);
    let mut arms_left = arms.iter();
    let mut shared = arms_left.next().map_or_else(Vec::new, declarers_of);
    for arm in arms_left {
        if shared.is_empty() {
            break;
        }
        let theirs = declarers_of(arm);
        shared.retain_mut(|ours| {
            let shared_view = theirs
                .iter()
                .find_map(|their| shared_view(facts, &ours.realized, &their.realized));
            shared_view.is_some_and(|view| {
                ours.realized = view;
                true
            })
        });
    }
    let declarer = match pick(db, union_ty, shared) {
        Ok(declarer) => declarer,
        Err(failure) => return failure,
    };
    if let Some(position) = declarer.item.self_restriction(db) {
        return MemberLookup::SelfRestricted {
            interface: declarer.realized,
            position,
        };
    }
    let Declarer {
        realized,
        interface,
        item,
        ..
    } = declarer;
    let Some(frame) = interface_instantiation(union_ty, &realized, interface_arity(db, interface))
    else {
        return MemberLookup::NotFound;
    };
    // What flows OUT (a method's return and throws) is the union of the arms'
    // types. What flows in (a parameter), or both ways (a field), needs one
    // type every arm agrees on.
    let conflict = |types| MemberLookup::AssociatedTypeConflict {
        is_method: matches!(item, InterfaceItem::Method(_)),
        types,
    };
    let ty = match item {
        InterfaceItem::Field(index) => {
            let declared = declared_interface_field_ty(db, interface, index);
            let per_arm = instantiate_per_arm(facts, &declared, &frame, arms);
            match agreed(facts, &per_arm) {
                Some(ty) => ty,
                None => return conflict(per_arm),
            }
        }
        InterfaceItem::Method(method) => {
            for param in &callable_signature(db, method).params {
                let per_arm = instantiate_per_arm(facts, &Ty::from_plain(&param.ty), &frame, arms);
                if agreed(facts, &per_arm).is_none() {
                    return conflict(per_arm);
                }
            }
            instantiate_member_signature(db, facts, method, &frame, Some(arms))
        }
    };
    MemberLookup::Interface(Box::new(virtual_member(
        interface,
        &realized,
        item,
        name,
        ty,
        frame,
        Some(arms.to_vec()),
    )))
}

/// The view of one interface that two arms share: the pins both name, which
/// must agree. `None` for different interfaces or conflicting pins.
fn shared_view(
    facts: &Facts<'_>,
    a: &InferInterface,
    b: &InferInterface,
) -> Option<InferInterface> {
    if !head_matches(a, b, facts) {
        return None;
    }
    let mut pins = Vec::new();
    for (name, ours) in &a.associated_types {
        if let Some((_, theirs)) = b.associated_types.iter().find(|(pin, _)| pin == name) {
            if ours != theirs && !eq_admitted(ours, theirs, facts) {
                return None;
            }
            pins.push((name.clone(), ours.clone()));
        }
    }
    Some(InferInterface::new(
        a.name.clone(),
        a.generics.clone(),
        pins.into(),
    ))
}

/// A callable's signature at `instantiation`, per arm when the receiver is a
/// union (`arms`). The lookup proved that a union's arms agree on every
/// parameter, so the first arm's are the answer.
pub(crate) fn instantiate_member_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &Facts<'db>,
    callable: FunctionRef<'db>,
    instantiation: &[Ty],
    arms: Option<&[Ty]>,
) -> Ty {
    let Some(arms) = arms else {
        return instantiate_callable_signature(db, callable, instantiation);
    };
    let signature = callable_signature(db, callable);
    let outward = |declared: &baml_type::Ty| {
        let per_arm = instantiate_per_arm(facts, &Ty::from_plain(declared), instantiation, arms);
        agreed(facts, &per_arm).unwrap_or_else(|| crate::infer::union_of_tys(facts, &per_arm))
    };
    let inward = |declared: &baml_type::Ty| {
        instantiate_per_arm(facts, &Ty::from_plain(declared), instantiation, &arms[..1]).remove(0)
    };
    Ty::intern(InferTy::Function {
        params: signature
            .params
            .iter()
            .map(|param| baml_type::interned::InferFunctionParamTy {
                name: param.name.clone(),
                ty: inward(&param.ty),
                mode: param.mode,
            })
            .collect(),
        ret: outward(&signature.return_type),
        throws: outward(callable_throws_of(db, callable)),
    })
}

/// `declared` instantiated once per arm of a union `Self`
/// (`instantiation[0]`), each arm's projections reduced: `Self.X` is whatever
/// the arm holding the value binds, and two arms can bind it differently.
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
            reduce_closed_projections(facts, &instantiated, crate::infer::PROJECTION_FINALIZE_FUEL)
        })
        .collect()
}

/// The one type every arm gives, when they all give the same one: identical
/// spellings, or closed types the oracle proves equivalent.
fn agreed(facts: &Facts<'_>, per_arm: &[Ty]) -> Option<Ty> {
    let (first, rest) = per_arm.split_first()?;
    rest.iter()
        .all(|other| other == first || eq_admitted(other, first, facts))
        .then(|| first.clone())
}

// ── Enumeration: the completion counterpart of the lookups above ────────────

/// One member a receiver or a type exposes.
///
/// It carries no type: a consumer that wants one runs the name back through
/// [`lookup_member`], so the two can never disagree about what it means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberCandidate<'db> {
    pub name: Name,
    /// Declared without a `self` receiver, so it is reached through the TYPE
    /// (`int.parse("3")`), never through a value. Fields are never static.
    pub is_static: bool,
    pub source: MemberSource,
    /// Where the member is declared.
    pub decl: MemberDecl<'db>,
}

/// The declaration an enumerated member came from, wherever it lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberDecl<'db> {
    /// A method: class-inherent, or an interface's required/default method.
    Method(FunctionRef<'db>),
    /// A field of a class, by index into its declared field list.
    ClassField { class: ClassRef<'db>, index: usize },
    /// A field of an interface, by index into its declared field list.
    InterfaceField {
        interface: InterfaceRef<'db>,
        index: usize,
    },
    /// An enum variant, by index into its declared variant list.
    EnumVariant {
        enum_loc: EnumRef<'db>,
        index: usize,
    },
}

/// The tier an enumerated member came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemberSource {
    /// The receiver's own class declares it.
    Inherent,
    /// An interface the receiver reaches declares it.
    Interface(InferInterface),
}

/// Members in the lookup's own order of precedence: the first of a name wins.
/// Members two interfaces declare ambiguously (E0121) are still listed once:
/// the fix is to qualify the member, and hiding the name would lead nobody
/// there. Language-internal methods are left out, since no source position
/// can name one.
struct Members<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    out: Vec<MemberCandidate<'db>>,
}

impl<'db> Members<'db> {
    fn new(db: &'db dyn baml_compiler2_hir::Db) -> Self {
        Members {
            db,
            out: Vec::new(),
        }
    }

    fn push(&mut self, name: &Name, is_static: bool, source: MemberSource, decl: MemberDecl<'db>) {
        if self.out.iter().all(|candidate| candidate.name != *name) {
            self.out.push(MemberCandidate {
                name: name.clone(),
                is_static,
                source,
                decl,
            });
        }
    }

    fn method(&mut self, method: FunctionRef<'db>, source: MemberSource) {
        let internal = match method {
            DeclRef::Source(method) => function_data(self.db, method).metadata.is_language_internal,
            DeclRef::External(method) => extern_function_row(self.db, method).is_language_internal,
        };
        if !internal {
            self.push(
                callable_display_name(self.db, method),
                !callable_takes_self(self.db, method),
                source,
                MemberDecl::Method(method),
            );
        }
    }

    /// What the view `interface` gives a VALUE: its fields and methods, minus
    /// the methods an `existential` value cannot dispatch and
    /// `baml.Concrete`'s static `type`.
    fn value_interface(&mut self, facts: &Facts<'db>, target: &InferInterface, existential: bool) {
        let Some(interface) = interface_named(self.db, facts, &target.name) else {
            return;
        };
        let source = || MemberSource::Interface(target.clone());
        for (index, name) in interface_fields(self.db, interface).into_iter().enumerate() {
            let decl = MemberDecl::InterfaceField { interface, index };
            self.push(name, false, source(), decl);
        }
        for method in interface_methods(self.db, interface) {
            let name = callable_display_name(self.db, method);
            let hidden = is_concrete_type_member(facts.lang(), &target.name, name)
                || existential
                    && matches!(
                        callable_self_dispatch(self.db, method),
                        SelfDispatch::Breaks(_)
                    );
            if !hidden {
                self.method(method, source());
            }
        }
    }

    /// The methods of the interfaces `self_ty` implements: a bare `C.member`
    /// also resolves as `(C as I).member`. In an empty param env, but from
    /// `viewer`'s place, which decides what `default implements` it can see.
    fn type_impls(&mut self, viewer: baml_base::SourceRoot, self_ty: &baml_type::Ty) {
        let facts = Facts::new(self.db, viewer);
        let mut interfaces: Vec<InferInterface> = impls_of_type(self.db, viewer, self_ty)
            .iter()
            .map(ResolvedImpl::implemented)
            .collect();
        // `baml.Concrete` last: a `type` another interface declares keeps the
        // name, as it does in `determine_concrete`.
        interfaces.sort_by_key(|interface| {
            is_concrete_type_member(facts.lang(), &interface.name, &Name::new("type"))
        });
        interfaces.extend(applicable_default_interface_roots(
            self.db,
            viewer,
            &facts,
            &Ty::from_plain(self_ty),
        ));
        for target in interfaces {
            if let Some(interface) = interface_named(self.db, &facts, &target.name) {
                for method in interface_methods(self.db, interface) {
                    self.method(method, MemberSource::Interface(target.clone()));
                }
            }
        }
    }
}

/// Every member a value of type `receiver` exposes.
pub(crate) fn member_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &Facts<'db>,
    receiver: &baml_type::interned::ClosedTy,
) -> Vec<MemberCandidate<'db>> {
    let mut members = Members::new(db);
    if let Some((class, _)) = receiver_class(db, facts, receiver) {
        let (fields, methods) = class_members(db, class);
        for (index, name) in fields.into_iter().enumerate() {
            let decl = MemberDecl::ClassField { class, index };
            members.push(name, false, MemberSource::Inherent, decl);
        }
        for method in methods {
            members.method(method, MemberSource::Inherent);
        }
    }
    let existential = matches!(receiver.kind(), InferTy::Interface(..));
    let reached = reached_interfaces(db, viewer, facts, receiver, |_| true, |_| false)
        .into_iter()
        .map(|(interface, _)| interface);
    let defaults = applicable_default_interface_roots(db, viewer, facts, receiver);
    for interface in reached.chain(defaults) {
        members.value_interface(facts, &interface, existential);
    }
    members.out
}

/// The members a TYPE exposes to a qualified access: `int.parse("3")`,
/// `Range.new(0, 10)`, `baml.ops.Compare.cmp(a, b)`.
///
/// Keyed on the DECLARATION because that is what a type qualifier names:
/// `Range` is not `Range<int>`. Static and instance methods both come back,
/// since `int.min(a, b)` is the same call as `a.min(b)`; fields do not, since
/// a type has none to read. An enum's variants are its type's members and
/// nothing else's.
pub(crate) fn type_member_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    definition: Definition<'db>,
) -> Vec<MemberCandidate<'db>> {
    let mut members = Members::new(db);
    match definition {
        Definition::Class(class) => {
            for method in class_members(db, DeclRef::Source(class)).1 {
                members.method(method, MemberSource::Inherent);
            }
            members.type_impls(viewer, &crate::lower::class_self_ty(db, class));
        }
        Definition::Enum(enum_loc) => {
            for (index, variant) in enum_data(db, enum_loc).variants.iter().enumerate() {
                let decl = MemberDecl::EnumVariant {
                    enum_loc: DeclRef::Source(enum_loc),
                    index,
                };
                members.push(&variant.name, true, MemberSource::Inherent, decl);
            }
            members.type_impls(viewer, &crate::lower::enum_self_ty(db, enum_loc));
        }
        Definition::Interface(interface) => {
            // The one-`Self` rule is the existential receiver's: a type
            // qualifier names `Self`, so every method is reachable.
            for method in interface_methods(db, DeclRef::Source(interface)) {
                members.method(method, MemberSource::Inherent);
            }
        }
        Definition::Function(_) | Definition::Let(_) | Definition::TypeAlias(_) => {}
    }
    members.out
}
