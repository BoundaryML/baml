//! Finds the operations of a function body that can run BAML code no call in
//! the body names: the `Equals`, `ToString`, `ToJson`, ... implementations the
//! runtime calls back into.

use std::ops::ControlFlow;

use baml_bcu::mir::{IndexKind, MirFunctionBody, MirVisitor, Place, PlaceUse, Rvalue, Terminator};

use crate::heap_ops::{HeapLowering, Lowering};

/// What the heap ops, map indexing and map literals of a body can do. Calls,
/// spawns and awaits are not looked at.
#[derive(Clone, Copy, Default)]
pub struct HookScan {
    /// Call back into BAML code.
    pub calls_baml: bool,
    /// Park the task, whether or not BAML code runs.
    pub parks: bool,
}

impl HookScan {
    pub fn of(body: &MirFunctionBody) -> Self {
        let mut scan = Self::default();
        for block in &body.blocks {
            if scan.visit_block(block).is_break() {
                break;
            }
        }
        scan
    }

    /// Whether the body can suspend at one of these operations.
    pub fn may_suspend(self) -> bool {
        self.calls_baml || self.parks
    }

    fn op(&mut self, lowering: Lowering) {
        match lowering {
            Lowering::Rt { rt, .. } => {
                self.calls_baml |= rt.effects().calls_baml();
                self.parks |= rt.effects().may_suspend();
            }
            Lowering::ChannelSend | Lowering::ChannelRecv | Lowering::ChannelRecvTimeout => {
                self.parks = true;
            }
            Lowering::ArrayAtFast | Lowering::ChannelTryRecv | Lowering::Unimplemented(_) => {}
        }
    }

    /// Stops the walk once it can find nothing more.
    fn next(self) -> ControlFlow<()> {
        if self.calls_baml && self.parks {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}

impl MirVisitor<'_, ()> for HookScan {
    fn visit_place(&mut self, place: &Place, use_: PlaceUse) -> ControlFlow<()> {
        // A map index hashes and compares the key.
        self.calls_baml |= matches!(
            place,
            Place::Index {
                kind: IndexKind::Map,
                ..
            }
        );
        self.next()?;
        self.super_place(place, use_)
    }

    fn visit_rvalue(&mut self, rvalue: &Rvalue) -> ControlFlow<()> {
        match rvalue {
            Rvalue::Map(_, _, entries) => self.calls_baml |= !entries.is_empty(),
            Rvalue::Heap { op, .. } => self.op(op.lowering()),
            _ => {}
        }
        self.next()?;
        self.super_rvalue(rvalue)
    }

    fn visit_terminator(&mut self, terminator: &Terminator) -> ControlFlow<()> {
        if let Terminator::HeapCall { op, .. } = terminator {
            self.op(op.lowering());
        }
        self.next()?;
        self.super_terminator(terminator)
    }
}
