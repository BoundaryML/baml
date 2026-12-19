use std::sync::atomic::{AtomicU64, Ordering};

use bex_vm_types::{FORWARDED, HEADER_FLAGS, InstanceRef, OBJECT_BODY, Object};

#[derive(Clone, Copy)]
pub(crate) enum CellBody {
    Instance(InstanceRef),
    Object(*mut Object),
}

impl CellBody {
    pub(crate) unsafe fn at(cell: *mut AtomicU64) -> Self {
        let header = unsafe { &*cell }.load(Ordering::Relaxed);
        if header & OBJECT_BODY != 0 {
            Self::Object(cell.cast())
        } else {
            Self::Instance(unsafe { InstanceRef::from_cell(cell) })
        }
    }
}

pub(crate) unsafe fn is_forwarded(cell: *mut AtomicU64) -> bool {
    unsafe { &*cell }.load(Ordering::Relaxed) & FORWARDED != 0
}

pub(crate) unsafe fn forward_to(cell: *mut AtomicU64, to: *mut AtomicU64) {
    let header = unsafe { &*cell };
    let kind = header.load(Ordering::Relaxed) & OBJECT_BODY;
    header.store(
        to.expose_provenance() as u64 | FORWARDED | kind,
        Ordering::Relaxed,
    );
}

pub(crate) unsafe fn forwarding_address(cell: *mut AtomicU64) -> (*mut AtomicU64, bool) {
    let header = unsafe { &*cell }.load(Ordering::Relaxed);
    debug_assert!(header & FORWARDED != 0, "{cell:?} was not forwarded");
    let addr = usize::try_from(header & !HEADER_FLAGS).expect("an address fits a usize");
    let to = std::ptr::with_exposed_provenance_mut(addr);
    (to, header & OBJECT_BODY != 0)
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Cursor {
    chunk: usize,
    offset: usize,
}

impl Cursor {
    pub(crate) fn advance(&mut self, words: usize) {
        self.offset += words;
    }
}

pub(crate) unsafe fn write_object_cell(cell: *mut AtomicU64, object: Object) -> *mut Object {
    let body = cell.cast::<Object>();
    unsafe { body.write(object) };
    body
}

pub(crate) const CHUNK_WORDS: usize = 32 * 1024;

const _: () = assert!(
    align_of::<AtomicU64>() == align_of::<u64>(),
    "a zeroed `u64` buffer must be a valid `AtomicU64` buffer"
);

#[derive(Default)]
pub(crate) struct CellSpace {
    chunks: Vec<Box<[AtomicU64]>>,
    used: usize,
}

impl CellSpace {
    pub(crate) fn carve(&mut self, words: usize) -> *mut AtomicU64 {
        let fits = self
            .chunks
            .last()
            .is_some_and(|chunk| chunk.len() - self.used >= words);
        if !fits {
            self.chunks.push(zeroed_chunk(words.max(CHUNK_WORDS)));
            self.used = 0;
        }
        let chunk = self.chunks.last().expect("a chunk was just ensured");
        let start = chunk[self.used..].as_ptr().cast_mut();
        self.used += words;
        start
    }

    pub(crate) fn position(&self, word: *const AtomicU64) -> Option<(usize, usize)> {
        self.chunks.iter().enumerate().find_map(|(index, chunk)| {
            let offset = word.addr().checked_sub(chunk.as_ptr().addr())? / size_of::<u64>();
            (offset < chunk.len()).then_some((index, offset))
        })
    }

    pub(crate) fn contains(&self, word: *const AtomicU64) -> bool {
        self.position(word).is_some()
    }

    pub(crate) fn next_cell(&self, cursor: &mut Cursor) -> Option<*mut AtomicU64> {
        loop {
            let chunk = self.chunks.get(cursor.chunk)?;
            let last = cursor.chunk + 1 == self.chunks.len();
            let end = if last { self.used } else { chunk.len() };
            while cursor.offset < end {
                if chunk[cursor.offset].load(Ordering::Relaxed) != 0 {
                    return Some(chunk[cursor.offset..].as_ptr().cast_mut());
                }
                cursor.offset += 1;
            }
            if last {
                return None;
            }
            cursor.chunk += 1;
            cursor.offset = 0;
        }
    }

    pub(crate) fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    pub(crate) fn for_each_cell(&self, mut visit: impl FnMut(*mut AtomicU64) -> usize) {
        for chunk in &self.chunks {
            let mut offset = 0;
            while offset < chunk.len() {
                if chunk[offset].load(Ordering::Relaxed) == 0 {
                    offset += 1;
                    continue;
                }
                offset += visit(chunk[offset..].as_ptr().cast_mut());
            }
        }
    }

    pub(crate) fn used_words(&self) -> usize {
        let full: usize = self
            .chunks
            .iter()
            .rev()
            .skip(1)
            .map(|chunk| chunk.len())
            .sum();
        full + self.used
    }

    #[cfg(feature = "gc_profiling")]
    pub(crate) fn capacity_words(&self) -> usize {
        self.chunks.iter().map(|chunk| chunk.len()).sum()
    }

    #[cfg(test)]
    pub(crate) fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub(crate) fn clear(&mut self) {
        self.chunks.clear();
        self.used = 0;
    }
}

fn zeroed_chunk(words: usize) -> Box<[AtomicU64]> {
    let raw = Box::into_raw(vec![0u64; words].into_boxed_slice());
    #[allow(unsafe_code)]
    unsafe {
        Box::from_raw(raw as *mut [AtomicU64])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_visited_in_order_across_chunks() {
        let mut space = CellSpace::default();
        let small = space.carve(3);
        let large = space.carve(CHUNK_WORDS + 1);
        let after = space.carve(2);
        for cell in [small, large, after] {
            #[allow(unsafe_code)]
            unsafe { &*cell }.store(1, Ordering::Relaxed);
        }
        let sizes = [(small, 3), (large, CHUNK_WORDS + 1), (after, 2)];
        let mut visited = Vec::new();
        space.for_each_cell(|cell| {
            let (_, words) = sizes.iter().find(|(start, _)| *start == cell).unwrap();
            visited.push(cell);
            *words
        });
        assert_eq!(visited, vec![small, large, after]);
        assert!(space.position(small) < space.position(after));
        assert!(space.contains(large));

        space.clear();
        assert!(!space.contains(small));
    }
}
