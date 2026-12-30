//! Optimization passes over a [`MirFunctionBody`] that need no symbol lookup,
//! shared by the compiler's per-function optimizer (`baml_compiler2_mir`) and
//! the post-link one (`baml_mir_linker`).
//!
//! A pass that either driver repeats until nothing is left to do returns
//! whether it changed the body, and says so only when it did: a pass that
//! reported a change it had not made would never let the driver stop.
//!
//! The two judge index traps differently ([`IndexTraps`](super::memory::IndexTraps)), so a pass
//! that depends on it takes the caller's [`ClobberModel`](super::memory::ClobberModel).

pub mod cleanup;
pub mod inline;
pub mod keep_alive;
pub mod loops;
pub mod redundancy;
pub mod scalar_replace;
pub mod values;

use std::{convert::Infallible, ops::ControlFlow};

use rustc_hash::FxHashMap;

use super::{
    BlockId, BlockUse, CellId, IntrinsicOp, Local, LocalUse, MirFunctionBody, MirVisitor,
    MirVisitorMut, Operand, Place, PlaceUse, RuntimeTy, Rvalue, Statement, StatementKind,
    Terminator,
};

/// Each block's deduplicated predecessors. A block's `unwind` handler is a
/// successor of it.
pub fn predecessors(body: &MirFunctionBody) -> Vec<Vec<BlockId>> {
    let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); body.blocks.len()];
    for block in &body.blocks {
        let succs = block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind);
        for succ in succs {
            if !preds[succ.0].contains(&block.id) {
                preds[succ.0].push(block.id);
            }
        }
    }
    preds
}

/// Whether `kind` writes `local` or a projection rooted in `local`.
pub fn defines(kind: &StatementKind, local: Local) -> bool {
    match kind {
        StatementKind::Assign { destination, .. } => destination.base_local() == Some(local),
        StatementKind::FreshCell { local: cell, .. } => *cell == local,
        StatementKind::Intrinsic { .. }
        | StatementKind::VirtualFieldStore { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => false,
    }
}

/// The place a call-like terminator writes its result to (`Spawn`'s future).
pub const fn call_destination(terminator: &Terminator) -> Option<&Place> {
    match terminator {
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::Await { destination, .. }
        | Terminator::HeapCall { destination, .. } => Some(destination),
        Terminator::Spawn { future, .. } => Some(future),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::NarrowBind { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => None,
    }
}

/// The local `terminator` writes, or whose projection it writes.
pub fn terminator_defined_local(terminator: &Terminator) -> Option<Local> {
    match terminator {
        Terminator::NarrowBind { destination, .. } => Some(*destination),
        _ => call_destination(terminator).and_then(Place::base_local),
    }
}

/// Whether `terminator` writes `local` or a projection rooted in `local`.
pub fn terminator_defines(terminator: &Terminator, local: Local) -> bool {
    terminator_defined_local(terminator) == Some(local)
}

/// Count definition sites for each local across all blocks: assignments
/// (by `base_local`), `FreshCell`, terminator destinations (by `base_local`),
/// and handler landing slots.
pub fn count_local_defs(body: &MirFunctionBody) -> Vec<usize> {
    let mut defs = vec![0usize; body.locals.len()];
    for (_, landing) in body.handlers() {
        defs[landing.error_local.0] += 1;
        defs[landing.context_local.0] += 1;
    }
    for block in &body.blocks {
        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, .. } => {
                    if let Some(local) = destination.base_local() {
                        defs[local.0] += 1;
                    }
                }
                StatementKind::FreshCell { local, .. } => defs[local.0] += 1,
                StatementKind::Intrinsic { .. }
                | StatementKind::VirtualFieldStore { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
            }
        }
        if let Some(dest) = block.terminator.as_ref().and_then(terminator_defined_local) {
            defs[dest.0] += 1;
        }
    }
    defs
}

/// Reports every local a statement or terminator reads: every [`LocalUse`]
/// except a bare-local write, a `NarrowBind` binding, and handler landing
/// slots (which [`count_local_uses`] counts separately).
struct ReadLocals<F>(F);

impl<F: FnMut(Local)> MirVisitor<'_> for ReadLocals<F> {
    fn visit_local(&mut self, local: &Local, use_: LocalUse) -> ControlFlow<Infallible> {
        if !matches!(
            use_,
            LocalUse::Whole(PlaceUse::Write) | LocalUse::Bind | LocalUse::Landing
        ) {
            (self.0)(*local);
        }
        ControlFlow::Continue(())
    }
}

/// Visit every read local in a single statement without allocating.
pub fn for_each_read_local_in_statement(stmt: &Statement, f: &mut impl FnMut(Local)) {
    let ControlFlow::Continue(()) = ReadLocals(f).visit_statement_kind(&stmt.kind);
}

/// Visit every read local in a single terminator without allocating.
pub fn for_each_read_local_in_terminator(term: &Terminator, f: &mut impl FnMut(Local)) {
    let ControlFlow::Continue(()) = ReadLocals(f).visit_terminator(term);
}

/// Count local read uses in a single statement.
pub fn count_in_statement(stmt: &Statement, uses: &mut [usize]) {
    for_each_read_local_in_statement(stmt, &mut |local| uses[local.0] += 1);
}

/// Count local read uses in a single terminator.
pub fn count_in_terminator(term: &Terminator, uses: &mut [usize]) {
    for_each_read_local_in_terminator(term, &mut |local| uses[local.0] += 1);
}

/// Count reads of every local across `body` (a bare `Place::Local` write is not
/// counted, while reads in projections, derefs, operands, `FreshCell`, and
/// handler landing slots are).
pub fn count_local_uses(body: &MirFunctionBody) -> Vec<usize> {
    let mut uses = vec![0usize; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.statements {
            count_in_statement(stmt, &mut uses);
        }
        if let Some(term) = &block.terminator {
            count_in_terminator(term, &mut uses);
        }
    }
    for (_, landing) in body.handlers() {
        uses[landing.error_local.0] += 1;
        uses[landing.context_local.0] += 1;
    }
    uses
}

fn apply_subst_to_operand(op: &mut Operand, subst: &FxHashMap<Local, Operand>) -> bool {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if let Some(new_op) = subst.get(l).cloned() {
                *op = new_op;
                true
            } else {
                false
            }
        }
        Operand::Copy(p) | Operand::Move(p) => apply_subst_to_place_locals(p, subst),
        Operand::Constant(_) => false,
    }
}

fn apply_subst_to_place_locals(p: &mut Place, subst: &FxHashMap<Local, Operand>) -> bool {
    match p {
        Place::Local(l) => {
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(l)
                && *l != *new_l
            {
                *l = *new_l;
                true
            } else {
                false
            }
        }
        Place::Capture(_) => false,
        Place::Deref(cell) => {
            if let Some(local) = cell.local() {
                debug_assert!(!subst.contains_key(&local), "substituting captured {local}");
            }
            false
        }
        Place::Field { base, .. } => apply_subst_to_place_locals(base, subst),
        Place::Index { base, index, .. } => {
            let mut changed = false;
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(index).cloned()
                && *index != new_l
            {
                *index = new_l;
                changed = true;
            }
            changed |= apply_subst_to_place_locals(base, subst);
            changed
        }
    }
}

/// Substitutes read operands and the locals of read places; destinations are
/// left alone.
struct ApplySubst<'a> {
    subst: &'a FxHashMap<Local, Operand>,
    changed: bool,
}

impl MirVisitorMut for ApplySubst<'_> {
    fn visit_operand(&mut self, operand: &mut Operand) {
        self.changed |= apply_subst_to_operand(operand, self.subst);
    }

    fn visit_place(&mut self, place: &mut Place, use_: PlaceUse) {
        if matches!(use_, PlaceUse::Read) {
            self.changed |= apply_subst_to_place_locals(place, self.subst);
        }
    }
}

pub fn apply_subst_to_statement(stmt: &mut Statement, subst: &FxHashMap<Local, Operand>) -> bool {
    let mut visitor = ApplySubst {
        subst,
        changed: false,
    };
    visitor.visit_statement_kind(&mut stmt.kind);
    visitor.changed
}

pub fn apply_subst_to_terminator(term: &mut Terminator, subst: &FxHashMap<Local, Operand>) -> bool {
    let mut visitor = ApplySubst {
        subst,
        changed: false,
    };
    visitor.visit_terminator(term);
    visitor.changed
}

/// Reports every block a terminator can transfer to (successors and unwind).
struct BlockRefs<F>(F);

impl<F: FnMut(&mut BlockId)> MirVisitorMut for BlockRefs<F> {
    fn visit_block_ref(&mut self, block: &mut BlockId, _use: BlockUse) {
        (self.0)(block);
    }
}

/// Rewrite all [`BlockId`] references in `term` using a dense slice map.
pub fn rewrite_block_ids_in_terminator(term: &mut Terminator, map: &[Option<BlockId>]) {
    BlockRefs(|id: &mut BlockId| {
        *id = map[id.0].expect("successor block must be mapped");
    })
    .visit_terminator(term);
}

/// Rewrite [`BlockId`] references in `term` using a sparse redirect map.
/// Returns whether any changed.
pub fn rewrite_block_ids_in_terminator_with_map(
    term: &mut Terminator,
    map: &FxHashMap<BlockId, BlockId>,
) -> bool {
    let mut changed = false;
    BlockRefs(|id: &mut BlockId| {
        if let Some(&new_id) = map.get(id) {
            changed |= *id != new_id;
            *id = new_id;
        }
    })
    .visit_terminator(term);
    changed
}

/// Reports every whole place (not the places nested in it).
struct Places<F>(F);

impl<F: FnMut(&mut Place)> MirVisitorMut for Places<F> {
    fn visit_place(&mut self, place: &mut Place, _use: PlaceUse) {
        (self.0)(place);
    }
}

/// Visit every [`Place`] appearing in `stmt` mutably.
pub fn for_each_place_in_statement(stmt: &mut Statement, f: &mut impl FnMut(&mut Place)) {
    Places(f).visit_statement_kind(&mut stmt.kind);
}

/// Visit every [`Place`] appearing in `term` mutably.
pub fn for_each_place_in_terminator(term: &mut Terminator, f: &mut impl FnMut(&mut Place)) {
    Places(f).visit_terminator(term);
}

/// Renames locals through a dense `old -> Some(new)` map, which must hold
/// every local it meets.
struct RewriteLocals<'a>(&'a [Option<Local>]);

impl MirVisitorMut for RewriteLocals<'_> {
    fn visit_local(&mut self, local: &mut Local, _use: LocalUse) {
        *local = self.0[local.0].expect("local must have been kept");
    }
}

/// Rewrite all [`Local`] references in `stmt` using `map`.
pub fn rewrite_locals_in_statement(stmt: &mut Statement, map: &[Option<Local>]) {
    RewriteLocals(map).visit_statement_kind(&mut stmt.kind);
}

/// Rewrite all [`Local`] references in `term` using `map`.
pub fn rewrite_locals_in_terminator(term: &mut Terminator, map: &[Option<Local>]) {
    RewriteLocals(map).visit_terminator(term);
}
