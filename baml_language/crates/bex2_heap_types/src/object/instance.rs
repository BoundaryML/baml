use std::{
    any::{Any, TypeId},
    ffi::c_void,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        Arc, Weak,
        atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
};

use crate::{
    AbiMutPtr, AbiOptRef, ClassObject, ObjectHeader, ObjectTail, RootVisitor, SharedValue,
    ThinAccess, ThinPtr, TypeObject, TypeTag,
};

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct InstanceObject {
    pub(crate) header: ObjectHeader,
    pub type_args: u16,
    pub fields: u16,
    pub type_tag: TypeTag,
    pub class: ThinPtr<ClassObject>,
    /// Lazily assigned unique identity id (`0` = unassigned).
    pub identity_id: AtomicU32,
    pub slots: [SharedValue],
}
const _: () = assert!(::core::mem::offset_of!(InstanceObject, class) == 16);
const _: () = assert!(::core::mem::offset_of!(InstanceObject, identity_id) == 24);

// SAFETY: the slots are the type arguments, then the fields.
#[expect(unsafe_code)]
unsafe impl ObjectTail for InstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args) + u64::from(prefix.fields)
    }
}

impl<'h> crate::Ref<'h, InstanceObject> {
    /// The slot at `idx`: the type arguments come first, then the fields.
    ///
    /// # Safety
    ///
    /// `idx` is less than the number of slots the instance has.
    #[expect(unsafe_code)]
    pub const unsafe fn get_slot_unchecked(self, idx: usize) -> &'h SharedValue {
        // A wide pointer to the instance, so that where its slots start is
        // the compiler's answer. Where they start does not depend on how
        // many there are.
        let instance = ptr::slice_from_raw_parts(self.addr().as_ptr().cast::<SharedValue>(), 0)
            as *const InstanceObject;
        // SAFETY: by the caller's contract the slot is inside the instance.
        unsafe {
            &*(&raw const (*instance).slots)
                .cast::<SharedValue>()
                .add(idx)
        }
    }
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct RustInstanceObject {
    pub(crate) header: ObjectHeader,
    pub type_args: u16,
    pub type_tag: TypeTag,
    pub class: ThinPtr<ClassObject>,
    pub payload: RustInstanceData,
    /// Lazily assigned unique identity id (`0` = unassigned) for GC-stable default hashing.
    pub identity_id: AtomicU64,
    pub slots: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(RustInstanceObject, identity_id) == 40);

// SAFETY: the slots are the type arguments.
#[expect(unsafe_code)]
unsafe impl ObjectTail for RustInstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args)
    }
}

/// Bit set in [`TraceRustPayload::gc_nursery_dirty`] once any wrapper
/// [`RustInstanceObject`] for this payload resides in Old-Gen. Only Old-Gen
/// payloads participate in the Minor-GC remembered set; live Nursery wrappers
/// are traced directly in Cheney BFS and dead Nursery wrappers are swept
/// without resurrecting their buffered values.
pub const TRACE_PAYLOAD_OLD_GEN_BIT: u8 = 0x80;

/// Mask for the remaining Minor-GC scan countdown in [`TraceRustPayload::gc_nursery_dirty`].
pub const TRACE_PAYLOAD_DIRTY_MASK: u8 = 0x7f;

/// Stop-The-World GC hooks for a [`TraceRustPayload`] owned by a [`RustInstanceObject`].
pub struct TracedPayloadOps {
    /// Visits every GC-managed [`crate::Value`] slot owned by the payload during STW GC.
    pub visit_roots: unsafe fn(*mut c_void, &mut dyn RootVisitor),
    /// Marks the payload as having an Old-Gen wrapper. If `register_cycles > 0`,
    /// sets the Minor-GC countdown to `register_cycles` and returns a `Weak` to
    /// push onto the heap's remembered set iff it was not already registered.
    pub on_promote_to_old_gen:
        unsafe fn(*mut c_void, register_cycles: u8) -> Option<Weak<dyn TraceRustPayload>>,
}

/// Static vtable describing the Rust payload owned by a [`RustInstanceObject`].
///
/// Carries runtime type identity (`type_id`), post-STW drop glue (`drop_fn`),
/// optional value-forking glue (`clone_fn`) for `baml.deep_copy`, and optional
/// Stop-The-World GC hooks (`traced`) for payloads that hold GC-managed
/// [`crate::Value`]s (e.g., `baml.sync.Channel<T>`).
#[repr(C)]
pub struct RustPayloadVTable {
    pub type_id: fn() -> TypeId,
    pub drop_fn: unsafe extern "C" fn(*mut c_void),
    pub clone_fn: Option<unsafe extern "C" fn(*const c_void) -> *mut c_void>,
    /// Optional value-equality comparison for immutable value-backed `rust class`es
    /// (`baml.regex.Regex`, `baml.csv.Record`). `None` compares by pointer identity.
    pub eq_fn: Option<unsafe extern "C" fn(*const c_void, *const c_void) -> bool>,
    /// Optional deterministic 64-bit hash consistent with `eq_fn`
    /// (`eq_fn(a, b) => hash_fn(a) == hash_fn(b)`). `None` hashes by object identity.
    pub hash_fn: Option<unsafe extern "C" fn(*const c_void) -> u64>,
    /// Adds an owner to the payload, which then needs one more `drop_fn`.
    /// `None` if only the BAML object may own it.
    pub share_fn: Option<unsafe extern "C" fn(*const c_void)>,
    pub traced: Option<&'static TracedPayloadOps>,
    /// Whether `drop_fn` runs code of a user. It may wait for a lock that a
    /// function further up the stack holds, so it cannot run wherever the
    /// collector happens to start.
    pub drops_user_code: bool,
}

/// Type-erased, vtable-typed payload stored inline in [`RustInstanceObject`].
///
/// Exact 16-byte layout (`data` + `Option<&'static RustPayloadVTable>`).
#[repr(C)]
pub struct RustInstanceData {
    data: AbiMutPtr<c_void>,
    vtable: AbiOptRef<'static, RustPayloadVTable>,
}
const _: () = assert!(::core::mem::size_of::<RustInstanceData>() == 16);
const _: () = assert!(::core::mem::align_of::<RustInstanceData>() == 8);

impl RustInstanceData {
    pub const EMPTY: Self = Self {
        data: AbiMutPtr::null(),
        vtable: AbiOptRef::none(),
    };

    /// # Safety
    ///
    /// - If `vtable` is `Some(vt)`, calling `(vt.drop_fn)(data)` once when this
    ///   object is entombed must be safe and release the owned Rust payload.
    /// - If `vtable` has `clone_fn: Some(clone_fn)`, calling `clone_fn(data)`
    ///   while this object is live must return a fresh owned pointer compatible
    ///   with the same `vtable`.
    /// - If `vtable` has `share_fn: Some(share_fn)`, each call of
    ///   `share_fn(data)` must keep the payload alive until one more
    ///   `(vt.drop_fn)(data)`.
    /// - The payload referenced by `data` must be safe to send and share across
    ///   worker threads.
    #[expect(unsafe_code)]
    pub const unsafe fn new(data: *mut c_void, vtable: Option<&'static RustPayloadVTable>) -> Self {
        Self {
            data: AbiMutPtr::new(data),
            vtable: AbiOptRef::new(vtable),
        }
    }

    #[inline]
    pub const fn data(&self) -> *mut c_void {
        self.data.get()
    }

    #[inline]
    pub const fn vtable(&self) -> Option<&'static RustPayloadVTable> {
        self.vtable.get()
    }
}

struct ArcPayloadVTableStorage<T>(PhantomData<T>);

impl<T: Send + Sync + 'static> ArcPayloadVTableStorage<T> {
    #[expect(unsafe_code)]
    unsafe extern "C" fn drop_arc(ptr: *mut c_void) {
        if !ptr.is_null() {
            // SAFETY: `ptr` was produced by `Arc::<T>::into_raw`.
            let value = unsafe { Arc::from_raw(ptr.cast::<T>()) };
            // The panic hook has printed the message, and no caller is there
            // to handle it.
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
                drop_panic(payload);
            }
        }
    }

    #[expect(unsafe_code)]
    unsafe extern "C" fn share_arc(ptr: *const c_void) {
        // SAFETY: `ptr` points to a live `T` produced by `Arc::<T>::into_raw`.
        unsafe { Arc::increment_strong_count(ptr.cast::<T>()) };
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: Self::drop_arc,
        clone_fn: None,
        eq_fn: None,
        hash_fn: None,
        share_fn: Some(Self::share_arc),
        traced: None,
        drops_user_code: false,
    };
}

struct UserPayloadVTableStorage<T>(PhantomData<T>);

impl<T: Send + Sync + 'static> UserPayloadVTableStorage<T> {
    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        drops_user_code: ::core::mem::needs_drop::<T>(),
        ..ArcPayloadVTableStorage::<T>::VTABLE
    };
}

/// Drops what a panic carries, whose own `Drop` can panic again.
pub fn drop_panic(payload: Box<dyn Any + Send>) {
    if let Err(again) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
        ::core::mem::forget(again);
    }
}

struct ArcPayloadCloneableVTableStorage<T>(PhantomData<T>);

impl<T: Clone + Send + Sync + 'static> ArcPayloadCloneableVTableStorage<T> {
    #[expect(unsafe_code)]
    unsafe extern "C" fn clone_arc(ptr: *const c_void) -> *mut c_void {
        if ptr.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: `ptr` points to a live `T` produced by `Arc::<T>::into_raw`.
        let cloned: T = unsafe { (&*ptr.cast::<T>()).clone() };
        Arc::into_raw(Arc::new(cloned)).cast_mut().cast::<c_void>()
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: ArcPayloadVTableStorage::<T>::drop_arc,
        clone_fn: Some(Self::clone_arc),
        eq_fn: None,
        hash_fn: None,
        share_fn: Some(ArcPayloadVTableStorage::<T>::share_arc),
        traced: None,
        drops_user_code: false,
    };
}

struct ArcPayloadEqVTableStorage<T>(PhantomData<T>);

impl<T: PartialEq + core::hash::Hash + Send + Sync + 'static> ArcPayloadEqVTableStorage<T> {
    #[expect(unsafe_code)]
    unsafe extern "C" fn eq_arc(a: *const c_void, b: *const c_void) -> bool {
        if a == b {
            return true;
        }
        if a.is_null() || b.is_null() {
            return false;
        }
        // SAFETY: `a` and `b` point to live `T` produced by `Arc::<T>::into_raw`.
        unsafe { *a.cast::<T>() == *b.cast::<T>() }
    }

    #[expect(unsafe_code)]
    unsafe extern "C" fn hash_arc(ptr: *const c_void) -> u64 {
        use core::hash::Hasher as _;
        if ptr.is_null() {
            return 0;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        // SAFETY: `ptr` points to a live `T` produced by `Arc::<T>::into_raw`.
        unsafe { (*ptr.cast::<T>()).hash(&mut hasher) };
        hasher.finish()
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: ArcPayloadVTableStorage::<T>::drop_arc,
        clone_fn: None,
        eq_fn: Some(Self::eq_arc),
        hash_fn: Some(Self::hash_arc),
        share_fn: Some(ArcPayloadVTableStorage::<T>::share_arc),
        traced: None,
        drops_user_code: false,
    };
}

/// Trait implemented by `Arc<T>` payloads stored inside [`RustInstanceObject`]
/// that own GC-managed [`crate::Value`] slots and must participate in STW GC.
///
/// Whenever mutator code stores a Nursery [`crate::Value`] into a promoted
/// payload (even on a standalone worker without a scheduler), it must call
/// `Heap::mark_traced_arc_dirty_if_nursery` or
/// `Heap::mark_traced_payload_ref_dirty_if_nursery` so Minor GC traces the
/// payload until the stored reference promotes to Old-Gen.
pub trait TraceRustPayload: Send + Sync + 'static {
    /// Visits every GC-managed [`crate::Value`] slot owned by `self` during STW GC.
    ///
    /// # Safety
    /// Called exclusively during Stop-The-World GC while all mutators are paused.
    #[expect(unsafe_code)]
    unsafe fn visit_roots(&self, visitor: &mut dyn RootVisitor);

    /// Generational Minor-GC dirty countdown (`0` = clean, `1` = scanned once,
    /// `2` = freshly stored Nursery reference).
    fn gc_nursery_dirty(&self) -> &AtomicU8;
}

struct ArcPayloadTracedVTableStorage<T>(PhantomData<T>);

impl<T: TraceRustPayload> ArcPayloadTracedVTableStorage<T> {
    #[expect(unsafe_code)]
    unsafe fn visit_arc(ptr: *mut c_void, visitor: &mut dyn RootVisitor) {
        if !ptr.is_null() {
            // SAFETY: `ptr` points to a live `T` produced by `Arc::<T>::into_raw`
            // and STW GC holds exclusive world ownership.
            unsafe { (&*ptr.cast::<T>()).visit_roots(visitor) };
        }
    }

    #[expect(unsafe_code)]
    unsafe fn on_promote_arc(
        ptr: *mut c_void,
        register_cycles: u8,
    ) -> Option<Weak<dyn TraceRustPayload>> {
        if ptr.is_null() {
            return None;
        }
        let raw = ptr.cast::<T>();
        // SAFETY: `raw` points to a live `T` produced by `Arc::<T>::into_raw` during STW GC.
        let dirty = unsafe { (&*raw).gc_nursery_dirty() };
        if register_cycles == 0 {
            dirty.fetch_or(TRACE_PAYLOAD_OLD_GEN_BIT, Ordering::Relaxed);
            return None;
        }
        let prev = dirty.swap(
            TRACE_PAYLOAD_OLD_GEN_BIT | (register_cycles & TRACE_PAYLOAD_DIRTY_MASK),
            Ordering::Relaxed,
        );
        if (prev & TRACE_PAYLOAD_DIRTY_MASK) != 0 {
            return None;
        }
        // SAFETY: Incrementing the refcount around `Arc::from_raw` yields a temporary
        // handle without consuming the `RustInstanceObject`'s own strong reference.
        let arc: Arc<T> = unsafe {
            Arc::increment_strong_count(raw);
            Arc::from_raw(raw)
        };
        Some(Arc::downgrade(&arc) as Weak<dyn TraceRustPayload>)
    }

    const TRACED_OPS: TracedPayloadOps = TracedPayloadOps {
        visit_roots: Self::visit_arc,
        on_promote_to_old_gen: Self::on_promote_arc,
    };

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: ArcPayloadVTableStorage::<T>::drop_arc,
        clone_fn: None,
        eq_fn: None,
        hash_fn: None,
        // An owner outside the BAML heap could not keep its values alive.
        share_fn: None,
        traced: Some(&Self::TRACED_OPS),
        drops_user_code: false,
    };
}

/// Returns the `'static` [`RustPayloadVTable`] for a payload stored directly as
/// `Arc::into_raw(arc).cast_mut().cast::<c_void>()` (no double-boxing).
#[inline]
pub const fn arc_payload_vtable<T: Send + Sync + 'static>() -> &'static RustPayloadVTable {
    &ArcPayloadVTableStorage::<T>::VTABLE
}

/// [`arc_payload_vtable`] for the struct of a user's `rust class`.
#[inline]
pub const fn user_payload_vtable<T: Send + Sync + 'static>() -> &'static RustPayloadVTable {
    &UserPayloadVTableStorage::<T>::VTABLE
}

/// Returns a `'static` [`RustPayloadVTable`] for a `Clone` payload stored as
/// `Arc::into_raw(arc).cast_mut().cast::<c_void>()`, supporting `baml.deep_copy`
/// by cloning the inner `T` into a fresh `Arc<T>`.
#[inline]
pub const fn arc_payload_vtable_cloneable<T: Clone + Send + Sync + 'static>()
-> &'static RustPayloadVTable {
    &ArcPayloadCloneableVTableStorage::<T>::VTABLE
}

/// Returns a `'static` [`RustPayloadVTable`] for an immutable `PartialEq + Hash`
/// payload stored as `Arc::into_raw(arc).cast_mut().cast::<c_void>()`, supporting
/// value equality under `==` and consistent payload hashing.
#[inline]
pub const fn arc_payload_vtable_eq<T: PartialEq + core::hash::Hash + Send + Sync + 'static>()
-> &'static RustPayloadVTable {
    &ArcPayloadEqVTableStorage::<T>::VTABLE
}

/// Returns a `'static` [`RustPayloadVTable`] for a GC-traced payload stored as
/// `Arc::into_raw(arc).cast_mut().cast::<c_void>()`, with `clone_fn: None`
/// (shared handle under `baml.deep_copy`) and `visit_roots: Some(...)`.
#[inline]
pub const fn arc_payload_vtable_traced<T: TraceRustPayload>() -> &'static RustPayloadVTable {
    &ArcPayloadTracedVTableStorage::<T>::VTABLE
}

// SAFETY: callers of `RustInstanceData::new` guarantee the payload is safe to
// send and share across worker threads.
#[expect(unsafe_code)]
unsafe impl Send for RustInstanceData {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl Sync for RustInstanceData {}

impl Drop for RustInstanceData {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        if let Some(vtable) = self.vtable.get() {
            // SAFETY: caller paired `vtable` with `data` and `Drop` runs once
            // when the owning `RustInstanceObject` is entombed.
            unsafe { (vtable.drop_fn)(self.data.get()) };
        }
    }
}

const _: () = assert!(::core::mem::needs_drop::<RustInstanceObject>());

// Rust tests: where a slot is in memory cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        mem,
        ptr::NonNull,
    };

    use super::InstanceObject;
    use crate::{Ref, Value};

    #[test]
    #[expect(unsafe_code)]
    fn slots_follow_the_header_tag_and_class() {
        const SLOTS: usize = 3;
        let layout = Layout::from_size_align(32 + 16 * SLOTS, 16).unwrap();
        // SAFETY: the layout has a non-zero size.
        let base = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
        for index in 0..SLOTS {
            let word = u64::try_from(index).unwrap();
            // SAFETY: the slots start 32 bytes in, 16 bytes each, and the
            // words are those of an immediate.
            unsafe {
                base.add(32 + 16 * index)
                    .cast::<Value>()
                    .write(Value::from_words([word, word + 100]));
            }
        }
        // SAFETY: a `Ref` is a transparent wrapper of the address.
        let instance: Ref<'_, InstanceObject> = unsafe { mem::transmute(base) };
        for index in 0..SLOTS {
            let word = u64::try_from(index).unwrap();
            // SAFETY: the index is in bounds and nothing writes the slots.
            let slot = unsafe { instance.get_slot_unchecked(index) };
            assert_eq!(slot.get().to_words(), [word, word + 100]);
        }
        // SAFETY: allocated above with this layout, and no slot is borrowed.
        unsafe { dealloc(base.as_ptr(), layout) };
    }

    #[test]
    #[expect(unsafe_code)]
    fn rust_payload_vtable_type_check_and_clone() {
        use std::{
            any::TypeId,
            ffi::c_void,
            ptr,
            sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            },
        };

        use super::{RustInstanceData, arc_payload_vtable, arc_payload_vtable_cloneable};

        struct Tracked {
            val: u64,
            drops: Arc<AtomicUsize>,
        }
        impl Clone for Tracked {
            fn clone(&self) -> Self {
                Self {
                    val: self.val,
                    drops: Arc::clone(&self.drops),
                }
            }
        }
        impl Drop for Tracked {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::Relaxed);
            }
        }

        let drops = Arc::new(AtomicUsize::new(0));
        let raw = Arc::into_raw(Arc::new(Tracked {
            val: 77,
            drops: Arc::clone(&drops),
        }))
        .cast_mut()
        .cast::<c_void>();
        let vt = arc_payload_vtable_cloneable::<Tracked>();
        // SAFETY: `raw` was produced by `Arc::<Tracked>::into_raw`, matching `vt`.
        let orig = unsafe { RustInstanceData::new(raw, Some(vt)) };

        // Type-id matches `Tracked`, rejects `u64` / `String`.
        let got_vt = orig.vtable().unwrap();
        assert_eq!((got_vt.type_id)(), TypeId::of::<Tracked>());
        assert!(!ptr::eq(got_vt, arc_payload_vtable::<u64>()));
        assert_ne!((got_vt.type_id)(), TypeId::of::<u64>());
        assert_ne!((got_vt.type_id)(), TypeId::of::<String>());

        // `clone_fn` forks an independent `Arc<Tracked>` with identical value.
        let clone_fn = got_vt.clone_fn.expect("cloneable vtable must set clone_fn");
        // SAFETY: `orig.data()` points to a live `Tracked` produced by `Arc::into_raw`.
        let cloned_raw = unsafe { clone_fn(orig.data().cast_const()) };
        assert_ne!(cloned_raw, orig.data());
        // SAFETY: `cloned_raw` was returned by `clone_fn` with the same vtable.
        let forked = unsafe { RustInstanceData::new(cloned_raw, Some(got_vt)) };
        // SAFETY: `forked.data()` points to a live `Tracked`.
        assert_eq!(unsafe { (*forked.data().cast::<Tracked>()).val }, 77);

        drop(orig);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        drop(forked);
        assert_eq!(drops.load(Ordering::Relaxed), 2);
    }

    #[test]
    #[expect(unsafe_code)]
    fn rust_payload_vtable_eq_and_hash_are_consistent() {
        use std::{ffi::c_void, sync::Arc};

        use super::{RustInstanceData, arc_payload_vtable_eq};

        #[derive(PartialEq, Eq, Hash)]
        struct Key(&'static str, i64);

        let vt = arc_payload_vtable_eq::<Key>();
        let mk = |k: Key| {
            let raw = Arc::into_raw(Arc::new(k)).cast_mut().cast::<c_void>();
            // SAFETY: `raw` was produced by `Arc::<Key>::into_raw`, matching `vt`.
            unsafe { RustInstanceData::new(raw, Some(vt)) }
        };
        let a = mk(Key("alpha", 7));
        let b = mk(Key("alpha", 7));
        let c = mk(Key("beta", 7));
        let eq_fn = vt.eq_fn.expect("eq vtable must set eq_fn");
        let hash_fn = vt.hash_fn.expect("eq vtable must set hash_fn");
        // SAFETY: all payloads are live `Key` instances produced by `Arc::into_raw`.
        unsafe {
            assert!(eq_fn(a.data().cast_const(), b.data().cast_const()));
            assert!(!eq_fn(a.data().cast_const(), c.data().cast_const()));
            assert_eq!(
                hash_fn(a.data().cast_const()),
                hash_fn(b.data().cast_const())
            );
        }
    }
}
