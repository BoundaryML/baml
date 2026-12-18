//! Writing a distance into an instruction.
//!
//! Positions are byte offsets from the start of an image's code, negative
//! for the constants before it. The start of the code is loaded at a
//! multiple of 4 KiB, so an offset falls in the same place in its page as
//! the address it becomes: the page arithmetic below is exact before the
//! image has an address. Everything here is pure, so each architecture's
//! encoding is tested on any host.

use cranelift_codegen::binemit::Reloc;
/// How an instruction encodes where something in the same image is.
///
/// In the formulas, `S` is the target's position with the relocation's
/// addend, and `P` is the position of the instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Relative {
    /// aarch64 `bl` or `b`: `(S - P) >> 2` in the low 26 bits. Reaches
    /// 128 MiB.
    Aarch64Call26,
    /// aarch64 `adrp`: `page(S) - page(P)`, in 4 KiB pages, in the 21-bit
    /// immediate. Reaches 4 GiB.
    Aarch64AdrpPage21,
    /// aarch64 `add` onto the page `adrp` produced: `S & 0xfff` in the
    /// 12-bit immediate.
    Aarch64AddPageOffset12,
    /// x86-64 32-bit signed displacement: `S - P`. The addend accounts for
    /// the displacement being counted from the end of the field.
    X86PcRel32,
}

impl Relative {
    /// The encoding Cranelift's relocation `kind` asks for, or `None` if it
    /// is not a distance inside one image.
    pub(super) const fn of(kind: Reloc) -> Option<Self> {
        match kind {
            Reloc::Arm64Call => Some(Self::Aarch64Call26),
            Reloc::Aarch64AdrPrelPgHi21 => Some(Self::Aarch64AdrpPage21),
            Reloc::Aarch64AddAbsLo12Nc => Some(Self::Aarch64AddPageOffset12),
            Reloc::X86CallPCRel4 | Reloc::X86PCRel4 => Some(Self::X86PcRel32),
            _ => None,
        }
    }

    /// Patches the instruction at `offset` in `code`, which will be at
    /// position `place`, to refer to position `target`.
    pub(super) fn patch(
        self,
        code: &mut [u8],
        offset: usize,
        target: i64,
        place: i64,
    ) -> Result<(), PatchError> {
        let slot = field::<4>(code, offset)?;
        let instruction = u32::from_le_bytes(*slot);
        // Each aarch64 arm keeps the instruction's other bits and replaces
        // only its immediate. The masks truncate deliberately, after the
        // range check.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let patched = match self {
            Self::Aarch64Call26 => {
                let delta = target.wrapping_sub(place);
                if delta % 4 != 0 {
                    return Err(PatchError::Misaligned);
                }
                if !(-(1 << 27)..(1 << 27)).contains(&delta) {
                    return Err(PatchError::OutOfRange);
                }
                (instruction & 0xfc00_0000) | ((delta >> 2) as u32 & 0x03ff_ffff)
            }
            Self::Aarch64AdrpPage21 => {
                let pages = page(target).wrapping_sub(page(place)) >> 12;
                if !(-(1 << 20)..(1 << 20)).contains(&pages) {
                    return Err(PatchError::OutOfRange);
                }
                let low = (pages & 0b11) as u32;
                let high = ((pages >> 2) & 0x7_ffff) as u32;
                (instruction & 0x9f00_001f) | (low << 29) | (high << 5)
            }
            Self::Aarch64AddPageOffset12 => {
                (instruction & 0xffc0_03ff) | (((target & 0xfff) as u32) << 10)
            }
            Self::X86PcRel32 => i32::try_from(target.wrapping_sub(place))
                .map_err(|_| PatchError::OutOfRange)?
                .cast_unsigned(),
        };
        *slot = patched.to_le_bytes();
        Ok(())
    }
}

/// Why a reference could not be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    #[error("the instruction extends past the end of the function")]
    OutOfBounds,
    #[error("the target is too far from the instruction")]
    OutOfRange,
    #[error("the target is not aligned as the instruction requires")]
    Misaligned,
}

/// The 4 KiB page a position is in, as `adrp` counts pages.
const fn page(position: i64) -> i64 {
    position & !0xfff
}

fn field<const N: usize>(bytes: &mut [u8], offset: usize) -> Result<&mut [u8; N], PatchError> {
    offset
        .checked_add(N)
        .and_then(|end| bytes.get_mut(offset..end))
        .and_then(|slice| slice.try_into().ok())
        .ok_or(PatchError::OutOfBounds)
}

// Rust tests: an instruction's encoding cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use super::*;

    fn patched(kind: Relative, instruction: u32, target: i64, place: i64) -> u32 {
        let mut code = instruction.to_le_bytes();
        kind.patch(&mut code, 0, target, place).unwrap();
        u32::from_le_bytes(code)
    }

    #[test]
    fn aarch64_call_encodes_forward_and_backward_distances() {
        // `bl` to the instruction 8 bytes ahead, then 4 bytes behind.
        let call = Relative::Aarch64Call26;
        assert_eq!(patched(call, 0x9400_0000, 0x1008, 0x1000), 0x9400_0002);
        assert_eq!(patched(call, 0x9400_0000, 0x0ffc, 0x1000), 0x97ff_ffff);
    }

    #[test]
    fn aarch64_call_rejects_what_it_cannot_encode() {
        let mut code = 0x9400_0000u32.to_le_bytes();
        let call = Relative::Aarch64Call26;
        assert_eq!(
            call.patch(&mut code, 0, 0x1002, 0x1000),
            Err(PatchError::Misaligned)
        );
        assert_eq!(
            call.patch(&mut code, 0, 0x1000 + (1 << 27), 0x1000),
            Err(PatchError::OutOfRange)
        );
        assert_eq!(
            call.patch(&mut code, 1, 0x1004, 0x1000),
            Err(PatchError::OutOfBounds)
        );
        // The last reachable targets in each direction.
        call.patch(&mut code, 0, 0x1000 + (1 << 27) - 4, 0x1000)
            .unwrap();
        call.patch(&mut code, 0, 0x1000 - (1 << 27), 0x1000)
            .unwrap();
    }

    #[test]
    fn aarch64_adrp_counts_pages_from_the_instruction_s_own_page() {
        let adrp = Relative::Aarch64AdrpPage21;
        // `adrp x8`: the target is 3 pages ahead of the instruction's page,
        // wherever inside their pages the two fall.
        assert_eq!(
            patched(adrp, 0x9000_0008, 0x4abc, 0x1ffc),
            0x9000_0008 | (0b11 << 29)
        );
        // 5 pages ahead: low two bits 01, high bits 1.
        assert_eq!(
            patched(adrp, 0x9000_0008, 0x6000, 0x1000),
            0x9000_0008 | (0b01 << 29) | (1 << 5)
        );
        // A constant before the code, one page behind: all immediate bits
        // set.
        assert_eq!(
            patched(adrp, 0x9000_0008, -0x10, 0x10),
            0x9000_0008 | (0b11 << 29) | (0x7_ffff << 5)
        );
    }

    #[test]
    fn aarch64_add_uses_the_offset_inside_the_page() {
        let add = Relative::Aarch64AddPageOffset12;
        // `add x8, x8, #0`.
        assert_eq!(
            patched(add, 0x9100_0108, 0x7abc, 0),
            0x9100_0108 | (0xabc << 10)
        );
        // 16 bytes before the code is 0xff0 into the page before it.
        assert_eq!(
            patched(add, 0x9100_0108, -0x10, 0),
            0x9100_0108 | (0xff0 << 10)
        );
    }

    #[test]
    fn x86_64_displacement_is_signed_and_range_checked() {
        let relative = Relative::X86PcRel32;
        let mut code = [0xe8, 0, 0, 0, 0];
        // `call` whose displacement field is at 0x1001; the addend of -4 is
        // already folded into the target by the caller.
        relative.patch(&mut code, 1, 0x2000 - 4, 0x1001).unwrap();
        assert_eq!(code[1..], 0x0ffb_i32.to_le_bytes());
        relative.patch(&mut code, 1, 0x0ff0, 0x1000).unwrap();
        assert_eq!(code[1..], (-0x10_i32).to_le_bytes());
        assert_eq!(
            relative.patch(&mut code, 1, 1 << 32, 0),
            Err(PatchError::OutOfRange)
        );
    }
}
