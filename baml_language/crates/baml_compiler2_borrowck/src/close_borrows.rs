//! Hylo `Module+CloseBorrows.swift`-style CFG borrow closure directly over [`MirBody<PreMir>`].
//!
//! 1. Computes backward dataflow liveness over all `Local`s using
//!    [`baml_bcu::mir::cfg::successors`] and [`baml_bcu::mir::cfg::reverse_postorder`]
//!    (automatically including `block.unwind` edges for `catch` landing pads!).
//!    **Invariant**: [`PreStmt::BindingLifetime`] NEVER counts as a use.
//! 2. Computes recursive transitive `LifetimeExtender` closures across:
//!    - [`PreStmt::BeginBorrow`] (including chained `lends` calls),
//!    - [`PreStmt::LendsCheck`],
//!    - [`PreStmt::Construct`] with [`ConstructKind::Exclusive`],
//!    - [`PreStmt::Destructure`],
//!    - [`PreStmt::ClosureBody`] (borrowed captures),
//!    - `Assign` forwarding a borrow/exclusive local into another borrow/exclusive local.
//! 3. Inserts [`PreStmt::DropIfOwned`] (for `LocalKind::Exclusive` / `is_lends_temp` /
//!    `is_lends_result`) and [`PreStmt::EndBorrow`] at every exact CFG upper boundary
//!    (`.after(stmt_idx)` and `.start(succ_block)`), ordered in reverse `decl_seq` (LIFO).
//! 4. Recursively closes borrows in nested [`PreStmt::ClosureBody`] and
//!    [`PreStmt::DeferRegister`] sub-bodies.

use baml_bcu::mir::{
    BlockId, DynamicCallKind, Local, LocalKind, MirBody, Place, Rvalue, Statement, StatementKind,
    Terminator, cfg,
};
use baml_compiler2_ast::CaptureMode;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::pre_mir::{ConstructKind, LendKind, PreMir, PreOperand, PreStmt, PreTerm};

fn place_uses(place: &Place, out: &mut FxHashSet<Local>) {
    match place {
        Place::Local(l) => {
            if l.0 != 0 {
                out.insert(*l);
            }
        }
        Place::Field { base, .. } => place_uses(base, out),
        Place::Index { base, index, .. } => {
            place_uses(base, out);
            if index.0 != 0 {
                out.insert(*index);
            }
        }
        Place::Deref(cell) => {
            if let Some(l) = cell.local()
                && l.0 != 0
            {
                out.insert(l);
            }
        }
        Place::Capture(_) => {}
    }
}

fn operand_uses(op: &PreOperand, out: &mut FxHashSet<Local>) {
    if let PreOperand::Place { place, .. } = op {
        place_uses(place, out);
    }
}

fn rvalue_uses(rv: &Rvalue<PreMir>, out: &mut FxHashSet<Local>) {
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
        | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => operand_uses(op, out),
        Rvalue::BinaryOp { left, right, .. } => {
            operand_uses(left, out);
            operand_uses(right, out);
        }
        Rvalue::ConcatStrings(ops)
        | Rvalue::Array(_, ops)
        | Rvalue::Aggregate { fields: ops, .. }
        | Rvalue::MakeClosure { captures: ops, .. }
        | Rvalue::MakeVirtualFunction { type_args: ops, .. }
        | Rvalue::Heap { args: ops, .. } => {
            for op in ops {
                operand_uses(op, out);
            }
        }
        Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                operand_uses(k, out);
                operand_uses(v, out);
            }
        }
        Rvalue::IsOmitted(p)
        | Rvalue::Take(p)
        | Rvalue::Discriminant(p)
        | Rvalue::TypeTag(p)
        | Rvalue::Len(p) => place_uses(p, out),
        Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::Site(_)
        | Rvalue::PackageConst(_) => {}
    }
}

fn dest_uses_defs(
    dest: &Place,
    locals: &[baml_bcu::mir::LocalDecl<PreMir>],
    uses: &mut FxHashSet<Local>,
    defs: &mut FxHashSet<Local>,
) {
    match dest {
        Place::Local(l) => {
            if l.0 != 0 {
                if locals.get(l.0).is_some_and(|d| d.meta.is_place_alias) {
                    // Writing to a `borrow mut` place alias (`r = val`) writes THROUGH
                    // the mutable borrow rather than rebinding it, so it is a USE of `r`.
                    uses.insert(*l);
                } else {
                    defs.insert(*l);
                }
            }
        }
        other => place_uses(other, uses),
    }
}

/// Extract `(uses, defs)` for one statement in `MirBody<PreMir>`.
///
/// **CRITICAL INVARIANT**: [`PreStmt::BindingLifetime`] contributes ZERO uses!
fn stmt_uses_defs(
    stmt: &Statement<PreMir>,
    locals: &[baml_bcu::mir::LocalDecl<PreMir>],
) -> (FxHashSet<Local>, FxHashSet<Local>) {
    let mut uses = FxHashSet::default();
    let mut defs = FxHashSet::default();
    match &stmt.kind {
        StatementKind::Assign { destination, value } => {
            rvalue_uses(value, &mut uses);
            dest_uses_defs(destination, locals, &mut uses, &mut defs);
        }
        StatementKind::FreshCell { local, .. } => {
            if local.0 != 0 {
                defs.insert(*local);
            }
        }
        StatementKind::Intrinsic { args, .. } => {
            for a in args {
                operand_uses(a, &mut uses);
            }
        }
        StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            operand_uses(receiver, &mut uses);
            operand_uses(value, &mut uses);
        }
        StatementKind::StoreGlobal { value, .. } => operand_uses(value, &mut uses),
        StatementKind::Nop => {}
        StatementKind::Phase(pre) => match pre {
            PreStmt::Construct { dest, rvalue, .. } => {
                rvalue_uses(rvalue, &mut uses);
                dest_uses_defs(dest, locals, &mut uses, &mut defs);
            }
            PreStmt::Destructure {
                scrutinee,
                bindings,
                discarded_places,
            } => {
                operand_uses(scrutinee, &mut uses);
                for p in discarded_places {
                    place_uses(p, &mut uses);
                }
                for &b in bindings {
                    if b.0 != 0 {
                        defs.insert(b);
                    }
                }
            }
            PreStmt::BeginBorrow { dest, sources, .. } => {
                for src in sources {
                    operand_uses(src, &mut uses);
                }
                if dest.0 != 0 {
                    defs.insert(*dest);
                }
            }
            PreStmt::LendsCheck { call_args, .. } => {
                // `LendsCheck` attaches borrowck metadata right after the `Call`
                // terminator that already defined `dest`; do NOT treat it as a
                // re-definition of `dest` (which would kill `dest` at block entry!).
                for (arg, _) in call_args {
                    operand_uses(arg, &mut uses);
                }
            }
            PreStmt::DropLocal { local } => {
                if local.0 != 0 {
                    uses.insert(*local);
                }
            }
            PreStmt::ClosureBody { dest, captures, .. } => {
                for cap in captures {
                    operand_uses(&cap.operand, &mut uses);
                }
                dest_uses_defs(dest, locals, &mut uses, &mut defs);
            }
            PreStmt::MarkDynamicArg { dest, src } => {
                operand_uses(src, &mut uses);
                dest_uses_defs(dest, locals, &mut uses, &mut defs);
            }
            // NEVER counts as a use!
            PreStmt::BindingLifetime { .. }
            | PreStmt::EndBorrow { .. }
            | PreStmt::DropIfOwned { .. }
            | PreStmt::InitLocal { .. }
            | PreStmt::StorageDead { .. }
            | PreStmt::DeferRegister { .. }
            | PreStmt::DeferExit { .. }
            | PreStmt::ScopeEnter { .. }
            | PreStmt::ScopeExit { .. }
            | PreStmt::SurfaceError { .. } => {}
        },
    }
    (uses, defs)
}

fn term_def_local(
    term: &Terminator<PreMir>,
    locals: &[baml_bcu::mir::LocalDecl<PreMir>],
) -> Option<(Local, BlockId)> {
    let is_real_def =
        |d: Local| d.0 != 0 && !locals.get(d.0).is_some_and(|decl| decl.meta.is_place_alias);
    match term {
        Terminator::NarrowBind {
            destination,
            then_block,
            ..
        } if is_real_def(*destination) => Some((*destination, *then_block)),
        Terminator::Call {
            destination: Place::Local(d),
            target,
            ..
        }
        | Terminator::CallValue {
            destination: Place::Local(d),
            target,
            ..
        }
        | Terminator::VirtualCall {
            destination: Place::Local(d),
            target,
            ..
        }
        | Terminator::CallDynamic {
            destination: Place::Local(d),
            target,
            ..
        }
        | Terminator::HeapCall {
            destination: Place::Local(d),
            target,
            ..
        }
        | Terminator::Await {
            destination: Place::Local(d),
            target,
            ..
        } if is_real_def(*d) => Some((*d, *target)),
        Terminator::Spawn {
            future: Place::Local(d),
            resume,
            ..
        } if is_real_def(*d) => Some((*d, *resume)),
        _ => None,
    }
}

fn term_dest_uses(
    dest: &Place,
    locals: &[baml_bcu::mir::LocalDecl<PreMir>],
    out: &mut FxHashSet<Local>,
) {
    match dest {
        Place::Local(l) => {
            if l.0 != 0 && locals.get(l.0).is_some_and(|d| d.meta.is_place_alias) {
                out.insert(*l);
            }
        }
        other => place_uses(other, out),
    }
}

fn term_uses(
    term: &Terminator<PreMir>,
    locals: &[baml_bcu::mir::LocalDecl<PreMir>],
    out: &mut FxHashSet<Local>,
) {
    match term {
        Terminator::Branch { condition, .. } => operand_uses(condition, out),
        Terminator::NarrowBind { source, .. } => operand_uses(source, out),
        Terminator::Switch { discriminant, .. } => operand_uses(discriminant, out),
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
            operand_uses(callee, out);
            for a in args {
                operand_uses(a, out);
            }
            term_dest_uses(destination, locals, out);
        }
        Terminator::CallDynamic {
            callee,
            kind,
            destination,
            ..
        } => {
            operand_uses(callee, out);
            match kind {
                DynamicCallKind::Named {
                    args_map,
                    allow_coercion,
                    ret_ty,
                } => {
                    operand_uses(args_map, out);
                    operand_uses(allow_coercion, out);
                    if let Some(rt) = ret_ty {
                        operand_uses(rt, out);
                    }
                }
                DynamicCallKind::Positional {
                    args_array,
                    marks_array,
                } => {
                    operand_uses(args_array, out);
                    operand_uses(marks_array, out);
                }
            }
            term_dest_uses(destination, locals, out);
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            for a in args {
                operand_uses(a, out);
            }
            term_dest_uses(destination, locals, out);
        }
        Terminator::Spawn { plan, future, .. } => {
            operand_uses(plan, out);
            term_dest_uses(future, locals, out);
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            place_uses(future, out);
            term_dest_uses(destination, locals, out);
        }
        Terminator::Throw { value } => operand_uses(value, out),
        Terminator::Rethrow { value, context } => {
            operand_uses(value, out);
            operand_uses(context, out);
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            for a in type_args {
                operand_uses(a, out);
            }
            for a in args {
                operand_uses(a, out);
            }
            term_dest_uses(destination, locals, out);
        }
        Terminator::Phase(PreTerm::Lend { kind, value }) => {
            operand_uses(value, out);
            match kind {
                LendKind::Borrow(p) => place_uses(p, out),
                LendKind::MoveExclusive(l) => {
                    if l.0 != 0 {
                        out.insert(*l);
                    }
                }
            }
        }
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
    }
}

type ExtenderMap = FxHashMap<Local, Vec<Local>>;
type DefSitesMap = FxHashMap<Local, Vec<(BlockId, usize)>>;

fn place_has_index(place: &Place) -> bool {
    match place {
        Place::Index { .. } => true,
        Place::Field { base, .. } => place_has_index(base),
        Place::Local(_) | Place::Deref(_) | Place::Capture(_) => false,
    }
}

fn operand_has_index(op: &PreOperand) -> bool {
    op.place().is_some_and(place_has_index)
}

fn rvalue_can_unwind(rv: &Rvalue<PreMir>) -> bool {
    match rv {
        Rvalue::Heap { .. }
        | Rvalue::BinaryOp { .. }
        | Rvalue::VirtualFieldAccess { .. }
        | Rvalue::MakeVirtualBoundMethod { .. }
        | Rvalue::Convert { .. }
        | Rvalue::UnaryOp { .. }
        | Rvalue::Map(..) => true,
        Rvalue::Use(op)
        | Rvalue::Narrow(op)
        | Rvalue::Widen(op)
        | Rvalue::IsType { operand: op, .. }
        | Rvalue::IsTypeTag { operand: op, .. }
        | Rvalue::SatisfiesBound { ty: op, .. }
        | Rvalue::MakeBoundMethod { receiver: op, .. }
        | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => operand_has_index(op),
        Rvalue::ConcatStrings(ops)
        | Rvalue::Array(_, ops)
        | Rvalue::Aggregate { fields: ops, .. }
        | Rvalue::MakeClosure { captures: ops, .. }
        | Rvalue::MakeVirtualFunction { type_args: ops, .. } => ops.iter().any(operand_has_index),
        Rvalue::IsOmitted(p)
        | Rvalue::Take(p)
        | Rvalue::Discriminant(p)
        | Rvalue::TypeTag(p)
        | Rvalue::Len(p) => place_has_index(p),
        Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::Site(_)
        | Rvalue::PackageConst(_) => false,
    }
}

/// Whether a basic block contains any operation or terminator that can actually
/// transfer control along its `unwind` edge.
///
/// Conservative superset of `elaborate::block_stmts_can_panic`: blocks with only
/// pure metadata (`PreStmt::LendsCheck`, `BeginBorrow`, etc.) and a `Goto`/`Branch`
/// terminator cannot unwind even when they inherit an enclosing `catch` handler's
/// `bb.unwind` target.
pub(crate) fn block_can_unwind(bb: &baml_bcu::mir::BasicBlock<PreMir>) -> bool {
    matches!(
        bb.terminator,
        Some(
            Terminator::Call { .. }
                | Terminator::CallValue { .. }
                | Terminator::VirtualCall { .. }
                | Terminator::CallDynamic { .. }
                | Terminator::HeapCall { .. }
                | Terminator::Await { .. }
                | Terminator::Throw { .. }
                | Terminator::Rethrow { .. }
        )
    ) || bb.statements.iter().any(|s| match &s.kind {
        StatementKind::Assign { destination, value } => {
            place_has_index(destination) || rvalue_can_unwind(value)
        }
        StatementKind::Phase(PreStmt::Construct { dest, rvalue, .. }) => {
            place_has_index(dest) || rvalue_can_unwind(rvalue)
        }
        StatementKind::VirtualFieldStore { .. } | StatementKind::Intrinsic { .. } => true,
        _ => false,
    })
}

fn is_closable_local(
    body: &MirBody<PreMir>,
    l: Local,
    closure_temp_locals: &FxHashSet<Local>,
) -> bool {
    l.0 != 0
        && (closure_temp_locals.contains(&l)
            || body.locals.get(l.0).is_some_and(|d| {
                !d.meta.is_param
                    && !d.meta.is_global
                    && matches!(
                        d.meta.kind,
                        LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                    )
            }))
}

/// Collect directed lifetime-extender edges `parent -> child`, definition sites,
/// the set of locals initialized as `lends` results, and synthetic closure /
/// `FreshCell` locals that hold capture loans.
fn collect_lifetime_extenders(
    body: &MirBody<PreMir>,
) -> (ExtenderMap, DefSitesMap, FxHashSet<Local>, FxHashSet<Local>) {
    let mut extenders: ExtenderMap = FxHashMap::default();
    let mut def_sites: DefSitesMap = FxHashMap::default();
    let mut lends_results: FxHashSet<Local> = FxHashSet::default();
    let mut closure_temp_locals: FxHashSet<Local> = FxHashSet::default();

    for bb in &body.blocks {
        for stmt in &bb.statements {
            let maybe_dest = match &stmt.kind {
                StatementKind::Phase(PreStmt::ClosureBody { dest, .. }) => Some(dest),
                StatementKind::Assign {
                    destination,
                    value:
                        Rvalue::MakeBoundMethod { receiver, .. }
                        | Rvalue::MakeVirtualBoundMethod { receiver, .. },
                } if matches!(
                    receiver.mode(),
                    Some(baml_bcu::mir::AccessMode::Borrow | baml_bcu::mir::AccessMode::BorrowMut)
                ) =>
                {
                    Some(destination)
                }
                StatementKind::Assign {
                    destination,
                    value: Rvalue::MakeGenericFunctionFromValue { value: op, .. },
                } if op
                    .base_local()
                    .is_some_and(|src| closure_temp_locals.contains(&src)) =>
                {
                    Some(destination)
                }
                _ => None,
            };
            if let Some(dest) = maybe_dest {
                match dest {
                    Place::Deref(baml_bcu::mir::CellId::Local(d)) if d.0 != 0 => {
                        closure_temp_locals.insert(*d);
                    }
                    Place::Local(d)
                        if d.0 != 0
                            && body
                                .locals
                                .get(d.0)
                                .is_some_and(|decl| decl.meta.is_synthetic_temp) =>
                    {
                        closure_temp_locals.insert(*d);
                    }
                    _ => {}
                }
            }
        }
    }

    let mut add_edge = |parent: Local, child: Local| {
        if parent.0 != 0 && child.0 != 0 && parent != child {
            let entry = extenders.entry(parent).or_default();
            if !entry.contains(&child) {
                entry.push(child);
            }
        }
    };

    for bb in &body.blocks {
        for (idx, stmt) in bb.statements.iter().enumerate() {
            match &stmt.kind {
                StatementKind::Assign {
                    destination:
                        Place::Local(dest) | Place::Deref(baml_bcu::mir::CellId::Local(dest)),
                    value:
                        Rvalue::Use(op)
                        | Rvalue::Narrow(op)
                        | Rvalue::Widen(op)
                        | Rvalue::MakeGenericFunctionFromValue { value: op, .. },
                } if is_closable_local(body, *dest, &closure_temp_locals) => {
                    def_sites.entry(*dest).or_default().push((bb.id, idx));
                    if let Some(src) = op.base_local() {
                        add_edge(src, *dest);
                    }
                }
                StatementKind::Assign {
                    destination:
                        Place::Local(dest) | Place::Deref(baml_bcu::mir::CellId::Local(dest)),
                    value:
                        Rvalue::MakeBoundMethod { receiver, .. }
                        | Rvalue::MakeVirtualBoundMethod { receiver, .. },
                } if matches!(
                    receiver.mode(),
                    Some(baml_bcu::mir::AccessMode::Borrow | baml_bcu::mir::AccessMode::BorrowMut)
                ) && is_closable_local(body, *dest, &closure_temp_locals) =>
                {
                    def_sites.entry(*dest).or_default().push((bb.id, idx));
                    if let Some(src) = receiver.base_local() {
                        add_edge(src, *dest);
                    }
                }
                StatementKind::Assign {
                    destination: Place::Local(dest),
                    value: Rvalue::Heap { args, .. },
                } => {
                    for arg in args {
                        if let Some(src) = arg.base_local()
                            && closure_temp_locals.contains(&src)
                        {
                            add_edge(src, *dest);
                        }
                    }
                }
                StatementKind::Phase(pre) => match pre {
                    PreStmt::BeginBorrow {
                        dest,
                        sources,
                        is_lends_result,
                        ..
                    } => {
                        def_sites.entry(*dest).or_default().push((bb.id, idx));
                        if *is_lends_result {
                            lends_results.insert(*dest);
                        }
                        for src in sources {
                            if let Some(parent) = src.base_local() {
                                add_edge(parent, *dest);
                            }
                        }
                    }
                    PreStmt::LendsCheck {
                        dest, call_args, ..
                    } => {
                        def_sites.entry(*dest).or_default().push((bb.id, idx));
                        lends_results.insert(*dest);
                        for (arg, _) in call_args {
                            if let Some(parent) = arg.base_local() {
                                add_edge(parent, *dest);
                            }
                        }
                    }
                    PreStmt::Construct {
                        dest: Place::Local(dest) | Place::Deref(baml_bcu::mir::CellId::Local(dest)),
                        kind: ConstructKind::Exclusive,
                        rvalue,
                        ..
                    } => {
                        def_sites.entry(*dest).or_default().push((bb.id, idx));
                        let mut elem_locals = FxHashSet::default();
                        rvalue_uses(rvalue, &mut elem_locals);
                        for parent in elem_locals {
                            add_edge(parent, *dest);
                        }
                    }
                    PreStmt::Destructure {
                        scrutinee,
                        bindings,
                        ..
                    } => {
                        let parent = scrutinee.base_local();
                        for &b in bindings {
                            def_sites.entry(b).or_default().push((bb.id, idx));
                            if let Some(p) = parent {
                                add_edge(p, b);
                            }
                        }
                    }
                    PreStmt::ClosureBody {
                        dest: Place::Local(dest) | Place::Deref(baml_bcu::mir::CellId::Local(dest)),
                        captures,
                        ..
                    } => {
                        def_sites.entry(*dest).or_default().push((bb.id, idx));
                        for cap in captures {
                            if cap.mode != CaptureMode::Own
                                && let Some(parent) = cap.operand.base_local()
                            {
                                add_edge(parent, *dest);
                            }
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        if let Some(Terminator::NarrowBind {
            source,
            destination,
            ..
        }) = &bb.terminator
            && is_closable_local(body, *destination, &closure_temp_locals)
            && let Some(src) = source.base_local()
        {
            add_edge(src, *destination);
        }
    }
    (extenders, def_sites, lends_results, closure_temp_locals)
}

/// Recursively compute all transitive lifetime extenders of `local` (Hylo's `extended_live_range`).
fn collect_transitive_extenders(local: Local, extenders: &ExtenderMap, out: &mut FxHashSet<Local>) {
    if !out.insert(local) {
        return;
    }
    if let Some(children) = extenders.get(&local) {
        for &child in children {
            collect_transitive_extenders(child, extenders, out);
        }
    }
}

/// Run Hylo-style CFG borrow closure directly on `body` (and recursively on all
/// nested [`PreStmt::ClosureBody`] and [`PreStmt::DeferRegister`] sub-bodies).
///
/// Inserts [`PreStmt::DropIfOwned`] (when `LocalKind::Exclusive` / `is_lends_temp` /
/// `is_lends_result`) and [`PreStmt::EndBorrow`] at every exact CFG upper boundary,
/// ordered in reverse `decl_seq` (LIFO / reverse dependency order).
pub fn close_borrows(body: &mut MirBody<PreMir>) {
    let n_blocks = body.blocks.len();
    if n_blocks == 0 {
        return;
    }

    let succs = cfg::successors(body);
    let rpo = cfg::reverse_postorder(body.entry.0, &succs);

    // Pre-collect `defer_id -> pinned_locals` so `DeferRegister` and `DeferExit` keep
    // pinned borrows live until the defer actually exits!
    let mut defer_pinned: FxHashMap<u32, Vec<Local>> = FxHashMap::default();
    for bb in &body.blocks {
        for stmt in &bb.statements {
            if let StatementKind::Phase(PreStmt::DeferRegister {
                defer_id,
                pinned_locals,
                ..
            }) = &stmt.kind
            {
                defer_pinned.insert(*defer_id, pinned_locals.clone());
            }
        }
    }

    // 1. Precompute per-statement `(uses, defs)` and block-level `(gen, kill)`.
    let mut stmt_ud: Vec<Vec<(FxHashSet<Local>, FxHashSet<Local>)>> = Vec::with_capacity(n_blocks);
    let mut term_u: Vec<FxHashSet<Local>> = Vec::with_capacity(n_blocks);
    let mut block_gen: Vec<FxHashSet<Local>> = vec![FxHashSet::default(); n_blocks];
    let mut block_kill: Vec<FxHashSet<Local>> = vec![FxHashSet::default(); n_blocks];

    for (bi, bb) in body.blocks.iter().enumerate() {
        let mut s_vec = Vec::with_capacity(bb.statements.len());
        let mut gen_set = FxHashSet::default();
        let mut kill = FxHashSet::default();

        for stmt in &bb.statements {
            let (mut u, d) = stmt_uses_defs(stmt, &body.locals);
            match &stmt.kind {
                StatementKind::Phase(PreStmt::DeferRegister { pinned_locals, .. }) => {
                    for &l in pinned_locals {
                        if l.0 != 0 {
                            u.insert(l);
                        }
                    }
                }
                StatementKind::Phase(PreStmt::DeferExit { defer_id }) => {
                    if let Some(pinned) = defer_pinned.get(defer_id) {
                        for &l in pinned {
                            if l.0 != 0 {
                                u.insert(l);
                            }
                        }
                    }
                }
                _ => {}
            }
            for &l in &u {
                if !kill.contains(&l) {
                    gen_set.insert(l);
                }
            }
            kill.extend(d.iter().copied());
            s_vec.push((u, d));
        }

        let mut tu = FxHashSet::default();
        if let Some(term) = &bb.terminator {
            term_uses(term, &body.locals, &mut tu);
        }
        for &l in &tu {
            if !kill.contains(&l) {
                gen_set.insert(l);
            }
        }
        if let Some(term) = &bb.terminator
            && let Some((dest_l, _)) = term_def_local(term, &body.locals)
        {
            kill.insert(dest_l);
        }

        stmt_ud.push(s_vec);
        term_u.push(tu);
        block_gen[bi] = gen_set;
        block_kill[bi] = kill;
    }

    // 2. Standard backward dataflow liveness fixpoint (reverse RPO + any detached blocks).
    let mut live_in: Vec<FxHashSet<Local>> = vec![FxHashSet::default(); n_blocks];
    let mut live_out: Vec<FxHashSet<Local>> = vec![FxHashSet::default(); n_blocks];

    let mut visit_order: Vec<usize> = rpo.iter().rev().copied().collect();
    let in_rpo: FxHashSet<usize> = rpo.iter().copied().collect();
    for bi in (0..n_blocks).rev() {
        if !in_rpo.contains(&bi) {
            visit_order.push(bi);
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for &bi in &visit_order {
            let mut new_out = FxHashSet::default();
            let unwind_target = body.blocks[bi].unwind.map(|b| b.0);
            let can_unwind = block_can_unwind(&body.blocks[bi]);
            for &s in &succs[bi] {
                if Some(s) == unwind_target && !can_unwind {
                    continue;
                }
                new_out.extend(live_in[s].iter().copied());
            }
            let mut new_in = block_gen[bi].clone();
            for &l in &new_out {
                if !block_kill[bi].contains(&l) {
                    new_in.insert(l);
                }
            }
            if new_out.len() != live_out[bi].len() || new_in.len() != live_in[bi].len() {
                live_out[bi] = new_out;
                live_in[bi] = new_in;
                changed = true;
            }
        }
    }

    // 3. Per-point base liveness: `point_live[bi][k]` is live immediately BEFORE stmt `k`
    //    (`k == 0` is block entry, `k == len` is right after last stmt / before terminator).
    let mut point_live: Vec<Vec<FxHashSet<Local>>> = Vec::with_capacity(n_blocks);
    for bi in 0..n_blocks {
        let len = stmt_ud[bi].len();
        let mut pts = vec![FxHashSet::default(); len + 1];
        let mut cur = live_out[bi].clone();
        if let Some(term) = &body.blocks[bi].terminator
            && let Some((dest_l, _)) = term_def_local(term, &body.locals)
        {
            cur.remove(&dest_l);
        }
        cur.extend(term_u[bi].iter().copied());
        pts[len].clone_from(&cur);
        for idx in (0..len).rev() {
            let (u, d) = &stmt_ud[bi][idx];
            for l in d {
                cur.remove(l);
            }
            cur.extend(u.iter().copied());
            pts[idx].clone_from(&cur);
        }
        point_live.push(pts);
    }

    // 4. Hylo `extended_live_range`: transitive lifetime-extender closure (`child -> parents`).
    let (extenders, def_sites, lends_results, closure_temp_locals) =
        collect_lifetime_extenders(body);
    let mut ancestors: FxHashMap<Local, Vec<Local>> = FxHashMap::default();
    for &parent in extenders.keys() {
        let mut reachable = FxHashSet::default();
        collect_transitive_extenders(parent, &extenders, &mut reachable);
        for child in reachable {
            if child != parent {
                ancestors.entry(child).or_default().push(parent);
            }
        }
    }

    let extend_set = |base: &FxHashSet<Local>| -> FxHashSet<Local> {
        let mut ext = base.clone();
        for &l in base {
            if let Some(parents) = ancestors.get(&l) {
                ext.extend(parents.iter().copied());
            }
        }
        ext
    };

    let ext_live_in: Vec<FxHashSet<Local>> = live_in.iter().map(extend_set).collect();
    let ext_point_live: Vec<Vec<FxHashSet<Local>>> = point_live
        .iter()
        .map(|pts| pts.iter().map(extend_set).collect())
        .collect();

    // 5. Compute exact CFG upper-boundary insertions:
    //    - `.after(stmt_idx)` when a closable local dies after `stmt_idx` (including unused defs)
    //    - `.start(succ_block)` when a closable local is live at `bi` terminator (or across an
    //      unwind edge into `bb_handler`) and dead at `succ_block` entry!
    let mut close_at_start: Vec<FxHashSet<Local>> = vec![FxHashSet::default(); n_blocks];
    let mut close_after_stmt: Vec<FxHashMap<usize, Vec<Local>>> =
        vec![FxHashMap::default(); n_blocks];

    for bi in 0..n_blocks {
        let len = stmt_ud[bi].len();
        for idx in 0..len {
            let live_before = &ext_point_live[bi][idx];
            let live_after = &ext_point_live[bi][idx + 1];
            let (_, defs) = &stmt_ud[bi][idx];

            for &l in live_before {
                if is_closable_local(body, l, &closure_temp_locals) && !live_after.contains(&l) {
                    close_after_stmt[bi].entry(idx).or_default().push(l);
                }
            }
            for &d in defs {
                if is_closable_local(body, d, &closure_temp_locals) && !live_after.contains(&d) {
                    let entry = close_after_stmt[bi].entry(idx).or_default();
                    if !entry.contains(&d) {
                        entry.push(d);
                    }
                }
            }
        }
    }

    for (&local, sites) in &def_sites {
        if !is_closable_local(body, local, &closure_temp_locals) {
            continue;
        }
        for &(bb_id, idx) in sites {
            if !ext_point_live[bb_id.0][idx + 1].contains(&local) {
                let entry = close_after_stmt[bb_id.0].entry(idx).or_default();
                if !entry.contains(&local) {
                    entry.push(local);
                }
            }
        }
    }

    for bi in 0..n_blocks {
        let len = stmt_ud[bi].len();
        let live_at_term = &ext_point_live[bi][len];
        let unwind_target = body.blocks[bi].unwind.map(|b| b.0);

        if let Some(term) = &body.blocks[bi].terminator
            && let Some((dest_l, normal_target)) = term_def_local(term, &body.locals)
            && is_closable_local(body, dest_l, &closure_temp_locals)
            && !ext_live_in[normal_target.0].contains(&dest_l)
        {
            close_at_start[normal_target.0].insert(dest_l);
        }

        for &si in &succs[bi] {
            if body.blocks[si].statements.is_empty()
                && matches!(body.blocks[si].terminator, Some(Terminator::Unreachable))
            {
                continue;
            }
            if Some(si) == unwind_target {
                if !block_can_unwind(&body.blocks[bi]) {
                    continue;
                }
                // On an unwind edge into a `catch` landing pad, any closable local live
                // anywhere in the throwing block (entry, intermediate points, or exit) that
                // is dead at `bb_handler` entry closes at `.start(bb_handler)`.
                for pts in &ext_point_live[bi] {
                    for &l in pts {
                        if is_closable_local(body, l, &closure_temp_locals)
                            && !ext_live_in[si].contains(&l)
                        {
                            close_at_start[si].insert(l);
                        }
                    }
                }
            } else {
                // Normal edge: any closable local live entering the terminator (covers both
                // `live_out` AND borrows whose last use was inside the terminator itself!)
                // that is dead at `si` entry closes at `.start(si)`.
                for &l in live_at_term {
                    if is_closable_local(body, l, &closure_temp_locals)
                        && !ext_live_in[si].contains(&l)
                    {
                        close_at_start[si].insert(l);
                    }
                }
            }
        }
    }

    // 6. Materialize `DropIfOwned` (for `Exclusive` / `lends` results) + `EndBorrow`
    //    in reverse `decl_seq` (LIFO / reverse dependency order).
    let emit_close_stmts = |l: Local,
                            locals: &[baml_bcu::mir::LocalDecl<PreMir>],
                            out: &mut Vec<Statement<PreMir>>| {
        let needs_drop_if_owned = locals.get(l.0).is_some_and(|d| {
            d.meta.kind == LocalKind::Exclusive
                || d.meta.is_lends_temp
                || d.meta.owns_fresh
                || lends_results.contains(&l)
        });
        if needs_drop_if_owned {
            out.push(Statement {
                kind: StatementKind::Phase(PreStmt::DropIfOwned { local: l }),
                span: None,
            });
        }
        out.push(Statement {
            kind: StatementKind::Phase(PreStmt::EndBorrow { local: l }),
            span: None,
        });
    };

    let sort_rev_decl = |list: &mut Vec<Local>, locals: &[baml_bcu::mir::LocalDecl<PreMir>]| {
        list.sort_by(|a, b| {
            let sa = locals.get(a.0).map_or(0, |d| d.meta.decl_seq);
            let sb = locals.get(b.0).map_or(0, |d| d.meta.decl_seq);
            sb.cmp(&sa).then_with(|| b.0.cmp(&a.0))
        });
        list.dedup();
        if list.len() <= 1 {
            return;
        }
        // Strict reverse-dependency order: if `child` extends `parent` (`ancestors[child]`
        // contains `parent`), `child` MUST close BEFORE `parent`!
        let mut remaining: Vec<Local> = list.clone();
        let mut ordered: Vec<Local> = Vec::with_capacity(list.len());
        let mut emitted: FxHashSet<Local> = FxHashSet::default();
        while !remaining.is_empty() {
            let pick_idx = remaining
                .iter()
                .position(|&cand| {
                    !remaining.iter().any(|&other| {
                        other != cand
                            && !emitted.contains(&other)
                            && ancestors
                                .get(&other)
                                .is_some_and(|ancs| ancs.contains(&cand))
                    })
                })
                .unwrap_or(0);
            let chosen = remaining.remove(pick_idx);
            emitted.insert(chosen);
            ordered.push(chosen);
        }
        *list = ordered;
    };

    for bi in 0..n_blocks {
        let mut start_closes: Vec<Local> = close_at_start[bi].iter().copied().collect();
        sort_rev_decl(&mut start_closes, &body.locals);

        if start_closes.is_empty() && close_after_stmt[bi].is_empty() {
            continue;
        }

        let old_stmts = std::mem::take(&mut body.blocks[bi].statements);
        let mut new_stmts = Vec::with_capacity(old_stmts.len() + start_closes.len() * 2 + 4);

        for l in start_closes {
            emit_close_stmts(l, &body.locals, &mut new_stmts);
        }

        for (idx, stmt) in old_stmts.into_iter().enumerate() {
            new_stmts.push(stmt);
            if let Some(mut closes) = close_after_stmt[bi].remove(&idx) {
                sort_rev_decl(&mut closes, &body.locals);
                for l in closes {
                    emit_close_stmts(l, &body.locals, &mut new_stmts);
                }
            }
        }

        body.blocks[bi].statements = new_stmts;
    }

    // 7. Recursively close borrows inside nested closure and defer sub-bodies.
    for bb in &mut body.blocks {
        for stmt in &mut bb.statements {
            if let StatementKind::Phase(
                PreStmt::ClosureBody { body: nested, .. }
                | PreStmt::DeferRegister { body: nested, .. },
            ) = &mut stmt.kind
            {
                close_borrows(nested);
            }
        }
    }
}
