use std::{
    borrow::Borrow,
    cell::Cell,
    fmt,
    hash::{Hash, Hasher},
    ops::{Deref, Range},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const INLINE_CAPACITY: usize = 54;

pub(crate) const SLICE_ASCII_PREFIX_UNKNOWN: u32 = u32::MAX;

pub enum BexStr {
    Inline {
        byte_len: u8,
        data: [u8; INLINE_CAPACITY],
    },
    Flat(Arc<FlatStr>),
    Slice {
        parent: Arc<FlatStr>,
        offset: u64,
        byte_len: u64,
        char_len: u64,
        ascii_prefix_len: u32,
        hash: [AtomicU64; 2],
    },
    Concat(Arc<ConcatNode>),
}

pub struct FlatStr {
    pub(crate) hash: [AtomicU64; 2],
    pub(crate) char_len: u64,
    pub(crate) ascii_prefix_len: u64,
    pub(crate) data: Box<[u8]>,
}

pub struct ConcatNode {
    pub(crate) total_byte_len: u64,
    pub(crate) total_char_len: u64,
    pub(crate) total_ascii_prefix_len: u64,
    pub(crate) state: Mutex<ConcatState>,
}

pub(crate) enum ConcatState {
    Deferred {
        left: BexStr,
        right: BexStr,
    },
    Flattened(Arc<FlatStr>),
    Released,
}

thread_local! {
    static MATERIALIZED_BYTES: Cell<usize> = const { Cell::new(0) };
}

fn record_materialized(bytes: usize) {
    if bytes != 0 {
        MATERIALIZED_BYTES.with(|count| count.set(count.get().saturating_add(bytes)));
    }
}

#[inline]
pub fn take_materialized_bytes() -> usize {
    MATERIALIZED_BYTES.with(|bytes| {
        if bytes.get() == 0 {
            0
        } else {
            bytes.replace(0)
        }
    })
}

const FLAT_OVERHEAD: usize = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<FlatStr>();

const CONCAT_OVERHEAD: usize = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<ConcatNode>();

const _: () = assert!(
    std::mem::size_of::<BexStr>() == 56,
    "BexStr size changed — expected exactly 56 bytes"
);

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<BexStr>();
};

impl BexStr {
    pub fn empty() -> BexStr {
        BexStr::Inline {
            byte_len: 0,
            data: [0; INLINE_CAPACITY],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.byte_len() == 0
    }

    pub fn retained_heap_bytes(&self) -> Option<usize> {
        match self {
            Self::Inline { .. } => Some(0),
            Self::Flat(flat) | Self::Slice { parent: flat, .. } => {
                FLAT_OVERHEAD.checked_add(flat.data.len())
            }
            Self::Concat(node) => CONCAT_OVERHEAD
                .checked_add(FLAT_OVERHEAD)?
                .checked_add(node.flatten().data.len()),
        }
    }

    pub fn unshared_heap_bytes(&self) -> usize {
        match self {
            Self::Inline { .. } => 0,
            Self::Flat(flat) => FLAT_OVERHEAD.saturating_add(flat.data.len()),
            Self::Slice { byte_len, .. } => usize::try_from(*byte_len).unwrap_or(usize::MAX),
            Self::Concat(_) => CONCAT_OVERHEAD,
        }
    }

    pub fn shared_heap_bytes(&self) -> usize {
        match self {
            Self::Inline { .. } => 0,
            Self::Flat(flat) | Self::Slice { parent: flat, .. } => FLAT_OVERHEAD
                .saturating_add(flat.data.len())
                .div_ceil(Arc::strong_count(flat)),
            Self::Concat(node) => CONCAT_OVERHEAD
                .saturating_add(usize::try_from(node.total_byte_len).unwrap_or(usize::MAX))
                .div_ceil(Arc::strong_count(node)),
        }
    }

    pub fn byte_len(&self) -> usize {
        match self {
            BexStr::Inline { byte_len, .. } => *byte_len as usize,
            BexStr::Flat(f) => f.data.len(),
            BexStr::Slice { byte_len, .. } => *byte_len as usize,
            BexStr::Concat(c) => c.total_byte_len as usize,
        }
    }

    pub fn char_len(&self) -> usize {
        match self {
            BexStr::Inline { byte_len, data } => bytecount::num_chars(&data[..*byte_len as usize]),
            BexStr::Flat(f) => f.char_len as usize,
            BexStr::Slice { char_len, .. } => *char_len as usize,
            BexStr::Concat(c) => c.total_char_len as usize,
        }
    }

    pub fn ascii_prefix_len(&self) -> usize {
        match self {
            BexStr::Inline { byte_len, data } => ascii_prefix_len(&data[..*byte_len as usize]),
            BexStr::Flat(f) => f.ascii_prefix_len as usize,
            BexStr::Slice {
                ascii_prefix_len: SLICE_ASCII_PREFIX_UNKNOWN,
                ..
            } => ascii_prefix_len(self.as_bytes()),
            BexStr::Slice {
                ascii_prefix_len, ..
            } => *ascii_prefix_len as usize,
            BexStr::Concat(c) => c.total_ascii_prefix_len as usize,
        }
    }

    fn ascii_prefix_and_char_len(&self) -> (usize, usize) {
        match self {
            BexStr::Inline { byte_len, data } => {
                ascii_prefix_and_char_len(&data[..*byte_len as usize])
            }
            _ => (self.ascii_prefix_len(), self.char_len()),
        }
    }

    pub fn is_ascii(&self) -> bool {
        self.ascii_prefix_len() == self.byte_len()
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            BexStr::Inline { byte_len, data } => &data[..*byte_len as usize],
            BexStr::Flat(f) => &f.data,
            BexStr::Slice {
                parent,
                offset,
                byte_len,
                ..
            } => {
                let o = *offset as usize;
                let l = *byte_len as usize;
                &parent.data[o..o + l]
            }
            BexStr::Concat(c) => {
                let flat = c.flatten();
                #[allow(unsafe_code)]
                unsafe {
                    let ptr = flat.data.as_ptr();
                    let len = flat.data.len();
                    std::slice::from_raw_parts(ptr, len)
                }
            }
        }
    }

    pub fn content_hash(&self) -> u128 {
        match self {
            Self::Inline { byte_len, data } => {
                xxhash_rust::xxh3::xxh3_128(&data[..*byte_len as usize])
            }
            Self::Flat(flat) => cached_hash(&flat.hash, &flat.data),
            Self::Slice { hash, .. } => cached_hash(hash, self.as_bytes()),
            Self::Concat(node) => {
                let flat = node.flatten();
                cached_hash(&flat.hash, &flat.data)
            }
        }
    }

    pub fn as_str(&self) -> &str {
        #[allow(unsafe_code)]
        unsafe {
            std::str::from_utf8_unchecked(self.as_bytes())
        }
    }

    pub fn byte_slice(&self, range: Range<usize>) -> BexStr {
        let Range { start, end } = range;
        debug_assert!(start <= end);
        debug_assert!(end <= self.byte_len());
        let slice_len = end - start;

        if slice_len == 0 {
            return BexStr::empty();
        }

        if slice_len <= INLINE_CAPACITY {
            let bytes = &self.as_bytes()[start..end];
            let mut data = [0u8; INLINE_CAPACITY];
            data[..slice_len].copy_from_slice(bytes);
            return BexStr::Inline {
                byte_len: slice_len as u8,
                data,
            };
        }

        let bytes = &self.as_bytes()[start..end];
        let outer_prefix = self.ascii_prefix_len();
        let (prefix, char_len) = if start < outer_prefix {
            let prefix = (outer_prefix - start).min(slice_len);
            (prefix, prefix + bytecount::num_chars(&bytes[prefix..]))
        } else {
            ascii_prefix_and_char_len(bytes)
        };
        let ascii_prefix_len = u32::try_from(prefix)
            .ok()
            .filter(|&p| p != SLICE_ASCII_PREFIX_UNKNOWN)
            .unwrap_or(SLICE_ASCII_PREFIX_UNKNOWN);
        let (parent, offset) = match self {
            BexStr::Inline { .. } => {
                unreachable!("Inline string cannot produce a Slice longer than INLINE_CAPACITY");
            }
            BexStr::Flat(f) => (f.clone(), start as u64),
            BexStr::Slice { parent, offset, .. } => (parent.clone(), *offset + start as u64),
            BexStr::Concat(c) => (c.flatten(), start as u64),
        };
        BexStr::Slice {
            parent,
            offset,
            byte_len: slice_len as u64,
            char_len: char_len as u64,
            ascii_prefix_len,
            hash: [const { AtomicU64::new(0) }; 2],
        }
    }

    pub fn char_to_byte(&self, n: usize) -> usize {
        self.char_to_byte_from((0, 0), n)
    }

    pub fn byte_to_char(&self, b: usize) -> usize {
        self.byte_to_char_from((0, 0), b)
    }

    fn char_to_byte_from(&self, known: (usize, usize), n: usize) -> usize {
        if let BexStr::Inline { byte_len, data } = self {
            let bytes = &data[..*byte_len as usize];
            return known.1 + scan_char_to_byte(&bytes[known.1..], n - known.0);
        }
        let prefix = self.ascii_prefix_len();
        if n <= prefix {
            return n;
        }
        if n >= self.char_len() {
            return self.byte_len();
        }
        let (char_idx, byte_idx) = if known.0 > prefix {
            known
        } else {
            (prefix, prefix)
        };
        debug_assert!(char_idx <= n);
        byte_idx + scan_char_to_byte(&self.as_bytes()[byte_idx..], n - char_idx)
    }

    fn byte_to_char_from(&self, known: (usize, usize), b: usize) -> usize {
        if let BexStr::Inline { byte_len, data } = self {
            let bytes = &data[..*byte_len as usize];
            return known.1 + bytecount::num_chars(&bytes[known.0..b.min(bytes.len())]);
        }
        let prefix = self.ascii_prefix_len();
        if b <= prefix {
            return b;
        }
        if b >= self.byte_len() {
            return self.char_len();
        }
        let (byte_idx, char_idx) = if known.0 > prefix {
            known
        } else {
            (prefix, prefix)
        };
        debug_assert!(byte_idx <= b);
        char_idx + bytecount::num_chars(&self.as_bytes()[byte_idx..b])
    }

    pub fn char_at(&self, n: usize) -> Option<char> {
        let b = self.char_to_byte(n);
        self.as_str()[b..].chars().next()
    }

    pub fn char_slice(&self, range: Range<usize>) -> BexStr {
        let byte_start = self.char_to_byte(range.start);
        let end = range.end.max(range.start);
        let byte_end = if end - range.start == 1 && byte_start < self.byte_len() {
            byte_start + utf8_char_width(self.as_bytes()[byte_start])
        } else {
            self.char_to_byte_from((range.start, byte_start), end)
        };
        self.byte_slice(byte_start..byte_end)
    }

    pub fn char_find(&self, needle: &str) -> Option<usize> {
        self.char_find_from(needle, 0)
    }

    pub fn char_find_from(&self, needle: &str, start: usize) -> Option<usize> {
        if start > self.char_len() {
            return None;
        }
        let byte_start = self.char_to_byte(start);
        let relative = self.as_str()[byte_start..].find(needle)?;
        Some(self.byte_to_char_from((byte_start, start), byte_start + relative))
    }

    pub fn char_rfind(&self, needle: &str) -> Option<usize> {
        let byte_idx = self.as_str().rfind(needle)?;
        Some(self.byte_to_char(byte_idx))
    }

    pub fn repeat(&self, n: usize) -> BexStr {
        BexStr::from(self.as_str().repeat(n))
    }

    pub fn concat(left: BexStr, right: BexStr) -> BexStr {
        if left.is_empty() {
            return right;
        }
        if right.is_empty() {
            return left;
        }
        let total_byte_len = left.byte_len() + right.byte_len();

        if total_byte_len <= INLINE_CAPACITY {
            let mut data = [0u8; INLINE_CAPACITY];
            let left_bytes = left.as_bytes();
            let right_bytes = right.as_bytes();
            data[..left_bytes.len()].copy_from_slice(left_bytes);
            data[left_bytes.len()..total_byte_len].copy_from_slice(right_bytes);
            return BexStr::Inline {
                byte_len: total_byte_len as u8,
                data,
            };
        }

        let (left_prefix, left_chars) = left.ascii_prefix_and_char_len();
        let (right_prefix, right_chars) = right.ascii_prefix_and_char_len();
        let total_char_len = (left_chars + right_chars) as u64;
        let total_ascii_prefix_len = if left_prefix == left.byte_len() {
            left.byte_len() + right_prefix
        } else {
            left_prefix
        } as u64;
        BexStr::Concat(Arc::new(ConcatNode {
            total_byte_len: total_byte_len as u64,
            total_char_len,
            total_ascii_prefix_len,
            state: Mutex::new(ConcatState::Deferred { left, right }),
        }))
    }

    pub fn concat_many(parts: &[&BexStr]) -> BexStr {
        let mut result = BexStr::empty();
        let mut copied_bytes = 0_usize;
        let mut rest = parts;
        loop {
            let short = rest
                .iter()
                .take_while(|part| part.byte_len() <= CONCAT_MANY_COPY_LIMIT)
                .count();
            let (copied, after) = rest.split_at(short);
            let copy = copy_parts(copied);
            copied_bytes = copied_bytes.saturating_add(copy.unshared_heap_bytes());
            result = BexStr::concat(result, copy);
            let Some((long, after)) = after.split_first() else {
                break;
            };
            result = BexStr::concat(result, (*long).clone());
            rest = after;
        }
        if matches!(result, BexStr::Concat(_)) {
            record_materialized(copied_bytes);
        }
        result
    }

    fn ptr_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (BexStr::Flat(a), BexStr::Flat(b)) => Arc::ptr_eq(a, b),
            (
                BexStr::Slice {
                    parent: a,
                    offset: ao,
                    byte_len: al,
                    ..
                },
                BexStr::Slice {
                    parent: b,
                    offset: bo,
                    byte_len: bl,
                    ..
                },
            ) => Arc::ptr_eq(a, b) && ao == bo && al == bl,
            (BexStr::Concat(a), BexStr::Concat(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn try_get_hash(&self) -> Option<u128> {
        match self {
            BexStr::Inline { .. } => None,
            BexStr::Flat(f) => read_hash(&f.hash),
            BexStr::Slice { hash, .. } => read_hash(hash),
            BexStr::Concat(c) => {
                let guard = c.state.lock().unwrap();
                match &*guard {
                    ConcatState::Flattened(f) => read_hash(&f.hash),
                    ConcatState::Deferred { .. } | ConcatState::Released => None,
                }
            }
        }
    }
}

pub(crate) const CONCAT_MANY_COPY_LIMIT: usize = 1024;

fn copy_parts(parts: &[&BexStr]) -> BexStr {
    let byte_len: usize = parts.iter().map(|part| part.byte_len()).sum();
    if byte_len <= INLINE_CAPACITY {
        let mut data = [0u8; INLINE_CAPACITY];
        let mut at = 0;
        for part in parts {
            let bytes = part.as_bytes();
            data[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        }
        return BexStr::Inline {
            byte_len: byte_len as u8,
            data,
        };
    }
    let mut bytes = Vec::with_capacity(byte_len);
    for part in parts {
        bytes.extend_from_slice(part.as_bytes());
    }
    BexStr::Flat(Arc::new(FlatStr::new(bytes.into_boxed_slice())))
}

impl FlatStr {
    fn new(data: Box<[u8]>) -> FlatStr {
        let (prefix, char_len) = ascii_prefix_and_char_len(&data);
        FlatStr::from_parts(data, char_len as u64, prefix as u64)
    }

    fn from_parts(data: Box<[u8]>, char_len: u64, ascii_prefix_len: u64) -> FlatStr {
        debug_assert_eq!(
            ascii_prefix_and_char_len(&data),
            (ascii_prefix_len as usize, char_len as usize)
        );
        FlatStr {
            hash: [const { AtomicU64::new(0) }; 2],
            char_len,
            ascii_prefix_len,
            data,
        }
    }
}

impl ConcatNode {
    pub(crate) fn flatten(&self) -> Arc<FlatStr> {
        let mut guard = self.state.lock().unwrap();
        match &*guard {
            ConcatState::Flattened(f) => return f.clone(),
            ConcatState::Deferred { .. } => {}
            ConcatState::Released => unreachable!("a released ConcatNode is never shared"),
        }

        let ConcatState::Deferred { left, right } =
            std::mem::replace(&mut *guard, ConcatState::Released)
        else {
            unreachable!("checked above")
        };

        let mut buf = Vec::with_capacity(self.total_byte_len as usize);
        let mut stack: Vec<BexStr> = Vec::new();
        stack.push(right);
        stack.push(left);

        while let Some(node) = stack.pop() {
            match node {
                BexStr::Inline { byte_len, data } => {
                    buf.extend_from_slice(&data[..byte_len as usize]);
                }
                BexStr::Flat(f) => {
                    buf.extend_from_slice(&f.data);
                }
                BexStr::Slice {
                    parent,
                    offset,
                    byte_len,
                    ..
                } => {
                    let o = offset as usize;
                    let l = byte_len as usize;
                    buf.extend_from_slice(&parent.data[o..o + l]);
                }
                BexStr::Concat(c) => {
                    let inner_guard = c.state.lock().unwrap();
                    match &*inner_guard {
                        ConcatState::Flattened(f) => {
                            buf.extend_from_slice(&f.data);
                        }
                        ConcatState::Released => {
                            unreachable!("a released ConcatNode is never shared")
                        }
                        ConcatState::Deferred { left, right } => {
                            let left = left.clone();
                            let right = right.clone();
                            drop(inner_guard);
                            stack.push(right);
                            stack.push(left);
                        }
                    }
                }
            }
        }

        record_materialized(FLAT_OVERHEAD.saturating_add(buf.len()));
        let flat = Arc::new(FlatStr::from_parts(
            buf.into_boxed_slice(),
            self.total_char_len,
            self.total_ascii_prefix_len,
        ));
        *guard = ConcatState::Flattened(flat.clone());
        flat
    }
}

impl Drop for ConcatNode {
    fn drop(&mut self) {
        let state = match self.state.get_mut() {
            Ok(s) => std::mem::replace(s, ConcatState::Released),
            Err(_) => return,
        };
        let ConcatState::Deferred { left, right } = state else {
            return;
        };

        let mut stack: Vec<BexStr> = Vec::new();
        stack.push(left);
        stack.push(right);

        while let Some(node) = stack.pop() {
            if let BexStr::Concat(arc) = node
                && let Ok(mut owned) = Arc::try_unwrap(arc)
            {
                let inner = match owned.state.get_mut() {
                    Ok(s) => std::mem::replace(s, ConcatState::Released),
                    Err(_) => continue,
                };
                if let ConcatState::Deferred { left, right } = inner {
                    stack.push(left);
                    stack.push(right);
                }
            }
        }
    }
}

impl Clone for BexStr {
    fn clone(&self) -> Self {
        match self {
            BexStr::Inline { byte_len, data } => BexStr::Inline {
                byte_len: *byte_len,
                data: *data,
            },
            BexStr::Flat(f) => BexStr::Flat(f.clone()),
            BexStr::Slice {
                parent,
                offset,
                byte_len,
                char_len,
                ascii_prefix_len,
                hash,
            } => BexStr::Slice {
                parent: parent.clone(),
                offset: *offset,
                byte_len: *byte_len,
                char_len: *char_len,
                ascii_prefix_len: *ascii_prefix_len,
                hash: clone_hash(hash),
            },
            BexStr::Concat(c) => BexStr::Concat(c.clone()),
        }
    }
}

impl Deref for BexStr {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl Hash for BexStr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq for BexStr {
    fn eq(&self, other: &Self) -> bool {
        if self.byte_len() != other.byte_len() {
            return false;
        }
        if self.ptr_eq(other) {
            return true;
        }
        if let (Some(h1), Some(h2)) = (self.try_get_hash(), other.try_get_hash())
            && h1 != h2
        {
            return false;
        }
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for BexStr {}

impl PartialEq<str> for BexStr {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<BexStr> for str {
    fn eq(&self, other: &BexStr) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<String> for BexStr {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<BexStr> for String {
    fn eq(&self, other: &BexStr) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialOrd for BexStr {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BexStr {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl Borrow<str> for BexStr {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<String> for BexStr {
    fn from(s: String) -> Self {
        if s.len() <= INLINE_CAPACITY {
            let mut data = [0u8; INLINE_CAPACITY];
            data[..s.len()].copy_from_slice(s.as_bytes());
            BexStr::Inline {
                byte_len: s.len() as u8,
                data,
            }
        } else {
            BexStr::Flat(Arc::new(FlatStr::new(s.into_bytes().into_boxed_slice())))
        }
    }
}

impl From<&str> for BexStr {
    fn from(s: &str) -> Self {
        if s.len() <= INLINE_CAPACITY {
            let mut data = [0u8; INLINE_CAPACITY];
            data[..s.len()].copy_from_slice(s.as_bytes());
            BexStr::Inline {
                byte_len: s.len() as u8,
                data,
            }
        } else {
            BexStr::Flat(Arc::new(FlatStr::new(s.as_bytes().into())))
        }
    }
}

fn scan_char_to_byte(bytes: &[u8], n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let mut remaining = n;
    let mut i = 0;

    while i + 8 <= bytes.len() {
        let word = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
        let hi = word & 0x8080_8080_8080_8080;
        let lo = word & 0x4040_4040_4040_4040;
        let cont_mask = hi & !(lo << 1);
        let num_leading = 8 - (cont_mask >> 7).count_ones() as usize;

        if remaining <= num_leading {
            break;
        }
        remaining -= num_leading;
        i += 8;
    }

    while i < bytes.len() {
        if (bytes[i] & 0xC0) != 0x80 {
            if remaining == 0 {
                return i;
            }
            remaining -= 1;
        }
        i += 1;
    }
    bytes.len()
}

fn ascii_prefix_len(bytes: &[u8]) -> usize {
    const BLOCK: usize = 64;
    let mut i = 0;
    for block in bytes.as_chunks::<BLOCK>().0 {
        if block.iter().fold(0, |acc, &b| acc | b) >= 0x80 {
            break;
        }
        i += BLOCK;
    }
    const HIGH_BITS: u64 = 0x8080_8080_8080_8080;
    while i + 8 <= bytes.len() {
        let high = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap()) & HIGH_BITS;
        if high != 0 {
            return i + (high.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    bytes[i..]
        .iter()
        .position(|b| !b.is_ascii())
        .map_or(bytes.len(), |p| i + p)
}

fn ascii_prefix_and_char_len(bytes: &[u8]) -> (usize, usize) {
    let char_len = bytecount::num_chars(bytes);
    if char_len == bytes.len() {
        (char_len, char_len)
    } else {
        (ascii_prefix_len(bytes), char_len)
    }
}

fn utf8_char_width(lead: u8) -> usize {
    if lead < 0x80 {
        1
    } else if lead < 0xE0 {
        2
    } else if lead < 0xF0 {
        3
    } else {
        4
    }
}

impl fmt::Debug for BexStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

impl fmt::Display for BexStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

fn read_hash(cache: &[AtomicU64; 2]) -> Option<u128> {
    let high = cache[1].load(Ordering::Acquire);
    (high != 0).then(|| (u128::from(high) << 64) | u128::from(cache[0].load(Ordering::Relaxed)))
}

fn cached_hash(cache: &[AtomicU64; 2], bytes: &[u8]) -> u128 {
    if let Some(hash) = read_hash(cache) {
        return hash;
    }
    let hash = xxhash_rust::xxh3::xxh3_128(bytes);
    cache[0].store(hash as u64, Ordering::Relaxed);
    cache[1].store((hash >> 64) as u64, Ordering::Release);
    hash
}

fn clone_hash(cache: &[AtomicU64; 2]) -> [AtomicU64; 2] {
    let hash = read_hash(cache).unwrap_or(0);
    [
        AtomicU64::new(hash as u64),
        AtomicU64::new((hash >> 64) as u64),
    ]
}
