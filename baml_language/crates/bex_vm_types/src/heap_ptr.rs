#![allow(unsafe_code)]

use std::sync::atomic::{AtomicU64, Ordering};

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{OBJECT_BODY, Object};

static INSTANCE: Object = Object::Instance;

#[derive(Clone, Copy)]
pub struct HeapPtr {
    ptr: *mut Object,
    #[cfg(feature = "heap_debug")]
    epoch: u32,
}

unsafe impl Send for HeapPtr {}
unsafe impl Sync for HeapPtr {}

impl HeapPtr {
    #[cfg(not(feature = "heap_debug"))]
    #[inline]
    pub fn null() -> Self {
        Self {
            ptr: std::ptr::null_mut(),
        }
    }

    #[cfg(feature = "heap_debug")]
    #[inline]
    pub fn null() -> Self {
        Self {
            ptr: std::ptr::null_mut(),
            epoch: 0,
        }
    }

    #[cfg(not(feature = "heap_debug"))]
    #[inline]
    pub unsafe fn from_ptr(ptr: *mut Object) -> Self {
        Self { ptr }
    }

    #[cfg(feature = "heap_debug")]
    #[inline]
    pub unsafe fn from_ptr(ptr: *mut Object, epoch: u32) -> Self {
        Self { ptr, epoch }
    }

    #[inline]
    pub unsafe fn from_cell(cell: *mut AtomicU64) -> Self {
        Self {
            ptr: cell.cast(),
            #[cfg(feature = "heap_debug")]
            epoch: 0,
        }
    }

    #[inline]
    pub fn as_ptr(self) -> *mut Object {
        self.ptr
    }

    #[inline]
    pub fn is_instance(self) -> bool {
        !self.is_null() && unsafe { self.names_instance() }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    unsafe fn names_instance(self) -> bool {
        let header = unsafe { (*self.ptr.cast::<AtomicU64>()).load(Ordering::Relaxed) };
        header & OBJECT_BODY == 0
    }

    #[inline]
    pub fn cell(self) -> *mut AtomicU64 {
        debug_assert!(self.is_instance(), "{self:?} is not an instance");
        self.ptr.cast()
    }

    #[inline]
    pub fn cell_start(self) -> *mut AtomicU64 {
        self.ptr.cast()
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.ptr.is_null()
    }

    #[inline]
    pub unsafe fn get(self) -> &'static Object {
        if unsafe { self.names_instance() } {
            return &INSTANCE;
        }
        unsafe { &*self.ptr }
    }

    #[inline]
    pub unsafe fn get_mut(self) -> &'static mut Object {
        assert!(
            !self.is_instance(),
            "{self:?} is an instance; write it through `InstanceRef`"
        );
        unsafe { &mut *self.ptr }
    }

    #[cfg(feature = "heap_debug")]
    #[inline]
    pub fn epoch(self) -> u32 {
        self.epoch
    }
}

impl BorshSerialize for HeapPtr {
    fn serialize<W: std::io::Write>(&self, _writer: &mut W) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "HeapPtr is a runtime-only pointer and must not be serialized",
        ))
    }
}

impl BorshDeserialize for HeapPtr {
    fn deserialize_reader<R: std::io::Read>(_reader: &mut R) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "HeapPtr cannot be deserialized: runtime pointer leaked into serialized data",
        ))
    }
}

impl PartialEq for HeapPtr {
    fn eq(&self, other: &Self) -> bool {
        self.ptr == other.ptr
    }
}

impl Eq for HeapPtr {}

impl Default for HeapPtr {
    fn default() -> Self {
        Self::null()
    }
}

impl PartialOrd for HeapPtr {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapPtr {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.ptr as usize).cmp(&(other.ptr as usize))
    }
}

impl std::hash::Hash for HeapPtr {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.ptr.hash(state);
    }
}

impl std::fmt::Debug for HeapPtr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        #[cfg(feature = "heap_debug")]
        {
            write!(f, "HeapPtr({:p}@{})", self.ptr, self.epoch)
        }
        #[cfg(not(feature = "heap_debug"))]
        {
            write!(f, "HeapPtr({:p})", self.ptr)
        }
    }
}

impl std::fmt::Display for HeapPtr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:p}", self.ptr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialize_heap_ptr_errors() {
        let ptr = HeapPtr::null();
        let err = borsh::to_vec(&ptr).unwrap_err();
        assert!(err.to_string().contains("runtime-only"), "got: {err}");
    }

    #[test]
    fn deserialize_heap_ptr_errors() {
        let err = HeapPtr::try_from_slice(&[]).unwrap_err();
        assert!(err.to_string().contains("leaked"), "got: {err}");
    }
}
