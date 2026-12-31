//! Cross-package parallel MIR inlining over a [`LinkedMirProgram`].
//!
//! Pre-computes compact per-function metadata and snapshots **only** eligible
//! inlineable callee bodies into a read-only `FxHashMap<FuncId, CalleeSnapshot>`
//! so every function (and its nested lambdas) can be inlined in parallel via
//! `rayon::par_iter_mut()` with zero data races, zero wasted cloning of large
//! functions/builtins, and 100% deterministic output.
//!
//! Because every symbol ID (`TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`) in
//! [`LinkedMirProgram`] is already global, splicing a callee from any package
//! (including stdlib) requires zero symbol-table remapping — only offsetting
//! `Local`, `BlockId`, `InlineScopeId`, and substituting `TypeArgRef` templates
//! when specialized.

use baml_bcu::{
    FuncId, FuncKey, LocalFunc,
    mir::{
        BlockId, BuiltinKind, CallLayout, CellId, Constant, InlineCallee, InlineScope,
        InlineScopeId, IntrinsicOp, Local, LocalDecl, MirFunction, MirFunctionBody,
        MirFunctionKind, Operand, Place, RealizedTy, RuntimeTy, Rvalue, Statement, StatementKind,
        Terminator, TyTemplate, inline_scope_chain,
        memory::{for_each_statement_template_mut, for_each_terminator_template_mut},
        passes::inline::{
            Argument, Binding, Callable, KnownClosure, argument_local, bind_arguments, body_cost,
            callable_of, called_function, calls_a_value, loaded_type, read_through_captured_cell,
            substitute, substitutes,
        },
    },
};
use baml_type::{ParamTy, Ty, normalize::TypeContext};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::{
    count_local_defs, count_local_uses,
    devirtualize::{self, ImplIndex},
    for_each_place_in_statement, for_each_place_in_terminator, rewrite_block_ids_in_terminator,
    rewrite_locals_in_statement, rewrite_locals_in_terminator,
    scalar_replace::LinkedTypeEnv,
    substitute_and_reduce,
};
use crate::types::{LinkedPackage, PackageIdx, PackageKind};

/// The largest callee copied into a caller, in statements plus terminators.
pub const MAX_CALLEE_SIZE: usize = 24;

/// The largest higher-order callee (one that calls a function value) copied
/// into a caller when the call site passes an inlineable closure.
pub(crate) const MAX_HIGHER_ORDER_CALLEE_SIZE: usize = 96;

/// Maximum inline nesting depth.
pub const MAX_DEPTH: usize = 4;

/// Maximum statement+terminator growth allowed per caller body.
pub const MAX_GROWTH: usize = 400;

/// Compact per-function metadata precomputed in parallel before inlining.
struct FuncInlineMeta {
    is_io_builtin: bool,
    is_traced: bool,
}

/// Immutable snapshot of one eligible inlineable callee body (only built for
/// functions that actually qualify as inline or higher-order callees).
struct CalleeSnapshot {
    body: MirFunctionBody,
    inline_scopes: Vec<InlineScope>,
    arity: usize,
    layout: CallLayout,
    type_param_names: Vec<String>,
    cost: usize,
    reads_frame_types: bool,
    calls_a_value: bool,
}

/// Read-only inlining environment shared across all parallel workers.
struct InlineContext<'a> {
    meta: Vec<FuncInlineMeta>,
    callees: FxHashMap<FuncId, CalleeSnapshot>,
    types: &'a LinkedTypeEnv<'a>,
}

/// Run cross-package parallel inlining across every non-init function in
/// `funcs`, over the types of `types`. Returns a per-function mask of
/// whether inlining modified that function (or any of its lambdas).
pub(crate) fn inline_funcs(
    packages: &[LinkedPackage],
    types: &LinkedTypeEnv<'_>,
    funcs: &mut [(PackageIdx, LocalFunc)],
    hotswap: bool,
    active_funcs: Option<&[bool]>,
) -> Vec<bool> {
    // 1. Parallel pre-pass: extract compact metadata for every function.
    let meta: Vec<FuncInlineMeta> = funcs
        .par_iter()
        .map(|(_, lf)| {
            let mir = &lf.body;
            FuncInlineMeta {
                is_io_builtin: match &mir.kind {
                    MirFunctionKind::Builtin {
                        kind: BuiltinKind::Io,
                        ..
                    } => true,
                    MirFunctionKind::Bytecode(body) => body.blocks.iter().any(|bb| {
                        matches!(
                            bb.terminator,
                            Some(Terminator::HeapCall { op, .. }) if op.may_suspend()
                        )
                    }),
                    MirFunctionKind::Builtin { .. } => false,
                },
                is_traced: is_traced(mir),
            }
        })
        .collect();

    // 2. Parallel snapshot pass: clone ONLY eligible inlineable callee bodies.
    let eligible: Vec<(FuncId, CalleeSnapshot)> = funcs
        .par_iter()
        .enumerate()
        .filter_map(|(idx, (pkg_idx, lf))| {
            if active_funcs.is_some_and(|mask| !mask.get(idx).copied().unwrap_or(false)) {
                return None;
            }
            let func_id = FuncId::new(u32::try_from(idx).expect("func index fits u32"));
            // What a declared hook does is in the body, which `body_cost` reads.
            if lf.body.trace_passthrough
                || lf.body.body_meta.is_some()
                || matches!(lf.key, FuncKey::PackageInit)
            {
                return None;
            }
            // With hot swapping on, a save can replace any ordinary (user)
            // function, so only language/stdlib package bodies may be copied
            // into callers.
            if hotswap && !matches!(packages[pkg_idx.as_usize()].kind, PackageKind::Language(_)) {
                return None;
            }
            let mir = &lf.body;
            let MirFunctionKind::Bytecode(body) = &mir.kind else {
                return None;
            };
            if !mir.lambdas.is_empty() || body.locals.iter().any(|l| l.is_captured) {
                return None;
            }
            let (cost, reads_frame_types) = callee_cost(&meta, Some(func_id), body)?;
            let higher_order = calls_a_value(body);
            let eligible_size =
                cost <= MAX_CALLEE_SIZE || (cost <= MAX_HIGHER_ORDER_CALLEE_SIZE && higher_order);
            if !eligible_size {
                return None;
            }
            let type_param_names = mir
                .signature
                .as_ref()
                .map_or_else(Vec::new, |sig| sig.type_param_names.clone());
            Some((
                func_id,
                CalleeSnapshot {
                    body: body.clone(),
                    inline_scopes: mir.inline_scopes.clone(),
                    arity: mir.arity,
                    layout: mir.layout.clone(),
                    type_param_names,
                    cost,
                    reads_frame_types,
                    calls_a_value: higher_order,
                },
            ))
        })
        .collect();
    let callees: FxHashMap<FuncId, CalleeSnapshot> = eligible.into_iter().collect();

    let ctx = InlineContext {
        meta,
        callees,
        types,
    };

    // 3. Parallel inlining pass over every function and its lambdas.
    funcs
        .par_iter_mut()
        .enumerate()
        .map(|(idx, (_, lf))| {
            if active_funcs.is_some_and(|mask| !mask.get(idx).copied().unwrap_or(false)) {
                return false;
            }
            if ctx.meta[idx].is_traced || matches!(lf.key, FuncKey::PackageInit) {
                return false;
            }
            let root_id = FuncId::new(u32::try_from(idx).expect("func index fits u32"));
            let root_callee = InlineCallee::Func(root_id);
            inline_function(&ctx, root_id, &root_callee, &mut lf.body, false)
        })
        .collect()
}

/// Whether `func` participates in tracing (`trace_passthrough`, `body_meta`
/// `ModelInvoke`, or a `@trace(...)` declaration hook intrinsic/settings).
fn is_traced(func: &MirFunction) -> bool {
    if func.trace_passthrough || func.has_trace_hook || func.body_meta.is_some() {
        return true;
    }
    if let MirFunctionKind::Bytecode(body) = &func.kind {
        for block in &body.blocks {
            for stmt in &block.statements {
                match &stmt.kind {
                    StatementKind::Intrinsic {
                        op: IntrinsicOp::ApplyTraceHook | IntrinsicOp::BuiltinTraceHook(_),
                        ..
                    }
                    | StatementKind::Assign {
                        value: Rvalue::TraceHookSettings { .. },
                        ..
                    } => return true,
                    _ => {}
                }
            }
        }
    }
    false
}

fn inline_function(
    ctx: &InlineContext<'_>,
    root_id: FuncId,
    current_callee: &InlineCallee,
    function: &mut MirFunction,
    check_traced: bool,
) -> bool {
    if check_traced && is_traced(function) {
        return false;
    }

    let mut changed = false;
    let MirFunction {
        kind,
        lambdas,
        arity,
        inline_scopes,
        ..
    } = function;

    if let MirFunctionKind::Bytecode(body) = kind {
        changed |= inline_body(
            ctx,
            root_id,
            current_callee,
            body,
            inline_scopes,
            *arity,
            lambdas,
        );
    }

    for (idx, lambda) in lambdas.iter_mut().enumerate() {
        let lambda_callee = current_callee.child(idx, lambda);
        changed |= inline_function(ctx, root_id, &lambda_callee, lambda, true);
    }

    changed
}

fn inline_body(
    ctx: &InlineContext<'_>,
    root_id: FuncId,
    current_callee: &InlineCallee,
    body: &mut MirFunctionBody,
    inline_scopes: &mut Vec<InlineScope>,
    arity: usize,
    lambdas: &[MirFunction],
) -> bool {
    let mut growth = 0usize;
    let mut index = 0usize;
    let mut preds_cache: Option<Vec<Vec<BlockId>>> = None;
    let mut defs_cache: Option<Vec<usize>> = None;

    while index < body.blocks.len() {
        let site = BlockId(index);

        // Newly spliced blocks may expose concrete virtual dispatches;
        // devirtualize them here so they can be inlined in the same pass.
        if devirtualize::devirtualize_block(
            ctx.types.impl_index,
            body,
            arity,
            site,
            &mut preds_cache,
        ) {
            defs_cache = None;
        }

        if let Some(callee) = callee_of(
            ctx,
            root_id,
            current_callee,
            body,
            inline_scopes,
            arity,
            site,
            lambdas,
            &mut defs_cache,
        ) && growth + callee.cost <= MAX_GROWTH
            && let Some(binding) = bind_arguments(
                callee.receiver.as_ref(),
                callee.declared,
                callee.arity,
                &body.blocks[index],
            )
            && splice(ctx.types, body, inline_scopes, site, &callee, &binding)
        {
            growth += callee.cost;
            preds_cache = None;
            defs_cache = None;
        }

        index += 1;
    }
    growth > 0
}

struct Callee<'a> {
    identity: InlineCallee,
    body: &'a MirFunctionBody,
    inline_scopes: &'a [InlineScope],
    arity: usize,
    declared: &'a CallLayout,
    /// Concrete templates for the callee's frame slots.
    frame: Vec<Option<TyTemplate>>,
    /// Callee generic parameter names (from `signature.type_param_names`), or
    /// `None` for a closure (which shares its caller's type variables).
    type_param_names: Option<&'a [String]>,
    /// Concrete `RuntimeTy` for each callee frame slot, parallel to `frame`.
    type_args: Vec<Option<RuntimeTy>>,
    reads_frame_types: bool,
    /// For a closure, the caller cell backing each capture index.
    cells: Vec<CellId>,
    /// For a bound method, the receiver prepended ahead of the call's args.
    receiver: Option<Operand>,
    cost: usize,
}

#[allow(clippy::too_many_arguments)]
fn callee_of<'a>(
    ctx: &'a InlineContext<'_>,
    root_id: FuncId,
    current_callee: &InlineCallee,
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    arity: usize,
    site: BlockId,
    lambdas: &'a [MirFunction],
    defs_cache: &mut Option<Vec<usize>>,
) -> Option<Callee<'a>> {
    let block = &body.blocks[site.0];
    let (callee_op, args, ntypeargs) = match &block.terminator {
        Some(Terminator::Call {
            has_trace: false,
            callee,
            args,
            ntypeargs,
            ..
        }) => (callee, args.as_slice(), *ntypeargs),
        Some(Terminator::CallValue {
            has_trace: false,
            callee,
            args,
            ..
        }) => (callee, args.as_slice(), 0),
        _ => return None,
    };

    if ntypeargs > args.len() {
        return None;
    }

    let callee = match callee_op {
        Operand::Constant(Constant::Function(func_id)) => {
            let type_arguments: Vec<Option<TyTemplate>> = if ntypeargs == 0 {
                Vec::new()
            } else {
                let defs = defs_cache.get_or_insert_with(|| count_local_defs(body));
                args[..ntypeargs]
                    .iter()
                    .map(|arg| type_argument(body, defs, arity, site, arg))
                    .collect()
            };
            let passed = &args[ntypeargs..];
            declared_callee(ctx, *func_id, type_arguments, || {
                let defs = defs_cache.get_or_insert_with(|| count_local_defs(body));
                passes_a_closure_to_inline(
                    &ctx.meta,
                    current_callee,
                    body,
                    defs,
                    arity,
                    site,
                    lambdas,
                    passed,
                )
            })?
        }
        Operand::Constant(Constant::GenericFunction { func, type_args }) if ntypeargs == 0 => {
            declared_callee(ctx, *func, concrete_frame(type_args), || {
                let defs = defs_cache.get_or_insert_with(|| count_local_defs(body));
                passes_a_closure_to_inline(
                    &ctx.meta,
                    current_callee,
                    body,
                    defs,
                    arity,
                    site,
                    lambdas,
                    args,
                )
            })?
        }
        Operand::Copy(Place::Local(value)) | Operand::Move(Place::Local(value))
            if ntypeargs == 0 =>
        {
            let defs = defs_cache.get_or_insert_with(|| count_local_defs(body));
            match callable_of(body, defs, arity, site, *value)? {
                Callable::Closure(closure) => {
                    let lambda = lambdas.get(closure.lambda)?;
                    closure_callee(&ctx.meta, current_callee, lambda, closure)?
                }
                Callable::Function(func_id, type_args) => {
                    declared_callee(ctx, func_id, concrete_frame(&type_args), || {
                        passes_a_closure_to_inline(
                            &ctx.meta,
                            current_callee,
                            body,
                            defs,
                            arity,
                            site,
                            lambdas,
                            args,
                        )
                    })?
                }
                Callable::BoundMethod(func_id, receiver) => {
                    let mut c = declared_callee(ctx, func_id, Vec::new(), || false)?;
                    c.receiver = Some(receiver);
                    c
                }
            }
        }
        _ => return None,
    };

    // Recursion guard & inline depth / size limits.
    let chain = || {
        block
            .inline
            .into_iter()
            .flat_map(|id| inline_scope_chain(inline_scopes, id))
    };
    let calls_root = callee.identity == InlineCallee::Func(root_id);
    if calls_root
        || callee.identity == *current_callee
        || chain().any(|scope| scope.callee == callee.identity)
        || chain().count() >= MAX_DEPTH
    {
        return None;
    }

    (!callee.reads_frame_types || substitutes(callee.body, &callee.frame)).then_some(callee)
}

fn concrete_frame(type_args: &[RealizedTy]) -> Vec<Option<TyTemplate>> {
    type_args
        .iter()
        .cloned()
        .map(|arg| Some(TyTemplate::from(arg)))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn passes_a_closure_to_inline(
    meta: &[FuncInlineMeta],
    current_callee: &InlineCallee,
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    lambdas: &[MirFunction],
    passed: &[Operand],
) -> bool {
    passed.iter().any(|arg| {
        let (Operand::Copy(Place::Local(value)) | Operand::Move(Place::Local(value))) = arg else {
            return false;
        };
        let Some(Callable::Closure(closure)) = callable_of(body, defs, arity, site, *value) else {
            return false;
        };
        let Some(lambda) = lambdas.get(closure.lambda) else {
            return false;
        };
        closure_callee(meta, current_callee, lambda, closure).is_some()
    })
}

fn declared_callee<'a>(
    ctx: &'a InlineContext<'_>,
    func_id: FuncId,
    type_arguments: Vec<Option<TyTemplate>>,
    passes_a_closure: impl FnOnce() -> bool,
) -> Option<Callee<'a>> {
    let snap = ctx.callees.get(&func_id)?;
    let fits = snap.cost <= MAX_CALLEE_SIZE
        || (snap.cost <= MAX_HIGHER_ORDER_CALLEE_SIZE && snap.calls_a_value && passes_a_closure());
    if !fits {
        return None;
    }

    let frame: Vec<Option<TyTemplate>> = type_arguments;
    let type_args: Vec<Option<RuntimeTy>> = frame
        .iter()
        .map(|opt| {
            let tmpl = opt.as_ref()?;
            let realized = RealizedTy::try_from(tmpl.clone()).ok()?;
            Some(absorb_into_unknown(&RuntimeTy::from(realized)))
        })
        .collect();

    Some(Callee {
        identity: InlineCallee::Func(func_id),
        body: &snap.body,
        inline_scopes: &snap.inline_scopes,
        arity: snap.arity,
        declared: &snap.layout,
        frame,
        type_param_names: Some(&snap.type_param_names),
        type_args,
        reads_frame_types: snap.reads_frame_types,
        cells: Vec::new(),
        receiver: None,
        cost: snap.cost,
    })
}

fn closure_callee<'a>(
    meta: &[FuncInlineMeta],
    current_callee: &InlineCallee,
    lambda: &'a MirFunction,
    closure: KnownClosure,
) -> Option<Callee<'a>> {
    if is_traced(lambda) {
        return None;
    }
    let MirFunctionKind::Bytecode(body) = &lambda.kind else {
        return None;
    };
    if !lambda.lambdas.is_empty() || body.locals.iter().any(|l| l.is_captured) {
        return None;
    }
    let (cost, reads_frame_types) = callee_cost(meta, None, body)?;
    if cost > MAX_CALLEE_SIZE || reads_frame_types {
        return None;
    }
    Some(Callee {
        identity: current_callee.child(closure.lambda, lambda),
        body,
        inline_scopes: &lambda.inline_scopes,
        arity: lambda.arity,
        declared: &lambda.layout,
        frame: Vec::new(),
        type_param_names: None,
        type_args: Vec::new(),
        reads_frame_types,
        cells: closure.cells,
        receiver: None,
        cost,
    })
}

fn calls_io_function(meta: &[FuncInlineMeta], terminator: &Terminator) -> bool {
    called_function(terminator)
        .and_then(|func_id| meta.get(func_id.as_usize()))
        .is_some_and(|m| m.is_io_builtin)
}

/// The template over the caller's frame a call passes in `argument`.
fn type_argument(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    argument: &Operand,
) -> Option<TyTemplate> {
    let loaded = loaded_type(body, defs, arity, site, argument)?;
    loaded.holds_at_call.then(|| loaded.template.clone())
}

/// [`body_cost`] of `self_func_id`'s body, or of a lambda's for `None`.
fn callee_cost(
    meta: &[FuncInlineMeta],
    self_func_id: Option<FuncId>,
    body: &MirFunctionBody,
) -> Option<(usize, bool)> {
    body_cost(body, |terminator| {
        calls_io_function(meta, terminator)
            || self_func_id.is_some() && called_function(terminator) == self_func_id
    })
}

fn splice(
    types: &LinkedTypeEnv<'_>,
    body: &mut MirFunctionBody,
    inline_scopes: &mut Vec<InlineScope>,
    site: BlockId,
    callee: &Callee<'_>,
    binding: &Binding,
) -> bool {
    let callee_body = callee.body;
    let call_block = &body.blocks[site.0];
    let Some(
        Terminator::Call {
            destination,
            target,
            ..
        }
        | Terminator::CallValue {
            destination,
            target,
            ..
        },
    ) = call_block.terminator.clone()
    else {
        return false;
    };
    let call_span = call_block.terminator_span;
    let (unwind, handling, shielded) =
        (call_block.unwind, call_block.handling, call_block.shielded);
    let parent_inline = call_block.inline;

    // Resolve callee local types in the caller's type space before mutating anything.
    let Some(local_types) = resolve_callee_local_types(
        types.impl_index,
        body,
        callee_body,
        callee.type_param_names,
        &callee.type_args,
        binding
            .parameters
            .first()
            .and_then(|arg| arg.operand.as_ref()),
    ) else {
        return false;
    };

    let callee_defs = count_local_defs(callee_body);

    // Allocate the inline scope for this call site (and any nested scopes if
    // the callee itself already carried inline scopes).
    let scope_id =
        InlineScopeId::new(u32::try_from(inline_scopes.len()).expect("inline_scopes fit u32"));
    inline_scopes.push(InlineScope {
        callee: callee.identity.clone(),
        call_span,
        parent: parent_inline,
    });
    let nested_scope_offset = u32::try_from(inline_scopes.len()).expect("inline_scopes fit u32");
    for nested in callee.inline_scopes {
        inline_scopes.push(InlineScope {
            callee: nested.callee.clone(),
            call_span: nested.call_span,
            parent: Some(match nested.parent {
                Some(p) => InlineScopeId::new(nested_scope_offset + p.0),
                None => scope_id,
            }),
        });
    }

    // Allocate caller locals for callee locals (aliasing immutable parameters
    // directly when their types match).
    let mut local_map: Vec<Option<Local>> = Vec::with_capacity(callee_body.locals.len());
    let mut binds: Vec<Statement> = Vec::new();
    for (index, decl) in callee_body.locals.iter().enumerate() {
        let param = index.checked_sub(1).and_then(|p| binding.parameters.get(p));
        if let Some(Argument {
            operand: Some(operand),
            optional: false,
        }) = param
            && callee_defs[index] == 0
            && let Some(source) = argument_local(body, site, operand)
            && body.locals[source.0].ty == local_types[index]
        {
            local_map.push(Some(source));
            continue;
        }

        let local = Local(body.locals.len());
        body.locals.push(LocalDecl {
            name: if index == 0 { None } else { decl.name.clone() },
            ty: local_types[index].clone(),
            is_captured: decl.is_captured,
            maybe_omitted: false,
            checked_unknown: matches!(local_types[index], RuntimeTy::Unknown)
                && (decl.checked_unknown || index == 0 || !matches!(decl.ty, RuntimeTy::Unknown)),
        });
        local_map.push(Some(local));

        if let Some(Argument {
            operand: Some(operand),
            ..
        }) = param
        {
            binds.push(Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(local),
                    value: move_into(types, body, &Place::Local(local), operand.clone()),
                },
                span: call_span,
            });
        }
    }

    let return_is_read = count_local_uses(callee_body)[0] > 0;
    if let Place::Local(dest_local) = &destination
        && unwind.is_none()
        && !return_is_read
        && !body.locals[dest_local.0].is_captured
        && body.locals[dest_local.0].ty == local_types[0]
        && !local_map[1..].contains(&Some(*dest_local))
    {
        local_map[0] = Some(*dest_local);
    }
    let return_local = local_map[0].expect("return local is mapped");
    let returns_in_place = destination == Place::Local(return_local);

    let base = body.blocks.len();
    let block_map: Vec<Option<BlockId>> = (0..callee_body.blocks.len())
        .map(|i| Some(BlockId(base + i)))
        .collect();

    for source in &callee_body.blocks {
        let mut block = source.clone();
        block.id = BlockId(base + source.id.0);
        block.unwind = unwind;
        block.handling = handling;
        block.shielded = shielded;
        block.inline = Some(match source.inline {
            Some(inner) => InlineScopeId::new(nested_scope_offset + inner.0),
            None => scope_id,
        });
        block
            .statements
            .retain(|stmt| !stmt.kind.is_hidden_trace_hook());

        for stmt in &mut block.statements {
            if let StatementKind::Assign { value, .. } = &mut stmt.kind {
                match value {
                    Rvalue::IsOmitted(Place::Local(parameter)) => {
                        let omitted = parameter
                            .0
                            .checked_sub(1)
                            .and_then(|idx| binding.parameters.get(idx))
                            .is_none_or(|arg| arg.operand.is_none());
                        *value = Rvalue::Use(Operand::Constant(Constant::Bool(omitted)));
                    }
                    Rvalue::Take(place) => {
                        *value = Rvalue::Use(Operand::Copy(place.clone()));
                    }
                    _ => {}
                }
            }
            rewrite_locals_in_statement(stmt, &local_map);
            if !callee.cells.is_empty() {
                for_each_place_in_statement(stmt, &mut |place| {
                    read_through_captured_cell(place, &callee.cells);
                });
            }
            if callee.reads_frame_types {
                if let StatementKind::Assign {
                    value:
                        Rvalue::LoadType {
                            template,
                            scoped_ty,
                        },
                    ..
                } = &mut stmt.kind
                {
                    substitute(template, &callee.frame);
                    if template.is_fully_concrete() {
                        *scoped_ty = None;
                    }
                } else {
                    for_each_statement_template_mut(&mut stmt.kind, &mut |tmpl| {
                        substitute(tmpl, &callee.frame);
                    });
                }
            }
        }

        match block.terminator.as_mut() {
            Some(Terminator::Return) => {
                if !returns_in_place {
                    block.statements.push(Statement {
                        kind: StatementKind::Assign {
                            destination: destination.clone(),
                            value: move_into(
                                types,
                                body,
                                &destination,
                                Operand::Copy(Place::Local(return_local)),
                            ),
                        },
                        span: source.terminator_span,
                    });
                }
                block.terminator = Some(Terminator::Goto { target });
            }
            Some(term) => {
                if callee.reads_frame_types {
                    for_each_terminator_template_mut(term, &mut |tmpl| {
                        substitute(tmpl, &callee.frame);
                    });
                }
                rewrite_locals_in_terminator(term, &local_map);
                if !callee.cells.is_empty() {
                    for_each_place_in_terminator(term, &mut |place| {
                        read_through_captured_cell(place, &callee.cells);
                    });
                }
                rewrite_block_ids_in_terminator(term, &block_map);
                if let Terminator::Call { unwind: edge, .. }
                | Terminator::CallValue { unwind: edge, .. }
                | Terminator::VirtualCall { unwind: edge, .. }
                | Terminator::Await { unwind: edge, .. }
                | Terminator::HeapCall { unwind: edge, .. } = term
                {
                    *edge = unwind;
                }
            }
            None => {}
        }

        body.blocks.push(block);
    }

    let call_block = &mut body.blocks[site.0];
    call_block.statements.extend(binds);
    call_block.terminator = Some(Terminator::Goto {
        target: BlockId(base + callee_body.entry.0),
    });
    true
}

/// Choose `Use`, `Widen`, or `Narrow` when copying `operand` into
/// `destination`, preserving `Rule::RetypingCopy` whenever source and
/// destination local types differ.
fn move_into(
    types: &LinkedTypeEnv<'_>,
    body: &MirFunctionBody,
    destination: &Place,
    operand: Operand,
) -> Rvalue {
    let Place::Local(dest_local) = destination else {
        return Rvalue::Use(operand);
    };
    let dest_ty = &body.locals[dest_local.0].ty;
    match &operand {
        Operand::Copy(Place::Local(src_local)) | Operand::Move(Place::Local(src_local)) => {
            let src_ty = &body.locals[src_local.0].ty;
            if src_ty == dest_ty {
                Rvalue::Use(operand)
            } else if is_widen_conversion(types, src_ty, dest_ty) {
                Rvalue::Widen(operand)
            } else {
                Rvalue::Narrow(operand)
            }
        }
        Operand::Constant(constant) => {
            if constant_needs_widen(constant, dest_ty) {
                Rvalue::Widen(operand)
            } else {
                Rvalue::Use(operand)
            }
        }
        Operand::Copy(_) | Operand::Move(_) => Rvalue::Use(operand),
    }
}

/// Whether every `from` is a `to`, so that moving one shows nothing new of it.
///
/// The elements of a list and a map count here as those of a value that is only
/// read, though the checker lets no `int[]` be an `(int | null)[]`: the spread
/// in `[...ints]` passes one as the other to be copied out of.
fn is_widen_conversion(types: &LinkedTypeEnv<'_>, from: &RuntimeTy, to: &RuntimeTy) -> bool {
    let elements_widen =
        |from: &RuntimeTy, to: &RuntimeTy| from == to || is_widen_conversion(types, from, to);
    match (from, to) {
        (_, RuntimeTy::Unknown) | (RuntimeTy::Never, _) => true,
        // The checker lets an `unknown` flow into any type.
        (RuntimeTy::Unknown, _) => false,
        (_, RuntimeTy::Interface(..)) => true,
        (RuntimeTy::List(from), RuntimeTy::List(to)) => elements_widen(from, to),
        (
            RuntimeTy::Map {
                key: from_key,
                value: from_value,
            },
            RuntimeTy::Map { key, value },
        ) => elements_widen(from_key, key) && elements_widen(from_value, value),
        _ => types.is_subtype(&Ty::from(from), &Ty::from(to)),
    }
}

/// `ty` with each union that has an `unknown` member as the `unknown` it is.
/// The other unions keep the order they are written in.
fn absorb_into_unknown(ty: &RuntimeTy) -> RuntimeTy {
    match ty.map_children(&mut absorb_into_unknown) {
        RuntimeTy::Union(members) if members.contains(&RuntimeTy::Unknown) => RuntimeTy::Unknown,
        other => other,
    }
}

fn constant_needs_widen(constant: &Constant, dest_ty: &RuntimeTy) -> bool {
    if matches!(dest_ty, RuntimeTy::Unknown | RuntimeTy::Interface(..)) {
        return true;
    }
    let exact = match constant {
        Constant::Int(_) => matches!(dest_ty, RuntimeTy::Int | RuntimeTy::Literal(..)),
        Constant::Bigint(_) => matches!(dest_ty, RuntimeTy::Bigint | RuntimeTy::Literal(..)),
        Constant::Float(_) => matches!(dest_ty, RuntimeTy::Float | RuntimeTy::Literal(..)),
        Constant::String(_) => matches!(dest_ty, RuntimeTy::String | RuntimeTy::Literal(..)),
        Constant::Bool(_) => matches!(dest_ty, RuntimeTy::Bool | RuntimeTy::Literal(..)),
        Constant::Null => matches!(dest_ty, RuntimeTy::Null),
        Constant::EnumVariant { enum_ref, .. } => matches!(
            dest_ty,
            RuntimeTy::Enum(e) | RuntimeTy::EnumVariant(e, _) if e == enum_ref
        ),
        Constant::OmittedArg
        | Constant::Function(_)
        | Constant::GlobalItem(_)
        | Constant::GlobalInitializer(_)
        | Constant::GenericFunction { .. } => return false,
    };
    !exact
}

fn resolve_callee_local_types(
    impl_index: &ImplIndex<'_>,
    caller_body: &MirFunctionBody,
    callee_body: &MirFunctionBody,
    type_param_names: Option<&[String]>,
    initial_type_args: &[Option<RuntimeTy>],
    first_argument: Option<&Operand>,
) -> Option<Vec<RuntimeTy>> {
    let Some(param_names) = type_param_names else {
        // Closure: shares caller's type variables directly.
        return Some(callee_body.locals.iter().map(|l| l.ty.clone()).collect());
    };

    let mut args = initial_type_args.to_vec();
    args.resize(param_names.len(), None);

    // Infer unbound generic parameters from `self`'s actual type when calling a method.
    if let Some(receiver_decl) = callee_body.locals.get(1)
        && receiver_decl
            .name
            .as_ref()
            .is_some_and(|n| n.as_str() == "self")
        && let Some(Operand::Copy(Place::Local(passed)) | Operand::Move(Place::Local(passed))) =
            first_argument
    {
        let actual_ty = &caller_body.locals[passed.0].ty;
        bind_type_params(&receiver_decl.ty, actual_ty, param_names, &mut args);
    }

    let mut unbound = false;
    let mut bind = |param: &ParamTy| {
        let bound = param_slot(param, param_names, args.len()).and_then(|slot| args[slot].clone());
        unbound |= bound.is_none();
        bound
    };
    let resolved: Option<Vec<RuntimeTy>> = callee_body
        .locals
        .iter()
        .map(|decl| substitute_and_reduce(impl_index, &decl.ty, &mut bind))
        .collect();
    resolved.filter(|_| !unbound)
}

/// Resolve a `ParamTy` to its compacted slot in `param_names` / `args`.
///
/// - Never binds a block-scoped `let type` parameter (`param.is_scoped()`).
/// - Accepts `idx = param.index() as usize` only when `param_names[idx]` matches
///   `param.name()` (protecting against compacted synthetic effect parameters).
/// - Otherwise falls back to name lookup only if `param.name()` appears uniquely
///   in `param_names`.
fn param_slot(param: &ParamTy, param_names: &[String], args_len: usize) -> Option<usize> {
    if param.is_scoped() {
        return None;
    }
    let idx = param.index() as usize;
    if idx < args_len
        && param_names
            .get(idx)
            .is_some_and(|n| n == param.name().as_str())
    {
        return Some(idx);
    }
    let mut matches = param_names
        .iter()
        .enumerate()
        .filter(|(_, name)| name.as_str() == param.name().as_str());
    let (only_pos, _) = matches.next()?;
    if matches.next().is_some() || only_pos >= args_len {
        return None;
    }
    Some(only_pos)
}

fn bind_type_params(
    declared: &RuntimeTy,
    actual: &RuntimeTy,
    param_names: &[String],
    args: &mut [Option<RuntimeTy>],
) {
    match (declared, actual) {
        (RuntimeTy::TypeVar(param), actual) => {
            if let Some(slot) = param_slot(param, param_names, args.len())
                && args[slot].is_none()
            {
                args[slot] = Some(actual.clone());
            }
        }
        (RuntimeTy::Class(dc, da), RuntimeTy::Class(ac, aa))
            if dc == ac && da.len() == aa.len() =>
        {
            for (d, a) in da.iter().zip(aa.iter()) {
                bind_type_params(d, a, param_names, args);
            }
        }
        (RuntimeTy::List(d), RuntimeTy::List(a)) => bind_type_params(d, a, param_names, args),
        (RuntimeTy::Map { key: dk, value: dv }, RuntimeTy::Map { key: ak, value: av }) => {
            bind_type_params(dk, ak, param_names, args);
            bind_type_params(dv, av, param_names, args);
        }
        (RuntimeTy::Tuple(ds), RuntimeTy::Tuple(as_)) if ds.len() == as_.len() => {
            for (d, a) in ds.iter().zip(as_.iter()) {
                bind_type_params(d, a, param_names, args);
            }
        }
        (RuntimeTy::Future(dv, de), RuntimeTy::Future(av, ae)) => {
            bind_type_params(dv, av, param_names, args);
            bind_type_params(de, ae, param_names, args);
        }
        _ => {}
    }
}
