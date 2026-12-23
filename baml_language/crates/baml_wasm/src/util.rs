//! Small internal utilities (checked integer narrowing, compact bitsets, LEB128).

pub(crate) fn to_u32(v: usize) -> u32 {
    u32::try_from(v).expect("index fits in u32")
}

/// A dense bit set backed by `u64` words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BitSet {
    words: Vec<u64>,
}

impl BitSet {
    pub(crate) fn new(bits: usize) -> Self {
        Self {
            words: vec![0; bits.div_ceil(64)],
        }
    }

    #[inline]
    pub(crate) fn contains(&self, bit: usize) -> bool {
        let w = bit / 64;
        w < self.words.len() && (self.words[w] & (1u64 << (bit % 64))) != 0
    }

    #[inline]
    pub(crate) fn insert(&mut self, bit: usize) -> bool {
        let w = bit / 64;
        let mask = 1u64 << (bit % 64);
        let old = self.words[w];
        self.words[w] = old | mask;
        (old & mask) == 0
    }

    #[inline]
    pub(crate) fn remove(&mut self, bit: usize) {
        let w = bit / 64;
        if w < self.words.len() {
            self.words[w] &= !(1u64 << (bit % 64));
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub(crate) fn clear(&mut self) {
        self.words.fill(0);
    }

    /// `self |= other`. Returns `true` if `self` changed.
    pub(crate) fn union_with(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (a, &b) in self.words.iter_mut().zip(&other.words) {
            let next = *a | b;
            if next != *a {
                *a = next;
                changed = true;
            }
        }
        changed
    }

    /// `self &= other`. Returns `true` if `self` changed.
    pub(crate) fn intersect_with(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (a, &b) in self.words.iter_mut().zip(&other.words) {
            let next = *a & b;
            if next != *a {
                *a = next;
                changed = true;
            }
        }
        changed
    }

    /// `self |= (other & !sub)`. Returns `true` if `self` changed.
    pub(crate) fn union_diff(&mut self, other: &Self, sub: &Self) -> bool {
        let mut changed = false;
        for ((a, &b), &c) in self.words.iter_mut().zip(&other.words).zip(&sub.words) {
            let next = *a | (b & !c);
            if next != *a {
                *a = next;
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.words
            .iter()
            .enumerate()
            .flat_map(|(w_idx, &word)| BitWordIter {
                base: w_idx * 64,
                word,
            })
    }
}

struct BitWordIter {
    base: usize,
    word: u64,
}

impl Iterator for BitWordIter {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.word == 0 {
            return None;
        }
        let tz = self.word.trailing_zeros() as usize;
        self.word &= self.word - 1;
        Some(self.base + tz)
    }
}

/// Writes an unsigned LEB128 integer to `out`.
pub(crate) fn write_uleb128(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = u8::try_from(val & 0x7F).unwrap_or(0);
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

/// Writes a fixed 5-byte padded unsigned LEB128 `u32` (required by `wasm-ld`
/// for relocatable `R_WASM_*_LEB` immediates).
pub(crate) fn write_uleb128_5(out: &mut Vec<u8>, mut val: u32) {
    for i in 0..5 {
        let mut byte = u8::try_from(val & 0x7F).unwrap_or(0);
        val >>= 7;
        if i < 4 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

/// Writes a signed LEB128 `i32` to `out`.
pub(crate) fn write_sleb128(out: &mut Vec<u8>, mut val: i32) {
    loop {
        let byte = u8::try_from(val & 0x7F).unwrap_or(0);
        val >>= 7;
        let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            break;
        }
    }
}

/// Writes a fixed 5-byte padded signed LEB128 `i32` (required by `wasm-ld`
/// for relocatable `R_WASM_*_SLEB` immediates).
pub(crate) fn write_sleb128_5(out: &mut Vec<u8>, mut val: i32) {
    for i in 0..5 {
        let mut byte = u8::try_from(val & 0x7F).unwrap_or(0);
        val >>= 7;
        if i < 4 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}
