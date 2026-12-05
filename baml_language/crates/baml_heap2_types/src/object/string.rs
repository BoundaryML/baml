use std::{
    alloc::Layout,
    cmp::Ordering as CmpOrdering,
    fmt,
    hash::{Hash, Hasher},
    ops::Deref,
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};

use ptr_meta::Pointee;

use crate::{ObjectHeader, ObjectLayout, ThinArc};

/// Computes a non-zero 32-bit FNV-1a hash (maps `0` -> `1` so `0` always means unset).
#[inline]
pub const fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

/// If zero, the hash is considered unset and will be provided on first use
#[repr(transparent)]
pub struct StringHash(AtomicU32);

impl StringHash {
    pub const fn new(hash: u32) -> Self {
        Self(AtomicU32::new(hash))
    }

    pub const fn zero() -> Self {
        Self(AtomicU32::new(0))
    }

    #[inline]
    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn set(&self, hash: u32) {
        self.0.store(hash, Ordering::Relaxed);
    }
}

/// A string short enough to hold its text itself.
#[repr(C, align(16))]
pub struct SmolStringObject {
    pub(crate) header: ObjectHeader,
    /// How many bytes of `text` are the string.
    pub len: u8,
    pub text: [u8; 29],
}
const _: () =
    assert!(::core::mem::size_of::<SmolStringObject>() == ::core::mem::size_of::<StringObject>());

impl SmolStringObject {
    pub const MAX_LEN: usize = 29;

    /// Constructs a [`SmolStringObject`] in a `const` context.
    ///
    /// Panics if `bytes.len() > Self::MAX_LEN`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "asserted bytes.len() <= MAX_LEN (29) fits in u8"
    )]
    pub const fn new_static(bytes: &[u8]) -> Self {
        assert!(bytes.len() <= Self::MAX_LEN);
        let mut text = [0u8; Self::MAX_LEN];
        let mut i = 0;
        while i < bytes.len() {
            text[i] = bytes[i];
            i += 1;
        }
        Self {
            header: ObjectHeader::new(ObjectLayout::SmolString),
            len: bytes.len() as u8,
            text,
        }
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.text[..usize::from(self.len)]
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).expect("SmolStringObject contains valid UTF-8")
    }
}

#[repr(C, align(16))]
pub struct StringObject {
    pub(crate) header: ObjectHeader,
    pub hash: StringHash,
    pub byte_len: u64,
    pub char_len: u64,
    pub text: Option<SharedStr>,
}

impl StringObject {
    pub fn new(text: SharedStr) -> Self {
        let byte_len = text.byte_len() as u64;
        let char_len = text.char_len() as u64;
        let hash = StringHash::new(fnv1a_32(text.as_bytes()));
        Self {
            header: ObjectHeader::new(ObjectLayout::String),
            hash,
            byte_len,
            char_len,
            text: Some(text),
        }
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        self.text.as_deref().unwrap_or("")
    }
}

#[repr(C, align(16))]
pub struct StringSliceObject {
    pub(crate) header: ObjectHeader,
    pub hash: StringHash,
    pub byte_len: u32,
    pub char_len: u32,
    pub text: Option<SharedStr>,
    pub offset: u32,
}

impl StringSliceObject {
    pub const fn new(text: SharedStr, offset: u32, byte_len: u32, char_len: u32) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::StringSlice),
            hash: StringHash::zero(),
            byte_len,
            char_len,
            text: Some(text),
            offset,
        }
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        match &self.text {
            Some(text) => {
                let start = self.offset as usize;
                let end = start + self.byte_len as usize;
                &text[start..end]
            }
            None => "",
        }
    }
}

/// Immutable after creation.
#[derive(Clone)]
#[repr(transparent)]
pub struct SharedStr(ThinArc<SharedStrInner>);
impl SharedStr {
    /// How many references there are, for a test to see one released.
    #[cfg(test)]
    pub(crate) fn strong_count(&self) -> u64 {
        self.0.strong_count()
    }

    pub fn byte_len(&self) -> usize {
        self.0.text.len()
    }

    pub fn char_len(&self) -> usize {
        usize::try_from(self.0.char_len)
            .unwrap_or_else(|_| unreachable!("a string has no more characters than bytes"))
    }
}

impl Deref for SharedStr {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0.text
    }
}

impl fmt::Debug for SharedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl fmt::Display for SharedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl PartialEq for SharedStr {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}
impl Eq for SharedStr {}

impl PartialOrd for SharedStr {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}
impl Ord for SharedStr {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        (**self).cmp(&**other)
    }
}

impl Hash for SharedStr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl From<&str> for SharedStr {
    #[expect(unsafe_code)]
    fn from(text: &str) -> Self {
        let char_len = text.chars().count() as u64;
        // What `repr(C)` gives a `SharedStrInner`: the count of characters,
        // the text after it, then padding up to the alignment of the count.
        let (layout, _) = Layout::new::<u64>()
            .extend(Layout::for_value(text))
            .expect("an allocation is at most `isize::MAX` bytes");
        // SAFETY: the layout is that of a `SharedStrInner` whose text is as
        // long as `text`, and both of its fields are written.
        Self(unsafe {
            ThinArc::new_with(
                text.len(),
                layout.pad_to_align(),
                |uninit: *mut SharedStrInner| {
                    (&raw mut (*uninit).char_len).write(char_len);
                    ptr::copy_nonoverlapping(
                        text.as_ptr(),
                        (&raw mut (*uninit).text).cast::<u8>(),
                        text.len(),
                    );
                },
            )
        })
    }
}

#[derive(Pointee)]
#[repr(C)]
struct SharedStrInner {
    char_len: u64,
    text: str,
}
