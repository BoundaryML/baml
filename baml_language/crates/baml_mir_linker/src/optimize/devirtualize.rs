//! Open-world coherence devirtualization over a [`LinkedMirProgram`].
//!
//! Because BAML enforces global coherence, a **fully concrete** class
//! instantiation `C<A1, ...>` implements a **fully concrete** interface
//! `I<B1, ...>` via at most one `implements` block in the entire universe —
//! even under open-world dynamic grafting. Whenever a receiver at a
//! `VirtualCall` or `VirtualFieldAccess` traces back to a fully concrete
//! `AggregateKind::Class` literal and matches a rule in `program.impl_rules`
//! (with all generic bounds discharged), we rewrite the virtual dispatch into
//! a direct `Constant::Function(target_func_id)` call or direct `Place::Field`
//! access.
//!
//! Receivers whose concrete type is unknown or parameterized (e.g., generic
//! `TypeVar` parameters, interface parameters, or classes with non-concrete
//! `TypeArgRef` templates) are **never** devirtualized, preserving open-world
//! grafting soundness.

use std::borrow::Cow;

use baml_base::{LangPackage, Name};
use baml_bcu::{
    FuncId, FuncKey, LocalFunc, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BlockId, CallLayout, Constant, ImplRule, Local, LocalDecl, MirFunction,
        MirFunctionBody, MirFunctionKind, Operand, Place, RealizedTy, RuntimeInterface, RuntimeTy,
        Rvalue, Statement, StatementKind, Terminator, TyTemplate, TyTemplateInterface,
    },
};
use baml_type::{Literal, normalize::WellKnownHead};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::{
    defines, predecessors, scalar_replace::WellKnownTypes, terminator_defines, terminator_unwind,
};
use crate::types::{LinkedPackage, PackageIdx, PackageKind};

const MAX_TRACE: usize = 64;

const MAX_COPIES: usize = 8;

const MAX_BOUND_DEPTH: usize = 16;

#[derive(Clone, Debug)]
pub(crate) struct DerivedCloneTargets {
    pub(crate) iface: TypeDefId,
    method: Name,
    pub(crate) copy_fn: Option<FuncId>,
    pub(crate) tuple_fn: Option<FuncId>,
}

impl DerivedCloneTargets {
    pub(crate) fn extract(
        well_known: WellKnownTypes,
        packages: &[LinkedPackage],
        type_defs: &[(PackageIdx, LocalTypeDef)],
        funcs: &[(PackageIdx, LocalFunc)],
    ) -> Option<Self> {
        let iface = well_known.get(WellKnownHead::Clone)?;
        let LocalTypeDecl::Interface(decl) = &type_defs.get(iface.as_usize())?.1.decl else {
            return None;
        };
        let method = decl.methods.first()?.name.clone();
        let mut copy_fn = None;
        let mut tuple_fn = None;
        for pkg in packages {
            if pkg.kind != PackageKind::Language(LangPackage::Baml) {
                continue;
            }
            let fn_start = pkg.func_range.start as usize;
            let fn_end = pkg.func_range.end as usize;
            for (offset, (_, lf)) in funcs[fn_start..fn_end].iter().enumerate() {
                if let FuncKey::Free(wire) = &lf.key
                    && wire.namespace().is_empty()
                {
                    let fid = FuncId::new(u32::try_from(fn_start + offset).expect("func id fits"));
                    if wire.name().as_str() == "_clone_copy" {
                        copy_fn = Some(fid);
                    } else if wire.name().as_str() == "_clone_tuple" {
                        tuple_fn = Some(fid);
                    }
                }
            }
        }
        Some(Self {
            iface,
            method,
            copy_fn,
            tuple_fn,
        })
    }
}

pub(crate) struct ImplIndex<'a> {
    by_interface: FxHashMap<TypeDefId, Vec<&'a ImplRule>>,
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
    func_layouts: Vec<CallLayout>,
    /// True for dynamically linked programs with source-less mounted dependency
    /// stubs: explicit `impl_rules` from mounted packages are omitted, so a
    /// miss in `by_interface` cannot prove absence of an explicit override.
    has_stub_packages: bool,
    well_known: WellKnownTypes,
    derived_clone: Option<DerivedCloneTargets>,
}

#[derive(Clone, Debug)]
pub(crate) struct KnownClass {
    pub(crate) class: TypeDefId,
    pub(crate) args: Vec<RealizedTy>,
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedMethod {
    pub(crate) func_id: FuncId,
    pub(crate) owner_frame: Vec<TyTemplate>,
}

/// Outcome of matching an explicit `implements` rule in [`ImplIndex`].
///
/// Three-valued so BEP-104 `default implements` fallback ONLY triggers when
/// every explicit rule for the interface is provably [`RuleMatch::Refuted`],
/// never when bound discharge is [`RuleMatch::Indeterminate`] (e.g. conditional
/// tuple `Compare`, compiler-derived `AnyClass`/`AnyFunction`, existential
/// `requires`, or depth cutoff).
pub(crate) enum RuleMatch<'a> {
    Matched(&'a ImplRule, Vec<RealizedTy>),
    Refuted,
    Indeterminate,
}

/// Whether a type satisfies a pattern, or equals another type, as the run
/// time's impl selection decides it.
///
/// The run time pairs union members in any order and compares types up to
/// equivalence, seeing through recursive aliases. The comparison here is by
/// structure and position, so where the two can disagree a failure to match is
/// [`TypeMatch::Indeterminate`], never [`TypeMatch::Refuted`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TypeMatch {
    Matched,
    Refuted,
    Indeterminate,
}

impl TypeMatch {
    /// The verdict for a type all of whose parts must match: one refuted part
    /// refutes the whole.
    fn all(parts: impl IntoIterator<Item = Self>) -> Self {
        let mut result = Self::Matched;
        for part in parts {
            match part {
                Self::Matched => {}
                Self::Refuted => return Self::Refuted,
                Self::Indeterminate => result = Self::Indeterminate,
            }
        }
        result
    }
}

/// What [`ImplIndex::reduce_projection`] makes of a projection.
pub(crate) enum ReducedProjection {
    /// The type the matching rule binds.
    To(RealizedTy),
    /// It mentions a type variable, so it cannot be decided yet.
    Symbolic,
    /// It is ground, and no rule is known to bind it.
    Stuck,
}

enum BoundVerdict {
    Satisfied,
    Refuted,
    Indeterminate,
}

impl<'a> ImplIndex<'a> {
    pub(crate) fn new(
        impl_rules: &'a [(PackageIdx, ImplRule)],
        type_defs: &'a [(PackageIdx, LocalTypeDef)],
        func_layouts: Vec<CallLayout>,
        has_stub_packages: bool,
        well_known: WellKnownTypes,
        derived_clone: Option<DerivedCloneTargets>,
    ) -> Self {
        let mut by_interface: FxHashMap<TypeDefId, Vec<&'a ImplRule>> = FxHashMap::default();
        for (_, rule) in impl_rules {
            by_interface.entry(rule.interface).or_default().push(rule);
        }
        Self {
            by_interface,
            type_defs,
            func_layouts,
            has_stub_packages,
            well_known,
            derived_clone,
        }
    }

    pub(crate) fn resolve_derived_clone(
        &self,
        ty: &RuntimeTy,
        iface: &TyTemplateInterface,
        method: &str,
    ) -> Option<ResolvedMethod> {
        let targets = self.derived_clone.as_ref()?;
        if iface.name != targets.iface
            || !iface.generics.is_empty()
            || !iface.associated_types.is_empty()
            || method != targets.method.as_str()
        {
            return None;
        }
        match ty {
            RuntimeTy::Enum(e) | RuntimeTy::EnumVariant(e, _) => Some(ResolvedMethod {
                func_id: targets.copy_fn?,
                owner_frame: vec![TyTemplate::Enum(*e)],
            }),
            RuntimeTy::Tuple(elems) => {
                let realized_elems: Vec<RealizedTy> = elems
                    .iter()
                    .map(|e| RealizedTy::try_from(e.clone()).ok())
                    .collect::<Option<_>>()?;
                Some(ResolvedMethod {
                    func_id: targets.tuple_fn?,
                    owner_frame: vec![TyTemplate::from(RealizedTy::Tuple(
                        realized_elems.into_boxed_slice(),
                    ))],
                })
            }
            _ => None,
        }
    }

    pub(crate) fn func_layout(&self, id: FuncId) -> Option<&CallLayout> {
        self.func_layouts.get(id.as_usize())
    }

    pub(crate) fn resolve_rule(
        &self,
        concrete: &RealizedTy,
        iface: &TyTemplateInterface,
    ) -> RuleMatch<'a> {
        let Some(req_args): Option<Vec<RealizedTy>> = iface
            .generics
            .iter()
            .map(|t| RealizedTy::try_from(t.clone()).ok())
            .collect()
        else {
            return RuleMatch::Indeterminate;
        };
        let Some(req_assoc): Option<Vec<(Name, RealizedTy)>> = iface
            .associated_types
            .iter()
            .map(|(n, t)| Some((n.clone(), RealizedTy::try_from(t.clone()).ok()?)))
            .collect()
        else {
            return RuleMatch::Indeterminate;
        };
        self.resolve_rule_realized(concrete, iface.name, &req_args, &req_assoc, 0)
    }

    pub(crate) fn resolve_rule_realized(
        &self,
        concrete: &RealizedTy,
        iface_id: TypeDefId,
        req_args: &[RealizedTy],
        req_assoc: &[(Name, RealizedTy)],
        depth: usize,
    ) -> RuleMatch<'a> {
        if depth >= MAX_BOUND_DEPTH {
            return RuleMatch::Indeterminate;
        }
        let Some(candidates) = self.by_interface.get(&iface_id) else {
            return if self.has_stub_packages {
                RuleMatch::Indeterminate
            } else {
                RuleMatch::Refuted
            };
        };
        let concrete = &concrete_base(concrete);
        let mut saw_indeterminate = false;
        for &rule in candidates {
            let slot_count = rule.generic_arity.max(rule.generic_param_bounds.len());
            let mut bindings: Vec<Option<RealizedTy>> = vec![None; slot_count];
            if rule.interface_args.len() != req_args.len() {
                continue;
            }
            match match_template(&rule.for_ty_pattern, concrete, &mut bindings) {
                TypeMatch::Matched => {}
                TypeMatch::Refuted => continue,
                TypeMatch::Indeterminate => {
                    saw_indeterminate = true;
                    continue;
                }
            }
            if bindings.iter().any(Option::is_none) && !req_args.is_empty() {
                match match_templates(&rule.interface_args, req_args, &mut bindings) {
                    TypeMatch::Matched => {}
                    TypeMatch::Refuted => continue,
                    TypeMatch::Indeterminate => {
                        saw_indeterminate = true;
                        continue;
                    }
                }
            }
            let Some(bound_args): Option<Vec<RealizedTy>> = bindings.into_iter().collect() else {
                saw_indeterminate = true;
                continue;
            };

            if !req_args.is_empty() {
                let mut args_mismatch = false;
                let mut args_indeterminate = false;
                for (pat, req) in rule.interface_args.iter().zip(req_args) {
                    match substitute_template_realized(pat, &bound_args)
                        .map_or(TypeMatch::Indeterminate, |r| same_type(&r, req))
                    {
                        TypeMatch::Matched => {}
                        TypeMatch::Refuted => {
                            args_mismatch = true;
                            break;
                        }
                        TypeMatch::Indeterminate => args_indeterminate = true,
                    }
                }
                if args_mismatch {
                    continue;
                }
                if args_indeterminate {
                    saw_indeterminate = true;
                    continue;
                }
            }

            let mut assoc_mismatch = false;
            let mut assoc_indeterminate = false;
            for (req_name, req_ty) in req_assoc {
                match rule
                    .interface_assoc
                    .iter()
                    .find(|(n, _)| n == req_name)
                    .and_then(|(_, pat)| substitute_template_realized(pat, &bound_args))
                    .map_or(TypeMatch::Indeterminate, |r| same_type(&r, req_ty))
                {
                    TypeMatch::Matched => {}
                    TypeMatch::Refuted => {
                        assoc_mismatch = true;
                        break;
                    }
                    TypeMatch::Indeterminate => assoc_indeterminate = true,
                }
            }
            if assoc_mismatch {
                continue;
            }
            if assoc_indeterminate {
                saw_indeterminate = true;
                continue;
            }

            match self.discharge_bounds(rule, &bound_args, depth) {
                BoundVerdict::Satisfied => return RuleMatch::Matched(rule, bound_args),
                BoundVerdict::Refuted => continue,
                BoundVerdict::Indeterminate => {
                    saw_indeterminate = true;
                    continue;
                }
            }
        }
        if saw_indeterminate || self.has_stub_packages {
            RuleMatch::Indeterminate
        } else {
            RuleMatch::Refuted
        }
    }

    fn bound_could_hold_outside_rules(
        &self,
        param_ty: &RealizedTy,
        bound_iface: TypeDefId,
    ) -> bool {
        if matches!(
            param_ty,
            RealizedTy::Tuple(_)
                | RealizedTy::Function { .. }
                | RealizedTy::Interface(..)
                | RealizedTy::Union(_)
                | RealizedTy::Unknown
                | RealizedTy::Never
                | RealizedTy::TypeAlias(_)
        ) {
            return true;
        }
        if matches!(param_ty, RealizedTy::Class(..))
            && (self.well_known.get(WellKnownHead::AnyClass) == Some(bound_iface)
                || self.well_known.get(WellKnownHead::AnyFunction) == Some(bound_iface))
        {
            return true;
        }
        false
    }

    fn discharge_bounds(
        &self,
        rule: &ImplRule,
        bound_args: &[RealizedTy],
        depth: usize,
    ) -> BoundVerdict {
        let mut saw_indeterminate = false;
        for (param_idx, bounds) in rule.generic_param_bounds.iter().enumerate() {
            let Some(param_ty) = bound_args.get(param_idx) else {
                saw_indeterminate = true;
                continue;
            };
            for bound in bounds {
                let has_default = bound.args.is_empty()
                    && bound.assoc.is_empty()
                    && self
                        .type_defs
                        .get(bound.interface.as_usize())
                        .is_some_and(|(_, td)| {
                            matches!(
                                &td.decl,
                                LocalTypeDecl::Interface(decl) if decl.default_impl.is_some()
                            )
                        });
                if has_default {
                    continue;
                }

                let Some(req_args): Option<Vec<RealizedTy>> = bound
                    .args
                    .iter()
                    .map(|t| substitute_template_realized(t, bound_args))
                    .collect()
                else {
                    saw_indeterminate = true;
                    continue;
                };
                let Some(req_assoc): Option<Vec<(Name, RealizedTy)>> = bound
                    .assoc
                    .iter()
                    .map(|(n, t)| Some((n.clone(), substitute_template_realized(t, bound_args)?)))
                    .collect()
                else {
                    saw_indeterminate = true;
                    continue;
                };

                if let RealizedTy::Interface(id, args, assoc) = param_ty
                    && *id == bound.interface
                    && args.len() == req_args.len()
                    && args.as_ref() == req_args.as_slice()
                    && req_assoc.iter().all(|(rn, rt)| {
                        assoc
                            .iter()
                            .find(|(an, _)| an == rn)
                            .is_some_and(|(_, at)| at == rt)
                    })
                {
                    continue;
                }

                match self.resolve_rule_realized(
                    param_ty,
                    bound.interface,
                    &req_args,
                    &req_assoc,
                    depth + 1,
                ) {
                    RuleMatch::Matched(..) => continue,
                    RuleMatch::Indeterminate => {
                        saw_indeterminate = true;
                        continue;
                    }
                    RuleMatch::Refuted => {
                        if self.bound_could_hold_outside_rules(param_ty, bound.interface) {
                            saw_indeterminate = true;
                            continue;
                        }
                        return BoundVerdict::Refuted;
                    }
                }
            }
        }
        if saw_indeterminate {
            BoundVerdict::Indeterminate
        } else {
            BoundVerdict::Satisfied
        }
    }

    /// Reduce the associated-type projection `(base as interface).member` via
    /// `program.impl_rules`.
    pub(crate) fn reduce_projection(
        &self,
        base: &RuntimeTy,
        interface: &RuntimeInterface,
        member: &Name,
    ) -> ReducedProjection {
        let ground = |ty: &RuntimeTy| RealizedTy::try_from(ty).ok();
        let (Some(base), Some(args), Some(assoc)) = (
            ground(base),
            interface
                .generics
                .iter()
                .map(ground)
                .collect::<Option<Vec<_>>>(),
            interface
                .associated_types
                .iter()
                .map(|(n, t)| Some((n.clone(), ground(t)?)))
                .collect::<Option<Vec<_>>>(),
        ) else {
            return ReducedProjection::Symbolic;
        };
        let RuleMatch::Matched(rule, bound_args) =
            self.resolve_rule_realized(&base, interface.name, &args, &assoc, 0)
        else {
            return ReducedProjection::Stuck;
        };
        rule.interface_assoc
            .iter()
            .find(|(n, _)| n == member)
            .and_then(|(_, template)| substitute_template_realized(template, &bound_args))
            .map_or(ReducedProjection::Stuck, ReducedProjection::To)
    }

    pub(crate) fn resolve_method(
        &self,
        class: &KnownClass,
        iface: &TyTemplateInterface,
        method: &str,
    ) -> Option<ResolvedMethod> {
        let concrete = RealizedTy::Class(class.class, class.args.clone().into_boxed_slice());
        match self.resolve_rule(&concrete, iface) {
            RuleMatch::Matched(rule, bound_args) => {
                if let Some(&(_, func_id)) = rule.methods.iter().find(|(n, _)| n.as_str() == method)
                {
                    let owner_frame = bound_args.into_iter().map(TyTemplate::from).collect();
                    return Some(ResolvedMethod {
                        func_id,
                        owner_frame,
                    });
                }

                let (_, td) = self.type_defs.get(iface.name.as_usize())?;
                let LocalTypeDecl::Interface(iface_decl) = &td.decl else {
                    return None;
                };
                let default_fn = iface_decl
                    .methods
                    .iter()
                    .find(|m| m.name.as_str() == method)
                    .and_then(|m| m.default)?;

                let mut owner_frame = Vec::with_capacity(1 + rule.interface_args.len());
                owner_frame.push(TyTemplate::from(concrete));
                for arg in &rule.interface_args {
                    let realized = substitute_template_realized(arg, &bound_args)?;
                    owner_frame.push(TyTemplate::from(realized));
                }

                Some(ResolvedMethod {
                    func_id: default_fn,
                    owner_frame,
                })
            }
            RuleMatch::Refuted => {
                if iface.generics.is_empty()
                    && iface.associated_types.is_empty()
                    && let Some((_, td)) = self.type_defs.get(iface.name.as_usize())
                    && let LocalTypeDecl::Interface(iface_decl) = &td.decl
                    && let Some(func_id) = iface_decl
                        .methods
                        .iter()
                        .find(|m| m.name.as_str() == method)
                        .and_then(|m| iface_decl.default_impl_method(m))
                {
                    return Some(ResolvedMethod {
                        func_id,
                        owner_frame: vec![TyTemplate::from(concrete)],
                    });
                }
                None
            }
            RuleMatch::Indeterminate => None,
        }
    }

    pub(crate) fn resolve_field_slot(
        &self,
        class: &KnownClass,
        iface: &TyTemplateInterface,
        field_index: u32,
        field: &Name,
    ) -> Option<usize> {
        let concrete = RealizedTy::Class(class.class, class.args.clone().into_boxed_slice());
        let RuleMatch::Matched(rule, _) = self.resolve_rule(&concrete, iface) else {
            return None;
        };

        if let Some((_, td)) = self.type_defs.get(iface.name.as_usize())
            && let LocalTypeDecl::Interface(iface_decl) = &td.decl
            && let Some(declared_field) = iface_decl.fields.get(field_index as usize)
            && declared_field.name != *field
        {
            return None;
        }

        let &class_slot = rule.field_links.get(field_index as usize)?;
        usize::try_from(class_slot).ok()
    }
}

pub(crate) fn devirtualize_funcs(
    index: &ImplIndex<'_>,
    funcs: &mut [(PackageIdx, LocalFunc)],
    filter: Option<&[bool]>,
) {
    funcs.par_iter_mut().enumerate().for_each(|(idx, (_, lf))| {
        if matches!(lf.key, FuncKey::PackageInit) {
            return;
        }
        if let Some(mask) = filter
            && !mask[idx]
        {
            return;
        }
        devirtualize_function(index, &mut lf.body);
    });
}

fn devirtualize_function(index: &ImplIndex<'_>, func: &mut MirFunction) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        let mut preds_cache: Option<Vec<Vec<BlockId>>> = None;
        for block_idx in 0..body.blocks.len() {
            devirtualize_block(
                index,
                body,
                func.arity,
                BlockId(block_idx),
                &mut preds_cache,
            );
        }
    }
    for lambda in &mut func.lambdas {
        devirtualize_function(index, lambda);
    }
}

pub(crate) fn devirtualize_block(
    index: &ImplIndex<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
    block: BlockId,
    preds_cache: &mut Option<Vec<Vec<BlockId>>>,
) -> bool {
    let mut changed = false;

    let mut stmt_idx = 0;
    while stmt_idx < body.blocks[block.0].statements.len() {
        let maybe_access = match &body.blocks[block.0].statements[stmt_idx].kind {
            StatementKind::Assign {
                value:
                    Rvalue::VirtualFieldAccess {
                        iface,
                        receiver,
                        field_index,
                        field,
                    },
                ..
            } => Some((iface.clone(), receiver.clone(), *field_index, field.clone())),
            _ => None,
        };

        if let Some((iface, receiver, field_index, field)) = maybe_access
            && let Some(class) =
                trace_concrete_class(body, arity, (block, stmt_idx), &receiver, preds_cache)
            && let Some(slot) = index.resolve_field_slot(&class, &iface, field_index, &field)
        {
            let class_ty = RuntimeTy::Class(
                class.class,
                class
                    .args
                    .iter()
                    .cloned()
                    .map(RuntimeTy::from)
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
            );
            let instance = Local(body.locals.len());
            body.locals.push(LocalDecl {
                name: None,
                ty: class_ty.clone(),
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
                meta: (),
            });
            let span = body.blocks[block.0].statements[stmt_idx].span;
            let same_ty = matches!(
                &receiver,
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
                    if body.locals[l.0].ty == class_ty
            );
            let cast_rvalue = if same_ty {
                Rvalue::Use(receiver)
            } else {
                Rvalue::Narrow(receiver)
            };
            if let StatementKind::Assign { value, .. } =
                &mut body.blocks[block.0].statements[stmt_idx].kind
            {
                *value = Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(instance)),
                    field: slot,
                }));
            }
            body.blocks[block.0].statements.insert(
                stmt_idx,
                Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(instance),
                        value: cast_rvalue,
                    },
                    span,
                },
            );
            stmt_idx += 1;
            changed = true;
        }
        stmt_idx += 1;
    }

    if devirtualize_call_terminator(index, body, arity, block, preds_cache).is_some() {
        changed = true;
    }

    changed
}

pub(crate) fn devirtualize_call_terminator(
    index: &ImplIndex<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
    block: BlockId,
    preds_cache: &mut Option<Vec<Vec<BlockId>>>,
) -> Option<Terminator> {
    let Some(Terminator::VirtualCall {
        has_trace,
        layout,
        iface,
        method,
        args,
        ntypeargs,
        self_arg,
        destination,
        target,
        unwind,
    }) = body.blocks[block.0].terminator.clone()
    else {
        return None;
    };

    if ntypeargs > args.len() {
        return None;
    }
    let receiver = args.get(ntypeargs.checked_add(self_arg)?)?;
    let at = (block, body.blocks[block.0].statements.len());
    let (resolved, is_derived_clone) =
        if let Some(class) = trace_concrete_class(body, arity, at, receiver, preds_cache) {
            (index.resolve_method(&class, &iface, &method)?, false)
        } else {
            let recv_ty = trace_concrete_non_class_ty(body, at, receiver, preds_cache)?;
            (
                index.resolve_derived_clone(&recv_ty, &iface, &method)?,
                true,
            )
        };
    let target_layout = index.func_layout(resolved.func_id)?;

    let value_slice = &args[ntypeargs..];
    let (values, trace_arg) = if has_trace {
        let (last, rest) = value_slice.split_last()?;
        (rest, Some(last.clone()))
    } else {
        (value_slice, None)
    };
    if values.len() != layout.len() {
        return None;
    }
    let mut direct_values: Vec<Operand> = if is_derived_clone {
        if values.len() != 1 || target_layout.len() != 1 {
            return None;
        }
        values.to_vec()
    } else {
        let slot_map = layout.map_to(target_layout).ok()?;
        slot_map
            .into_iter()
            .map(|slot| match slot {
                Some(i) => values[i].clone(),
                None => Operand::Constant(Constant::OmittedArg),
            })
            .collect()
    };
    if let Some(trace) = trace_arg {
        direct_values.push(trace);
    }

    let mut new_args: Vec<Operand> =
        Vec::with_capacity(resolved.owner_frame.len() + ntypeargs + direct_values.len());
    for tmpl in &resolved.owner_frame {
        let tmp = Local(body.locals.len());
        body.locals.push(LocalDecl {
            name: None,
            ty: RuntimeTy::Type,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta: (),
        });
        body.blocks[block.0].statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(tmp),
                value: Rvalue::LoadType {
                    template: tmpl.clone(),
                    scoped_ty: None,
                },
            },
            span: None,
        });
        new_args.push(Operand::Copy(Place::Local(tmp)));
    }
    new_args.extend(args[..ntypeargs].iter().cloned());
    new_args.extend(direct_values);

    let direct = Terminator::Call {
        has_trace,
        callee: Operand::Constant(Constant::Function(resolved.func_id)),
        args: new_args,
        ntypeargs: resolved.owner_frame.len() + ntypeargs,
        destination,
        target,
        unwind,
    };

    body.blocks[block.0].terminator.replace(direct)
}

pub(crate) fn trace_concrete_class(
    body: &MirFunctionBody,
    arity: usize,
    at: (BlockId, usize),
    receiver: &Operand,
    preds_cache: &mut Option<Vec<Vec<BlockId>>>,
) -> Option<KnownClass> {
    let (Operand::Copy(Place::Local(start_local)) | Operand::Move(Place::Local(start_local))) =
        receiver
    else {
        return None;
    };

    let preds = preds_cache.get_or_insert_with(|| predecessors(body));
    if let Some(class) = trace_along_chain(body, preds, at, *start_local) {
        return Some(class);
    }
    only_class(body, arity, *start_local)
}

fn concrete_class_from_local_ty(decl: &LocalDecl) -> Option<KnownClass> {
    if decl.maybe_omitted {
        return None;
    }
    let RuntimeTy::Class(class, args) = &decl.ty else {
        return None;
    };
    let realized_args: Vec<RealizedTy> = args
        .iter()
        .map(|arg| RealizedTy::try_from(arg).ok())
        .collect::<Option<_>>()?;
    Some(KnownClass {
        class: *class,
        args: realized_args,
    })
}

fn concrete_class_from_rvalue(value: &Rvalue) -> Option<KnownClass> {
    let Rvalue::Aggregate {
        kind:
            AggregateKind::Class {
                class,
                type_arg_templates,
                ..
            },
        ..
    } = value
    else {
        return None;
    };
    let args: Vec<RealizedTy> = type_arg_templates
        .iter()
        .map(|t| RealizedTy::try_from(t.clone()).ok())
        .collect::<Option<_>>()?;
    Some(KnownClass {
        class: *class,
        args,
    })
}

fn concrete_non_class_from_local_ty(decl: &LocalDecl) -> Option<RuntimeTy> {
    match &decl.ty {
        RuntimeTy::Enum(_) | RuntimeTy::EnumVariant(..) | RuntimeTy::Tuple(_) => {
            Some(decl.ty.clone())
        }
        _ => None,
    }
}

fn trace_concrete_non_class_ty(
    body: &MirFunctionBody,
    (mut block, mut end): (BlockId, usize),
    receiver: &Operand,
    preds_cache: &mut Option<Vec<Vec<BlockId>>>,
) -> Option<RuntimeTy> {
    let mut local = match receiver {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };
    if let Some(ty) = body
        .locals
        .get(local.0)
        .and_then(concrete_non_class_from_local_ty)
    {
        return Some(ty);
    }
    let preds = preds_cache.get_or_insert_with(|| predecessors(body));
    let mut visited = vec![block];
    for _ in 0..MAX_TRACE {
        if let Some(ty) = body
            .locals
            .get(local.0)
            .and_then(concrete_non_class_from_local_ty)
        {
            return Some(ty);
        }
        let statements = &body.blocks[block.0].statements[..end];
        if let Some(index) = statements
            .iter()
            .rposition(|stmt| defines(&stmt.kind, local))
        {
            let StatementKind::Assign {
                destination: Place::Local(_),
                value,
            } = &statements[index].kind
            else {
                return None;
            };
            if let Some(source) = value.moved_local() {
                local = source;
                end = index;
                continue;
            }
            if let Rvalue::Aggregate {
                kind: AggregateKind::Tuple { element_templates },
                ..
            } = value
            {
                let elems: Vec<RuntimeTy> = element_templates
                    .iter()
                    .map(|t| RealizedTy::try_from(t.clone()).ok().map(RuntimeTy::from))
                    .collect::<Option<_>>()?;
                return Some(RuntimeTy::Tuple(elems.into_boxed_slice()));
            }
            return None;
        }
        if body.blocks[block.0]
            .landing
            .is_some_and(|l| l.error_local == local || l.context_local == local)
        {
            return None;
        }
        match preds[block.0].as_slice() {
            [only] if !visited.contains(only) => {
                let pred_block = &body.blocks[only.0];
                let reaches_via_unwind = pred_block.unwind == Some(block)
                    || pred_block
                        .terminator
                        .as_ref()
                        .is_some_and(|t| terminator_unwind(t) == Some(block));
                if reaches_via_unwind
                    || pred_block
                        .terminator
                        .as_ref()
                        .is_some_and(|t| terminator_defines(t, local))
                {
                    return None;
                }
                block = *only;
                end = body.blocks[block.0].statements.len();
                visited.push(block);
            }
            _ => return None,
        }
    }
    None
}

fn trace_along_chain(
    body: &MirFunctionBody,
    preds: &[Vec<BlockId>],
    (mut block, mut end): (BlockId, usize),
    mut local: Local,
) -> Option<KnownClass> {
    let mut visited = vec![block];
    for _ in 0..MAX_TRACE {
        if let Some(known) = body
            .locals
            .get(local.0)
            .and_then(concrete_class_from_local_ty)
        {
            return Some(known);
        }
        let statements = &body.blocks[block.0].statements[..end];
        if let Some(index) = statements
            .iter()
            .rposition(|stmt| defines(&stmt.kind, local))
        {
            let StatementKind::Assign {
                destination: Place::Local(_),
                value,
            } = &statements[index].kind
            else {
                return None;
            };
            if let Some(source) = value.moved_local() {
                local = source;
                end = index;
                continue;
            }
            return concrete_class_from_rvalue(value);
        }

        // Stop if this block's landing pad writes `local`: we cannot assume a
        // predecessor's assignment to `local` survived into the handler.
        if body.blocks[block.0]
            .landing
            .is_some_and(|l| l.error_local == local || l.context_local == local)
        {
            return None;
        }

        match preds[block.0].as_slice() {
            [only] if !visited.contains(only) => {
                // Never trace backward across an unwind edge: a throw in `only`
                // can transfer control to `block` before a later statement in
                // `only` executes.
                let pred_block = &body.blocks[only.0];
                let reaches_via_unwind = pred_block.unwind == Some(block)
                    || pred_block
                        .terminator
                        .as_ref()
                        .is_some_and(|t| terminator_unwind(t) == Some(block));
                if reaches_via_unwind {
                    return None;
                }
                if pred_block
                    .terminator
                    .as_ref()
                    .is_some_and(|t| terminator_defines(t, local))
                {
                    return None;
                }
                block = *only;
                end = body.blocks[block.0].statements.len();
                visited.push(block);
            }
            _ => return None,
        }
    }
    None
}

fn only_class(body: &MirFunctionBody, arity: usize, mut local: Local) -> Option<KnownClass> {
    for _ in 0..MAX_COPIES {
        if local.0 <= arity || body.locals[local.0].is_captured {
            return None;
        }
        let mut only: Option<&Rvalue> = None;
        let mut writes = 0usize;
        for block in &body.blocks {
            if block
                .landing
                .is_some_and(|l| l.error_local == local || l.context_local == local)
            {
                return None;
            }
            for stmt in &block.statements {
                match &stmt.kind {
                    StatementKind::Assign { destination, value }
                        if *destination == Place::Local(local) =>
                    {
                        only = Some(value);
                        writes += 1;
                    }
                    StatementKind::FreshCell { local: cell, .. } if *cell == local => return None,
                    _ => {}
                }
            }
            if block
                .terminator
                .as_ref()
                .is_some_and(|t| terminator_defines(t, local))
            {
                return None;
            }
        }
        if writes != 1 {
            return None;
        }
        let value = only?;
        if let Some(source) = value.moved_local() {
            local = source;
            continue;
        }
        return concrete_class_from_rvalue(value);
    }
    None
}

/// The type whose impls a value of type `ty` uses: a literal type has its
/// primitive's, an enum variant its enum's. The run time's impl selection
/// widens the same way (`concrete_base` in `bex2_runtime`).
fn concrete_base(ty: &RealizedTy) -> Cow<'_, RealizedTy> {
    match ty {
        RealizedTy::Literal(literal, _) => Cow::Owned(match literal {
            Literal::Int(_) => RealizedTy::Int,
            Literal::Bigint(_) => RealizedTy::Bigint,
            Literal::Float(_) => RealizedTy::Float,
            Literal::String(_) => RealizedTy::String,
            Literal::Bool(_) => RealizedTy::Bool,
        }),
        RealizedTy::EnumVariant(id, _) => Cow::Owned(RealizedTy::Enum(*id)),
        other => Cow::Borrowed(other),
    }
}

/// Match a `TyTemplate` pattern against a concrete `RealizedTy`, binding
/// `TypeArgRef(slot)` leaves into `bindings`.
///
/// Unless the result is [`TypeMatch::Matched`], `bindings` may lack slots the
/// run time would bind.
fn match_template(
    pattern: &TyTemplate,
    concrete: &RealizedTy,
    bindings: &mut [Option<RealizedTy>],
) -> TypeMatch {
    match (pattern, concrete) {
        (TyTemplate::TypeArgRef(slot), _) => match bindings.get_mut(*slot as usize) {
            Some(Some(existing)) => same_type(existing, concrete),
            Some(unbound) => {
                *unbound = Some(concrete.clone());
                TypeMatch::Matched
            }
            None => TypeMatch::Refuted,
        },
        (TyTemplate::Class(p_id, p_args), RealizedTy::Class(c_id, c_args)) if p_id == c_id => {
            match_templates(p_args, c_args, bindings)
        }
        (TyTemplate::Class(..), RealizedTy::Class(..)) => TypeMatch::Refuted,
        (TyTemplate::List(p_inner), RealizedTy::List(c_inner)) => {
            match_template(p_inner, c_inner, bindings)
        }
        (TyTemplate::Map { key: pk, value: pv }, RealizedTy::Map { key: ck, value: cv })
        | (TyTemplate::Future(pk, pv), RealizedTy::Future(ck, cv)) => TypeMatch::all([
            match_template(pk, ck, bindings),
            match_template(pv, cv, bindings),
        ]),
        (TyTemplate::Tuple(ps), RealizedTy::Tuple(cs)) => match_templates(ps, cs, bindings),
        // The run time tries the members in every order, this one first.
        (TyTemplate::Union(ps), RealizedTy::Union(cs)) => {
            if ps.len() != cs.len() {
                return TypeMatch::Refuted;
            }
            in_order_or_indeterminate(bindings, |bindings| match_templates(ps, cs, bindings))
        }
        // The run time compares the associated types by name.
        (TyTemplate::Interface(pn, pa, passoc), RealizedTy::Interface(cn, ca, cassoc))
            if pn == cn =>
        {
            let args = match_templates(pa, ca, bindings);
            let assoc = in_order_or_indeterminate(bindings, |bindings| {
                if passoc.len() != cassoc.len() {
                    return TypeMatch::Refuted;
                }
                TypeMatch::all(passoc.iter().zip(cassoc).map(|((pn, pt), (cn, ct))| {
                    if pn == cn {
                        match_template(pt, ct, bindings)
                    } else {
                        TypeMatch::Refuted
                    }
                }))
            });
            TypeMatch::all([args, assoc])
        }
        // The run time matches the optional parameters by name.
        (
            TyTemplate::Function {
                kind: pk,
                params: pp,
                ret: pr,
                throws: pt,
                lends: pl,
            },
            RealizedTy::Function {
                kind: ck,
                params: cp,
                ret: cr,
                throws: ct,
                lends: cl,
            },
        ) => {
            if pk != ck || pl != cl || pp.len() != cp.len() {
                return TypeMatch::Refuted;
            }
            let required = baml_type::FunctionParamMode::Required;
            let in_order = |bindings: &mut [Option<RealizedTy>]| {
                TypeMatch::all(pp.iter().zip(cp).map(|(p, c)| {
                    if p.mode == c.mode
                        && p.ownership == c.ownership
                        && (p.mode == required || p.name == c.name)
                    {
                        match_template(&p.ty, &c.ty, bindings)
                    } else {
                        TypeMatch::Refuted
                    }
                }))
            };
            let params = if pp.iter().all(|p| p.mode == required) {
                in_order(bindings)
            } else {
                in_order_or_indeterminate(bindings, in_order)
            };
            TypeMatch::all([
                params,
                match_template(pr, cr, bindings),
                match_template(pt, ct, bindings),
            ])
        }
        (TyTemplate::AssociatedTypeProjection { .. }, _) => TypeMatch::Refuted,
        _ => match RealizedTy::try_from(pattern.clone()) {
            Ok(ground) => same_type(&ground, concrete),
            Err(_) if matches!(concrete, RealizedTy::TypeAlias(_)) => TypeMatch::Indeterminate,
            Err(_) => TypeMatch::Refuted,
        },
    }
}

/// [`match_template`] for two lists, position by position.
fn match_templates(
    patterns: &[TyTemplate],
    concretes: &[RealizedTy],
    bindings: &mut [Option<RealizedTy>],
) -> TypeMatch {
    if patterns.len() != concretes.len() {
        return TypeMatch::Refuted;
    }
    TypeMatch::all(
        patterns
            .iter()
            .zip(concretes)
            .map(|(p, c)| match_template(p, c, bindings)),
    )
}

/// Run `in_order`, a match by position of parts that the run time matches in
/// any order. If it fails, another order may still match, with other bindings.
fn in_order_or_indeterminate(
    bindings: &mut [Option<RealizedTy>],
    in_order: impl FnOnce(&mut [Option<RealizedTy>]) -> TypeMatch,
) -> TypeMatch {
    let before = bindings.to_vec();
    if in_order(bindings) == TypeMatch::Matched {
        return TypeMatch::Matched;
    }
    bindings.clone_from_slice(&before);
    TypeMatch::Indeterminate
}

/// Whether `a` and `b` are the same type to the run time, which compares them
/// up to equivalence (`TypeContext::equivalent`): a union in any order and
/// with redundant members, a recursive alias as what it stands for.
fn same_type(a: &RealizedTy, b: &RealizedTy) -> TypeMatch {
    if a == b {
        return TypeMatch::Matched;
    }
    let same_types = |xs: &[RealizedTy], ys: &[RealizedTy]| {
        if xs.len() == ys.len() {
            TypeMatch::all(xs.iter().zip(ys).map(|(x, y)| same_type(x, y)))
        } else {
            TypeMatch::Refuted
        }
    };
    match (a, b) {
        (RealizedTy::Union(_) | RealizedTy::TypeAlias(_), _)
        | (_, RealizedTy::Union(_) | RealizedTy::TypeAlias(_))
        | (RealizedTy::Function { .. }, RealizedTy::Function { .. }) => TypeMatch::Indeterminate,
        (RealizedTy::Interface(x, ..), RealizedTy::Interface(y, ..)) if x == y => {
            TypeMatch::Indeterminate
        }
        (RealizedTy::Class(x, xs), RealizedTy::Class(y, ys)) if x == y => same_types(xs, ys),
        (RealizedTy::Tuple(xs), RealizedTy::Tuple(ys)) => same_types(xs, ys),
        (RealizedTy::List(x), RealizedTy::List(y)) => same_type(x, y),
        (RealizedTy::Map { key: xk, value: xv }, RealizedTy::Map { key: yk, value: yv })
        | (RealizedTy::Future(xk, xv), RealizedTy::Future(yk, yv)) => {
            TypeMatch::all([same_type(xk, yk), same_type(xv, yv)])
        }
        (RealizedTy::Literal(x, _), RealizedTy::Literal(y, _)) if x == y => TypeMatch::Matched,
        _ => TypeMatch::Refuted,
    }
}

fn substitute_template_realized(tmpl: &TyTemplate, bindings: &[RealizedTy]) -> Option<RealizedTy> {
    let mut cloned = tmpl.clone();
    let mut out_of_bounds = false;
    cloned.replace_type_arg_refs(&mut |slot| match bindings.get(slot as usize) {
        Some(ty) => TyTemplate::from(ty.clone()),
        None => {
            out_of_bounds = true;
            TyTemplate::TypeArgRef(slot)
        }
    });
    if out_of_bounds {
        return None;
    }
    RealizedTy::try_from(cloned).ok()
}
