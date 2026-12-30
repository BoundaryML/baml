//! The associated types an `implements` block binds.
//!
//! A block is read in two parts. Its header ([`crate::impls::impl_facts`])
//! says what the block implements and for which types, and is all that
//! choosing a block needs. Its bindings are read here, separately, because a
//! binding may mention a projection (`type A = (Q as I).A[]`) and following
//! one means choosing a block among all the headers, this block's included.
//!
//! Bindings are read one at a time (`impl_associated_type`). A binding may
//! need another one of its own block, on the way to choosing a block for
//! instance: with `implement<T extends I<A = int>> J for T`, reading
//! `(C as J).B` asks what `C` binds `A` to, and the binding that reads it may
//! be `C`'s own `Z`. That is no cycle, so what is read together must be no
//! more than the one binding.
//!
//! Reading a binding takes two steps. It is lowered with every projection on
//! a concrete type left as a projection, and those are then followed to the
//! types they stand for. Where one stands for another binding, that binding's
//! own answer is taken and only what its arguments add is followed further.
//!
//! A binding must come to an end this way. One that leads back to itself is
//! rejected where it is written, whatever arguments it is read at the second
//! time: what a binding mentions does not depend on its arguments, so it
//! would lead back to itself from there too. It reads as the error type
//! everywhere else.

use baml_base::Name;
use baml_compiler2_hir::loc::{DeclRef, ImplLoc};
use baml_type::{
    DeclName,
    interned::{ClosedTy, InferInterface, InferTy, Ty, TyVocabulary as _},
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    diagnostics::TirTypeError, extern_loc::ImplRef, facts::Facts,
    interfaces::ImplDiagnosticLocation,
};

/// How many times another binding may be read, each time at different
/// arguments, on the way to one projection's value before it is taken to grow
/// without end. A finite nesting such as `(Wrap<Wrap<Q>> as I).A` reads
/// `Wrap`'s binding once per level.
const MAX_BINDING_NESTING: usize = 128;

/// How many projections following one binding may read, not counting what the
/// bindings it reads had to read themselves.
const MAX_BINDING_STEPS: usize = 4096;

/// A chain of bindings, each reading the next, is as long as the program
/// makes it, and every link is a query inside a query. The stack is grown
/// when less than this is left, which one link has to fit in.
const STACK_RED_ZONE: usize = 512 * 1024;

/// How much stack is added each time.
const STACK_SEGMENT: usize = 8 * 1024 * 1024;

/// The associated types of one source `implements` block, in the order its
/// interface declares them: each one the block binds, and the declared default
/// of each one it leaves out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImplAssociatedTypes {
    pub types: Vec<(Name, ClosedTy)>,
    pub diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
}

/// One associated type of a source `implements` block.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ImplAssociatedType {
    /// `None` when the block's interface declares no such member, or the block
    /// leaves it out and it has no default.
    pub(crate) ty: Option<ClosedTy>,
    diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
}

impl ImplAssociatedType {
    fn rejected(name: Name, rejection: Rejection) -> Self {
        let error = match rejection {
            Rejection::Cyclic => TirTypeError::CyclicAssociatedTypeBinding { name: name.clone() },
            Rejection::TooLarge => {
                TirTypeError::AssociatedTypeBindingTooLarge { name: name.clone() }
            }
            Rejection::Unproven { subject, interface } => {
                TirTypeError::TypeDoesNotImplementInterface {
                    value_type: *subject,
                    interface: *interface,
                }
            }
        };
        Self {
            ty: Some(error_type()),
            diagnostics: vec![(error, ImplDiagnosticLocation::AssociatedBinding(name))],
        }
    }
}

fn error_type() -> ClosedTy {
    ClosedTy::from_plain(&baml_type::Ty::error())
}

#[derive(Debug, Clone, PartialEq)]
enum Rejection {
    Cyclic,
    TooLarge,
    /// The binding reads `(subject as interface).member`, and `subject`'s
    /// block binds an associated type to something other than `interface`
    /// says.
    Unproven {
        subject: Box<baml_type::Ty>,
        interface: Box<baml_type::Ty>,
    },
}

/// Why a binding could not be followed to an end.
enum Stop {
    Rejected(Rejection),
    /// It reads a type with an error in it, which was reported where that type
    /// is written.
    ReportedElsewhere,
}

impl From<Rejection> for Stop {
    fn from(rejection: Rejection) -> Self {
        Self::Rejected(rejection)
    }
}

/// All of the block's associated types, for a reader that wants the whole
/// block. One that is after a single member asks for that member
/// (`impl_associated_type`): it may itself be on the way to another.
#[salsa::tracked(returns(ref))]
pub fn impl_associated_types<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> ImplAssociatedTypes {
    let mut out = ImplAssociatedTypes::default();
    for name in crate::interfaces::impl_declared_associated_types(db, block) {
        let read = impl_associated_type(db, block, name.clone());
        out.diagnostics.extend(read.diagnostics.iter().cloned());
        if let Some(ty) = &read.ty {
            out.types.push((name, ty.clone()));
        }
    }
    out
}

/// The answer for a binding that cannot be read without reading it.
fn binding_cycle_result<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _block: ImplLoc<'db>,
    name: Name,
) -> ImplAssociatedType {
    ImplAssociatedType::rejected(name, Rejection::Cyclic)
}

/// The block's associated type `name`, with every projection in it followed
/// to its value. A projection on one of the block's own parameters has none
/// until the block is used, and stays.
#[salsa::tracked(returns(ref), cycle_result = binding_cycle_result)]
pub(crate) fn impl_associated_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
    name: Name,
) -> ImplAssociatedType {
    stacker::maybe_grow(STACK_RED_ZONE, STACK_SEGMENT, || {
        read_binding(db, block, name)
    })
}

fn read_binding<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
    name: Name,
) -> ImplAssociatedType {
    let mut errors = Vec::new();
    let Some(written) =
        crate::interfaces::lower_impl_associated_binding(db, block, &name, &mut errors)
    else {
        return ImplAssociatedType::default();
    };
    let written = Ty::from_plain(&written);
    let followed = if may_hold_projection(&written) {
        follow_binding(db, block, &name, &written)
    } else {
        Ok(written)
    };
    let mut read = match followed {
        Ok(followed) => ImplAssociatedType {
            ty: Some(ClosedTy::try_from(&followed).unwrap_or_else(|_| {
                unreachable!("following a closed type's projections leaves it closed")
            })),
            diagnostics: Vec::new(),
        },
        Err(Stop::ReportedElsewhere) => ImplAssociatedType {
            ty: Some(error_type()),
            diagnostics: Vec::new(),
        },
        Err(Stop::Rejected(rejection)) => ImplAssociatedType::rejected(name, rejection),
    };
    read.diagnostics.splice(
        0..0,
        errors
            .into_iter()
            .map(|error| (error, ImplDiagnosticLocation::InterfaceTarget)),
    );
    read
}

type BindingId<'db> = (ImplRef<'db>, Name);

fn follow_binding<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
    name: &Name,
    written: &Ty,
) -> Result<Ty, Stop> {
    let bounds = crate::lower::impl_generic_bounds(db, block);
    let mut follower = Follower {
        db,
        facts: Facts::with_bounds(
            db,
            baml_compiler2_hir::file_package::file_package(db, block.file(db)).root,
            bounds,
        ),
        block,
        member: name,
        own: None,
        active: Vec::new(),
        aliases: Vec::new(),
        followed_aliases: FxHashSet::default(),
        done: FxHashMap::default(),
        sizes: FxHashMap::default(),
        steps: 0,
    };
    // A rejected header is found by no projection, so nothing leads back to
    // its block. A projection is looked up by its base with any alias at its
    // head replaced, so the block's own target is kept in the same form: a
    // block `for CA` with `type CA = C` is the block of `(C as I).X`.
    if let Some(facts) = crate::impls::impl_facts(db, block).resolved() {
        let base = follower.unfold_alias_head(facts.for_ty_pattern.as_ty())?;
        follower.own = Some((base, facts.interface.as_reference().clone()));
    }
    let followed = follower.follow(written)?;
    if follower.node_count(&followed) > crate::alias::MAX_ALIAS_EXPANSION_NODES {
        return Err(follower.too_large(None).into());
    }
    Ok(followed)
}

/// One projection being followed. Associated types written on the qualifier
/// are left out: they are a claim about the block that applies, settled on its
/// own ([`Follower::settle_pins`]), and name no other member.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Projection {
    base: Ty,
    interface: DeclName,
    generics: Box<[Ty]>,
    member: Name,
}

struct Follower<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: Facts<'db>,
    /// The binding being read: the block, and the member it binds.
    block: ImplLoc<'db>,
    member: &'a Name,
    /// The block's own for-target and interface, if its header is valid.
    own: Option<(Ty, InferInterface)>,
    /// The projections being followed, outermost first, each with the binding
    /// it was found to read. The binding being read is none of them, since
    /// leading back to it ends the walk; what can still repeat is another
    /// binding, at arguments that lead back to it.
    active: Vec<(Projection, BindingId<'db>)>,
    /// The aliases being looked through.
    aliases: Vec<DeclName>,
    /// The aliases looked through to the end, so one that is named many times
    /// (`type A1 = (A0, A0)`, and so on up) is followed once.
    followed_aliases: FxHashSet<DeclName>,
    done: FxHashMap<Projection, Ty>,
    sizes: FxHashMap<Ty, u64>,
    steps: usize,
}

impl<'db> Follower<'_, 'db> {
    fn follow(&mut self, ty: &Ty) -> Result<Ty, Stop> {
        if !may_hold_projection(ty) {
            return Ok(ty.clone());
        }
        if let InferTy::TypeAlias(name) = ty.kind() {
            // An alias is a name for its body, so a cycle can run through it.
            // It keeps its name in the result.
            if !self.aliases.contains(name)
                && !self.followed_aliases.contains(name)
                && let Some(body) = crate::lower::alias_value_with_projections(self.db, name)
            {
                self.aliases.push(name.clone());
                self.follow(&Ty::from_plain(&body))?;
                self.aliases.pop();
                self.followed_aliases.insert(name.clone());
            }
            return Ok(ty.clone());
        }
        if let InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } = ty.kind()
        {
            // The associated types written on the qualifier are a claim about
            // the block that is meant. They are no part of what the projection
            // stands for, so they are settled apart (`Self::settle_pins`).
            let base = self.follow(base)?;
            let generics = interface
                .generics
                .iter()
                .map(|generic| self.follow(generic))
                .collect::<Result<Box<[Ty]>, _>>()?;
            let interface = InferInterface {
                name: interface.name.clone(),
                generics,
                associated_types: interface.associated_types.clone(),
            };
            let projection = Ty::intern(InferTy::AssociatedTypeProjection {
                base: base.clone(),
                interface: interface.clone(),
                member: member.clone(),
            });
            return self.follow_projection(projection, &base, &interface, member);
        }
        let mut failure = None;
        let mapped = ty.kind().map_children(|child| {
            if failure.is_some() {
                return child.clone();
            }
            self.follow(child).unwrap_or_else(|error| {
                failure = Some(error);
                child.clone()
            })
        });
        match failure {
            Some(failure) => Err(failure),
            None => Ok(Ty::intern(mapped)),
        }
    }

    /// Follow `projection`, whose parts have been followed already.
    fn follow_projection(
        &mut self,
        projection: Ty,
        base: &Ty,
        interface: &InferInterface,
        member: &Name,
    ) -> Result<Ty, Stop> {
        if base.has_error() || interface.generics.iter().any(Ty::has_error) {
            return Err(Stop::ReportedElsewhere);
        }
        let base = self.unfold_alias_head(base)?;
        // What a parameter or an interface type implements is its bounds,
        // which state their associated types outright.
        let interface = if matches!(base.kind(), InferTy::TypeVar(..) | InferTy::Interface(..)) {
            if let Some((_, pin)) = interface
                .associated_types
                .iter()
                .find(|(name, _)| name == member)
            {
                return self.follow(&pin.clone());
            }
            interface.clone()
        } else {
            self.settle_pins(&base, interface)?
        };
        let key = Projection {
            base,
            interface: interface.name.clone(),
            generics: interface.generics.clone(),
            member: member.clone(),
        };
        // The interface's arguments count as the base does: a binding can grow
        // either one each time it is read (`type A = (C as I<(T, T)>).A`).
        let mut size = self.node_count(&key.base);
        for generic in &key.generics {
            size = size.saturating_add(self.node_count(generic));
        }
        if size > crate::alias::MAX_ALIAS_EXPANSION_NODES {
            return Err(self.too_large(None).into());
        }
        if let Some(done) = self.done.get(&key) {
            return Ok(done.clone());
        }
        if self.active.iter().any(|(active, _)| *active == key) {
            return Err(Rejection::Cyclic.into());
        }
        let Some((value, binding)) = self.value_of(&key, &interface)? else {
            return Ok(projection);
        };
        self.steps += 1;
        let nesting = self
            .active
            .iter()
            .filter(|(_, active)| *active == binding)
            .count();
        if nesting >= MAX_BINDING_NESTING || self.steps > MAX_BINDING_STEPS {
            return Err(self.too_large(Some(&binding)).into());
        }
        self.active.push((key.clone(), binding));
        let followed = self.follow(&value)?;
        if self.node_count(&followed) > crate::alias::MAX_ALIAS_EXPANSION_NODES {
            return Err(self.too_large(None).into());
        }
        self.active.pop();
        self.done.insert(key, followed.clone());
        Ok(followed)
    }

    /// `interface` without the associated types written on it, once each is
    /// found to be what `base`'s block binds.
    fn settle_pins(
        &mut self,
        base: &Ty,
        interface: &InferInterface,
    ) -> Result<InferInterface, Stop> {
        let header = InferInterface {
            name: interface.name.clone(),
            generics: interface.generics.clone(),
            associated_types: Box::default(),
        };
        for (name, pin) in &interface.associated_types {
            let pinned = self.follow(pin)?;
            let projection = Ty::intern(InferTy::AssociatedTypeProjection {
                base: base.clone(),
                interface: header.clone(),
                member: name.clone(),
            });
            let bound = self.follow_projection(projection, base, &header, name)?;
            if pinned.has_error() || bound.has_error() {
                return Err(Stop::ReportedElsewhere);
            }
            let agree = match (ClosedTy::try_from(&pinned), ClosedTy::try_from(&bound)) {
                (Ok(pinned), Ok(bound)) => {
                    baml_type::normalize::equivalent_interned(&pinned, &bound, &self.facts)
                }
                (Ok(_) | Err(_), Ok(_) | Err(_)) => pinned == bound,
            };
            if !agree {
                return Err(unproven(base, interface).into());
            }
        }
        Ok(header)
    }

    /// The type `projection` stands for, and the binding that says so, with
    /// what the arguments add still to be followed. `None` for one that has no
    /// value here: its base is a parameter whose bounds do not fix the member,
    /// or implements nothing.
    fn value_of(
        &self,
        projection: &Projection,
        interface: &InferInterface,
    ) -> Result<Option<(Ty, BindingId<'db>)>, Stop> {
        let member = &projection.member;
        // The block's own member, however it is spelled. A blanket block's
        // target is a parameter, which no search among the blocks would lead
        // back here from.
        if self.own.as_ref().is_some_and(|(base, interface)| {
            *base == projection.base
                && interface.name == projection.interface
                && interface.generics == projection.generics
        }) {
            let value = self.bound_in(self.block, member)?;
            return Ok(value.map(|value| (value, (DeclRef::Source(self.block), member.clone()))));
        }
        if matches!(
            projection.base.kind(),
            InferTy::TypeVar(..) | InferTy::Interface(..)
        ) {
            let (Ok(base), Ok(interface)) = (
                ClosedTy::try_from(&projection.base),
                baml_type::Interface::try_from(interface),
            ) else {
                return Ok(None);
            };
            let step = baml_type::normalize::TypeContext::project(
                &self.facts,
                &base.to_plain(),
                &interface,
                member,
                1,
            );
            return Ok(match step {
                // What a bound or an interface type says of its own member is
                // charged to the binding that led to it.
                baml_type::normalize::ProjectionStep::Reduced(ty) => Some((
                    Ty::from_plain(&ty),
                    self.active.last().map_or_else(
                        || (DeclRef::Source(self.block), self.member.clone()),
                        |(_, binding)| binding.clone(),
                    ),
                )),
                baml_type::normalize::ProjectionStep::Opaque => None,
            });
        }
        let Some(resolved) = crate::impls::resolve_impl(self.db, &projection.base, interface)
        else {
            return Ok(None);
        };
        let value = match resolved.block() {
            DeclRef::Source(block) => self
                .bound_in(block, member)?
                .map(|ty| ty.substitute_bindings(&resolved.bindings)),
            DeclRef::External(_) => {
                crate::impls::resolved_pin(self.db, &resolved, &projection.base, member)
            }
        };
        Ok(value.map(|value| (value, (resolved.block(), member.clone()))))
    }

    /// What `block` binds `member` to, in terms of the block's own parameters.
    fn bound_in(&self, block: ImplLoc<'db>, member: &Name) -> Result<Option<Ty>, Stop> {
        if block == self.block && member == self.member {
            return Err(Rejection::Cyclic.into());
        }
        match &impl_associated_type(self.db, block, member.clone()).ty {
            Some(ty) if ty.has_error() => Err(Stop::ReportedElsewhere),
            Some(ty) => Ok(Some(ty.as_ty().clone())),
            None => Ok(None),
        }
    }

    /// `ty`, with an alias at its head replaced by what it names.
    fn unfold_alias_head(&mut self, ty: &Ty) -> Result<Ty, Stop> {
        let mut head = ty.clone();
        let mut seen: Vec<DeclName> = Vec::new();
        while let InferTy::TypeAlias(name) = head.kind()
            && !seen.contains(name)
            && let Some(body) = crate::lower::alias_value_with_projections(self.db, name)
        {
            seen.push(name.clone());
            head = self.follow(&Ty::from_plain(&body))?;
        }
        Ok(head)
    }

    /// The number of nodes in `ty` written out in full. A type that occurs
    /// many times is measured once and its size reused: a type that doubles
    /// at every step has few distinct parts.
    fn node_count(&mut self, ty: &Ty) -> u64 {
        if let Some(&count) = self.sizes.get(ty) {
            return count;
        }
        let mut count: u64 = 1;
        baml_type::interned::for_each_child(ty.kind(), |child| {
            count = count.saturating_add(self.node_count(child));
        });
        self.sizes.insert(ty.clone(), count);
        count
    }

    /// Why a walk that got too large, about to read `next`, is given up: a
    /// binding that is read inside itself grows without end.
    fn too_large(&self, next: Option<&BindingId<'db>>) -> Rejection {
        let mut read = FxHashSet::default();
        if self
            .active
            .iter()
            .map(|(_, binding)| binding)
            .chain(next)
            .all(|binding| read.insert(binding))
        {
            Rejection::TooLarge
        } else {
            Rejection::Cyclic
        }
    }
}

fn unproven(base: &Ty, interface: &InferInterface) -> Rejection {
    let closed = |ty: &Ty| {
        ClosedTy::try_from(ty)
            .unwrap_or_else(|_| unreachable!("a binding is written without inference variables"))
            .to_plain()
    };
    Rejection::Unproven {
        subject: Box::new(closed(base)),
        interface: Box::new(closed(&Ty::intern(InferTy::Interface(
            interface.name.clone(),
            interface.generics.clone(),
            interface.associated_types.clone(),
        )))),
    }
}

fn may_hold_projection(ty: &Ty) -> bool {
    ty.has_projection() || crate::impls::ty_contains_alias(ty)
}
