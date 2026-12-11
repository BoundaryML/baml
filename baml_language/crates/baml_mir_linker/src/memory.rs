//! What a MIR instruction reads and writes, as sets of *resources*.
//!
//! Pure, Salsa-free port of `baml_compiler2_mir::memory` operating directly on
//! [`baml_bcu::mir`] types.

use baml_bcu::mir::{
    BinOp, CellId, IntrinsicOp, Local, MirFunctionBody, Operand, OperandKind, Place, Rvalue,
    StatementKind, Terminator,
};
use rustc_hash::FxHashSet;

/// A set of resources, read by an evaluation or written by an instruction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Resources {
    /// Frame slots holding values (registers).
    pub locals: FxHashSet<Local>,
    /// Cells, through a captured local or a capture slot.
    pub cells: FxHashSet<CellId>,
    /// Frame type-argument slots: the `TypeArgRef` leaves of a template, which
    /// a `BindType` rebinds.
    pub type_slots: FxHashSet<u32>,
    /// Heap fields by index, on any object.
    pub fields: FxHashSet<usize>,
    /// Container elements and lengths, of any container.
    pub elements: bool,
    /// Every heap location at once: every field, element, and cell.
    pub heap: bool,
    /// The order of observable effects.
    pub order: bool,
}

impl Resources {
    pub(crate) fn is_empty(&self) -> bool {
        self.locals.is_empty()
            && self.cells.is_empty()
            && self.type_slots.is_empty()
            && self.fields.is_empty()
            && !self.elements
            && !self.heap
            && !self.order
    }

    pub(crate) fn extend(&mut self, other: &Resources) {
        self.locals.extend(other.locals.iter().copied());
        self.cells.extend(other.cells.iter().copied());
        self.type_slots.extend(other.type_slots.iter().copied());
        self.fields.extend(other.fields.iter().copied());
        self.elements |= other.elements;
        self.heap |= other.heap;
        self.order |= other.order;
    }

    fn touches_heap(&self) -> bool {
        self.heap || self.elements || !self.fields.is_empty() || !self.cells.is_empty()
    }

    pub(crate) fn intersects(&self, other: &Resources) -> bool {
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
pub(crate) struct ClobberModel {
    pub registers_observed: bool,
}

impl ClobberModel {
    pub(crate) fn for_body(body: &MirFunctionBody) -> Self {
        Self {
            registers_observed: body.handlers().next().is_some(),
        }
    }
}

// ---------------------------------------------------------------------------
// Traversal
// ---------------------------------------------------------------------------

/// Walk every place an operand names, calling `f` for each.
pub(crate) fn walk_operand_places<'a>(operand: &'a Operand, f: &mut impl FnMut(&'a Place)) {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => f(place),
        Operand::Constant(_) => {}
    }
}

/// Walk every place an rvalue reads, calling `f` for each.
pub(crate) fn walk_rvalue_places<'a>(rvalue: &'a Rvalue, f: &mut impl FnMut(&'a Place)) {
    match rvalue {
        Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
            walk_operand_places(operand, f);
        }
        Rvalue::BinaryOp { left, right, .. } => {
            walk_operand_places(left, f);
            walk_operand_places(right, f);
        }
        Rvalue::UnaryOp { operand, .. } | Rvalue::Convert { operand, .. } => {
            walk_operand_places(operand, f);
        }
        Rvalue::Array(_, elements) | Rvalue::ConcatStrings(elements) => {
            for elem in elements {
                walk_operand_places(elem, f);
            }
        }
        Rvalue::Uint8Array(_) => {}
        Rvalue::Map(_, _, entries) => {
            for (key, value) in entries {
                walk_operand_places(key, f);
                walk_operand_places(value, f);
            }
        }
        Rvalue::Aggregate { fields, .. } => {
            for field in fields {
                walk_operand_places(field, f);
            }
        }
        Rvalue::Discriminant(place)
        | Rvalue::TypeTag(place)
        | Rvalue::Len(place)
        | Rvalue::IsOmitted(place)
        | Rvalue::Take(place) => f(place),
        Rvalue::IsType { operand, .. }
        | Rvalue::IsTypeTag { operand, .. }
        | Rvalue::SatisfiesBound { ty: operand, .. } => {
            walk_operand_places(operand, f);
        }
        Rvalue::MakeClosure { captures, .. } => {
            for cap in captures {
                walk_operand_places(cap, f);
            }
        }
        Rvalue::MakeBoundMethod { receiver, .. }
        | Rvalue::MakeVirtualBoundMethod { receiver, .. }
        | Rvalue::VirtualFieldAccess { receiver, .. } => {
            walk_operand_places(receiver, f);
        }
        Rvalue::MakeVirtualFunction { type_args, .. } => {
            for arg in type_args {
                walk_operand_places(arg, f);
            }
        }
        Rvalue::LoadType { .. }
        | Rvalue::TraceHookSettings { .. }
        | Rvalue::CurrentPackage
        | Rvalue::MakeGenericFunction { .. } => {}
        Rvalue::MakeGenericFunctionFromValue { value, .. } => {
            walk_operand_places(value, f);
        }
        Rvalue::Heap { args, .. } => {
            for arg in args {
                walk_operand_places(arg, f);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

/// Record the resources reading a place touches.
pub(crate) fn place_reads(place: &Place, out: &mut Resources) {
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

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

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
pub(crate) fn statement_clobbers(model: ClobberModel, kind: &StatementKind) -> Resources {
    let mut out = Resources::default();
    match kind {
        StatementKind::Assign { destination, value } => {
            place_writes(destination, &mut out);
            if model.registers_observed && !out.locals.is_empty() {
                out.order = true;
            }
            if matches!(value, Rvalue::TraceHookSettings { .. })
                || matches!(value, Rvalue::Heap { op, .. } if op.has_side_effects())
            {
                out.heap = true;
                out.order = true;
            } else if rvalue_can_trap(value) {
                out.order = true;
            }
        }
        StatementKind::Drop(_) => {
            out.heap = true;
            out.order = true;
        }
        StatementKind::FreshCell { local, .. } => {
            out.locals.insert(*local);
            out.cells.insert(CellId::Local(*local));
        }
        StatementKind::Intrinsic { op, .. } => match op {
            IntrinsicOp::Log(_) => out.order = true,
            IntrinsicOp::ApplyTraceHook | IntrinsicOp::BuiltinTraceHook(_) => {
                out.order = true;
                out.heap = true;
            }
            IntrinsicOp::BindType { slot, .. } => {
                out.type_slots.insert(*slot);
            }
        },
        StatementKind::VirtualFieldStore { .. } | StatementKind::StoreGlobal { .. } => {
            out.heap = true;
            out.order = true;
        }
        StatementKind::Nop => {}
    }
    out
}

/// The resources a terminator writes.
pub(crate) fn terminator_clobbers(model: ClobberModel, terminator: &Terminator) -> Resources {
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

// ---------------------------------------------------------------------------
// Evaluation properties
// ---------------------------------------------------------------------------

/// Can evaluating this rvalue raise a catchable panic (`baml.panics.*`)?
///
/// Any operand reading through a [`Place::Index`] can raise `IndexOutOfBounds`
/// regardless of the enclosing rvalue variant. Matched exhaustively on purpose
/// so a new `Rvalue` variant must be classified.
pub(crate) fn rvalue_can_trap(rvalue: &Rvalue) -> bool {
    let mut has_index = false;
    walk_rvalue_places(rvalue, &mut |p| has_index |= place_indexes(p));
    if has_index {
        return true;
    }
    match rvalue {
        Rvalue::TraceHookSettings { .. } => true,
        Rvalue::Heap { .. } => false,
        Rvalue::BinaryOp { op, kind, .. } => match op {
            BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr => {
                matches!(kind, OperandKind::Int | OperandKind::Bigint)
            }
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
        Rvalue::UnaryOp { .. }
        | Rvalue::Convert { .. }
        | Rvalue::Use(_)
        | Rvalue::Narrow(_)
        | Rvalue::Widen(_)
        | Rvalue::Array(..)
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
        | Rvalue::CurrentPackage => false,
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
