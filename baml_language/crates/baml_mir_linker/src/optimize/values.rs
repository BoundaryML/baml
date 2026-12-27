//! Scalar constant folding, branch/diamond simplification, dead store
//! elimination, and infallible operand-prefix materialization.
//!
//! Pure, Salsa-free port of `baml_compiler2_mir::optimize::values`.

use baml_bcu::mir::{
    BasicBlock, BinOp, Constant, Local, LocalDecl, MirFunctionBody, Operand, OperandKind, OptLevel,
    Place, RuntimeTy, Rvalue, Statement, StatementKind, Terminator, TyTemplate, TypeTest, UnaryOp,
};
use rustc_hash::FxHashMap;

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
///
/// Returns `true` if any statement or terminator was rewritten.
pub(super) fn fold_constants(body: &mut MirFunctionBody, arity: usize) -> bool {
    let defs = super::count_local_defs(body);
    let mut constants: FxHashMap<Local, Operand> = FxHashMap::default();
    let mut changed = false;
    loop {
        let previous = constants.len();
        for block in &mut body.blocks {
            for statement in &mut block.statements {
                let refused = match &statement.kind {
                    StatementKind::Assign {
                        destination,
                        value:
                            Rvalue::Narrow(
                                Operand::Copy(Place::Local(source))
                                | Operand::Move(Place::Local(source)),
                            ),
                    } if constants.contains_key(source) => !matches!(
                        (destination, constants.get(source)),
                        (Place::Local(dest), Some(Operand::Constant(constant)))
                            if constant_type(constant).as_ref() == Some(&body.locals[dest.0].ty)
                    ),
                    _ => false,
                };
                if !refused && !constants.is_empty() {
                    changed |= super::apply_subst_to_statement(statement, &constants);
                }
                if let StatementKind::Assign { destination, value } = &mut statement.kind {
                    if fold_concat_parts(value) {
                        changed = true;
                    }
                    if let Some(constant) = fold(value) {
                        *value = Rvalue::Use(Operand::Constant(constant));
                        changed = true;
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
            if let Some(term) = &mut block.terminator
                && !constants.is_empty()
            {
                changed |= super::apply_subst_to_terminator(term, &constants);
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
            changed = true;
        }
    }
    changed |= simplify_boolean_diamonds(body);
    changed
}

/// Longest string constant folding builds.
const MAX_FOLDED_STRING: usize = 4096;

/// Join the adjacent constant parts of a [`Rvalue::ConcatStrings`], as
/// [`fold`] joins a `+` of two constants. Two parts left are a plain `+`, so
/// [`fold`] can finish the job; one is the value itself.
fn fold_concat_parts(value: &mut Rvalue) -> bool {
    let Rvalue::ConcatStrings(parts) = value else {
        return false;
    };
    let orig_len = parts.len();
    let mut folded: Vec<Operand> = Vec::with_capacity(orig_len);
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
    let changed = folded.len() != orig_len || matches!(folded.len(), 1 | 2);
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
    changed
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
        } =>
        {
            #[allow(clippy::cast_precision_loss)]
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

fn simplify_boolean_diamonds(body: &mut MirFunctionBody) -> bool {
    let mut changed = false;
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
        changed = true;
    }
    changed
}

/// Backwards liveness removes individual overwritten definitions, rather than
/// requiring the entire local to be unused. Potentially failing RHSs stay put.
///
/// Uses a flat 64-bit packed bitset (`blocks × ceil(locals / 64)`) and two
/// reusable scratch buffers so the fixpoint loop performs zero per-block heap
/// allocations and unions 64 locals per bitwise OR.
pub(super) fn eliminate_dead_stores(body: &mut MirFunctionBody, arity: usize, opt: OptLevel) {
    let words = body.locals.len().div_ceil(64);
    if words == 0 {
        return;
    }
    let live_in = live_in(body, words);
    let mut live = vec![0u64; words];
    let mut exceptional = vec![0u64; words];
    // Compute `effects::Analysis` lazily only when a dead store has an RHS that
    // is not unconditionally discardable; keep `body` unmodified until after
    // the sweep so a lazy `Analysis::new(body)` sees the exact original IR.
    let mut effects: Option<super::effects::Analysis> = None;
    let mut pending_nops: Vec<(usize, usize)> = Vec::new();
    for index in 0..body.blocks.len() {
        live_out(
            &body.blocks[index],
            &live_in,
            words,
            &mut live,
            &mut exceptional,
        );
        let statements = &body.blocks[index].statements;
        for (statement_index, statement) in statements.iter().enumerate().rev() {
            let kill = if let StatementKind::Assign {
                destination: Place::Local(local),
                value,
            } = &statement.kind
                && local.0 > arity
                && (opt != OptLevel::Zero || body.locals[local.0].name.is_none())
                && !bitset_get(&live, local.0)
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

/// Which locals may still be read, per block and local.
pub(crate) struct Liveness {
    words: usize,
    on_entry: Vec<u64>,
    before_terminator: Vec<u64>,
}

impl Liveness {
    pub(crate) fn of(body: &MirFunctionBody) -> Self {
        let words = body.locals.len().div_ceil(64);
        let on_entry = live_in(body, words);
        let mut before_terminator = Vec::with_capacity(on_entry.len());
        let mut live = vec![0u64; words];
        let mut exceptional = vec![0u64; words];
        for block in &body.blocks {
            live_out(block, &on_entry, words, &mut live, &mut exceptional);
            before_terminator.extend_from_slice(&live);
        }
        Self {
            words,
            on_entry,
            before_terminator,
        }
    }

    pub(crate) fn on_entry(&self, block: usize, local: usize) -> bool {
        bitset_get(&self.on_entry[block * self.words..], local)
    }

    /// Just before the block's terminator, whose own reads count.
    pub(crate) fn before_terminator(&self, block: usize, local: usize) -> bool {
        bitset_get(&self.before_terminator[block * self.words..], local)
    }
}

/// The locals live on entry to each block, `words` words per block.
fn live_in(body: &MirFunctionBody, words: usize) -> Vec<u64> {
    let mut live_in = vec![0u64; body.blocks.len() * words];
    let mut live = vec![0u64; words];
    let mut exceptional = vec![0u64; words];
    let order = backward_order(body);
    loop {
        let mut changed = false;
        for &index in &order {
            let block = &body.blocks[index];
            live_out(block, &live_in, words, &mut live, &mut exceptional);
            for statement in block.statements.iter().rev() {
                transfer(statement, &mut live, &exceptional);
            }
            let start = block.id.0 * words;
            let slot = &mut live_in[start..start + words];
            if live.as_slice() != slot {
                slot.copy_from_slice(&live);
                changed = true;
            }
        }
        if !changed {
            return live_in;
        }
    }
}

fn live_out(
    block: &BasicBlock,
    live_in: &[u64],
    words: usize,
    live: &mut [u64],
    exceptional: &mut [u64],
) {
    live.fill(0);
    exceptional.fill(0);
    if let Some(handler) = block.unwind {
        let start = handler.0 * words;
        bitset_union(exceptional, &live_in[start..start + words]);
    }
    if let Some(term) = &block.terminator {
        for successor in term.successors() {
            let start = successor.0 * words;
            bitset_union(live, &live_in[start..start + words]);
        }
        super::for_each_read_local_in_terminator(term, &mut |local| {
            bitset_set(live, local.0);
        });
        if matches!(term, Terminator::Return) {
            bitset_set(live, 0);
        }
    }
    bitset_union(live, exceptional);
}

fn transfer(statement: &Statement, live: &mut [u64], exceptional: &[u64]) {
    if let StatementKind::Assign {
        destination: Place::Local(local),
        ..
    } = &statement.kind
    {
        if bitset_get(exceptional, local.0) {
            bitset_set(live, local.0);
        } else {
            bitset_clear(live, local.0);
        }
    }
    super::for_each_read_local_in_statement(statement, &mut |local| {
        bitset_set(live, local.0);
    });
}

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

#[inline]
fn bitset_get(bits: &[u64], idx: usize) -> bool {
    (bits[idx >> 6] & (1u64 << (idx & 63))) != 0
}

#[inline]
fn bitset_set(bits: &mut [u64], idx: usize) {
    bits[idx >> 6] |= 1u64 << (idx & 63);
}

#[inline]
fn bitset_clear(bits: &mut [u64], idx: usize) {
    bits[idx >> 6] &= !(1u64 << (idx & 63));
}

#[inline]
fn bitset_union(into: &mut [u64], from: &[u64]) {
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
    let mut calls = FxHashMap::default();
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
    if calls.is_empty() {
        return;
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
                let temporary = Local(body.locals.len());
                body.locals.push(LocalDecl {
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

fn prefix_operands(block: &mut BasicBlock, index: usize) -> Vec<&mut Operand> {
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

fn constant_type(constant: &Constant) -> Option<RuntimeTy> {
    Some(match constant {
        Constant::Int(_) => RuntimeTy::Int,
        Constant::Float(_) => RuntimeTy::Float,
        Constant::Bool(_) => RuntimeTy::Bool,
        Constant::String(_) => RuntimeTy::String,
        Constant::Null => RuntimeTy::Null,
        _ => return None,
    })
}

/// A jump into a block that only tests a type and branches on the answer
/// goes straight to the branch's target when the jumping block just stored
/// the tested local from a value whose declared type decides the test.
///
/// An iterator's `next` inlined into a `for` loop ends each arm with
/// `item = widen value` and a jump to the loop's `Done` test of `item`;
/// the element arm, whose `value` is not a `Done`, now jumps into the loop
/// body and the `Done` arm out of the loop.
pub(super) fn thread_decided_type_tests(body: &mut MirFunctionBody) -> bool {
    let uses = super::count_local_uses(body);
    let defs = super::count_local_defs(body);
    let mut changed = false;
    for index in 0..body.blocks.len() {
        let Some(Terminator::Goto { target }) = body.blocks[index].terminator else {
            continue;
        };
        let test_block = &body.blocks[target.0];
        let Some(Terminator::Branch {
            condition:
                Operand::Copy(Place::Local(condition)) | Operand::Move(Place::Local(condition)),
            then_block,
            else_block,
        }) = &test_block.terminator
        else {
            continue;
        };
        // The test, alone or followed by its negation, which the branch reads.
        let (statement, negated) = match test_block.statements.as_slice() {
            [statement] => (statement, None),
            [
                statement,
                Statement {
                    kind:
                        StatementKind::Assign {
                            destination: Place::Local(negation),
                            value:
                                Rvalue::UnaryOp {
                                    op: UnaryOp::Not,
                                    operand:
                                        Operand::Copy(Place::Local(negated))
                                        | Operand::Move(Place::Local(negated)),
                                },
                        },
                    ..
                },
            ] if negation == condition => (statement, Some(*negated)),
            _ => continue,
        };
        let StatementKind::Assign {
            destination: Place::Local(flag),
            value:
                Rvalue::IsType {
                    operand:
                        Operand::Copy(Place::Local(tested)) | Operand::Move(Place::Local(tested)),
                    test,
                },
        } = &statement.kind
        else {
            continue;
        };
        let read = negated.unwrap_or(*condition);
        // `Return` reads the return slot `_0` without counting as a use, so a
        // flag in `_0` may be read again after the branch: a jump past the
        // test would leave that read with no write.
        let written_once = |local: Local| local.0 != 0 && uses[local.0] == 1 && defs[local.0] == 1;
        if *flag != read
            || !written_once(*flag)
            || !written_once(*condition)
            || test_block.landing.is_some()
        {
            continue;
        }
        let statements = &body.blocks[index].statements;
        let Some(stored) = statements
            .iter()
            .rposition(|s| super::defines(&s.kind, *tested))
        else {
            continue;
        };
        // `defines` also counts writes through a projection (`tested.f = x`),
        // which say nothing about the type of `tested` itself.
        let StatementKind::Assign {
            destination: Place::Local(stored_to),
            value:
                Rvalue::Use(Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)))
                | Rvalue::Widen(Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source))),
        } = &statements[stored].kind
        else {
            continue;
        };
        if stored_to != tested {
            continue;
        }
        let Some(answer) = decided_type_test(&body.locals[source.0], test) else {
            continue;
        };
        let answer = answer != negated.is_some();
        let target = if answer { *then_block } else { *else_block };
        body.blocks[index].terminator = Some(Terminator::Goto { target });
        changed = true;
    }
    changed
}

/// The answer of `test` on every value of `local`, when its declared type
/// decides it: a value tagged `null`, `int`, `bool` or `float` is exactly a
/// value of that type, and a heap object is none of them.
///
/// MIR can widen a `null` into a place declared `int`, `bool` or `float`
/// (`retyping-copy` in the MIR contract is counted, not asserted). A test on
/// such a place is decided only when `null` gets the same answer as the
/// declared type: `false` for a class, an enum, or another primitive.
fn decided_type_test(local: &LocalDecl, test: &TypeTest) -> Option<bool> {
    if local.maybe_omitted {
        return None;
    }
    let tag = |ty: &RuntimeTy| match ty {
        RuntimeTy::Null => Some(TyTemplate::Null),
        RuntimeTy::Int => Some(TyTemplate::Int),
        RuntimeTy::Bool => Some(TyTemplate::Bool),
        RuntimeTy::Float => Some(TyTemplate::Float),
        _ => None,
    };
    let ty = &local.ty;
    let object = matches!(
        ty,
        RuntimeTy::Class(..)
            | RuntimeTy::Enum(_)
            | RuntimeTy::String
            | RuntimeTy::List(_)
            | RuntimeTy::Map { .. }
    );
    match test {
        TypeTest::Template(
            template @ (TyTemplate::Null | TyTemplate::Int | TyTemplate::Bool | TyTemplate::Float),
        ) => match tag(ty) {
            Some(TyTemplate::Null) => Some(*template == TyTemplate::Null),
            Some(tagged) => (tagged != *template && *template != TyTemplate::Null).then_some(false),
            None => object.then_some(false),
        },
        TypeTest::Class { class, args } => match ty {
            RuntimeTy::Class(declared, _) if declared == class => args.is_empty().then_some(true),
            _ => (tag(ty).is_some() || object).then_some(false),
        },
        TypeTest::Enum(id) => match ty {
            RuntimeTy::Enum(declared) => Some(declared == id),
            _ => (tag(ty).is_some() || object).then_some(false),
        },
        TypeTest::Template(_) => None,
    }
}
