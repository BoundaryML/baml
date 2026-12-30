//! CFG cleanup, copy propagation, dead local elimination, closure-cell
//! release, and block reordering over a [`MirFunctionBody`].

use std::{collections::VecDeque, convert::Infallible, ops::ControlFlow};

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    BlockId, CellId, Local, LocalUse, MirFunctionBody, MirVisitor, Operand, Place, PlaceUse,
    Rvalue, Statement, StatementKind, Terminator, apply_subst_to_statement,
    apply_subst_to_terminator, count_local_defs, count_local_uses, effects,
    for_each_place_in_statement, for_each_place_in_terminator, rewrite_block_ids_in_terminator,
    rewrite_block_ids_in_terminator_with_map, rewrite_locals_in_statement,
    rewrite_locals_in_terminator, terminator_defined_local,
};
use crate::mir::{BasicBlock, memory::ClobberModel};

/// Remove unreachable blocks via BFS from `body.entry`, preserving handler
/// `unwind` and `handling` targets and renumbering surviving blocks densely.
pub fn eliminate_dead_blocks(body: &mut MirFunctionBody) {
    if body.blocks.is_empty() {
        return;
    }
    let mut reachable = FxHashSet::default();
    let mut queue = VecDeque::new();
    queue.push_back(body.entry);
    reachable.insert(body.entry);

    while let Some(block_id) = queue.pop_front() {
        let block = &body.blocks[block_id.0];
        let succs = block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind)
            .chain(block.handling);
        for succ in succs {
            if reachable.insert(succ) {
                queue.push_back(succ);
            }
        }
    }

    if reachable.len() == body.blocks.len() {
        return;
    }

    let mut old_to_new: Vec<Option<BlockId>> = vec![None; body.blocks.len()];
    let mut new_blocks = Vec::with_capacity(reachable.len());
    for block in &body.blocks {
        if reachable.contains(&block.id) {
            let new_id = BlockId(new_blocks.len());
            old_to_new[block.id.0] = Some(new_id);
            let mut cloned = block.clone();
            cloned.id = new_id;
            new_blocks.push(cloned);
        }
    }

    for block in &mut new_blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator(term, &old_to_new);
        }
        rewrite_handler_refs(block, &old_to_new);
    }

    body.entry = old_to_new[body.entry.0].expect("entry block must be reachable");
    body.blocks = new_blocks;
}

/// Rewrite a block's handler edges. A handler some kept block unwinds to, or
/// is handling, is reachable from that block, so it is kept too.
fn rewrite_handler_refs(block: &mut BasicBlock, map: &[Option<BlockId>]) {
    let remap = |handler: BlockId| {
        map[handler.0].unwrap_or_else(|| {
            unreachable!("{handler:?} is a handler of a kept block but was removed")
        })
    };
    block.unwind = block.unwind.map(remap);
    block.handling = block.handling.map(remap);
}

/// Collapse empty passthrough `Goto` blocks (excluding `entry` and handler
/// landing blocks) by redirecting incoming edges to the end of the goto chain.
///
/// A handler is not redirected because it is entered with its error slots,
/// which the target may not share. Handler edges need no rewrite: a redirected
/// block is empty, so its own handler protects no instruction.
pub fn merge_passthrough_blocks(body: &mut MirFunctionBody) {
    let mut redirect: FxHashMap<BlockId, BlockId> = FxHashMap::default();
    for block in &body.blocks {
        if block.statements.is_empty()
            && block.id != body.entry
            && block.landing.is_none()
            && let Some(Terminator::Goto { target }) = &block.terminator
            && *target != block.id
        {
            redirect.insert(block.id, *target);
        }
    }

    if redirect.is_empty() {
        return;
    }

    // Resolve chains A -> B -> C to A -> C with cycle detection.
    let mut resolved: FxHashMap<BlockId, BlockId> = FxHashMap::default();
    for block in &body.blocks {
        let Some(&initial) = redirect.get(&block.id) else {
            continue;
        };
        let mut target = initial;
        let mut visited = FxHashSet::default();
        visited.insert(block.id);
        while let Some(&next) = redirect.get(&target) {
            if !visited.insert(target) {
                break;
            }
            target = next;
        }
        resolved.insert(block.id, target);
    }

    for block in &mut body.blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator_with_map(term, &resolved);
        }
    }

    if let Some(&new_entry) = resolved.get(&body.entry) {
        body.entry = new_entry;
    }

    eliminate_dead_blocks(body);
}

// ============================================================================
// Copy propagation
// ============================================================================

/// Collect locals used in positions that require a `Place` rather than an
/// `Operand` (projection bases, index locals, deref locals, and direct `Place`
/// rvalues such as `Len(local)`). A constant cannot replace these reads.
fn collect_place_bound_locals(body: &MirFunctionBody) -> FxHashSet<Local> {
    struct PlaceBound(FxHashSet<Local>);

    impl MirVisitor<'_> for PlaceBound {
        fn visit_local(&mut self, local: &Local, use_: LocalUse) -> ControlFlow<Infallible> {
            if matches!(
                use_,
                LocalUse::Index
                    | LocalUse::Base(_)
                    | LocalUse::Whole(PlaceUse::Read | PlaceUse::Drop)
            ) {
                self.0.insert(*local);
            }
            ControlFlow::Continue(())
        }
    }

    let mut bound = PlaceBound(FxHashSet::default());
    for block in &body.blocks {
        for stmt in &block.statements {
            let ControlFlow::Continue(()) = bound.visit_statement_kind(&stmt.kind);
        }
        if let Some(term) = &block.terminator {
            let ControlFlow::Continue(()) = bound.visit_terminator(term);
        }
    }
    bound.0
}

/// Propagate trivial parameter copies and single-use constants.
///
/// Only unnamed locals (compiler temporaries) with one definition are
/// replaced: a named one is a user variable, and a temporary written in both
/// arms of an `if` has one use but two values. The return slot and the
/// parameters are never replaced, since the caller reads or writes them.
pub fn propagate_copies(body: &mut MirFunctionBody, arity: usize) {
    propagate_block_param_copies(body, arity);
    let uses = count_local_uses(body);
    let defs = count_local_defs(body);
    let place_bound = collect_place_bound_locals(body);
    let mut subst: FxHashMap<Local, Operand> = FxHashMap::default();

    for block in &body.blocks {
        for stmt in &block.statements {
            if let StatementKind::Assign {
                destination: Place::Local(dest),
                value: Rvalue::Use(operand),
            } = &stmt.kind
            {
                if dest.0 <= arity || body.locals[dest.0].name.is_some() {
                    continue;
                }
                debug_assert!(
                    !body.locals[dest.0].is_captured,
                    "bare store to captured {dest}"
                );
                if defs[dest.0] != 1 {
                    continue;
                }
                match operand {
                    Operand::Copy(Place::Local(src))
                        if src.0 >= 1
                            && src.0 <= arity
                            && defs[src.0] == 0
                            && !place_bound.contains(dest) =>
                    {
                        debug_assert!(
                            !body.locals[src.0].is_captured,
                            "bare read of captured {src}"
                        );
                        subst.insert(*dest, Operand::Copy(Place::Local(*src)));
                    }
                    Operand::Constant(c) if uses[dest.0] == 1 && !place_bound.contains(dest) => {
                        subst.insert(*dest, Operand::Constant(c.clone()));
                    }
                    _ => {}
                }
            }
        }
    }

    if subst.is_empty() {
        return;
    }

    // Resolve transitive chains in deterministic local-index order.
    for idx in 0..body.locals.len() {
        let key = Local(idx);
        let Some(mut resolved) = subst.get(&key).cloned() else {
            continue;
        };
        let mut steps = 0;
        while steps <= subst.len() {
            if let Operand::Copy(Place::Local(src)) = &resolved
                && let Some(next) = subst.get(src)
            {
                resolved = next.clone();
                steps += 1;
                continue;
            }
            break;
        }
        subst.insert(key, resolved);
    }

    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            apply_subst_to_statement(stmt, &subst);
        }
        if let Some(term) = &mut block.terminator {
            apply_subst_to_terminator(term, &subst);
        }
    }

    for block in &mut body.blocks {
        block.statements.retain(|stmt| {
            if let StatementKind::Assign {
                destination: Place::Local(dest),
                ..
            } = &stmt.kind
            {
                !subst.contains_key(dest)
            } else {
                true
            }
        });
    }
}

/// Extend parameter-copy propagation to reassigned parameters within a block,
/// up to the next write to either slot. A defaulted parameter's value is the
/// local its `take` writes, which counts as the parameter here. Other values
/// are left for stackification: substituting their temporaries can destroy
/// profitable single-use carry chains.
fn propagate_block_param_copies(body: &mut MirFunctionBody, arity: usize) {
    let defs = count_local_defs(body);
    let taken: FxHashSet<Local> = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match &statement.kind {
            StatementKind::Assign {
                destination: Place::Local(local),
                value: Rvalue::Take(_),
            } => Some(*local),
            _ => None,
        })
        .collect();
    for block in &mut body.blocks {
        let mut copies = FxHashMap::default();
        for statement in &mut block.statements {
            apply_subst_to_statement(statement, &copies);
            let destination = match &statement.kind {
                StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                }
                | StatementKind::FreshCell { local, .. } => *local,
                _ => continue,
            };
            copies.retain(|local, value| {
                *local != destination
                    && !matches!(value, Operand::Copy(Place::Local(source)) if *source == destination)
            });
            if let StatementKind::Assign {
                value:
                    Rvalue::Use(
                        Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
                    ),
                ..
            } = &statement.kind
                && destination.0 > arity
                && *source != destination
                && ((1..=arity).contains(&source.0) || taken.contains(source))
                && defs[source.0] > 0
                && body.locals[destination.0].name.is_none()
            {
                debug_assert!(
                    !body.locals[destination.0].is_captured && !body.locals[source.0].is_captured,
                    "bare value access of a captured local"
                );
                copies.insert(destination, Operand::copy_local(*source));
            }
        }
        if let Some(terminator) = &mut block.terminator {
            apply_subst_to_terminator(terminator, &copies);
        }
    }
}

/// Demote captured locals that no remaining `MakeClosure` captures back into
/// plain locals. Returns whether any was.
pub fn release_body_cells(body: &mut MirFunctionBody) -> bool {
    // A cell is shared exactly where a `MakeClosure` names its local bare.
    let mut plain: Vec<bool> = body.locals.iter().map(|l| l.is_captured).collect();
    for block in &body.blocks {
        for stmt in &block.statements {
            if let StatementKind::Assign {
                value: Rvalue::MakeClosure { captures, .. },
                ..
            } = &stmt.kind
            {
                for cap in captures {
                    if let Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) =
                        cap
                    {
                        plain[local.0] = false;
                    }
                }
            }
        }
    }
    if !plain.contains(&true) {
        return false;
    }

    let unwrap_place = |place: &mut Place| {
        fn go(p: &mut Place, plain: &[bool]) {
            match p {
                Place::Deref(CellId::Local(l)) if plain[l.0] => *p = Place::Local(*l),
                Place::Field { base, .. } | Place::Index { base, .. } => go(base, plain),
                Place::Local(_) | Place::Capture(_) | Place::Deref(_) => {}
            }
        }
        go(place, &plain);
    };

    for block in &mut body.blocks {
        // Every read is dominated by a write of the binding, so the cell a
        // `FreshCell` would have made holds nothing a read can see.
        block.statements.retain(|stmt| {
            !matches!(
                &stmt.kind,
                StatementKind::FreshCell { local, .. } if plain[local.0]
            )
        });
        for stmt in &mut block.statements {
            for_each_place_in_statement(stmt, &mut |p| unwrap_place(p));
        }
        if let Some(term) = &mut block.terminator {
            for_each_place_in_terminator(term, &mut |p| unwrap_place(p));
        }
    }

    for (decl, is_plain) in body.locals.iter_mut().zip(&plain) {
        if *is_plain {
            decl.is_captured = false;
        }
    }
    true
}

/// Remove dead locals and renumber surviving locals densely, pinning
/// potentially trapping dead assignments with an explicit `Drop`.
pub fn eliminate_dead_locals(body: &mut MirFunctionBody, arity: usize, model: ClobberModel) {
    let mut uses = count_local_uses(body);

    // Fast path: if every local above `_0` and parameters is already used,
    // no local can be dead and we can skip building `effects::Analysis`.
    if (arity + 1..body.locals.len()).all(|i| uses[i] > 0) {
        return;
    }

    let effects = effects::Analysis::new(body, model);

    for block in &mut body.blocks {
        let mut statements = Vec::with_capacity(block.statements.len());
        for (index, statement) in std::mem::take(&mut block.statements)
            .into_iter()
            .enumerate()
        {
            let discard = match &statement.kind {
                StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                } if local.0 > arity
                    && uses[local.0] == 0
                    && !effects.discardable[block.id.0][index] =>
                {
                    Some(*local)
                }
                _ => None,
            };
            let span = statement.span;
            statements.push(statement);
            if let Some(local) = discard {
                // This read keeps the definition alive and pins its
                // evaluation to this point.
                statements.push(Statement {
                    kind: StatementKind::Drop(Place::Local(local)),
                    span,
                });
                uses[local.0] += 1;
            }
        }
        block.statements = statements;
    }

    // Force-alive: terminator destination locals cannot be removed.
    for block in &body.blocks {
        if let Some(l) = block.terminator.as_ref().and_then(terminator_defined_local) {
            uses[l.0] = uses[l.0].max(1);
        }
    }

    let mut old_to_new: Vec<Option<Local>> = vec![None; body.locals.len()];
    let mut new_locals = Vec::with_capacity(body.locals.len());

    for (i, local_decl) in body.locals.iter().enumerate() {
        let keep = i == 0 || i <= arity || uses[i] > 0;
        if keep {
            let new_id = Local(new_locals.len());
            old_to_new[i] = Some(new_id);
            new_locals.push(local_decl.clone());
        }
    }

    if new_locals.len() == body.locals.len() {
        return;
    }

    for block in &mut body.blocks {
        block.statements.retain(|stmt| {
            if let StatementKind::Assign {
                destination: Place::Local(l),
                ..
            } = &stmt.kind
            {
                old_to_new[l.0].is_some()
            } else {
                true
            }
        });
    }

    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            rewrite_locals_in_statement(stmt, &old_to_new);
        }
        if let Some(term) = &mut block.terminator {
            rewrite_locals_in_terminator(term, &old_to_new);
        }
        if let Some(landing) = &mut block.landing {
            for local in [&mut landing.error_local, &mut landing.context_local] {
                *local = old_to_new[local.0]
                    .unwrap_or_else(|| unreachable!("a landing local is always live"));
            }
        }
    }

    body.locals = new_locals;
}

/// Reorder basic blocks into reverse post-order (RPO) seeded from `entry` and
/// every handler, so block numbers follow typical execution.
pub fn reorder_blocks_rpo(body: &mut MirFunctionBody) {
    let num_blocks = body.blocks.len();
    if num_blocks <= 1 {
        return;
    }

    let mut visited = vec![false; num_blocks];
    let mut post_order: Vec<BlockId> = Vec::with_capacity(num_blocks);
    let mut stack: Vec<(BlockId, bool)> = vec![(body.entry, false)];
    let mut is_handler: Vec<bool> = body.blocks.iter().map(|b| b.landing.is_some()).collect();
    for block in &body.blocks {
        for handler in block.unwind.into_iter().chain(block.handling) {
            is_handler[handler.0] = true;
        }
    }
    stack.extend(
        (0..num_blocks)
            .filter(|&block| is_handler[block])
            .map(|block| (BlockId(block), false)),
    );

    while let Some((block_id, processed)) = stack.pop() {
        if processed {
            post_order.push(block_id);
            continue;
        }
        if visited[block_id.0] {
            continue;
        }
        visited[block_id.0] = true;
        stack.push((block_id, true));

        if let Some(term) = &body.blocks[block_id.0].terminator {
            let succs = term.successors();
            for &succ in succs.iter().rev() {
                if !visited[succ.0] {
                    stack.push((succ, false));
                }
            }
        }
    }

    post_order.reverse();

    let already_ordered = post_order.iter().enumerate().all(|(i, b)| b.0 == i);
    if already_ordered && post_order.len() == num_blocks {
        return;
    }

    let mut old_to_new: Vec<Option<BlockId>> = vec![None; num_blocks];
    for (new_idx, &old_id) in post_order.iter().enumerate() {
        old_to_new[old_id.0] = Some(BlockId(new_idx));
    }

    let mut new_blocks: Vec<BasicBlock> = Vec::with_capacity(post_order.len());
    for &old_id in &post_order {
        let mut block = body.blocks[old_id.0].clone();
        block.id = old_to_new[old_id.0].expect("visited block must be mapped");
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator(term, &old_to_new);
        }
        new_blocks.push(block);
    }

    body.entry = old_to_new[body.entry.0].expect("entry must be in RPO");

    for block in &mut new_blocks {
        rewrite_handler_refs(block, &old_to_new);
    }

    body.blocks = new_blocks;
}

#[cfg(test)]
mod tests {
    use baml_base::Name;

    use super::*;
    use crate::mir::{Constant, LocalDecl, RuntimeTy};

    #[test]
    fn reassigned_parameter_copies_stop_at_source_or_destination_writes() {
        for write in [None, Some(Local(1)), Some(Local(2))] {
            let assign = |local, operand| Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(local),
                    value: Rvalue::Use(operand),
                },
                span: None,
            };
            let mut block = BasicBlock::new(BlockId(0));
            block.statements = vec![
                assign(Local(1), Operand::Constant(Constant::Int(7))),
                assign(Local(2), Operand::copy_local(Local(1))),
            ];
            if let Some(local) = write {
                block
                    .statements
                    .push(assign(local, Operand::Constant(Constant::Int(9))));
            }
            block
                .statements
                .push(assign(Local(0), Operand::copy_local(Local(2))));
            block.terminator = Some(Terminator::Return);
            let mut body = MirFunctionBody {
                blocks: vec![block],
                entry: BlockId(0),
                captures: Vec::new(),
                locals: [None, Some("parameter"), None]
                    .into_iter()
                    .map(|name| LocalDecl {
                        name: name.map(Name::new),
                        ty: RuntimeTy::int(),
                        span: None,
                        scope_span: None,
                        is_captured: false,
                        maybe_omitted: false,
                        checked_unknown: false,
                    })
                    .collect(),
            };
            propagate_block_param_copies(&mut body, 1);
            let expected = if write.is_none() { Local(1) } else { Local(2) };
            assert!(
                matches!(
                    &body.blocks[0].statements.last().unwrap().kind,
                    StatementKind::Assign {
                        value: Rvalue::Use(Operand::Copy(Place::Local(local))),
                        ..
                    } if *local == expected
                ),
                "write to {write:?}"
            );
        }
    }
}
