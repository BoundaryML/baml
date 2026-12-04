use std::{alloc::Layout, ops::Deref, ptr, sync::atomic::AtomicU32};

use ptr_meta::Pointee;

use crate::{ObjectHeader, ThinArc};

/// If zero, the hash is considered unset and will be provided on first use
#[repr(transparent)]
pub struct StringHash(AtomicU32);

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

#[repr(C, align(16))]
pub struct StringObject {
    pub(crate) header: ObjectHeader,
    pub hash: StringHash,
    pub byte_len: u64,
    pub char_len: u64,
    pub text: Option<SharedStr>,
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
