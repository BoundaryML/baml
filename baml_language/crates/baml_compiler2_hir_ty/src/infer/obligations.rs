//! Obligations: decisions the walk cannot make yet because they need
//! information inference has not produced (an operator on a still-unsolved
//! generic, a bound on an argument variable). They follow rust-analyzer's
//! fulfillment semantics:
//!
//! - Registering one never fails and never guesses.
//! - [`InferenceContext::discharge_obligations_once`] attempts every pending
//!   obligation. It runs inside the `finish` fixpoint, interleaved with
//!   bound resolution, and at a structure demand. An attempt that depends on
//!   live variables STALLS and is retried next round; a decided one succeeds
//!   (possibly solving variables, which is what un-stalls other work) or
//!   fails with a report.
//! - What is still stalled at quiescence fails CLOSED, in
//!   [`InferenceContext::settle_stalled_obligations`]. Each stall records why
//!   it could not decide ([`Stall`]), so settling reads the reason instead of
//!   re-deriving one from the leftover type.
//!
//! The interleave is needed because an operator's output can be a lower
//! bound of the very variable its operand waits on (`?A`'s bounds contain
//! `?O`, and `?O`'s operand is `?A`). At quiescence bound resolution
//! therefore decides from the GROUND SUBSET of a class's bounds, and verifies
//! the variable-carrying ones afterwards.

use baml_compiler2_ast::ExprId;
use baml_type::{
    interned::{
        ClosedTy, InferInterface, InferTy, InferVar, InterfaceVocabulary, Ty, TyVocabulary,
    },
    normalize::TypeContext as _,
};

use super::{InferenceContext, unify::InferenceTable};

/// Why a type must implement an interface, which decides what proves it.
///
/// `TYPE_SYSTEM.md` derives subtyping FROM implements (a concrete `C <: I`
/// exactly when `C` implements `I`), and the arrow never runs backwards. A
/// goal that licenses dispatch on a TYPE is answered by the implements
/// relation, which is nominal: an impl row exists or it fails, so `never`
/// implements nothing it has no impl for. A goal that asks whether a VALUE
/// may be used through the interface is answered by subtyping, where `never`
/// holds vacuously and a union holds when every member does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GoalPurpose {
    /// A value used through the interface: flowing into an existential,
    /// iterated, or the receiver a method call dispatches on. Dispatch is
    /// keyed by the value at run time, so this is value inhabitation.
    Coercion,
    /// A declared bound on a generic param — a function's or class's own, or
    /// an impl header's, replayed when the impl is selected. Code under the
    /// bound may dispatch on the TYPE (`(T as I).make()`), so it is nominal,
    /// and the argument must be concrete (E0001): an abstract type has no
    /// single runtime type to dispatch on, and no impl makes an existential
    /// an implementor (`TYPE_SYSTEM.md`, "Generics on Functions"). The impl
    /// header is no exception — a blanket impl applies "to all concrete
    /// types satisfying the bounds" — and the ground resolver already rejects
    /// the candidate there, so selection must too or the two disagree.
    Bound,
}

/// One registered obligation.
pub(super) enum Obligation {
    /// `ty` must implement `interface`. There is no output to bind, but
    /// selection unifies the goal against the one impl (or bound) that
    /// proves it, which is how a goal's open args and pins solve. A failure
    /// reports the nominal does-not-implement diagnostic at `at`.
    Implements {
        ty: Ty,
        interface: InferInterface,
        at: ExprId,
        purpose: GoalPurpose,
        /// The goals whose confirmed impls required this one, the program's
        /// own goal first; empty for a goal the program asked directly. A
        /// report names the goal that failed and notes each of these, so a
        /// bound replayed from an impl header is tied back to what the
        /// program wrote (rustc's `ImplDerivedObligation`). Its length is how
        /// many impl headers were confirmed to reach this goal: a bounded
        /// blanket impl can be satisfied by another, so confirming one
        /// registers its own bounds, and this length is the budget that stops
        /// a self-satisfying impl from doing that forever (see
        /// [`InferenceContext::attempt_implements`]).
        required_for: Vec<RequiredFor>,
    },
    /// `lhs <op-interface> rhs` deferred: discharge re-runs the SAME
    /// ground operator dispatch (union distribution, literal widening,
    /// carried bounds included) and unifies `out` with its result.
    Operator {
        interface: &'static str,
        lhs: Ty,
        rhs: Option<Ty>,
        out: Ty,
        /// The registering expression - the no-impl diagnostic's anchor.
        at: ExprId,
    },
}

impl Obligation {
    /// A goal the program asks directly: `ty` must implement `interface` for
    /// `purpose`, reported at `at`.
    pub(super) fn implements(
        ty: Ty,
        interface: InferInterface,
        at: ExprId,
        purpose: GoalPurpose,
    ) -> Self {
        Obligation::Implements {
            ty,
            interface,
            at,
            purpose,
            required_for: Vec::new(),
        }
    }
}

/// A goal that confirming an impl for it made another goal of: the impl's
/// bounds had to hold for `subject` to implement `interface`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RequiredFor {
    /// As the goal spelled it.
    pub(super) subject: Ty,
    pub(super) interface: InferInterface,
}

/// Whether a bound must refuse `head` before consulting any implementation:
/// the type is not one concrete type (`TYPE_SYSTEM.md`, "Generics on
/// Functions"), because it spans several runtime types (a union, an
/// existential, `unknown`), none (`never`), or is a literal type, a subset of
/// a concrete type rather than one: its values use the base type's members,
/// but it is never a bound's type argument (the runtime's `bound_admits`
/// judges a host's or a `let type`'s argument by the same rule).
fn is_abstract_head(head: &InferTy) -> bool {
    let decided_elsewhere = matches!(
        head,
        // Symbolic: concreteness is the variable's own bound, which
        // caller-bound selection proves.
        InferTy::TypeVar(..)
            | InferTy::AssociatedTypeProjection { .. }
            // An open variable stalls, an alias head is expanded before this
            // is asked, and an error was reported already.
            | InferTy::InferVar { .. }
            | InferTy::TypeAlias(..)
            | InferTy::GenericTypeAlias(..)
            | InferTy::Error
    );
    !head.is_concrete() && !decided_elsewhere
}

/// Why an attempt could not decide its goal - and so, at quiescence, which
/// diagnostic owns it.
#[derive(Clone, Copy)]
enum Stall {
    /// Part of the goal is still unsolved: the subject is a variable, a
    /// union has not closed, a projection's base has not resolved, or a
    /// conditional default needs resolved components. This is not candidate
    /// ambiguity; the diagnostics for an undetermined type own it.
    Unresolved,
    /// The goal is decidable and MORE THAN ONE candidate decides it. More
    /// solving may still prune the set, so it retries; if nothing does, it
    /// is rustc's E0283 ("type annotations needed").
    Ambiguous,
}

/// A registered obligation and what its last attempt learned about it.
pub(super) struct Pending {
    obligation: Obligation,
    /// Why the last attempt left it pending. A goal not asked yet is
    /// [`Stall::Unresolved`]: nothing observed more than one candidate for it.
    stall: Stall,
}

/// The generic arguments and associated-type pins of one interface
/// instantiation.
#[derive(Clone, PartialEq)]
pub(super) struct InterfaceInstantiation {
    pub args: Vec<Ty>,
    pub pins: Vec<(baml_type::Name, Ty)>,
}

/// The one impl selection confirmed, with the instantiation of its own
/// parameters that confirms it.
type ConfirmedImpl<'db> = (
    &'db crate::impls::ImplFacts<'db>,
    rustc_hash::FxHashMap<baml_type::ParamTy, Ty>,
);

/// Why candidate selection picked nothing for a goal whose subject is known.
enum Unselected {
    /// More solving may still decide it.
    Stalled(Stall),
    /// No candidate can apply, whatever the goal's open variables become.
    NoCandidate,
}

impl<'db> InferenceContext<'db> {
    /// The operands of the pending operator obligation whose output is the
    /// open class `root`.
    fn pending_operator_producing(
        &mut self,
        root: InferVar,
    ) -> Option<(&'static str, Ty, Option<Ty>)> {
        self.journals
            .obligations
            .iter()
            .find_map(|Pending { obligation, .. }| match obligation {
                Obligation::Operator {
                    interface,
                    lhs,
                    rhs,
                    out,
                    ..
                } if open_root(&mut self.table, out) == Some(root) => {
                    Some((*interface, lhs.clone(), rhs.clone()))
                }
                _ => None,
            })
    }

    /// Whether a variable in `ty` is, or is bounded by, a pending operator's
    /// output.
    pub(super) fn awaits_operator(&mut self, ty: &Ty) -> bool {
        self.table.open_roots_in(ty).into_iter().any(|root| {
            self.has_structure_operator(&Ty::infer_var(root), &mut rustc_hash::FxHashSet::default())
        })
    }

    /// Whether `ty` is, or is bounded by, a pending operator's output.
    /// Searches bounds without solving them: a structure demand must not
    /// commit sibling variables merely because they share a bound with it.
    fn has_structure_operator(
        &mut self,
        ty: &Ty,
        visiting: &mut rustc_hash::FxHashSet<InferVar>,
    ) -> bool {
        let Some(root) = open_root(&mut self.table, ty) else {
            return false;
        };
        if !visiting.insert(root) {
            return false;
        }
        if self.pending_operator_producing(root).is_some() {
            return true;
        }
        let bounds = self.table.var_bounds(root);
        bounds
            .iter()
            .any(|bound| self.has_structure_operator(&bound.ty, visiting))
    }

    /// A structure demand can depend on pending arithmetic, e.g.
    /// `(values.reduce((a, b) -> { a + b }, 0) * 1.0).round()`.
    /// Resolve only that operator's dependencies from their current bounds;
    /// unrelated obligations must keep waiting for the finish fixpoint.
    /// Leave the obligation registered so finish still reports failures.
    pub(super) fn resolve_structure_operand(
        &mut self,
        ty: &Ty,
        visiting: &mut rustc_hash::FxHashSet<InferVar>,
    ) -> Ty {
        let resolved = self.table.resolve_completely(ty);
        let Some(root) = open_root(&mut self.table, &resolved) else {
            return resolved;
        };
        if !visiting.insert(root) {
            return resolved;
        }
        let bounds = self.table.var_bounds(root);
        // Generic passthrough calls may put one or more bounded variables
        // between the receiver and its producer. Demand those dependencies
        // before committing their aliases; the root guard breaks cycles
        // such as a reduce accumulator bounded by its own callback output.
        for bound in bounds.iter() {
            if self.has_structure_operator(&bound.ty, &mut rustc_hash::FxHashSet::default()) {
                self.resolve_structure_operand(&bound.ty, visiting);
            }
        }
        let bounds = self.table.var_bounds(root);
        self.try_solve_bounded_var(root, &bounds);
        let resolved = self.table.resolve_completely(&resolved);
        // Solving can alias the demanded variable to an operator output
        // without grounding either, so look the producer up by the class's
        // root as it is now.
        let Some(root) = open_root(&mut self.table, &resolved) else {
            return resolved;
        };
        if let Some((interface, lhs, rhs)) = self.pending_operator_producing(root) {
            let lhs = self.resolve_structure_operand(&lhs, visiting);
            let rhs = rhs.map(|rhs| self.resolve_structure_operand(&rhs, visiting));
            if !lhs.has_infer() && !rhs.as_ref().is_some_and(Ty::has_infer) {
                let result = self.dispatch_operator(interface, &lhs, rhs.as_ref());
                let _ = self.table.unify(&resolved, &result);
            }
        }
        self.table.resolve_completely(&resolved)
    }

    pub(super) fn register_obligation(&mut self, obligation: Obligation) {
        self.journals.obligations.push(Pending {
            obligation,
            stall: Stall::Unresolved,
        });
    }

    /// One discharge round over every pending obligation. Returns whether
    /// anything discharged (progress for the fixpoint driver).
    pub(super) fn discharge_obligations_once(&mut self) -> bool {
        let pending = std::mem::take(&mut self.journals.obligations);
        let mut progressed = false;
        for Pending { obligation, .. } in pending {
            match self.attempt(&obligation) {
                Ok(()) => progressed = true,
                Err(stall) => self
                    .journals
                    .obligations
                    .push(Pending { obligation, stall }),
            }
        }
        progressed
    }

    /// Discharges `obligation`, successfully or with a recorded failure, or
    /// says why it cannot be decided yet.
    fn attempt(&mut self, obligation: &Obligation) -> Result<(), Stall> {
        match obligation {
            Obligation::Implements {
                ty,
                interface,
                at,
                purpose,
                required_for,
            } => self.attempt_implements(ty, interface, *at, *purpose, required_for),
            Obligation::Operator {
                interface,
                lhs,
                rhs,
                out,
                at,
            } => self.attempt_operator(interface, lhs, rhs.as_ref(), out, *at),
        }
    }

    fn attempt_operator(
        &mut self,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
        out: &Ty,
        at: ExprId,
    ) -> Result<(), Stall> {
        let lhs = self.table.resolve_completely(lhs);
        let rhs = rhs.map(|rhs| self.table.resolve_completely(rhs));
        if lhs.has_infer() || rhs.as_ref().is_some_and(Ty::has_infer) {
            return Err(Stall::Unresolved);
        }
        let result = self.dispatch_operator(interface, &lhs, rhs.as_ref());
        if result.has_error() {
            self.report_operator_failure(at, interface, &lhs, rhs.as_ref());
        }
        // The demand on an open output can decide it before the operands are
        // known (`let n: int = id(1.5) + 1`), and need not equal the result:
        // it only has to admit it.
        if self.table.unify(out, &result).is_err() && !self.sub(&result, out) {
            let demanded = self.table.resolve_completely(out);
            self.result
                .type_mismatches
                .entry(at)
                .or_insert((demanded, result));
        }
        Ok(())
    }

    fn attempt_implements(
        &mut self,
        ty: &Ty,
        interface: &InferInterface,
        at: ExprId,
        purpose: GoalPurpose,
        required_for: &[RequiredFor],
    ) -> Result<(), Stall> {
        // The ground resolver bounds the same recursion with
        // `BLANKET_IMPL_BOUND_DEPTH` and fails the candidate when it runs out
        // (`bounds_hold`), so an exhausted chain reports "does not implement"
        // on both paths. Selection needs the budget as well as the cycle check
        // that resolver has: each round instantiates the impl header with
        // FRESH variables, so a self-satisfying impl (`implements<X, T extends
        // Cyc<X>> Cyc<X> for T`) never re-registers an EQUAL goal - it grows
        // one, and equality alone would never stop it.
        let chain_exhausted = required_for.len() > crate::impls::BLANKET_IMPL_BOUND_DEPTH as usize;
        let subject = self.table.shallow_resolve(ty);
        // Nothing filters the candidates of an unknown head, and guessing is
        // the one thing fulfillment never does.
        if matches!(subject.kind(), InferTy::InferVar { .. }) && !chain_exhausted {
            return Err(Stall::Unresolved);
        }
        // A report names the subject as written.
        let subject = self.table.resolve_completely(&subject);
        if subject.has_error() {
            return Ok(());
        }
        let interface = self.resolve_interface_ref(interface);
        // An alias is a spelling device and a literal implements what its
        // base primitive does, so the goal is JUDGED for the type the alias
        // denotes, widened.
        let written = self.expand_alias_ty(&subject);
        let mut ty = written.widen_literal();
        // One spelling, one verdict (B-1576): resolution can ground a
        // syntactic union after this obligation registered, and the
        // canonical form may be a single member. An OPEN union may still
        // collapse, so only a coercion (which needs every member either way)
        // acts on it before it closes.
        if let InferTy::Union(..) = ty.kind() {
            match ClosedTy::try_from(&ty) {
                // The canonical form of a recursive alias's unfolding is the
                // alias again.
                Ok(closed) => {
                    ty = self.canonicalize_unions(&closed).into_ty();
                    ty = self.expand_alias_ty(&ty);
                }
                Err(_) if purpose != GoalPurpose::Coercion => {
                    return Err(Stall::Unresolved);
                }
                Err(_) => {}
            }
        }
        match purpose {
            GoalPurpose::Coercion => match ty.kind() {
                // `never` inhabits every type.
                InferTy::Never => return Ok(()),
                // A union value is used through the interface by whichever
                // member it holds, so every member must implement it (the
                // spec's Variance rule 2.1).
                InferTy::Union(members) => {
                    for member in members {
                        self.register_obligation(Obligation::Implements {
                            ty: member.clone(),
                            interface: interface.clone(),
                            at,
                            purpose,
                            required_for: required_for.to_vec(),
                        });
                    }
                    return Ok(());
                }
                _ => {}
            },
            // An abstract argument has no single runtime type to dispatch on
            // (E0001), whatever its args become. Checked before the shared
            // verdict, whose existential arm answers by the existential's own
            // reference - right for a coercion (a `Show` value is usable as a
            // `Show`), never for a bound.
            GoalPurpose::Bound => {
                if self.is_abstract_argument(&written)
                    && !crate::impls::has_unconditional_default(self.db, &interface)
                    && crate::impls::tuple_compare_verdict(self.db, &self.facts, &ty, &interface)
                        != Some(true)
                {
                    self.report(super::PendingDiag::BoundedArgNotConcrete {
                        expr: at,
                        arg: subject,
                        bound: interface,
                        required_for: required_for.to_vec(),
                    });
                    return Ok(());
                }
            }
        }
        if let Ok(closed) = ClosedTy::try_from(&ty)
            && !carried_types(&interface).any(Ty::has_infer)
        {
            // Every purpose shares the verdict: past `never` and unions
            // (handled above for a coercion), a value inhabits an existential
            // exactly when its type implements it.
            let judged = self.canonicalize_unions(&closed).into_ty();
            let interface = interface.map_types(|ty| self.normalize_confirmation_pin(ty));
            if !self.implements_holds(&judged, &interface) {
                self.report_not_implemented(at, subject, &interface, required_for);
            }
            return Ok(());
        }
        if chain_exhausted {
            self.report_not_implemented(at, subject, &interface, required_for);
            return Ok(());
        }
        // A projection waits for its base to resolve, as an open head does.
        if carried_types(&interface).any(ty_has_open_projection)
            || matches!(
                ty.kind(),
                InferTy::InferVar { .. } | InferTy::AssociatedTypeProjection { .. }
            )
        {
            return Err(Stall::Unresolved);
        }
        match self.select(&ty, &subject, &interface) {
            Ok(Some((facts, instantiation))) => {
                let mut required_for = required_for.to_vec();
                required_for.push(RequiredFor { subject, interface });
                self.register_impl_bound_obligations(facts, &instantiation, at, &required_for);
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(Unselected::Stalled(stall)) => Err(stall),
            Err(Unselected::NoCandidate) => {
                self.report_not_implemented(at, subject, &interface, required_for);
                Ok(())
            }
        }
    }

    /// Whether a bound's argument, its alias head expanded, is no one
    /// concrete type. It is judged as written: a fresh literal (a value's)
    /// widens to its base, while a literal type written as the argument stays
    /// a literal. It is judged canonically too, since a type is its value
    /// set: `true | false` is `bool`, `int | never` is `int`, and the variant
    /// of a one-variant enum is the enum, each one concrete type.
    fn is_abstract_argument(&self, written: &Ty) -> bool {
        let argument = super::widen_fresh_literal(written);
        match ClosedTy::try_from(&argument) {
            Ok(closed) => {
                is_abstract_head(self.canonical_cache.normalize(&closed, &self.facts).kind())
            }
            Err(_) => is_abstract_head(argument.kind()),
        }
    }

    /// The one of `candidates` that `confirm` accepts, with what confirming
    /// it yields and its unifications committed. Each candidate is tried
    /// under a probe; several applying is ambiguity, which commits nothing.
    /// Committing on uniqueness is sound because coherence guarantees at most
    /// one impl per realized instance.
    fn confirm_unique<'c, C, R>(
        &mut self,
        candidates: &'c [C],
        confirm: impl Fn(&mut Self, &C) -> Option<R>,
    ) -> Result<(&'c C, R), Unselected> {
        let mut applicable = None;
        for (index, candidate) in candidates.iter().enumerate() {
            let probe = self.probe();
            let confirmed = confirm(self, candidate);
            // Nothing is left to compete with the last candidate, so its
            // confirmation stands as it is.
            if applicable.is_none()
                && index + 1 == candidates.len()
                && let Some(confirmed) = confirmed
            {
                self.table.commit(probe.table);
                return Ok((candidate, confirmed));
            }
            let applies = confirmed.is_some();
            self.rollback_probe(probe);
            if applies && applicable.replace(candidate).is_some() {
                return Err(Unselected::Stalled(Stall::Ambiguous));
            }
        }
        let candidate = applicable.ok_or(Unselected::NoCandidate)?;
        let confirmed =
            confirm(self, candidate).expect("the unique applicable candidate re-confirms");
        Ok((candidate, confirmed))
    }

    /// Candidate selection for a goal that still carries variables: exactly
    /// one candidate applying confirms it, which commits its unifications and
    /// so solves the goal's variables. A subject with references of its own
    /// ([`Self::own_references`]) is proved by one of those or their
    /// `requires` closure (rustc's caller-bound and object candidates); any
    /// other by an impl, returned with its instantiation for the caller to
    /// register its bounds. `Ok(None)` is a proof with no impl to answer for.
    ///
    /// `goal` is `subject` as it is judged: aliases expanded, literals
    /// widened.
    fn select(
        &mut self,
        goal: &Ty,
        subject: &Ty,
        interface: &InferInterface,
    ) -> Result<Option<ConfirmedImpl<'db>>, Unselected> {
        let selected = if let Some(references) = self.own_references(goal) {
            // One head, one candidate: two bounds whose `requires` closures
            // meet (a diamond, or `T extends C & A` where `A requires C`)
            // reach the same head twice, and a head is not ambiguous with
            // itself.
            let mut heads: Vec<InferInterface> = Vec::new();
            for reference in &references {
                for head in crate::impls::requires_heads(
                    self.db,
                    reference,
                    goal,
                    crate::impls::REQUIRES_CLOSURE_FUEL,
                ) {
                    if !heads.contains(&head) {
                        heads.push(head);
                    }
                }
            }
            self.confirm_unique(&heads, |this, head| {
                this.confirm_head(goal, head, interface).then_some(())
            })
            .map(|_| None)
        } else {
            // A (closed) union finds none: no impl subject is a union.
            let candidates = crate::impls::impl_candidates(self.db, goal, &interface.name);
            self.confirm_unique(&candidates, |this, facts| {
                this.confirm_impl(goal, interface, facts)
            })
            .map(|(facts, instantiation)| Some((*facts, instantiation)))
        };
        if !matches!(selected, Err(Unselected::NoCandidate)) {
            return selected;
        }
        // No candidate applies: a structural default may still prove it.
        if crate::impls::has_unconditional_default(self.db, interface) {
            return Ok(None);
        }
        if crate::impls::is_compare_interface(self.db, &interface.name)
            && matches!(subject.kind(), InferTy::Tuple(_))
        {
            if goal.has_infer() || carried_types(interface).any(Ty::has_infer) {
                return Err(Unselected::Stalled(Stall::Unresolved));
            }
            if crate::impls::derived_tuple_compare(self.db, &self.facts, subject, interface)
                == Some(true)
            {
                return Ok(None);
            }
        }
        Err(Unselected::NoCandidate)
    }

    /// The interface references a subject proves goals from without an impl:
    /// a rigid variable's bounds, or an existential's own reference. `None`
    /// for a subject that only an impl can speak for.
    fn own_references(&self, subject: &Ty) -> Option<Vec<InferInterface>> {
        match subject.kind() {
            InferTy::TypeVar(param) => Some(
                self.facts
                    .type_var_bound(param)
                    .iter()
                    .map(InferInterface::from_constraint)
                    .collect(),
            ),
            _ => InferInterface::of_ty(subject).map(|reference| vec![reference]),
        }
    }

    /// The one instantiation - every generic argument and associated-type
    /// pin - at which `subject` implements the interface `name`, read off
    /// what selecting a goal with fresh arguments commits. `None` when no
    /// candidate proves it, several do, or what one proves is not fully
    /// determined. Nothing the selection does survives the call.
    pub(super) fn implemented_instantiation(
        &mut self,
        subject: &Ty,
        name: &baml_type::DeclName,
        arity: usize,
        associated: &[baml_type::Name],
    ) -> Option<InterfaceInstantiation> {
        let subject = self.table.resolve_completely(subject);
        if subject.has_infer() || subject.has_error() {
            return None;
        }
        let subject = self.expand_alias_ty(&subject).widen_literal();
        // No impl subject is a union, and the top type is no implementor.
        if matches!(
            subject.kind(),
            InferTy::Union(..) | InferTy::Unknown | InferTy::Never
        ) {
            return None;
        }
        let probe = self.probe();
        let goal = InferInterface::new(
            name.clone(),
            (0..arity).map(|_| self.table.new_var_ty()).collect(),
            associated
                .iter()
                .map(|member| (member.clone(), self.table.new_var_ty()))
                .collect(),
        );
        let provided = self
            .select(&subject, &subject, &goal)
            .is_ok()
            .then(|| self.resolve_interface_ref(&goal));
        self.rollback_probe(probe);
        provided
            .filter(|provided| carried_types(provided).all(|ty| !ty.has_infer() && !ty.has_error()))
            .map(|provided| InterfaceInstantiation {
                args: provided.generics.into_vec(),
                pins: provided.associated_types.into_vec(),
            })
    }

    /// One of `subject`'s own heads against the goal: names equal, args unify
    /// pairwise, and every goal pin unifies with the head's (which may pin
    /// MORE). A member the head leaves unpinned is, for a rigid variable, its
    /// own projection `(subject as Head).Member` (rustc's placeholder
    /// projection); an existential that does not pin it cannot prove a pinned
    /// requirement.
    fn confirm_head(&mut self, subject: &Ty, head: &InferInterface, goal: &InferInterface) -> bool {
        if head.name != goal.name || head.generics.len() != goal.generics.len() {
            return false;
        }
        for (have, want) in head.generics.iter().zip(&goal.generics) {
            if !self.unify_normalized(have, want) {
                return false;
            }
        }
        for (name, want) in &goal.associated_types {
            let pinned = head
                .associated_types
                .iter()
                .find(|(have_name, _)| have_name == name);
            let have = match pinned {
                Some((_, have)) => have.clone(),
                None if matches!(subject.kind(), InferTy::TypeVar(..)) => {
                    Ty::intern(InferTy::AssociatedTypeProjection {
                        base: subject.clone(),
                        interface: head.clone(),
                        member: name.clone(),
                    })
                }
                None => return false,
            };
            if !self.unify_normalized(&have, want) {
                return false;
            }
        }
        true
    }

    /// Unifies two sides of a confirmation, each normalized first (the `sub`
    /// entry's discipline).
    fn unify_normalized(&mut self, left: &Ty, right: &Ty) -> bool {
        let left = self.normalize_confirmation_pin(left);
        let right = self.normalize_confirmation_pin(right);
        self.table.unify(&left, &right).is_ok()
    }

    /// Marks every open class a goal names - its subject, the interface's
    /// arguments and pins - as owned by the goal's report
    /// (`InferenceTable::taint_vars_in`).
    fn taint_goal_vars(&mut self, subject: &Ty, interface: &InferInterface) {
        self.table.taint_vars_in(subject);
        for ty in carried_types(interface) {
            self.table.taint_vars_in(ty);
        }
    }

    /// Records that `subject` does not implement `interface`: the nominal
    /// verdict, reported as such rather than as a subtyping mismatch (which
    /// the finalize filter would re-judge, and `never <: I` holds
    /// vacuously). One report per anchor, subject, and interface - a goal
    /// can register more than once for the same expression.
    fn report_not_implemented(
        &mut self,
        at: ExprId,
        subject: Ty,
        interface: &InferInterface,
        required_for: &[RequiredFor],
    ) {
        // The verdict owns the goal's open classes: a slot the goal would
        // have determined had it held is a cascade of this report, not a
        // "cannot infer" of its own.
        self.taint_goal_vars(&subject, interface);
        let interface = interface.existential();
        let already = self.journals.pending_diags.iter().any(|pending| {
            matches!(
                pending,
                super::PendingDiag::DoesNotImplement { expr, value, interface: reported, .. }
                    if *expr == at && *value == subject && *reported == interface
            )
        });
        if !already {
            self.report(super::PendingDiag::DoesNotImplement {
                expr: at,
                value: subject,
                interface,
                required_for: required_for.to_vec(),
            });
        }
    }

    /// Settles the goals still pending at quiescence, when no more solving
    /// can happen. The recorded stall REASON decides: "more than one
    /// implementation could make this work" is rustc's E0283 and is only true
    /// of a goal that actually found more than one. Everything else stalled
    /// because part of it never resolved, and the diagnostics for an
    /// undetermined type own it, as they own the deferred subs' residue.
    pub(super) fn settle_stalled_obligations(&mut self) {
        for Pending { obligation, stall } in std::mem::take(&mut self.journals.obligations) {
            match (obligation, stall) {
                // An operator stalls only on an unsolved operand, and the
                // operand's own undetermined-type report owns it: the operand
                // is an expression whose type is recorded, so it reports at
                // its origin or through the writeback backstop. The output is
                // tainted so it does not report a second time - except where
                // solving merged the output INTO an operand's class
                // (`xs.push(xs[0] + 1)`): that class is the operand, and its
                // own report must stand. Settling runs after every solve, so
                // no later merge can change the split.
                (Obligation::Operator { lhs, rhs, out, .. }, _) => {
                    let mut operand_roots = self.table.open_roots_in(&lhs);
                    if let Some(rhs) = &rhs {
                        operand_roots.extend(self.table.open_roots_in(rhs));
                    }
                    for root in self.table.open_roots_in(&out) {
                        if !operand_roots.contains(&root) {
                            self.table.taint_root(root);
                        }
                    }
                }
                (
                    Obligation::Implements {
                        ty,
                        interface,
                        at,
                        required_for,
                        ..
                    },
                    Stall::Ambiguous,
                ) => {
                    let ty = self.table.resolve_completely(&ty);
                    let interface = self.resolve_interface_ref(&interface);
                    // As for a failed goal: the ambiguity report owns the
                    // slots the selection would have decided.
                    self.taint_goal_vars(&ty, &interface);
                    self.report(super::PendingDiag::AmbiguousImplementation {
                        expr: at,
                        value: ty,
                        interface: interface.existential(),
                        required_for,
                    });
                }
                (Obligation::Implements { .. }, Stall::Unresolved) => {}
            }
        }
    }

    /// A `requires` head or impl argument can carry closed projections such as
    /// `Self.Item` or `ConcreteIterator.Item` alongside open inference
    /// variables (e.g. `(ConcreteIterator.Item, ?U)`). Reduce every closed
    /// projection subtree node-locally before structural unification while
    /// leaving open inference variables intact.
    fn normalize_confirmation_pin(&mut self, pin: &Ty) -> Ty {
        let pin = self.table.resolve_completely(pin);
        crate::impls::reduce_closed_projections(&self.facts, &pin, super::PROJECTION_FINALIZE_FUEL)
    }

    /// The impl's declared bounds at `instantiation` become NESTED
    /// obligations (rustc's confirmation side conditions), which the
    /// fulfillment loop discharges next round. Shared by selection and the
    /// method probe; `required_for` ends with the goal the impl was
    /// confirmed for.
    fn register_impl_bound_obligations(
        &mut self,
        facts: &crate::impls::ImplFacts<'_>,
        instantiation: &rustc_hash::FxHashMap<baml_type::ParamTy, Ty>,
        at: ExprId,
        required_for: &[RequiredFor],
    ) {
        debug_assert!(
            !required_for.is_empty(),
            "a header bound is required for the goal its impl was confirmed for"
        );
        for (param, bounds) in &facts.generic_params {
            let Some(arg) = instantiation.get(param) else {
                continue;
            };
            for bound in bounds {
                self.register_obligation(Obligation::Implements {
                    ty: arg.clone(),
                    interface: bound.as_reference().substitute_bindings(instantiation),
                    at,
                    purpose: GoalPurpose::Bound,
                    required_for: required_for.to_vec(),
                });
            }
        }
    }

    /// CONFIRMATION (rustc's shape): instantiate the impl header with FRESH
    /// inference variables for its params and unify the goal against it - the
    /// for-target, each interface arg, then every requested pin against the
    /// impl's binding-else-default. Returns the param instantiation on
    /// success; any failed unification (or a pin the impl can neither bind
    /// nor default) rejects the candidate, and the caller's probe discards
    /// the partial bindings.
    fn confirm_impl(
        &mut self,
        goal: &Ty,
        interface: &InferInterface,
        facts: &crate::impls::ImplFacts<'_>,
    ) -> Option<rustc_hash::FxHashMap<baml_type::ParamTy, Ty>> {
        if facts.interface.generics.len() != interface.generics.len() {
            return None;
        }
        let instantiation = self.confirm_impl_subject(goal, facts)?;
        for (pattern, requested) in facts
            .interface
            .generics
            .iter()
            .zip(interface.generics.iter())
        {
            let pattern = pattern.substitute_bindings(&instantiation);
            let pattern = self.normalize_confirmation_pin(&pattern);
            let requested = self.normalize_confirmation_pin(requested);
            let requested = crate::impls::unfold_aliases_against(&pattern, &requested, &self.facts);
            self.table.unify(&requested, &pattern).ok()?;
        }
        for (name, requested) in &interface.associated_types {
            let supplied = facts
                .associated_types
                .iter()
                .find(|(declared, _)| declared == name)
                .map(|(_, ty)| ty.as_ty().substitute_bindings(&instantiation))
                .or_else(|| {
                    let implemented = facts
                        .interface
                        .as_reference()
                        .substitute_bindings(&instantiation);
                    crate::impls::realized_assoc_default(self.db, &implemented, goal, name)
                })?;
            if !self.unify_normalized(requested, &supplied) {
                return None;
            }
        }
        Some(instantiation)
    }

    /// The SUBJECT half of confirmation, shared with the method probe:
    /// the impl's params instantiate as FRESH inference variables and
    /// the goal unifies against the for-target - which merely LINKS the
    /// goal's variables to the impl's, committing nothing the caller's
    /// snapshot cannot discard. Bare-blanket guard as in the ground
    /// matcher: `implement<T> I for T` applies only to concrete
    /// receivers.
    fn confirm_impl_subject(
        &mut self,
        goal: &Ty,
        facts: &crate::impls::ImplFacts<'_>,
    ) -> Option<rustc_hash::FxHashMap<baml_type::ParamTy, Ty>> {
        if let InferTy::TypeVar(param) = facts.for_ty_pattern.kind()
            && facts.generic_params.iter().any(|(p, _)| p == param)
            && !goal.kind().is_concrete()
        {
            return None;
        }
        let instantiation: rustc_hash::FxHashMap<baml_type::ParamTy, Ty> = facts
            .generic_params
            .iter()
            .map(|(param, _)| (param.clone(), self.fresh_generic_arg(param)))
            .collect();
        let for_ty = facts
            .for_ty_pattern
            .as_ty()
            .substitute_bindings(&instantiation);
        // Unification is structural: an alias nested where the header has
        // structure meets it unfolded.
        let goal = crate::impls::unfold_aliases_against(&for_ty, goal, &self.facts);
        self.table.unify(&goal, &for_ty).ok()?;
        Some(instantiation)
    }

    /// rust-analyzer's METHOD PROBE for a receiver still carrying inference
    /// variables (`ArrayIterator<?T>.filter`), on which the ground registry
    /// fails safe: the one visible impl whose subject unifies with the
    /// receiver and whose interface declares the member is confirmed, LINKING
    /// the receiver's variables to the impl's fresh ones without forcing
    /// them. Zero or several providers resolve nothing. Licensed by a
    /// concrete head, like variable-bearing selection.
    pub(super) fn probe_impl_member(
        &mut self,
        receiver: &Ty,
        name: &baml_type::Name,
        at: ExprId,
    ) -> Option<crate::method_resolution::InterfaceMember<'db>> {
        if !receiver.kind().is_concrete() {
            return None;
        }
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        let mut candidates: Vec<&'db crate::impls::ImplFacts<'db>> =
            crate::impls::all_impl_facts(self.db, self.viewer())
                .into_iter()
                .filter(|facts| {
                    crate::impls::provides_concrete_members(lang, &facts.interface.name)
                        && !crate::impls::is_concrete_type_member(lang, &facts.interface.name, name)
                })
                .collect();
        candidates.retain(|facts| {
            let probe = self.probe();
            let applies = self.probe_candidate(receiver, name, facts).is_some();
            self.rollback_probe(probe);
            applies
        });
        // An interface shadows the members of those it requires.
        let shadowed = |interface: &InferInterface| {
            candidates.iter().any(|facts| {
                facts.interface.name != interface.name
                    && crate::impls::interface_requires(
                        self.db,
                        facts.interface.as_reference(),
                        interface,
                        receiver,
                        crate::impls::REQUIRES_CLOSURE_FUEL,
                    )
            })
        };
        let visible: Vec<_> = candidates
            .iter()
            .filter(|facts| !shadowed(facts.interface.as_reference()))
            .copied()
            .collect();
        // A default colliding with the confirmed impl undoes it.
        let probe = self.probe();
        let explicit = self.confirm_unique(&visible, |this, facts| {
            this.probe_candidate(receiver, name, facts)
        });
        // Check directly visible `default implements` interfaces alongside
        // explicit impls so cross-interface collisions (e.g. explicit
        // `audit.MyCheck` + default `validate.Check`) are never silently
        // shadowed on partially-inferred receivers like `Box<?0>`.
        // `Compare` has one for tuples alone.
        let mut defaults: Vec<_> =
            crate::impls::visible_default_interface_candidates(self.db, self.viewer())
                .into_iter()
                .filter(|interface| {
                    matches!(receiver.kind(), InferTy::Tuple(_))
                        || !crate::impls::is_compare_interface(self.db, &interface.name)
                })
                .filter(|interface| {
                    !explicit.as_ref().is_ok_and(|(facts, _)| {
                        facts.interface.name == interface.name
                            || crate::impls::interface_requires(
                                self.db,
                                &facts.interface,
                                interface,
                                receiver,
                                crate::impls::REQUIRES_CLOSURE_FUEL,
                            )
                    })
                })
                .filter_map(|interface| {
                    crate::method_resolution::member_on_interface(
                        self.db,
                        &self.facts,
                        &interface,
                        receiver,
                        name,
                        false,
                    )
                    .map(|member| (interface, member))
                })
                .collect();
        let member = match (explicit, defaults.pop()) {
            (Ok((facts, (member, instantiation))), None) => {
                let required_for = [RequiredFor {
                    subject: receiver.clone(),
                    interface: facts
                        .interface
                        .as_reference()
                        .substitute_bindings(&instantiation),
                }];
                self.register_impl_bound_obligations(facts, &instantiation, at, &required_for);
                Some(member)
            }
            (Err(Unselected::NoCandidate), Some((interface, member))) if defaults.is_empty() => {
                // Discovering a conditional default's signature does not prove
                // conformance. Fulfillment checks it once the receiver resolves.
                if crate::impls::is_compare_interface(self.db, &interface.name) {
                    self.register_obligation(Obligation::implements(
                        receiver.clone(),
                        interface,
                        at,
                        GoalPurpose::Bound,
                    ));
                }
                Some(member)
            }
            _ => None,
        };
        if member.is_some() {
            self.table.commit(probe.table);
        } else {
            self.rollback_probe(probe);
        }
        member
    }

    /// One probe candidate: subject confirmation, then the member
    /// resolved on the interface this impl provides, realized through
    /// the confirmation's bindings (args and pins in terms of the
    /// now-linked variables - `filter`'s signature comes back MENTIONING
    /// the receiver's `?T`, and later argument checks bound it like any
    /// other evidence).
    fn probe_candidate(
        &mut self,
        receiver: &Ty,
        name: &baml_type::Name,
        facts: &crate::impls::ImplFacts<'_>,
    ) -> Option<(
        crate::method_resolution::InterfaceMember<'db>,
        rustc_hash::FxHashMap<baml_type::ParamTy, Ty>,
    )> {
        let instantiation = self.confirm_impl_subject(receiver, facts)?;
        // The target's pins carry the impl's OWN associated bindings
        // (`type Item = T`) alongside any header pins: the member's
        // `Self.Item` slots must realize through the confirmation's
        // variables, not stay symbolic projections over a receiver the
        // oracle refuses (it is var-carrying by construction here).
        let mut pins: Vec<(baml_type::Name, Ty)> = facts
            .interface
            .associated_types
            .iter()
            .map(|(pin, ty)| (pin, ty))
            .chain(facts.associated_types.iter().map(|(pin, ty)| (pin, &**ty)))
            .map(|(pin, ty)| (pin.clone(), ty.substitute_bindings(&instantiation)))
            .collect();
        pins.dedup_by(|(a, _), (b, _)| a == b);
        let implemented = InferInterface::new(
            facts.interface.name.clone(),
            facts
                .interface
                .generics
                .iter()
                .map(|arg| arg.substitute_bindings(&instantiation))
                .collect(),
            pins.into_boxed_slice(),
        );
        let member = crate::method_resolution::member_on_interface(
            self.db,
            &self.facts,
            &implemented,
            receiver,
            name,
            false,
        )?;
        Some((member, instantiation))
    }

    /// Whether ground `ty` implements `interface`: its own references for a
    /// rigid variable or an existential (directly or through the `requires`
    /// closure), the impl registry for concrete types. The spec's
    /// concreteness rule holds by construction: a union reaches the registry
    /// and no impl subject is a union, so it fails - never "passes as a
    /// subtype".
    fn implements_holds(&mut self, ty: &Ty, interface: &InferInterface) -> bool {
        if crate::impls::has_unconditional_default(self.db, interface) {
            return true;
        }
        if let Some(eligible) =
            crate::impls::tuple_compare_verdict(self.db, &self.facts, ty, interface)
        {
            return eligible;
        }
        if let Some(references) = self.own_references(ty) {
            let eq = crate::impls::AliasOnlyFacts::new(self.db);
            return references.iter().any(|have| {
                crate::impls::head_satisfies(self.db, have, interface, &eq)
                    || crate::impls::interface_requires(
                        self.db,
                        have,
                        interface,
                        ty,
                        crate::impls::REQUIRES_CLOSURE_FUEL,
                    )
            });
        }
        // A reducible projection reduces inside the canonical algebra; a
        // still-symbolic one proves against its declared bound through the
        // algebra's projection-subtype rule (`associated_type_bound`).
        if matches!(ty.kind(), InferTy::AssociatedTypeProjection { .. }) {
            return self.sub(ty, &interface.existential());
        }
        crate::impls::implements_interface(self.db, ty, interface)
    }

    fn resolve_interface_ref(&mut self, interface: &InferInterface) -> InferInterface {
        interface.map_types(|ty| self.table.resolve_completely(ty))
    }
}

/// The root of the open class `ty` is, or `None` when it has a known head.
fn open_root(table: &mut InferenceTable, ty: &Ty) -> Option<InferVar> {
    match table.shallow_resolve(ty).kind() {
        InferTy::InferVar { var, .. } => table.unsolved_root_var(*var),
        _ => None,
    }
}

/// The types an interface reference carries: its arguments, then its pins.
fn carried_types(interface: &InferInterface) -> impl Iterator<Item = &Ty> {
    interface
        .generics
        .iter()
        .chain(interface.associated_types.iter().map(|(_, ty)| ty))
}

/// Whether `ty` contains an `AssociatedTypeProjection` whose own subtree still
/// carries an unsolved `InferVar`. Candidate selection defers such goals so
/// the projection's base solves before confirming cross-parameter bounds.
fn ty_has_open_projection(ty: &Ty) -> bool {
    if !ty.has_projection() || !ty.has_infer() {
        return false;
    }
    if matches!(ty.kind(), InferTy::AssociatedTypeProjection { .. }) {
        return true;
    }
    let mut found = false;
    baml_type::interned::for_each_child(ty.kind(), |child| {
        if !found && ty_has_open_projection(child) {
            found = true;
        }
    });
    found
}
