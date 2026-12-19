use baml_compiler2_ast::ExprId;
use baml_type::interned::{InferInterface, InferTy, InterfaceVocabulary, Ty, TyVocabulary};

use super::InferenceContext;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GoalPurpose {
    Coercion,
    Bound,
}

pub(super) enum Obligation {
    Implements {
        ty: Ty,
        interface: InferInterface,
        at: ExprId,
        purpose: GoalPurpose,
        required_for: Vec<RequiredFor>,
    },
    Operator {
        interface: &'static str,
        lhs: Ty,
        rhs: Option<Ty>,
        out: Ty,
        at: ExprId,
    },
}

impl Obligation {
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

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RequiredFor {
    pub(super) subject: Ty,
    pub(super) interface: InferInterface,
}

fn instantiate_interface(
    interface: &baml_type::interned::ClosedInterface,
    instantiation: &rustc_hash::FxHashMap<baml_type::ParamTy, Ty>,
) -> InferInterface {
    (**interface).substitute_bindings(instantiation)
}

fn is_abstract_head(head: &InferTy) -> bool {
    match head {
        InferTy::Union(..)
        | InferTy::Interface(..)
        | InferTy::Unknown
        | InferTy::Never
        | InferTy::Literal(..)
        | InferTy::EnumVariant(..) => true,
        InferTy::Int
        | InferTy::Bigint
        | InferTy::Float
        | InferTy::String
        | InferTy::Bool
        | InferTy::Null
        | InferTy::Uint8Array
        | InferTy::Class(..)
        | InferTy::Enum(..)
        | InferTy::List(..)
        | InferTy::Tuple(..)
        | InferTy::Map { .. }
        | InferTy::Function { .. }
        | InferTy::Future(..)
        | InferTy::Type
        | InferTy::Resource
        | InferTy::PromptAst => false,
        InferTy::TypeVar(..) | InferTy::AssociatedTypeProjection { .. } => false,
        InferTy::InferVar { .. }
        | InferTy::TypeAlias(..)
        | InferTy::GenericTypeAlias(..)
        | InferTy::Error => false,
    }
}

enum Attempt {
    Stalled(Stall),
    Done,
}

#[derive(Clone, Copy)]
enum Stall {
    Unresolved,
    Ambiguous,
}

pub(super) struct Pending {
    obligation: Obligation,
    stall: Option<Stall>,
}

#[derive(Clone, PartialEq)]
pub(super) struct InterfaceInstantiation {
    pub args: Vec<Ty>,
    pub pins: Vec<(baml_type::Name, Ty)>,
}

type ConfirmedImpl<'db> = (
    &'db crate::impls::ImplFacts<'db>,
    rustc_hash::FxHashMap<baml_type::ParamTy, Ty>,
);

enum Selection {
    Confirmed,
    Ambiguous,
    Unresolved,
    NoCandidate,
}

impl<'db> InferenceContext<'db> {
    fn has_structure_operator(
        &mut self,
        ty: &Ty,
        visiting: &mut rustc_hash::FxHashSet<baml_type::interned::InferVar>,
    ) -> bool {
        let ty = self.table.resolve_completely(ty);
        let InferTy::InferVar { var, .. } = ty.kind() else {
            return false;
        };
        let root = self
            .table
            .unsolved_root_var(*var)
            .expect("resolve_completely leaves only unsolved variables");
        if !visiting.insert(root) {
            return false;
        }
        if self
            .journals
            .obligations
            .iter()
            .any(|Pending { obligation, .. }| {
                let Obligation::Operator { out, .. } = obligation else {
                    return false;
                };
                let out = self.table.resolve_completely(out);
                matches!(out.kind(), InferTy::InferVar { var, .. }
                if self.table.unsolved_root_var(*var) == Some(root))
            })
        {
            return true;
        }
        let bounds = self.table.var_bounds(root);
        bounds
            .lowers
            .iter()
            .chain(&bounds.uppers)
            .any(|bound| self.has_structure_operator(&bound.ty, visiting))
    }

    pub(super) fn resolve_structure_operand(
        &mut self,
        ty: &Ty,
        visiting: &mut rustc_hash::FxHashSet<baml_type::interned::InferVar>,
    ) -> Ty {
        let resolved = self.table.resolve_completely(ty);
        let InferTy::InferVar { var, .. } = resolved.kind() else {
            return resolved;
        };
        let var = self
            .table
            .unsolved_root_var(*var)
            .expect("resolve_completely leaves only unsolved variables");
        if !visiting.insert(var) {
            return resolved;
        }
        let bounds = self.table.var_bounds(var);
        for bound in bounds.lowers.iter().chain(&bounds.uppers) {
            if self.has_structure_operator(&bound.ty, &mut rustc_hash::FxHashSet::default()) {
                self.resolve_structure_operand(&bound.ty, visiting);
            }
        }
        let bounds = self.table.var_bounds(var);
        self.try_solve_bounded_var(var, &bounds);
        let resolved = self.table.resolve_completely(&resolved);
        let InferTy::InferVar { var, .. } = resolved.kind() else {
            return resolved;
        };
        let root = self
            .table
            .unsolved_root_var(*var)
            .expect("resolve_completely leaves only unsolved variables");
        let operator =
            self.journals
                .obligations
                .iter()
                .find_map(|Pending { obligation, .. }| {
                    let Obligation::Operator {
                        interface,
                        lhs,
                        rhs,
                        out,
                        ..
                    } = obligation
                    else {
                        return None;
                    };
                    let out = self.table.resolve_completely(out);
                    let InferTy::InferVar { var, .. } = out.kind() else {
                        return None;
                    };
                    (self.table.unsolved_root_var(*var) == Some(root))
                        .then(|| (*interface, lhs.clone(), rhs.clone()))
                });
        if let Some((interface, lhs, rhs)) = operator {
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
            stall: None,
        });
    }

    pub(super) fn discharge_obligations_once(&mut self) -> bool {
        let pending = std::mem::take(&mut self.journals.obligations);
        let mut progressed = false;
        for Pending { obligation, .. } in pending {
            match self.attempt(&obligation) {
                Attempt::Done => progressed = true,
                Attempt::Stalled(stall) => self.journals.obligations.push(Pending {
                    obligation,
                    stall: Some(stall),
                }),
            }
        }
        progressed
    }

    fn attempt(&mut self, obligation: &Obligation) -> Attempt {
        match obligation {
            Obligation::Implements {
                ty,
                interface,
                at,
                purpose,
                required_for,
            } => {
                let at = *at;
                let purpose = *purpose;
                let ty = self.table.resolve_completely(ty);
                let interface = self.resolve_interface_ref(interface);
                if ty.has_error() {
                    return Attempt::Done;
                }
                let subject = ty;
                let written = self.expand_alias_ty(&subject);
                let mut bound_subject = super::widen_fresh_literal(&written);
                let mut ty = widen_literal(&written);
                if let InferTy::Union(..) = ty.kind() {
                    match baml_type::interned::ClosedTy::try_from(&ty) {
                        Ok(closed) => {
                            ty = self.canonicalize_unions(&closed).into_ty();
                            ty = self.expand_alias_ty(&ty);
                        }
                        Err(_) if purpose != GoalPurpose::Coercion => {
                            return Attempt::Stalled(Stall::Unresolved);
                        }
                        Err(_) => {}
                    }
                }
                if let InferTy::Union(..) = bound_subject.kind()
                    && let Ok(closed) = baml_type::interned::ClosedTy::try_from(&bound_subject)
                {
                    bound_subject = self.canonicalize_unions(&closed).into_ty();
                    bound_subject = self.expand_alias_ty(&bound_subject);
                }
                if purpose == GoalPurpose::Coercion {
                    match ty.kind() {
                        InferTy::Never => return Attempt::Done,
                        InferTy::Union(members) => {
                            for member in members {
                                self.register_obligation(Obligation::Implements {
                                    ty: member.clone(),
                                    interface: interface.clone(),
                                    at,
                                    purpose,
                                    required_for: required_for.clone(),
                                });
                            }
                            return Attempt::Done;
                        }
                        _ => {}
                    }
                }
                if purpose == GoalPurpose::Bound
                    && is_abstract_head(bound_subject.kind())
                    && !crate::impls::is_structural_interface(self.db, &interface)
                    && crate::impls::conditional_structural_verdict(
                        self.db,
                        &self.facts,
                        &ty,
                        &interface,
                    ) != Some(true)
                {
                    self.report(super::PendingDiag::BoundedArgNotConcrete {
                        expr: at,
                        arg: subject,
                        bound: interface,
                        required_for: required_for.clone(),
                    });
                    return Attempt::Done;
                }
                if let Ok(closed) = baml_type::interned::ClosedTy::try_from(&ty)
                    && !interface_has_infer(&interface)
                {
                    let judged = self.canonicalize_unions(&closed).into_ty();
                    let normalized_interface = self.normalize_interface_projections(&interface);
                    if !self.implements_holds(&judged, &normalized_interface) {
                        self.report_not_implemented(
                            at,
                            subject,
                            &normalized_interface,
                            required_for,
                        );
                    }
                    return Attempt::Done;
                }
                if required_for.len() > crate::impls::BLANKET_IMPL_BOUND_DEPTH as usize {
                    self.report_not_implemented(at, subject, &interface, required_for);
                    return Attempt::Done;
                }
                if interface_has_open_projection(&interface) {
                    return Attempt::Stalled(Stall::Unresolved);
                }
                let selection = match ty.kind() {
                    InferTy::InferVar { .. } | InferTy::AssociatedTypeProjection { .. } => {
                        return Attempt::Stalled(Stall::Unresolved);
                    }
                    InferTy::Interface(..) => self.select_object(&ty, &interface),
                    InferTy::TypeVar(..) => self.select_param_env(&ty, &interface),
                    _ => self.select_impl(&ty, &subject, &interface, at, required_for),
                };
                match selection {
                    Selection::Confirmed => Attempt::Done,
                    Selection::Ambiguous => Attempt::Stalled(Stall::Ambiguous),
                    Selection::Unresolved => Attempt::Stalled(Stall::Unresolved),
                    Selection::NoCandidate => {
                        self.report_not_implemented(at, subject, &interface, required_for);
                        Attempt::Done
                    }
                }
            }
            Obligation::Operator {
                interface,
                lhs,
                rhs,
                out,
                at,
            } => {
                let at = *at;
                let lhs = self.table.resolve_completely(lhs);
                let rhs = rhs.as_ref().map(|rhs| self.table.resolve_completely(rhs));
                if lhs.has_infer() || rhs.as_ref().is_some_and(Ty::has_infer) {
                    return Attempt::Stalled(Stall::Unresolved);
                }
                let result = self.dispatch_operator(interface, &lhs, rhs.as_ref());
                if result.has_error() {
                    self.report_operator_failure(at, interface, &lhs, rhs.as_ref());
                }
                let _ = self.table.unify(out, &result);
                Attempt::Done
            }
        }
    }

    fn select_impl(
        &mut self,
        goal: &Ty,
        subject: &Ty,
        interface: &InferInterface,
        at: ExprId,
        required_for: &[RequiredFor],
    ) -> Selection {
        let (facts, instantiation) = match self.confirm_unique_impl(goal, subject, interface) {
            Ok(Some(confirmed)) => confirmed,
            Ok(None) => return Selection::Confirmed,
            Err(selection) => return selection,
        };
        let mut nested = required_for.to_vec();
        nested.push(RequiredFor {
            subject: subject.clone(),
            interface: interface.clone(),
        });
        self.register_impl_bound_obligations(facts, &instantiation, at, &nested);
        Selection::Confirmed
    }

    fn confirm_unique_impl(
        &mut self,
        goal: &Ty,
        subject: &Ty,
        interface: &InferInterface,
    ) -> Result<Option<ConfirmedImpl<'db>>, Selection> {
        let candidates = crate::impls::impl_candidates(self.db, goal, &interface.name);
        let mut applicable: Option<&'db crate::impls::ImplFacts<'db>> = None;
        for facts in candidates {
            let probe = self.probe();
            let applies = self.confirm_impl(goal, interface, facts).is_some();
            self.rollback_probe(probe);
            if applies {
                if applicable.is_some() {
                    return Err(Selection::Ambiguous);
                }
                applicable = Some(facts);
            }
        }
        let Some(facts) = applicable else {
            if crate::impls::is_structural_interface(self.db, interface) {
                return Ok(None);
            }
            if crate::impls::structural_interface(self.db, &interface.name)
                == Some(baml_type::StructuralInterface::Compare)
                && matches!(subject.kind(), InferTy::Tuple(_))
            {
                if goal.has_infer() || interface_has_infer(interface) {
                    return Err(Selection::Unresolved);
                }
                if crate::impls::derived_tuple_compare(self.db, &self.facts, subject, interface)
                    == Some(true)
                {
                    return Ok(None);
                }
            }
            return Err(Selection::NoCandidate);
        };
        let instantiation = self
            .confirm_impl(goal, interface, facts)
            .expect("the unique applicable candidate re-confirms");
        Ok(Some((facts, instantiation)))
    }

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
        let subject = widen_literal(&self.expand_alias_ty(&subject));
        let probe = self.probe();
        let goal = InferInterface::new(
            name.clone(),
            (0..arity).map(|_| self.table.new_var_ty()).collect(),
            associated
                .iter()
                .map(|member| (member.clone(), self.table.new_var_ty()))
                .collect(),
        );
        let confirmed = match subject.kind() {
            InferTy::Interface(..) => {
                matches!(self.select_object(&subject, &goal), Selection::Confirmed)
            }
            InferTy::TypeVar(..) => {
                matches!(self.select_param_env(&subject, &goal), Selection::Confirmed)
            }
            InferTy::Union(..) | InferTy::Unknown | InferTy::Never => false,
            _ => matches!(
                self.confirm_unique_impl(&subject, &subject, &goal),
                Ok(Some(_))
            ),
        };
        let instantiation = confirmed
            .then(|| {
                let args: Vec<Ty> = goal
                    .generics
                    .iter()
                    .map(|arg| self.table.resolve_completely(arg))
                    .collect();
                let pins: Vec<(baml_type::Name, Ty)> = goal
                    .associated_types
                    .iter()
                    .map(|(member, pin)| (member.clone(), self.table.resolve_completely(pin)))
                    .collect();
                InterfaceInstantiation { args, pins }
            })
            .filter(|InterfaceInstantiation { args, pins }| {
                args.iter()
                    .chain(pins.iter().map(|(_, pin)| pin))
                    .all(|ty| !ty.has_infer() && !ty.has_error())
            });
        self.rollback_probe(probe);
        instantiation
    }

    fn select_object(&mut self, subject: &Ty, goal: &InferInterface) -> Selection {
        let InferTy::Interface(name, args, pins) = subject.kind() else {
            unreachable!("object selection is for an existential subject")
        };
        let subject_target = InferInterface::new(name.clone(), args.clone(), pins.clone());
        let heads = crate::impls::requires_heads(self.db, &subject_target, subject, 8);
        let goal_target = goal.clone();
        let mut applicable = None;
        for head in &heads {
            let probe = self.probe();
            let applies = self.confirm_object(head, &goal_target);
            self.rollback_probe(probe);
            if applies {
                if applicable.is_some() {
                    return Selection::Ambiguous;
                }
                applicable = Some(head);
            }
        }
        let Some(head) = applicable else {
            return Selection::NoCandidate;
        };
        let confirmed = self.confirm_object(head, &goal_target);
        debug_assert!(confirmed, "the unique applicable head re-confirms");
        Selection::Confirmed
    }

    fn select_param_env(&mut self, subject: &Ty, goal: &InferInterface) -> Selection {
        let InferTy::TypeVar(param) = subject.kind() else {
            unreachable!("caller-bound selection is for a rigid var subject")
        };
        let carried = baml_type::normalize::TypeContext::type_var_bound(&self.facts, param);
        let mut heads: Vec<InferInterface> = Vec::new();
        for bound in &carried {
            for head in crate::impls::requires_heads(
                self.db,
                &InferInterface::from_constraint(bound),
                subject,
                8,
            ) {
                if !heads.contains(&head) {
                    heads.push(head);
                }
            }
        }
        let mut applicable = None;
        for head in &heads {
            let probe = self.probe();
            let applies = self.confirm_param_head(subject, head, goal);
            self.rollback_probe(probe);
            if applies {
                if applicable.is_some() {
                    return Selection::Ambiguous;
                }
                applicable = Some(head);
            }
        }
        let Some(head) = applicable else {
            return Selection::NoCandidate;
        };
        let confirmed = self.confirm_param_head(subject, head, goal);
        debug_assert!(confirmed, "the unique applicable bound re-confirms");
        Selection::Confirmed
    }

    fn confirm_param_head(
        &mut self,
        subject: &Ty,
        head: &InferInterface,
        goal: &InferInterface,
    ) -> bool {
        if head.name != goal.name || head.generics.len() != goal.generics.len() {
            return false;
        }
        for (have, want) in head.generics.iter().zip(&goal.generics) {
            let have = self.normalize_confirmation_pin(have);
            let want = self.normalize_confirmation_pin(want);
            if self.table.unify(&have, &want).is_err() {
                return false;
            }
        }
        for (name, want_pin) in &goal.associated_types {
            let have_pin = head
                .associated_types
                .iter()
                .find(|(have_name, _)| have_name == name)
                .map_or_else(
                    || {
                        Ty::intern(InferTy::AssociatedTypeProjection {
                            base: subject.clone(),
                            interface: head.clone(),
                            member: name.clone(),
                        })
                    },
                    |(_, have_pin)| have_pin.clone(),
                );
            let have_pin = self.normalize_confirmation_pin(&have_pin);
            let want_pin = self.normalize_confirmation_pin(want_pin);
            if self.table.unify(&have_pin, &want_pin).is_err() {
                return false;
            }
        }
        true
    }

    fn taint_goal_vars(&mut self, subject: &Ty, interface: &InferInterface) {
        self.table.taint_vars_in(subject);
        for ty in interface
            .generics
            .iter()
            .chain(interface.associated_types.iter().map(|(_, ty)| ty))
        {
            self.table.taint_vars_in(ty);
        }
    }

    fn report_not_implemented(
        &mut self,
        at: ExprId,
        subject: Ty,
        interface: &InferInterface,
        required_for: &[RequiredFor],
    ) {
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

    pub(super) fn settle_stalled_obligations(&mut self) {
        for Pending { obligation, stall } in std::mem::take(&mut self.journals.obligations) {
            if let Obligation::Operator { lhs, rhs, out, .. } = &obligation {
                let mut operand_roots = self.table.open_roots_in(lhs);
                if let Some(rhs) = rhs {
                    operand_roots.extend(self.table.open_roots_in(rhs));
                }
                for root in self.table.open_roots_in(out) {
                    if !operand_roots.contains(&root) {
                        self.table.taint_root(root);
                    }
                }
                continue;
            }
            let (
                Obligation::Implements {
                    ty,
                    interface,
                    at,
                    required_for,
                    ..
                },
                Some(Stall::Ambiguous),
            ) = (obligation, stall)
            else {
                continue;
            };
            let ty = self.table.resolve_completely(&ty);
            let interface = self.resolve_interface_ref(&interface);
            self.taint_goal_vars(&ty, &interface);
            let interface = interface.existential();
            self.report(super::PendingDiag::AmbiguousImplementation {
                expr: at,
                value: ty,
                interface,
                required_for,
            });
        }
    }

    fn confirm_object(&mut self, head: &InferInterface, goal: &InferInterface) -> bool {
        if head.name != goal.name || head.generics.len() != goal.generics.len() {
            return false;
        }
        for (have, want) in head.generics.iter().zip(&goal.generics) {
            let have = self.normalize_confirmation_pin(have);
            let want = self.normalize_confirmation_pin(want);
            if self.table.unify(&have, &want).is_err() {
                return false;
            }
        }
        for (name, want_pin) in &goal.associated_types {
            let Some((_, have_pin)) = head
                .associated_types
                .iter()
                .find(|(have_name, _)| have_name == name)
            else {
                return false;
            };
            let have_pin = self.normalize_confirmation_pin(have_pin);
            let want_pin = self.normalize_confirmation_pin(want_pin);
            if self.table.unify(&have_pin, &want_pin).is_err() {
                return false;
            }
        }
        true
    }

    fn normalize_interface_projections(&mut self, interface: &InferInterface) -> InferInterface {
        let generics = interface
            .generics
            .iter()
            .map(|arg| self.normalize_confirmation_pin(arg))
            .collect();
        let associated_types = interface
            .associated_types
            .iter()
            .map(|(name, pin)| (name.clone(), self.normalize_confirmation_pin(pin)))
            .collect();
        InferInterface::new(interface.name.clone(), generics, associated_types)
    }

    fn normalize_confirmation_pin(&mut self, pin: &Ty) -> Ty {
        let pin = self.table.resolve_completely(pin);
        crate::impls::reduce_closed_projections(&self.facts, &pin, super::PROJECTION_FINALIZE_FUEL)
    }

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
                    interface: instantiate_interface(bound, instantiation),
                    at,
                    purpose: GoalPurpose::Bound,
                    required_for: required_for.to_vec(),
                });
            }
        }
    }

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
                    let implemented = (*facts.interface).substitute_bindings(&instantiation);
                    crate::impls::realized_assoc_default(self.db, &implemented, goal, name)
                })?;
            let requested = self.normalize_confirmation_pin(requested);
            let supplied = self.normalize_confirmation_pin(&supplied);
            self.table.unify(&requested, &supplied).ok()?;
        }
        Some(instantiation)
    }

    fn confirm_impl_subject(
        &mut self,
        goal: &Ty,
        facts: &crate::impls::ImplFacts<'_>,
    ) -> Option<rustc_hash::FxHashMap<baml_type::ParamTy, Ty>> {
        if let InferTy::TypeVar(param) = facts.for_ty_pattern.kind()
            && facts.generic_params.iter().any(|(p, _)| p == param)
            && !crate::impls::is_concrete_receiver(goal)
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
        let goal = crate::impls::unfold_aliases_against(&for_ty, goal, &self.facts);
        self.table.unify(&goal, &for_ty).ok()?;
        Some(instantiation)
    }

    pub(super) fn probe_impl_member(
        &mut self,
        receiver: &Ty,
        name: &baml_type::Name,
        at: ExprId,
    ) -> Option<crate::method_resolution::InterfaceMember<'db>> {
        if !crate::impls::is_concrete_receiver(receiver) {
            return None;
        }
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        let mut applicable: Option<&crate::impls::ImplFacts<'_>> = None;
        for facts in crate::impls::all_impl_facts(self.db, self.viewer()) {
            if !crate::impls::provides_concrete_members(lang, &facts.interface.name)
                || crate::impls::is_concrete_type_member(lang, &facts.interface.name, name)
            {
                continue;
            }
            let probe = self.probe();
            let applies = self.probe_candidate(receiver, name, facts).is_some();
            self.rollback_probe(probe);
            if applies {
                if applicable.is_some() {
                    return None;
                }
                applicable = Some(facts);
            }
        }
        let Some(facts) = applicable else {
            let roots = if receiver.has_infer() {
                crate::impls::structural_interface_roots(self.db)
                    .into_iter()
                    .chain(
                        matches!(receiver.kind(), InferTy::Tuple(_))
                            .then(|| crate::impls::compare_interface_root(self.db))
                            .flatten(),
                    )
                    .collect()
            } else {
                crate::impls::applicable_structural_interface_roots(self.db, &self.facts, receiver)
            };
            let mut candidates = roots.into_iter().filter_map(|interface| {
                crate::method_resolution::member_on_interface(
                    self.db,
                    &self.facts,
                    &interface,
                    receiver,
                    name,
                    false,
                )
                .map(|member| (interface, member))
            });
            let (interface, member) = candidates.next()?;
            if candidates.next().is_some() {
                return None;
            }
            if crate::impls::structural_interface(self.db, &interface.name)
                .is_some_and(baml_type::StructuralInterface::is_conditional)
            {
                self.register_obligation(Obligation::implements(
                    receiver.clone(),
                    interface,
                    at,
                    GoalPurpose::Bound,
                ));
            }
            return Some(member);
        };
        let (member, instantiation) = self
            .probe_candidate(receiver, name, facts)
            .expect("the unique applicable candidate re-confirms");
        let required_for = [RequiredFor {
            subject: receiver.clone(),
            interface: instantiate_interface(&facts.interface, &instantiation),
        }];
        self.register_impl_bound_obligations(facts, &instantiation, at, &required_for);
        Some(member)
    }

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

    fn implements_holds(&mut self, ty: &Ty, interface: &InferInterface) -> bool {
        if crate::impls::is_structural_interface(self.db, interface) {
            return true;
        }
        if let Some(eligible) =
            crate::impls::conditional_structural_verdict(self.db, &self.facts, ty, interface)
        {
            return eligible;
        }
        let target = interface.clone();
        let eq = crate::impls::AliasOnlyFacts::new(self.db);
        match ty.kind() {
            InferTy::TypeVar(param) => {
                let carried = baml_type::normalize::TypeContext::type_var_bound(&self.facts, param);
                carried.iter().any(|have| {
                    let have = InferInterface::from_constraint(have);
                    crate::impls::head_satisfies(self.db, &have, &target, &eq)
                        || crate::impls::interface_requires(self.db, &have, &target, ty, 8)
                })
            }
            InferTy::Interface(name, args, pins) => {
                let have = InferInterface::new(name.clone(), args.clone(), pins.clone());
                crate::impls::head_satisfies(self.db, &have, &target, &eq)
                    || crate::impls::interface_requires(self.db, &have, &target, ty, 8)
            }
            InferTy::AssociatedTypeProjection { .. } => {
                let existential = interface.existential();
                self.sub(ty, &existential)
            }
            _ => crate::impls::implements_interface(self.db, ty, &target),
        }
    }

    fn resolve_interface_ref(&mut self, interface: &InferInterface) -> InferInterface {
        interface.map_types(|ty| self.table.resolve_completely(ty))
    }
}

fn widen_literal(ty: &Ty) -> Ty {
    match ty.kind() {
        InferTy::Literal(literal, _) => Ty::intern(super::literal_base(literal)),
        _ => ty.clone(),
    }
}

fn interface_has_infer(interface: &InferInterface) -> bool {
    interface.generics.iter().any(Ty::has_infer)
        || interface
            .associated_types
            .iter()
            .any(|(_, ty)| ty.has_infer())
}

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

fn interface_has_open_projection(interface: &InferInterface) -> bool {
    interface.generics.iter().any(ty_has_open_projection)
        || interface
            .associated_types
            .iter()
            .any(|(_, ty)| ty_has_open_projection(ty))
}
