//! The associated types an `implements` block binds.
//!
//! A block is read in two parts. Its header ([`crate::impls::impl_facts`])
//! says what the block implements and for which types, and is all that
//! choosing a block needs. Its bindings are read here, separately, because a
//! binding may mention a projection (`type A = (Q as I).A[]`) and following
//! one means choosing a block among all the headers, this block's included.
//!
//! The bindings themselves are read in two steps:
//!
//! - `written_bindings` lowers them with every projection on a concrete type
//!   left as a projection, so it depends on headers alone.
//! - [`impl_associated_types`] follows those projections to the types they
//!   stand for. A binding must come to an end this way: one that leads back to
//!   itself, or to itself at ever larger arguments, is rejected where it is
//!   written, and reads as the error type everywhere else.

use baml_base::Name;
use baml_compiler2_hir::loc::{DeclRef, ImplLoc};
use baml_type::{
    DeclName,
    interned::{ClosedTy, InferInterface, InferTy, Ty, TyVocabulary as _},
};
use rustc_hash::FxHashMap;

use crate::{
    diagnostics::TirTypeError, extern_loc::ImplRef, facts::Facts,
    interfaces::ImplDiagnosticLocation,
};

/// How many times one binding may be read on the way to its own value, each
/// time at different arguments, before it is taken to grow without end.
/// A finite nesting such as `(Wrap<Wrap<Q>> as I).A` reads `Wrap`'s binding
/// once per level.
const MAX_BINDING_NESTING: usize = 128;

/// How many projections following one binding may read in all.
const MAX_BINDING_STEPS: usize = 4096;

/// The associated types of one source `implements` block, in the order its
/// interface declares them: each one the block binds, and the declared default
/// of each one it leaves out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImplAssociatedTypes {
    pub types: Vec<(Name, ClosedTy)>,
    pub diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
}

impl ImplAssociatedTypes {
    /// The answer for a block whose bindings cannot be read without reading
    /// them: every binding it writes is part of the cycle.
    fn cyclic(db: &dyn baml_compiler2_hir::Db, block: ImplLoc<'_>) -> Self {
        let mut out = Self::default();
        for binding in
            &baml_compiler2_hir::item_data::impl_block_data(db, block).associated_type_bindings
        {
            if out.types.iter().any(|(name, _)| *name == binding.name) {
                continue;
            }
            out.reject(&binding.name, Rejection::Cyclic);
        }
        out
    }

    fn reject(&mut self, name: &Name, rejection: Rejection) {
        let name = name.clone();
        self.diagnostics.push((
            match rejection {
                Rejection::Cyclic => {
                    TirTypeError::CyclicAssociatedTypeBinding { name: name.clone() }
                }
                Rejection::TooLarge => {
                    TirTypeError::AssociatedTypeBindingTooLarge { name: name.clone() }
                }
            },
            ImplDiagnosticLocation::AssociatedBinding(name.clone()),
        ));
        self.types
            .push((name, ClosedTy::from_plain(&baml_type::Ty::error())));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rejection {
    Cyclic,
    TooLarge,
}

fn bindings_cycle_result<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    block: ImplLoc<'db>,
) -> ImplAssociatedTypes {
    ImplAssociatedTypes::cyclic(db, block)
}

/// The block's associated types as written, with a projection on a concrete
/// type left in place ([`crate::lower::ConcreteProjections::Keep`]).
///
/// One shape needs a binding's value to be lowered at all: in `Q.A.B`, which
/// interface declares `B` can depend on what `Q.A` is. A cycle through that
/// is a cycle of bindings like any other.
#[salsa::tracked(returns(ref), cycle_result = bindings_cycle_result)]
fn written_bindings<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> ImplAssociatedTypes {
    let mut diagnostics = Vec::new();
    let types = crate::interfaces::lower_impl_associated_bindings(db, block, &mut diagnostics)
        .into_iter()
        .map(|(name, ty)| (name, ClosedTy::from_plain(&ty)))
        .collect();
    ImplAssociatedTypes {
        types,
        diagnostics: diagnostics
            .into_iter()
            .map(|error| (error, ImplDiagnosticLocation::InterfaceTarget))
            .collect(),
    }
}

/// The block's associated types, with every projection in them followed to
/// its value. A projection on one of the block's own parameters has none
/// until the block is used, and stays.
#[salsa::tracked(returns(ref), cycle_result = bindings_cycle_result)]
pub fn impl_associated_types<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> ImplAssociatedTypes {
    let written = written_bindings(db, block);
    let mut out = ImplAssociatedTypes {
        types: Vec::with_capacity(written.types.len()),
        diagnostics: written.diagnostics.clone(),
    };
    for (name, ty) in &written.types {
        if !may_hold_projection(ty) {
            out.types.push((name.clone(), ty.clone()));
            continue;
        }
        match follow_binding(db, block, name, ty) {
            Ok(resolved) => out.types.push((
                name.clone(),
                ClosedTy::try_from(&resolved).unwrap_or_else(|_| {
                    unreachable!("following a closed type's projections leaves it closed")
                }),
            )),
            Err(failure) => {
                // The fault lies with the bindings the cycle runs through, and
                // one that merely leads into it stays quiet. A failure that
                // none of them reports would be silent, so it is this one's.
                let here = (DeclRef::Source(block), name.clone());
                let reported_elsewhere = !failure.at_fault.contains(&here)
                    && failure
                        .visited
                        .iter()
                        .any(|other| *other != here && reports_itself(db, other));
                if reported_elsewhere {
                    out.types
                        .push((name.clone(), ClosedTy::from_plain(&baml_type::Ty::error())));
                } else {
                    out.reject(name, failure.rejection);
                }
            }
        }
    }
    out
}

/// Whether following `binding` from its own block fails through itself.
fn reports_itself(db: &dyn baml_compiler2_hir::Db, binding: &BindingId<'_>) -> bool {
    let (DeclRef::Source(block), name) = binding else {
        return false;
    };
    written_bindings(db, *block)
        .types
        .iter()
        .find(|(declared, _)| declared == name)
        .is_some_and(|(_, ty)| {
            follow_binding(db, *block, name, ty)
                .is_err_and(|failure| failure.at_fault.contains(binding))
        })
}

type BindingId<'db> = (ImplRef<'db>, Name);

/// Why a binding could not be followed to an end.
struct Failure<'db> {
    rejection: Rejection,
    /// The bindings that were being read more than once when it was given up,
    /// or the last one being read if none was.
    at_fault: Vec<BindingId<'db>>,
    /// Every binding that was being read.
    visited: Vec<BindingId<'db>>,
}

fn follow_binding<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
    name: &Name,
    written: &Ty,
) -> Result<Ty, Failure<'db>> {
    let bounds = crate::lower::impl_generic_bounds(db, block);
    // A rejected header is found by no projection, so nothing leads back to
    // its block.
    let own = crate::impls::impl_facts(db, block).resolved().map(|facts| {
        (
            facts.for_ty_pattern.as_ty().clone(),
            facts.interface.as_reference().clone(),
        )
    });
    let active = own
        .iter()
        .map(|(base, interface)| {
            let start = Projection {
                base: base.clone(),
                interface: interface.name.clone(),
                generics: interface.generics.clone(),
                member: name.clone(),
            };
            (start, (DeclRef::Source(block), name.clone()))
        })
        .collect();
    let mut follower = Follower {
        db,
        facts: Facts::with_bounds(
            db,
            baml_compiler2_hir::file_package::file_package(db, block.file(db)).root,
            bounds,
        ),
        block,
        own,
        active,
        aliases: Vec::new(),
        done: FxHashMap::default(),
        sizes: FxHashMap::default(),
        steps: 0,
    };
    let followed = follower.follow(written)?;
    if follower.node_count(&followed) > crate::alias::MAX_ALIAS_EXPANSION_NODES {
        return Err(follower.give_up(None));
    }
    Ok(followed)
}

/// One projection being followed. Associated types written on the qualifier
/// are left out: they constrain which block applies, and name no other member.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Projection {
    base: Ty,
    interface: DeclName,
    generics: Box<[Ty]>,
    member: Name,
}

struct Follower<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: Facts<'db>,
    block: ImplLoc<'db>,
    /// The block's own for-target and interface, if its header is valid.
    own: Option<(Ty, InferInterface)>,
    /// The projections being followed, outermost first, each with the binding
    /// it was found to read.
    active: Vec<(Projection, BindingId<'db>)>,
    /// The aliases being looked through.
    aliases: Vec<DeclName>,
    done: FxHashMap<Projection, Ty>,
    sizes: FxHashMap<Ty, u64>,
    steps: usize,
}

impl<'db> Follower<'db> {
    fn follow(&mut self, ty: &Ty) -> Result<Ty, Failure<'db>> {
        if !may_hold_projection(ty) {
            return Ok(ty.clone());
        }
        if let InferTy::TypeAlias(name) = ty.kind() {
            // An alias is a name for its body, so a cycle can run through it.
            // It keeps its name in the result.
            if !self.aliases.contains(name)
                && let Some(body) = crate::lower::alias_value_with_projections(self.db, name)
            {
                self.aliases.push(name.clone());
                self.follow(&Ty::from_plain(&body))?;
                self.aliases.pop();
            }
            return Ok(ty.clone());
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
        if let Some(failure) = failure {
            return Err(failure);
        }
        let InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } = &mapped
        else {
            return Ok(Ty::intern(mapped));
        };
        let (base, interface, member) = (base.clone(), interface.clone(), member.clone());
        self.follow_projection(Ty::intern(mapped), &base, &interface, &member)
    }

    /// Follow `projection`, whose parts have been followed already.
    fn follow_projection(
        &mut self,
        projection: Ty,
        base: &Ty,
        interface: &InferInterface,
        member: &Name,
    ) -> Result<Ty, Failure<'db>> {
        if let Some((_, pin)) = interface
            .associated_types
            .iter()
            .find(|(name, _)| name == member)
        {
            return Ok(pin.clone());
        }
        let key = Projection {
            base: self.unfold_alias_head(base)?,
            interface: interface.name.clone(),
            generics: interface.generics.clone(),
            member: member.clone(),
        };
        if self.node_count(&key.base) > crate::alias::MAX_ALIAS_EXPANSION_NODES {
            return Err(self.give_up(None));
        }
        if let Some(done) = self.done.get(&key) {
            return Ok(done.clone());
        }
        if let Some((_, binding)) = self.active.iter().find(|(active, _)| *active == key) {
            let binding = binding.clone();
            return Err(self.give_up(Some(binding)));
        }
        let Some((value, binding)) = self.value_of(&key, interface) else {
            return Ok(projection);
        };
        self.steps += 1;
        let nesting = self
            .active
            .iter()
            .filter(|(_, active)| *active == binding)
            .count();
        if nesting >= MAX_BINDING_NESTING || self.steps > MAX_BINDING_STEPS {
            return Err(self.give_up(Some(binding)));
        }
        self.active.push((key.clone(), binding));
        let followed = self.follow(&value)?;
        if self.node_count(&followed) > crate::alias::MAX_ALIAS_EXPANSION_NODES {
            return Err(self.give_up(None));
        }
        self.active.pop();
        self.done.insert(key, followed.clone());
        Ok(followed)
    }

    /// The type `projection` stands for, one step on, and the binding that
    /// says so. `None` for one that has no value here: its base is a
    /// parameter whose bounds do not fix the member, or implements nothing.
    fn value_of(
        &self,
        projection: &Projection,
        interface: &InferInterface,
    ) -> Option<(Ty, BindingId<'db>)> {
        let member = &projection.member;
        let here = DeclRef::Source(self.block);
        // The block's own member, however it is spelled. A blanket block's
        // target is a parameter, which no search among the blocks would lead
        // back here from.
        if self.own.as_ref().is_some_and(|(base, interface)| {
            *base == projection.base
                && interface.name == projection.interface
                && interface.generics == projection.generics
        }) {
            let value = written_type(self.db, self.block, member)?;
            return Some((value, (here, member.clone())));
        }
        if matches!(
            projection.base.kind(),
            InferTy::TypeVar(..) | InferTy::Interface(..)
        ) {
            let base = ClosedTy::try_from(&projection.base).ok()?.to_plain();
            let interface = baml_type::Interface::try_from(interface).ok()?;
            return match baml_type::normalize::TypeContext::project(
                &self.facts,
                &base,
                &interface,
                member,
                1,
            ) {
                // What a bound or an interface type says of its own member is
                // charged to the binding being followed.
                baml_type::normalize::ProjectionStep::Reduced(ty) => Some((
                    Ty::from_plain(&ty),
                    self.active
                        .last()
                        .map_or_else(|| (here, member.clone()), |(_, binding)| binding.clone()),
                )),
                baml_type::normalize::ProjectionStep::Opaque => None,
            };
        }
        let resolved = crate::impls::resolve_impl(self.db, &projection.base, interface)?;
        let binding = (resolved.block(), member.clone());
        let value = match resolved.block() {
            DeclRef::Source(block) => written_type(self.db, block, member)
                .map(|ty| ty.substitute_bindings(&resolved.bindings)),
            DeclRef::External(_) => {
                crate::impls::resolved_pin(self.db, &resolved, &projection.base, member)
            }
        }?;
        Some((value, binding))
    }

    /// `ty`, with an alias at its head replaced by what it names.
    fn unfold_alias_head(&mut self, ty: &Ty) -> Result<Ty, Failure<'db>> {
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

    /// The number of nodes in `ty` written out in full. Each distinct type is
    /// counted once, since a type that doubles at every step holds few.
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

    fn give_up(&self, closing: Option<BindingId<'db>>) -> Failure<'db> {
        let visited: Vec<BindingId<'db>> = self
            .active
            .iter()
            .map(|(_, binding)| binding.clone())
            .chain(closing)
            .collect();
        let repeated: Vec<BindingId<'db>> = visited
            .iter()
            .enumerate()
            .filter(|(index, binding)| visited[..*index].contains(binding))
            .map(|(_, binding)| binding.clone())
            .collect();
        if repeated.is_empty() {
            Failure {
                rejection: Rejection::TooLarge,
                at_fault: visited.last().cloned().into_iter().collect(),
                visited,
            }
        } else {
            Failure {
                rejection: Rejection::Cyclic,
                at_fault: repeated,
                visited,
            }
        }
    }
}

fn written_type(db: &dyn baml_compiler2_hir::Db, block: ImplLoc<'_>, member: &Name) -> Option<Ty> {
    written_bindings(db, block)
        .types
        .iter()
        .find(|(name, _)| name == member)
        .map(|(_, ty)| ty.as_ty().clone())
}

fn may_hold_projection(ty: &Ty) -> bool {
    ty.has_projection() || crate::impls::ty_contains_alias(ty)
}
