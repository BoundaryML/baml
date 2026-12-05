use crate::{ObjectHeader, ObjectTail, ThinAccess, align_up_16};

/// A `bigint`.
#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct BigIntObject {
    pub(crate) header: ObjectHeader,
    pub limb_count: u64,
    /// Length is `limb_count`. Two's complement, least significant first: as
    /// few limbs as hold the value with its sign, and never none.
    pub limbs: [u64],
}
const _: () = assert!(::core::mem::offset_of!(BigIntObject, limb_count) == 8);
const _: () = assert!(tail_offset_of!(BigIntObject, limbs) == 16);

impl BigIntObject {
    pub const LIMBS_OFFSET: usize = tail_offset_of!(Self, limbs);

    /// Total 16-byte-aligned allocation size in bytes for `limb_count` limbs.
    #[inline]
    pub const fn alloc_size(limb_count: usize) -> usize {
        align_up_16(Self::LIMBS_OFFSET + limb_count * ::core::mem::size_of::<u64>())
    }

    /// Returns a mutable pointer to limb `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`BigIntObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn limbs_ptr(ptr: *mut Self) -> *mut u64 {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).limbs).cast::<u64>() }
    }

    /// Returns a mutable pointer to limb `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`BigIntObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn limbs_ptr_raw(ptr: *mut u8) -> *mut u64 {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::LIMBS_OFFSET).cast::<u64>() }
    }
}

// SAFETY: the tail is the limbs.
#[expect(unsafe_code)]
unsafe impl ObjectTail for BigIntObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.limb_count
    }
}
