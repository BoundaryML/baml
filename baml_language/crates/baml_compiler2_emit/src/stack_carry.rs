use std::collections::{HashMap, HashSet};

use baml_compiler2_mir::{
    AggregateKind, BinOp, Constant, FuncId, Local, MirFunctionBody, Operand, OperandKind, Place,
    Rvalue, StatementKind, Terminator, TyTemplate, TypeDefId,
};

use crate::{
    analysis::{LocalClassification, LocalDefUse, StatementRef, UseLocation},
    pull_semantics::{
        self, LocalAssignBehavior, LocalPullAction, LocalStoreBehavior, PullSink, StackEffectSink,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StackCarryKind {
    PhiLike,
    ReturnPhi,
    CallResultImmediate,
    AggregateOperand,
}

impl StackCarryKind {
    fn to_classification(self) -> LocalClassification {
        match self {
            Self::PhiLike => LocalClassification::PhiLike,
            Self::ReturnPhi => LocalClassification::ReturnPhi,
            Self::CallResultImmediate => LocalClassification::CallResultImmediate,
            Self::AggregateOperand => LocalClassification::AggregateOperand,
        }
    }
}

pub(super) fn refine_stack_carry_classifications(
    body: &MirFunctionBody,
    def_use: &HashMap<Local, LocalDefUse>,
    candidates: &HashMap<Local, StackCarryKind>,
    classifications: &mut HashMap<Local, LocalClassification>,
    predecessors: &HashMap<baml_compiler2_mir::BlockId, Vec<baml_compiler2_mir::BlockId>>,
) {
    let mut locals: Vec<Local> = candidates.keys().copied().collect();
    locals.sort_by_key(|l| stack_carry_sort_key(*l, body, def_use, candidates));

    let fallback = classifications.clone();
    for &local in &locals {
        let kind = candidates[&local];
        let is_safe =
            is_stack_carry_use_safe(local, kind, body, classifications, def_use, predecessors);
        if is_safe {
            classifications.insert(local, kind.to_classification());
        }
    }
    loop {
        let mut changed = false;
        for &local in &locals {
            if classifications[&local] == candidates[&local].to_classification()
                && !is_stack_carry_use_safe(
                    local,
                    candidates[&local],
                    body,
                    classifications,
                    def_use,
                    predecessors,
                )
            {
                classifications.insert(local, fallback[&local]);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

fn stack_carry_sort_key(
    local: Local,
    body: &MirFunctionBody,
    def_use: &HashMap<Local, LocalDefUse>,
    candidates: &HashMap<Local, StackCarryKind>,
) -> (usize, usize, usize, usize) {
    if candidates.get(&local) == Some(&StackCarryKind::AggregateOperand)
        && let Some(use_loc) = def_use.get(&local).and_then(|du| du.uses.first())
        && let Some(operands) = crate::analysis::stack_prefix_operands(body, use_loc)
        && let Some(operand_idx) = operands
            .iter()
            .position(|operand| is_operand_local(operand, local))
    {
        let stmt_idx = match use_loc.statement_ref {
            StatementRef::Statement(index) => index,
            StatementRef::Terminator => body.block(use_loc.block).statements.len(),
        };
        return (0, use_loc.block.0, stmt_idx, operand_idx);
    }

    (1, local.0, 0, 0)
}

fn is_stack_carried_local(classification: LocalClassification) -> bool {
    matches!(
        classification,
        LocalClassification::PhiLike
            | LocalClassification::ReturnPhi
            | LocalClassification::CallResultImmediate
            | LocalClassification::AggregateOperand
    )
}

#[derive(Clone, Copy, Debug)]
struct StackCarrySim {
    depth: Option<usize>,
    used: bool,
}

impl StackCarrySim {
    fn new() -> Self {
        Self {
            depth: Some(0),
            used: false,
        }
    }

    fn push(&mut self) {
        if let Some(depth) = self.depth {
            self.depth = Some(depth + 1);
        }
    }

    fn pop_n(&mut self, n: usize) -> bool {
        if n == 0 {
            return true;
        }

        let Some(depth) = self.depth else {
            return true;
        };

        if depth >= n {
            self.depth = Some(depth - n);
            true
        } else if self.used {
            self.depth = None;
            true
        } else {
            false
        }
    }

    fn use_carried_at_depth(&mut self, expected_depth: usize) -> bool {
        if self.depth == Some(expected_depth) && !self.used {
            self.used = true;
            true
        } else {
            false
        }
    }
}

fn is_stack_carry_use_safe(
    local: Local,
    kind: StackCarryKind,
    body: &MirFunctionBody,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
    predecessors: &HashMap<baml_compiler2_mir::BlockId, Vec<baml_compiler2_mir::BlockId>>,
) -> bool {
    if kind == StackCarryKind::ReturnPhi {
        return true;
    }

    let du = &def_use[&local];
    let [raw_use] = du.uses.as_slice() else {
        return false;
    };

    let Some(use_loc) = resolve_effective_use_location(raw_use, body, classifications, def_use)
    else {
        return false;
    };
    let mut sim = StackCarrySim::new();
    let mut start_statement = 0;
    let mut current_block = match kind {
        StackCarryKind::PhiLike => raw_use.block,
        StackCarryKind::CallResultImmediate | StackCarryKind::AggregateOperand => {
            let Some(def) = &du.def else {
                return false;
            };
            let def_block = body.block(def.block);
            if let StatementRef::Statement(index) = def.statement_ref {
                if kind != StackCarryKind::AggregateOperand {
                    return false;
                }
                start_statement = index + 1;
                def.block
            } else {
                match &def_block.terminator {
                    Some(
                        Terminator::Call {
                            destination,
                            target,
                            ..
                        }
                        | Terminator::CallValue {
                            destination,
                            target,
                            ..
                        }
                        | Terminator::VirtualCall {
                            destination,
                            target,
                            ..
                        }
                        | Terminator::HeapCall {
                            destination,
                            target,
                            ..
                        },
                    ) => {
                        if !matches!(destination, Place::Local(l) if *l == local) {
                            return false;
                        }
                        *target
                    }
                    Some(Terminator::Await {
                        destination,
                        target,
                        ..
                    }) => {
                        if !matches!(destination, Place::Local(l) if *l == local) {
                            return false;
                        }
                        *target
                    }
                    _ => return false,
                }
            }
        }
        StackCarryKind::ReturnPhi => unreachable!("handled above"),
    };

    let single_entry = |from, to| {
        to != body.entry
            && !body.is_handler(to)
            && predecessors
                .get(&to)
                .is_some_and(|preds| preds.as_slice() == [from])
    };
    if matches!(
        kind,
        StackCarryKind::CallResultImmediate | StackCarryKind::AggregateOperand
    ) && let Some(def) = &du.def
        && def.statement_ref == StatementRef::Terminator
        && !single_entry(def.block, current_block)
    {
        return false;
    }
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(current_block) {
            return false;
        }

        let block = body.block(current_block);

        if current_block == use_loc.block {
            match use_loc.statement_ref {
                StatementRef::Statement(stmt_idx) => {
                    if start_statement > stmt_idx {
                        return false;
                    }
                    for stmt in &block.statements[start_statement..stmt_idx] {
                        if !simulate_statement_stack(
                            &stmt.kind,
                            &mut sim,
                            local,
                            classifications,
                            def_use,
                        ) {
                            return false;
                        }
                    }

                    let Some(stmt) = block.statements.get(stmt_idx) else {
                        return false;
                    };
                    if !simulate_statement_stack(
                        &stmt.kind,
                        &mut sim,
                        local,
                        classifications,
                        def_use,
                    ) {
                        return false;
                    }
                }
                StatementRef::Terminator => {
                    for stmt in &block.statements[start_statement..] {
                        if !simulate_statement_stack(
                            &stmt.kind,
                            &mut sim,
                            local,
                            classifications,
                            def_use,
                        ) {
                            return false;
                        }
                    }

                    let Some(term) = block.terminator.as_ref() else {
                        return false;
                    };
                    if !simulate_terminator_stack(
                        term,
                        &mut sim,
                        local,
                        body,
                        classifications,
                        def_use,
                    ) {
                        return false;
                    }
                }
            }

            return sim.used;
        }

        for stmt in &block.statements[start_statement..] {
            if !simulate_statement_stack(&stmt.kind, &mut sim, local, classifications, def_use) {
                return false;
            }
        }
        start_statement = 0;

        let Some(term) = block.terminator.as_ref() else {
            return false;
        };

        let next_block = match term {
            Terminator::Goto { target } => *target,
            Terminator::Call { target, .. }
            | Terminator::CallValue { target, .. }
            | Terminator::VirtualCall { target, .. }
            | Terminator::HeapCall { target, .. }
            | Terminator::Await { target, .. }
                if kind == StackCarryKind::AggregateOperand =>
            {
                if !simulate_terminator_stack(term, &mut sim, local, body, classifications, def_use)
                {
                    return false;
                }
                *target
            }
            _ => return false,
        };
        if !single_entry(current_block, next_block) {
            return false;
        }
        current_block = next_block;
    }
}

fn resolve_effective_use_location(
    initial_use: &UseLocation,
    body: &MirFunctionBody,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> Option<UseLocation> {
    let mut current = initial_use.clone();
    let mut visited_forwarded_locals = HashSet::new();

    loop {
        let StatementRef::Statement(stmt_idx) = current.statement_ref else {
            return Some(current);
        };

        let block = body.block(current.block);
        let stmt = block.statements.get(stmt_idx)?;
        let StatementKind::Assign {
            destination: Place::Local(dest_local),
            ..
        } = &stmt.kind
        else {
            return Some(current);
        };

        let dest_class = classifications
            .get(dest_local)
            .copied()
            .unwrap_or(LocalClassification::Real);

        match dest_class {
            LocalClassification::Virtual | LocalClassification::CopyOf => {
                if !visited_forwarded_locals.insert(*dest_local) {
                    return None;
                }

                let dest_du = def_use.get(dest_local)?;
                if dest_du.uses.len() != 1 {
                    return None;
                }

                current = dest_du.uses[0].clone();
            }
            LocalClassification::Dead => return None,
            _ => return Some(current),
        }
    }
}

fn simulate_statement_stack(
    kind: &StatementKind,
    sim: &mut StackCarrySim,
    carried_local: Local,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> bool {
    match kind {
        StatementKind::Assign { destination, value } => match destination {
            Place::Local(dest_local) => {
                let class = classifications
                    .get(dest_local)
                    .copied()
                    .unwrap_or(LocalClassification::Real);

                match pull_semantics::local_assign_behavior(class) {
                    LocalAssignBehavior::Skip => {
                        true
                    }
                    LocalAssignBehavior::EvalNoStore => {
                        simulate_rvalue_pull_stack(
                            value,
                            sim,
                            carried_local,
                            classifications,
                            def_use,
                        )
                    }
                    LocalAssignBehavior::EvalAndStore => {
                        if !simulate_rvalue_pull_stack(
                            value,
                            sim,
                            carried_local,
                            classifications,
                            def_use,
                        ) {
                            return false;
                        }

                        match pull_semantics::local_store_behavior(class) {
                            LocalStoreBehavior::StoreSlot | LocalStoreBehavior::PopValue => {
                                sim.pop_n(1)
                            }
                            LocalStoreBehavior::KeepOnStack => true,
                        }
                    }
                }
            }
            Place::Deref(_) => {
                if !simulate_rvalue_pull_stack(value, sim, carried_local, classifications, def_use)
                {
                    return false;
                }
                sim.pop_n(1)
            }
            Place::Capture(_) => unreachable!("a bare capture is a pointer nothing stores to"),
            Place::Field { .. } | Place::Index { .. } => {
                let mut sink = StackCarryPullSink {
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                };
                pull_semantics::walk_projection_store(
                    &mut sink,
                    destination,
                    value,
                    |sink, value| {
                        simulate_rvalue_pull_stack(
                            value,
                            sink.sim,
                            carried_local,
                            classifications,
                            def_use,
                        )
                        .then_some(())
                        .ok_or(())
                    },
                )
                .is_ok()
            }
        },
        StatementKind::VirtualFieldStore { .. } => false,
        StatementKind::StoreGlobal { value, .. } => {
            simulate_operand_pull_stack(value, sim, carried_local, classifications, def_use)
                && sim.pop_n(1)
        }
        StatementKind::Drop(place) => {
            let mut sink = StackCarryPullSink {
                sim,
                carried_local,
                classifications,
                def_use,
            };
            pull_semantics::walk_drop_statement(&mut sink, place).is_ok()
        }
        StatementKind::FreshCell { .. } | StatementKind::Intrinsic { .. } | StatementKind::Nop => {
            true
        }
    }
}

fn simulate_terminator_stack(
    term: &Terminator,
    sim: &mut StackCarrySim,
    carried_local: Local,
    _body: &MirFunctionBody,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> bool {
    match term {
        Terminator::Goto { .. } | Terminator::Unreachable => true,
        Terminator::Branch { condition, .. } => {
            if !simulate_operand_pull_stack(condition, sim, carried_local, classifications, def_use)
            {
                return false;
            }
            sim.pop_n(1)
        }
        Terminator::NarrowBind { source, .. } => {
            if !simulate_operand_pull_stack(source, sim, carried_local, classifications, def_use) {
                return false;
            }
            sim.pop_n(1)
        }
        Terminator::Switch {
            discriminant,
            arms,
            exhaustive,
            ..
        } => {
            let pulls = crate::emit::switch_discriminant_pulls(arms, *exhaustive);
            for _ in 0..pulls {
                if !simulate_operand_pull_stack(
                    discriminant,
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                ) {
                    return false;
                }
            }
            true
        }
        Terminator::Return => {
            let mut sink = StackCarryPullSink {
                sim,
                carried_local,
                classifications,
                def_use,
            };
            if pull_semantics::walk_return_value(&mut sink).is_err() {
                return false;
            }
            sim.pop_n(1)
        }
        Terminator::Call {
            has_trace,
            callee,
            args,

            destination,
            ..
        }
        | Terminator::CallValue {
            has_trace,
            callee,
            args,
            destination,
            ..
        } => {
            if *has_trace {
                return false;
            }
            let direct = matches!(
                (term, callee),
                (
                    Terminator::Call { .. },
                    Operand::Constant(Constant::Function(_))
                )
            );
            if args.iter().any(|arg| is_operand_local(arg, carried_local)) {
                let values = args.iter().collect::<Vec<_>>();
                let mut trailing = Vec::new();
                if !direct {
                    trailing.push(callee);
                }

                return simulate_stack_consuming_aggregate(
                    AggregateStackShape {
                        value_operands: &values,
                        trailing_operands: &trailing,
                        total_pops: values.len() + trailing.len(),
                        extra_pushes_before_alloc: 0,
                    },
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                ) && simulate_store_place_stack(destination, sim, classifications);
            }
            if direct {
                let mut sink = StackCarryPullSink {
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                };
                if pull_semantics::walk_call_direct_args(&mut sink, args).is_err() {
                    return false;
                }

                if !sim.pop_n(args.len()) {
                    return false;
                }
            } else {
                let mut sink = StackCarryPullSink {
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                };
                if pull_semantics::walk_call_indirect_operands(&mut sink, callee, args, false)
                    .is_err()
                {
                    return false;
                }

                if !sim.pop_n(args.len() + 1) {
                    return false;
                }
            }
            sim.push();
            simulate_store_place_stack(destination, sim, classifications)
        }
        Terminator::VirtualCall {
            has_trace,
            args,
            destination,
            ..
        } => {
            if *has_trace {
                return false;
            }
            if args.iter().any(|arg| is_operand_local(arg, carried_local)) {
                let values = args.iter().collect::<Vec<_>>();
                let trailing = [];
                return simulate_stack_consuming_aggregate(
                    AggregateStackShape {
                        value_operands: &values,
                        trailing_operands: &trailing,
                        total_pops: values.len() + trailing.len() + 2,
                        extra_pushes_before_alloc: 2,
                    },
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                ) && simulate_store_place_stack(destination, sim, classifications);
            }
            {
                let mut sink = StackCarryPullSink {
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                };
                if pull_semantics::walk_call_direct_args(&mut sink, args).is_err() {
                    return false;
                }
            }
            sim.push();
            sim.push();

            if !sim.pop_n(args.len() + 2) {
                return false;
            }
            sim.push();
            simulate_store_place_stack(destination, sim, classifications)
        }
        Terminator::Spawn { plan, future, .. } => {
            let mut sink = StackCarryPullSink {
                sim,
                carried_local,
                classifications,
                def_use,
            };
            if pull_semantics::walk_operand_pull(&mut sink, plan).is_err() {
                return false;
            }
            if !sim.pop_n(1) {
                return false;
            }
            sim.push();
            simulate_store_place_stack(future, sim, classifications)
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            let mut sink = StackCarryPullSink {
                sim,
                carried_local,
                classifications,
                def_use,
            };
            if pull_semantics::walk_await_future(&mut sink, future).is_err() {
                return false;
            }
            if !sim.pop_n(1) {
                return false;
            }
            sim.push();
            simulate_store_place_stack(destination, sim, classifications)
        }
        Terminator::Throw { value } => {
            let mut sink = StackCarryPullSink {
                sim,
                carried_local,
                classifications,
                def_use,
            };
            if pull_semantics::walk_operand_pull(&mut sink, value).is_err() {
                return false;
            }
            sim.pop_n(1)
        }
        Terminator::Rethrow { value, context } => {
            let mut sink = StackCarryPullSink {
                sim,
                carried_local,
                classifications,
                def_use,
            };
            if pull_semantics::walk_operand_pull(&mut sink, value).is_err()
                || pull_semantics::walk_operand_pull(&mut sink, context).is_err()
            {
                return false;
            }
            sim.pop_n(2)
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            if type_args.is_empty() && args.iter().any(|arg| is_operand_local(arg, carried_local)) {
                let values = args.iter().collect::<Vec<_>>();
                let trailing = [];
                return simulate_stack_consuming_aggregate(
                    AggregateStackShape {
                        value_operands: &values,
                        trailing_operands: &trailing,
                        total_pops: values.len() + trailing.len() + 1,
                        extra_pushes_before_alloc: 1,
                    },
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                ) && simulate_store_place_stack(destination, sim, classifications);
            }
            {
                let mut sink = StackCarryPullSink {
                    sim,
                    carried_local,
                    classifications,
                    def_use,
                };
                if pull_semantics::walk_call_direct_args(&mut sink, args).is_err() {
                    return false;
                }
                for ty_arg in type_args {
                    if pull_semantics::walk_operand_pull(&mut sink, ty_arg).is_err() {
                        return false;
                    }
                }
            }
            sim.push();
            if !type_args.is_empty() {
                if !sim.pop_n(type_args.len() + 1) {
                    return false;
                }
                sim.push();
            }
            if !sim.pop_n(args.len() + 1) {
                return false;
            }
            sim.push();
            simulate_store_place_stack(destination, sim, classifications)
        }
    }
}

fn simulate_store_place_stack(
    place: &Place,
    sim: &mut StackCarrySim,
    classifications: &HashMap<Local, LocalClassification>,
) -> bool {
    match place {
        Place::Local(local) => {
            let class = classifications
                .get(local)
                .copied()
                .unwrap_or(LocalClassification::Real);
            match pull_semantics::local_store_behavior(class) {
                LocalStoreBehavior::StoreSlot | LocalStoreBehavior::PopValue => sim.pop_n(1),
                LocalStoreBehavior::KeepOnStack => true,
            }
        }
        Place::Deref(_) => sim.pop_n(1),
        Place::Capture(_) => unreachable!("a bare capture is a pointer nothing stores to"),
        Place::Field { .. } | Place::Index { .. } => false,
    }
}

fn simulate_operand_pull_stack(
    operand: &Operand,
    sim: &mut StackCarrySim,
    carried_local: Local,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> bool {
    let mut sink = StackCarryPullSink {
        sim,
        carried_local,
        classifications,
        def_use,
    };
    pull_semantics::walk_operand_pull(&mut sink, operand).is_ok()
}

fn simulate_rvalue_pull_stack(
    rvalue: &Rvalue,
    sim: &mut StackCarrySim,
    carried_local: Local,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> bool {
    if let Some(result) =
        simulate_operand_prefix_pull_stack(rvalue, sim, carried_local, classifications, def_use)
    {
        return result;
    }

    if matches!(
        rvalue,
        Rvalue::Aggregate {
            kind: AggregateKind::Class { .. },
            fields,
        } if fields.iter().any(is_class_field_copy_operand)
    ) {
        return false;
    }

    if let Rvalue::BinaryOp {
        op,
        kind,
        left,
        right,
    } = rvalue
        && is_operand_local(right, carried_local)
        && !operand_mentions_local(left, carried_local)
        && is_safe_reversed_commutative_binary(*op, *kind)
    {
        if !simulate_operand_pull_stack(left, sim, carried_local, classifications, def_use) {
            return false;
        }
        if !sim.use_carried_at_depth(1) {
            return false;
        }
        if !sim.pop_n(2) {
            return false;
        }
        sim.push();
        return true;
    }

    if let Rvalue::MakeBoundMethod {
        receiver,
        frame: baml_compiler2_mir::BoundFrame::Receiver,
        ..
    } = rvalue
    {
        let mut sink = StackCarryPullSink {
            sim,
            carried_local,
            classifications,
            def_use,
        };
        if pull_semantics::walk_operand_pull(&mut sink, receiver).is_err() {
            return false;
        }
        if !sim.pop_n(1) {
            return false;
        }
        sim.push();
        return true;
    }
    if matches!(
        rvalue,
        Rvalue::MakeBoundMethod {
            frame: baml_compiler2_mir::BoundFrame::Explicit(_),
            ..
        } | Rvalue::MakeVirtualBoundMethod { .. }
            | Rvalue::MakeVirtualFunction { .. }
            | Rvalue::VirtualFieldAccess { .. }
            | Rvalue::Heap { .. }
    ) {
        return false;
    }
    let mut sink = StackCarryPullSink {
        sim,
        carried_local,
        classifications,
        def_use,
    };
    pull_semantics::walk_rvalue_pull(&mut sink, rvalue).is_ok()
}

fn simulate_operand_prefix_pull_stack(
    rvalue: &Rvalue,
    sim: &mut StackCarrySim,
    carried_local: Local,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> Option<bool> {
    match rvalue {
        Rvalue::BinaryOp { left, right, .. }
            if [left, right].iter().all(|operand| {
                operand_as_local(operand).is_some_and(|local| {
                    local == carried_local
                        || classifications
                            .get(&local)
                            .copied()
                            .is_some_and(is_stack_carried_local)
                })
            }) =>
        {
            Some(simulate_stack_consuming_aggregate(
                AggregateStackShape {
                    value_operands: &[left, right],
                    trailing_operands: &[],
                    total_pops: 2,
                    extra_pushes_before_alloc: 0,
                },
                sim,
                carried_local,
                classifications,
                def_use,
            ))
        }
        Rvalue::Array(_, elements) | Rvalue::ConcatStrings(elements) => {
            let values = elements.iter().collect::<Vec<_>>();
            Some(simulate_stack_consuming_aggregate(
                AggregateStackShape {
                    value_operands: &values,
                    trailing_operands: &[],
                    total_pops: elements.len(),
                    extra_pushes_before_alloc: 0,
                },
                sim,
                carried_local,
                classifications,
                def_use,
            ))
        }
        Rvalue::Map(_, _, entries) => {
            let values = entries
                .iter()
                .map(|(_key, value)| value)
                .collect::<Vec<_>>();
            let keys = entries.iter().map(|(key, _value)| key).collect::<Vec<_>>();
            Some(simulate_stack_consuming_aggregate(
                AggregateStackShape {
                    value_operands: &values,
                    trailing_operands: &keys,
                    total_pops: entries.len() * 2,
                    extra_pushes_before_alloc: 0,
                },
                sim,
                carried_local,
                classifications,
                def_use,
            ))
        }
        Rvalue::Aggregate {
            kind: baml_compiler2_mir::AggregateKind::Array,
            fields,
        } => {
            let values = fields.iter().collect::<Vec<_>>();
            Some(simulate_stack_consuming_aggregate(
                AggregateStackShape {
                    value_operands: &values,
                    trailing_operands: &[],
                    total_pops: fields.len(),
                    extra_pushes_before_alloc: 0,
                },
                sim,
                carried_local,
                classifications,
                def_use,
            ))
        }
        Rvalue::Aggregate {
            kind: baml_compiler2_mir::AggregateKind::Tuple { .. },
            fields,
        } => {
            let values = fields.iter().collect::<Vec<_>>();
            Some(simulate_stack_consuming_aggregate(
                AggregateStackShape {
                    value_operands: &values,
                    trailing_operands: &[],
                    total_pops: fields.len() + 1,
                    extra_pushes_before_alloc: 1,
                },
                sim,
                carried_local,
                classifications,
                def_use,
            ))
        }
        Rvalue::Aggregate {
            kind:
                baml_compiler2_mir::AggregateKind::Class {
                    type_arg_templates, ..
                },
            fields,
        } if !fields.iter().any(is_class_field_copy_operand) => {
            let values = fields.iter().collect::<Vec<_>>();
            Some(simulate_stack_consuming_aggregate(
                AggregateStackShape {
                    value_operands: &values,
                    trailing_operands: &[],
                    total_pops: fields.len() + type_arg_templates.len(),
                    extra_pushes_before_alloc: type_arg_templates.len(),
                },
                sim,
                carried_local,
                classifications,
                def_use,
            ))
        }
        Rvalue::Aggregate { .. } => None,
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct AggregateStackShape<'a> {
    value_operands: &'a [&'a Operand],
    trailing_operands: &'a [&'a Operand],
    total_pops: usize,
    extra_pushes_before_alloc: usize,
}

fn simulate_stack_consuming_aggregate(
    shape: AggregateStackShape<'_>,
    sim: &mut StackCarrySim,
    carried_local: Local,
    classifications: &HashMap<Local, LocalClassification>,
    def_use: &HashMap<Local, LocalDefUse>,
) -> bool {
    let mut prefix_len = 0;
    let mut carried_pos = None;

    for operand in shape.value_operands {
        let Some(local) = operand_as_local(operand) else {
            break;
        };

        let classification = classifications
            .get(&local)
            .copied()
            .unwrap_or(LocalClassification::Real);
        if local != carried_local && !is_stack_carried_local(classification) {
            break;
        }

        if local == carried_local {
            carried_pos = Some(prefix_len);
        }
        prefix_len += 1;
    }

    let Some(carried_pos) = carried_pos else {
        return false;
    };
    let expected_depth = prefix_len - carried_pos - 1;
    if !sim.use_carried_at_depth(expected_depth) {
        return false;
    }

    for operand in shape.value_operands.iter().skip(prefix_len) {
        if !simulate_operand_pull_stack(operand, sim, carried_local, classifications, def_use) {
            return false;
        }
    }
    for operand in shape.trailing_operands {
        if !simulate_operand_pull_stack(operand, sim, carried_local, classifications, def_use) {
            return false;
        }
    }
    for _ in 0..shape.extra_pushes_before_alloc {
        sim.push();
    }

    if !sim.pop_n(shape.total_pops) {
        return false;
    }
    sim.push();
    true
}

#[cfg(test)]
fn aggregate_value_operand_index(rvalue: &Rvalue, local: Local) -> Option<usize> {
    let operands: Vec<&Operand> = match rvalue {
        Rvalue::Array(_, elements) | Rvalue::ConcatStrings(elements) => elements.iter().collect(),
        Rvalue::Map(_, _, entries) => entries.iter().map(|(_key, value)| value).collect(),
        Rvalue::Aggregate {
            kind:
                baml_compiler2_mir::AggregateKind::Array
                | baml_compiler2_mir::AggregateKind::Tuple { .. },
            fields,
        } => fields.iter().collect(),
        Rvalue::Aggregate {
            kind: baml_compiler2_mir::AggregateKind::Class { .. },
            fields,
        } if !fields.iter().any(is_class_field_copy_operand) => fields.iter().collect(),
        Rvalue::Aggregate { .. } => return None,
        _ => return None,
    };

    operands
        .iter()
        .position(|operand| operand_as_local(operand) == Some(local))
}

fn operand_as_local(operand: &Operand) -> Option<Local> {
    match operand {
        Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) => Some(*local),
        _ => None,
    }
}

fn is_class_field_copy_operand(operand: &Operand) -> bool {
    let place = match operand {
        Operand::Copy(place) | Operand::Move(place) => place,
        Operand::Constant(_) => return false,
    };
    matches!(place, Place::Field { .. })
}

fn is_operand_local(operand: &Operand, local: Local) -> bool {
    matches!(
        operand,
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if *l == local
    )
}

fn operand_mentions_local(operand: &Operand, local: Local) -> bool {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => place_mentions_local(place, local),
        Operand::Constant(_) => false,
    }
}

fn place_mentions_local(place: &Place, local: Local) -> bool {
    match place {
        Place::Local(l) => *l == local,
        Place::Field { base, .. } => place_mentions_local(base, local),
        Place::Deref(cell) => cell.local() == Some(local),
        Place::Index { base, index, .. } => *index == local || place_mentions_local(base, local),
        Place::Capture(_) => false,
    }
}

fn is_safe_reversed_commutative_binary(op: BinOp, kind: OperandKind) -> bool {
    matches!(op, BinOp::Add | BinOp::Mul) && matches!(kind, OperandKind::Int | OperandKind::Float)
}

struct StackCarryPullSink<'a> {
    sim: &'a mut StackCarrySim,
    carried_local: Local,
    classifications: &'a HashMap<Local, LocalClassification>,
    def_use: &'a HashMap<Local, LocalDefUse>,
}

impl PullSink for StackCarryPullSink<'_> {
    type Error = ();

    fn trace_hook_settings(&mut self, _with_settings: bool) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn pull_constant(
        &mut self,
        _constant: &baml_compiler2_mir::Constant,
    ) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn pull_local(&mut self, local: Local) -> Result<LocalPullAction, Self::Error> {
        if local == self.carried_local {
            if self.sim.depth != Some(0) || self.sim.used {
                return Err(());
            }
            self.sim.used = true;
            return Ok(LocalPullAction::Done);
        }

        let class = self
            .classifications
            .get(&local)
            .copied()
            .unwrap_or(LocalClassification::Real);

        match class {
            LocalClassification::Virtual => {
                let def = self
                    .def_use
                    .get(&local)
                    .and_then(|du| du.def.as_ref())
                    .ok_or(())?;
                if matches!(
                    def.rvalue,
                    Rvalue::MakeBoundMethod { .. }
                        | Rvalue::MakeVirtualBoundMethod { .. }
                        | Rvalue::MakeVirtualFunction { .. }
                        | Rvalue::VirtualFieldAccess { .. }
                        | Rvalue::Heap { .. }
                ) {
                    return Err(());
                }
                if let Some(ok) = simulate_operand_prefix_pull_stack(
                    &def.rvalue,
                    self.sim,
                    self.carried_local,
                    self.classifications,
                    self.def_use,
                ) {
                    return if ok {
                        Ok(LocalPullAction::Done)
                    } else {
                        Err(())
                    };
                }
                Ok(LocalPullAction::Inline(Box::new(def.rvalue.clone())))
            }
            other if is_stack_carried_local(other) => Err(()),
            _ => {
                self.sim.push();
                Ok(LocalPullAction::Done)
            }
        }
    }

    fn load_field(&mut self, _field: usize, _name: &str, _base: &Place) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn load_index(
        &mut self,
        _kind: baml_compiler2_mir::IndexKind,
        _base: &Place,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(2) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn binary_op(
        &mut self,
        _op: baml_compiler2_mir::BinOp,
        _kind: OperandKind,
        _left: &Operand,
        _right: &Operand,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(2) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn convert(&mut self, _from: OperandKind, _to: OperandKind) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn omitted_test(&mut self) -> Result<(), Self::Error> {
        if !self.sim.pop_n(2) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn unary_op(&mut self, _op: baml_compiler2_mir::UnaryOp) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn null_test(&mut self) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn concat_strings(&mut self, len: usize) -> Result<(), Self::Error> {
        if !self.sim.pop_n(len) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn alloc_array(&mut self, _element_ty: &TyTemplate, len: usize) -> Result<(), Self::Error> {
        if !self.sim.pop_n(len) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn alloc_tuple(&mut self, _tuple_ty: &TyTemplate, len: usize) -> Result<(), Self::Error> {
        if !self.sim.pop_n(len) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn alloc_uint8array(&mut self, _bytes: &[u8]) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn alloc_map(
        &mut self,
        _key_ty: &TyTemplate,
        _value_ty: &TyTemplate,
        len: usize,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(len * 2) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn alloc_class_instance(
        &mut self,
        _class: TypeDefId,
        ntypeargs: u16,
    ) -> Result<(), Self::Error> {
        if ntypeargs > 0 {
            if !self.sim.pop_n(ntypeargs as usize) {
                return Err(());
            }
        }
        self.sim.push();
        Ok(())
    }

    fn init_class_instance(
        &mut self,
        _class: TypeDefId,
        ntypeargs: u16,
        field_count: usize,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(field_count + usize::from(ntypeargs)) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn init_field(&mut self, _field_idx: usize, _name: &str) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        Ok(())
    }

    fn discriminant(&mut self) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn type_tag(&mut self) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn len_of_place(&mut self, place: &Place) -> Result<(), Self::Error> {
        pull_semantics::walk_place_pull(self, place)?;
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn is_type(&mut self, _test: &baml_compiler2_mir::TypeTest) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn is_type_tag(&mut self, _tag: i64) -> Result<(), Self::Error> {
        if !self.sim.pop_n(1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn load_type(&mut self, _template: &baml_compiler2_mir::TyTemplate) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn load_current_package(&mut self) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn satisfies_bound(&mut self) -> Result<(), Self::Error> {
        if !self.sim.pop_n(2) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn make_closure(&mut self, lambda_idx: usize, capture_count: usize) -> Result<(), Self::Error> {
        self.make_closure_with_type_args(lambda_idx, capture_count, 0)
    }

    fn make_closure_with_type_args(
        &mut self,
        _lambda_idx: usize,
        capture_count: usize,
        ntypeargs: usize,
    ) -> Result<(), Self::Error> {
        let total_pops = capture_count + ntypeargs;
        if !self.sim.pop_n(total_pops) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn make_generic_function(
        &mut self,
        _func: FuncId,
        ntypeargs: usize,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(ntypeargs) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn make_generic_function_from_value(&mut self, ntypeargs: usize) -> Result<(), Self::Error> {
        if !self.sim.pop_n(ntypeargs + 1) {
            return Err(());
        }
        self.sim.push();
        Ok(())
    }

    fn load_deref_local(&mut self, _local: Local) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn load_capture_value(&mut self, _idx: usize) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn load_capture_ref(&mut self, _idx: usize) -> Result<(), Self::Error> {
        self.sim.push();
        Ok(())
    }

    fn resolve_field_name(&self, _base: &Place, field_idx: usize) -> String {
        format!("{field_idx}")
    }

    fn class_field_name(&self, _class: TypeDefId, field_idx: usize) -> String {
        format!("{field_idx}")
    }
}

impl StackEffectSink for StackCarryPullSink<'_> {
    fn store_field_value(
        &mut self,
        _field: usize,
        _name: &str,
        _base: &Place,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(2) {
            return Err(());
        }
        Ok(())
    }

    fn store_index_value(
        &mut self,
        _kind: baml_compiler2_mir::IndexKind,
        _base: &Place,
    ) -> Result<(), Self::Error> {
        if !self.sim.pop_n(3) {
            return Err(());
        }
        Ok(())
    }

    fn pop_values(&mut self, n: usize) -> Result<(), Self::Error> {
        if !self.sim.pop_n(n) {
            return Err(());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use baml_compiler2_mir::{
        AggregateKind, BasicBlock, LocalDecl, RealizedTy, RuntimeTy, Statement, TyTemplate,
    };

    use super::*;

    fn int_ty() -> RuntimeTy {
        RuntimeTy::Int
    }

    fn local_decl(ty: RuntimeTy) -> LocalDecl {
        LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    fn body_with_locals(local_tys: Vec<RuntimeTy>) -> MirFunctionBody {
        MirFunctionBody {
            blocks: vec![BasicBlock {
                id: baml_compiler2_mir::BlockId(0),
                statements: Vec::<Statement>::new(),
                terminator: Some(Terminator::Return),
                span: None,
                terminator_span: None,
                unwind: None,
                handling: None,
                landing: None,
                shielded: false,
                inline: None,
            }],
            entry: baml_compiler2_mir::BlockId(0),
            locals: local_tys.into_iter().map(local_decl).collect(),
            captures: Vec::new(),
        }
    }

    fn stack_carried_classifications(
        locals: impl IntoIterator<Item = Local>,
    ) -> HashMap<Local, LocalClassification> {
        locals
            .into_iter()
            .map(|local| (local, LocalClassification::CallResultImmediate))
            .collect()
    }

    #[test]
    fn inlined_binary_prefix_preserves_both_operand_depths() {
        use baml_compiler2_mir::BlockId;

        use crate::analysis::{AnalysisResult, OptLevel};

        let left = Local(1);
        let right = Local(2);
        let mut body = body_with_locals(vec![int_ty(), int_ty(), int_ty()]);
        body.blocks[0].statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(left),
                value: Rvalue::Use(Operand::Constant(Constant::Int(20))),
            },
            span: None,
        });
        body.blocks[0].terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Null),
            args: vec![],
            ntypeargs: 0,

            destination: Place::Local(right),
            target: BlockId(1),
            unwind: None,
        });
        let mut continuation = BasicBlock::new(BlockId(1));
        continuation.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Sub,
                    kind: OperandKind::Int,
                    left: Operand::copy_local(left),
                    right: Operand::copy_local(right),
                },
            },
            span: None,
        });
        continuation.terminator = Some(Terminator::Return);
        body.blocks.push(continuation);
        let analysis = AnalysisResult::analyze(&body, 0, OptLevel::One);
        assert_eq!(
            analysis.classifications[&Local(0)],
            LocalClassification::Virtual
        );
        for (local, expected_depth) in [(left, 1), (right, 0)] {
            assert_eq!(
                analysis.classifications[&local],
                LocalClassification::AggregateOperand
            );
            for depth in [0, 1] {
                let mut sim = StackCarrySim {
                    depth: Some(depth),
                    used: false,
                };
                assert_eq!(
                    simulate_operand_pull_stack(
                        &Operand::copy_local(Local(0)),
                        &mut sim,
                        local,
                        &analysis.classifications,
                        &analysis.def_use,
                    ),
                    depth == expected_depth,
                    "{local:?} at depth {depth}"
                );
            }
        }
    }

    #[test]
    fn aggregate_stack_carry_accepts_array_value_prefix() {
        let carried = Local(1);
        let sibling = Local(2);
        let classifications = stack_carried_classifications([sibling]);
        let mut sim = StackCarrySim {
            depth: Some(1),
            used: false,
        };

        let ok = simulate_operand_prefix_pull_stack(
            &Rvalue::Array(
                TyTemplate::from(RealizedTy::unknown()),
                vec![
                    Operand::copy_local(carried),
                    Operand::copy_local(sibling),
                    Operand::Constant(Constant::Int(1)),
                ],
            ),
            &mut sim,
            carried,
            &classifications,
            &HashMap::new(),
        );

        assert_eq!(ok, Some(true));
        assert!(sim.used);
    }

    #[test]
    fn aggregate_stack_carry_accepts_mir_array_aggregate_prefix() {
        let carried = Local(2);
        let sibling = Local(1);
        let classifications = stack_carried_classifications([sibling]);
        let mut sim = StackCarrySim {
            depth: Some(0),
            used: false,
        };

        let ok = simulate_operand_prefix_pull_stack(
            &Rvalue::Aggregate {
                kind: AggregateKind::Array,
                fields: vec![Operand::copy_local(sibling), Operand::copy_local(carried)],
            },
            &mut sim,
            carried,
            &classifications,
            &HashMap::new(),
        );

        assert_eq!(ok, Some(true));
        assert!(sim.used);
    }

    #[test]
    fn aggregate_stack_carry_simulates_map_values_and_trailing_keys() {
        let carried = Local(1);
        let sibling = Local(2);
        let classifications = stack_carried_classifications([sibling]);
        let mut sim = StackCarrySim {
            depth: Some(1),
            used: false,
        };

        let ok = simulate_operand_prefix_pull_stack(
            &Rvalue::Map(
                TyTemplate::from(RealizedTy::string()),
                TyTemplate::from(RealizedTy::unknown()),
                vec![
                    (
                        Operand::Constant(Constant::String("a".to_string())),
                        Operand::copy_local(carried),
                    ),
                    (
                        Operand::Constant(Constant::String("b".to_string())),
                        Operand::copy_local(sibling),
                    ),
                ],
            ),
            &mut sim,
            carried,
            &classifications,
            &HashMap::new(),
        );

        assert_eq!(ok, Some(true));
        assert!(sim.used);
    }

    #[test]
    fn map_key_is_not_an_aggregate_value_operand() {
        let key = Local(1);
        let value = Local(2);
        let rvalue = Rvalue::Map(
            TyTemplate::from(RealizedTy::string()),
            TyTemplate::from(RealizedTy::unknown()),
            vec![(Operand::copy_local(key), Operand::copy_local(value))],
        );

        assert_eq!(aggregate_value_operand_index(&rvalue, value), Some(0));
        assert_eq!(aggregate_value_operand_index(&rvalue, key), None);
    }

    #[test]
    fn aggregate_stack_carry_rejects_non_stack_carried_prefix() {
        let carried = Local(2);
        let real_prefix = Local(1);
        let mut sim = StackCarrySim {
            depth: Some(0),
            used: false,
        };

        let ok = simulate_operand_prefix_pull_stack(
            &Rvalue::Array(
                TyTemplate::from(RealizedTy::unknown()),
                vec![
                    Operand::copy_local(real_prefix),
                    Operand::copy_local(carried),
                ],
            ),
            &mut sim,
            carried,
            &HashMap::new(),
            &HashMap::new(),
        );

        assert_eq!(ok, Some(false));
        assert!(!sim.used);
    }

    #[test]
    fn class_aggregate_stack_carry_accounts_for_type_args() {
        let carried = Local(2);
        let sibling = Local(1);
        let classifications = stack_carried_classifications([sibling]);
        let mut sim = StackCarrySim {
            depth: Some(0),
            used: false,
        };

        let ok = simulate_operand_prefix_pull_stack(
            &Rvalue::Aggregate {
                kind: AggregateKind::Class {
                    class: TypeDefId::new(0),
                    finalizable: false,
                    type_arg_templates: vec![TyTemplate::from(
                        baml_compiler2_mir::RealizedTy::int(),
                    )],
                },
                fields: vec![Operand::copy_local(sibling), Operand::copy_local(carried)],
            },
            &mut sim,
            carried,
            &classifications,
            &HashMap::new(),
        );

        assert_eq!(ok, Some(true));
        assert!(sim.used);
    }

    #[test]
    fn tuple_aggregate_stack_carry_accounts_for_trailing_load_type() {
        let carried = Local(1);
        let sibling = Local(2);
        let classifications = stack_carried_classifications([sibling]);
        let mut sim = StackCarrySim {
            depth: Some(1),
            used: false,
        };

        let ok = simulate_operand_prefix_pull_stack(
            &Rvalue::Aggregate {
                kind: AggregateKind::Tuple {
                    element_templates: vec![
                        TyTemplate::from(RealizedTy::int()),
                        TyTemplate::from(RealizedTy::int()),
                        TyTemplate::from(RealizedTy::int()),
                    ],
                },
                fields: vec![
                    Operand::copy_local(carried),
                    Operand::copy_local(sibling),
                    Operand::Constant(Constant::Int(1)),
                ],
            },
            &mut sim,
            carried,
            &classifications,
            &HashMap::new(),
        );

        assert_eq!(ok, Some(true));
        assert!(sim.used);
        assert_eq!(sim.depth, None);
    }

    #[test]
    fn class_aggregate_with_field_copy_is_not_modeled_as_init_plan() {
        let carried = Local(1);
        let rvalue = Rvalue::Aggregate {
            kind: AggregateKind::Class {
                class: TypeDefId::new(0),
                finalizable: false,
                type_arg_templates: vec![],
            },
            fields: vec![Operand::Copy(Place::Field {
                base: Box::new(Place::Local(carried)),
                field: 0,
            })],
        };
        let mut sim = StackCarrySim::new();

        assert_eq!(
            simulate_operand_prefix_pull_stack(
                &rvalue,
                &mut sim,
                carried,
                &HashMap::new(),
                &HashMap::new(),
            ),
            None
        );
    }

    #[test]
    fn class_spread_rejects_call_result_immediate_before_incremental_init() {
        let carried = Local(1);
        let spread_base = Local(2);
        let rvalue = Rvalue::Aggregate {
            kind: AggregateKind::Class {
                class: TypeDefId::new(0),
                finalizable: false,
                type_arg_templates: vec![],
            },
            fields: vec![
                Operand::copy_local(carried),
                Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(spread_base)),
                    field: 1,
                }),
            ],
        };
        let mut sim = StackCarrySim::new();

        assert!(!simulate_rvalue_pull_stack(
            &rvalue,
            &mut sim,
            carried,
            &HashMap::new(),
            &HashMap::new(),
        ));
        assert!(!sim.used);
    }

    #[test]
    fn reversed_commutative_binary_requires_a_numeric_kind() {
        assert!(is_safe_reversed_commutative_binary(
            BinOp::Add,
            OperandKind::Int
        ));
        assert!(is_safe_reversed_commutative_binary(
            BinOp::Mul,
            OperandKind::Float
        ));
        assert!(!is_safe_reversed_commutative_binary(
            BinOp::Add,
            OperandKind::String
        ));
        assert!(!is_safe_reversed_commutative_binary(
            BinOp::Sub,
            OperandKind::Int
        ));
    }

    #[test]
    fn rvalue_stack_simulation_accepts_reversed_commutative_call_result() {
        let carried = Local(1);
        let mut sim = StackCarrySim::new();

        let ok = simulate_rvalue_pull_stack(
            &Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::Int,
                left: Operand::Constant(Constant::Int(1)),
                right: Operand::copy_local(carried),
            },
            &mut sim,
            carried,
            &HashMap::new(),
            &HashMap::new(),
        );

        assert!(ok);
        assert!(sim.used);
    }

    #[test]
    fn init_class_instance_stack_effect_pops_fields_and_type_args() {
        let carried = Local(1);
        let mut sim = StackCarrySim {
            depth: Some(4),
            used: false,
        };
        let classifications = HashMap::new();
        let def_use = HashMap::new();
        let mut sink = StackCarryPullSink {
            sim: &mut sim,
            carried_local: carried,
            classifications: &classifications,
            def_use: &def_use,
        };

        sink.init_class_instance(TypeDefId::new(0), 1, 2).unwrap();

        assert_eq!(sim.depth, Some(2));
    }
}
