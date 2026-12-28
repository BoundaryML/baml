//! What a MIR instruction reads and writes, as sets of *resources*.
//!
//! A resource is a storage location a body can observe: a frame slot holding
//! a value, the cell a captured binding lives in, a frame type-argument slot,
//! a heap field or element, or the order of observable effects. Every pass that
//! moves, duplicates, or discards an evaluation asks the same two questions:
//! what does this rvalue read, and what does this instruction write.
//! This module is the one place that answers them, so the answers cannot drift
//! between the MIR optimizer and the emitter.
//!
//! The heap model is field-sensitive and alias-insensitive: a store to field
//! `n` of any object clobbers a read of field `n` of any object, and a call
//! clobbers every heap location at once. Field sensitivity applies only
//! between concrete accesses, whose index is a slot in a statically known
//! class layout, so two of them alias exactly when they name the same slot of
//! the same object. An interface field access resolves its slot at run time
//! — the class backing it may keep it under any name and index — so it is
//! every heap location at once, on both the read and the write side. Cells
//! are heap locations: a closure sharing one, or another task, may write it at
//! any call, await, or spawn, so nothing this frame does or does not do to a
//! cell says anything about its stability across one of those.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    ops::ControlFlow,
};

use super::{
    BinOp, CellId, IntrinsicOp, Local, MirFunctionBody, MirVisitor, MirVisitorMut, Operand,
    OperandKind, Place, PlaceUse, Rvalue, StatementKind, Terminator, TyTemplate,
};

/// A set of resources, read by an evaluation or written by an instruction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    /// Frame slots holding values (registers).
    pub locals: HashSet<Local>,
    /// Cells, through a captured local or a capture slot.
    pub cells: HashSet<CellId>,
    /// Frame type-argument slots: the `TypeArgRef` leaves of a template, which
    /// a `BindType` rebinds.
    pub type_slots: HashSet<u32>,
    /// Heap fields by index, on any object.
    pub fields: HashSet<usize>,
    /// Container elements and lengths, of any container.
    pub elements: bool,
    /// Every heap location at once: every field, element, and cell. Read by
    /// an access this module cannot name (an interface field resolved at run
    /// time); written by anything that may run arbitrary code.
    pub heap: bool,
    /// The order of observable effects. Read by an evaluation that can trap,
    /// because the trap is itself an event; written by every observable
    /// instruction.
    pub order: bool,
}

impl Resources {
    /// Whether the set names nothing.
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty()
            && self.cells.is_empty()
            && self.type_slots.is_empty()
            && self.fields.is_empty()
            && !self.elements
            && !self.heap
            && !self.order
    }

    pub fn extend(&mut self, other: &Resources) {
        self.locals.extend(other.locals.iter().copied());
        self.cells.extend(other.cells.iter().copied());
        self.type_slots.extend(other.type_slots.iter().copied());
        self.fields.extend(other.fields.iter().copied());
        self.elements |= other.elements;
        self.heap |= other.heap;
        self.order |= other.order;
    }

    /// Whether the set names any heap location.
    fn touches_heap(&self) -> bool {
        self.heap || self.elements || !self.fields.is_empty() || !self.cells.is_empty()
    }

    /// Whether some resource is in both sets. Symmetric: `heap` on either side
    /// meets any heap location on the other.
    pub fn intersects(&self, other: &Resources) -> bool {
        (self.heap && other.touches_heap())
            || (other.heap && self.touches_heap())
            || (self.elements && other.elements)
            || (self.order && other.order)
            || self.fields.iter().any(|field| other.fields.contains(field))
            || self.cells.iter().any(|cell| other.cells.contains(cell))
            || self.locals.iter().any(|local| other.locals.contains(local))
            || self
                .type_slots
                .iter()
                .any(|slot| other.type_slots.contains(slot))
    }
}

/// How writes to frame slots are judged.
#[derive(Clone, Copy, Debug)]
pub struct ClobberModel {
    /// Whether a register write is an observable event. A slot is invisible
    /// outside its frame, so only a catch handler in the same frame can see
    /// one slot's value after a trap elsewhere in the frame; a body with no
    /// handler has no observer of them.
    pub registers_observed: bool,
    /// Which reads through an index projection an assignment's evaluation
    /// can trap on.
    pub index_traps: IndexTraps,
}

/// Which reads through a [`Place::Index`] projection count as able to raise
/// `IndexOutOfBounds`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexTraps {
    /// Only the place a `Use`, `Narrow` or `Widen` reads ([`rvalue_can_trap`]).
    ValueOperand,
    /// Every place any operand of the rvalue reads.
    AnyOperand,
}

impl ClobberModel {
    /// The model of `body`, with [`IndexTraps::ValueOperand`].
    pub fn for_body(body: &MirFunctionBody) -> Self {
        Self {
            registers_observed: body.handlers().next().is_some(),
            index_traps: IndexTraps::ValueOperand,
        }
    }

    #[must_use]
    pub const fn with_index_traps(self, index_traps: IndexTraps) -> Self {
        Self {
            index_traps,
            ..self
        }
    }

    /// [`rvalue_can_trap`], counting the index reads [`Self::index_traps`]
    /// names.
    pub fn rvalue_can_trap(self, rvalue: &Rvalue) -> bool {
        match self.index_traps {
            IndexTraps::ValueOperand => rvalue_can_trap(rvalue),
            IndexTraps::AnyOperand => {
                let mut indexes = false;
                walk_rvalue_places(rvalue, &mut |place| indexes |= place_indexes(place));
                indexes || rvalue_can_trap(rvalue)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Traversal
// ---------------------------------------------------------------------------

/// Walk every place an operand names, calling `f` for each.
pub fn walk_operand_places<'a>(operand: &'a Operand, f: &mut impl FnMut(&'a Place)) {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => f(place),
        Operand::Constant(_) => {}
    }
}

/// Walk every place an rvalue reads, calling `f` for each, in [`MirVisitor`]
/// order. Places nested in a place (bases) are not reported separately. The
/// one traversal every reader of an rvalue's operands goes through, so no two
/// can disagree about which operands evaluating it touches.
pub fn walk_rvalue_places<'a>(rvalue: &'a Rvalue, f: &mut impl FnMut(&'a Place)) {
    struct Places<F>(F);

    impl<'a, F: FnMut(&'a Place)> MirVisitor<'a> for Places<F> {
        fn visit_place(&mut self, place: &'a Place, _use: PlaceUse) -> ControlFlow<Infallible> {
            (self.0)(place);
            ControlFlow::Continue(())
        }
    }

    let ControlFlow::Continue(()) = Places(f).visit_rvalue(rvalue);
}

/// Reports every outermost [`TyTemplate`] (not the templates nested in it).
struct Templates<F>(F);

impl<'m, F: FnMut(&'m TyTemplate)> MirVisitor<'m> for Templates<F> {
    fn visit_template(&mut self, template: &'m TyTemplate) -> ControlFlow<Infallible> {
        (self.0)(template);
        ControlFlow::Continue(())
    }
}

/// The mutable counterpart of [`Templates`].
struct TemplatesMut<F>(F);

impl<F: FnMut(&mut TyTemplate)> MirVisitorMut for TemplatesMut<F> {
    fn visit_template(&mut self, template: &mut TyTemplate) {
        (self.0)(template);
    }
}

/// Every template a statement carries.
pub fn for_each_statement_template(kind: &StatementKind, f: &mut impl FnMut(&TyTemplate)) {
    let ControlFlow::Continue(()) = Templates(f).visit_statement_kind(kind);
}

/// Every template a terminator carries.
pub fn for_each_terminator_template(terminator: &Terminator, f: &mut impl FnMut(&TyTemplate)) {
    let ControlFlow::Continue(()) = Templates(f).visit_terminator(terminator);
}

/// Every template a statement carries, for rewriting in place.
pub fn for_each_statement_template_mut(
    kind: &mut StatementKind,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    TemplatesMut(f).visit_statement_kind(kind);
}

/// Every template a terminator carries, for rewriting in place.
pub fn for_each_terminator_template_mut(
    terminator: &mut Terminator,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    TemplatesMut(f).visit_terminator(terminator);
}

/// Walk every frame type-arg slot an rvalue reads — the `TypeArgRef` leaves of
/// each template it carries — calling `f` for each.
fn walk_rvalue_type_slots(rvalue: &Rvalue, f: &mut impl FnMut(u32)) {
    let ControlFlow::Continue(()) =
        Templates(|template: &TyTemplate| template.for_each_type_arg_ref(f)).visit_rvalue(rvalue);
}

/// Walk every frame type-arg slot a statement reads, calling `f` for each. A
/// `BindType` operand is a type *value* in a local, not a slot read.
pub fn walk_statement_type_slots(kind: &StatementKind, f: &mut impl FnMut(u32)) {
    for_each_statement_template(kind, &mut |template| template.for_each_type_arg_ref(f));
}

/// Walk every frame type-arg slot a terminator reads, calling `f` for each.
/// Call type arguments are `LoadType` temps, read where they are defined, and
/// a spawned plan carries its future's types as values.
pub fn walk_terminator_type_slots(terminator: &Terminator, f: &mut impl FnMut(u32)) {
    for_each_terminator_template(terminator, &mut |template| {
        template.for_each_type_arg_ref(f);
    });
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

/// The cell a place reads or writes through, if it goes through one.
pub fn place_cell(place: &Place) -> Option<CellId> {
    match place {
        Place::Deref(cell) => Some(*cell),
        Place::Field { base, .. } | Place::Index { base, .. } => place_cell(base),
        Place::Local(_) | Place::Capture(_) => None,
    }
}
/// The cells a body shares with the tasks it spawns: every cell a spawned
/// closure captures, and every cell a closure stored in one of those cells
/// captures in turn (a spawned body that calls a captured closure reaches
/// that closure's cells).
///
/// Computed from MIR alone. A spawned plan is followed through the calls that
/// built it — `Plan.new(body)`, then each `with`/`wrap` — to every closure
/// handed to them: the body and the wrappers all run on the task. A local is
/// followed through its single definition, and a cell holding a closure
/// through every store into it. Emit's arithmetic specialization declines on
/// these cells: another task may write them at any point.
pub fn spawn_shared_cells(body: &MirFunctionBody) -> HashSet<CellId> {
    /// Where a value can have come from, indexed by what holds it.
    #[expect(
        clippy::struct_field_names,
        reason = "each field names the SITE it indexes, which is the distinction"
    )]
    struct Defs<'a> {
        local_defs: HashMap<Local, Vec<&'a Rvalue>>,
        cell_stores: HashMap<CellId, Vec<&'a Rvalue>>,
        /// The argument operands of every call whose result a local holds.
        call_args: HashMap<Local, Vec<&'a Operand>>,
    }
    struct Walk<'a> {
        pending: Vec<&'a Rvalue>,
        followed_locals: HashSet<Local>,
        followed_cells: HashSet<CellId>,
    }
    impl<'a> Walk<'a> {
        // Reach the closure value an operand holds: a local's single
        // definition, or the stores into the cell the operand reads through.
        fn follow_operand(&mut self, defs: &Defs<'a>, operand: &Operand) {
            let (Operand::Copy(place) | Operand::Move(place)) = operand else {
                return;
            };
            match place_cell(place) {
                Some(cell) => self.follow_cell(defs, cell),
                None => {
                    if let Place::Local(local) = place
                        && self.followed_locals.insert(*local)
                    {
                        if let Some([def]) = defs.local_defs.get(local).map(Vec::as_slice) {
                            self.pending.push(def);
                        }
                        // A call result may hold whatever the call was handed.
                        for arg in defs.call_args.get(local).into_iter().flatten() {
                            self.follow_operand(defs, arg);
                        }
                    }
                }
            }
        }

        fn follow_cell(&mut self, defs: &Defs<'a>, cell: CellId) {
            if self.followed_cells.insert(cell) {
                self.pending
                    .extend(defs.cell_stores.get(&cell).into_iter().flatten());
            }
        }
    }

    let mut local_defs: HashMap<Local, Vec<&Rvalue>> = HashMap::new();
    let mut cell_stores: HashMap<CellId, Vec<&Rvalue>> = HashMap::new();
    for block in &body.blocks {
        for stmt in &block.statements {
            let StatementKind::Assign { destination, value } = &stmt.kind else {
                continue;
            };
            match destination {
                Place::Local(local) => local_defs.entry(*local).or_default().push(value),
                Place::Deref(cell) => cell_stores.entry(*cell).or_default().push(value),
                Place::Capture(_) | Place::Field { .. } | Place::Index { .. } => {}
            }
        }
    }

    let mut call_args: HashMap<Local, Vec<&Operand>> = HashMap::new();
    for block in &body.blocks {
        if let Some(
            Terminator::Call {
                args,
                destination: Place::Local(local),
                ..
            }
            | Terminator::CallValue {
                args,
                destination: Place::Local(local),
                ..
            }
            | Terminator::VirtualCall {
                args,
                destination: Place::Local(local),
                ..
            },
        ) = &block.terminator
        {
            call_args.entry(*local).or_default().extend(args);
        }
    }

    let defs = Defs {
        local_defs,
        cell_stores,
        call_args,
    };
    let mut walk = Walk {
        pending: Vec::new(),
        followed_locals: HashSet::new(),
        followed_cells: HashSet::new(),
    };
    for block in &body.blocks {
        if let Some(Terminator::Spawn { plan, .. }) = &block.terminator {
            walk.follow_operand(&defs, plan);
        }
    }

    let mut shared = HashSet::new();
    while let Some(rvalue) = walk.pending.pop() {
        match rvalue {
            Rvalue::MakeClosure { captures, .. } => {
                for capture in captures {
                    let (Operand::Copy(place) | Operand::Move(place)) = capture else {
                        continue;
                    };
                    let cell = CellId::try_from(place.clone())
                        .unwrap_or_else(|_| unreachable!("a capture operand is a cell pointer"));
                    shared.insert(cell);
                    // The closure a shared cell holds is reachable from the task.
                    walk.follow_cell(&defs, cell);
                }
            }
            Rvalue::Use(operand) => walk.follow_operand(&defs, operand),
            _ => {}
        }
    }
    shared
}

/// Record the resources reading a place touches.
///
/// A bare local names its slot, which for a captured local holds the cell
/// pointer; the value behind it is `Deref`, which names the cell and the slot
/// the pointer was loaded from. A bare capture is the pointer in the closure's
/// capture array, which nothing writes.
pub fn place_reads(place: &Place, out: &mut Resources) {
    match place {
        Place::Local(local) => {
            out.locals.insert(*local);
        }
        Place::Capture(_) => {}
        Place::Deref(cell) => {
            out.cells.insert(*cell);
            out.locals.extend(cell.local());
        }
        Place::Field { base, field } => {
            out.fields.insert(*field);
            place_reads(base, out);
        }
        Place::Index { base, index, .. } => {
            out.elements = true;
            out.locals.insert(*index);
            place_reads(base, out);
        }
    }
}

/// The resources evaluating an rvalue reads.
///
/// `type_slots` are collected only when `track_type_slots`: walking templates
/// is the expensive part of this function and only matters in a body that
/// rebinds a slot, and every other body would pay it for an answer that
/// cannot matter.
pub fn rvalue_reads(rvalue: &Rvalue, track_type_slots: bool) -> Resources {
    let mut out = Resources::default();
    walk_rvalue_places(rvalue, &mut |place| place_reads(place, &mut out));
    // Reads beyond the operands themselves. Exhaustive so a new variant that
    // reads the heap has to say so here.
    match rvalue {
        // A length lives with the elements: a push changes it.
        Rvalue::Len(_) => out.elements = true,
        Rvalue::TraceHookSettings { .. } => {
            out.heap = true;
            out.order = true;
        }
        // Some field of the receiver, resolved at run time — any field.
        Rvalue::VirtualFieldAccess { .. } => out.heap = true,
        // The impl registry, which a runtime registration extends.
        Rvalue::SatisfiesBound { .. } => out.heap = true,
        Rvalue::Heap { op, .. } => {
            out.heap = true;
            if op.has_side_effects() {
                out.order = true;
            }
        }
        Rvalue::Use(_)
        | Rvalue::Narrow(_)
        | Rvalue::Widen(_)
        | Rvalue::BinaryOp { .. }
        | Rvalue::UnaryOp { .. }
        | Rvalue::Convert { .. }
        | Rvalue::ConcatStrings(_)
        | Rvalue::Array(..)
        | Rvalue::Uint8Array(_)
        | Rvalue::Map(..)
        | Rvalue::Aggregate { .. }
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::IsType { .. }
        | Rvalue::IsTypeTag { .. }
        | Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::MakeClosure { .. }
        | Rvalue::MakeBoundMethod { .. }
        | Rvalue::MakeVirtualBoundMethod { .. }
        | Rvalue::MakeVirtualFunction { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::Site(_)
        | Rvalue::PackageConst(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::MakeGenericFunctionFromValue { .. } => {}
    }
    if track_type_slots {
        walk_rvalue_type_slots(rvalue, &mut |slot| {
            out.type_slots.insert(slot);
        });
    }
    if rvalue_can_trap(rvalue) {
        out.order = true;
    }
    out
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

/// Record the resources a store to a place writes.
fn place_writes(place: &Place, out: &mut Resources) {
    match place {
        Place::Local(local) => {
            out.locals.insert(*local);
        }
        Place::Capture(_) => unreachable!("a bare capture is a pointer nothing stores to"),
        Place::Deref(cell) => {
            out.cells.insert(*cell);
        }
        Place::Field { field, .. } => {
            out.fields.insert(*field);
            out.order = true;
        }
        Place::Index { .. } => {
            out.elements = true;
            out.order = true;
        }
    }
}

/// The resources a statement writes.
pub fn statement_clobbers(model: ClobberModel, kind: &StatementKind) -> Resources {
    let mut out = Resources::default();
    match kind {
        StatementKind::Assign { destination, value } => {
            place_writes(destination, &mut out);
            if model.registers_observed && !out.locals.is_empty() {
                out.order = true;
            }
            // The evaluation may trap, and the trap is an event.
            if matches!(value, Rvalue::TraceHookSettings { .. })
                || matches!(value, Rvalue::Heap { op, .. } if op.has_side_effects())
            {
                out.heap = true;
                out.order = true;
            } else if model.rvalue_can_trap(value) {
                out.order = true;
            }
        }
        // A destructor runs arbitrary code.
        StatementKind::Drop(_) => {
            out.heap = true;
            out.order = true;
        }
        // The slot now points at a different cell: both change.
        StatementKind::FreshCell { local, .. } => {
            out.locals.insert(*local);
            out.cells.insert(CellId::Local(*local));
        }
        StatementKind::Intrinsic { op, .. } => match op {
            IntrinsicOp::KeepAlive => out.order = true,
            IntrinsicOp::ApplyTraceHook | IntrinsicOp::BuiltinTraceHook(_) => {
                out.order = true;
                out.heap = true;
            }
            IntrinsicOp::BindType { slot, .. } => {
                out.type_slots.insert(*slot);
            }
        },
        // Some field of the receiver, resolved at run time — any field.
        StatementKind::VirtualFieldStore { .. } => {
            out.heap = true;
            out.order = true;
        }
        // A global is state every reader shares.
        StatementKind::StoreGlobal { .. } => {
            out.heap = true;
            out.order = true;
        }
        StatementKind::Nop => {}
    }
    out
}

/// The resources a terminator writes.
///
/// A call, await, or spawn runs code this frame cannot see (a closure
/// holding one of its cells, another task, a host operation), so it writes
/// every heap location; a throw is an event.
pub fn terminator_clobbers(model: ClobberModel, terminator: &Terminator) -> Resources {
    let mut out = Resources::default();
    match terminator {
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable => {}
        Terminator::NarrowBind { destination, .. } => {
            out.locals.insert(*destination);
        }
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::Await { destination, .. }
        | Terminator::HeapCall { destination, .. } => {
            place_writes(destination, &mut out);
            out.heap = true;
            out.order = true;
        }
        Terminator::Spawn { future, .. } => {
            place_writes(future, &mut out);
            out.heap = true;
            out.order = true;
        }
        Terminator::Throw { .. } | Terminator::Rethrow { .. } => {
            out.order = true;
        }
    }
    if model.registers_observed && !out.locals.is_empty() {
        out.order = true;
    }
    out
}

/// The resources the VM writes when control enters `block`: a catch handler
/// receives its error and context bindings with no statement saying so.
pub fn block_entry_clobbers(body: &MirFunctionBody, block: super::BlockId) -> Resources {
    let mut out = Resources::default();
    if let Some(landing) = body.blocks[block.0].landing {
        out.locals.insert(landing.error_local);
        out.locals.insert(landing.context_local);
    }
    out
}

// ---------------------------------------------------------------------------
// Evaluation properties
// ---------------------------------------------------------------------------

/// Whether evaluating this rvalue allocates a fresh object whose identity is
/// observable (mutable containers, class instances, and callable objects), so
/// evaluating it more times than the program does is itself observable.
///
/// Matched exhaustively on purpose: a wrong `false` silently miscompiles.
pub fn rvalue_allocates_identity(rvalue: &Rvalue) -> bool {
    match rvalue {
        Rvalue::Map(..)
        | Rvalue::Array(..)
        | Rvalue::Uint8Array(_)
        | Rvalue::Aggregate { .. }
        | Rvalue::MakeClosure { .. }
        | Rvalue::MakeBoundMethod { .. }
        | Rvalue::MakeVirtualBoundMethod { .. }
        | Rvalue::MakeVirtualFunction { .. }
        | Rvalue::TraceHookSettings { .. } => true,
        // A string has no identity: two joins of the same parts are equal.
        Rvalue::Use(_)
        | Rvalue::Narrow(_)
        | Rvalue::Widen(_)
        | Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::BinaryOp { .. }
        | Rvalue::UnaryOp { .. }
        | Rvalue::Convert { .. }
        | Rvalue::ConcatStrings(_)
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::Len(_)
        | Rvalue::IsType { .. }
        | Rvalue::IsTypeTag { .. }
        | Rvalue::SatisfiesBound { .. }
        | Rvalue::VirtualFieldAccess { .. }
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::MakeGenericFunctionFromValue { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::Site(_)
        | Rvalue::PackageConst(_) => false,
        Rvalue::Heap { op, .. } => op.has_side_effects() || op.may_gc(),
    }
}

/// Can evaluating this rvalue raise a catchable panic (`baml.panics.*`)?
///
/// A trap is an observable event: moving an evaluation that can trap past a
/// store, a call, or a handler boundary changes which effects run before the
/// trap and which handler receives it. On `int` and `bigint`, `/` and `%`
/// trap on a zero divisor (`DivisionByZero`) and `<<` and `>>` on a
/// negative count (`NegativeBitShift`). A `bigint` `+`, `-`, `*` or `<<`
/// whose result is past `MAX_BIGINT_BITS` raises `AllocFailure`; the
/// operands decide that, so it is a trap like the others. `bigint` `-x`,
/// `/`, `%`, `>>` and bitwise and/or/xor never give a result wider than
/// their widest operand. `int` arithmetic and negation wrap, `float`
/// arithmetic gives `±Infinity` or `NaN`, `string + string` concatenates,
/// and the comparisons, `!`, `truthy` and the conversions stay in range
/// whatever the operands are.
///
/// Matched exhaustively on purpose. This is a soundness predicate, and a
/// wrong `false` miscompiles silently — so a new `Rvalue` variant must fail to
/// compile here rather than default into the infallible group.
pub fn rvalue_can_trap(rvalue: &Rvalue) -> bool {
    match rvalue {
        // Treat this state transition as an ordering event even when the
        // selected hook needs no allocating snapshot.
        Rvalue::TraceHookSettings { .. } => true,
        Rvalue::BinaryOp { op, kind, .. } => match op {
            // A zero divisor or a negative count. `float` division and
            // remainder give `±Infinity` or `NaN` instead (`DivFloat`).
            BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr => {
                matches!(kind, OperandKind::Int | OperandKind::Bigint)
            }
            // A result past the size cap.
            BinOp::Add | BinOp::Sub | BinOp::Mul => matches!(kind, OperandKind::Bigint),
            BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge
            | BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor => false,
        },
        // `-int::MIN` wraps to itself.
        Rvalue::UnaryOp { .. } => false,
        Rvalue::Convert { .. } => false,
        // Reading through an index projection can raise `IndexOutOfBounds`.
        Rvalue::Use(Operand::Copy(place) | Operand::Move(place))
        | Rvalue::Narrow(Operand::Copy(place) | Operand::Move(place))
        | Rvalue::Widen(Operand::Copy(place) | Operand::Move(place)) => place_indexes(place),
        Rvalue::Use(Operand::Constant(_))
        | Rvalue::Narrow(Operand::Constant(_))
        | Rvalue::Widen(Operand::Constant(_)) => false,
        // Allocation can report `AllocFailure`, but that is a host resource
        // condition rather than a property of the program point, and treating
        // every allocation as a barrier would disable virtualization outright.
        // Joining strings is concatenation, never arithmetic.
        Rvalue::Array(..)
        | Rvalue::ConcatStrings(_)
        | Rvalue::Uint8Array(_)
        | Rvalue::Map(..)
        | Rvalue::Aggregate { .. }
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::Len(_)
        | Rvalue::IsType { .. }
        | Rvalue::IsTypeTag { .. }
        | Rvalue::SatisfiesBound { .. }
        | Rvalue::MakeClosure { .. }
        | Rvalue::MakeBoundMethod { .. }
        | Rvalue::MakeVirtualBoundMethod { .. }
        | Rvalue::VirtualFieldAccess { .. }
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::MakeGenericFunctionFromValue { .. }
        | Rvalue::MakeVirtualFunction { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::Site(_)
        | Rvalue::PackageConst(_)
        | Rvalue::Heap { .. } => false,
    }
}

/// Whether a place goes through an index projection anywhere in its chain.
fn place_indexes(place: &Place) -> bool {
    match place {
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => false,
        Place::Index { .. } => true,
        Place::Field { base, .. } => place_indexes(base),
    }
}
