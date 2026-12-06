//! Loop passes: hoist what a loop's test recomputes on every trip
//! ([`hoist_invariants`]), then test the loop at its bottom instead of its
//! top ([`rotate_loops`]).
//!
//! Pure, Salsa-free port of `baml_compiler2_mir::optimize::loops`.

use baml_bcu::mir::{
    BasicBlock, BlockId, IndexKind, Local, MirFunctionBody, Operand, Place, Rvalue, StatementKind,
    Terminator,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{memory, reducible};

/// Most statements a loop test may hold and still be copied.
const MAX_TEST_STATEMENTS: usize = 8;

/// A loop whose test can move to the bottom.
struct Rotation {
    /// The test: the header, then each single-entry block its `goto`s and
    /// calls lead through, the last of which ends in the branch that leaves
    /// the loop.
    test: Vec<usize>,
    /// The header's predecessors inside the loop.
    latches: Vec<usize>,
}

/// Rotate every loop whose header is a small test reached by an unconditional
/// back edge.
pub(super) fn rotate_loops(body: &mut MirFunctionBody, arity: usize) {
    for _ in 0..body.blocks.len() {
        let Some(rotation) = find_rotation(body) else {
            return;
        };
        rotate(body, arity, &rotation);
    }
}

fn find_rotation(body: &MirFunctionBody) -> Option<Rotation> {
    let entry = body.entry.0;
    let succs: Vec<Vec<usize>> = body
        .blocks
        .iter()
        .map(|block| {
            block
                .terminator
                .iter()
                .flat_map(Terminator::successors)
                .chain(block.unwind)
                .map(|b| b.0)
                .collect()
        })
        .collect();
    let rpo = reducible::reverse_postorder(entry, &succs);
    if !reducible::has_cycle(&succs, &rpo) {
        return None;
    }
    let idom = reducible::immediate_dominators(entry, &succs, &rpo);
    let dominates = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        if b == entry {
            return false;
        }
        b = idom[b];
    };
    let mut preds = vec![Vec::new(); body.blocks.len()];
    for &u in &rpo {
        for &v in &succs[u] {
            preds[v].push(u);
        }
    }

    rpo.iter().find_map(|&header| {
        let head = &body.blocks[header];
        if head.landing.is_some() {
            return None;
        }
        let latches: Vec<usize> = preds[header]
            .iter()
            .copied()
            .filter(|&pred| dominates(header, pred))
            .collect();
        if !latches.iter().any(|&latch| {
            matches!(
                body.blocks[latch].terminator,
                Some(Terminator::Goto { target }) if target.0 == header
            )
        }) {
            return None;
        }

        let mut test = vec![header];
        let mut statements = head.statements.len();
        let (then_block, else_block) = loop {
            let last = &body.blocks[*test.last().expect("the header")];
            let target = match &last.terminator {
                Some(Terminator::Goto { target }) => target,
                Some(
                    Terminator::Call { target, .. }
                    | Terminator::CallValue { target, .. }
                    | Terminator::VirtualCall { target, .. }
                    | Terminator::HeapCall { target, .. },
                ) => {
                    statements += 1;
                    target
                }
                Some(Terminator::Branch {
                    then_block,
                    else_block,
                    ..
                }) => break (then_block.0, else_block.0),
                _ => return None,
            };
            let next = &body.blocks[target.0];
            if test.contains(&target.0)
                || preds[target.0].len() != 1
                || next.landing.is_some()
                || next.unwind != head.unwind
                || next.handling != head.handling
                || next.shielded != head.shielded
                || next.inline != head.inline
            {
                return None;
            }
            test.push(target.0);
            statements += next.statements.len();
        };
        if statements > MAX_TEST_STATEMENTS {
            return None;
        }

        let mut in_loop = vec![false; body.blocks.len()];
        in_loop[header] = true;
        let mut pending = latches.clone();
        while let Some(block) = pending.pop() {
            if !in_loop[block] {
                in_loop[block] = true;
                pending.extend(&preds[block]);
            }
        }
        let stays = match (in_loop[then_block], in_loop[else_block]) {
            (true, false) => then_block,
            (false, true) => else_block,
            _ => return None,
        };
        if test.contains(&stays) {
            return None;
        }
        Some(Rotation { test, latches })
    })
}

fn rotate(body: &mut MirFunctionBody, arity: usize, rotation: &Rotation) {
    let header = rotation.test[0];
    let bottom = BlockId(body.blocks.len());
    let head = &body.blocks[header];
    let empty_copy = |id: BlockId| {
        let mut copy = BasicBlock::new(id);
        copy.span = head.span;
        copy.unwind = head.unwind;
        copy.handling = head.handling;
        copy.shielded = head.shielded;
        copy.inline = head.inline;
        copy
    };
    let mut copies = vec![empty_copy(bottom)];
    for (position, &block) in rotation.test.iter().enumerate() {
        let source = &body.blocks[block];
        let next = BlockId(bottom.0 + copies.len());
        let copy = copies.last_mut().expect("a copy in progress");
        copy.statements.extend(source.statements.iter().cloned());
        let Some(&continuation) = rotation.test.get(position + 1) else {
            copy.terminator.clone_from(&source.terminator);
            copy.terminator_span = source.terminator_span;
            break;
        };
        if matches!(source.terminator, Some(Terminator::Goto { .. })) {
            continue;
        }
        copy.terminator.clone_from(&source.terminator);
        copy.terminator_span = source.terminator_span;
        if let Some(terminator) = &mut copy.terminator {
            let mut map = FxHashMap::default();
            map.insert(BlockId(continuation), next);
            super::rewrite_block_ids_in_terminator_with_map(terminator, &map);
        }
        copies.push(empty_copy(next));
    }

    let defs = super::count_local_defs(body);
    let uses = super::count_local_uses(body);
    let mut test_defs = vec![0usize; body.locals.len()];
    let mut test_uses = vec![0usize; body.locals.len()];
    for statement in copies.iter().flat_map(|copy| &copy.statements) {
        match &statement.kind {
            StatementKind::Assign {
                destination: Place::Local(local),
                ..
            } => test_defs[local.0] += 1,
            StatementKind::Assign { .. }
            | StatementKind::Drop(_)
            | StatementKind::FreshCell { .. }
            | StatementKind::Intrinsic { .. }
            | StatementKind::VirtualFieldStore { .. }
            | StatementKind::StoreGlobal { .. }
            | StatementKind::Nop => {}
        }
        super::count_in_statement(statement, &mut test_uses);
    }
    for terminator in copies.iter().filter_map(|copy| copy.terminator.as_ref()) {
        if let Terminator::Call {
            destination: Place::Local(local),
            ..
        }
        | Terminator::CallValue {
            destination: Place::Local(local),
            ..
        }
        | Terminator::VirtualCall {
            destination: Place::Local(local),
            ..
        }
        | Terminator::HeapCall {
            destination: Place::Local(local),
            ..
        } = terminator
        {
            test_defs[local.0] += 1;
        }
        super::count_in_terminator(terminator, &mut test_uses);
    }
    let mut renamed: Vec<Option<Local>> = (0..body.locals.len()).map(|i| Some(Local(i))).collect();
    for index in arity + 1..test_defs.len() {
        let decl = &body.locals[index];
        if test_defs[index] > 0
            && defs[index] == test_defs[index]
            && uses[index] == test_uses[index]
            && decl.name.is_none()
            && !decl.is_captured
        {
            renamed[index] = Some(Local(body.locals.len()));
            body.locals.push(decl.clone());
        }
    }
    for copy in &mut copies {
        for statement in &mut copy.statements {
            super::rewrite_locals_in_statement(statement, &renamed);
        }
        if let Some(terminator) = &mut copy.terminator {
            super::rewrite_locals_in_terminator(terminator, &renamed);
        }
    }

    let mut redirect = FxHashMap::default();
    redirect.insert(BlockId(header), bottom);
    for &latch in &rotation.latches {
        if let Some(terminator) = &mut body.blocks[latch].terminator {
            super::rewrite_block_ids_in_terminator_with_map(terminator, &redirect);
        }
    }
    body.blocks.extend(copies);
}

// ============================================================================
// Invariant hoisting
// ============================================================================

/// Move what a loop's test recomputes identically on every trip into a new
/// block in front of the loop: `len` of a container, a field read, and the
/// arithmetic over them, when nothing the loop does can change the result.
pub(super) fn hoist_invariants(
    body: &mut MirFunctionBody,
    arity: usize,
    thread_local: &mut dyn FnMut(&MirFunctionBody, &Place) -> bool,
) {
    for _ in 0..body.blocks.len() {
        let Some(hoist) = find_hoist(body, arity, thread_local) else {
            return;
        };
        hoist_into_preheader(body, &hoist);
    }
}

struct Hoist {
    header: usize,
    entries: Vec<usize>,
    statements: Vec<(usize, usize)>,
}

struct LoopWrites {
    locals: FxHashSet<Local>,
    heap: memory::Resources,
    resizes: bool,
}

fn find_hoist(
    body: &MirFunctionBody,
    arity: usize,
    thread_local: &mut dyn FnMut(&MirFunctionBody, &Place) -> bool,
) -> Option<Hoist> {
    let entry = body.entry.0;
    let succs: Vec<Vec<usize>> = body
        .blocks
        .iter()
        .map(|block| {
            block
                .terminator
                .iter()
                .flat_map(Terminator::successors)
                .chain(block.unwind)
                .map(|b| b.0)
                .collect()
        })
        .collect();
    let rpo = reducible::reverse_postorder(entry, &succs);
    if !reducible::has_cycle(&succs, &rpo) {
        return None;
    }
    let idom = reducible::immediate_dominators(entry, &succs, &rpo);
    let dominates = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        if b == entry {
            return false;
        }
        b = idom[b];
    };
    let mut preds = vec![Vec::new(); body.blocks.len()];
    for &u in &rpo {
        for &v in &succs[u] {
            preds[v].push(u);
        }
    }
    let defs = super::count_local_defs(body);
    let model = memory::ClobberModel::for_body(body);

    for &header in &rpo {
        let head = &body.blocks[header];
        if header == entry || head.landing.is_some() {
            continue;
        }
        let (latches, entries): (Vec<usize>, Vec<usize>) = preds[header]
            .iter()
            .partition(|&&pred| dominates(header, pred));
        if latches.is_empty() || entries.is_empty() {
            continue;
        }
        let mut in_loop = vec![false; body.blocks.len()];
        in_loop[header] = true;
        let mut pending = latches;
        while let Some(block) = pending.pop() {
            if !in_loop[block] {
                in_loop[block] = true;
                pending.extend(&preds[block]);
            }
        }

        let mut test = vec![header];
        while let Some(Terminator::Goto { target }) =
            &body.blocks[*test.last().expect("the header")].terminator
        {
            let next = &body.blocks[target.0];
            if test.contains(&target.0)
                || preds[target.0].len() != 1
                || next.landing.is_some()
                || next.unwind != head.unwind
                || next.handling != head.handling
                || next.shielded != head.shielded
                || next.inline != head.inline
            {
                break;
            }
            test.push(target.0);
        }

        let writes = loop_writes(body, model, &in_loop);
        let mut hoisted: Vec<(usize, usize)> = Vec::new();
        let mut defined: FxHashSet<Local> = FxHashSet::default();
        let mut barrier = false;
        for &block in &test {
            for (index, statement) in body.blocks[block].statements.iter().enumerate() {
                let invariant = match &statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value,
                    } => {
                        let decl = &body.locals[local.0];
                        local.0 > arity
                            && decl.name.is_none()
                            && !decl.is_captured
                            && defs[local.0] == 1
                            && (!barrier || !memory::rvalue_can_trap(value))
                            && rvalue_is_invariant(body, value, &writes, &defined, thread_local)
                    }
                    _ => false,
                };
                if invariant {
                    if let StatementKind::Assign {
                        destination: Place::Local(local),
                        ..
                    } = &statement.kind
                    {
                        defined.insert(*local);
                    }
                    hoisted.push((block, index));
                } else {
                    let written = memory::statement_clobbers(model, &statement.kind);
                    let traps = matches!(
                        &statement.kind,
                        StatementKind::Assign { value, .. } if memory::rvalue_can_trap(value)
                    );
                    barrier |= traps
                        || written.order
                        || written.heap
                        || written.elements
                        || !written.fields.is_empty()
                        || !written.cells.is_empty();
                }
            }
        }

        let mut needed: FxHashSet<Local> = FxHashSet::default();
        let mut kept = Vec::new();
        for &(block, index) in hoisted.iter().rev() {
            let StatementKind::Assign {
                destination: Place::Local(local),
                value,
            } = &body.blocks[block].statements[index].kind
            else {
                unreachable!("only local assignments are hoisted");
            };
            if matches!(value, Rvalue::Use(_)) && !needed.contains(local) {
                continue;
            }
            memory::walk_rvalue_places(value, &mut |place| {
                needed.extend(place.base_local());
            });
            kept.push((block, index));
        }
        kept.reverse();
        if !kept.is_empty() {
            return Some(Hoist {
                header,
                entries,
                statements: kept,
            });
        }
    }
    None
}

fn loop_writes(
    body: &MirFunctionBody,
    model: memory::ClobberModel,
    in_loop: &[bool],
) -> LoopWrites {
    let mut writes = LoopWrites {
        locals: FxHashSet::default(),
        heap: memory::Resources::default(),
        resizes: false,
    };
    for block in body.blocks.iter().filter(|block| in_loop[block.id.0]) {
        if let Some(landing) = block.landing {
            writes.locals.insert(landing.error_local);
            writes.locals.insert(landing.context_local);
        }
        for statement in &block.statements {
            let written = memory::statement_clobbers(model, &statement.kind);
            let array_store = matches!(
                &statement.kind,
                StatementKind::Assign {
                    destination: Place::Index {
                        kind: IndexKind::Array,
                        ..
                    },
                    ..
                }
            );
            writes.resizes |= written.elements && !array_store;
            writes.locals.extend(&written.locals);
            writes.heap.extend(&written);
        }
        if let Some(terminator) = &block.terminator {
            let written = memory::terminator_clobbers(model, terminator);
            writes.resizes |= written.elements;
            writes.locals.extend(&written.locals);
            writes.heap.extend(&written);
        }
    }
    writes
}

fn place_is_invariant(
    body: &MirFunctionBody,
    place: &Place,
    writes: &LoopWrites,
    defined: &FxHashSet<Local>,
    thread_local: &mut dyn FnMut(&MirFunctionBody, &Place) -> bool,
) -> bool {
    match place {
        Place::Local(local) => !writes.locals.contains(local) || defined.contains(local),
        Place::Field { base, field } => {
            !writes.heap.heap
                && !writes.heap.fields.contains(field)
                && place_is_invariant(body, base, writes, defined, thread_local)
                && thread_local(body, base)
        }
        Place::Index { .. } | Place::Capture(_) | Place::Deref(_) => false,
    }
}

fn rvalue_is_invariant(
    body: &MirFunctionBody,
    value: &Rvalue,
    writes: &LoopWrites,
    defined: &FxHashSet<Local>,
    thread_local: &mut dyn FnMut(&MirFunctionBody, &Place) -> bool,
) -> bool {
    let mut operand = |operand: &Operand| match operand {
        Operand::Constant(_) => true,
        Operand::Copy(place) => place_is_invariant(body, place, writes, defined, thread_local),
        Operand::Move(_) => false,
    };
    match value {
        Rvalue::Use(value)
        | Rvalue::UnaryOp { operand: value, .. }
        | Rvalue::Convert { operand: value, .. } => operand(value),
        Rvalue::BinaryOp { left, right, .. } => operand(left) && operand(right),
        Rvalue::IsType { .. } => value.null_test().is_some_and(&mut operand),
        Rvalue::Len(place) => {
            !writes.heap.heap
                && !writes.resizes
                && place_is_invariant(body, place, writes, defined, thread_local)
                && thread_local(body, place)
        }
        _ => false,
    }
}

fn hoist_into_preheader(body: &mut MirFunctionBody, hoist: &Hoist) {
    let preheader = BlockId(body.blocks.len());
    let head = &body.blocks[hoist.header];
    let mut block = BasicBlock::new(preheader);
    block.span = head.span;
    block.unwind = head.unwind;
    block.handling = head.handling;
    block.shielded = head.shielded;
    block.inline = head.inline;
    block.terminator = Some(Terminator::Goto {
        target: BlockId(hoist.header),
    });
    for &(source, index) in &hoist.statements {
        let statement = &mut body.blocks[source].statements[index];
        block.statements.push(statement.clone());
        statement.kind = StatementKind::Nop;
    }
    for &(source, _) in &hoist.statements {
        body.blocks[source]
            .statements
            .retain(|statement| !matches!(statement.kind, StatementKind::Nop));
    }
    let mut redirect = FxHashMap::default();
    redirect.insert(BlockId(hoist.header), preheader);
    for &entry in &hoist.entries {
        if let Some(terminator) = &mut body.blocks[entry].terminator {
            super::rewrite_block_ids_in_terminator_with_map(terminator, &redirect);
        }
    }
    body.blocks.push(block);
}
