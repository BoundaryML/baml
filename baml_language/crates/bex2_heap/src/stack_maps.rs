//! Binary-searched GC stack-map table decoded from Cranelift-emitted `.rodata`.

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

    /// Returns the number of decoded call sites.
    pub fn site_count(&self) -> usize {
        self.sites.len()
    }
}
