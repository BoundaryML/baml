//! Parallel post-inline CFG cleanup over a [`LinkedMirProgram`].
//!
//! Runs per function in parallel via `rayon::par_iter_mut()`:
//! - Constant-bool `Branch` folding (eliminating dead optional-argument `Take`
//!   arms after `IsOmitted` is replaced by a boolean constant during inlining).
//! - Unreachable block pruning (BFS from `entry`, preserving handler targets).
//! - Trivial goto-chain collapsing (empty passthrough blocks + single-pass
//!   linear chain merging with matching `inline`/`unwind`/`handling`/`shielded`
//!   metadata).
//! - `Nop` removal, dead temporary assignment elimination, cell release for
//!   locals no longer captured by any surviving `MakeClosure`, and dead temp
//!   local compaction.

use std::collections::VecDeque;

use baml_bcu::mir::{
    BlockId, CellId, Constant, Local, MirFunction, MirFunctionBody, MirFunctionKind, Operand,
    Place, Rvalue, StatementKind, Terminator,
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    count_local_defs, count_local_uses, for_each_place_in_statement, for_each_place_in_terminator,
    predecessors, rewrite_block_ids_in_terminator, rewrite_block_ids_in_terminator_with_map,
    rewrite_locals_in_statement, rewrite_locals_in_terminator,
};
use crate::types::LinkedMirProgram;

/// Clean up every function (and its nested lambdas) in `program` in parallel.
pub(crate) fn cleanup_program(program: &mut LinkedMirProgram) {
    program.funcs.par_iter_mut().for_each(|(_, lf)| {
        cleanup_function(&mut lf.body);
    });
}

fn cleanup_function(func: &mut MirFunction) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        cleanup_body(body, func.arity);
    }
    for lambda in &mut func.lambdas {
        cleanup_function(lambda);
    }
}

fn cleanup_body(body: &mut MirFunctionBody, arity: usize) {
    if body.blocks.is_empty() {
        return;
    }

    loop {
        let before = body_size(body);
        strip_nops(body);
        let folded = fold_constant_branches(body, arity);
        eliminate_dead_blocks(body);
        merge_passthrough_blocks(body);
        merge_linear_blocks(body);
        eliminate_dead_temp_stores(body, arity);
        release_body_cells(body);
        compact_dead_temps(body, arity);
        if !folded && body_size(body) == before {
            break;
        }
    }
}

fn body_size(body: &MirFunctionBody) -> (usize, usize, usize, usize) {
    let stmt_count: usize = body.blocks.iter().map(|b| b.statements.len()).sum();
    let captured_count = body.locals.iter().filter(|l| l.is_captured).count();
    (
        body.blocks.len(),
        body.locals.len(),
        stmt_count,
        captured_count,
    )
}

fn strip_nops(body: &mut MirFunctionBody) {
    for block in &mut body.blocks {
        block
            .statements
            .retain(|stmt| !matches!(stmt.kind, StatementKind::Nop));
    }
}

/// Fold `Terminator::Branch` whose condition is a literal `Constant::Bool(b)`
/// or a single-def non-parameter, non-captured local assigned a boolean
/// constant (directly or through single-def copy chains) into `Terminator::Goto`.
fn fold_constant_branches(body: &mut MirFunctionBody, arity: usize) -> bool {
    let defs = count_local_defs(body);
    let mut const_bools: FxHashMap<Local, bool> = FxHashMap::default();
    let mut copies: FxHashMap<Local, Local> = FxHashMap::default();

    for block in &body.blocks {
        for stmt in &block.statements {
            let StatementKind::Assign {
                destination: Place::Local(local),
                value,
            } = &stmt.kind
            else {
                continue;
            };
            if local.0 <= arity || defs[local.0] != 1 || body.locals[local.0].is_captured {
                continue;
            }
            match value {
                Rvalue::Use(Operand::Constant(Constant::Bool(b))) => {
                    const_bools.insert(*local, *b);
                }
                Rvalue::Use(
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                ) => {
                    copies.insert(*local, *src);
                }
                _ => {}
            }
        }
    }

    let resolve_bool = |op: &Operand| -> Option<bool> {
        match op {
            Operand::Constant(Constant::Bool(b)) => Some(*b),
            Operand::Copy(Place::Local(start)) | Operand::Move(Place::Local(start)) => {
                let mut cur = *start;
                for _ in 0..=copies.len() {
                    if let Some(&b) = const_bools.get(&cur) {
                        return Some(b);
                    }
                    cur = *copies.get(&cur)?;
                }
                None
            }
            _ => None,
        }
    };

    let mut folded = false;
    for block in &mut body.blocks {
        if let Some(Terminator::Branch {
            condition,
            then_block,
            else_block,
        }) = &block.terminator
            && let Some(b) = resolve_bool(condition)
        {
            let target = if b { *then_block } else { *else_block };
            block.terminator = Some(Terminator::Goto { target });
            folded = true;
        }
    }
    folded
}

/// Remove unreachable blocks via BFS from `body.entry`, renumbering surviving
/// blocks densely (`0..N`).
fn eliminate_dead_blocks(body: &mut MirFunctionBody) {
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
        block.unwind = block
            .unwind
            .map(|h| old_to_new[h.0].expect("handler of kept block must be reachable"));
        block.handling = block
            .handling
            .map(|h| old_to_new[h.0].expect("handling block of kept block must be reachable"));
    }

    body.entry = old_to_new[body.entry.0].expect("entry block must be reachable");
    body.blocks = new_blocks;
}

/// Collapse empty passthrough `Goto` blocks (excluding `entry` and handler
/// landing blocks) by redirecting incoming edges to the end of the goto chain.
fn merge_passthrough_blocks(body: &mut MirFunctionBody) {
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
    for &src in redirect.keys() {
        let mut target = redirect[&src];
        let mut visited = FxHashSet::default();
        visited.insert(src);
        while let Some(&next) = redirect.get(&target) {
            if !visited.insert(target) {
                break;
            }
            target = next;
        }
        resolved.insert(src, target);
    }

    for block in &mut body.blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator_with_map(term, &resolved);
        }
    }

    eliminate_dead_blocks(body);
}

/// Merge full linear `A -> B -> C -> ...` goto chains in a single O(B + S)
/// pass whenever each successor has sole predecessor in the chain, is neither
/// `entry` nor a handler landing block, and carries identical metadata
/// (`inline`, `unwind`, `handling`, `shielded`).
fn merge_linear_blocks(body: &mut MirFunctionBody) {
    let preds = predecessors(body);
    let n = body.blocks.len();

    let can_merge = |from: usize, to: usize, body: &MirFunctionBody| -> bool {
        if to == from || BlockId(to) == body.entry {
            return false;
        }
        if preds[to].len() != 1 || preds[to][0] != BlockId(from) {
            return false;
        }
        let a = &body.blocks[from];
        let b = &body.blocks[to];
        b.landing.is_none()
            && a.inline == b.inline
            && a.unwind == b.unwind
            && a.handling == b.handling
            && a.shielded == b.shielded
    };

    // Identify blocks that will be absorbed into their unique predecessor so we
    // start chain merges only from chain heads.
    let mut absorbed = vec![false; n];
    for idx in 0..n {
        if let Some(Terminator::Goto { target }) = body.blocks[idx].terminator
            && can_merge(idx, target.0, body)
        {
            absorbed[target.0] = true;
        }
    }

    if !absorbed.contains(&true) {
        return;
    }

    for head in 0..n {
        if absorbed[head] {
            continue;
        }
        while let Some(Terminator::Goto { target }) = body.blocks[head].terminator {
            let next = target.0;
            if !absorbed[next] || next == head {
                break;
            }
            absorbed[next] = false;
            let next_stmts = std::mem::take(&mut body.blocks[next].statements);
            let next_term = body.blocks[next].terminator.take();
            let next_term_span = body.blocks[next].terminator_span;
            body.blocks[head].statements.extend(next_stmts);
            body.blocks[head].terminator = next_term;
            body.blocks[head].terminator_span = next_term_span;
        }
    }

    eliminate_dead_blocks(body);
}

/// Remove side-effect-free assignments to unused compiler temporaries.
fn eliminate_dead_temp_stores(body: &mut MirFunctionBody, arity: usize) {
    let uses = count_local_uses(body);
    let mut landing_locals = FxHashSet::default();
    for block in &body.blocks {
        if let Some(l) = block.landing {
            landing_locals.insert(l.error_local);
            landing_locals.insert(l.context_local);
        }
    }

    for block in &mut body.blocks {
        block.statements.retain(|stmt| {
            let StatementKind::Assign {
                destination: Place::Local(local),
                value,
            } = &stmt.kind
            else {
                return true;
            };
            let is_dead_temp = local.0 > arity
                && body.locals[local.0].name.is_none()
                && !body.locals[local.0].is_captured
                && !landing_locals.contains(local)
                && uses[local.0] == 0
                && value.can_discard();
            !is_dead_temp
        });
    }
}

/// Demote captured locals that no remaining `MakeClosure` captures back into
/// plain locals.
fn release_body_cells(body: &mut MirFunctionBody) {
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
        return;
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
}

/// Remove compiler temporary locals (`> arity`, unnamed, uncaptured) that have
/// zero definitions and zero uses, renumbering remaining locals densely.
fn compact_dead_temps(body: &mut MirFunctionBody, arity: usize) {
    let defs = count_local_defs(body);
    let uses = count_local_uses(body);

    let mut map: Vec<Option<Local>> = vec![None; body.locals.len()];
    let mut new_locals = Vec::with_capacity(body.locals.len());

    for (idx, decl) in body.locals.iter().enumerate() {
        let keep = idx <= arity
            || decl.name.is_some()
            || decl.is_captured
            || defs[idx] > 0
            || uses[idx] > 0;
        if keep {
            let new_id = Local(new_locals.len());
            map[idx] = Some(new_id);
            new_locals.push(decl.clone());
        }
    }

    if new_locals.len() == body.locals.len() {
        return;
    }

    for block in &mut body.blocks {
        if let Some(landing) = &mut block.landing {
            if let Some(new_err) = map[landing.error_local.0] {
                landing.error_local = new_err;
            }
            if let Some(new_ctx) = map[landing.context_local.0] {
                landing.context_local = new_ctx;
            }
        }
        for stmt in &mut block.statements {
            rewrite_locals_in_statement(stmt, &map);
        }
        if let Some(term) = &mut block.terminator {
            rewrite_locals_in_terminator(term, &map);
        }
    }

    body.locals = new_locals;
}
