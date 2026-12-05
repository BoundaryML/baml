use std::ptr::NonNull;

use crate::{ObjectHeader, ObjectLayout, ThinArc};

/// Mutable but not resizable
#[repr(C, align(16))]
pub struct BytesObject {
    pub(crate) header: ObjectHeader,
    pub len: u64,
    pub text: Option<ThinArc<[u8]>>,
}

impl BytesObject {
    pub fn new(data: ThinArc<[u8]>) -> Self {
        let len = data.len() as u64;
        Self {
            header: ObjectHeader::new(ObjectLayout::Bytes),
            len,
            text: Some(data),
        }
    }

    pub const fn empty() -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Bytes),
            len: 0,
            text: None,
        }
    }

    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        self.text.as_deref().unwrap_or(&[])
    }

    /// Returns a mutable slice if this `BytesObject` uniquely owns its backing buffer.
    #[inline]
    pub fn as_mut_slice_unique(&mut self) -> Option<&mut [u8]> {
        match &mut self.text {
            Some(arc) => ThinArc::get_mut(arc),
            None => Some(&mut []),
        }
    }

    /// Returns a const pointer to byte 0 (or a dangling non-null pointer if empty).
    #[inline]
    pub fn data_ptr(&self) -> *const u8 {
        self.as_slice().as_ptr()
    }

    /// Returns a mutable pointer to byte 0 for synchronized in-place operations
    /// (such as when the caller holds the object lock on this `BytesObject`).
    ///
    /// # Safety
    ///
    /// The caller must ensure no concurrent unsynchronized readers or writers
    /// access the underlying bytes.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn data_ptr_mut(&self) -> *mut u8 {
        match &self.text {
            Some(arc) => arc.data_ptr().cast::<u8>(),
            None => NonNull::<u8>::dangling().as_ptr(),
        }
    }
}
