use std::{
    alloc::Layout,
    ops::Deref,
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};

use ptr_meta::Pointee;

use crate::{ObjectHeader, ObjectLayout, ThinArc};

/// If zero, the hash is considered unset and will be provided on first use
#[repr(transparent)]
pub struct StringHash(AtomicU32);

impl StringHash {
    pub const fn new(hash: u32) -> Self {
        Self(AtomicU32::new(hash))
    }

    pub const fn zero() -> Self {
        Self::new(0)
    }

    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set(&self, hash: u32) {
        self.0.store(hash, Ordering::Relaxed);
    }
}

/// A string short enough to hold its text itself.
#[repr(C, align(16))]
pub struct SmallStringObject {
    pub(crate) header: ObjectHeader,
    /// How many bytes of `text` are the string.
    pub len: u8,
    pub text: [u8; 29],
}
const _: () =
    assert!(::core::mem::size_of::<SmallStringObject>() == ::core::mem::size_of::<StringObject>());

impl SmallStringObject {
    pub const MAX_LEN: usize = 29;

    pub fn new(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let len = u8::try_from(bytes.len()).ok()?;
        if bytes.len() > Self::MAX_LEN {
            return None;
        }
        let mut buf = [0u8; Self::MAX_LEN];
        buf[..bytes.len()].copy_from_slice(bytes);
        Some(Self {
            header: ObjectHeader::new(ObjectLayout::SmallString),
            len,
            text: buf,
        })
    }
}

#[derive(crate::Bake)]
#[bake(object_layout = String)]
#[repr(C, align(16))]
pub struct StringObject {
    pub(crate) header: ObjectHeader,
    pub hash: StringHash,
    pub byte_len: u64,
    pub char_len: u64,
    pub text: Option<SharedStr>,
}

impl StringObject {
    pub const fn new(
        hash: StringHash,
        byte_len: u64,
        char_len: u64,
        text: Option<SharedStr>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::String),
            hash,
            byte_len,
            char_len,
            text,
        }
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
    pub const fn new(
        hash: StringHash,
        byte_len: u32,
        char_len: u32,
        text: Option<SharedStr>,
        offset: u32,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::StringSlice),
            hash,
            byte_len,
            char_len,
            text,
            offset,
        }
    }
}

/// Immutable after creation.
#[derive(Clone)]
#[repr(transparent)]
pub struct SharedStr(ThinArc<SharedStrInner>);
impl SharedStr {
    #[cfg(test)]
    pub(crate) fn strong_count(&self) -> u64 {
        self.0.strong_count()
    }

    /// Returns `true` if there are no other `SharedStr` references to the same backing.
    #[inline]
    pub fn is_unique(&self) -> bool {
        self.0.is_unique()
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
