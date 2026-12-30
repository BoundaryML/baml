//! Simplification of [`IntrinsicOp::KeepAlive`] barriers.

use std::collections::VecDeque;

use rustc_hash::FxHashSet;

use super::{
    BlockId, CellId, IntrinsicOp, Local, MirFunctionBody, Operand, Place, RuntimeTy, Rvalue,
    Statement, StatementKind, count_local_defs,
};

/// Simplify `IntrinsicOp::KeepAlive` barriers so they do not pin dead copies,
/// constants, non-cleanup primitives, or inlined closures (and their captured
/// cells):
/// - Drop `KeepAlive` on constants and definitely-non-cleanup types.
/// - Forward `KeepAlive` through single-def copy/widen aliases to immutable
///   sources.
/// - Forward `KeepAlive` on a single-def `MakeClosure` onto its captured
///   locals/cells (when no `FreshCell` can reallocate those cells afterwards),
///   so dead closures can be eliminated and their cells unboxed while still
///   keeping any captured `Cleanup` values rooted.
/// - Deduplicate identical `KeepAlive` places within the same block.
///
/// Returns whether the body changed.
pub fn simplify_keep_alives(body: &mut MirFunctionBody, arity: usize) -> bool {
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
        return false;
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
        let mut block_deref_written = FxHashSet::default();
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

    let mut changed = false;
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
            let before = stmt.kind.clone();
            let kept = new_stmts.len();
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
                        // Rooting a constant does nothing.
                    } else if let Some(places) = expanded {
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
                    if !place_local(place)
                        .is_some_and(|l| runtime_ty_cannot_contain_cleanup(&body.locals[l.0].ty))
                        && seen_places.insert(place.clone())
                    {
                        new_stmts.push(stmt);
                    }
                }
                _ => new_stmts.push(stmt),
            }
            changed |= !matches!(&new_stmts[kept..], [after] if after.kind == before);
        }
        block.statements = new_stmts;
    }
    changed
}

/// Whether a value of `RuntimeTy` is guaranteed not to be (or transitively
/// hold) an instance of a class implementing `baml.Cleanup`, purely from its
/// type structure without needing linked class tables.
fn runtime_ty_cannot_contain_cleanup(ty: &RuntimeTy) -> bool {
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
