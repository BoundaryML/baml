//! A function's machine code, as an arena definition holds it.

use bex2_abi::{HostSymbol, ImageAddress, ImageCode, ImageLayout};
use bex2_heap_types::{AllocationId, IdIn, ImageExtents, ImageSection, Symbol, section};
use cranelift_codegen::binemit::Reloc;

use super::{ScionError, patch::Relative};

/// A function's machine code.
///
/// The addresses it holds are its definition's fixups, like any other
/// definition's. What only code has is here: the instructions that encode
/// how far away something is, which is known once the image is laid out
/// and is nothing the runtime ever sees.
#[derive(Debug)]
pub struct Code {
    bytes: Vec<u8>,
    distances: Vec<Distance>,
}

/// An instruction that encodes how far from it something in the same
/// image is.
#[derive(Debug)]
struct Distance {
    relative: Relative,
    /// Byte offset of the instruction from the start of the function.
    offset: u32,
    target: AllocationId,
    addend: i64,
}

impl Code {
    pub(super) fn new(bytes: &[u8]) -> Self {
        Self {
            bytes: bytes.into(),
            distances: Vec::new(),
        }
    }

    /// Records that the instruction at `offset` encodes, as Cranelift's
    /// relocation `kind` says, how far `target` plus `addend` is.
    pub(super) fn distance(
        &mut self,
        kind: Reloc,
        offset: u32,
        target: Symbol<HostSymbol>,
        addend: i64,
    ) -> Result<(), ScionError> {
        let relative = Relative::of(kind).ok_or(ScionError::Relocation(kind))?;
        let target = match target {
            Symbol::Defined(target) => target,
            Symbol::External(_) => return Err(ScionError::DistanceOutsideImage),
        };
        self.distances.push(Distance {
            relative,
            offset,
            target,
            addend,
        });
        Ok(())
    }
}

impl ImageCode for Code {
    type Error = ScionError;

    fn size(&self) -> usize {
        self.bytes.len()
    }

    /// The code with every distance written into its instruction.
    fn into_bytes(
        mut self,
        function: IdIn<section::Text>,
        layout: &ImageLayout,
    ) -> Result<Vec<u8>, ScionError> {
        let positions = Positions::new(layout.extents()).ok_or(ScionError::TooLarge)?;
        let at = positions.of(layout.address(function)?);
        for distance in &self.distances {
            let to = positions.of(layout.address(distance.target)?);
            (distance.relative)
                .patch(
                    &mut self.bytes,
                    distance.offset as usize,
                    to.wrapping_add(distance.addend),
                    at + i64::from(distance.offset),
                )
                .map_err(ScionError::Patch)?;
        }
        Ok(self.bytes)
    }
}

/// Where the sections of an image start once it is placed in an arena, as
/// byte offsets from the start of the code: the constants end where the
/// code starts, and the data follows it, as [`ImageExtents`] says. That
/// start is at a multiple of 4 KiB, which is what lets a distance be
/// encoded before the image has an address.
struct Positions {
    read_only: i64,
    data: i64,
}

impl Positions {
    /// `None` if the image is too large for every position in it to be an
    /// `i64` with room to spare.
    fn new(extents: ImageExtents) -> Option<Self> {
        let limit = i64::MAX as u64 / 4;
        let read_only = extents.read_only_before_text().filter(|&n| n < limit)?;
        let data = extents.data_after_text().filter(|&n| n < limit)?;
        (extents.text < limit && extents.data < limit).then_some(Self {
            read_only: -(read_only.cast_signed()),
            data: data.cast_signed(),
        })
    }

    /// The position of a place in the image, negative for the constants
    /// before the code.
    const fn of(&self, address: ImageAddress) -> i64 {
        let section = match address.section {
            ImageSection::ReadOnly => self.read_only,
            ImageSection::Text => 0,
            ImageSection::Data => self.data,
        };
        // In range: `new` bounded every section.
        section + address.offset.cast_signed()
    }
}
