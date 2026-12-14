//! MIR pattern matchers shared by the backends.
//!
//! - [`match_plain_spawn`] recognizes a modifier-free `spawn { body }` whose
//!   `Plan` object and empty modifier arrays are used nowhere else, so the
//!   backend can spawn the body closure directly instead of allocating the
//!   `Plan`.
//! - [`is_tail_position_call`] decides whether a direct call to a compiled
//!   BAML function is in tail position and may become a tail call. It checks
//!   only backend-independent conditions; a backend adds its own (the native
//!   backend requires that both frames pass every argument in registers
//!   unless the call is self-recursive).

use baml_bcu::{
    LocalTypeDecl,
    mir::{
        AggregateKind, BlockId, Constant, Local, MirFunctionBody, Operand, Place, Rvalue,
        StatementKind, Terminator, TyTemplate,
    },
};
use baml_mir_linker::LinkedMirProgram;

use crate::reach::{CompiledFuncSpec, ReachableSet};

/// A plain `spawn { body }` found by [`match_plain_spawn`].
#[derive(Debug, Clone)]
pub struct PlainSpawnMatch {
    /// The body closure operand stored into the `Plan`.
    pub body_operand: Operand,
    /// `Future<T, E>` template from the `Plan` type arguments, when present.
    pub future_ty_template: Option<TyTemplate>,
    /// Statement indices in the matched block that construct the `Plan` and
    /// its empty modifier arrays. The backend skips them.
    pub skip_stmts: Vec<usize>,
}

/// Detects a modifier-free `spawn { body }` where `Plan.new` was inlined in
/// `bb_idx` as `AggregateKind::Class(Plan, [body, _, [], [], false])` and
/// immediately consumed by `Terminator::Spawn { plan, .. }` with no other
/// references to the `Plan` local (or its empty `[]` array locals) in the function.
pub fn match_plain_spawn(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    body: &MirFunctionBody,
    bb_idx: usize,
) -> Option<PlainSpawnMatch> {
    let mir_bb = &body.blocks[bb_idx];
    let Some(Terminator::Spawn { plan, .. }) = &mir_bb.terminator else {
        return None;
    };
    let plan_local = match plan {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };

    let plan_tid = reach.concurrency_types.plan_class?;
    let (_, td) = program.type_def(plan_tid);
    let LocalTypeDecl::Class(cls) = &td.decl else {
        return None;
    };
    let body_idx = cls.fields.iter().position(|f| f.name.as_str() == "body")?;
    let sem_idx = cls
        .fields
        .iter()
        .position(|f| f.name.as_str() == "semaphores")?;
    let tok_idx = cls
        .fields
        .iter()
        .position(|f| f.name.as_str() == "cancel_tokens")?;
    let root_idx = cls.fields.iter().position(|f| f.name.as_str() == "root")?;

    // Find the `Plan` construction statement in `bb_idx`, ensuring only `Nop`/`Drop`
    // statements follow it so evaluating `body_operand` at terminator time is exact.
    let mut plan_stmt_idx = None;
    for (i, stmt) in mir_bb.statements.iter().enumerate().rev() {
        match &stmt.kind {
            StatementKind::Nop | StatementKind::Drop(_) => {}
            StatementKind::Assign {
                destination: Place::Local(l),
                value:
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class { class, .. },
                        fields,
                    },
            } if *l == plan_local
                && *class == plan_tid
                && fields.len() > body_idx.max(sem_idx).max(tok_idx).max(root_idx) =>
            {
                plan_stmt_idx = Some(i);
                break;
            }
            _ => return None,
        }
    }
    let plan_stmt_idx = plan_stmt_idx?;
    let StatementKind::Assign {
        value:
            Rvalue::Aggregate {
                kind:
                    AggregateKind::Class {
                        type_arg_templates, ..
                    },
                fields,
            },
        ..
    } = &mir_bb.statements[plan_stmt_idx].kind
    else {
        return None;
    };
    let future_ty_template = (type_arg_templates.len() >= 2).then(|| {
        TyTemplate::Future(
            Box::new(type_arg_templates[0].clone()),
            Box::new(type_arg_templates[1].clone()),
        )
    });

    // `plan_local` must be mentioned ONLY by its definition (`plan_stmt_idx`) and
    // by `bb_idx`'s `Terminator::Spawn` (and optionally `Drop(plan_local)`).
    if count_local_non_drop_mentions(body, plan_local) != 2 {
        return None;
    }

    // Verify `root == false`.
    let mut skip_stmts = vec![plan_stmt_idx];
    let is_root_false = match &fields[root_idx] {
        Operand::Constant(Constant::Bool(false)) => true,
        Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl)) => {
            if let Some(s_idx) = find_single_use_bool_false_stmt(body, bb_idx, plan_stmt_idx, *rl) {
                skip_stmts.push(s_idx);
                true
            } else {
                false
            }
        }
        _ => false,
    };
    if !is_root_false {
        return None;
    }

    // Verify `semaphores == []` and `cancel_tokens == []`.
    for arr_op in [&fields[sem_idx], &fields[tok_idx]] {
        let (Operand::Copy(Place::Local(al)) | Operand::Move(Place::Local(al))) = arr_op else {
            return None;
        };
        let arr_stmt_idx = find_single_use_empty_array_stmt(body, bb_idx, plan_stmt_idx, *al)?;
        skip_stmts.push(arr_stmt_idx);
    }

    Some(PlainSpawnMatch {
        body_operand: fields[body_idx].clone(),
        future_ty_template,
        skip_stmts,
    })
}

fn find_single_use_empty_array_stmt(
    body: &MirFunctionBody,
    bb_idx: usize,
    before_stmt: usize,
    target: Local,
) -> Option<usize> {
    if count_local_non_drop_mentions(body, target) != 2 {
        return None;
    }
    let mir_bb = &body.blocks[bb_idx];
    for i in (0..before_stmt).rev() {
        match &mir_bb.statements[i].kind {
            StatementKind::Assign {
                destination: Place::Local(l),
                value:
                    Rvalue::Aggregate {
                        kind: AggregateKind::Array,
                        fields,
                    },
            } if *l == target && fields.is_empty() => return Some(i),
            StatementKind::Assign {
                destination: Place::Local(l),
                value: Rvalue::Array(_, elems),
            } if *l == target && elems.is_empty() => return Some(i),
            _ => {}
        }
    }
    None
}

fn find_single_use_bool_false_stmt(
    body: &MirFunctionBody,
    bb_idx: usize,
    before_stmt: usize,
    target: Local,
) -> Option<usize> {
    if count_local_non_drop_mentions(body, target) != 2 {
        return None;
    }
    let mir_bb = &body.blocks[bb_idx];
    for i in (0..before_stmt).rev() {
        if let StatementKind::Assign {
            destination: Place::Local(l),
            value: Rvalue::Use(Operand::Constant(Constant::Bool(false))),
        } = &mir_bb.statements[i].kind
            && *l == target
        {
            return Some(i);
        }
    }
    None
}

/// Counts the places in `body` that mention `target`, ignoring `Drop`
/// statements.
pub fn count_local_non_drop_mentions(body: &MirFunctionBody, target: Local) -> usize {
    fn count_place(p: &Place, target: Local) -> usize {
        match p {
            Place::Local(l) => usize::from(*l == target),
            Place::Capture(_) => 0,
            Place::Deref(cell) => usize::from(cell.local() == Some(target)),
            Place::Field { base, .. } => count_place(base, target),
            Place::Index { base, index, .. } => {
                count_place(base, target) + usize::from(*index == target)
            }
        }
    }
    fn count_op(op: &Operand, target: Local) -> usize {
        match op {
            Operand::Copy(p) | Operand::Move(p) => count_place(p, target),
            Operand::Constant(_) => 0,
        }
    }
    let mut count = 0usize;
    for bb in &body.blocks {
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Nop | StatementKind::Drop(_) => {}
                StatementKind::FreshCell { local, .. } => {
                    count += usize::from(*local == target);
                }
                StatementKind::StoreGlobal { value, .. } => {
                    count += count_op(value, target);
                }
                StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    count += count_op(receiver, target) + count_op(value, target);
                }
                StatementKind::Intrinsic { args, .. } => {
                    for a in args {
                        count += count_op(a, target);
                    }
                }
                StatementKind::Assign { destination, value } => {
                    count += count_place(destination, target);
                    match value {
                        Rvalue::Use(op)
                        | Rvalue::Narrow(op)
                        | Rvalue::Widen(op)
                        | Rvalue::UnaryOp { operand: op, .. }
                        | Rvalue::Convert { operand: op, .. }
                        | Rvalue::IsType { operand: op, .. }
                        | Rvalue::IsTypeTag { operand: op, .. }
                        | Rvalue::SatisfiesBound { ty: op, .. }
                        | Rvalue::MakeBoundMethod { receiver: op, .. }
                        | Rvalue::MakeVirtualBoundMethod { receiver: op, .. }
                        | Rvalue::VirtualFieldAccess { receiver: op, .. }
                        | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => {
                            count += count_op(op, target);
                        }
                        Rvalue::IsOmitted(p)
                        | Rvalue::Take(p)
                        | Rvalue::Discriminant(p)
                        | Rvalue::TypeTag(p)
                        | Rvalue::Len(p) => {
                            count += count_place(p, target);
                        }
                        Rvalue::BinaryOp { left, right, .. } => {
                            count += count_op(left, target) + count_op(right, target);
                        }
                        Rvalue::ConcatStrings(ops)
                        | Rvalue::Array(_, ops)
                        | Rvalue::Aggregate { fields: ops, .. }
                        | Rvalue::MakeClosure { captures: ops, .. }
                        | Rvalue::MakeVirtualFunction { type_args: ops, .. }
                        | Rvalue::Heap { args: ops, .. } => {
                            for o in ops {
                                count += count_op(o, target);
                            }
                        }
                        Rvalue::Map(_, _, entries) => {
                            for (k, v) in entries {
                                count += count_op(k, target) + count_op(v, target);
                            }
                        }
                        Rvalue::TraceHookSettings { .. }
                        | Rvalue::Uint8Array(_)
                        | Rvalue::MakeGenericFunction { .. }
                        | Rvalue::LoadType { .. }
                        | Rvalue::CurrentPackage => {}
                    }
                }
            }
        }
        if let Some(term) = &bb.terminator {
            match term {
                Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
                Terminator::Branch { condition, .. } => count += count_op(condition, target),
                Terminator::NarrowBind {
                    source,
                    destination,
                    ..
                } => {
                    count += count_op(source, target) + usize::from(*destination == target);
                }
                Terminator::Switch { discriminant, .. } => {
                    count += count_op(discriminant, target);
                }
                Terminator::Throw { value } => count += count_op(value, target),
                Terminator::Rethrow { value, context } => {
                    count += count_op(value, target) + count_op(context, target);
                }
                Terminator::Call {
                    callee,
                    args,
                    destination,
                    ..
                }
                | Terminator::CallValue {
                    callee,
                    args,
                    destination,
                    ..
                } => {
                    count += count_op(callee, target) + count_place(destination, target);
                    for a in args {
                        count += count_op(a, target);
                    }
                }
                Terminator::VirtualCall {
                    args, destination, ..
                } => {
                    count += count_place(destination, target);
                    for a in args {
                        count += count_op(a, target);
                    }
                }
                Terminator::Spawn { plan, future, .. } => {
                    count += count_op(plan, target) + count_place(future, target);
                }
                Terminator::Await {
                    future,
                    destination,
                    ..
                } => {
                    count += count_place(future, target) + count_place(destination, target);
                }
                Terminator::HeapCall {
                    type_args,
                    args,
                    destination,
                    ..
                } => {
                    count += count_place(destination, target);
                    for ta in type_args {
                        count += count_op(ta, target);
                    }
                    for a in args {
                        count += count_op(a, target);
                    }
                }
            }
        }
    }
    count
}

/// Frame state of the calling function that rules out a tail call. These are
/// properties of the lowering, not of MIR, so the backend supplies them.
#[derive(Debug, Clone, Copy, Default)]
pub struct TailCallFrame {
    /// The call block has an unwind handler in this function.
    pub has_unwind_handler: bool,
    /// The function tracks shielded state that must be left on return.
    pub tracks_shield_state: bool,
    /// The function saved a handling context that must be restored on return.
    pub saves_handling_context: bool,
}

/// Returns `true` when a direct call from `caller` to `callee` in `body`,
/// writing `destination` and continuing at `target`, can be lowered to a tail
/// call as far as backend-independent rules go: no frame state to unwind, the
/// same return ABI, `_0` not captured, and the continuation only returns the
/// call's result.
///
/// Backends add their own conditions. The native backend also requires that a
/// call between two different functions pass every argument in registers.
pub fn is_tail_position_call(
    body: &MirFunctionBody,
    caller: &CompiledFuncSpec,
    callee: &CompiledFuncSpec,
    destination: &Place,
    target: BlockId,
    frame: TailCallFrame,
) -> bool {
    if frame.has_unwind_handler
        || frame.tracks_shield_state
        || frame.saves_handling_context
        || callee.ret_abi != caller.ret_abi
        || body.locals.is_empty()
        || body.locals[0].is_captured
    {
        return false;
    }
    match destination {
        Place::Local(Local(0)) => block_trivially_returns(body, target),
        Place::Local(tmp) if !body.locals[tmp.0].is_captured => {
            block_copies_to_ret_and_returns(body, target, *tmp)
        }
        _ => false,
    }
}

/// Returns `true` if `bb_id` reaches `Return` through at most eight `Goto`s
/// over blocks that hold only `Nop` and `Drop` statements and no unwind edge.
pub fn block_trivially_returns(body: &MirFunctionBody, mut bb_id: BlockId) -> bool {
    for _ in 0..8 {
        let bb = &body.blocks[bb_id.0];
        if bb.unwind.is_some()
            || !bb
                .statements
                .iter()
                .all(|s| matches!(s.kind, StatementKind::Nop | StatementKind::Drop(_)))
        {
            return false;
        }
        match bb.terminator {
            Some(Terminator::Return) => return true,
            Some(Terminator::Goto { target }) => bb_id = target,
            _ => return false,
        }
    }
    false
}

/// Returns `true` if `bb_id` copies `src` into `_0` (and does nothing else
/// besides `Nop` and `Drop`) and then returns, directly or through
/// [`block_trivially_returns`].
pub fn block_copies_to_ret_and_returns(body: &MirFunctionBody, bb_id: BlockId, src: Local) -> bool {
    let bb = &body.blocks[bb_id.0];
    if bb.unwind.is_some() {
        return false;
    }
    let mut copied = false;
    for stmt in &bb.statements {
        match &stmt.kind {
            StatementKind::Nop | StatementKind::Drop(_) => {}
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))),
            } if !copied && *l == src => {
                copied = true;
            }
            _ => return false,
        }
    }
    if !copied {
        return false;
    }
    match bb.terminator {
        Some(Terminator::Return) => true,
        Some(Terminator::Goto { target }) => block_trivially_returns(body, target),
        _ => false,
    }
}
