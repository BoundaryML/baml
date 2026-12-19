use std::collections::BTreeMap;

use crate::{
    addr::HeapAddr,
    card_table::{CARD_CLEAN, CardTable},
    proofs::StwGuard,
    space::os_page_size,
    va_arena::{HeapVaLayout, LosBacking},
};

pub const LARGE_OBJECT_THRESHOLD: usize = 8 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct LargeObjectEntry {
    pub start: usize,
    pub mapped_len: usize,
    pub obj_size: usize,
    pub marked: bool,
    pub is_noscan: bool,
}

pub struct LargeObjectSpace {
    backing: LosBacking,
    free_extents: BTreeMap<usize, usize>,
    pub objects: BTreeMap<usize, LargeObjectEntry>,
    pub bytes_allocated_since_major: usize,
    pub live_bytes_after_major: usize,
}

impl LargeObjectSpace {
    pub fn new(va: &HeapVaLayout) -> Self {
        Self {
            backing: LosBacking::new(va),
            free_extents: BTreeMap::new(),
            objects: BTreeMap::new(),
            bytes_allocated_since_major: 0,
            live_bytes_after_major: 0,
        }
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        self.backing.contains(HeapAddr::new(addr), |a| {
            self.entry_for_addr(a.as_usize()).is_some()
        })
    }

    #[inline]
    pub fn total_live_bytes(&self) -> usize {
        self.objects.values().map(|e| e.obj_size).sum()
    }

    #[inline]
    pub fn total_mapped_bytes(&self) -> usize {
        self.objects.values().map(|e| e.mapped_len).sum()
    }

    pub fn try_alloc(
        &mut self,
        size: usize,
        is_noscan: bool,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> Option<*mut u8> {
        let page = os_page_size();
        let mapped_len = size.checked_add(page - 1)? & !(page - 1);
        if mapped_len == 0 {
            return None;
        }

        let found = self
            .free_extents
            .iter()
            .find(|&(_, &len)| len >= mapped_len)
            .map(|(&start, &len)| (start, len));

        let start = if let Some((ext_start, ext_len)) = found {
            self.free_extents.remove(&ext_start);
            if ext_len > mapped_len {
                self.free_extents
                    .insert(ext_start + mapped_len, ext_len - mapped_len);
            }
            va.va.reclaim_physical_pages(ext_start, mapped_len);
            ext_start
        } else {
            self.backing
                .try_grow_extent(mapped_len, page, va, &mut self.free_extents)?
                .as_usize()
        };

        cards.commit_for_heap_range(start, mapped_len, CARD_CLEAN);
        unsafe {
            std::ptr::write_bytes(start as *mut u8, 0, size);
        }

        self.objects.insert(
            start,
            LargeObjectEntry {
                start,
                mapped_len,
                obj_size: size,
                marked: false,
                is_noscan,
            },
        );
        self.bytes_allocated_since_major =
            self.bytes_allocated_since_major.saturating_add(mapped_len);
        Some(start as *mut u8)
    }

    pub fn alloc(
        &mut self,
        size: usize,
        is_noscan: bool,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> *mut u8 {
        self.try_alloc(size, is_noscan, va, cards)
            .unwrap_or_else(|| {
                va.exhausted("large object space", format_args!("requested {size} bytes"))
            })
    }

    #[inline]
    pub fn entry_for_addr(&self, addr: usize) -> Option<&LargeObjectEntry> {
        let (_, entry) = self.objects.range(..=addr).next_back()?;
        if addr < entry.start + entry.obj_size {
            Some(entry)
        } else {
            None
        }
    }

    #[inline]
    pub fn mark_object(&mut self, _stw: &StwGuard<'_>, start: usize) -> Option<bool> {
        let entry = self.objects.get_mut(&start)?;
        if entry.marked {
            return None;
        }
        entry.marked = true;
        Some(entry.is_noscan)
    }

    pub fn clear_marks(&mut self, _stw: &StwGuard<'_>) {
        for entry in self.objects.values_mut() {
            entry.marked = false;
        }
    }

    pub fn release_extent(&mut self, start: usize, mapped_len: usize, va: &HeapVaLayout) {
        va.va.release_physical_pages(start, mapped_len);

        let mut merged_start = start;
        let mut merged_len = mapped_len;

        if let Some((&prev_start, &prev_len)) = self.free_extents.range(..start).next_back()
            && prev_start + prev_len == merged_start
        {
            self.free_extents.remove(&prev_start);
            merged_start = prev_start;
            merged_len += prev_len;
        }

        let merged_end = merged_start + merged_len;
        if let Some(&next_len) = self.free_extents.get(&merged_end) {
            self.free_extents.remove(&merged_end);
            merged_len += next_len;
        }

        self.free_extents.insert(merged_start, merged_len);
    }

    pub fn sweep_unmarked(
        &mut self,
        stw: &StwGuard<'_>,
        va: &HeapVaLayout,
        cards: &CardTable,
    ) -> (usize, usize) {
        let mut to_free: Vec<(usize, usize)> = Vec::new();
        let mut live_bytes = 0usize;

        for entry in self.objects.values() {
            if entry.marked {
                live_bytes += entry.obj_size;
            } else {
                to_free.push((entry.start, entry.mapped_len));
            }
        }

        let freed = to_free.len();
        for (start, mapped_len) in to_free {
            self.objects.remove(&start);
            cards.clean_range(stw, start, start + mapped_len);
            self.release_extent(start, mapped_len, va);
        }
        self.backing
            .reclaim_empty_chunks(va, &mut self.free_extents);

        self.live_bytes_after_major = live_bytes;
        self.bytes_allocated_since_major = 0;
        (freed, live_bytes)
    }
}
