//! Redundancy elimination: evaluations and jumps whose outcome the body
//! already has, followed by loop invariant hoisting and loop rotation.
//!
//! Pure, Salsa-free port of `baml_compiler2_mir::optimize::redundancy`.

use baml_bcu::mir::{
    BasicBlock, BinOp, BlockId, Constant, Local, MirFunctionBody, Operand, OperandKind, Place,
    RuntimeTy, Rvalue, StatementKind, Terminator, UnaryOp,
};
use indexmap::IndexMap;
use rustc_hash::FxHashMap;

use super::escape_local::{self, EscapeLocalEnv, LocalEscapeFacts};
use crate::{
    memory::{self, Resources},
    reducible,
};

/// The redundancy passes, then the loop passes over what they left.
pub(super) fn optimize(body: &mut MirFunctionBody, arity: usize, escape_env: &EscapeLocalEnv<'_>) {
    reuse_available_values(body);
    fold_negated_branches(body, arity);
    thread_returns(body);
    // Sweep the temporaries reuse orphaned and the return blocks nothing
    // jumps to any more, so a loop test is copied clean.
    super::cleanup::eliminate_dead_blocks(body);
    super::cleanup::eliminate_dead_locals(body, arity);

    let mut facts: Option<LocalEscapeFacts> = None;
    super::loops::hoist_invariants(body, arity, &mut |body, place| {
        facts
            .get_or_insert_with(|| escape_local::analyze_local(escape_env, body, arity))
            .object_is_thread_local(place)
    });
    super::loops::rotate_loops(body, arity);
}

// ============================================================================
// Available values
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Value {
    Place(Place),
    Int(i64),
    /// By bit pattern: `0.0` and `-0.0` are different operands.
    Float(u64),
    Bool(bool),
    Null,
    String(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Expression {
    Binary(BinOp, OperandKind, Value, Value),
    Unary(UnaryOp, Value),
    Convert(OperandKind, OperandKind, Value),
    /// `is_type(_, null)`.
    IsNull(Value),
    /// A read through a field or index projection.
    Read(Place),
    Len(Place),
}

fn place_cost(place: &Place) -> usize {
    match place {
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => 1,
        Place::Field { base, .. } => place_cost(base) + 1,
        Place::Index { base, .. } => place_cost(base) + 2,
    }
}

impl Value {
    fn cost(&self) -> usize {
        match self {
            Self::Place(place) => place_cost(place),
            _ => 1,
        }
    }

    fn reads(&self, out: &mut Resources) {
        if let Self::Place(place) = self {
            memory::place_reads(place, out);
        }
    }
}

impl Expression {
    fn cost(&self) -> usize {
        match self {
            Self::Binary(_, _, left, right) => left.cost() + right.cost() + 1,
            Self::Unary(_, operand) | Self::Convert(_, _, operand) | Self::IsNull(operand) => {
                operand.cost() + 1
            }
            Self::Read(place) => place_cost(place),
            Self::Len(place) => place_cost(place) + 1,
        }
    }

    fn reads(&self) -> Resources {
        let mut out = Resources::default();
        match self {
            Self::Binary(_, _, left, right) => {
                left.reads(&mut out);
                right.reads(&mut out);
            }
            Self::Unary(_, operand) | Self::Convert(_, _, operand) | Self::IsNull(operand) => {
                operand.reads(&mut out);
            }
            Self::Read(place) => memory::place_reads(place, &mut out),
            Self::Len(place) => {
                memory::place_reads(place, &mut out);
                out.elements = true;
            }
        }
        out
    }
}

#[derive(Default)]
struct Expressions {
    ids: FxHashMap<Expression, usize>,
    reads: Vec<Resources>,
    costs: Vec<usize>,
}

impl Expressions {
    fn intern(&mut self, expression: Expression) -> usize {
        if let Some(&id) = self.ids.get(&expression) {
            return id;
        }
        let id = self.reads.len();
        self.reads.push(expression.reads());
        self.costs.push(expression.cost());
        self.ids.insert(expression, id);
        id
    }
}

#[derive(Clone, Default, PartialEq)]
struct Available {
    values: FxHashMap<usize, Local>,
    same_as: FxHashMap<Local, Local>,
}

impl Available {
    fn root(&self, local: Local) -> Local {
        self.same_as.get(&local).copied().unwrap_or(local)
    }

    fn place(&self, place: &Place) -> Option<Place> {
        Some(match place {
            Place::Local(local) => Place::Local(self.root(*local)),
            Place::Field { base, field } => Place::Field {
                base: Box::new(self.place(base)?),
                field: *field,
            },
            Place::Index { base, index, kind } => Place::Index {
                base: Box::new(self.place(base)?),
                index: self.root(*index),
                kind: *kind,
            },
            Place::Capture(_) | Place::Deref(_) => return None,
        })
    }

    fn value(&self, operand: &Operand) -> Option<Value> {
        Some(match operand {
            Operand::Copy(place) => Value::Place(self.place(place)?),
            Operand::Constant(Constant::Int(n)) => Value::Int(*n),
            Operand::Constant(Constant::Float(n)) => Value::Float(n.to_bits()),
            Operand::Constant(Constant::Bool(b)) => Value::Bool(*b),
            Operand::Constant(Constant::Null) => Value::Null,
            Operand::Constant(Constant::String(s)) => Value::String(s.clone()),
            Operand::Move(_) | Operand::Constant(_) => return None,
        })
    }

    fn expression(&self, rvalue: &Rvalue) -> Option<Expression> {
        match rvalue {
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => Some(Expression::Binary(
                *op,
                *kind,
                self.value(left)?,
                self.value(right)?,
            )),
            Rvalue::UnaryOp { op, operand } => Some(Expression::Unary(*op, self.value(operand)?)),
            Rvalue::Convert { from, to, operand } => {
                Some(Expression::Convert(*from, *to, self.value(operand)?))
            }
            Rvalue::IsType { .. } => Some(Expression::IsNull(self.value(rvalue.null_test()?)?)),
            Rvalue::Use(Operand::Copy(place @ (Place::Field { .. } | Place::Index { .. }))) => {
                Some(Expression::Read(self.place(place)?))
            }
            Rvalue::Len(place) => Some(Expression::Len(self.place(place)?)),
            _ => None,
        }
    }

    fn kill(&mut self, expressions: &Expressions, mut written: Resources) {
        written.order = false;
        if written.is_empty() {
            return;
        }
        self.values.retain(|&id, holder| {
            !written.locals.contains(holder) && !expressions.reads[id].intersects(&written)
        });
        self.same_as.retain(|local, source| {
            !written.locals.contains(local) && !written.locals.contains(source)
        });
    }

    fn meet(&mut self, other: &Self) -> bool {
        let before = (self.values.len(), self.same_as.len());
        self.values
            .retain(|id, holder| other.values.get(id) == Some(holder));
        self.same_as
            .retain(|local, source| other.same_as.get(local) == Some(source));
        before != (self.values.len(), self.same_as.len())
    }
}

enum Event {
    Reuse {
        statement: usize,
        expression: usize,
        holder: Local,
        same_block: bool,
    },
    Hold {
        statement: usize,
        expression: usize,
        holder: Local,
    },
}

fn walk_block(
    body: &MirFunctionBody,
    model: memory::ClobberModel,
    expressions: &mut Expressions,
    block: BlockId,
    mut available: Available,
    mut report: impl FnMut(Event),
) -> Available {
    let block = &body.blocks[block.0];
    let mut held_here: Vec<usize> = Vec::new();
    for (statement, assignment) in block.statements.iter().enumerate() {
        let (expression, copied) = match &assignment.kind {
            StatementKind::Assign { value, .. } => (
                available
                    .expression(value)
                    .map(|expression| expressions.intern(expression)),
                match value {
                    Rvalue::Use(Operand::Copy(Place::Local(source))) => {
                        Some(available.root(*source))
                    }
                    _ => None,
                },
            ),
            _ => (None, None),
        };
        let held = expression.and_then(|id| Some((id, *available.values.get(&id)?)));
        available.kill(
            expressions,
            memory::statement_clobbers(model, &assignment.kind),
        );
        let StatementKind::Assign { destination, .. } = &assignment.kind else {
            continue;
        };
        if let Some((expression, holder)) = held
            && *destination != Place::Local(holder)
        {
            report(Event::Reuse {
                statement,
                expression,
                holder,
                same_block: held_here.contains(&expression),
            });
        }
        let Place::Local(local) = destination else {
            continue;
        };
        debug_assert!(
            !body.locals[local.0].is_captured,
            "bare store to captured {local}"
        );
        let same = held.map(|(_, holder)| holder).or(copied);
        if let Some(source) = same
            && source != *local
        {
            available.same_as.insert(*local, source);
        } else if let Some(expression) = expression
            && !expressions.reads[expression].locals.contains(local)
        {
            available.values.insert(expression, *local);
            held_here.push(expression);
            report(Event::Hold {
                statement,
                expression,
                holder: *local,
            });
        }
    }
    if let Some(terminator) = &block.terminator {
        available.kill(expressions, memory::terminator_clobbers(model, terminator));
    }
    available
}

const MAX_PASSES: usize = 16;

fn available_on_entry(
    body: &MirFunctionBody,
    model: memory::ClobberModel,
    expressions: &mut Expressions,
) -> Option<Vec<Option<Available>>> {
    let blocks = body.blocks.len();
    let is_root = |block: usize| block == body.entry.0 || body.blocks[block].landing.is_some();
    let mut predecessors = vec![Vec::new(); blocks];
    for block in &body.blocks {
        for successor in block.terminator.iter().flat_map(Terminator::successors) {
            predecessors[successor.0].push(block.id.0);
        }
    }

    let loop_headers = loop_headers(body);

    let mut entries: Vec<Option<Available>> = vec![None; blocks];
    let mut exits: Vec<Option<Available>> = vec![None; blocks];
    for _ in 0..MAX_PASSES {
        let mut changed = false;
        for block in 0..blocks {
            let entry = if is_root(block) {
                Some(Available::default())
            } else {
                let mut reached = predecessors[block]
                    .iter()
                    .filter_map(|&pred| exits[pred].as_ref());
                reached.next().cloned().map(|mut entry| {
                    for exit in reached {
                        entry.meet(exit);
                    }
                    if loop_headers[block] {
                        entry.values.retain(|&id, _| {
                            let reads = &expressions.reads[id];
                            !reads.heap
                                && !reads.elements
                                && reads.fields.is_empty()
                                && reads.cells.is_empty()
                        });
                    }
                    entry
                })
            };
            if entry.is_some() && entry != entries[block] {
                let exit = walk_block(
                    body,
                    model,
                    expressions,
                    BlockId(block),
                    entry.clone().expect("checked above"),
                    |_| {},
                );
                entries[block] = entry;
                exits[block] = Some(exit);
                changed = true;
            }
        }
        if !changed {
            return Some(entries);
        }
    }
    None
}

fn loop_headers(body: &MirFunctionBody) -> Vec<bool> {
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
    let mut headers = vec![false; body.blocks.len()];
    if !reducible::has_cycle(&succs, &rpo) {
        return headers;
    }
    let idom = reducible::immediate_dominators(entry, &succs, &rpo);
    for &block in &rpo {
        for &successor in &succs[block] {
            let mut dominator = block;
            loop {
                if dominator == successor {
                    headers[successor] = true;
                    break;
                }
                if dominator == entry {
                    break;
                }
                dominator = idom[dominator];
            }
        }
    }
    headers
}

fn feeds_next_evaluation(block: &BasicBlock, statement: usize, holder: Local) -> bool {
    let reads_holder = |operand: &Operand| {
        matches!(
            operand,
            Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))
                if *local == holder
        )
    };
    for next in &block.statements[statement + 1..] {
        return match &next.kind {
            StatementKind::Assign {
                destination: Place::Local(_),
                value: Rvalue::Use(Operand::Copy(Place::Local(source))),
            } if *source != holder => continue,
            StatementKind::Assign {
                value:
                    Rvalue::Use(operand)
                    | Rvalue::UnaryOp { operand, .. }
                    | Rvalue::Convert { operand, .. }
                    | Rvalue::BinaryOp { left: operand, .. },
                ..
            } => reads_holder(operand),
            StatementKind::Assign {
                value: value @ Rvalue::IsType { operand, .. },
                ..
            } if value.null_test().is_some() => reads_holder(operand),
            _ => false,
        };
    }
    match &block.terminator {
        Some(
            Terminator::Branch {
                condition: operand, ..
            }
            | Terminator::Switch {
                discriminant: operand,
                ..
            },
        ) => reads_holder(operand),
        _ => false,
    }
}

const SAME_BLOCK_WEIGHT: usize = 2;
const OTHER_BLOCK_WEIGHT: usize = 1;
const HOLDER_ON_STACK_COST: usize = 2;
const HOLDER_IN_SLOT_COST: usize = 6;

/// Replace a computation with a copy of the local that already holds its
/// value, where that saves instructions.
fn reuse_available_values(body: &mut MirFunctionBody) {
    struct Group {
        sites: Vec<(usize, usize, usize)>,
        holder_on_stack: bool,
    }

    let model = memory::ClobberModel::for_body(body);
    let mut expressions = Expressions::default();
    let Some(entries) = available_on_entry(body, model, &mut expressions) else {
        return;
    };

    // IndexMap preserves deterministic insertion order across blocks/statements.
    let mut groups: IndexMap<(usize, Local), Group> = IndexMap::new();
    let mut holds: Vec<(usize, usize, usize, Local)> = Vec::new();
    for (block, entry) in entries.into_iter().enumerate() {
        let Some(entry) = entry else {
            continue;
        };
        walk_block(
            body,
            model,
            &mut expressions,
            BlockId(block),
            entry,
            |event| match event {
                Event::Reuse {
                    statement,
                    expression,
                    holder,
                    same_block,
                } => {
                    let weight = if same_block {
                        SAME_BLOCK_WEIGHT
                    } else {
                        OTHER_BLOCK_WEIGHT
                    };
                    groups
                        .entry((expression, holder))
                        .or_insert_with(|| Group {
                            sites: Vec::new(),
                            holder_on_stack: true,
                        })
                        .sites
                        .push((block, statement, weight));
                }
                Event::Hold {
                    statement,
                    expression,
                    holder,
                } => holds.push((block, statement, expression, holder)),
            },
        );
    }
    for (block, statement, expression, holder) in holds {
        if let Some(group) = groups.get_mut(&(expression, holder)) {
            group.holder_on_stack &= feeds_next_evaluation(&body.blocks[block], statement, holder);
        }
    }

    let reuse = |body: &mut MirFunctionBody, block: usize, statement: usize, holder: Local| {
        let holder_ty = body.locals[holder.0].ty.clone();
        if let StatementKind::Assign {
            destination: Place::Local(destination),
            value,
        } = &mut body.blocks[block].statements[statement].kind
            && body.locals[destination.0].ty == holder_ty
        {
            *value = Rvalue::Use(Operand::Copy(Place::Local(holder)));
        }
    };
    let mut declined = Vec::new();
    for ((expression, holder), group) in groups {
        let saved: usize = group
            .sites
            .iter()
            .map(|(_, _, weight)| weight * (expressions.costs[expression] - 1))
            .sum();
        let cost = if group.holder_on_stack {
            HOLDER_ON_STACK_COST
        } else {
            HOLDER_IN_SLOT_COST
        };
        for (block, statement, _) in group.sites {
            if saved > cost {
                reuse(body, block, statement, holder);
            } else {
                declined.push((block, statement, holder));
            }
        }
    }

    loop {
        let uses = super::count_local_uses(body);
        let before = declined.len();
        declined.retain(|&(block, statement, holder)| {
            let orphaned = matches!(
                &body.blocks[block].statements[statement].kind,
                StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                } if uses[local.0] == 0
            );
            if orphaned {
                reuse(body, block, statement, holder);
            }
            !orphaned
        });
        if declined.len() == before {
            break;
        }
    }
}

// ============================================================================
// Branches
// ============================================================================

/// `_t = !c; branch _t -> [a, b]` becomes `branch c -> [b, a]` when the
/// negation is the block's last statement and feeds nothing else.
fn fold_negated_branches(body: &mut MirFunctionBody, arity: usize) {
    let defs = super::count_local_defs(body);
    let uses = super::count_local_uses(body);
    for block in &mut body.blocks {
        let Some(Terminator::Branch {
            condition: Operand::Copy(Place::Local(negated)) | Operand::Move(Place::Local(negated)),
            then_block,
            else_block,
        }) = &block.terminator
        else {
            continue;
        };
        let Some(StatementKind::Assign {
            destination: Place::Local(destination),
            value:
                Rvalue::UnaryOp {
                    op: UnaryOp::Not,
                    operand: operand @ Operand::Copy(Place::Local(source)),
                },
        }) = block.statements.last().map(|statement| &statement.kind)
        else {
            continue;
        };
        if negated.0 <= arity
            || destination != negated
            || defs[negated.0] != 1
            || uses[negated.0] != 1
            || body.locals[negated.0].name.is_some()
            || !matches!(body.locals[source.0].ty, RuntimeTy::Bool)
        {
            continue;
        }
        let folded = Terminator::Branch {
            condition: operand.clone(),
            then_block: *else_block,
            else_block: *then_block,
        };
        block.terminator = Some(folded);
        block.statements.pop();
    }
}

// ============================================================================
// Returns
// ============================================================================

/// A `goto` to a block that only returns becomes the `return` itself, saving
/// the jump. The return block stays for the predecessors that fall into it.
fn thread_returns(body: &mut MirFunctionBody) {
    for index in 0..body.blocks.len() {
        let Some(Terminator::Goto { target }) = body.blocks[index].terminator else {
            continue;
        };
        let block = &body.blocks[index];
        let returning = &body.blocks[target.0];
        if !returning.statements.is_empty()
            || !matches!(returning.terminator, Some(Terminator::Return))
            || returning.landing.is_some()
            || returning.unwind != block.unwind
            || returning.handling != block.handling
            || returning.shielded != block.shielded
        {
            continue;
        }
        let span = returning.terminator_span;
        let block = &mut body.blocks[index];
        block.terminator = Some(Terminator::Return);
        block.terminator_span = span.or(block.terminator_span);
    }
}
