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
        BasicBlock, BlockId, BoundFrame, BuiltinKind, CallLayout, CellId, Constant, InlineCallee,
        InlineScope, InlineScopeId, IntrinsicOp, Local, LocalDecl, MirFunction, MirFunctionBody,
        MirFunctionKind, Operand, Place, RealizedTy, RuntimeInterface, RuntimeTy, Rvalue,
        Statement, StatementKind, SyntheticKind, Terminator, TyTemplate, TypeTest,
        inline_scope_chain,
        memory::{
            for_each_statement_template, for_each_statement_template_mut,
            for_each_terminator_template, for_each_terminator_template_mut,
            walk_statement_type_slots, walk_terminator_type_slots,
        },
    },
};
use baml_type::RuntimeFunctionParamTy;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::{
    count_local_defs, count_local_uses, defines,
    devirtualize::{self, ImplIndex},
    for_each_place_in_statement, for_each_place_in_terminator, normalize_runtime_union,
    rewrite_block_ids_in_terminator, rewrite_locals_in_statement, rewrite_locals_in_terminator,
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
    dispatches_on_a_type_parameter: bool,
}

/// Whether `body` invokes a function value (making it a higher-order function
/// eligible for closure-fusing inlining up to [`MAX_HIGHER_ORDER_CALLEE_SIZE`]).
fn calls_a_value(body: &MirFunctionBody) -> bool {
    body.blocks.iter().any(|block| {
        matches!(
            &block.terminator,
            Some(
                Terminator::CallValue { .. }
                    | Terminator::Call {
                        callee: Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_)),
                        ..
                    }
            )
        )
    })
}

/// Whether `body` makes an interface call on a receiver whose declared type
/// is not realized (it mentions a type parameter). Copied into a caller that
/// supplies concrete type arguments, the receiver gets a concrete class type
/// and the call devirtualizes, so such a callee may be as large as a
/// higher-order one.
fn dispatches_on_a_type_parameter(body: &MirFunctionBody) -> bool {
    body.blocks.iter().any(|block| {
        let Some(Terminator::VirtualCall {
            args,
            ntypeargs,
            self_arg,
            ..
        }) = &block.terminator
        else {
            return false;
        };
        let Some(Operand::Copy(Place::Local(receiver)) | Operand::Move(Place::Local(receiver))) =
            args.get(ntypeargs + self_arg)
        else {
            return false;
        };
        RealizedTy::try_from(body.locals[receiver.0].ty.clone()).is_err()
    })
}

/// Read-only inlining environment shared across all parallel workers.
struct InlineContext<'a> {
    meta: Vec<FuncInlineMeta>,
    callees: FxHashMap<FuncId, CalleeSnapshot>,
    impl_index: &'a ImplIndex<'a>,
}

/// Run cross-package parallel inlining across every non-init function in
/// `funcs` (only those set in `filter`, when given), reusing a prebuilt
/// [`ImplIndex`]. Returns a per-function mask of whether inlining modified that
/// function (or any of its lambdas).
pub(crate) fn inline_funcs(
    packages: &[LinkedPackage],
    impl_index: &ImplIndex<'_>,
    funcs: &mut [(PackageIdx, LocalFunc)],
    hotswap: bool,
    filter: Option<&[bool]>,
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
            let (cost, reads_frame_types) = body_cost(&meta, Some(func_id), body)?;
            let higher_order = calls_a_value(body);
            let generic_dispatch = dispatches_on_a_type_parameter(body);
            let eligible_size = cost <= MAX_CALLEE_SIZE
                || (cost <= MAX_HIGHER_ORDER_CALLEE_SIZE && (higher_order || generic_dispatch));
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
                    dispatches_on_a_type_parameter: generic_dispatch,
                },
            ))
        })
        .collect();
    let callees: FxHashMap<FuncId, CalleeSnapshot> = eligible.into_iter().collect();

    let ctx = InlineContext {
        meta,
        callees,
        impl_index,
    };

    // 3. Parallel inlining pass over every function and its lambdas.
    funcs
        .par_iter_mut()
        .enumerate()
        .map(|(idx, (_, lf))| {
            if ctx.meta[idx].is_traced
                || matches!(lf.key, FuncKey::PackageInit)
                || filter.is_some_and(|mask| !mask[idx])
            {
                return false;
            }
            let root_id = FuncId::new(u32::try_from(idx).expect("func index fits u32"));
            let root_callee = InlineCallee::Func(root_id);
            inline_function(&ctx, root_id, &root_callee, &mut lf.body, false)
        })
        .collect()
}

/// Whether `func` participates in tracing (`trace_passthrough`, `body_meta`
/// LLM/ModelInvoke, or a `@trace(...)` declaration hook intrinsic/settings).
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
        let (syn_kind, ordinal) = lambda
            .synthetic
            .unwrap_or((SyntheticKind::Lambda, u32::try_from(idx).unwrap_or(0)));
        let lambda_callee = InlineCallee::synthetic(current_callee.clone(), syn_kind, ordinal);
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
    let mut preds_cache: Option<Vec<Vec<BlockId>>> = None;
    let mut defs_cache: Option<Vec<usize>> = None;

    // Spliced blocks go at the end of the body, so a sweep reaches them after
    // the blocks that use their results. A receiver a splice makes concrete
    // (an iterator a spliced constructor builds, called in the loop header
    // above it) only devirtualizes on the next sweep, which then inlines it.
    let mut spliced = true;
    while spliced {
        spliced = false;
        let mut index = 0usize;
        while index < body.blocks.len() {
            let site = BlockId(index);

            if devirtualize::devirtualize_block(ctx.impl_index, body, arity, site, &mut preds_cache)
            {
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
                && let Some(binding) = bind_arguments(&callee, &body.blocks[index])
                && splice(ctx.impl_index, body, inline_scopes, site, &callee, &binding)
            {
                growth += callee.cost;
                preds_cache = None;
                defs_cache = None;
                spliced = true;
            }

            index += 1;
        }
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
            let type_arguments: Vec<Option<TyTemplate>> = type_args
                .iter()
                .cloned()
                .map(|arg| Some(TyTemplate::from(arg)))
                .collect();
            declared_callee(ctx, *func, type_arguments, || {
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
                Callable::Function(func_id, type_arguments) => {
                    declared_callee(ctx, func_id, type_arguments, || {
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

    (!callee.reads_frame_types || substitutes(ctx.impl_index, callee.body, &callee.frame))
        .then_some(callee)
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
    let frame: Vec<Option<TyTemplate>> = type_arguments;
    let type_args: Vec<Option<RuntimeTy>> = frame
        .iter()
        .map(|opt| {
            let tmpl = opt.as_ref()?;
            let realized = RealizedTy::try_from(tmpl.clone()).ok()?;
            Some(RuntimeTy::from(realized))
        })
        .collect();
    let fits = snap.cost <= MAX_CALLEE_SIZE
        || (snap.cost <= MAX_HIGHER_ORDER_CALLEE_SIZE
            && ((snap.calls_a_value && passes_a_closure())
                || (snap.dispatches_on_a_type_parameter
                    && type_args.len() == snap.type_param_names.len()
                    && type_args.iter().all(Option::is_some))));
    if !fits {
        return None;
    }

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
    let (cost, reads_frame_types) = body_cost(meta, None, body)?;
    if cost > MAX_CALLEE_SIZE || reads_frame_types {
        return None;
    }
    let (syn_kind, ordinal) = lambda.synthetic.unwrap_or((
        SyntheticKind::Lambda,
        u32::try_from(closure.lambda).unwrap_or(0),
    ));
    Some(Callee {
        identity: InlineCallee::synthetic(current_callee.clone(), syn_kind, ordinal),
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

enum Callable {
    Closure(KnownClosure),
    Function(FuncId, Vec<Option<TyTemplate>>),
    BoundMethod(FuncId, Operand),
}

struct KnownClosure {
    lambda: usize,
    cells: Vec<CellId>,
}

fn callable_of(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    mut value: Local,
) -> Option<Callable> {
    let mut steps = vec![(site, body.blocks[site.0].statements.len())];

    for _ in 0..body.locals.len() {
        if defs[value.0] != 1 || value.0 <= arity {
            return None;
        }
        let (at, definition) = body.blocks.iter().find_map(|block| {
            block
                .statements
                .iter()
                .enumerate()
                .find_map(|(idx, stmt)| match &stmt.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: def,
                    } if *local == value => Some(((block.id, idx), def)),
                    _ => None,
                })
        })?;
        steps.push(at);

        if let Some(source) = definition.moved_local() {
            value = source;
            continue;
        }

        match definition {
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                ..
            } => {
                let cells: Vec<CellId> = captures
                    .iter()
                    .map(|cap| match cap {
                        Operand::Copy(place) | Operand::Move(place) => {
                            CellId::try_from(place.clone()).ok()
                        }
                        Operand::Constant(_) => None,
                    })
                    .collect::<Option<_>>()?;
                let captured_locals: Vec<Local> = cells.iter().filter_map(CellId::local).collect();
                if !captured_locals.is_empty()
                    && steps
                        .windows(2)
                        .any(|step| fresh_cell_between(body, step[1], step[0], &captured_locals))
                {
                    return None;
                }
                return Some(Callable::Closure(KnownClosure {
                    lambda: *lambda_idx,
                    cells,
                }));
            }
            Rvalue::Use(Operand::Constant(Constant::Function(func_id))) => {
                return Some(Callable::Function(*func_id, Vec::new()));
            }
            Rvalue::Use(Operand::Constant(Constant::GenericFunction { func, type_args })) => {
                let frame = type_args
                    .iter()
                    .cloned()
                    .map(|arg| Some(TyTemplate::from(arg)))
                    .collect();
                return Some(Callable::Function(*func, frame));
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver:
                    receiver @ (Operand::Copy(Place::Local(bound)) | Operand::Move(Place::Local(bound))),
                frame: BoundFrame::Receiver,
            } => {
                let written = defs[bound.0];
                let unchanged = if bound.0 <= arity {
                    written == 0
                } else {
                    written == 1
                };
                return (unchanged && !body.locals[bound.0].is_captured)
                    .then(|| Callable::BoundMethod(*func, receiver.clone()));
            }
            _ => return None,
        }
    }
    None
}

fn statement_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    matches_stmt: impl Fn(&Statement) -> bool,
) -> bool {
    let has_match = |stmts: &[Statement]| stmts.iter().any(&matches_stmt);

    let (start, end) = (&body.blocks[from.0.0], &body.blocks[to.0.0]);
    if from.0 == to.0 && from.1 < to.1 {
        return has_match(&start.statements[from.1 + 1..to.1]);
    }
    if has_match(&start.statements[from.1 + 1..]) || has_match(&end.statements[..to.1]) {
        return true;
    }

    let successors = |block: &BasicBlock| -> Vec<BlockId> {
        block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind)
            .collect()
    };
    let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); body.blocks.len()];
    for block in &body.blocks {
        for succ in successors(block) {
            preds[succ.0].push(block.id);
        }
    }
    let reach = |seeds: Vec<BlockId>, next: &dyn Fn(BlockId) -> Vec<BlockId>| -> Vec<bool> {
        let mut seen = vec![false; body.blocks.len()];
        let mut pending = seeds;
        while let Some(b) = pending.pop() {
            if b != from.0 && !std::mem::replace(&mut seen[b.0], true) {
                pending.extend(next(b));
            }
        }
        seen
    };
    let after = reach(successors(start), &|b| successors(&body.blocks[b.0]));
    let before = reach(preds[to.0.0].clone(), &|b| preds[b.0].clone());
    body.blocks
        .iter()
        .any(|block| after[block.id.0] && before[block.id.0] && has_match(&block.statements))
}

fn fresh_cell_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    locals: &[Local],
) -> bool {
    statement_between(body, from, to, |stmt| {
        matches!(
            &stmt.kind,
            StatementKind::FreshCell { local, .. } if locals.contains(local)
        )
    })
}

fn bind_type_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    slots: &[u32],
) -> bool {
    if slots.is_empty() {
        return false;
    }
    let matches_bind = |stmt: &Statement| {
        matches!(
            &stmt.kind,
            StatementKind::Intrinsic {
                op: IntrinsicOp::BindType { slot, .. },
                ..
            } if slots.contains(slot)
        )
    };
    if !body
        .blocks
        .iter()
        .any(|block| block.statements.iter().any(&matches_bind))
    {
        return false;
    }
    statement_between(body, from, to, matches_bind)
}

fn type_argument(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    argument: &Operand,
) -> Option<TyTemplate> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = argument else {
        return None;
    };
    if defs[local.0] != 1 || local.0 <= arity {
        return None;
    }
    body.blocks.iter().find_map(|block| {
        block
            .statements
            .iter()
            .enumerate()
            .find_map(|(stmt_idx, stmt)| match &stmt.kind {
                StatementKind::Assign {
                    destination: Place::Local(defined),
                    value: Rvalue::LoadType { template, .. },
                } if defined == local => {
                    let mut slots = Vec::new();
                    template.for_each_type_arg_ref(&mut |slot| {
                        if !slots.contains(&slot) {
                            slots.push(slot);
                        }
                    });
                    let to = (site, body.blocks[site.0].statements.len());
                    (!bind_type_between(body, (block.id, stmt_idx), to, &slots))
                        .then(|| template.clone())
                }
                _ => None,
            })
    })
}

/// `template` as the callee would evaluate it in a frame holding `frame`:
/// frame references replaced, then every associated-type projection whose
/// base and interface arguments became concrete reduced (see
/// [`reduce_projections`]).
fn substitute_template(
    impl_index: &ImplIndex<'_>,
    template: &mut TyTemplate,
    frame: &[Option<TyTemplate>],
) {
    template.replace_type_arg_refs(&mut |slot| {
        frame
            .get(slot as usize)
            .cloned()
            .flatten()
            .unwrap_or(TyTemplate::TypeArgRef(slot))
    });
    reduce_projections(impl_index, template);
}

/// Replace each associated-type projection in `template` whose base and
/// interface arguments are concrete with the type it reduces to. Returns
/// whether no projection is left.
///
/// The replacement is the type the runtime computes when it evaluates the
/// projection (`TyTemplate::substitute` through `RuntimeTypeContext::project`):
/// [`ImplIndex::reduce_projection`] selects the same rule and instantiates the
/// same binding. Inner projections reduce first, as the runtime realizes the
/// base before projecting from it.
fn reduce_projections(impl_index: &ImplIndex<'_>, template: &mut TyTemplate) -> bool {
    match template {
        TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            let mut reduced = reduce_projections(impl_index, base);
            for generic in &mut interface.generics {
                reduced &= reduce_projections(impl_index, generic);
            }
            if !reduced {
                return false;
            }
            let Ok(base) = RealizedTy::try_from((**base).clone()) else {
                return false;
            };
            let Some(args) = interface
                .generics
                .iter()
                .map(|g| RealizedTy::try_from(g.clone()).ok())
                .collect::<Option<Vec<_>>>()
            else {
                return false;
            };
            let Some(ty) = impl_index.reduce_projection(&base, interface.name, &args, member)
            else {
                return false;
            };
            *template = TyTemplate::from(ty);
            true
        }
        TyTemplate::List(inner) => reduce_projections(impl_index, inner),
        TyTemplate::Map { key, value } => {
            reduce_projections(impl_index, key) & reduce_projections(impl_index, value)
        }
        TyTemplate::Future(value, error) => {
            reduce_projections(impl_index, value) & reduce_projections(impl_index, error)
        }
        TyTemplate::Union(members) | TyTemplate::Tuple(members) | TyTemplate::Class(_, members) => {
            members
                .iter_mut()
                .fold(true, |all, m| reduce_projections(impl_index, m) & all)
        }
        TyTemplate::Interface(_, args, assoc) => {
            let args_done = args
                .iter_mut()
                .fold(true, |all, a| reduce_projections(impl_index, a) & all);
            assoc.iter_mut().fold(args_done, |all, (_, t)| {
                reduce_projections(impl_index, t) & all
            })
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            let params_done = params.iter_mut().fold(true, |all, p| {
                reduce_projections(impl_index, &mut p.ty) & all
            });
            params_done
                & reduce_projections(impl_index, ret)
                & reduce_projections(impl_index, throws)
        }
        _ => true,
    }
}

fn tests_a_frame_type(test: &TypeTest) -> bool {
    let mut reads = false;
    if let TypeTest::Template(template) = test {
        template.for_each_type_arg_ref(&mut |_| reads = true);
    }
    reads
}

/// Whether `template` reads the frame only in ways the splice can resolve:
/// every frame slot it names is bound, and every projection reduces once the
/// slots are replaced. A template that does not read the frame is copied as
/// it is.
fn template_substitutes(
    impl_index: &ImplIndex<'_>,
    template: &TyTemplate,
    frame: &[Option<TyTemplate>],
) -> bool {
    let mut reads = false;
    let mut all_bound = true;
    template.for_each_type_arg_ref(&mut |slot| {
        reads = true;
        match frame.get(slot as usize).and_then(Option::as_ref) {
            Some(arg) if !arg.has_projection() => {}
            _ => all_bound = false,
        }
    });
    if !reads {
        return true;
    }
    if !all_bound {
        return false;
    }
    if !template.has_projection() {
        return true;
    }
    let mut replaced = template.clone();
    replaced.replace_type_arg_refs(&mut |slot| {
        frame[slot as usize]
            .clone()
            .expect("every slot the template reads is bound")
    });
    reduce_projections(impl_index, &mut replaced)
}

fn substitutes(
    impl_index: &ImplIndex<'_>,
    body: &MirFunctionBody,
    frame: &[Option<TyTemplate>],
) -> bool {
    for block in &body.blocks {
        for stmt in &block.statements {
            if let StatementKind::Assign {
                value: Rvalue::IsType { test, .. },
                ..
            } = &stmt.kind
                && tests_a_frame_type(test)
            {
                return false;
            }
            if let StatementKind::Assign {
                value:
                    Rvalue::MakeVirtualFunction {
                        self_ty, type_args, ..
                    },
                ..
            } = &stmt.kind
                && !type_args.is_empty()
            {
                let mut reads_frame = false;
                self_ty.for_each_type_arg_ref(&mut |_| reads_frame = true);
                if reads_frame {
                    return false;
                }
            }
            if let StatementKind::Assign {
                value:
                    Rvalue::LoadType {
                        template,
                        scoped_ty: Some(_),
                    },
                ..
            } = &stmt.kind
            {
                let mut replaced = template.clone();
                substitute_template(impl_index, &mut replaced, frame);
                if !replaced.is_fully_concrete() {
                    return false;
                }
            }
            let mut whole = true;
            for_each_statement_template(&stmt.kind, &mut |template| {
                if whole && !template_substitutes(impl_index, template, frame) {
                    whole = false;
                }
            });
            if !whole {
                return false;
            }
        }
        if let Some(term) = &block.terminator {
            if let Terminator::NarrowBind { test, .. } = term
                && tests_a_frame_type(test)
            {
                return false;
            }
            let mut whole = true;
            for_each_terminator_template(term, &mut |template| {
                if whole && !template_substitutes(impl_index, template, frame) {
                    whole = false;
                }
            });
            if !whole {
                return false;
            }
        }
    }

    true
}

fn calls_io_function(meta: &[FuncInlineMeta], term: &Terminator) -> bool {
    let Terminator::Call { callee, .. } = term else {
        return false;
    };
    let func_id = match callee {
        Operand::Constant(Constant::Function(id) | Constant::GenericFunction { func: id, .. }) => {
            *id
        }
        _ => return false,
    };
    meta.get(func_id.as_usize())
        .is_some_and(|m| m.is_io_builtin)
}

fn body_cost(
    meta: &[FuncInlineMeta],
    self_func_id: Option<FuncId>,
    body: &MirFunctionBody,
) -> Option<(usize, bool)> {
    let mut reads_frame_types = false;
    let mut cost = 0usize;

    for block in &body.blocks {
        if block.unwind.is_some()
            || block.handling.is_some()
            || block.landing.is_some()
            || block.shielded
        {
            return None;
        }
        for stmt in &block.statements {
            match &stmt.kind {
                kind if kind.is_hidden_trace_hook() => {}
                StatementKind::Intrinsic { .. } | StatementKind::FreshCell { .. } => return None,
                StatementKind::Assign { value, .. } => {
                    if matches!(
                        value,
                        Rvalue::TraceHookSettings { .. }
                            | Rvalue::CurrentPackage
                            | Rvalue::MakeClosure { .. }
                    ) {
                        return None;
                    }
                }
                StatementKind::Drop(_)
                | StatementKind::VirtualFieldStore { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
            }
            walk_statement_type_slots(&stmt.kind, &mut |_| reads_frame_types = true);
        }

        let term = block.terminator.as_ref()?;
        match term {
            Terminator::Spawn { .. } | Terminator::Await { .. } | Terminator::Rethrow { .. } => {
                return None;
            }
            Terminator::HeapCall { op, .. } if op.may_suspend() => {
                return None;
            }
            t if calls_io_function(meta, t) => return None,
            Terminator::Call {
                has_trace: true, ..
            }
            | Terminator::CallValue {
                has_trace: true, ..
            }
            | Terminator::VirtualCall {
                has_trace: true, ..
            } => return None,
            // Direct self-recursion gains nothing from inlining.
            Terminator::Call {
                callee:
                    Operand::Constant(
                        Constant::Function(id) | Constant::GenericFunction { func: id, .. },
                    ),
                ..
            } if self_func_id == Some(*id) => return None,
            _ => {}
        }
        walk_terminator_type_slots(term, &mut |_| reads_frame_types = true);

        let takes_only = !block.statements.is_empty()
            && block.statements.iter().all(|stmt| {
                matches!(
                    stmt.kind,
                    StatementKind::Assign {
                        value: Rvalue::Take(_),
                        ..
                    }
                )
            });
        if !takes_only {
            let free = block
                .statements
                .iter()
                .filter(|stmt| {
                    matches!(
                        stmt.kind,
                        StatementKind::Assign {
                            value: Rvalue::Narrow(_) | Rvalue::Widen(_),
                            ..
                        }
                    ) || stmt.kind.is_hidden_trace_hook()
                })
                .count();
            cost += block.statements.len() - free + 1;
        }
    }

    Some((cost, reads_frame_types))
}

struct Binding {
    parameters: Vec<Argument>,
}

struct Argument {
    operand: Option<Operand>,
    optional: bool,
}

fn bind_arguments(callee: &Callee<'_>, block: &BasicBlock) -> Option<Binding> {
    let (mut args, mut argument_layout) = match &block.terminator {
        Some(Terminator::Call {
            args, ntypeargs, ..
        }) => {
            if *ntypeargs > args.len() {
                return None;
            }
            (args[*ntypeargs..].to_vec(), None)
        }
        Some(Terminator::CallValue { args, layout, .. }) => (args.clone(), Some(layout.clone())),
        _ => return None,
    };

    if let Some(receiver) = &callee.receiver {
        args.insert(0, receiver.clone());
        if let Some(layout) = &mut argument_layout {
            layout.0.insert(0, None);
        }
    }

    let declared = callee.declared;
    let arity = callee.arity;
    if declared.len() != arity {
        return None;
    }

    let slots: Vec<Option<usize>> = match &argument_layout {
        None => (0..arity).map(Some).collect(),
        Some(layout) => layout.map_to(declared).ok()?,
    };
    if argument_layout.as_ref().map_or(arity, CallLayout::len) != args.len() {
        return None;
    }

    let parameters = slots
        .into_iter()
        .zip(&declared.0)
        .map(|(slot, decl)| Argument {
            operand: slot
                .map(|s| args[s].clone())
                .filter(|op| !matches!(op, Operand::Constant(Constant::OmittedArg))),
            optional: decl.is_some(),
        })
        .collect();

    Some(Binding { parameters })
}

fn splice(
    impl_index: &ImplIndex<'_>,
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
        impl_index,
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
            span: decl.span,
            scope_span: None,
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
                    value: move_into(body, &Place::Local(local), operand.clone()),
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
                    substitute_template(impl_index, template, &callee.frame);
                    if template.is_fully_concrete() {
                        *scoped_ty = None;
                    }
                } else {
                    for_each_statement_template_mut(&mut stmt.kind, &mut |tmpl| {
                        substitute_template(impl_index, tmpl, &callee.frame);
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
                        substitute_template(impl_index, tmpl, &callee.frame);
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
fn move_into(body: &MirFunctionBody, destination: &Place, operand: Operand) -> Rvalue {
    let Place::Local(dest_local) = destination else {
        return Rvalue::Use(operand);
    };
    let dest_ty = &body.locals[dest_local.0].ty;
    match &operand {
        Operand::Copy(Place::Local(src_local)) | Operand::Move(Place::Local(src_local)) => {
            let src_ty = &body.locals[src_local.0].ty;
            if src_ty == dest_ty {
                Rvalue::Use(operand)
            } else if is_widen_conversion(src_ty, dest_ty) {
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

fn is_widen_conversion(from: &RuntimeTy, to: &RuntimeTy) -> bool {
    if matches!(to, RuntimeTy::Unknown) || matches!(from, RuntimeTy::Never) {
        return true;
    }
    if let RuntimeTy::Union(to_members) = to {
        return match from {
            RuntimeTy::Union(from_members) => from_members
                .iter()
                .all(|fm| to_members.iter().any(|tm| tm == fm)),
            other => to_members.iter().any(|tm| tm == other),
        };
    }
    matches!(to, RuntimeTy::Interface(..)) && !matches!(from, RuntimeTy::Unknown)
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
    let resolved: Vec<RuntimeTy> = callee_body
        .locals
        .iter()
        .map(|decl| substitute_runtime_ty(impl_index, &decl.ty, param_names, &args, &mut unbound))
        .collect();
    (!unbound).then_some(resolved)
}

/// Resolve a `ParamTy` to its compacted slot in `param_names` / `args`.
///
/// - Never binds a block-scoped `let type` parameter (`param.is_scoped()`).
/// - Accepts `idx = param.index() as usize` only when `param_names[idx]` matches
///   `param.name()` (protecting against compacted synthetic effect parameters).
/// - Otherwise falls back to name lookup only if `param.name()` appears uniquely
///   in `param_names`.
fn param_slot(
    param: &baml_type::ParamTy,
    param_names: &[String],
    args_len: usize,
) -> Option<usize> {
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

fn substitute_runtime_ty(
    impl_index: &ImplIndex<'_>,
    ty: &RuntimeTy,
    param_names: &[String],
    args: &[Option<RuntimeTy>],
    unbound: &mut bool,
) -> RuntimeTy {
    match ty {
        RuntimeTy::TypeVar(param) => {
            if let Some(slot) = param_slot(param, param_names, args.len())
                && let Some(bound) = &args[slot]
            {
                return bound.clone();
            }
            *unbound = true;
            ty.clone()
        }
        RuntimeTy::List(inner) => RuntimeTy::List(Box::new(substitute_runtime_ty(
            impl_index,
            inner,
            param_names,
            args,
            unbound,
        ))),
        RuntimeTy::Map { key, value } => RuntimeTy::Map {
            key: Box::new(substitute_runtime_ty(
                impl_index,
                key,
                param_names,
                args,
                unbound,
            )),
            value: Box::new(substitute_runtime_ty(
                impl_index,
                value,
                param_names,
                args,
                unbound,
            )),
        },
        RuntimeTy::Union(members) => {
            let substituted: Vec<RuntimeTy> = members
                .iter()
                .map(|m| substitute_runtime_ty(impl_index, m, param_names, args, unbound))
                .collect();
            normalize_runtime_union(substituted)
        }
        RuntimeTy::Tuple(members) => RuntimeTy::Tuple(
            members
                .iter()
                .map(|m| substitute_runtime_ty(impl_index, m, param_names, args, unbound))
                .collect(),
        ),
        RuntimeTy::Class(id, targs) => RuntimeTy::Class(
            *id,
            targs
                .iter()
                .map(|a| substitute_runtime_ty(impl_index, a, param_names, args, unbound))
                .collect(),
        ),
        RuntimeTy::Interface(id, targs, assoc) => RuntimeTy::Interface(
            *id,
            targs
                .iter()
                .map(|a| substitute_runtime_ty(impl_index, a, param_names, args, unbound))
                .collect(),
            assoc
                .iter()
                .map(|(n, t)| {
                    (
                        n.clone(),
                        substitute_runtime_ty(impl_index, t, param_names, args, unbound),
                    )
                })
                .collect(),
        ),
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => RuntimeTy::Function {
            params: params
                .iter()
                .map(|p| RuntimeFunctionParamTy {
                    name: p.name.clone(),
                    ty: substitute_runtime_ty(impl_index, &p.ty, param_names, args, unbound),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(substitute_runtime_ty(
                impl_index,
                ret,
                param_names,
                args,
                unbound,
            )),
            throws: Box::new(substitute_runtime_ty(
                impl_index,
                throws,
                param_names,
                args,
                unbound,
            )),
        },
        RuntimeTy::Future(val, err) => RuntimeTy::Future(
            Box::new(substitute_runtime_ty(
                impl_index,
                val,
                param_names,
                args,
                unbound,
            )),
            Box::new(substitute_runtime_ty(
                impl_index,
                err,
                param_names,
                args,
                unbound,
            )),
        ),
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            let new_base = substitute_runtime_ty(impl_index, base, param_names, args, unbound);
            let new_generics: Vec<RuntimeTy> = interface
                .generics
                .iter()
                .map(|g| substitute_runtime_ty(impl_index, g, param_names, args, unbound))
                .collect();
            let new_assoc: Vec<(baml_base::Name, RuntimeTy)> = interface
                .associated_types
                .iter()
                .map(|(n, t)| {
                    (
                        n.clone(),
                        substitute_runtime_ty(impl_index, t, param_names, args, unbound),
                    )
                })
                .collect();

            // If the substituted base and interface are ground (no TypeVars),
            // attempt to reduce via `impl_index`; if unreducible, bail out so
            // ground projections never leak into caller local declarations.
            if let Ok(realized_base) = RealizedTy::try_from(new_base.clone())
                && let Some(realized_generics) = new_generics
                    .iter()
                    .map(|g| RealizedTy::try_from(g.clone()).ok())
                    .collect::<Option<Vec<_>>>()
            {
                if let Some(reduced) = impl_index.reduce_projection(
                    &realized_base,
                    interface.name,
                    &realized_generics,
                    member,
                ) {
                    return RuntimeTy::from(reduced);
                }
                *unbound = true;
            }

            let new_iface = RuntimeInterface::new(
                interface.name,
                new_generics.into_boxed_slice(),
                new_assoc.into_boxed_slice(),
            );
            RuntimeTy::AssociatedTypeProjection {
                base: Box::new(new_base),
                interface: Box::new(new_iface),
                member: member.clone(),
            }
        }
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Uint8Array
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(_, _)
        | RuntimeTy::Type
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst
        | RuntimeTy::TypeAlias(_)
        | RuntimeTy::Unknown
        | RuntimeTy::Never => ty.clone(),
    }
}

fn read_through_captured_cell(place: &mut Place, cells: &[CellId]) {
    match place {
        Place::Deref(cell) => {
            if let CellId::Capture(idx) = cell {
                *cell = cells[*idx];
            }
        }
        Place::Field { base, .. } | Place::Index { base, .. } => {
            read_through_captured_cell(base, cells);
        }
        Place::Local(_) | Place::Capture(_) => {}
    }
}

fn argument_local(body: &MirFunctionBody, site: BlockId, operand: &Operand) -> Option<Local> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = operand else {
        return None;
    };
    let mut local = *local;
    let statements = &body.blocks[site.0].statements;
    if body.locals[local.0].name.is_none()
        && let Some(def_idx) = statements
            .iter()
            .rposition(|stmt| defines(&stmt.kind, local))
        && let StatementKind::Assign {
            destination: Place::Local(_),
            value:
                Rvalue::Use(Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source))),
        } = &statements[def_idx].kind
        && !statements[def_idx + 1..]
            .iter()
            .any(|stmt| defines(&stmt.kind, *source))
    {
        local = *source;
    }
    (!body.locals[local.0].is_captured).then_some(local)
}
