//! Pure, Salsa-free parallel post-link MIR optimization passes.
//!
//! Operates directly on a [`LinkedMirProgram`] whose every symbol ID
//! (`TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`) is already global:
//!
//! 1. **Open-world coherence devirtualization** ([`devirtualize`], O1 & O2):
//!    traces interface receivers to fully concrete class literals and rewrites
//!    matching `VirtualCall`s and `VirtualFieldAccess`es using `program.impl_rules`.
//! 2. **Cross-package parallel inlining** ([`inline`], O2):
//!    inlines small direct calls, stdlib `loop_form`s (with `native: true`),
//!    and direct closure calls in parallel against an immutable pre-inlining
//!    snapshot of `program.funcs`.
//! 3. **Post-inline CFG cleanup** ([`cleanup`], O1 & O2):
//!    prunes unreachable blocks, collapses trivial goto chains, removes dead
//!    compiler temporaries, and releases uncaptured closure cells.

pub(crate) mod cleanup;
pub(crate) mod devirtualize;
pub(crate) mod inline;

use std::cmp::Ordering;

use baml_base::Name;
use baml_bcu::mir::{
    AggregateKind, BlockId, BoundFrame, CellId, Local, MirFunctionBody, Operand, OptLevel, Place,
    RuntimeInterface, RuntimeTy, Rvalue, Statement, StatementKind, Terminator, TyTemplate,
    TyTemplateInterface, TypeTest,
};
use rustc_hash::FxHashMap;

use crate::types::LinkedMirProgram;

/// Optimize `program` in place according to `opt`.
///
/// - `OptLevel::Zero`: no-op.
/// - `OptLevel::One`: parallel open-world devirtualization + CFG cleanup.
/// - `OptLevel::Two`: parallel open-world devirtualization + cross-package
///   parallel inlining (including stdlib `loop_form` and closure inlining) +
///   CFG cleanup.
pub fn optimize(program: &mut LinkedMirProgram, opt: OptLevel) {
    if opt == OptLevel::Zero {
        return;
    }

    devirtualize::devirtualize_program(program);

    if opt >= OptLevel::Two {
        inline::inline_program(program);
    }

    cleanup::cleanup_program(program);

    if cfg!(debug_assertions)
        && let Err(err) = program.validate()
    {
        panic!("LinkedMirProgram invariant violated after optimize({opt:?}): {err}");
    }
}

// ============================================================================
// Shared pure MIR walkers & rewriters
// ============================================================================

/// Each block's deduplicated predecessors. A block's `unwind` handler is a
/// successor of it.
pub(crate) fn predecessors(body: &MirFunctionBody) -> Vec<Vec<BlockId>> {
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
pub(crate) fn defines(kind: &StatementKind, local: Local) -> bool {
    match kind {
        StatementKind::Assign { destination, .. } => destination.base_local() == Some(local),
        StatementKind::FreshCell { local: cell, .. } => *cell == local,
        StatementKind::Drop(_)
        | StatementKind::Intrinsic { .. }
        | StatementKind::VirtualFieldStore { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => false,
    }
}

/// Return the explicit unwind target block of `term`, if any.
pub(crate) const fn terminator_unwind(term: &Terminator) -> Option<BlockId> {
    match term {
        Terminator::Call { unwind, .. }
        | Terminator::CallValue { unwind, .. }
        | Terminator::VirtualCall { unwind, .. }
        | Terminator::Await { unwind, .. }
        | Terminator::AwaitAny { unwind, .. } => *unwind,
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::NarrowBind { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Spawn { .. }
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => None,
    }
}

/// Whether `terminator` writes `local` or a projection rooted in `local`.
pub(crate) fn terminator_defines(terminator: &Terminator, local: Local) -> bool {
    match terminator {
        Terminator::NarrowBind { destination, .. } => *destination == local,
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::Await { destination, .. }
        | Terminator::AwaitAny { destination, .. }
        | Terminator::Spawn {
            future: destination,
            ..
        } => destination.base_local() == Some(local),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => false,
    }
}

/// Count direct definitions of each local across `body` (assignments,
/// `FreshCell`, `landing` slots, and terminator destinations).
pub(crate) fn count_local_defs(body: &MirFunctionBody) -> Vec<usize> {
    let mut defs = vec![0usize; body.locals.len()];
    for block in &body.blocks {
        if let Some(landing) = block.landing {
            defs[landing.error_local.0] += 1;
            defs[landing.context_local.0] += 1;
        }
        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::Assign {
                    destination: Place::Local(l),
                    ..
                }
                | StatementKind::FreshCell { local: l, .. } => defs[l.0] += 1,
                StatementKind::Assign { .. }
                | StatementKind::Drop(_)
                | StatementKind::Intrinsic { .. }
                | StatementKind::VirtualFieldStore { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
            }
        }
        if let Some(term) = &block.terminator {
            match term {
                Terminator::NarrowBind { destination, .. } => defs[destination.0] += 1,
                Terminator::Call {
                    destination: Place::Local(l),
                    ..
                }
                | Terminator::CallValue {
                    destination: Place::Local(l),
                    ..
                }
                | Terminator::VirtualCall {
                    destination: Place::Local(l),
                    ..
                }
                | Terminator::Await {
                    destination: Place::Local(l),
                    ..
                }
                | Terminator::AwaitAny {
                    destination: Place::Local(l),
                    ..
                }
                | Terminator::Spawn {
                    future: Place::Local(l),
                    ..
                } => defs[l.0] += 1,
                _ => {}
            }
        }
    }
    defs
}

fn count_place_reads(place: &Place, counts: &mut [usize]) {
    match place {
        Place::Local(l) => counts[l.0] += 1,
        Place::Field { base, .. } => count_place_reads(base, counts),
        Place::Index { base, index, .. } => {
            count_place_reads(base, counts);
            counts[index.0] += 1;
        }
        Place::Capture(_) => {}
        Place::Deref(CellId::Local(l)) => counts[l.0] += 1,
        Place::Deref(CellId::Capture(_)) => {}
    }
}

/// Count projection-base / index reads inside a destination place (does not
/// count a bare `Place::Local(l)` write as a read of `l`).
fn count_destination_reads(place: &Place, counts: &mut [usize]) {
    match place {
        Place::Local(_) | Place::Capture(_) => {}
        Place::Deref(CellId::Local(l)) => counts[l.0] += 1,
        Place::Deref(CellId::Capture(_)) => {}
        Place::Field { base, .. } => count_place_reads(base, counts),
        Place::Index { base, index, .. } => {
            count_place_reads(base, counts);
            counts[index.0] += 1;
        }
    }
}

fn count_operand_reads(op: &Operand, counts: &mut [usize]) {
    match op {
        Operand::Copy(p) | Operand::Move(p) => count_place_reads(p, counts),
        Operand::Constant(_) => {}
    }
}

fn count_rvalue_reads(rv: &Rvalue, counts: &mut [usize]) {
    match rv {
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
        | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => count_operand_reads(op, counts),
        Rvalue::BinaryOp { left, right, .. } => {
            count_operand_reads(left, counts);
            count_operand_reads(right, counts);
        }
        Rvalue::ConcatStrings(ops)
        | Rvalue::Array(_, ops)
        | Rvalue::Aggregate { fields: ops, .. }
        | Rvalue::MakeClosure { captures: ops, .. }
        | Rvalue::MakeVirtualFunction { type_args: ops, .. } => {
            for op in ops {
                count_operand_reads(op, counts);
            }
        }
        Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                count_operand_reads(k, counts);
                count_operand_reads(v, counts);
            }
        }
        Rvalue::IsOmitted(p)
        | Rvalue::Take(p)
        | Rvalue::Discriminant(p)
        | Rvalue::TypeTag(p)
        | Rvalue::Len(p) => count_place_reads(p, counts),
        Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::LoadType(_)
        | Rvalue::CurrentPackage => {}
    }
}

/// Count reads of every local across `body` (a bare `Place::Local` write is not
/// counted, while reads in projections, derefs, operands, and `Drop` are).
pub(crate) fn count_local_uses(body: &MirFunctionBody) -> Vec<usize> {
    let mut uses = vec![0usize; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    count_destination_reads(destination, &mut uses);
                    count_rvalue_reads(value, &mut uses);
                }
                StatementKind::Drop(p) => count_place_reads(p, &mut uses),
                StatementKind::FreshCell { local, carry_value } => {
                    if *carry_value {
                        uses[local.0] += 1;
                    }
                }
                StatementKind::Intrinsic { args, .. } => {
                    for a in args {
                        count_operand_reads(a, &mut uses);
                    }
                }
                StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    count_operand_reads(receiver, &mut uses);
                    count_operand_reads(value, &mut uses);
                }
                StatementKind::StoreGlobal { value, .. } => {
                    count_operand_reads(value, &mut uses);
                }
                StatementKind::Nop => {}
            }
        }
        if let Some(term) = &block.terminator {
            match term {
                Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
                Terminator::Branch { condition, .. } => count_operand_reads(condition, &mut uses),
                Terminator::NarrowBind { source, .. } => count_operand_reads(source, &mut uses),
                Terminator::Switch { discriminant, .. } => {
                    count_operand_reads(discriminant, &mut uses);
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
                    count_operand_reads(callee, &mut uses);
                    for a in args {
                        count_operand_reads(a, &mut uses);
                    }
                    count_destination_reads(destination, &mut uses);
                }
                Terminator::VirtualCall {
                    args, destination, ..
                } => {
                    for a in args {
                        count_operand_reads(a, &mut uses);
                    }
                    count_destination_reads(destination, &mut uses);
                }
                Terminator::Spawn { plan, future, .. } => {
                    count_operand_reads(plan, &mut uses);
                    count_destination_reads(future, &mut uses);
                }
                Terminator::Await {
                    future,
                    destination,
                    ..
                } => {
                    count_place_reads(future, &mut uses);
                    count_destination_reads(destination, &mut uses);
                }
                Terminator::AwaitAny {
                    futures,
                    destination,
                    ..
                } => {
                    count_operand_reads(futures, &mut uses);
                    count_destination_reads(destination, &mut uses);
                }
                Terminator::Throw { value } => count_operand_reads(value, &mut uses),
                Terminator::Rethrow { value, context } => {
                    count_operand_reads(value, &mut uses);
                    count_operand_reads(context, &mut uses);
                }
            }
        }
    }
    uses
}

fn for_each_place_in_operand(op: &mut Operand, f: &mut impl FnMut(&mut Place)) {
    match op {
        Operand::Copy(p) | Operand::Move(p) => f(p),
        Operand::Constant(_) => {}
    }
}

fn for_each_place_in_rvalue(rv: &mut Rvalue, f: &mut impl FnMut(&mut Place)) {
    match rv {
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
            for_each_place_in_operand(op, f);
        }
        Rvalue::BinaryOp { left, right, .. } => {
            for_each_place_in_operand(left, f);
            for_each_place_in_operand(right, f);
        }
        Rvalue::ConcatStrings(ops)
        | Rvalue::Array(_, ops)
        | Rvalue::Aggregate { fields: ops, .. }
        | Rvalue::MakeClosure { captures: ops, .. }
        | Rvalue::MakeVirtualFunction { type_args: ops, .. } => {
            for op in ops {
                for_each_place_in_operand(op, f);
            }
        }
        Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                for_each_place_in_operand(k, f);
                for_each_place_in_operand(v, f);
            }
        }
        Rvalue::IsOmitted(p)
        | Rvalue::Take(p)
        | Rvalue::Discriminant(p)
        | Rvalue::TypeTag(p)
        | Rvalue::Len(p) => f(p),
        Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::LoadType(_)
        | Rvalue::CurrentPackage => {}
    }
}

/// Visit every [`Place`] appearing in `stmt` mutably.
pub(crate) fn for_each_place_in_statement(stmt: &mut Statement, f: &mut impl FnMut(&mut Place)) {
    match &mut stmt.kind {
        StatementKind::Assign { destination, value } => {
            f(destination);
            for_each_place_in_rvalue(value, f);
        }
        StatementKind::Drop(p) => f(p),
        StatementKind::FreshCell { .. } | StatementKind::Nop => {}
        StatementKind::Intrinsic { args, .. } => {
            for a in args {
                for_each_place_in_operand(a, f);
            }
        }
        StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            for_each_place_in_operand(receiver, f);
            for_each_place_in_operand(value, f);
        }
        StatementKind::StoreGlobal { value, .. } => for_each_place_in_operand(value, f),
    }
}

/// Visit every [`Place`] appearing in `term` mutably.
pub(crate) fn for_each_place_in_terminator(term: &mut Terminator, f: &mut impl FnMut(&mut Place)) {
    match term {
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
        Terminator::Branch { condition, .. } => for_each_place_in_operand(condition, f),
        Terminator::NarrowBind { source, .. } => for_each_place_in_operand(source, f),
        Terminator::Switch { discriminant, .. } => for_each_place_in_operand(discriminant, f),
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
            for_each_place_in_operand(callee, f);
            for a in args {
                for_each_place_in_operand(a, f);
            }
            f(destination);
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            for a in args {
                for_each_place_in_operand(a, f);
            }
            f(destination);
        }
        Terminator::Spawn { plan, future, .. } => {
            for_each_place_in_operand(plan, f);
            f(future);
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            f(future);
            f(destination);
        }
        Terminator::AwaitAny {
            futures,
            destination,
            ..
        } => {
            for_each_place_in_operand(futures, f);
            f(destination);
        }
        Terminator::Throw { value } => for_each_place_in_operand(value, f),
        Terminator::Rethrow { value, context } => {
            for_each_place_in_operand(value, f);
            for_each_place_in_operand(context, f);
        }
    }
}

fn rewrite_local(local: &mut Local, map: &[Option<Local>]) {
    if let Some(new_local) = map[local.0] {
        *local = new_local;
    }
}

fn rewrite_place_locals(place: &mut Place, map: &[Option<Local>]) {
    match place {
        Place::Local(l) | Place::Deref(CellId::Local(l)) => rewrite_local(l, map),
        Place::Field { base, .. } => rewrite_place_locals(base, map),
        Place::Index { base, index, .. } => {
            rewrite_place_locals(base, map);
            rewrite_local(index, map);
        }
        Place::Capture(_) | Place::Deref(CellId::Capture(_)) => {}
    }
}

/// Rewrite all [`Local`] references in `stmt` using `map`.
pub(crate) fn rewrite_locals_in_statement(stmt: &mut Statement, map: &[Option<Local>]) {
    if let StatementKind::FreshCell { local, .. } = &mut stmt.kind {
        rewrite_local(local, map);
        return;
    }
    for_each_place_in_statement(stmt, &mut |place| rewrite_place_locals(place, map));
}

/// Rewrite all [`Local`] references in `term` using `map`.
pub(crate) fn rewrite_locals_in_terminator(term: &mut Terminator, map: &[Option<Local>]) {
    if let Terminator::NarrowBind { destination, .. } = term {
        rewrite_local(destination, map);
    }
    for_each_place_in_terminator(term, &mut |place| rewrite_place_locals(place, map));
}

/// Rewrite all [`BlockId`] references in `term` using a dense slice map.
pub(crate) fn rewrite_block_ids_in_terminator(term: &mut Terminator, map: &[Option<BlockId>]) {
    let remap = |id: &mut BlockId| {
        *id = map[id.0].expect("successor block must be mapped");
    };
    match term {
        Terminator::Goto { target } => remap(target),
        Terminator::Branch {
            then_block,
            else_block,
            ..
        }
        | Terminator::NarrowBind {
            then_block,
            else_block,
            ..
        } => {
            remap(then_block);
            remap(else_block);
        }
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                remap(target);
            }
            remap(otherwise);
        }
        Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
        Terminator::Spawn { resume, .. } => remap(resume),
        Terminator::Call { target, unwind, .. }
        | Terminator::CallValue { target, unwind, .. }
        | Terminator::VirtualCall { target, unwind, .. }
        | Terminator::Await { target, unwind, .. }
        | Terminator::AwaitAny { target, unwind, .. } => {
            remap(target);
            if let Some(u) = unwind {
                remap(u);
            }
        }
    }
}

/// Rewrite [`BlockId`] references in `term` using a sparse redirect map.
pub(crate) fn rewrite_block_ids_in_terminator_with_map(
    term: &mut Terminator,
    map: &FxHashMap<BlockId, BlockId>,
) {
    let remap = |id: &mut BlockId| {
        if let Some(&new_id) = map.get(id) {
            *id = new_id;
        }
    };
    match term {
        Terminator::Goto { target } => remap(target),
        Terminator::Branch {
            then_block,
            else_block,
            ..
        }
        | Terminator::NarrowBind {
            then_block,
            else_block,
            ..
        } => {
            remap(then_block);
            remap(else_block);
        }
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                remap(target);
            }
            remap(otherwise);
        }
        Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
        Terminator::Spawn { resume, .. } => remap(resume),
        Terminator::Call { target, unwind, .. }
        | Terminator::CallValue { target, unwind, .. }
        | Terminator::VirtualCall { target, unwind, .. }
        | Terminator::Await { target, unwind, .. }
        | Terminator::AwaitAny { target, unwind, .. } => {
            remap(target);
            if let Some(u) = unwind {
                remap(u);
            }
        }
    }
}

/// Walk every frame type-arg slot referenced by `kind`.
pub(crate) fn walk_statement_type_slots(kind: &StatementKind, f: &mut impl FnMut(u32)) {
    match kind {
        StatementKind::Assign { value, .. } => walk_rvalue_type_slots(value, f),
        StatementKind::VirtualFieldStore { iface, .. } => iface.for_each_type_arg_ref(f),
        StatementKind::Drop(_)
        | StatementKind::FreshCell { .. }
        | StatementKind::Intrinsic { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => {}
    }
}

fn walk_rvalue_type_slots(rvalue: &Rvalue, f: &mut impl FnMut(u32)) {
    match rvalue {
        Rvalue::Array(element, _) => element.for_each_type_arg_ref(f),
        Rvalue::Map(key, value, _) => {
            key.for_each_type_arg_ref(f);
            value.for_each_type_arg_ref(f);
        }
        Rvalue::Aggregate { kind, .. } => match kind {
            AggregateKind::Class {
                type_arg_templates: templates,
                ..
            }
            | AggregateKind::Tuple {
                element_templates: templates,
            } => {
                for t in templates {
                    t.for_each_type_arg_ref(f);
                }
            }
            AggregateKind::Array => {}
        },
        Rvalue::IsType { test, .. } => test.for_each_type_arg_ref(f),
        Rvalue::SatisfiesBound { bound, .. } => bound.for_each_type_arg_ref(f),
        Rvalue::MakeClosure {
            type_arg_templates, ..
        }
        | Rvalue::MakeGenericFunction {
            type_arg_templates, ..
        }
        | Rvalue::MakeGenericFunctionFromValue {
            type_arg_templates, ..
        } => {
            for t in type_arg_templates {
                t.for_each_type_arg_ref(f);
            }
        }
        Rvalue::MakeBoundMethod { frame, .. } => match frame {
            BoundFrame::Receiver => {}
            BoundFrame::Explicit(templates) => {
                for t in templates {
                    t.for_each_type_arg_ref(f);
                }
            }
        },
        Rvalue::MakeVirtualBoundMethod {
            iface, type_args, ..
        } => {
            iface.for_each_type_arg_ref(f);
            for t in type_args {
                t.for_each_type_arg_ref(f);
            }
        }
        Rvalue::MakeVirtualFunction { self_ty, iface, .. } => {
            self_ty.for_each_type_arg_ref(f);
            iface.for_each_type_arg_ref(f);
        }
        Rvalue::VirtualFieldAccess { iface, .. } => iface.for_each_type_arg_ref(f),
        Rvalue::LoadType(t) => t.for_each_type_arg_ref(f),
        Rvalue::Use(_)
        | Rvalue::Narrow(_)
        | Rvalue::Widen(_)
        | Rvalue::BinaryOp { .. }
        | Rvalue::UnaryOp { .. }
        | Rvalue::Convert { .. }
        | Rvalue::ConcatStrings(_)
        | Rvalue::Uint8Array(_)
        | Rvalue::Len(_)
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::IsTypeTag { .. }
        | Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::TraceHookSettings { .. }
        | Rvalue::CurrentPackage => {}
    }
}

/// Walk every frame type-arg slot referenced by `term`.
pub(crate) fn walk_terminator_type_slots(term: &Terminator, f: &mut impl FnMut(u32)) {
    match term {
        Terminator::NarrowBind { test, .. } => test.for_each_type_arg_ref(f),
        Terminator::VirtualCall { iface, .. } => iface.for_each_type_arg_ref(f),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Call { .. }
        | Terminator::CallValue { .. }
        | Terminator::Unreachable
        | Terminator::Spawn { .. }
        | Terminator::Await { .. }
        | Terminator::AwaitAny { .. }
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
    }
}

/// Immutably visit every [`TyTemplate`] inside `kind` (zero cloning).
pub(crate) fn for_each_statement_template(kind: &StatementKind, f: &mut impl FnMut(&TyTemplate)) {
    match kind {
        StatementKind::Assign { value, .. } => for_each_rvalue_template(value, f),
        StatementKind::VirtualFieldStore { iface, .. } => for_each_template_interface(iface, f),
        StatementKind::Drop(_)
        | StatementKind::FreshCell { .. }
        | StatementKind::Intrinsic { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => {}
    }
}

fn for_each_template_interface(iface: &TyTemplateInterface, f: &mut impl FnMut(&TyTemplate)) {
    for g in &iface.generics {
        f(g);
    }
    for (_, a) in &iface.associated_types {
        f(a);
    }
}

fn for_each_type_test_template(test: &TypeTest, f: &mut impl FnMut(&TyTemplate)) {
    match test {
        TypeTest::Class { args, .. } => args.iter().for_each(f),
        TypeTest::Enum(_) => {}
        TypeTest::Template(t) => f(t),
    }
}

fn for_each_rvalue_template(rvalue: &Rvalue, f: &mut impl FnMut(&TyTemplate)) {
    match rvalue {
        Rvalue::Array(element, _) => f(element),
        Rvalue::Map(key, value, _) => {
            f(key);
            f(value);
        }
        Rvalue::Aggregate { kind, .. } => match kind {
            AggregateKind::Class {
                type_arg_templates: templates,
                ..
            }
            | AggregateKind::Tuple {
                element_templates: templates,
            } => templates.iter().for_each(f),
            AggregateKind::Array => {}
        },
        Rvalue::IsType { test, .. } => for_each_type_test_template(test, f),
        Rvalue::SatisfiesBound { bound, .. } => for_each_template_interface(bound, f),
        Rvalue::MakeClosure {
            type_arg_templates, ..
        }
        | Rvalue::MakeGenericFunction {
            type_arg_templates, ..
        }
        | Rvalue::MakeGenericFunctionFromValue {
            type_arg_templates, ..
        } => type_arg_templates.iter().for_each(f),
        Rvalue::MakeBoundMethod { frame, .. } => match frame {
            BoundFrame::Receiver => {}
            BoundFrame::Explicit(templates) => templates.iter().for_each(f),
        },
        Rvalue::MakeVirtualBoundMethod {
            iface, type_args, ..
        } => {
            for_each_template_interface(iface, f);
            type_args.iter().for_each(f);
        }
        Rvalue::MakeVirtualFunction { self_ty, iface, .. } => {
            f(self_ty);
            for_each_template_interface(iface, f);
        }
        Rvalue::VirtualFieldAccess { iface, .. } => for_each_template_interface(iface, f),
        Rvalue::LoadType(t) => f(t),
        Rvalue::Use(_)
        | Rvalue::Narrow(_)
        | Rvalue::Widen(_)
        | Rvalue::BinaryOp { .. }
        | Rvalue::UnaryOp { .. }
        | Rvalue::Convert { .. }
        | Rvalue::ConcatStrings(_)
        | Rvalue::Uint8Array(_)
        | Rvalue::Len(_)
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::IsTypeTag { .. }
        | Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::TraceHookSettings { .. }
        | Rvalue::CurrentPackage => {}
    }
}

/// Immutably visit every [`TyTemplate`] inside `term` (zero cloning).
pub(crate) fn for_each_terminator_template(term: &Terminator, f: &mut impl FnMut(&TyTemplate)) {
    match term {
        Terminator::NarrowBind { test, .. } => for_each_type_test_template(test, f),
        Terminator::VirtualCall { iface, .. } => for_each_template_interface(iface, f),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Call { .. }
        | Terminator::CallValue { .. }
        | Terminator::Unreachable
        | Terminator::Spawn { .. }
        | Terminator::Await { .. }
        | Terminator::AwaitAny { .. }
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
    }
}

fn runtime_ty_discriminant(t: &RuntimeTy) -> u8 {
    match t {
        RuntimeTy::Int => 0,
        RuntimeTy::Bigint => 1,
        RuntimeTy::Float => 2,
        RuntimeTy::String => 3,
        RuntimeTy::Bool => 4,
        RuntimeTy::Null => 5,
        RuntimeTy::Uint8Array => 6,
        RuntimeTy::Literal(..) => 7,
        RuntimeTy::List(_) => 8,
        RuntimeTy::Map { .. } => 9,
        RuntimeTy::Union(_) => 10,
        RuntimeTy::Tuple(_) => 11,
        RuntimeTy::Class(..) => 12,
        RuntimeTy::Interface(..) => 13,
        RuntimeTy::Enum(_) => 14,
        RuntimeTy::EnumVariant(..) => 15,
        RuntimeTy::Function { .. } => 16,
        RuntimeTy::Future(..) => 17,
        RuntimeTy::RustType => 18,
        RuntimeTy::Type => 19,
        RuntimeTy::Resource => 20,
        RuntimeTy::PromptAst => 21,
        RuntimeTy::TypeAlias(_) => 22,
        RuntimeTy::TypeVar(_) => 23,
        RuntimeTy::AssociatedTypeProjection { .. } => 24,
        RuntimeTy::Unknown => 25,
        RuntimeTy::Never => 26,
    }
}

fn cmp_runtime_ty_slice(a: &[RuntimeTy], b: &[RuntimeTy]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = cmp_runtime_ty(x, y);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_runtime_assoc_slice(a: &[(Name, RuntimeTy)], b: &[(Name, RuntimeTy)]) -> Ordering {
    for ((na, ta), (nb, tb)) in a.iter().zip(b.iter()) {
        let ord = na.cmp(nb).then_with(|| cmp_runtime_ty(ta, tb));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_runtime_interface(a: &RuntimeInterface, b: &RuntimeInterface) -> Ordering {
    a.name
        .cmp(&b.name)
        .then_with(|| cmp_runtime_ty_slice(&a.generics, &b.generics))
        .then_with(|| cmp_runtime_assoc_slice(&a.associated_types, &b.associated_types))
}

/// Deterministic structural total ordering over [`RuntimeTy`] in global
/// `TypeDefId` space.
pub(crate) fn cmp_runtime_ty(a: &RuntimeTy, b: &RuntimeTy) -> Ordering {
    let ord = runtime_ty_discriminant(a).cmp(&runtime_ty_discriminant(b));
    if ord != Ordering::Equal {
        return ord;
    }
    match (a, b) {
        (RuntimeTy::Literal(la, fa), RuntimeTy::Literal(lb, fb)) => la.cmp(lb).then(fa.cmp(fb)),
        (RuntimeTy::List(xa), RuntimeTy::List(xb)) => cmp_runtime_ty(xa, xb),
        (RuntimeTy::Map { key: ka, value: va }, RuntimeTy::Map { key: kb, value: vb }) => {
            cmp_runtime_ty(ka, kb).then_with(|| cmp_runtime_ty(va, vb))
        }
        (RuntimeTy::Union(xa), RuntimeTy::Union(xb))
        | (RuntimeTy::Tuple(xa), RuntimeTy::Tuple(xb)) => cmp_runtime_ty_slice(xa, xb),
        (RuntimeTy::Class(na, xa), RuntimeTy::Class(nb, xb)) => {
            na.cmp(nb).then_with(|| cmp_runtime_ty_slice(xa, xb))
        }
        (RuntimeTy::Interface(na, xa, aa), RuntimeTy::Interface(nb, xb, ab)) => na
            .cmp(nb)
            .then_with(|| cmp_runtime_ty_slice(xa, xb))
            .then_with(|| cmp_runtime_assoc_slice(aa, ab)),
        (RuntimeTy::Enum(na), RuntimeTy::Enum(nb))
        | (RuntimeTy::TypeAlias(na), RuntimeTy::TypeAlias(nb)) => na.cmp(nb),
        (RuntimeTy::EnumVariant(na, va), RuntimeTy::EnumVariant(nb, vb)) => {
            na.cmp(nb).then_with(|| va.cmp(vb))
        }
        (
            RuntimeTy::Function {
                params: pa,
                ret: ra,
                throws: ta,
            },
            RuntimeTy::Function {
                params: pb,
                ret: rb,
                throws: tb,
            },
        ) => {
            for (x, y) in pa.iter().zip(pb.iter()) {
                let ord = x
                    .name
                    .cmp(&y.name)
                    .then_with(|| x.mode.cmp(&y.mode))
                    .then_with(|| cmp_runtime_ty(&x.ty, &y.ty));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            pa.len()
                .cmp(&pb.len())
                .then_with(|| cmp_runtime_ty(ra, rb))
                .then_with(|| cmp_runtime_ty(ta, tb))
        }
        (RuntimeTy::Future(va, ea), RuntimeTy::Future(vb, eb)) => {
            cmp_runtime_ty(va, vb).then_with(|| cmp_runtime_ty(ea, eb))
        }
        (RuntimeTy::TypeVar(pa), RuntimeTy::TypeVar(pb)) => pa
            .index()
            .cmp(&pb.index())
            .then_with(|| pa.name().cmp(pb.name())),
        (
            RuntimeTy::AssociatedTypeProjection {
                base: ba,
                interface: ia,
                member: ma,
            },
            RuntimeTy::AssociatedTypeProjection {
                base: bb,
                interface: ib,
                member: mb,
            },
        ) => cmp_runtime_ty(ba, bb)
            .then_with(|| cmp_runtime_interface(ia, ib))
            .then_with(|| ma.cmp(mb)),
        _ => Ordering::Equal,
    }
}

/// Mutably visit every [`TyTemplate`] inside `kind`.
pub(crate) fn for_each_statement_template_mut(
    kind: &mut StatementKind,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    match kind {
        StatementKind::Assign { value, .. } => for_each_rvalue_template_mut(value, f),
        StatementKind::VirtualFieldStore { iface, .. } => iface.for_each_template_mut(f),
        StatementKind::Drop(_)
        | StatementKind::FreshCell { .. }
        | StatementKind::Intrinsic { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => {}
    }
}

fn for_each_rvalue_template_mut(rvalue: &mut Rvalue, f: &mut impl FnMut(&mut TyTemplate)) {
    match rvalue {
        Rvalue::Array(element, _) => f(element),
        Rvalue::Map(key, value, _) => {
            f(key);
            f(value);
        }
        Rvalue::Aggregate { kind, .. } => match kind {
            AggregateKind::Class {
                type_arg_templates: templates,
                ..
            }
            | AggregateKind::Tuple {
                element_templates: templates,
            } => templates.iter_mut().for_each(f),
            AggregateKind::Array => {}
        },
        Rvalue::IsType { test, .. } => test.for_each_template_mut(f),
        Rvalue::SatisfiesBound { bound, .. } => bound.for_each_template_mut(f),
        Rvalue::MakeClosure {
            type_arg_templates, ..
        }
        | Rvalue::MakeGenericFunction {
            type_arg_templates, ..
        }
        | Rvalue::MakeGenericFunctionFromValue {
            type_arg_templates, ..
        } => type_arg_templates.iter_mut().for_each(f),
        Rvalue::MakeBoundMethod { frame, .. } => match frame {
            BoundFrame::Receiver => {}
            BoundFrame::Explicit(templates) => templates.iter_mut().for_each(f),
        },
        Rvalue::MakeVirtualBoundMethod {
            iface, type_args, ..
        } => {
            iface.for_each_template_mut(f);
            type_args.iter_mut().for_each(f);
        }
        Rvalue::MakeVirtualFunction { self_ty, iface, .. } => {
            f(self_ty);
            iface.for_each_template_mut(f);
        }
        Rvalue::VirtualFieldAccess { iface, .. } => iface.for_each_template_mut(f),
        Rvalue::LoadType(t) => f(t),
        Rvalue::Use(_)
        | Rvalue::Narrow(_)
        | Rvalue::Widen(_)
        | Rvalue::BinaryOp { .. }
        | Rvalue::UnaryOp { .. }
        | Rvalue::Convert { .. }
        | Rvalue::ConcatStrings(_)
        | Rvalue::Uint8Array(_)
        | Rvalue::Len(_)
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::IsTypeTag { .. }
        | Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::TraceHookSettings { .. }
        | Rvalue::CurrentPackage => {}
    }
}

/// Mutably visit every [`TyTemplate`] inside `term`.
pub(crate) fn for_each_terminator_template_mut(
    term: &mut Terminator,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    match term {
        Terminator::NarrowBind { test, .. } => test.for_each_template_mut(f),
        Terminator::VirtualCall { iface, .. } => iface.for_each_template_mut(f),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Call { .. }
        | Terminator::CallValue { .. }
        | Terminator::Unreachable
        | Terminator::Spawn { .. }
        | Terminator::Await { .. }
        | Terminator::AwaitAny { .. }
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
    }
}
