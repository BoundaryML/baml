//! Code written for one body that runs later, as a closure of it.
//!
//! The code is lowered in the body itself, where every name and every local is
//! known, and then cut out. What it reads from outside becomes a capture: the
//! cell of a local that has one, and otherwise a copy of the value.

use std::collections::HashMap;

use super::{
    BasicBlock, BlockId, BodyState, CellId, Constant, InlineCallee, Local, LocalDecl, Lowered,
    LoweringContext, MirBuilder, MirFunctionBody, Operand, Place, RuntimeTy, Rvalue, Statement,
    StatementKind, SyntheticKind, Tir2Ty,
};
use crate::ir::{BlockUse, LocalUse, MirVisitorMut, PlaceUse};

/// What the code reads from outside itself.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Outside {
    Cell(CellId),
    Value(Local),
}

/// Turns the code since `first_block`, with the locals since `first_local`,
/// into a body of its own.
struct Outline<'a> {
    first_block: usize,
    first_local: usize,
    outer: &'a [LocalDecl],
    /// The locals of the new body.
    locals: Vec<LocalDecl>,
    captured: Vec<Outside>,
    /// The local of the new body with the value of an outer one.
    copies: HashMap<Local, Local>,
}

impl Outline<'_> {
    fn capture(&mut self, outside: Outside) -> usize {
        let known = self.captured.iter().position(|&known| known == outside);
        known.unwrap_or_else(|| {
            self.captured.push(outside);
            self.captured.len() - 1
        })
    }

    fn value_of(&mut self, local: Local) -> Local {
        if let Some(own) = local.0.checked_sub(self.first_local) {
            return Local(own);
        }
        if let Some(&copy) = self.copies.get(&local) {
            return copy;
        }
        let copy = Local(self.locals.len());
        self.locals.push(self.outer[local.0].clone());
        self.copies.insert(local, copy);
        self.capture(Outside::Value(local));
        copy
    }

    fn cell_of(&mut self, cell: CellId) -> CellId {
        if let CellId::Local(local) = cell
            && let Some(own) = local.0.checked_sub(self.first_local)
        {
            return CellId::Local(Local(own));
        }
        CellId::Capture(self.capture(Outside::Cell(cell)))
    }

    /// Writes `place` as the new body sees it.
    fn move_inside(&mut self, place: &mut Place) {
        match place {
            Place::Local(local) if self.has_cell(*local) => {
                *place = Place::from(self.cell_of(CellId::Local(*local)));
            }
            Place::Local(local) => *local = self.value_of(*local),
            Place::Capture(index) => *place = Place::from(self.cell_of(CellId::Capture(*index))),
            Place::Deref(cell) => *cell = self.cell_of(*cell),
            Place::Field { base, .. } => self.move_inside(base),
            Place::Index { base, index, .. } => {
                *index = self.value_of(*index);
                self.move_inside(base);
            }
        }
    }

    fn has_cell(&self, local: Local) -> bool {
        self.outer
            .get(local.0)
            .is_some_and(|declared| declared.is_captured)
    }
}

impl MirVisitorMut for Outline<'_> {
    fn visit_block(&mut self, block: &mut BasicBlock) {
        self.visit_block_ref(&mut block.id, BlockUse::Successor);
        self.super_block(block);
    }

    fn visit_place(&mut self, place: &mut Place, _: PlaceUse) {
        self.move_inside(place);
    }

    fn visit_local(&mut self, local: &mut Local, _: LocalUse) {
        assert!(
            !self.has_cell(*local),
            "outlined code gives {local}, a local from outside it, a new cell"
        );
        *local = self.value_of(*local);
    }

    fn visit_block_ref(&mut self, block: &mut BlockId, _: BlockUse) {
        block.0 = block
            .0
            .checked_sub(self.first_block)
            .expect("outlined code stays inside itself");
    }
}

impl LoweringContext<'_, '_> {
    /// A closure of the type `ty`, which takes one value and gives none, and
    /// whose body is what `lower` writes. What it takes is what it has for
    /// `param`, whose type every caller keeps to, even where `ty` says less.
    pub(super) fn closure_of(
        &mut self,
        ty: &Tir2Ty,
        param: Local,
        lower: impl FnOnce(&mut Self) -> Lowered<()>,
    ) -> Lowered<Rvalue> {
        let first_block = self.builder.block_count();
        let first_local = self.builder.local_count();
        let result = self.temp(RuntimeTy::Null);
        let value = self.checked_temp(self.local_decl_ty(param));

        let entry = self.builder.create_block();
        let out_of_line = self.builder.begin_out_of_line(entry, None, None);
        self.builder.move_block_here(entry);
        // What is captured is copied here, before anything can go wrong.
        let body = self.builder.create_block();
        self.builder.goto(body);
        self.builder.set_current_block(body);
        let outer = self.state.begin_inner();
        lower(self)?;
        if !self.builder.is_current_terminated() {
            self.assign_constant(Place::local(result), Constant::Null);
            self.builder.return_();
        }
        let lambdas = self.state.end_inner(outer);
        self.builder.end_out_of_line(out_of_line);

        let (blocks, locals) = self.builder.split_off(first_block, first_local);
        let mut body = MirFunctionBody {
            blocks,
            entry: BlockId(0),
            locals: Vec::new(),
            captures: Vec::new(),
        };
        let mut outline = Outline {
            first_block,
            first_local,
            outer: self.builder.declared().locals,
            locals,
            captured: Vec::new(),
            copies: HashMap::from([(param, Local(value.0 - first_local))]),
        };
        outline.visit_body(&mut body);
        let Outline {
            locals,
            captured,
            copies,
            ..
        } = outline;
        body.locals = locals;

        let mut operands = Vec::new();
        let mut opening = Vec::new();
        for (index, outside) in captured.into_iter().enumerate() {
            let (operand, ty) = match outside {
                Outside::Cell(cell) => (
                    Operand::Copy(Place::from(cell)),
                    match cell {
                        CellId::Local(local) => Some(self.builder.local_ty(local)),
                        CellId::Capture(index) => self.builder.declared().captures[index].clone(),
                    },
                ),
                Outside::Value(local) => {
                    let declared = self.builder.local_decl(local).clone();
                    let cell = self.builder.copy_into_cell(local);
                    opening.push(Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(copies[&local]),
                            value: Rvalue::Use(Operand::Copy(Place::Deref(CellId::Capture(index)))),
                        },
                        span: None,
                    });
                    (Operand::copy_local(cell), Some(declared.ty))
                }
            };
            operands.push(operand);
            body.captures.push(ty);
        }
        body.blocks[0].statements.splice(0..0, opening);

        let callee = InlineCallee::Synthetic {
            parent: Box::new(self.builder.callee().clone()),
            kind: SyntheticKind::Lambda,
            ordinal: self.synthetic_ordinals.next(SyntheticKind::Lambda),
        };
        let mut builder = MirBuilder::new(callee, 1).with_body(body);
        if let Some(span) = self.builder.current_source_span {
            builder.set_span(span);
        }
        Ok(self.push_closure(builder, ty, lambdas, operands))
    }
}

/// What of a body's state isn't for the code of a closure in it.
pub(super) struct OuterState(BodyState);

impl BodyState {
    /// Before the code of a closure is lowered in this body.
    fn begin_inner(&mut self) -> OuterState {
        let mut outer = BodyState::new(self.current_scope, self.current_metadata_scope);
        self.swap_for_inner(&mut outer);
        OuterState(outer)
    }

    /// Returns the closures in the code of the closure.
    fn end_inner(&mut self, OuterState(mut outer): OuterState) -> Vec<super::MirFunction> {
        self.swap_for_inner(&mut outer);
        outer.pending_lambdas
    }

    fn swap_for_inner(&mut self, other: &mut Self) {
        use std::mem::swap;
        swap(&mut self.defer_stack, &mut other.defer_stack);
        swap(&mut self.block_start, &mut other.block_start);
        swap(&mut self.keep_alive_stack, &mut other.keep_alive_stack);
        swap(&mut self.temp_keep_alives, &mut other.temp_keep_alives);
        swap(&mut self.pending_lambdas, &mut other.pending_lambdas);
        swap(
            &mut self.catch_rethrow_locals,
            &mut other.catch_rethrow_locals,
        );
        swap(&mut self.lent, &mut other.lent);
        swap(&mut self.call_lends, &mut other.call_lends);
        swap(&mut self.tails, &mut other.tails);
    }
}
