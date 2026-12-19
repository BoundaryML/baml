use core::{
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::{AtomicU8, Ordering},
};

use crate::{AbiAtomicPtr, ObjectHeader, ObjectLayout, ThinArc};

#[repr(C, align(16))]
pub struct BytesObject {
    pub(crate) header: ObjectHeader,
    pub len: u64,
    text: AbiAtomicPtr<c_void>,
}
const _: () = assert!(::core::mem::size_of::<BytesObject>() == 32);
const _: () = assert!(::core::mem::align_of::<BytesObject>() == 16);
const _: () = assert!(::core::mem::needs_drop::<BytesObject>());

impl BytesObject {
    pub const TEXT_OFFSET: usize = ::core::mem::offset_of!(Self, text);

    pub const fn empty() -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Bytes),
            len: 0,
            text: AbiAtomicPtr::null(),
        }
    }

    pub fn new(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            Self::empty()
        } else {
            Self::from_arc(ThinArc::<[u8]>::from(bytes))
        }
    }

    pub fn from_arc(arc: ThinArc<[u8]>) -> Self {
        let len = arc.len();
        if len == 0 {
            Self::empty()
        } else {
            Self {
                header: ObjectHeader::new(ObjectLayout::Bytes),
                len: len as u64,
                text: AbiAtomicPtr::new(ThinArc::into_raw(arc).as_ptr()),
            }
        }
    }

    #[inline]
    pub const fn header(&self) -> &ObjectHeader {
        &self.header
    }

    #[inline]
    #[expect(unsafe_code)]
    pub fn as_atomic_slice(&self) -> &[AtomicU8] {
        let raw = self.text.load(Ordering::Acquire);
        let Some(nn) = NonNull::new(raw) else {
            return &[];
        };
        #[expect(clippy::cast_possible_truncation)]
        let len = self.len as usize;
        unsafe {
            let data = ThinArc::<[u8]>::data_ptr_from_raw(nn).cast::<AtomicU8>();
            core::slice::from_raw_parts(data, len)
        }
    }

    #[inline]
    #[expect(unsafe_code)]
    pub fn clone_arc(&self) -> Option<ThinArc<[u8]>> {
        self.header.lock();
        let arc = unsafe { self.clone_arc_locked() };
        self.header.unlock();
        arc
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn clone_arc_locked(&self) -> Option<ThinArc<[u8]>> {
        let nn = NonNull::new(self.text.load(Ordering::Acquire))?;
        Some(unsafe { ThinArc::<[u8]>::clone_from_raw(nn) })
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn is_unique_locked(&self) -> bool {
        let Some(nn) = NonNull::new(self.text.load(Ordering::Acquire)) else {
            return true;
        };
        unsafe { ThinArc::<[u8]>::is_unique_raw(nn) }
    }

    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn swap_arc_locked(&self, new: ThinArc<[u8]>) -> Option<ThinArc<[u8]>> {
        debug_assert_eq!(new.len() as u64, self.len);
        let new_ptr = ThinArc::into_raw(new).as_ptr();
        let old_ptr = self.text.swap(new_ptr, Ordering::AcqRel);
        NonNull::new(old_ptr).map(|nn| {
            unsafe { ThinArc::<[u8]>::from_raw(nn) }
        })
    }
}

impl Drop for BytesObject {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        let raw = *self.text.get_mut();
        if let Some(nn) = NonNull::new(raw) {
            unsafe { drop(ThinArc::<[u8]>::from_raw(nn)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::Ordering;

    use super::BytesObject;
    use crate::ThinArc;

    #[test]
    #[expect(unsafe_code)]
    fn bytes_object_cow_and_deferred_retirement() {
        let obj = BytesObject::new(&[10, 20, 30, 40]);
        obj.header().lock();
        assert!(unsafe { obj.is_unique_locked() });
        obj.as_atomic_slice()[1].store(25, Ordering::Release);
        obj.header().unlock();

        let lease = obj.clone_arc().expect("non-empty bytes");
        assert_eq!(&*lease, &[10, 25, 30, 40]);
        assert_eq!(lease.strong_count(), 2);

        obj.header().lock();
        assert!(!unsafe { obj.is_unique_locked() });
        let new_arc = ThinArc::<[u8]>::from(&[99, 25, 30, 40][..]);
        let retired = unsafe { obj.swap_arc_locked(new_arc) }.expect("old arc returned");
        obj.header().unlock();

        assert_eq!(&*lease, &[10, 25, 30, 40]);
        assert_eq!(lease.strong_count(), 2);

        let observed: Vec<u8> = obj
            .as_atomic_slice()
            .iter()
            .map(|b| b.load(Ordering::Acquire))
            .collect();
        assert_eq!(observed, &[99, 25, 30, 40]);

        drop(retired);
        assert_eq!(lease.strong_count(), 1);
        assert_eq!(&*lease, &[10, 25, 30, 40]);
    }
}
