use bex_vm_types::{Function, bytecode::CompactCode};

use super::BexVm;
use crate::errors::VmError;

#[derive(Debug)]
pub(crate) struct FrameRoom {
    _reserved: (),
}

impl BexVm {
    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub(crate) fn reserve_frame_room(&mut self, callee: &Function) -> Result<FrameRoom, VmError> {
        self.reserve_stack(callee.frame_reserve())?;
        Ok(FrameRoom { _reserved: () })
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub(crate) fn frame_room_within(
        capacity: usize,
        len: usize,
        code: &CompactCode,
    ) -> Option<FrameRoom> {
        (capacity - len >= code.frame_slots).then_some(FrameRoom { _reserved: () })
    }
}
