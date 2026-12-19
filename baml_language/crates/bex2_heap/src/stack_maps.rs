use std::mem::{align_of, offset_of, size_of};

use bex2_heap_types::{AbiMutPtr, AbiUsize};

pub const STACK_MAP_VALUE: usize = 1;

pub const ROOT_IS_VALUE: usize = 1;

#[repr(C)]
pub struct AnchorSegment {
    pub prev: AbiMutPtr<AnchorSegment>,
    pub stop_fp: AbiUsize,
    pub anchor_sp: AbiUsize,
    pub anchor_pc: AbiUsize,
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

pub type StackMapSite<'a> = (usize, &'a [u32]);

pub type StackMapFunc<'a> = (usize, &'a [StackMapSite<'a>]);

#[derive(Debug, Default, Clone)]
pub struct StackMaps {
    sites: Vec<(usize, u32, u32)>,
    offsets: Vec<u32>,
}

impl StackMaps {
    pub fn empty() -> Self {
        Self::default()
    }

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

    pub fn site_count(&self) -> usize {
        self.sites.len()
    }
}
