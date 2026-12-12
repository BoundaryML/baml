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
//! A receiver, or a local it was copied or widened from, declared with a
//! class type whose arguments are concrete is devirtualized the same way:
//! classes have no subclasses, so the declared class is the receiver's class.
//! A receiver declared `int`, `float`, `bool` or `string` is devirtualized on
//! that type.
//!
//! Receivers whose concrete type is unknown or parameterized (e.g., generic
//! `TypeVar` parameters, interface parameters, or classes with non-concrete
//! `TypeArgRef` templates) are **never** devirtualized, preserving open-world
//! grafting soundness.

use baml_base::Name;
use baml_bcu::{
    FuncId, FuncKey, LocalFunc, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BlockId, CallLayout, Constant, ImplRule, Local, LocalDecl, MirFunction,
        MirFunctionBody, MirFunctionKind, Operand, Place, RealizedTy, RuntimeTy, Rvalue, Statement,
        StatementKind, Terminator, TyTemplate, TyTemplateInterface,
    },
};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::{defines, predecessors, terminator_defines, terminator_unwind};
use crate::types::PackageIdx;

/// How far back a receiver is traced within single-predecessor chains.
const MAX_TRACE: usize = 64;

/// How many single-assignment copies `only_class` follows.
const MAX_COPIES: usize = 8;

/// Recursion depth guard for discharging impl generic parameter bounds.
const MAX_BOUND_DEPTH: usize = 16;

/// Lightweight per-function call layout metadata extracted before parallel
/// mutation of `program.funcs`.
#[derive(Clone, Debug)]
pub(crate) struct FuncCallMeta {
    pub(crate) layout: CallLayout,
}

/// Read-only index of `program.impl_rules` keyed by `interface: TypeDefId`.
pub(crate) struct ImplIndex<'a> {
    by_interface: FxHashMap<TypeDefId, Vec<&'a ImplRule>>,
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
    func_metas: Vec<FuncCallMeta>,
}

/// Concrete class a receiver is statically known to hold.
#[derive(Clone, Debug)]
pub(crate) struct KnownClass {
    pub(crate) class: TypeDefId,
    pub(crate) args: Vec<RealizedTy>,
}

/// Resolved target of a devirtualized interface method call.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedMethod {
    pub(crate) func_id: FuncId,
    pub(crate) owner_frame: Vec<TyTemplate>,
}

impl<'a> ImplIndex<'a> {
    pub(crate) fn new(
        impl_rules: &'a [(PackageIdx, ImplRule)],
        type_defs: &'a [(PackageIdx, LocalTypeDef)],
        func_metas: Vec<FuncCallMeta>,
    ) -> Self {
        let mut by_interface: FxHashMap<TypeDefId, Vec<&'a ImplRule>> = FxHashMap::default();
        for (_, rule) in impl_rules {
            by_interface.entry(rule.interface).or_default().push(rule);
        }
        Self {
            by_interface,
            type_defs,
            func_metas,
        }
    }

    pub(crate) fn func_layout(&self, id: FuncId) -> Option<&CallLayout> {
        self.func_metas.get(id.as_usize()).map(|m| &m.layout)
    }

    /// The impl rule the runtime dispatches a call on `iface` to for a
    /// receiver of type `concrete`, when exactly one rule applies (see
    /// [`Self::resolve_unique_rule`]). Dispatch looks at the interface's type
    /// arguments only: the associated-type bindings in `iface` are a static
    /// fact about the call site, not part of the selection.
    pub(crate) fn resolve_rule(
        &self,
        concrete: &RealizedTy,
        iface: &TyTemplateInterface,
    ) -> Option<(&'a ImplRule, Vec<RealizedTy>)> {
        let req_args: Vec<RealizedTy> = iface
            .generics
            .iter()
            .map(|t| RealizedTy::try_from(t.clone()).ok())
            .collect::<Option<_>>()?;
        self.resolve_unique_rule(concrete, iface.name, &req_args)
    }

    /// The impl rule of `iface_id` the runtime selects for `concrete` and
    /// `req_args`, when no other rule could be selected instead.
    ///
    /// The runtime (`RuntimeTypeContext::resolve_implements_rule`) takes the
    /// first rule, in program order, whose pattern matches, whose interface
    /// arguments match `req_args` and whose bounds hold; it does not look at
    /// associated-type bindings. Its matcher accepts more than
    /// [`match_template`] (it expands aliases, matches unions in any order and
    /// compares by structural equivalence), and two rules can both apply where
    /// the checker misses an overlap (a type alias inside an `implements`
    /// pattern). So the answer is the rule that applies here, and only when
    /// every other rule fails [`may_match`] on the pattern or an interface
    /// argument: the runtime then selects it whatever the order.
    pub(crate) fn resolve_unique_rule(
        &self,
        concrete: &RealizedTy,
        iface_id: TypeDefId,
        req_args: &[RealizedTy],
    ) -> Option<(&'a ImplRule, Vec<RealizedTy>)> {
        let mut found = None;
        for &rule in self.by_interface.get(&iface_id)? {
            if let Some(bound_args) = self.rule_applies(rule, concrete, req_args, &[], 0) {
                if found.is_some() {
                    return None;
                }
                found = Some((rule, bound_args));
            } else if may_match(&rule.for_ty_pattern, concrete)
                && rule
                    .interface_args
                    .iter()
                    .zip(req_args)
                    .all(|(pat, req)| may_match(pat, req))
            {
                return None;
            }
        }
        found
    }

    /// Whether `rule`, instantiated at `bound_args`, binds every associated
    /// type in `req_assoc` to the requested type.
    fn assoc_bindings_hold(
        rule: &ImplRule,
        bound_args: &[RealizedTy],
        req_assoc: &[(Name, RealizedTy)],
    ) -> bool {
        req_assoc.iter().all(|(req_name, req_ty)| {
            rule.interface_assoc
                .iter()
                .find(|(n, _)| n == req_name)
                .and_then(|(_, pat)| substitute_template_realized(pat, bound_args))
                .is_some_and(|r| r == *req_ty)
        })
    }

    /// Whether some impl rule of `iface_id` gives `concrete` the interface
    /// with `req_args` and `req_assoc`. The first applicable rule answers;
    /// this is an existence question, used for bounds and subtyping.
    pub(crate) fn resolve_rule_realized(
        &self,
        concrete: &RealizedTy,
        iface_id: TypeDefId,
        req_args: &[RealizedTy],
        req_assoc: &[(Name, RealizedTy)],
        depth: usize,
    ) -> Option<(&'a ImplRule, Vec<RealizedTy>)> {
        if depth >= MAX_BOUND_DEPTH {
            return None;
        }
        self.by_interface.get(&iface_id)?.iter().find_map(|&rule| {
            self.rule_applies(rule, concrete, req_args, req_assoc, depth)
                .map(|bound_args| (rule, bound_args))
        })
    }

    /// The rule's type parameters when `rule` gives `concrete` the interface
    /// with `req_args` and `req_assoc`, with every bound discharged.
    fn rule_applies(
        &self,
        rule: &ImplRule,
        concrete: &RealizedTy,
        req_args: &[RealizedTy],
        req_assoc: &[(Name, RealizedTy)],
        depth: usize,
    ) -> Option<Vec<RealizedTy>> {
        let slot_count = rule.generic_arity.max(rule.generic_param_bounds.len());
        let mut bindings: Vec<Option<RealizedTy>> = vec![None; slot_count];
        if !match_template(&rule.for_ty_pattern, concrete, &mut bindings) {
            return None;
        }
        if rule.interface_args.len() != req_args.len() {
            return None;
        }
        if bindings.iter().any(Option::is_none) && !req_args.is_empty() {
            for (pat, actual) in rule.interface_args.iter().zip(req_args) {
                if !match_template(pat, actual, &mut bindings) {
                    return None;
                }
            }
        }
        let bound_args: Vec<RealizedTy> = bindings.into_iter().collect::<Option<_>>()?;

        // Verify requested interface generic args match the instantiated rule.
        if !req_args.is_empty() {
            let args_match = rule.interface_args.iter().zip(req_args).all(|(pat, req)| {
                substitute_template_realized(pat, &bound_args).is_some_and(|r| r == *req)
            });
            if !args_match {
                return None;
            }
        }
        if !Self::assoc_bindings_hold(rule, &bound_args, req_assoc) {
            return None;
        }
        // Discharge all generic parameter bounds on the rule.
        self.discharge_bounds(rule, &bound_args, depth)
            .then_some(bound_args)
    }

    fn discharge_bounds(&self, rule: &ImplRule, bound_args: &[RealizedTy], depth: usize) -> bool {
        for (param_idx, bounds) in rule.generic_param_bounds.iter().enumerate() {
            let Some(param_ty) = bound_args.get(param_idx) else {
                return false;
            };
            for bound in bounds {
                let Some(req_args): Option<Vec<RealizedTy>> = bound
                    .args
                    .iter()
                    .map(|t| substitute_template_realized(t, bound_args))
                    .collect()
                else {
                    return false;
                };
                let Some(req_assoc): Option<Vec<(Name, RealizedTy)>> = bound
                    .assoc
                    .iter()
                    .map(|(n, t)| Some((n.clone(), substitute_template_realized(t, bound_args)?)))
                    .collect()
                else {
                    return false;
                };

                // An interface existential directly matching the bound interface
                // satisfies the bound.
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

                if self
                    .resolve_rule_realized(
                        param_ty,
                        bound.interface,
                        &req_args,
                        &req_assoc,
                        depth + 1,
                    )
                    .is_none()
                {
                    return false;
                }
            }
        }
        true
    }

    /// Reduce the ground associated-type projection `(base as iface).member`
    /// to the type the runtime gives it: `TyTemplate::substitute` asks
    /// `RuntimeTypeContext::project`, which selects the rule for `base` and
    /// `iface_args` (associated-type bindings on the interface play no part)
    /// and instantiates that rule's binding for `member`. `None` when no
    /// single rule applies or the binding is not concrete.
    pub(crate) fn reduce_projection(
        &self,
        base: &RealizedTy,
        iface_id: TypeDefId,
        iface_args: &[RealizedTy],
        member: &Name,
    ) -> Option<RealizedTy> {
        let (rule, bound_args) = self.resolve_unique_rule(base, iface_id, iface_args)?;
        let (_, assoc_tmpl) = rule.interface_assoc.iter().find(|(n, _)| n == member)?;
        substitute_template_realized(assoc_tmpl, &bound_args)
    }

    /// Resolve a concrete receiver type's implementation of `method` on
    /// `iface`, checking `rule.methods` first and falling back to the
    /// interface's declared default method.
    pub(crate) fn resolve_method(
        &self,
        concrete: RealizedTy,
        iface: &TyTemplateInterface,
        method: &str,
    ) -> Option<ResolvedMethod> {
        let (rule, bound_args) = self.resolve_rule(&concrete, iface)?;

        if let Some(&(_, func_id)) = rule.methods.iter().find(|(n, _)| n.as_str() == method) {
            let owner_frame = bound_args.into_iter().map(TyTemplate::from).collect();
            return Some(ResolvedMethod {
                func_id,
                owner_frame,
            });
        }

        // Fall back to interface default method (`[Self, interface_args..]`).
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

    /// Resolve the physical class field slot for an interface field access.
    ///
    /// The runtime (`RuntimeTypeContext::resolve_rule_for_field`) reads the
    /// field links of the first rule whose pattern matches the receiver,
    /// whatever the interface arguments and bounds. This takes the rule whose
    /// pattern matches when no other rule's pattern [`may_match`].
    pub(crate) fn resolve_field_slot(
        &self,
        class: &KnownClass,
        iface: &TyTemplateInterface,
        field_index: u32,
        field: &Name,
    ) -> Option<usize> {
        let concrete = RealizedTy::Class(class.class, class.args.clone().into_boxed_slice());
        let mut rule = None;
        for &candidate in self.by_interface.get(&iface.name)? {
            let slots = candidate
                .generic_arity
                .max(candidate.generic_param_bounds.len());
            if match_template(&candidate.for_ty_pattern, &concrete, &mut vec![None; slots]) {
                if rule.is_some() {
                    return None;
                }
                rule = Some(candidate);
            } else if may_match(&candidate.for_ty_pattern, &concrete) {
                return None;
            }
        }
        let rule = rule?;

        // Verify the interface declaration's field_index matches `field` when present.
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

/// Run open-world coherence devirtualization across functions in parallel,
/// reusing a prebuilt [`ImplIndex`]. When `filter` is `Some(mask)`, only
/// functions with `mask[idx] == true` are revisited. Returns which functions
/// changed.
pub(crate) fn devirtualize_funcs(
    index: &ImplIndex<'_>,
    funcs: &mut [(PackageIdx, LocalFunc)],
    filter: Option<&[bool]>,
) -> Vec<bool> {
    funcs
        .par_iter_mut()
        .enumerate()
        .map(|(idx, (_, lf))| {
            if matches!(lf.key, FuncKey::PackageInit) || filter.is_some_and(|mask| !mask[idx]) {
                return false;
            }
            devirtualize_function(index, &mut lf.body)
        })
        .collect()
}

fn devirtualize_function(index: &ImplIndex<'_>, func: &mut MirFunction) -> bool {
    let mut changed = false;
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        let mut preds_cache: Option<Vec<Vec<BlockId>>> = None;
        for block_idx in 0..body.blocks.len() {
            changed |= devirtualize_block(
                index,
                body,
                func.arity,
                BlockId(block_idx),
                &mut preds_cache,
            );
        }
    }
    for lambda in &mut func.lambdas {
        changed |= devirtualize_function(index, lambda);
    }
    changed
}

/// Devirtualize `VirtualFieldAccess` statements and `VirtualCall` terminators
/// in a single block. `preds_cache` is populated lazily once per body when a
/// virtual operation is encountered.
pub(crate) fn devirtualize_block(
    index: &ImplIndex<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
    block: BlockId,
    preds_cache: &mut Option<Vec<Vec<BlockId>>>,
) -> bool {
    let mut changed = false;

    // 1. Virtual field reads -> direct `Place::Field` reads via `field_links`.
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
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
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

    // 2. Virtual method call terminator -> direct `Terminator::Call`.
    if devirtualize_call_terminator(index, body, arity, block, preds_cache).is_some() {
        changed = true;
    }

    changed
}

/// If `block` ends in a `VirtualCall` whose receiver traces to a concrete
/// class matching an `ImplRule` (or interface default), replace the terminator
/// with a direct `Terminator::Call` and return the replaced `VirtualCall`.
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
    let concrete = match trace_concrete_class(body, arity, at, receiver, preds_cache) {
        Some(class) => RealizedTy::Class(class.class, class.args.into_boxed_slice()),
        None => declared_primitive(body, receiver)?,
    };
    let resolved = index.resolve_method(concrete, &iface, &method)?;
    let target_layout = index.func_layout(resolved.func_id)?;

    // Map value arguments into the target function's parameter layout.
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
    let slot_map = layout.map_to(target_layout).ok()?;
    let mut direct_values: Vec<Operand> = slot_map
        .into_iter()
        .map(|slot| match slot {
            Some(i) => values[i].clone(),
            None => Operand::Constant(Constant::OmittedArg),
        })
        .collect();
    if let Some(trace) = trace_arg {
        direct_values.push(trace);
    }

    // Emit `LoadType` statements for the owner frame type arguments.
    let mut new_args: Vec<Operand> =
        Vec::with_capacity(resolved.owner_frame.len() + ntypeargs + direct_values.len());
    for tmpl in &resolved.owner_frame {
        let tmp = Local(body.locals.len());
        body.locals.push(LocalDecl {
            name: None,
            ty: RuntimeTy::Type,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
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

/// Trace `receiver` backward from just before `at` to a concrete class
/// construction (`AggregateKind::Class` with all `type_arg_templates` fully
/// concrete).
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

/// The class `local` is declared to hold, when that type names one class with
/// concrete type arguments. A class has no subclasses, so every value the
/// local holds is an instance of exactly that class: the same fact a class
/// literal gives. A parameter the caller may omit can hold the omitted
/// marker instead, which no method takes.
fn declared_class(local: &LocalDecl) -> Option<KnownClass> {
    if local.maybe_omitted {
        return None;
    }
    let RuntimeTy::Class(class, args) = &local.ty else {
        return None;
    };
    let args = args
        .iter()
        .map(|arg| RealizedTy::try_from(arg.clone()).ok())
        .collect::<Option<_>>()?;
    Some(KnownClass {
        class: *class,
        args,
    })
}

/// The type of `receiver` when it is a local declared `int`, `float`, `bool`
/// or `string`. Such a local holds only values of that type (no primitive
/// type is a subtype of another, and a literal type is a subtype of its own
/// base only), and the runtime gives every such value exactly that type
/// (`value_concrete_ty`: an immediate `int`, `float` or `bool`, or a string
/// of any string layout), so it is the type the runtime dispatches on. A
/// parameter the caller may omit can hold the omitted marker instead.
fn declared_primitive(body: &MirFunctionBody, receiver: &Operand) -> Option<RealizedTy> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = receiver else {
        return None;
    };
    let decl = body.locals.get(local.0)?;
    if decl.maybe_omitted {
        return None;
    }
    match decl.ty {
        RuntimeTy::Int => Some(RealizedTy::Int),
        RuntimeTy::Float => Some(RealizedTy::Float),
        RuntimeTy::Bool => Some(RealizedTy::Bool),
        RuntimeTy::String => Some(RealizedTy::String),
        _ => None,
    }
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

fn trace_along_chain(
    body: &MirFunctionBody,
    preds: &[Vec<BlockId>],
    (mut block, mut end): (BlockId, usize),
    mut local: Local,
) -> Option<KnownClass> {
    let mut visited = vec![block];
    for _ in 0..MAX_TRACE {
        if let Some(class) = declared_class(&body.locals[local.0]) {
            return Some(class);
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

/// If `local` (non-parameter, non-captured) is written in exactly one place in
/// `body` (by a concrete class literal or a copy chain from one), return that
/// concrete class. Handles receivers constructed before a loop.
fn only_class(body: &MirFunctionBody, arity: usize, mut local: Local) -> Option<KnownClass> {
    for _ in 0..MAX_COPIES {
        if let Some(class) = declared_class(&body.locals[local.0]) {
            return Some(class);
        }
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

/// Whether the runtime's pattern match (`RuntimeTypeContext::match_template`)
/// could accept `concrete` for `pattern`. `false` only where it cannot: two
/// classes or enums with different heads, two of the structural kinds below
/// with different shapes, or a pattern and a concrete type of different plain
/// kinds. Anything else (an alias, a union, a literal, a function, an
/// interface, a repeated type parameter) counts as a possible match.
fn may_match(pattern: &TyTemplate, concrete: &RealizedTy) -> bool {
    match (pattern, concrete) {
        (TyTemplate::TypeArgRef(_), _) | (_, RealizedTy::TypeAlias(_)) => true,
        (TyTemplate::Class(p_id, p_args), RealizedTy::Class(c_id, c_args)) => {
            p_id == c_id
                && p_args.len() == c_args.len()
                && p_args
                    .iter()
                    .zip(c_args.iter())
                    .all(|(p, c)| may_match(p, c))
        }
        (TyTemplate::List(p), RealizedTy::List(c)) => may_match(p, c),
        (TyTemplate::Map { key: pk, value: pv }, RealizedTy::Map { key: ck, value: cv }) => {
            may_match(pk, ck) && may_match(pv, cv)
        }
        (TyTemplate::Tuple(ps), RealizedTy::Tuple(cs)) => {
            ps.len() == cs.len() && ps.iter().zip(cs.iter()).all(|(p, c)| may_match(p, c))
        }
        (TyTemplate::Future(pv, pe), RealizedTy::Future(cv, ce)) => {
            may_match(pv, cv) && may_match(pe, ce)
        }
        (TyTemplate::Enum(p_id), RealizedTy::Enum(c_id)) => p_id == c_id,
        (
            TyTemplate::Class(..)
            | TyTemplate::Enum(_)
            | TyTemplate::List(_)
            | TyTemplate::Map { .. }
            | TyTemplate::Tuple(_)
            | TyTemplate::Future(..),
            c,
        ) => !is_plain_kind(c),
        _ => RealizedTy::try_from(pattern.clone()).map_or(true, |ground| {
            ground == *concrete || !(is_plain_kind(&ground) && is_plain_kind(concrete))
        }),
    }
}

/// Kinds the runtime matcher only ever matches against the same kind.
fn is_plain_kind(ty: &RealizedTy) -> bool {
    matches!(
        ty,
        RealizedTy::Null
            | RealizedTy::Bool
            | RealizedTy::Int
            | RealizedTy::Float
            | RealizedTy::String
            | RealizedTy::Uint8Array
            | RealizedTy::Bigint
            | RealizedTy::Class(..)
            | RealizedTy::Enum(_)
            | RealizedTy::List(_)
            | RealizedTy::Map { .. }
            | RealizedTy::Tuple(_)
            | RealizedTy::Future(..)
    )
}

/// Match a `TyTemplate` pattern against a concrete `RealizedTy`, binding
/// `TypeArgRef(slot)` leaves into `bindings`.
fn match_template(
    pattern: &TyTemplate,
    concrete: &RealizedTy,
    bindings: &mut [Option<RealizedTy>],
) -> bool {
    match pattern {
        TyTemplate::TypeArgRef(slot) => {
            let idx = *slot as usize;
            let Some(slot_ref) = bindings.get_mut(idx) else {
                return false;
            };
            match slot_ref {
                Some(existing) => existing == concrete,
                None => {
                    *slot_ref = Some(concrete.clone());
                    true
                }
            }
        }
        TyTemplate::Class(p_id, p_args) => {
            let RealizedTy::Class(c_id, c_args) = concrete else {
                return false;
            };
            p_id == c_id
                && p_args.len() == c_args.len()
                && p_args
                    .iter()
                    .zip(c_args.iter())
                    .all(|(p, c)| match_template(p, c, bindings))
        }
        TyTemplate::List(p_inner) => {
            let RealizedTy::List(c_inner) = concrete else {
                return false;
            };
            match_template(p_inner, c_inner, bindings)
        }
        TyTemplate::Map { key: pk, value: pv } => {
            let RealizedTy::Map { key: ck, value: cv } = concrete else {
                return false;
            };
            match_template(pk, ck, bindings) && match_template(pv, cv, bindings)
        }
        TyTemplate::Tuple(ps) => {
            let RealizedTy::Tuple(cs) = concrete else {
                return false;
            };
            ps.len() == cs.len()
                && ps
                    .iter()
                    .zip(cs.iter())
                    .all(|(p, c)| match_template(p, c, bindings))
        }
        TyTemplate::Union(ps) => {
            let RealizedTy::Union(cs) = concrete else {
                return false;
            };
            ps.len() == cs.len()
                && ps
                    .iter()
                    .zip(cs.iter())
                    .all(|(p, c)| match_template(p, c, bindings))
        }
        TyTemplate::Interface(pn, pa, passoc) => {
            let RealizedTy::Interface(cn, ca, cassoc) = concrete else {
                return false;
            };
            pn == cn
                && pa.len() == ca.len()
                && passoc.len() == cassoc.len()
                && pa
                    .iter()
                    .zip(ca.iter())
                    .all(|(p, c)| match_template(p, c, bindings))
                && passoc
                    .iter()
                    .zip(cassoc.iter())
                    .all(|((pn, pt), (cn, ct))| pn == cn && match_template(pt, ct, bindings))
        }
        TyTemplate::Future(pv, pe) => {
            let RealizedTy::Future(cv, ce) = concrete else {
                return false;
            };
            match_template(pv, cv, bindings) && match_template(pe, ce, bindings)
        }
        TyTemplate::Function {
            params: pp,
            ret: pr,
            throws: pt,
        } => {
            let RealizedTy::Function {
                params: cp,
                ret: cr,
                throws: ct,
            } = concrete
            else {
                return false;
            };
            pp.len() == cp.len()
                && pp.iter().zip(cp.iter()).all(|(p, c)| {
                    p.name == c.name && p.mode == c.mode && match_template(&p.ty, &c.ty, bindings)
                })
                && match_template(pr, cr, bindings)
                && match_template(pt, ct, bindings)
        }
        TyTemplate::AssociatedTypeProjection { .. } => false,
        other => RealizedTy::try_from(other.clone()).is_ok_and(|r| r == *concrete),
    }
}

/// Realize a `TyTemplate` by substituting `TypeArgRef(slot)` from `bindings`.
/// Returns `None` on out-of-range slots or unreduced projections.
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
