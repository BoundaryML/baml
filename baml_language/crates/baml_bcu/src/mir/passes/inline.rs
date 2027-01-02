//! What the inliners need to know about a callee's body and a call site
//! without a symbol lookup: what a called local holds, what a body costs to
//! copy, and how arguments and types line up.
//!
//! Which functions may be copied, and the copy itself, stay with each inliner:
//! the compiler sees one package, the linker the whole program.

use std::{convert::Infallible, ops::ControlFlow};

use super::defines;
use crate::{
    FuncId,
    mir::{
        AllocHeapOp, BasicBlock, BlockId, BoundFrame, CallHeapOp, CallLayout, CellId, Constant,
        FallibleHeapOp, InlineHeapOp, IntrinsicOp, Local, MirFunctionBody, Operand, Place,
        PureHeapOp, RealizedTy, RuntimeTy, Rvalue, Statement, StatementKind, Terminator,
        TyTemplate, TypeTest,
        memory::{
            for_each_statement_template, for_each_terminator_template, walk_statement_type_slots,
            walk_terminator_type_slots,
        },
        visit::{MirVisitor, PlaceUse},
    },
};

/// Whether `body` calls any function value (making it a higher-order function
/// that can fuse with an inlineable closure argument).
pub fn calls_a_value(body: &MirFunctionBody) -> bool {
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

/// What a local is known to hold at a call through it.
pub enum Callable {
    Closure(KnownClosure),
    /// A declared function, with the type arguments the value carries.
    Function(FuncId, Vec<RealizedTy>),
    /// A method bound to a receiver.
    BoundMethod(FuncId, Operand),
}

/// A closure a local is known to hold at a call.
pub struct KnownClosure {
    /// The lambda it was made from, as `MakeClosure` numbers it.
    pub lambda: usize,
    /// The cell behind each capture.
    pub cells: Vec<CellId>,
}

/// What `value` holds at the call ending `site`, when it can only be one
/// thing: `value`'s one definition, or the one definition of the local it
/// was copied from, is a function constant, a method bound to a receiver
/// that is not written again, or a `MakeClosure` each of whose captured
/// locals still has, at the call, the cell the closure captured.
///
/// A captured local gets a new cell where its binding is created
/// (`FreshCell`), once per loop iteration for a binding inside a loop. The
/// closure keeps the cell it was made with. So no `FreshCell` of a captured
/// local may run between the `MakeClosure` and the call: not after the
/// `MakeClosure` up to each copy that carries the closure on, and not after
/// that copy up to the next one or the call.
///
/// `defs` counts each local's definitions
/// ([`count_local_defs`](super::count_local_defs)).
/// Find the unique non-null assignment to `Place::Deref(CellId::Local(cell))`
/// in `body`, ensuring that no other write or `FreshCell(cell)` can execute
/// between that assignment and `use_at` (including across loop back-edges).
fn unique_cell_write_reaching(
    body: &MirFunctionBody,
    cell: Local,
    use_at: (BlockId, usize),
) -> Option<((BlockId, usize), &Rvalue)> {
    let mut found: Option<((BlockId, usize), &Rvalue)> = None;
    for block in &body.blocks {
        for (index, stmt) in block.statements.iter().enumerate() {
            if let StatementKind::Assign {
                destination: Place::Deref(CellId::Local(local)),
                value,
            } = &stmt.kind
                && *local == cell
                && !matches!(value, Rvalue::Use(Operand::Constant(Constant::Null)))
            {
                if found.is_some() {
                    return None;
                }
                found = Some(((block.id, index), value));
            }
        }
    }
    let (write_at, value) = found?;
    let overwrites_cell = |stmt: &Statement| match &stmt.kind {
        StatementKind::FreshCell { local, .. } => *local == cell,
        StatementKind::Assign {
            destination: Place::Deref(CellId::Local(local)) | Place::Local(local),
            ..
        } => *local == cell,
        _ => false,
    };
    if statement_between(body, write_at, use_at, overwrites_cell) {
        return None;
    }
    Some((write_at, value))
}

/// Trace a single-def `SlotRef` chain back to a `SlotRefNewCell(cell)` whose
/// underlying cell has a single non-null write reaching `load_at` and never
/// escapes through any `SlotRefStore`, call, closure, or aggregate.
fn unmutated_slot_ref_cell(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    start: Local,
    load_at: (BlockId, usize),
) -> Option<((BlockId, usize), Local)> {
    let mut chain = Vec::new();
    let mut cur = start;
    let (new_cell_at, cell) = 'find_cell: {
        for _ in 0..body.locals.len() {
            if cur.0 <= arity || defs[cur.0] != 1 || chain.contains(&cur) {
                return None;
            }
            chain.push(cur);
            let (at, def) = body.blocks.iter().find_map(|block| {
                block
                    .statements
                    .iter()
                    .enumerate()
                    .find_map(|(index, statement)| match &statement.kind {
                        StatementKind::Assign {
                            destination: Place::Local(local),
                            value: definition,
                        } if *local == cur => Some(((block.id, index), definition)),
                        _ => None,
                    })
            })?;
            if let Some(src) = def.moved_local() {
                cur = src;
                continue;
            }
            if let Rvalue::Heap {
                op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                args,
            } = def
                && let [Operand::Copy(Place::Local(cell)) | Operand::Move(Place::Local(cell))] =
                    args.as_slice()
            {
                break 'find_cell (at, *cell);
            }
            return None;
        }
        return None;
    };

    if cell.0 <= arity {
        return None;
    }

    // Verify no local in `chain` escapes or is passed to `SlotRefStore`, and
    // `cell` is only referenced bare by its single `SlotRefNewCell` (plus any
    // `FreshCell` setup before the write).
    let mut cell_slot_ref_uses = 0usize;
    for block in &body.blocks {
        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::FreshCell { local, .. } if *local == cell => continue,
                StatementKind::Assign {
                    destination: Place::Local(dst),
                    value,
                } if chain.contains(dst) => {
                    if let Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                        args,
                    } = value
                        && matches!(
                            args.as_slice(),
                            [Operand::Copy(Place::Local(c)) | Operand::Move(Place::Local(c))]
                                if *c == cell
                        )
                    {
                        cell_slot_ref_uses += 1;
                        continue;
                    }
                    if value.moved_local().is_some_and(|src| chain.contains(&src)) {
                        continue;
                    }
                    return None;
                }
                _ => {
                    let mut bad = false;
                    crate::mir::visit::MirVisitor::visit_statement_kind(
                        &mut CheckSlotRefUse {
                            chain: &chain,
                            cell,
                            bad: &mut bad,
                        },
                        &stmt.kind,
                    );
                    if bad {
                        return None;
                    }
                }
            }
        }
        if let Some(term) = &block.terminator {
            if let Terminator::HeapCall {
                op: CallHeapOp::Fallible(FallibleHeapOp::SlotRefLoad),
                args,
                ..
            } = term
                && matches!(
                    args.as_slice(),
                    [Operand::Copy(Place::Local(sr)) | Operand::Move(Place::Local(sr))]
                        if chain.contains(sr)
                )
            {
                continue;
            }
            let mut bad = false;
            crate::mir::visit::MirVisitor::visit_terminator(
                &mut CheckSlotRefUse {
                    chain: &chain,
                    cell,
                    bad: &mut bad,
                },
                term,
            );
            if bad {
                return None;
            }
        }
    }

    if cell_slot_ref_uses != 1 {
        return None;
    }

    let (write_at, _) = unique_cell_write_reaching(body, cell, new_cell_at)?;
    // Also ensure nothing re-initializes the cell between `write_at` and `load_at`.
    let _ = unique_cell_write_reaching(body, cell, load_at)?;
    Some((write_at, cell))
}

struct CheckSlotRefUse<'a> {
    chain: &'a [Local],
    cell: Local,
    bad: &'a mut bool,
}

impl<'m> MirVisitor<'m> for CheckSlotRefUse<'_> {
    fn visit_place(&mut self, place: &'m Place, _use: PlaceUse) -> ControlFlow<Infallible> {
        match place {
            Place::Local(local) if self.chain.contains(local) || *local == self.cell => {
                *self.bad = true;
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// If `local` is a `SlotRefNewCell(cell)` argument whose cell is assigned a
/// known closure, return that closure. Used only as an inlining heuristic
/// before the callee is spliced in.
pub fn slot_ref_arg_callable(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    sr: Local,
) -> Option<Callable> {
    if sr.0 <= arity || defs[sr.0] != 1 {
        return None;
    }
    let (new_cell_at, cell) = body.blocks.iter().find_map(|block| {
        block
            .statements
            .iter()
            .enumerate()
            .find_map(|(index, stmt)| match &stmt.kind {
                StatementKind::Assign {
                    destination: Place::Local(local),
                    value:
                        Rvalue::Heap {
                            op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                            args,
                        },
                } if *local == sr => match args.as_slice() {
                    [Operand::Copy(Place::Local(cell)) | Operand::Move(Place::Local(cell))] => {
                        Some(((block.id, index), *cell))
                    }
                    _ => None,
                },
                _ => None,
            })
    })?;
    if cell.0 <= arity {
        return None;
    }
    let (at, def) = unique_cell_write_reaching(body, cell, new_cell_at)?;
    if let Some(src) = def.moved_local() {
        return callable_of(body, defs, arity, at.0, src);
    }
    callable_from_rvalue(
        body,
        defs,
        arity,
        &[(site, body.blocks[site.0].statements.len()), at],
        def,
    )
}

fn callable_from_rvalue(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    steps: &[(BlockId, usize)],
    definition: &Rvalue,
) -> Option<Callable> {
    match definition {
        Rvalue::MakeClosure {
            lambda_idx,
            captures,
            ..
        } => {
            let cells = captures
                .iter()
                .map(|capture| match capture {
                    Operand::Copy(place) | Operand::Move(place) => {
                        CellId::try_from(place.clone()).ok()
                    }
                    Operand::Constant(_) => None,
                })
                .collect::<Option<Vec<_>>>()?;
            let captured: Vec<Local> = cells.iter().filter_map(CellId::local).collect();
            if !captured.is_empty()
                && steps
                    .windows(2)
                    .any(|step| fresh_cell_between(body, step[1], step[0], &captured))
            {
                return None;
            }
            Some(Callable::Closure(KnownClosure {
                lambda: *lambda_idx,
                cells,
            }))
        }
        Rvalue::Use(Operand::Constant(Constant::Function(func_id)))
        | Rvalue::Widen(Operand::Constant(Constant::Function(func_id)))
        | Rvalue::Narrow(Operand::Constant(Constant::Function(func_id))) => {
            Some(Callable::Function(*func_id, Vec::new()))
        }
        Rvalue::Use(Operand::Constant(Constant::GenericFunction { func, type_args }))
        | Rvalue::Widen(Operand::Constant(Constant::GenericFunction { func, type_args }))
        | Rvalue::Narrow(Operand::Constant(Constant::GenericFunction { func, type_args })) => {
            Some(Callable::Function(*func, type_args.clone()))
        }
        // The method's frame is the receiver's class arguments, which
        // are not written here: a body that reads them keeps its call.
        Rvalue::MakeBoundMethod {
            func,
            receiver:
                receiver @ (Operand::Copy(Place::Local(bound)) | Operand::Move(Place::Local(bound))),
            frame: BoundFrame::Receiver,
        } => {
            // The value was bound to what the receiver's local held
            // then, so the local must hold it still: a parameter never
            // written, or a local written once.
            let written = defs[bound.0];
            let unchanged = if bound.0 <= arity {
                written == 0
            } else {
                written == 1
            };
            (unchanged && !body.locals[bound.0].is_captured)
                .then(|| Callable::BoundMethod(*func, receiver.clone()))
        }
        _ => None,
    }
}

/// Whether `statement` is a pure borrow-tag update on `target` (`target =
/// mark_borrowed(target)` or `target = copy tmp` where `tmp =
/// mark_borrowed(target)`).
fn is_self_borrow_tag_update(
    body: &MirFunctionBody,
    defs: &[usize],
    target: Local,
    stmt: &Statement,
) -> bool {
    let StatementKind::Assign {
        destination: Place::Local(dst),
        value,
    } = &stmt.kind
    else {
        return false;
    };
    if *dst != target {
        return false;
    }
    let is_tag_of_target = |rv: &Rvalue| {
        matches!(
            rv,
            Rvalue::Heap {
                op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed | PureHeapOp::ClearBorrowed),
                args,
            } if matches!(
                args.as_slice(),
                [Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))] if *src == target
            )
        )
    };
    if is_tag_of_target(value) {
        return true;
    }
    if let Some(tmp) = value.moved_local()
        && defs[tmp.0] == 1
    {
        return body.blocks.iter().any(|block| {
            block.statements.iter().any(|s| {
                matches!(
                    &s.kind,
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: rv,
                    } if *local == tmp && is_tag_of_target(rv)
                )
            })
        });
    }
    false
}

/// The closure, function, or bound method `value` holds at `site`, if it
/// reaches `site` from one creation without being overwritten or having a
/// captured local reboxed in between.
///
/// `defs` counts each local's definitions
/// ([`count_local_defs`](super::count_local_defs)).
pub fn callable_of(
    body: &MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    mut value: Local,
) -> Option<Callable> {
    // Where the closure is at each step, from the call back to where it was
    // made.
    let mut steps = vec![(site, body.blocks[site.0].statements.len())];
    // A copy chain cannot be longer than the body has locals.
    for _ in 0..body.locals.len() {
        // A parameter also holds what the caller passed.
        if value.0 <= arity {
            return None;
        }
        let self_tag_updates = if defs[value.0] > 1 {
            body.blocks
                .iter()
                .flat_map(|block| &block.statements)
                .filter(|stmt| is_self_borrow_tag_update(body, defs, value, stmt))
                .count()
        } else {
            0
        };
        if defs[value.0] != 1 + self_tag_updates {
            return None;
        }
        let found = body.blocks.iter().find_map(|block| {
            block
                .statements
                .iter()
                .enumerate()
                .find_map(|(index, statement)| match &statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: definition,
                    } if *local == value
                        && !is_self_borrow_tag_update(body, defs, value, statement) =>
                    {
                        Some(((block.id, index), definition))
                    }
                    _ => None,
                })
        });
        let (at, definition) = if let Some(pair) = found {
            pair
        } else {
            // Also see through `slot_ref_load(sr)` when `sr` points to a
            // single-def local cell that is never mutated through any SlotRef.
            let (load_at, sr) = body.blocks.iter().find_map(|block| {
                if let Some(Terminator::HeapCall {
                    op: CallHeapOp::Fallible(FallibleHeapOp::SlotRefLoad),
                    args,
                    destination: Place::Local(local),
                    ..
                }) = &block.terminator
                    && *local == value
                    && let [Operand::Copy(Place::Local(sr)) | Operand::Move(Place::Local(sr))] =
                        args.as_slice()
                {
                    Some(((block.id, block.statements.len()), *sr))
                } else {
                    None
                }
            })?;
            steps.push(load_at);
            let (write_at, cell) = unmutated_slot_ref_cell(body, defs, arity, sr, load_at)?;
            let def = match &body.blocks[write_at.0.0].statements[write_at.1].kind {
                StatementKind::Assign {
                    destination: Place::Deref(CellId::Local(local)),
                    value: def,
                } if *local == cell => def,
                _ => return None,
            };
            (write_at, def)
        };
        steps.push(at);
        // A change of type or borrow tag moves the same closure.
        if let Some(source) = definition.moved_local() {
            value = source;
            continue;
        }
        if let Rvalue::Heap {
            op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed | PureHeapOp::ClearBorrowed),
            args,
        } = definition
            && let [Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source))] =
                args.as_slice()
        {
            value = *source;
            continue;
        }
        return callable_from_rvalue(body, defs, arity, &steps, definition);
    }
    None
}

/// Whether some path from just after statement `from` to just before
/// statement `to` (a block and a statement index; the block's length for
/// its terminator) runs a statement matching `matches_stmt`, without running
/// `from` again: a path that does has a newer `from` to start at.
///
/// A path may enter `from`'s block again and still not run `from`: a
/// statement ahead of it throws, and the path leaves by the block's handler.
fn statement_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    matches_stmt: impl Fn(&Statement) -> bool,
) -> bool {
    let any_match = |statements: &[Statement]| statements.iter().any(&matches_stmt);
    let (start, end) = (&body.blocks[from.0.0], &body.blocks[to.0.0]);
    if from.0 == to.0 && from.1 < to.1 {
        return any_match(&start.statements[from.1 + 1..to.1]);
    }
    let after_from = (from.1 + 1).min(start.statements.len());
    if any_match(&start.statements[after_from..]) || any_match(&end.statements[..to.1]) {
        return true;
    }
    // A throw or panic anywhere in a block continues at its handler.
    let successors = |block: &BasicBlock| {
        block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind)
            .collect::<Vec<_>>()
    };
    let mut predecessors: Vec<Vec<BlockId>> = vec![Vec::new(); body.blocks.len()];
    for block in &body.blocks {
        for successor in successors(block) {
            predecessors[successor.0].push(block.id);
        }
    }
    let reach = |seeds: Vec<BlockId>, next: &dyn Fn(BlockId) -> Vec<BlockId>| {
        let mut seen = vec![false; body.blocks.len()];
        let mut pending = seeds;
        while let Some(block) = pending.pop() {
            if block != from.0 && !std::mem::replace(&mut seen[block.0], true) {
                pending.extend(next(block));
            }
        }
        seen
    };
    let after = reach(successors(start), &|block| {
        successors(&body.blocks[block.0])
    });
    let backward = |seeds: Vec<BlockId>| reach(seeds, &|block| predecessors[block.0].clone());
    let before = backward(predecessors[to.0.0].clone());
    if body
        .blocks
        .iter()
        .any(|block| after[block.id.0] && before[block.id.0] && any_match(&block.statements))
    {
        return true;
    }
    // The path that enters `from`'s block again and throws ahead of `from`.
    let handler_reaches_to = from.1 > 0
        && start
            .unwind
            .is_some_and(|handler| handler == to.0 || before[handler.0]);
    if !handler_reaches_to {
        return false;
    }
    let entered_again = successors(start).contains(&from.0)
        || predecessors[from.0.0]
            .iter()
            .any(|predecessor| after[predecessor.0]);
    if !entered_again {
        return false;
    }
    let before_entering_again = backward(predecessors[from.0.0].clone());
    any_match(&start.statements[..from.1])
        || body.blocks.iter().any(|block| {
            after[block.id.0] && before_entering_again[block.id.0] && any_match(&block.statements)
        })
}

fn fresh_cell_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    locals: &[Local],
) -> bool {
    statement_between(body, from, to, |statement| {
        matches!(
            &statement.kind,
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
    let matches_bind = |statement: &Statement| {
        matches!(
            &statement.kind,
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

/// The `LoadType` a call's type argument reads.
pub struct LoadedType<'a> {
    pub template: &'a TyTemplate,
    pub scoped_ty: Option<&'a RuntimeTy>,
    /// Whether `template` still means the same at the call: none of the frame
    /// slots it reads is rebound on the way there.
    pub holds_at_call: bool,
}

/// The type the call ending `site` passes in `argument`, when the call site
/// says: the operand is a local whose one definition loads a type.
pub fn loaded_type<'a>(
    body: &'a MirFunctionBody,
    defs: &[usize],
    arity: usize,
    site: BlockId,
    argument: &Operand,
) -> Option<LoadedType<'a>> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = argument else {
        return None;
    };
    // A parameter also holds what the caller passed.
    if local.0 <= arity || defs[local.0] != 1 {
        return None;
    }
    body.blocks.iter().find_map(|block| {
        block
            .statements
            .iter()
            .enumerate()
            .find_map(|(index, statement)| match &statement.kind {
                StatementKind::Assign {
                    destination: Place::Local(defined),
                    value:
                        Rvalue::LoadType {
                            template,
                            scoped_ty,
                        },
                } if defined == local => {
                    let mut slots = Vec::new();
                    template.for_each_type_arg_ref(&mut |slot| {
                        if !slots.contains(&slot) {
                            slots.push(slot);
                        }
                    });
                    let to = (site, body.blocks[site.0].statements.len());
                    Some(LoadedType {
                        template,
                        scoped_ty: scoped_ty.as_deref(),
                        holds_at_call: !bind_type_between(body, (block.id, index), to, &slots),
                    })
                }
                _ => None,
            })
    })
}

/// Rewrite the templates of a copied statement or terminator to read `frame`
/// where they read the callee's frame.
pub fn substitute(template: &mut TyTemplate, frame: &[Option<TyTemplate>]) {
    template.replace_type_arg_refs(&mut |slot| {
        frame
            .get(slot as usize)
            .cloned()
            .flatten()
            .unwrap_or(TyTemplate::TypeArgRef(slot))
    });
}

/// Whether every template of `body` that reads the callee's frame can be
/// rewritten into a valid template over the caller's frame once `frame` is put
/// in its place. Every referenced callee slot must be filled by `frame` (so no
/// callee slot leaks into the caller), and no unreduced associated-type
/// projection may appear in a substituted template.
pub fn substitutes(body: &MirFunctionBody, frame: &[Option<TyTemplate>]) -> bool {
    let mut whole = true;
    let mut check = |template: &TyTemplate| {
        let mut reads = false;
        let mut all_bound = true;
        template.for_each_type_arg_ref(&mut |slot| {
            reads = true;
            match frame.get(slot as usize).and_then(Option::as_ref) {
                Some(arg) if !arg.has_projection() => {}
                _ => all_bound = false,
            }
        });
        if reads {
            whole &= all_bound && !template.has_projection();
        }
    };
    for block in &body.blocks {
        for statement in &block.statements {
            if let StatementKind::Assign {
                value: Rvalue::IsType { test, .. },
                ..
            } = &statement.kind
                && tests_a_frame_type(test)
            {
                return false;
            }
            // A type-keyed reference keyed on a frame type is named once the
            // frame is known (`crate::dispatch`), which needs the method's own
            // type arguments as templates; held as operands they are not, so
            // the call is kept.
            if let StatementKind::Assign {
                value:
                    Rvalue::MakeVirtualFunction {
                        self_ty, type_args, ..
                    },
                ..
            } = &statement.kind
                && !type_args.is_empty()
            {
                let mut reads_frame = false;
                self_ty.for_each_type_arg_ref(&mut |_| reads_frame = true);
                if reads_frame {
                    return false;
                }
            }
            // A callee `LoadType` carrying a scoped symbolic type may only be
            // copied when substitution makes its template fully concrete (so
            // `scoped_ty` can be dropped instead of leaking callee type vars).
            if let StatementKind::Assign {
                value:
                    Rvalue::LoadType {
                        template,
                        scoped_ty: Some(_),
                    },
                ..
            } = &statement.kind
            {
                let mut replaced = template.clone();
                substitute(&mut replaced, frame);
                if !replaced.is_fully_concrete() {
                    return false;
                }
            }
            for_each_statement_template(&statement.kind, &mut check);
        }
        if let Some(terminator) = &block.terminator {
            if let Terminator::NarrowBind { test, .. } = terminator
                && tests_a_frame_type(test)
            {
                return false;
            }
            for_each_terminator_template(terminator, &mut check);
        }
    }
    whole
}

/// Whether `test` is against a type its frame decides. Lowering states a
/// test against a class or an enum by declaration, which a template with
/// the frame's type put in place does not do.
fn tests_a_frame_type(test: &TypeTest) -> bool {
    let mut reads = false;
    if let TypeTest::Template(template) = test {
        template.for_each_type_arg_ref(&mut |_| reads = true);
    }
    reads
}

/// The function a direct call names.
pub const fn called_function(terminator: &Terminator) -> Option<FuncId> {
    match terminator {
        Terminator::Call {
            callee:
                Operand::Constant(Constant::Function(func) | Constant::GenericFunction { func, .. }),
            ..
        } => Some(*func),
        _ => None,
    }
}

/// The size of `body` and whether it reads its frame's type arguments, or
/// `None` when the body needs a frame of its own.
///
/// `keeps_call` answers for what needs a symbol lookup: whether a terminator
/// calls an I/O function, or the function `body` belongs to.
pub fn body_cost(
    body: &MirFunctionBody,
    keeps_call: impl Fn(&Terminator) -> bool,
) -> Option<(usize, bool)> {
    let mut reads_frame_types = false;
    let mut cost = 0;
    for block in &body.blocks {
        for statement in &block.statements {
            match &statement.kind {
                kind if kind.is_hidden_trace_hook() => {}
                // Logging, trace hooks and `BindType` act on the running frame.
                StatementKind::Intrinsic { .. } | StatementKind::FreshCell { .. } => return None,
                StatementKind::Assign { value, .. } => {
                    if matches!(
                        value,
                        Rvalue::TraceHookSettings { .. }
                            | Rvalue::Site(_)
                            | Rvalue::MakeClosure { .. }
                    ) {
                        return None;
                    }
                }
                StatementKind::VirtualFieldStore { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
                StatementKind::Phase(never) => match *never {},
            }
            walk_statement_type_slots(&statement.kind, &mut |_| reads_frame_types = true);
        }
        let terminator = block.terminator.as_ref()?;
        match terminator {
            // A suspension is resumed, cancelled and attributed by frame,
            // and a call to an I/O function is one.
            Terminator::Spawn { .. } | Terminator::Await { .. } => {
                return None;
            }
            Terminator::HeapCall { op, .. } if op.may_suspend() => {
                return None;
            }
            // A function that calls itself gains nothing from one more copy.
            terminator if keeps_call(terminator) => return None,
            Terminator::Call {
                has_trace: true, ..
            }
            | Terminator::CallValue {
                has_trace: true, ..
            }
            | Terminator::VirtualCall {
                has_trace: true, ..
            } => return None,
            _ => {}
        }
        walk_terminator_type_slots(terminator, &mut |_| reads_frame_types = true);
        // A defaulted parameter's passed arm, `take` and a jump, is a copy of
        // the bound argument in the copy, and its block merges away.
        let takes_only = !block.statements.is_empty()
            && block.statements.iter().all(|statement| {
                matches!(
                    statement.kind,
                    StatementKind::Assign {
                        value: Rvalue::Take(_),
                        ..
                    }
                )
            });
        if !takes_only {
            // A `narrow` or `widen` moves a value and a hidden trace hook is
            // not copied: they cost nothing.
            let free = block
                .statements
                .iter()
                .filter(|statement| {
                    matches!(
                        statement.kind,
                        StatementKind::Assign {
                            value: Rvalue::Narrow(_) | Rvalue::Widen(_),
                            ..
                        }
                    ) || statement.kind.is_hidden_trace_hook()
                })
                .count();
            cost += block.statements.len() - free + 1;
        }
    }
    Some((cost, reads_frame_types))
}

/// Where each of the callee's parameters gets its value from.
pub struct Binding {
    pub parameters: Vec<Argument>,
}

pub struct Argument {
    /// The operand of the call that fills the parameter, or `None` for an
    /// optional the call left out (`<omitted>` included).
    pub operand: Option<Operand>,
    /// Whether the parameter has a default, which the callee's entry applies
    /// after testing the parameter with `is_omitted`.
    pub optional: bool,
}

/// Lay the call's value slots over the callee's parameters, as dispatch does
/// at run time, behind `receiver` for a bound method. `None` when they do not line up.
pub fn bind_arguments(
    receiver: Option<&Operand>,
    declared: &CallLayout,
    arity: usize,
    block: &BasicBlock,
) -> Option<Binding> {
    // A direct call is in its callee's own layout; a call through a value is
    // in the layout of the type it was checked against.
    let (mut args, mut argument_layout) = match &block.terminator {
        Some(Terminator::Call {
            args, ntypeargs, ..
        }) => (args.get(*ntypeargs..)?.to_vec(), None),
        Some(Terminator::CallValue { args, layout, .. }) => (args.clone(), Some(layout.clone())),
        _ => return None,
    };
    // A bound method's receiver is its first argument, ahead of the slots
    // the call was checked against.
    if let Some(receiver) = receiver {
        args.insert(0, receiver.clone());
        if let Some(layout) = &mut argument_layout {
            layout.0.insert(0, None);
        }
    }
    if declared.len() != arity {
        return None;
    }
    let slots: Vec<Option<usize>> = match &argument_layout {
        // A compiler-synthesized call is already in the callee's layout.
        None => (0..arity).map(Some).collect(),
        Some(layout) => layout.map_to(declared).ok()?,
    };
    if argument_layout.as_ref().map_or(arity, CallLayout::len) != args.len() {
        return None;
    }
    let parameters = slots
        .into_iter()
        .zip(&declared.0)
        .map(|(slot, declared)| Argument {
            operand: slot
                .map(|slot| args[slot].clone())
                .filter(|operand| !matches!(operand, Operand::Constant(Constant::OmittedArg))),
            optional: declared.is_some(),
        })
        .collect();
    Some(Binding { parameters })
}

/// Rewrite a place of a closure's body that goes through the closure's
/// capture array to go through the cell the capture holds, as the body the
/// closure was made in names it.
pub fn read_through_captured_cell(place: &mut Place, cells: &[CellId]) {
    match place {
        Place::Deref(cell) => {
            if let CellId::Capture(index) = cell {
                *cell = cells[*index];
            }
        }
        Place::Field { base, .. } | Place::Index { base, .. } => {
            read_through_captured_cell(base, cells);
        }
        // A closure's body names a capture bare only to hand the cell to a
        // closure of its own, and such a body is never copied.
        Place::Local(_) | Place::Capture(_) => {}
    }
}

/// The caller local whose value `operand` is at the call ending `site`, and
/// stays for as long as the callee's copy runs: the operand's own local, or
/// the local that one was copied from earlier in the block. The copy cannot
/// write a local of its caller, so a parameter may stand for it.
pub fn argument_local(body: &MirFunctionBody, site: BlockId, operand: &Operand) -> Option<Local> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = operand else {
        return None;
    };
    let mut local = *local;
    let statements = &body.blocks[site.0].statements;
    // An argument is usually a temporary holding a copy of a binding.
    if body.locals[local.0].name.is_none()
        && let Some(definition) = statements
            .iter()
            .rposition(|statement| defines(&statement.kind, local))
        && let StatementKind::Assign {
            destination: Place::Local(_),
            value:
                Rvalue::Use(Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source))),
        } = &statements[definition].kind
        && !statements[definition + 1..]
            .iter()
            .any(|statement| defines(&statement.kind, *source))
    {
        local = *source;
    }
    (!body.locals[local.0].is_captured).then_some(local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{LocalDecl, passes::count_local_defs};

    fn block(id: usize, statements: Vec<StatementKind>, terminator: Terminator) -> BasicBlock {
        let mut block = BasicBlock::new(BlockId(id));
        block.statements = statements
            .into_iter()
            .map(|kind| Statement { kind, span: None })
            .collect();
        block.terminator = Some(terminator);
        block
    }

    fn goto(target: usize) -> Terminator {
        Terminator::Goto {
            target: BlockId(target),
        }
    }

    fn fresh(local: usize) -> StatementKind {
        StatementKind::FreshCell {
            local: Local(local),
            carry_value: false,
        }
    }

    /// `_2 = closure capturing the cell of _1`.
    fn make() -> StatementKind {
        StatementKind::Assign {
            destination: Place::Local(Local(2)),
            value: Rvalue::MakeClosure {
                lambda_idx: 0,
                captures: vec![Operand::Copy(Place::Local(Local(1)))],
                type_arg_templates: Vec::new(),
            },
        }
    }

    /// `_0 = call_value _2() -> next`.
    fn call(next: usize) -> Terminator {
        Terminator::CallValue {
            has_trace: false,
            layout: CallLayout::default(),
            callee: Operand::copy_local(Local(2)),
            args: Vec::new(),
            destination: Place::Local(Local(0)),
            target: BlockId(next),
            unwind: None,
        }
    }

    fn body(blocks: Vec<BasicBlock>) -> MirFunctionBody {
        MirFunctionBody {
            blocks,
            entry: BlockId(0),
            captures: Vec::new(),
            locals: (0..3)
                .map(|index| LocalDecl {
                    name: None,
                    ty: RuntimeTy::int(),
                    is_captured: index == 1,
                    maybe_omitted: false,
                    checked_unknown: false,
                    meta: (),
                })
                .collect(),
        }
    }

    fn known(body: &MirFunctionBody, site: usize) -> bool {
        matches!(
            callable_of(body, &count_local_defs(body), 0, BlockId(site), Local(2)),
            Some(Callable::Closure(_))
        )
    }

    #[test]
    fn a_closure_called_with_its_captured_cell_still_in_place_is_known() {
        let body = body(vec![
            block(0, vec![fresh(1), make()], goto(1)),
            block(1, vec![], call(2)),
            block(2, vec![], Terminator::Return),
        ]);
        assert!(known(&body, 1));
    }

    #[test]
    fn a_new_cell_between_making_and_calling_hides_the_closure() {
        // Straight after the closure is made, in a block on the way, and
        // right before the call.
        for at in 0..3 {
            let mut blocks = vec![
                block(0, vec![fresh(1), make()], goto(1)),
                block(1, vec![], goto(2)),
                block(2, vec![], call(3)),
                block(3, vec![], Terminator::Return),
            ];
            blocks[at].statements.push(Statement {
                kind: fresh(1),
                span: None,
            });
            assert!(!known(&body(blocks), 2), "new cell in bb{at}");
        }
    }

    #[test]
    fn a_new_cell_each_iteration_before_the_closure_is_made_does_not() {
        // bb1 is a loop body: new cell, new closure, call, around again. The
        // only way from the closure to the new cell runs the `MakeClosure`
        // again before the next call.
        let body = body(vec![
            block(0, vec![], goto(1)),
            block(1, vec![fresh(1), make()], call(2)),
            block(
                2,
                vec![],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(3),
                },
            ),
            block(3, vec![], Terminator::Return),
        ]);
        assert!(known(&body, 1));
    }

    #[test]
    fn a_new_cell_on_the_way_around_a_loop_hides_a_closure_made_before_it() {
        // The closure is made once, then bb1 loops: call, new cell, again.
        let body = body(vec![
            block(0, vec![fresh(1), make()], goto(1)),
            block(1, vec![], call(2)),
            block(
                2,
                vec![fresh(1)],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(3),
                },
            ),
            block(3, vec![], Terminator::Return),
        ]);
        assert!(!known(&body, 1));
    }

    /// bb0 enters a loop whose body makes the closure and whose handler,
    /// bb3, calls it. `make_block` is bb1, the loop body.
    fn loop_with_a_handler_that_calls(mut make_block: BasicBlock) -> MirFunctionBody {
        make_block.unwind = Some(BlockId(3));
        body(vec![
            block(0, vec![], goto(1)),
            make_block,
            block(
                2,
                vec![],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(4),
                },
            ),
            block(3, vec![], call(4)),
            block(4, vec![], Terminator::Return),
        ])
    }

    #[test]
    fn a_new_cell_then_a_throw_ahead_of_the_closure_hides_the_one_made_last_time() {
        // Around the loop a second time, bb1 gives the cell and throws
        // before it makes the closure: the handler calls the first one.
        let body = loop_with_a_handler_that_calls(block(1, vec![fresh(1), make()], goto(2)));
        assert!(!known(&body, 3));
    }

    #[test]
    fn a_new_cell_on_the_way_back_to_a_throw_ahead_of_the_closure_hides_it() {
        // The same, with the new cell given in bb2 on the way around, and
        // the throw in a statement of bb1 that is not the new cell.
        let mut body = loop_with_a_handler_that_calls(block(
            1,
            vec![
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::copy_local(Local(0))),
                },
                make(),
            ],
            goto(2),
        ));
        body.blocks[2].statements.push(Statement {
            kind: fresh(1),
            span: None,
        });
        assert!(!known(&body, 3));
    }

    #[test]
    fn a_handler_reached_only_after_the_closure_is_made_still_knows_it() {
        // Nothing runs ahead of the `MakeClosure` in its block, so the
        // handler is only entered with this iteration's closure.
        let mut body = loop_with_a_handler_that_calls(block(1, vec![make()], goto(2)));
        body.blocks[0].statements.push(Statement {
            kind: fresh(1),
            span: None,
        });
        assert!(known(&body, 3));
    }
}
