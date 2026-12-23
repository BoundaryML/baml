use std::collections::HashMap;

use crate::{
    BinOp, Constant, MirFunctionBody, Operand, OperandKind, OptLevel, Place, Rvalue, Statement,
    StatementKind, Terminator, TyTemplate, TypeTest, UnaryOp,
};

fn scalar(constant: &Constant) -> bool {
    matches!(
        constant,
        Constant::Int(_)
            | Constant::Float(_)
            | Constant::Bool(_)
            | Constant::String(_)
            | Constant::Null
    )
}

/// Propagate immutable scalar definitions, including named bindings. Keeping the
/// definitions until ordinary DCE preserves locals used in projection positions.
///
/// A `narrow` is guarded by a type test: it takes a constant only of exactly
/// its destination's type. The constant need not be a value of the narrower
/// type (an argument an inlined callee tests, in the arm the test rules
/// out), and the local would then hold one it is not declared to.
pub(super) fn fold_constants(body: &mut MirFunctionBody, arity: usize) {
    let defs = super::count_local_defs(body);
    let mut constants: HashMap<_, Operand> = HashMap::new();
    loop {
        let previous = constants.len();
        for block in &mut body.blocks {
            for statement in &mut block.statements {
                let refused = match &statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(destination),
                        value: Rvalue::Narrow(Operand::Copy(Place::Local(source))),
                    } => !matches!(
                        constants.get(source),
                        Some(Operand::Constant(constant))
                            if constant_type(constant).as_ref()
                                == Some(&body.locals[destination.0].ty)
                    ),
                    _ => false,
                };
                if !refused {
                    super::apply_subst_to_statement(statement, &constants);
                }
                if let StatementKind::Assign { destination, value } = &mut statement.kind {
                    fold_concat_parts(value);
                    if let Some(constant) = fold(value) {
                        *value = Rvalue::Use(Operand::Constant(constant));
                    }
                    if let Place::Local(local) = destination
                        && local.0 > arity
                        && defs[local.0] == 1
                        && let Rvalue::Use(Operand::Constant(constant)) = value
                        && scalar(constant)
                    {
                        debug_assert!(
                            !body.locals[local.0].is_captured,
                            "bare store to captured {local}"
                        );
                        constants.insert(*local, Operand::Constant(constant.clone()));
                    }
                }
            }
            if let Some(term) = &mut block.terminator {
                super::apply_subst_to_terminator(term, &constants);
            }
        }
        if constants.len() == previous {
            break;
        }
    }

    for block in &mut body.blocks {
        let target = match &block.terminator {
            Some(Terminator::Branch {
                condition: Operand::Constant(Constant::Bool(value)),
                then_block,
                else_block,
            }) => Some(if *value { *then_block } else { *else_block }),
            _ => None,
        };
        if let Some(target) = target {
            block.terminator = Some(Terminator::Goto { target });
        }
    }
    simplify_boolean_diamonds(body);
}

/// Longest string constant folding builds.
const MAX_FOLDED_STRING: usize = 4096;

/// Join the adjacent constant parts of a [`Rvalue::ConcatStrings`], as
/// [`fold`] joins a `+` of two constants. Two parts left are a plain `+`, so
/// [`fold`] can finish the job; one is the value itself.
fn fold_concat_parts(value: &mut Rvalue) {
    let Rvalue::ConcatStrings(parts) = value else {
        return;
    };
    let mut folded: Vec<Operand> = Vec::with_capacity(parts.len());
    for part in std::mem::take(parts) {
        if let (
            Some(Operand::Constant(Constant::String(acc))),
            Operand::Constant(Constant::String(next)),
        ) = (folded.last_mut(), &part)
            && acc.len().saturating_add(next.len()) <= MAX_FOLDED_STRING
        {
            acc.push_str(next);
            continue;
        }
        folded.push(part);
    }
    *value = match <[Operand; 2]>::try_from(folded) {
        Ok([left, right]) => Rvalue::BinaryOp {
            op: BinOp::Add,
            kind: OperandKind::String,
            left,
            right,
        },
        Err(folded) if folded.len() == 1 => {
            Rvalue::Use(folded.into_iter().next().expect("one part"))
        }
        Err(folded) => Rvalue::ConcatStrings(folded),
    };
}

fn fold(value: &Rvalue) -> Option<Constant> {
    let int = |value| Some(Constant::Int(value));
    match value {
        Rvalue::UnaryOp {
            op,
            operand: Operand::Constant(arg),
        } => match (op, arg) {
            (UnaryOp::Not, Constant::Bool(value)) => Some(Constant::Bool(!value)),
            (UnaryOp::Neg(_), Constant::Int(value)) => int(value.wrapping_neg()),
            (UnaryOp::Neg(_), Constant::Float(value)) if value.is_finite() => {
                Some(Constant::Float(-value))
            }
            (UnaryOp::FloatAbs, Constant::Float(value)) if value.is_finite() => {
                Some(Constant::Float(value.abs()))
            }
            (UnaryOp::FloatSqrt, Constant::Float(value)) if value.is_finite() => {
                let res = value.sqrt();
                res.is_finite().then_some(Constant::Float(res))
            }
            (UnaryOp::FloatFloor, Constant::Float(value)) if value.is_finite() => {
                Some(Constant::Float(value.floor()))
            }
            (UnaryOp::FloatCeil, Constant::Float(value)) if value.is_finite() => {
                Some(Constant::Float(value.ceil()))
            }
            (UnaryOp::FloatTrunc, Constant::Float(value)) if value.is_finite() => {
                Some(Constant::Float(value.trunc()))
            }
            (UnaryOp::FloatTruncToInt, Constant::Float(value)) if value.is_finite() =>
            {
                #[allow(clippy::cast_possible_truncation)]
                int(*value as i64)
            }
            (UnaryOp::IntClz, Constant::Int(value)) => int(i64::from(value.leading_zeros())),
            (UnaryOp::IntCtz, Constant::Int(value)) => int(i64::from(value.trailing_zeros())),
            (UnaryOp::IntPopcnt, Constant::Int(value)) => int(i64::from(value.count_ones())),
            (UnaryOp::Truthy, value) => Some(Constant::Bool(match value {
                Constant::Null => false,
                Constant::Bool(value) => *value,
                Constant::Int(value) => *value != 0,
                Constant::Float(value) => *value != 0.0,
                Constant::String(value) => !value.is_empty(),
                _ => return None,
            })),
            _ => None,
        },
        Rvalue::Convert {
            from: OperandKind::Int,
            to: OperandKind::Float,
            operand: Operand::Constant(Constant::Int(value)),
        } => {
            #[allow(clippy::cast_precision_loss)] // the nearest float, as the interpreter converts
            Some(Constant::Float(*value as f64))
        }
        Rvalue::Convert {
            from: OperandKind::Int,
            to: OperandKind::Bigint,
            operand: Operand::Constant(Constant::Int(value)),
        } => Some(Constant::Bigint((*value).into())),
        Rvalue::IsType {
            operand: Operand::Constant(Constant::Null),
            test: TypeTest::Template(TyTemplate::Null),
        } => Some(Constant::Bool(true)),
        Rvalue::BinaryOp {
            op,
            left: Operand::Constant(left),
            right: Operand::Constant(right),
            ..
        } => match (left, right) {
            (Constant::Int(a), Constant::Int(b)) => match op {
                // Int arithmetic wraps; only a zero divisor stays unfolded, so
                // the runtime raises `DivisionByZero`.
                BinOp::Add => int(a.wrapping_add(*b)),
                BinOp::Sub => int(a.wrapping_sub(*b)),
                BinOp::Mul => int(a.wrapping_mul(*b)),
                BinOp::Div if *b != 0 => int(a.wrapping_div(*b)),
                BinOp::Mod if *b != 0 => int(a.wrapping_rem(*b)),
                BinOp::Div | BinOp::Mod => None,
                BinOp::BitAnd => int(a & b),
                BinOp::BitOr => int(a | b),
                BinOp::BitXor => int(a ^ b),
                BinOp::Shl => int(baml_type::int::shl(*a, *b).ok()?),
                BinOp::Shr => int(baml_type::int::shr(*a, *b).ok()?),
                _ => compare(*op, a, b).map(Constant::Bool),
            },
            (Constant::Float(a), Constant::Float(b)) if a.is_finite() && b.is_finite() => {
                if let Some(value) = compare(*op, a, b) {
                    return Some(Constant::Bool(value));
                }
                let value = match op {
                    BinOp::Add => a + b,
                    BinOp::Sub => a - b,
                    BinOp::Mul => a * b,
                    BinOp::Div if *b != 0.0 => a / b,
                    _ => return None,
                };
                value.is_finite().then_some(Constant::Float(value))
            }
            (Constant::Bool(a), Constant::Bool(b)) => compare(*op, a, b).map(Constant::Bool),
            (Constant::String(a), Constant::String(b)) => {
                if *op == BinOp::Add && a.len().saturating_add(b.len()) <= MAX_FOLDED_STRING {
                    Some(Constant::String(format!("{a}{b}")))
                } else {
                    compare(*op, a, b).map(Constant::Bool)
                }
            }
            _ => None,
        },
        _ => None,
    }
}

fn compare<T: PartialOrd>(op: BinOp, a: &T, b: &T) -> Option<bool> {
    Some(match op {
        BinOp::Eq => a == b,
        BinOp::Ne => a != b,
        BinOp::Lt => a < b,
        BinOp::Le => a <= b,
        BinOp::Gt => a > b,
        BinOp::Ge => a >= b,
        _ => return None,
    })
}

fn simplify_boolean_diamonds(body: &mut MirFunctionBody) {
    for index in 0..body.blocks.len() {
        let Some(Terminator::Branch {
            condition,
            then_block,
            else_block,
        }) = body.blocks[index].terminator.clone()
        else {
            continue;
        };
        let then_block = &body.blocks[then_block.0];
        let else_block = &body.blocks[else_block.0];
        let (
            Some(Terminator::Goto { target: then_join }),
            Some(Terminator::Goto { target: else_join }),
        ) = (&then_block.terminator, &else_block.terminator)
        else {
            continue;
        };
        if then_join != else_join {
            continue;
        }
        let ([then_stmt], [else_stmt]) = (
            then_block.statements.as_slice(),
            else_block.statements.as_slice(),
        ) else {
            continue;
        };
        let (
            StatementKind::Assign {
                destination: Place::Local(then_local),
                value: Rvalue::Use(Operand::Constant(Constant::Bool(then_value))),
            },
            StatementKind::Assign {
                destination: Place::Local(else_local),
                value: Rvalue::Use(Operand::Constant(Constant::Bool(else_value))),
            },
        ) = (&then_stmt.kind, &else_stmt.kind)
        else {
            continue;
        };
        if then_local != else_local || then_value == else_value {
            continue;
        }
        debug_assert!(
            !body.locals[then_local.0].is_captured,
            "bare store to captured {then_local}"
        );
        let statement = Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(*then_local),
                value: if *then_value {
                    Rvalue::Use(condition)
                } else {
                    Rvalue::UnaryOp {
                        op: UnaryOp::Not,
                        operand: condition,
                    }
                },
            },
            span: body.blocks[index].terminator_span,
        };
        let target = *then_join;
        body.blocks[index].statements.push(statement);
        body.blocks[index].terminator = Some(Terminator::Goto { target });
    }
}

/// Backwards liveness removes individual overwritten definitions, rather than
/// requiring the entire local to be unused. Potentially failing RHSs stay put.
pub(super) fn eliminate_dead_stores(body: &mut MirFunctionBody, arity: usize, opt: OptLevel) {
    let n = body.locals.len();
    let mut live_in = vec![vec![false; n]; body.blocks.len()];
    let order = backward_order(body);
    loop {
        let mut changed = false;
        for &index in &order {
            let block = &body.blocks[index];
            let (mut live, exceptional) = live_out(body, block, &live_in);
            for statement in block.statements.iter().rev() {
                transfer(statement, &mut live, &exceptional);
            }
            if live != live_in[block.id.0] {
                live_in[block.id.0] = live;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Compute `effects::Analysis` lazily only when a dead store has an RHS that
    // is not unconditionally discardable; keep `body` unmodified until after
    // the sweep so a lazy `Analysis::new(body)` sees the exact original IR.
    let mut effects: Option<super::effects::Analysis> = None;
    let mut pending_nops: Vec<(usize, usize)> = Vec::new();
    for index in 0..body.blocks.len() {
        let (mut live, exceptional) = live_out(body, &body.blocks[index], &live_in);
        let statements = &body.blocks[index].statements;
        for (statement_index, statement) in statements.iter().enumerate().rev() {
            let kill = if let StatementKind::Assign {
                destination: Place::Local(local),
                value,
            } = &statement.kind
                && local.0 > arity
                // Debugger-visible stores must survive at O0, even if overwritten.
                && (opt != OptLevel::Zero || body.locals[local.0].name.is_none())
                && !live[local.0]
            {
                if value.can_discard_with(|_| false) {
                    true
                } else if !super::effects::might_prove_discardable(value) {
                    false
                } else {
                    let analysis =
                        effects.get_or_insert_with(|| super::effects::Analysis::new(body));
                    analysis.discardable[index][statement_index]
                }
            } else {
                false
            };
            if kill {
                if let StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                } = &statement.kind
                {
                    debug_assert!(
                        !body.locals[local.0].is_captured,
                        "bare store to captured {local}"
                    );
                }
                pending_nops.push((index, statement_index));
            } else {
                transfer(statement, &mut live, &exceptional);
            }
        }
    }
    if !pending_nops.is_empty() {
        for (block_index, statement_index) in pending_nops {
            body.blocks[block_index].statements[statement_index].kind = StatementKind::Nop;
        }
        for block in &mut body.blocks {
            block
                .statements
                .retain(|statement| !matches!(statement.kind, StatementKind::Nop));
        }
    }
}

/// What is live out of `block`, and what is live into its handler.
fn live_out(
    body: &MirFunctionBody,
    block: &crate::BasicBlock,
    live_in: &[Vec<bool>],
) -> (Vec<bool>, Vec<bool>) {
    let mut live = vec![false; body.locals.len()];
    let mut exceptional = live.clone();
    if let Some(handler) = block.unwind {
        union(&mut exceptional, &live_in[handler.0]);
    }
    if let Some(term) = &block.terminator {
        for successor in term.successors() {
            union(&mut live, &live_in[successor.0]);
        }
        let mut uses = vec![0; live.len()];
        super::count_in_terminator(term, &mut uses);
        for (live, uses) in live.iter_mut().zip(uses) {
            *live |= uses != 0;
        }
        if matches!(term, Terminator::Return) {
            live[0] = true;
        }
    }
    union(&mut live, &exceptional);
    (live, exceptional)
}

/// Liveness across one statement, backwards; `exceptional` is live into its
/// handler, and empty for a block without one.
fn transfer(statement: &Statement, live: &mut [bool], exceptional: &[bool]) {
    if let StatementKind::Assign {
        destination: Place::Local(local),
        ..
    } = &statement.kind
    {
        live[local.0] = false;
    }
    let mut uses = vec![0; live.len()];
    super::count_in_statement(statement, &mut uses);
    for (live, uses) in live.iter_mut().zip(uses) {
        *live |= uses != 0;
    }
    // A panic can enter the handler before this statement stores its
    // result, so a local the handler reads stays live across the store.
    union(live, exceptional);
}

/// Blocks in postorder, successors before predecessors, so a backward
/// analysis settles in a sweep or two whatever order the blocks are stored in.
/// Unreachable blocks follow in stored order.
fn backward_order(body: &MirFunctionBody) -> Vec<usize> {
    let mut visited = vec![false; body.blocks.len()];
    let mut order = Vec::with_capacity(body.blocks.len());
    let mut stack = vec![(body.entry.0, false)];
    while let Some((index, done)) = stack.pop() {
        if done {
            order.push(index);
            continue;
        }
        if std::mem::replace(&mut visited[index], true) {
            continue;
        }
        stack.push((index, true));
        let block = &body.blocks[index];
        let successors = block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind);
        for successor in successors {
            if !visited[successor.0] {
                stack.push((successor.0, false));
            }
        }
    }
    order.extend((0..body.blocks.len()).filter(|index| !visited[*index]));
    order
}

fn union(into: &mut [bool], from: &[bool]) {
    for (into, from) in into.iter_mut().zip(from) {
        *into |= *from;
    }
}

/// Put infallible constants before the next call producing a consumer operand.
/// This exposes mixed prefixes like `[f(), 2, g()]` without moving any effectful
/// evaluation. Stackification may still reject carrying and inline the constant.
pub(super) fn materialize_operand_prefixes(body: &mut MirFunctionBody) {
    let defs = super::count_local_defs(body);
    let uses = super::count_local_uses(body);
    let mut calls = HashMap::new();
    for block in &body.blocks {
        if let Some(
            Terminator::Call {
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
            | Terminator::Await {
                destination: Place::Local(local),
                ..
            }
            | Terminator::HeapCall {
                destination: Place::Local(local),
                ..
            },
        ) = &block.terminator
            && defs[local.0] == 1
            && uses[local.0] == 1
        {
            calls.insert(*local, block.id);
        }
    }
    for block_index in 0..body.blocks.len() {
        let statements = body.blocks[block_index].statements.len();
        for consumer_index in 0..=statements {
            let operands = prefix_operands(&mut body.blocks[block_index], consumer_index)
                .into_iter()
                .map(|operand| operand.clone())
                .collect::<Vec<_>>();
            for (index, operand) in operands.iter().enumerate() {
                let Operand::Constant(constant) = operand else {
                    continue;
                };
                let Some(ty) = constant_type(constant) else {
                    continue;
                };
                let next = operands[index + 1..]
                    .iter()
                    .find(|operand| !matches!(operand, Operand::Constant(_)));
                let Some(Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) =
                    next
                else {
                    continue;
                };
                let Some(def_block) = calls.get(local) else {
                    continue;
                };
                if def_block.0 == block_index {
                    continue;
                }
                let temporary = crate::Local(body.locals.len());
                body.locals.push(crate::LocalDecl {
                    name: None,
                    ty,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                });
                body.blocks[def_block.0].statements.push(Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(temporary),
                        value: Rvalue::Use(Operand::Constant(constant.clone())),
                    },
                    span: None,
                });
                *prefix_operands(&mut body.blocks[block_index], consumer_index)[index] =
                    Operand::Copy(Place::Local(temporary));
            }
        }
    }
}

fn prefix_operands(block: &mut crate::BasicBlock, index: usize) -> Vec<&mut Operand> {
    if index == block.statements.len() {
        return match &mut block.terminator {
            Some(
                Terminator::Call { args, .. }
                | Terminator::CallValue { args, .. }
                | Terminator::VirtualCall { args, .. },
            ) => args.iter_mut().collect(),
            _ => Vec::new(),
        };
    }
    match &mut block.statements[index].kind {
        StatementKind::Assign { value, .. } => match value {
            Rvalue::BinaryOp { left, right, .. } => vec![left, right],
            Rvalue::Array(_, elements) | Rvalue::ConcatStrings(elements) => {
                elements.iter_mut().collect()
            }
            Rvalue::Map(_, _, elements) => elements.iter_mut().map(|(_, value)| value).collect(),
            Rvalue::Aggregate { fields, .. }
                if !fields.iter().any(|field| {
                    matches!(
                        field,
                        Operand::Copy(Place::Field { .. }) | Operand::Move(Place::Field { .. })
                    )
                }) =>
            {
                fields.iter_mut().collect()
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn constant_type(constant: &Constant) -> Option<crate::RuntimeTy> {
    use crate::RuntimeTy;
    Some(match constant {
        Constant::Int(_) => RuntimeTy::Int,
        Constant::Float(_) => RuntimeTy::Float,
        Constant::Bool(_) => RuntimeTy::Bool,
        Constant::String(_) => RuntimeTy::String,
        Constant::Null => RuntimeTy::Null,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BasicBlock, BlockId, Local, LocalDecl, RuntimeTy};

    fn binary(op: BinOp, left: Constant, right: Constant) -> Rvalue {
        let kind = match left {
            Constant::Float(_) => OperandKind::Float,
            Constant::String(_) => OperandKind::String,
            Constant::Bool(_) => OperandKind::Bool,
            _ => OperandKind::Int,
        };
        Rvalue::BinaryOp {
            op,
            kind,
            left: Operand::Constant(left),
            right: Operand::Constant(right),
        }
    }

    #[test]
    fn integer_folding_wraps_and_preserves_zero_divisor_panics() {
        let min = baml_type::int::MIN;
        let max = baml_type::int::MAX;
        for (op, left) in [(BinOp::Div, 1), (BinOp::Mod, 1)] {
            assert!(
                fold(&binary(op, Constant::Int(left), Constant::Int(0))).is_none(),
                "{left} {op:?} 0"
            );
        }
        for (op, left, right, expected) in [
            (BinOp::Add, max, 1, min),
            (BinOp::Sub, min, 1, max),
            (BinOp::Mul, max, 2, -2),
            (BinOp::Div, min, -1, min),
            (BinOp::Mod, min, -1, 0),
        ] {
            assert!(
                matches!(
                    fold(&binary(op, Constant::Int(left), Constant::Int(right))),
                    Some(Constant::Int(value)) if value == expected
                ),
                "{left} {op:?} {right}"
            );
        }
        assert!(matches!(
            fold(&Rvalue::UnaryOp {
                op: UnaryOp::Neg(OperandKind::Int),
                operand: Operand::Constant(Constant::Int(min)),
            }),
            Some(Constant::Int(value)) if value == min
        ));
        for (op, expected) in [
            (BinOp::Add, 8),
            (BinOp::Sub, 4),
            (BinOp::Mul, 12),
            (BinOp::Div, 3),
            (BinOp::Mod, 0),
            (BinOp::BitAnd, 2),
            (BinOp::BitOr, 6),
            (BinOp::BitXor, 4),
            (BinOp::Shl, 24),
            (BinOp::Shr, 1),
        ] {
            assert!(matches!(
                fold(&binary(op, Constant::Int(6), Constant::Int(2))),
                Some(Constant::Int(value)) if value == expected
            ));
        }
    }

    #[test]
    fn float_folding_rejects_zero_division_and_nonfinite_values() {
        for (op, left, right) in [
            (BinOp::Div, 1.0, 0.0),
            (BinOp::Div, 1.0, -0.0),
            (BinOp::Mul, f64::MAX, 2.0),
            (BinOp::Add, f64::INFINITY, 1.0),
            (BinOp::Add, f64::NAN, 1.0),
        ] {
            assert!(fold(&binary(op, Constant::Float(left), Constant::Float(right))).is_none());
        }
        for (op, expected) in [
            (BinOp::Add, 8.0_f64),
            (BinOp::Sub, 4.0),
            (BinOp::Mul, 12.0),
            (BinOp::Div, 3.0),
        ] {
            assert!(matches!(
                fold(&binary(op, Constant::Float(6.0), Constant::Float(2.0))),
                Some(Constant::Float(value)) if value.to_bits() == expected.to_bits()
            ));
        }
    }

    #[test]
    fn scalar_unary_ops_fold_cleanly_and_guard_nonfinite_floats() {
        let unary = |op, c| Rvalue::UnaryOp {
            op,
            operand: Operand::Constant(c),
        };
        assert!(matches!(
            fold(&unary(UnaryOp::FloatAbs, Constant::Float(-3.5))),
            Some(Constant::Float(v)) if v.to_bits() == 3.5_f64.to_bits()
        ));
        assert!(matches!(
            fold(&unary(UnaryOp::FloatSqrt, Constant::Float(9.0))),
            Some(Constant::Float(v)) if v.to_bits() == 3.0_f64.to_bits()
        ));
        assert!(fold(&unary(UnaryOp::FloatSqrt, Constant::Float(-1.0))).is_none());
        assert!(fold(&unary(UnaryOp::FloatAbs, Constant::Float(f64::NAN))).is_none());
        assert!(matches!(
            fold(&unary(UnaryOp::FloatFloor, Constant::Float(-1.5))),
            Some(Constant::Float(v)) if v.to_bits() == (-2.0_f64).to_bits()
        ));
        assert!(matches!(
            fold(&unary(UnaryOp::FloatCeil, Constant::Float(-1.5))),
            Some(Constant::Float(v)) if v.to_bits() == (-1.0_f64).to_bits()
        ));
        assert!(matches!(
            fold(&unary(UnaryOp::FloatTrunc, Constant::Float(-3.7))),
            Some(Constant::Float(v)) if v.to_bits() == (-3.0_f64).to_bits()
        ));
        assert_eq!(
            fold(&unary(UnaryOp::FloatTruncToInt, Constant::Float(-3.7))),
            Some(Constant::Int(-3))
        );
        assert!(fold(&unary(UnaryOp::FloatTruncToInt, Constant::Float(f64::NAN))).is_none());
        assert_eq!(
            fold(&unary(UnaryOp::IntClz, Constant::Int(1))),
            Some(Constant::Int(63))
        );
        assert_eq!(
            fold(&unary(UnaryOp::IntCtz, Constant::Int(8))),
            Some(Constant::Int(3))
        );
        assert_eq!(
            fold(&unary(UnaryOp::IntPopcnt, Constant::Int(7))),
            Some(Constant::Int(3))
        );
    }

    #[test]
    fn string_folding_obeys_the_allocation_limit() {
        assert!(matches!(
            fold(&binary(
                BinOp::Add,
                Constant::String("a".repeat(4095)),
                Constant::String("b".into()),
            )),
            Some(Constant::String(value)) if value.len() == 4096 && value.ends_with('b')
        ));
        assert!(
            fold(&binary(
                BinOp::Add,
                Constant::String("a".repeat(4096)),
                Constant::String("b".into()),
            ))
            .is_none()
        );
    }

    #[test]
    fn dead_stores_preserve_named_definitions_at_o0_but_optimize_temporaries() {
        let mut block = BasicBlock::new(BlockId(0));
        for (local, value) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
            block.statements.push(Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(local)),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(value))),
                },
                span: None,
            });
        }
        block.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::copy_local(Local(1)),
                    right: Operand::copy_local(Local(2)),
                },
            },
            span: None,
        });
        block.terminator = Some(Terminator::Return);
        let original = MirFunctionBody {
            blocks: vec![block],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: [None, Some("named"), None]
                .into_iter()
                .map(|name| LocalDecl {
                    name: name.map(baml_base::Name::new),
                    ty: RuntimeTy::int(),
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                })
                .collect(),
        };
        for opt in [OptLevel::Zero, OptLevel::One, OptLevel::Two] {
            let mut body = original.clone();
            eliminate_dead_stores(&mut body, 0, opt);
            let defs = super::super::count_local_defs(&body);
            assert_eq!(
                defs[1],
                if opt == OptLevel::Zero { 2 } else { 1 },
                "{opt:?}"
            );
            assert_eq!(defs[2], 1, "unnamed temporary at {opt:?}");
            if opt == OptLevel::Zero {
                super::super::optimize_body(&mut body, 0, opt, None);
                let named = body
                    .locals
                    .iter()
                    .position(|local| local.name.is_some())
                    .unwrap();
                assert_eq!(super::super::count_local_defs(&body)[named], 2);
            }
        }
    }
}
