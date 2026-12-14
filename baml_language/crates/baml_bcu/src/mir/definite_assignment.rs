//! Definite assignment: every read of a local is dominated by a write to it,
//! and every read, write, or closure capture of a captured local is dominated
//! by one of its `FreshCell`s (parameters by frame entry, where the emitter
//! cells them).
//!
//! The cell half is what lets the emitter discard an unused deref load and
//! what makes a closure created in a loop see its own iteration's binding:
//! lowering creates a captured binding's cell exactly where the binding is
//! created, and this check is the tripwire for a declaration site that did
//! not.
//!
//! A forward dataflow over "definitely assigned" and "definitely celled",
//! meeting by intersection. Roots are the entry block, with the parameters
//! assigned (and celled when captured), and each catch handler, which the
//! runtime enters with the region's error local and stack-trace local
//! written. A trap anywhere in a protected block reaches the handler, so each
//! body block's end-of-statements state flows there too; that over-counts
//! what the handler can rely on only for locals declared inside the protected
//! body, which the handler cannot name.
//!
//! The compiler's verifier runs it on every function it produces, and the
//! linker on every body it optimized, in debug builds.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
};

use super::{BlockId, Local, MirFunctionBody, Operand, Place, Rvalue, StatementKind, Terminator};

/// Check `body`, a function of `arity` parameters whose entry block is in
/// range. On the first violation, the rule it breaks, naming the local and
/// block, with `name` for the function.
pub fn check(body: &MirFunctionBody, arity: usize, name: &dyn fmt::Display) -> Result<(), String> {
    #[derive(Clone)]
    struct State {
        assigned: Vec<bool>,
        celled: Vec<bool>,
    }

    impl State {
        /// Intersect `other` into `self`; whether anything changed.
        fn meet(&mut self, other: &State) -> bool {
            let mut changed = false;
            for (mine, theirs) in self
                .assigned
                .iter_mut()
                .chain(self.celled.iter_mut())
                .zip(other.assigned.iter().chain(other.celled.iter()))
            {
                if *mine && !*theirs {
                    *mine = false;
                    changed = true;
                }
            }
            changed
        }
    }

    fn join(
        block: BlockId,
        incoming: &State,
        state_in: &mut [Option<State>],
        worklist: &mut VecDeque<BlockId>,
    ) {
        let changed = match &mut state_in[block.0] {
            Some(existing) => existing.meet(incoming),
            slot @ None => {
                *slot = Some(incoming.clone());
                true
            }
        };
        if changed {
            worklist.push_back(block);
        }
    }

    macro_rules! check {
        ($cond:expr, $($arg:tt)+) => {
            if !$cond {
                return Err(format!($($arg)+));
            }
        };
    }

    let num_locals = body.locals.len();
    let is_captured = |local: Local| body.local(local).is_captured;

    // What a terminator assigns on each outgoing edge. Handler edges from
    // traps are not terminator edges; they are added from the blocks' `unwind`.
    let edges = |term: &Terminator| -> Vec<(BlockId, Option<Local>)> {
        let local_of = |place: &Place| match place {
            Place::Local(local) => Some(*local),
            Place::Capture(_) | Place::Field { .. } | Place::Index { .. } | Place::Deref(_) => None,
        };
        match term {
            Terminator::Goto { target } => vec![(*target, None)],
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![(*then_block, None), (*else_block, None)],
            Terminator::NarrowBind {
                destination,
                then_block,
                else_block,
                ..
            } => vec![(*then_block, Some(*destination)), (*else_block, None)],
            Terminator::Switch {
                arms, otherwise, ..
            } => arms
                .iter()
                .map(|(_, block)| (*block, None))
                .chain(std::iter::once((*otherwise, None)))
                .collect(),
            Terminator::Call {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::CallValue {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::VirtualCall {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::Await {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::HeapCall {
                destination,
                target,
                unwind,
                ..
            } => std::iter::once((*target, local_of(destination)))
                .chain(unwind.map(|block| (block, None)))
                .collect(),
            Terminator::Spawn { future, resume, .. } => vec![(*resume, local_of(future))],
            Terminator::Return
            | Terminator::Unreachable
            | Terminator::Throw { .. }
            | Terminator::Rethrow { .. } => vec![],
        }
    };

    // The locals the runtime writes when it enters a handler, and the handler
    // each protected block traps to.
    let mut handler_defs: HashMap<BlockId, Vec<Local>> = HashMap::new();
    let mut trap_targets: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
    for (handler, landing) in body.handlers() {
        let defs = handler_defs.entry(handler).or_default();
        defs.push(landing.error_local);
        defs.push(landing.context_local);
    }
    for block in &body.blocks {
        if let Some(handler) = block.unwind {
            trap_targets.entry(block.id).or_default().push(handler);
        }
    }

    // Transfer function, without checks: the checks run once at the fixpoint.
    // A store through a captured local's cell gives the binding its value.
    let transfer = |state: &mut State, kind: &StatementKind| match kind {
        StatementKind::Assign {
            destination: Place::Local(local),
            ..
        } => state.assigned[local.0] = true,
        StatementKind::Assign {
            destination: Place::Deref(cell),
            ..
        } => {
            if let Some(local) = cell.local() {
                state.assigned[local.0] = true;
            }
        }
        StatementKind::FreshCell { local, carry_value } => {
            state.celled[local.0] = true;
            // The new cell holds `null` unless the old value was carried.
            if !carry_value {
                state.assigned[local.0] = false;
            }
        }
        StatementKind::Assign { .. }
        | StatementKind::Drop(_)
        | StatementKind::Intrinsic { .. }
        | StatementKind::VirtualFieldStore { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => {}
    };

    let mut entry = State {
        assigned: vec![false; num_locals],
        celled: vec![false; num_locals],
    };
    for param in (1..=arity).map(Local) {
        entry.assigned[param.0] = true;
        entry.celled[param.0] = is_captured(param);
    }

    let mut state_in: Vec<Option<State>> = vec![None; body.blocks.len()];
    let mut worklist: VecDeque<BlockId> = VecDeque::new();
    join(body.entry, &entry, &mut state_in, &mut worklist);

    // A block's state at the end of its statements, from its entry state.
    let after_statements = |block: BlockId, state_in: &[Option<State>]| -> State {
        let mut state = state_in[block.0]
            .clone()
            .unwrap_or_else(|| unreachable!("only reached blocks are processed"));
        if let Some(defs) = handler_defs.get(&block) {
            for local in defs {
                state.assigned[local.0] = true;
            }
        }
        for stmt in &body.blocks[block.0].statements {
            transfer(&mut state, &stmt.kind);
        }
        state
    };

    while let Some(block) = worklist.pop_front() {
        let out = after_statements(block, &state_in);
        if let Some(handlers) = trap_targets.get(&block) {
            for handler in handlers {
                join(*handler, &out, &mut state_in, &mut worklist);
            }
        }
        if let Some(term) = &body.blocks[block.0].terminator {
            for (successor, def) in edges(term) {
                let mut edge_state = out.clone();
                if let Some(local) = def {
                    edge_state.assigned[local.0] = true;
                }
                join(successor, &edge_state, &mut state_in, &mut worklist);
            }
        }
    }

    // Checks, at the fixpoint, over every reached block.
    for (idx, block) in body.blocks.iter().enumerate() {
        let Some(mut state) = state_in[idx].clone() else {
            continue;
        };
        let block_id = BlockId(idx);
        if let Some(defs) = handler_defs.get(&block_id) {
            for local in defs {
                state.assigned[local.0] = true;
            }
        }
        let read_local = |state: &State, local: Local, what: &str| -> Result<(), String> {
            check!(
                state.assigned[local.0],
                "{what} {local} in {block_id:?} of {name} before it is definitely assigned"
            );
            if is_captured(local) {
                check!(
                    state.celled[local.0],
                    "{what} captured {local} in {block_id:?} of {name} before its cell exists"
                );
            }
            Ok(())
        };
        // A value read. A bare captured local or capture is a cell pointer,
        // which only a closure capture operand or a `FreshCell` may name.
        let read_place = |state: &State, place: &Place| -> Result<(), String> {
            let mut place = place;
            loop {
                match place {
                    Place::Local(local) => {
                        check!(
                            !is_captured(*local),
                            "bare read of captured {local}'s pointer in {block_id:?} of {name}"
                        );
                        break read_local(state, *local, "read of");
                    }
                    Place::Capture(_) => {
                        check!(
                            false,
                            "bare read of a capture pointer in {block_id:?} of {name}"
                        );
                    }
                    Place::Deref(cell) => {
                        if let Some(local) = cell.local() {
                            read_local(state, local, "read through")?;
                        }
                        break Ok(());
                    }
                    Place::Field { base, .. } => place = base,
                    Place::Index { base, index, .. } => {
                        read_local(state, *index, "index read of")?;
                        place = base;
                    }
                }
            }
        };
        let read_operand = |state: &State, operand: &Operand| match operand {
            Operand::Copy(place) | Operand::Move(place) => read_place(state, place),
            Operand::Constant(_) => Ok(()),
        };
        // A destination: its projections are reads, and a captured local is
        // written only through its cell, which must exist.
        let write_place = |state: &State, place: &Place| -> Result<(), String> {
            match place {
                Place::Local(local) => check!(
                    !is_captured(*local),
                    "bare store to captured {local}'s pointer in {block_id:?} of {name}"
                ),
                Place::Deref(cell) => {
                    if let Some(local) = cell.local() {
                        check!(
                            state.celled[local.0],
                            "write through captured {local} in {block_id:?} of {name} before its cell exists"
                        );
                    }
                }
                Place::Capture(_) => {
                    check!(
                        false,
                        "store to a bare capture pointer in {block_id:?} of {name}"
                    );
                }
                Place::Field { .. } | Place::Index { .. } => read_place(state, place)?,
            }
            Ok(())
        };

        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    match value {
                        // A capture operand is the cell pointer: it needs the
                        // cell, not a value in it.
                        Rvalue::MakeClosure { captures, .. } => {
                            for capture in captures {
                                match capture {
                                    Operand::Copy(Place::Local(local))
                                    | Operand::Move(Place::Local(local)) => check!(
                                        state.celled[local.0],
                                        "closure captures {local} in {block_id:?} of {name} before its cell exists"
                                    ),
                                    Operand::Copy(Place::Capture(_))
                                    | Operand::Move(Place::Capture(_)) => {}
                                    Operand::Copy(_) | Operand::Move(_) | Operand::Constant(_) => {
                                        check!(
                                            false,
                                            "closure capture operand {capture:?} in {block_id:?} of {name} is not a cell pointer"
                                        );
                                    }
                                }
                            }
                        }
                        _ => {
                            let mut read = Ok(());
                            super::memory::walk_rvalue_places(value, &mut |place| {
                                if read.is_ok() {
                                    read = read_place(&state, place);
                                }
                            });
                            read?;
                        }
                    }
                    write_place(&state, destination)?;
                }
                StatementKind::FreshCell { local, carry_value } => {
                    check!(
                        is_captured(*local),
                        "fresh_cell on {local} in {block_id:?} of {name}, which no closure captures"
                    );
                    check!(
                        local.0 > arity,
                        "fresh_cell on parameter {local} in {block_id:?} of {name}; parameters are celled at entry"
                    );
                    if *carry_value {
                        read_local(&state, *local, "carrying re-cell of")?;
                    }
                }
                StatementKind::Drop(place) => read_place(&state, place)?,
                StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        read_operand(&state, arg)?;
                    }
                }
                StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    read_operand(&state, receiver)?;
                    read_operand(&state, value)?;
                }
                StatementKind::StoreGlobal { value, .. } => read_operand(&state, value)?,
                StatementKind::Nop => {}
            }
            transfer(&mut state, &stmt.kind);
        }

        match block.terminator.as_ref() {
            Some(Terminator::Branch { condition, .. }) => read_operand(&state, condition)?,
            Some(Terminator::NarrowBind { source, .. }) => read_operand(&state, source)?,
            Some(Terminator::Switch { discriminant, .. }) => read_operand(&state, discriminant)?,
            Some(Terminator::Return) => read_local(&state, Local(0), "return of")?,
            Some(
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
                },
            ) => {
                read_operand(&state, callee)?;
                for arg in args {
                    read_operand(&state, arg)?;
                }
                write_place(&state, destination)?;
            }
            Some(Terminator::VirtualCall {
                args, destination, ..
            }) => {
                for arg in args {
                    read_operand(&state, arg)?;
                }
                write_place(&state, destination)?;
            }
            Some(Terminator::HeapCall {
                type_args,
                args,
                destination,
                ..
            }) => {
                for ta in type_args {
                    read_operand(&state, ta)?;
                }
                for arg in args {
                    read_operand(&state, arg)?;
                }
                write_place(&state, destination)?;
            }
            Some(Terminator::Spawn { plan, future, .. }) => {
                read_operand(&state, plan)?;
                write_place(&state, future)?;
            }
            Some(Terminator::Await {
                future,
                destination,
                ..
            }) => {
                read_place(&state, future)?;
                write_place(&state, destination)?;
            }
            Some(Terminator::Throw { value }) => read_operand(&state, value)?,
            Some(Terminator::Rethrow { value, context }) => {
                read_operand(&state, value)?;
                read_operand(&state, context)?;
            }
            Some(Terminator::Goto { .. } | Terminator::Unreachable) | None => {}
        }
    }
    Ok(())
}
