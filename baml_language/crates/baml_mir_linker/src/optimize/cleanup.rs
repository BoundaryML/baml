//! CFG cleanup, copy propagation, dead local elimination, closure-cell
//! release, and RPO block reordering over a [`MirFunctionBody`].
//!
//! Pure, Salsa-free port of the cleanup phases of
//! `baml_compiler2_mir::optimize`, plus linear-block chain merging and
//! uncaptured-cell demotion.

use std::{collections::VecDeque, convert::Infallible, ops::ControlFlow};

use baml_bcu::mir::{
    BasicBlock, BlockId, CellId, IntrinsicOp, Local, LocalUse, MirFunctionBody, MirVisitor,
    Operand, Place, PlaceUse, Rvalue, Statement, StatementKind, Terminator,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    apply_subst_to_statement, apply_subst_to_terminator, count_local_defs, count_local_uses,
    effects, for_each_place_in_statement, for_each_place_in_terminator, predecessors,
    rewrite_block_ids_in_terminator, rewrite_block_ids_in_terminator_with_map,
    rewrite_locals_in_statement, rewrite_locals_in_terminator, terminator_defined_local,
};

/// Remove explicit [`StatementKind::Nop`] statements.
pub(crate) fn strip_nops(body: &mut MirFunctionBody) {
    for block in &mut body.blocks {
        block
            .statements
            .retain(|stmt| !matches!(stmt.kind, StatementKind::Nop));
    }
}

/// Remove unreachable blocks via BFS from `body.entry`, preserving handler
/// `unwind` and `handling` targets and renumbering surviving blocks densely.
pub(crate) fn eliminate_dead_blocks(body: &mut MirFunctionBody) {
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
pub(crate) fn merge_passthrough_blocks(body: &mut MirFunctionBody) {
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

/// Merge full linear `A -> B -> C -> ...` goto chains in a single O(B + S)
/// pass whenever each successor has sole predecessor in the chain, is neither
/// `entry` nor a handler landing block, and carries identical metadata
/// (`inline`, `unwind`, `handling`, `shielded`).
pub(crate) fn merge_linear_blocks(body: &mut MirFunctionBody) {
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
pub(crate) fn propagate_copies(body: &mut MirFunctionBody, arity: usize) {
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

/// Whether a value of linked `RuntimeTy` is guaranteed not to be (or
/// transitively hold) an instance of a class implementing `baml.Cleanup`,
/// purely from its type structure.
fn runtime_ty_cannot_contain_cleanup(ty: &baml_bcu::mir::RuntimeTy) -> bool {
    use baml_bcu::mir::RuntimeTy;
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Uint8Array
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..)
        | RuntimeTy::Type
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst
        | RuntimeTy::Never => true,
        RuntimeTy::Future(val, err) => {
            runtime_ty_cannot_contain_cleanup(val) && runtime_ty_cannot_contain_cleanup(err)
        }
        RuntimeTy::List(elem) => runtime_ty_cannot_contain_cleanup(elem),
        RuntimeTy::Map { key, value } => {
            runtime_ty_cannot_contain_cleanup(key) && runtime_ty_cannot_contain_cleanup(value)
        }
        RuntimeTy::Tuple(elems) | RuntimeTy::Union(elems) => {
            elems.iter().all(runtime_ty_cannot_contain_cleanup)
        }
        RuntimeTy::Class(..)
        | RuntimeTy::Interface(..)
        | RuntimeTy::Function { .. }
        | RuntimeTy::TypeAlias(_)
        | RuntimeTy::TypeVar(_)
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Unknown => false,
    }
}

/// Simplify `IntrinsicOp::KeepAlive` barriers so they do not pin dead copies,
/// constants, non-cleanup primitives, or inlined closures (and their captured
/// cells).
pub(crate) fn simplify_keep_alives(body: &mut MirFunctionBody, arity: usize) {
    #[derive(Clone)]
    enum KeepAliveDef {
        Const,
        Alias(Local),
        Closure(Vec<Place>),
    }

    let has_keep_alive = body.blocks.iter().any(|b| {
        b.statements.iter().any(|s| {
            matches!(
                s.kind,
                StatementKind::Intrinsic {
                    op: IntrinsicOp::KeepAlive,
                    ..
                }
            )
        })
    });
    if !has_keep_alive {
        return;
    }

    let n = body.locals.len();
    let defs = count_local_defs(body);
    let is_immutable_local = |l: Local| {
        !body.locals[l.0].is_captured
            && if l.0 == 0 {
                false
            } else if l.0 <= arity {
                defs[l.0] == 0
            } else {
                defs[l.0] == 1
            }
    };

    let mut fresh_cells: Vec<Vec<(BlockId, usize)>> = vec![Vec::new(); n];
    let mut entry_deref_written = vec![false; n];
    for block in &body.blocks {
        for (idx, stmt) in block.statements.iter().enumerate() {
            match &stmt.kind {
                StatementKind::FreshCell { local, .. } => {
                    fresh_cells[local.0].push((block.id, idx));
                }
                StatementKind::Assign {
                    destination: Place::Deref(CellId::Local(local)),
                    ..
                } if block.id == body.entry => {
                    entry_deref_written[local.0] = true;
                }
                _ => {}
            }
        }
    }

    let reachable_after = |start: BlockId| -> FxHashSet<BlockId> {
        let mut seen = FxHashSet::default();
        let mut queue = VecDeque::new();
        if let Some(term) = &body.blocks[start.0].terminator {
            for succ in term.successors() {
                if seen.insert(succ) {
                    queue.push_back(succ);
                }
            }
        }
        if let Some(unwind) = body.blocks[start.0].unwind
            && seen.insert(unwind)
        {
            queue.push_back(unwind);
        }
        while let Some(bid) = queue.pop_front() {
            let blk = &body.blocks[bid.0];
            if let Some(term) = &blk.terminator {
                for succ in term.successors() {
                    if seen.insert(succ) {
                        queue.push_back(succ);
                    }
                }
            }
            if let Some(unwind) = blk.unwind
                && seen.insert(unwind)
            {
                queue.push_back(unwind);
            }
        }
        seen
    };

    let mut single_def: Vec<Option<KeepAliveDef>> = vec![None; n];
    for block in &body.blocks {
        let mut block_deref_written: FxHashSet<Local> = FxHashSet::default();
        let mut succ_reachable: Option<FxHashSet<BlockId>> = None;
        for (idx, stmt) in block.statements.iter().enumerate() {
            match &stmt.kind {
                StatementKind::Assign {
                    destination: Place::Deref(CellId::Local(local)),
                    ..
                } => {
                    block_deref_written.insert(*local);
                }
                StatementKind::Assign {
                    destination: Place::Local(dest),
                    value,
                } if dest.0 > arity && defs[dest.0] == 1 && !body.locals[dest.0].is_captured => {
                    match value {
                        Rvalue::Use(Operand::Constant(_)) | Rvalue::Widen(Operand::Constant(_)) => {
                            single_def[dest.0] = Some(KeepAliveDef::Const);
                        }
                        Rvalue::Use(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )
                        | Rvalue::Widen(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        ) if *src != *dest && is_immutable_local(*src) => {
                            single_def[dest.0] = Some(KeepAliveDef::Alias(*src));
                        }
                        Rvalue::MakeClosure { captures, .. } => {
                            let mut cap_places = Vec::with_capacity(captures.len());
                            let mut all_safe = true;
                            for cap in captures {
                                let (Operand::Copy(Place::Local(c))
                                | Operand::Move(Place::Local(c))) = cap
                                else {
                                    all_safe = false;
                                    break;
                                };
                                if *c == *dest {
                                    all_safe = false;
                                    break;
                                }
                                if body.locals[c.0].is_captured {
                                    let initialized = c.0 <= arity
                                        || block_deref_written.contains(c)
                                        || (block.id != body.entry && entry_deref_written[c.0]);
                                    if !initialized {
                                        all_safe = false;
                                        break;
                                    }
                                    let reach = succ_reachable
                                        .get_or_insert_with(|| reachable_after(block.id));
                                    let reallocated =
                                        fresh_cells[c.0].iter().any(|&(fc_blk, fc_idx)| {
                                            (fc_blk == block.id && fc_idx > idx)
                                                || reach.contains(&fc_blk)
                                        });
                                    if reallocated {
                                        all_safe = false;
                                        break;
                                    }
                                    cap_places.push(Place::Deref(CellId::Local(*c)));
                                } else if is_immutable_local(*c) {
                                    cap_places.push(Place::Local(*c));
                                } else {
                                    all_safe = false;
                                    break;
                                }
                            }
                            if all_safe {
                                single_def[dest.0] = Some(KeepAliveDef::Closure(cap_places));
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    let place_local = |p: &Place| -> Option<Local> {
        match p {
            Place::Local(l) => Some(*l),
            Place::Deref(CellId::Local(l)) => Some(*l),
            _ => None,
        }
    };

    for block in &mut body.blocks {
        let mut seen_places: FxHashSet<Place> = FxHashSet::default();
        let mut new_stmts = Vec::with_capacity(block.statements.len());
        for stmt in std::mem::take(&mut block.statements) {
            let StatementKind::Intrinsic {
                op: IntrinsicOp::KeepAlive,
                ref args,
            } = stmt.kind
            else {
                if !matches!(stmt.kind, StatementKind::Nop) {
                    // Never deduplicate a later KeepAlive across an intervening
                    // statement (e.g. an allocation, call, or store).
                    seen_places.clear();
                }
                new_stmts.push(stmt);
                continue;
            };
            let span = stmt.span;
            match args.as_slice() {
                [Operand::Constant(_)] => {}
                [Operand::Copy(Place::Local(start)) | Operand::Move(Place::Local(start))] => {
                    let mut cur = *start;
                    let mut hops = 0;
                    let mut dropped = false;
                    let mut expanded: Option<&[Place]> = None;
                    while hops < n {
                        hops += 1;
                        match &single_def[cur.0] {
                            Some(KeepAliveDef::Const) => {
                                dropped = true;
                                break;
                            }
                            Some(KeepAliveDef::Alias(next)) => {
                                cur = *next;
                            }
                            Some(KeepAliveDef::Closure(places)) => {
                                expanded = Some(places.as_slice());
                                break;
                            }
                            None => break,
                        }
                    }
                    if dropped {
                        continue;
                    }
                    if let Some(places) = expanded {
                        for place in places {
                            if place_local(place).is_some_and(|l| {
                                runtime_ty_cannot_contain_cleanup(&body.locals[l.0].ty)
                            }) {
                                continue;
                            }
                            if seen_places.insert(place.clone()) {
                                new_stmts.push(Statement {
                                    kind: StatementKind::Intrinsic {
                                        op: IntrinsicOp::KeepAlive,
                                        args: vec![Operand::Copy(place.clone())],
                                    },
                                    span,
                                });
                            }
                        }
                    } else if !runtime_ty_cannot_contain_cleanup(&body.locals[cur.0].ty) {
                        let place = Place::Local(cur);
                        if seen_places.insert(place.clone()) {
                            new_stmts.push(Statement {
                                kind: StatementKind::Intrinsic {
                                    op: IntrinsicOp::KeepAlive,
                                    args: vec![Operand::Copy(place)],
                                },
                                span,
                            });
                        }
                    }
                }
                [Operand::Copy(place) | Operand::Move(place)] => {
                    if place_local(place)
                        .is_some_and(|l| runtime_ty_cannot_contain_cleanup(&body.locals[l.0].ty))
                    {
                        continue;
                    }
                    if seen_places.insert(place.clone()) {
                        new_stmts.push(stmt);
                    }
                }
                _ => new_stmts.push(stmt),
            }
        }
        block.statements = new_stmts;
    }
}

/// Demote captured locals that no remaining `MakeClosure` captures back into
/// plain locals.
pub(crate) fn release_body_cells(body: &mut MirFunctionBody) {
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

/// Remove dead locals and renumber surviving locals densely, pinning
/// potentially trapping dead assignments with an explicit `Drop`.
pub(crate) fn eliminate_dead_locals(body: &mut MirFunctionBody, arity: usize) {
    let mut uses = count_local_uses(body);

    // Fast path: if every local above `_0` and parameters is already used,
    // no local can be dead and we can skip building `effects::Analysis`.
    if (arity + 1..body.locals.len()).all(|i| uses[i] > 0) {
        return;
    }

    let effects = effects::Analysis::new(body);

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
/// handler landing blocks.
pub(crate) fn reorder_blocks_rpo(body: &mut MirFunctionBody) {
    let num_blocks = body.blocks.len();
    if num_blocks <= 1 {
        return;
    }

    let mut visited = vec![false; num_blocks];
    let mut post_order: Vec<BlockId> = Vec::with_capacity(num_blocks);
    let mut stack: Vec<(BlockId, bool)> = vec![(body.entry, false)];
    for (handler, _) in body.handlers() {
        stack.push((handler, false));
    }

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

        let block = &body.blocks[block_id.0];
        if let Some(handling) = block.handling
            && !visited[handling.0]
        {
            stack.push((handling, false));
        }
        if let Some(unwind) = block.unwind
            && !visited[unwind.0]
        {
            stack.push((unwind, false));
        }
        if let Some(term) = &block.terminator {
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
