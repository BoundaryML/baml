use crate::Value;

/// Visitor passed to Stop-The-World GC root tracing hooks (scheduler suspended
/// tasks, runtime globals, and traced [`crate::RustInstanceObject`] payloads).
pub trait RootVisitor {
    /// Visits an untagged heap-pointer word (`*mut usize`).
    ///
    /// # Safety
    /// `slot` must point to a valid, aligned word holding either `0` or a heap pointer.
    #[expect(unsafe_code)]
    unsafe fn visit_word(&mut self, slot: *mut usize);

    /// Visits a 16-byte [`Value`] slot (`in_frame = true` permits `Value::OMITTED`).
    ///
    /// # Safety
    /// `slot` must point to a valid, 16-byte-aligned [`Value`].
    #[expect(unsafe_code)]
    unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool);

    /// Returns `true` during a Minor GC so external root providers (such as
    /// `bex2_scheduler`) can skip untouched sleeping tasks that hold no Nursery pointers.
    #[inline]
    fn is_minor_gc(&self) -> bool {
        false
    }

    /// Returns `true` iff `addr` lies in the Nursery VA range (used by
    /// `#[cfg(feature = "gc_verifier")]` to assert skipped parked tasks hold
    /// zero Nursery pointers).
    #[inline]
    fn is_nursery_addr(&self, _addr: usize) -> bool {
        false
    }
}
