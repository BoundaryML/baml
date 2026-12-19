use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    ops::ControlFlow,
};

use super::{
    BinOp, CellId, IntrinsicOp, Local, MirFunctionBody, MirVisitor, MirVisitorMut, Operand,
    OperandKind, Place, PlaceUse, Rvalue, StatementKind, Terminator, TyTemplate,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    pub locals: HashSet<Local>,
    pub cells: HashSet<CellId>,
    pub type_slots: HashSet<u32>,
    pub fields: HashSet<usize>,
    pub elements: bool,
    pub heap: bool,
    pub order: bool,
}

impl Resources {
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

    fn touches_heap(&self) -> bool {
        self.heap || self.elements || !self.fields.is_empty() || !self.cells.is_empty()
    }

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

#[derive(Clone, Copy, Debug)]
pub struct ClobberModel {
    pub registers_observed: bool,
    pub index_traps: IndexTraps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexTraps {
    ValueOperand,
    AnyOperand,
}

impl ClobberModel {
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

pub fn walk_operand_places<'a>(operand: &'a Operand, f: &mut impl FnMut(&'a Place)) {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => f(place),
        Operand::Constant(_) => {}
    }
}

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

struct Templates<F>(F);

impl<'m, F: FnMut(&'m TyTemplate)> MirVisitor<'m> for Templates<F> {
    fn visit_template(&mut self, template: &'m TyTemplate) -> ControlFlow<Infallible> {
        (self.0)(template);
        ControlFlow::Continue(())
    }
}

struct TemplatesMut<F>(F);

impl<F: FnMut(&mut TyTemplate)> MirVisitorMut for TemplatesMut<F> {
    fn visit_template(&mut self, template: &mut TyTemplate) {
        (self.0)(template);
    }
}

pub fn for_each_statement_template(kind: &StatementKind, f: &mut impl FnMut(&TyTemplate)) {
    let ControlFlow::Continue(()) = Templates(f).visit_statement_kind(kind);
}

pub fn for_each_terminator_template(terminator: &Terminator, f: &mut impl FnMut(&TyTemplate)) {
    let ControlFlow::Continue(()) = Templates(f).visit_terminator(terminator);
}

pub fn for_each_statement_template_mut(
    kind: &mut StatementKind,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    TemplatesMut(f).visit_statement_kind(kind);
}

pub fn for_each_terminator_template_mut(
    terminator: &mut Terminator,
    f: &mut impl FnMut(&mut TyTemplate),
) {
    TemplatesMut(f).visit_terminator(terminator);
}

fn walk_rvalue_type_slots(rvalue: &Rvalue, f: &mut impl FnMut(u32)) {
    let ControlFlow::Continue(()) =
        Templates(|template: &TyTemplate| template.for_each_type_arg_ref(f)).visit_rvalue(rvalue);
}

pub fn walk_statement_type_slots(kind: &StatementKind, f: &mut impl FnMut(u32)) {
    for_each_statement_template(kind, &mut |template| template.for_each_type_arg_ref(f));
}

pub fn walk_terminator_type_slots(terminator: &Terminator, f: &mut impl FnMut(u32)) {
    for_each_terminator_template(terminator, &mut |template| {
        template.for_each_type_arg_ref(f);
    });
}

pub fn place_cell(place: &Place) -> Option<CellId> {
    match place {
        Place::Deref(cell) => Some(*cell),
        Place::Field { base, .. } | Place::Index { base, .. } => place_cell(base),
        Place::Local(_) | Place::Capture(_) => None,
    }
}
pub fn spawn_shared_cells(body: &MirFunctionBody) -> HashSet<CellId> {
    #[expect(
        clippy::struct_field_names,
        reason = "each field names the SITE it indexes, which is the distinction"
    )]
    struct Defs<'a> {
        local_defs: HashMap<Local, Vec<&'a Rvalue>>,
        cell_stores: HashMap<CellId, Vec<&'a Rvalue>>,
        call_args: HashMap<Local, Vec<&'a Operand>>,
    }
    struct Walk<'a> {
        pending: Vec<&'a Rvalue>,
        followed_locals: HashSet<Local>,
        followed_cells: HashSet<CellId>,
    }
    impl<'a> Walk<'a> {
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
                    walk.follow_cell(&defs, cell);
                }
            }
            Rvalue::Use(operand) => walk.follow_operand(&defs, operand),
            _ => {}
        }
    }
    shared
}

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

pub fn rvalue_reads(rvalue: &Rvalue, track_type_slots: bool) -> Resources {
    let mut out = Resources::default();
    walk_rvalue_places(rvalue, &mut |place| place_reads(place, &mut out));
    match rvalue {
        Rvalue::Len(_) => out.elements = true,
        Rvalue::TraceHookSettings { .. } => {
            out.heap = true;
            out.order = true;
        }
        Rvalue::VirtualFieldAccess { .. } => out.heap = true,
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
        | Rvalue::CurrentPackage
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

pub fn statement_clobbers(model: ClobberModel, kind: &StatementKind) -> Resources {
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
            } else if model.rvalue_can_trap(value) {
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
        StatementKind::VirtualFieldStore { .. } => {
            out.heap = true;
            out.order = true;
        }
        StatementKind::StoreGlobal { .. } => {
            out.heap = true;
            out.order = true;
        }
        StatementKind::Nop => {}
    }
    out
}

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

pub fn block_entry_clobbers(body: &MirFunctionBody, block: super::BlockId) -> Resources {
    let mut out = Resources::default();
    if let Some(landing) = body.blocks[block.0].landing {
        out.locals.insert(landing.error_local);
        out.locals.insert(landing.context_local);
    }
    out
}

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
        | Rvalue::CurrentPackage => false,
        Rvalue::Heap { op, .. } => op.has_side_effects() || op.may_gc(),
    }
}

pub fn rvalue_can_trap(rvalue: &Rvalue) -> bool {
    match rvalue {
        Rvalue::TraceHookSettings { .. } => true,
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
        Rvalue::UnaryOp { .. } => false,
        Rvalue::Convert { .. } => false,
        Rvalue::Use(Operand::Copy(place) | Operand::Move(place))
        | Rvalue::Narrow(Operand::Copy(place) | Operand::Move(place))
        | Rvalue::Widen(Operand::Copy(place) | Operand::Move(place)) => place_indexes(place),
        Rvalue::Use(Operand::Constant(_))
        | Rvalue::Narrow(Operand::Constant(_))
        | Rvalue::Widen(Operand::Constant(_)) => false,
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
        | Rvalue::CurrentPackage
        | Rvalue::Heap { .. } => false,
    }
}

fn place_indexes(place: &Place) -> bool {
    match place {
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => false,
        Place::Index { .. } => true,
        Place::Field { base, .. } => place_indexes(base),
    }
}
