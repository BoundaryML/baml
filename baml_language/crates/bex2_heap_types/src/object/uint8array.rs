use core::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::atomic::{AtomicPtr, AtomicU8, Ordering},
};

use crate::{ObjectHeader, ObjectLayout, ThinArc, Word64};

/// Mutable but not resizable byte buffer (`uint8array`) with STW-deferred
/// copy-on-write backing storage.
///
/// Lock-free readers load [`Self::as_atomic_slice`] via an `Acquire` load of
/// `text`. Writers serialize via `header`'s [`LOCKED`](crate::ObjectHeaderFlags::LOCKED)
/// bit: when the backing [`ThinArc<[u8]>`] is unique (`strong == 1`), mutations
/// store through `AtomicU8::store(Ordering::Release)`. When shared (e.g. a
/// `BytesLease` is held by native Rust code), writers copy-on-write into a fresh
/// `ThinArc<[u8]>`, publish it via [`Self::swap_arc_locked`], and defer dropping
/// the old `ThinArc<[u8]>` until after the next Stop-The-World GC pause so
/// concurrent lock-free readers can never observe a use-after-free.
#[repr(C, align(16))]
pub struct BytesObject {
    pub(crate) header: ObjectHeader,
    pub len: u64,
    text: Word64<AtomicPtr<c_void>>,
}
const _: () = assert!(::core::mem::size_of::<BytesObject>() == 32);
const _: () = assert!(::core::mem::align_of::<BytesObject>() == 16);
const _: () = assert!(::core::mem::needs_drop::<BytesObject>());

impl BytesObject {
    /// Byte offset of the atomic backing-arc pointer field (`text`).
    pub const TEXT_OFFSET: usize = ::core::mem::offset_of!(Self, text);

    pub const fn empty() -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Bytes),
            len: 0,
            text: Word64::new(AtomicPtr::new(ptr::null_mut())),
        }
    }

    pub fn new(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            Self::empty()
        } else {
            Self::from_arc(ThinArc::<[u8]>::from(bytes))
        }
    }

    /// Constructs a [`BytesObject`] taking ownership of `arc` with zero copying.
    pub fn from_arc(arc: ThinArc<[u8]>) -> Self {
        let len = arc.len();
        if len == 0 {
            Self::empty()
        } else {
            Self {
                header: ObjectHeader::new(ObjectLayout::Bytes),
                len: len as u64,
                text: Word64::new(AtomicPtr::new(ThinArc::into_raw(arc).as_ptr())),
            }
        }
    }

    /// Returns the object header (for acquiring/releasing `LOCKED`).
    #[inline]
    pub const fn header(&self) -> &ObjectHeader {
        &self.header
    }

    /// Lock-free view of the byte buffer as `&[AtomicU8]`.
    ///
    /// Loads the backing pointer with `Ordering::Acquire`. Because replaced
    /// Copy-on-write backing buffers are retired until after the next Stop-The-World GC
    /// pause, the returned slice remains valid while the caller stays outside
    /// a GC safepoint.
    #[inline]
    #[expect(unsafe_code)]
    pub fn as_atomic_slice(&self) -> &[AtomicU8] {
        let raw = self.text.load(Ordering::Acquire);
        let Some(nn) = NonNull::new(raw) else {
            return &[];
        };
        #[expect(clippy::cast_possible_truncation)]
        let len = self.len as usize;
        // SAFETY: `nn` was produced by `ThinArc::<[u8]>::into_raw` for a slice
        // of `len` initialized `u8` bytes (same size/align as `AtomicU8`), and
        // STW-deferred retirement guarantees `nn` is not freed before the next
        // safepoint.
        unsafe {
            let data = ThinArc::<[u8]>::data_ptr_from_raw(nn).cast::<AtomicU8>();
            core::slice::from_raw_parts(data, len)
        }
    }

    /// Acquires `LOCKED`, clones the backing [`ThinArc<[u8]>`], and releases
    /// `LOCKED` — providing a zero-copy, immutable, race-free handle to the
    /// current bytes (any subsequent writer will copy-on-write onto a fresh allocation).
    #[inline]
    #[expect(unsafe_code)]
    pub fn clone_arc(&self) -> Option<ThinArc<[u8]>> {
        self.header.lock();
        // SAFETY: this thread holds `self.header`'s `LOCKED` bit.
        let arc = unsafe { self.clone_arc_locked() };
        self.header.unlock();
        arc
    }

    /// Clones the backing [`ThinArc<[u8]>`] while the caller holds
    /// [`ObjectHeaderFlags::LOCKED`](crate::ObjectHeaderFlags::LOCKED) or
    /// during Stop-The-World GC.
    ///
    /// # Safety
    ///
    /// The caller must hold `self.header`'s `LOCKED` bit (or be inside STW)
    /// so no concurrent writer can swap and drop the backing `ThinArc` while
    /// its strong count is incremented.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn clone_arc_locked(&self) -> Option<ThinArc<[u8]>> {
        let nn = NonNull::new(self.text.load(Ordering::Acquire))?;
        // SAFETY: caller holds `LOCKED` or STW, so `nn` is live.
        Some(unsafe { ThinArc::<[u8]>::clone_from_raw(nn) })
    }

    /// Returns `true` if `self` is empty or its backing [`ThinArc<[u8]>`] has
    /// strong reference count `1`.
    ///
    /// # Safety
    ///
    /// The caller must hold `self.header`'s `LOCKED` bit so no concurrent
    /// reader can clone the `ThinArc` or writer can swap it.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn is_unique_locked(&self) -> bool {
        let Some(nn) = NonNull::new(self.text.load(Ordering::Acquire)) else {
            return true;
        };
        // SAFETY: caller holds `LOCKED`, so `nn` is live.
        unsafe { ThinArc::<[u8]>::is_unique_raw(nn) }
    }

    /// Publishes `new` as the backing [`ThinArc<[u8]>`] with `Ordering::Release`
    /// and returns the previous [`ThinArc<[u8]>`] so the caller can defer
    /// dropping it until after the next Stop-The-World GC pause.
    ///
    /// # Safety
    ///
    /// The caller must hold `self.header`'s `LOCKED` bit and ensure
    /// `new.len() as u64 == self.len`.
    #[inline]
    #[expect(unsafe_code)]
    pub unsafe fn swap_arc_locked(&self, new: ThinArc<[u8]>) -> Option<ThinArc<[u8]>> {
        debug_assert_eq!(new.len() as u64, self.len);
        let new_ptr = ThinArc::into_raw(new).as_ptr();
        let old_ptr = self.text.swap(new_ptr, Ordering::AcqRel);
        NonNull::new(old_ptr).map(|nn| {
            // SAFETY: `old_ptr` was produced by `ThinArc::<[u8]>::into_raw`
            // and ownership transfers to the caller for STW-deferred drop.
            unsafe { ThinArc::<[u8]>::from_raw(nn) }
        })
    }
}

impl Drop for BytesObject {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        let raw = *self.text.get_mut();
        if let Some(nn) = NonNull::new(raw) {
            // SAFETY: `self` owns one strong reference to this `ThinArc<[u8]>`
            // and is being dropped exclusively (e.g. during post-STW `entomb`).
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
        // Unique before any lease is taken.
        obj.header().lock();
        // SAFETY: we hold `LOCKED`.
        assert!(unsafe { obj.is_unique_locked() });
        obj.as_atomic_slice()[1].store(25, Ordering::Release);
        obj.header().unlock();

        // Take a zero-copy lease (`clone_arc`): bumps strong count to 2.
        let lease = obj.clone_arc().expect("non-empty bytes");
        assert_eq!(&*lease, &[10, 25, 30, 40]);
        assert_eq!(lease.strong_count(), 2);

        // Writer now sees shared backing (`!is_unique_locked`) and must CoW.
        obj.header().lock();
        // SAFETY: we hold `LOCKED`.
        assert!(!unsafe { obj.is_unique_locked() });
        let new_arc = ThinArc::<[u8]>::from(&[99, 25, 30, 40][..]);
        // SAFETY: we hold `LOCKED` and `new_arc.len() == obj.len`.
        let retired = unsafe { obj.swap_arc_locked(new_arc) }.expect("old arc returned");
        obj.header().unlock();

        // Lease still sees original immutable snapshot; strong count is 2 while `retired` is deferred.
        assert_eq!(&*lease, &[10, 25, 30, 40]);
        assert_eq!(lease.strong_count(), 2);

        // Lock-free readers observe the new CoW buffer immediately.
        let observed: Vec<u8> = obj
            .as_atomic_slice()
            .iter()
            .map(|b| b.load(Ordering::Acquire))
            .collect();
        assert_eq!(observed, &[99, 25, 30, 40]);

        // Simulating STW-deferred drop of `retired`: strong count drops to 1 (`lease` still valid).
        drop(retired);
        assert_eq!(lease.strong_count(), 1);
        assert_eq!(&*lease, &[10, 25, 30, 40]);
    }
}
