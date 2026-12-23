//! Pure GC stack-walking descriptors ([`AnchorSegment`]) and binary-searched
//! [`StackMaps`] table decoded from Cranelift-emitted `.rodata`.

use std::mem::{align_of, offset_of, size_of};

use bex2_heap_types::{AbiMutPtr, AbiUsize};

/// Bit 0 of an encoded stack-map slot offset:
/// - clear (`0`): 8-byte untagged heap pointer (`*mut usize`) at `sp + offset`
/// - set (`1`): 16-byte [`bex2_heap_types::Value`] at `sp + (offset & !STACK_MAP_VALUE)`
pub const STACK_MAP_VALUE: usize = 1;

/// Bit 0 of an external registered root slot address:
/// - clear (`0`): `*mut usize` (untagged heap pointer word)
/// - set (`1`): `*mut Value` (16-byte tagged `Value`)
pub const ROOT_IS_VALUE: usize = 1;

/// Linked anchor segment pushed onto the stack by every C->BAML entry stub.
///
/// Each segment records the entry stub's own frame pointer as `stop_fp` so GC
/// stack walking terminates cleanly without ever dereferencing Rust frames, and
/// links via `prev` so re-entrant BAML -> Rust -> BAML callbacks preserve outer
/// compiled frames across moving Cheney GC cycles.
#[repr(C)]
pub struct AnchorSegment {
    /// Previous enclosing C->BAML anchor segment (null at outermost entry).
    pub prev: AbiMutPtr<AnchorSegment>,
    /// Frame pointer of the C->BAML entry stub bounding this segment's walk.
    pub stop_fp: AbiUsize,
    /// Saved compiled frame `sp` at the most recent runtime call in this segment.
    pub anchor_sp: AbiUsize,
    /// Saved compiled return address `pc` at the most recent runtime call.
    pub anchor_pc: AbiUsize,
    /// Saved compiled frame pointer `fp` at the most recent runtime call.
    pub anchor_fp: AbiUsize,
}

pub const ANCHOR_SEGMENT_PREV_OFFSET: usize = offset_of!(AnchorSegment, prev);
pub const ANCHOR_SEGMENT_STOP_FP_OFFSET: usize = offset_of!(AnchorSegment, stop_fp);
pub const ANCHOR_SEGMENT_SP_OFFSET: usize = offset_of!(AnchorSegment, anchor_sp);
pub const ANCHOR_SEGMENT_PC_OFFSET: usize = offset_of!(AnchorSegment, anchor_pc);
pub const ANCHOR_SEGMENT_FP_OFFSET: usize = offset_of!(AnchorSegment, anchor_fp);
pub const ANCHOR_SEGMENT_SIZE: usize = size_of::<AnchorSegment>();

const _: () = assert!(ANCHOR_SEGMENT_PREV_OFFSET == 0);
const _: () = assert!(ANCHOR_SEGMENT_STOP_FP_OFFSET == 8);
const _: () = assert!(ANCHOR_SEGMENT_SP_OFFSET == 16);
const _: () = assert!(ANCHOR_SEGMENT_PC_OFFSET == 24);
const _: () = assert!(ANCHOR_SEGMENT_FP_OFFSET == 32);
const _: () = assert!(ANCHOR_SEGMENT_SIZE == 40);
const _: () = assert!(align_of::<AnchorSegment>() == 8);

/// Single encoded call-site entry `(ret_offset, slot_words)` for [`StackMaps::encode`].
pub type StackMapSite<'a> = (usize, &'a [u32]);

/// Single encoded function entry `(func_addr, sites)` for [`StackMaps::encode`].
pub type StackMapFunc<'a> = (usize, &'a [StackMapSite<'a>]);

/// Decoded stack-map table sorted by return address for binary-search lookup.
///
/// Binary table encoding (64-bit `usize` words):
/// `[func_count, (func_addr, site_count, (ret_offset, slot_count, slot_0, ...)*)*]`
/// where each `slot_i` is `sp_offset | (STACK_MAP_VALUE if 16B Value)`.
#[derive(Debug, Default, Clone)]
pub struct StackMaps {
    /// `(return_address, first_offset_idx, slot_count)`, sorted by `return_address`.
    sites: Vec<(usize, u32, u32)>,
    /// Flat array of encoded stack-frame slot offsets.
    offsets: Vec<u32>,
}

impl StackMaps {
    /// Creates an empty stack-map table.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Decodes a static stack-map table emitted by Cranelift.
    ///
    /// Returns an empty table if `table_ptr` is null.
    ///
    /// # Safety
    /// If non-null, `table_ptr` must point to a valid encoded stack-map table.
    pub unsafe fn decode(table_ptr: *const usize) -> Self {
        if table_ptr.is_null() {
            return Self::empty();
        }
        let mut cursor = table_ptr;
        let read_word = |p: &mut *const usize| -> usize {
            let v = unsafe { **p };
            *p = unsafe { p.add(1) };
            v
        };

        let func_count = read_word(&mut cursor);
        let mut sites = Vec::new();
        let mut offsets = Vec::new();

        for _ in 0..func_count {
            let func_addr = read_word(&mut cursor);
            let site_count = read_word(&mut cursor);
            for _ in 0..site_count {
                let ret_offset = read_word(&mut cursor);
                let slot_count = read_word(&mut cursor);
                #[allow(clippy::cast_possible_truncation)]
                let first = offsets.len() as u32;
                for _ in 0..slot_count {
                    #[allow(clippy::cast_possible_truncation)]
                    offsets.push(read_word(&mut cursor) as u32);
                }
                #[allow(clippy::cast_possible_truncation)]
                sites.push((func_addr.wrapping_add(ret_offset), first, slot_count as u32));
            }
        }

        sites.sort_unstable_by_key(|site| site.0);
        Self { sites, offsets }
    }

    /// Encodes stack-map entries into the flat word table format (for tests & tooling).
    pub fn encode(funcs: &[StackMapFunc<'_>]) -> Vec<usize> {
        let mut out = Vec::new();
        out.push(funcs.len());
        for &(func_addr, sites) in funcs {
            out.push(func_addr);
            out.push(sites.len());
            for &(ret_offset, slots) in sites {
                out.push(ret_offset);
                out.push(slots.len());
                for &slot in slots {
                    out.push(slot as usize);
                }
            }
        }
        out
    }

    /// Looks up the root-slot list for a call-site `return_address`.
    #[inline]
    pub fn slots(&self, return_address: usize) -> Option<&[u32]> {
        match self
            .sites
            .binary_search_by_key(&return_address, |site| site.0)
        {
            Ok(idx) => {
                let (_, first, count) = self.sites[idx];
                let start = first as usize;
                let end = start + count as usize;
                Some(&self.offsets[start..end])
            }
            Err(_) => None,
        }
    }

    /// Builds a [`StackMaps`] table from decoded `(return_address, slots)` pairs.
    pub fn from_sites<'a>(sites: impl IntoIterator<Item = (usize, &'a [u32])>) -> Self {
        let mut table = Self::empty();
        for (ret_addr, slots) in sites {
            #[allow(clippy::cast_possible_truncation)]
            let first = table.offsets.len() as u32;
            table.offsets.extend_from_slice(slots);
            #[allow(clippy::cast_possible_truncation)]
            table.sites.push((ret_addr, first, slots.len() as u32));
        }
        table.sites.sort_unstable_by_key(|site| site.0);
        table
    }

    /// Merges all call sites from `other` into `self`, keeping `self.sites`
    /// sorted by return address.
    pub fn merge(&mut self, other: &Self) {
        if other.sites.is_empty() {
            return;
        }
        #[allow(clippy::cast_possible_truncation)]
        let base_offset = self.offsets.len() as u32;
        self.offsets.extend_from_slice(&other.offsets);
        self.sites.reserve(other.sites.len());
        for &(ret_addr, first, count) in &other.sites {
            self.sites.push((ret_addr, base_offset + first, count));
        }
        self.sites.sort_unstable_by_key(|site| site.0);
    }

    /// Returns the number of decoded call sites.
    pub fn site_count(&self) -> usize {
        self.sites.len()
    }
}
