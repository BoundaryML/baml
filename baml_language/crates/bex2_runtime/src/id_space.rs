//! Ranges of consecutive ids that are reserved, and released when unused.

/// Allocates ranges of ids, and reuses those that are released.
#[derive(Debug, Default)]
pub(crate) struct IdSpace {
    /// The first id that was never allocated, or was released from the end.
    pub(crate) next: u32,
    /// Sorted, non-overlapping reclaimed `(base, len)` ranges with `len > 0`.
    free: Vec<(u32, u32)>,
}

impl IdSpace {
    pub(crate) const fn new(next: u32) -> Self {
        Self {
            next,
            free: Vec::new(),
        }
    }

    pub(crate) fn alloc(&mut self, count: u32) -> Option<u32> {
        if count == 0 {
            return Some(self.next);
        }
        if let Some(base) = self.reuse(count) {
            return Some(base);
        }
        let base = self.next;
        self.next = base.checked_add(count)?;
        Some(base)
    }

    /// A range that was released.
    pub(crate) fn reuse(&mut self, count: u32) -> Option<u32> {
        let idx = self.free.iter().position(|&(_, len)| len >= count)?;
        let (base, len) = self.free[idx];
        if len == count {
            self.free.remove(idx);
        } else {
            self.free[idx] = (base + count, len - count);
        }
        Some(base)
    }

    pub(crate) fn release(&mut self, base: u32, count: u32) {
        if count == 0 {
            return;
        }
        let Some(end) = base.checked_add(count) else {
            return;
        };
        let pos = self.free.partition_point(|&(b, _)| b < base);
        self.free.insert(pos, (base, count));
        if pos + 1 < self.free.len() {
            let (nb, nlen) = self.free[pos + 1];
            if end == nb {
                self.free[pos].1 += nlen;
                self.free.remove(pos + 1);
            }
        }
        if pos > 0 {
            let (pb, plen) = self.free[pos - 1];
            let (cb, clen) = self.free[pos];
            if pb + plen == cb {
                self.free[pos - 1].1 = plen + clen;
                self.free.remove(pos);
            }
        }
        if let Some(&(lb, llen)) = self.free.last()
            && lb + llen == self.next
        {
            self.next = lb;
            self.free.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_space_coalesces_and_reclaims_ranges() {
        let mut space = IdSpace::new(10);
        let a = space.alloc(3).unwrap();
        let b = space.alloc(2).unwrap();
        let c = space.alloc(4).unwrap();
        assert_eq!((a, b, c), (10, 13, 15));
        // Release middle and tail; tail shrinks `next`, middle is reused cleanly.
        space.release(b, 2);
        space.release(c, 4);
        assert_eq!(space.next, 13);
        assert!(space.free.is_empty());
        // Release head while keeping a later live range.
        let d = space.alloc(5).unwrap();
        assert_eq!(d, 13);
        space.release(a, 3);
        assert_eq!(space.alloc(3), Some(10));
    }
}
