//! Statement and block compaction only the post-link optimizer runs. The
//! cleanup it shares with the compiler is [`baml_bcu::mir::passes::cleanup`].

use baml_bcu::mir::{
    BlockId, MirFunctionBody, StatementKind, Terminator, passes::cleanup::eliminate_dead_blocks,
};

use super::predecessors;

/// Remove explicit [`StatementKind::Nop`] statements. Returns whether there
/// were any.
pub(crate) fn strip_nops(body: &mut MirFunctionBody) -> bool {
    let mut changed = false;
    for block in &mut body.blocks {
        let before = block.statements.len();
        block
            .statements
            .retain(|stmt| !matches!(stmt.kind, StatementKind::Nop));
        changed |= block.statements.len() != before;
    }
    changed
}

/// Merge full linear `A -> B -> C -> ...` goto chains in a single O(B + S)
/// pass whenever each successor has sole predecessor in the chain, is neither
/// `entry` nor a handler landing block, and carries identical metadata
/// (`inline`, `unwind`, `handling`, `shielded`). Returns whether any merged.
pub(crate) fn merge_linear_blocks(body: &mut MirFunctionBody) -> bool {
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

    let mut absorbed = vec![false; n];
    for idx in 0..n {
        if let Some(Terminator::Goto { target }) = body.blocks[idx].terminator
            && can_merge(idx, target.0, body)
        {
            absorbed[target.0] = true;
        }
    }

    if !absorbed.contains(&true) {
        return false;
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

    eliminate_dead_blocks(body)
}
