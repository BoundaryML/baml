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
    pub identity_id: AtomicU32,
    pub slots: [SharedValue],
}
const _: () = assert!(::core::mem::offset_of!(InstanceObject, class) == 16);
const _: () = assert!(::core::mem::offset_of!(InstanceObject, identity_id) == 24);

#[expect(unsafe_code)]
unsafe impl ObjectTail for InstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args) + u64::from(prefix.fields)
    }
}

impl<'h> crate::Ref<'h, InstanceObject> {
    #[expect(unsafe_code)]
    pub const unsafe fn get_slot_unchecked(self, idx: usize) -> &'h SharedValue {
        let instance = ptr::slice_from_raw_parts(self.addr().as_ptr().cast::<SharedValue>(), 0)
            as *const InstanceObject;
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
    pub identity_id: AtomicU64,
    pub slots: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(RustInstanceObject, identity_id) == 40);

#[expect(unsafe_code)]
unsafe impl ObjectTail for RustInstanceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.type_args)
    }
}

pub const TRACE_PAYLOAD_OLD_GEN_BIT: u8 = 0x80;

pub const TRACE_PAYLOAD_DIRTY_MASK: u8 = 0x7f;

pub struct TracedPayloadOps {
    pub visit_roots: unsafe fn(*mut c_void, &mut dyn RootVisitor),
    pub on_promote_to_old_gen:
        unsafe fn(*mut c_void, register_cycles: u8) -> Option<Weak<dyn TraceRustPayload>>,
}

#[repr(C)]
pub struct RustPayloadVTable {
    pub type_id: fn() -> TypeId,
    pub drop_fn: unsafe extern "C" fn(*mut c_void),
    pub clone_fn: Option<unsafe extern "C" fn(*const c_void) -> *mut c_void>,
    pub share_fn: Option<unsafe extern "C" fn(*const c_void)>,
    pub traced: Option<&'static TracedPayloadOps>,
    pub drops_user_code: bool,
}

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
            let value = unsafe { Arc::from_raw(ptr.cast::<T>()) };
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| drop(value))) {
                drop_panic(payload);
            }
        }
    }

    #[expect(unsafe_code)]
    unsafe extern "C" fn share_arc(ptr: *const c_void) {
        unsafe { Arc::increment_strong_count(ptr.cast::<T>()) };
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: Self::drop_arc,
        clone_fn: None,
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
        let cloned: T = unsafe { (&*ptr.cast::<T>()).clone() };
        Arc::into_raw(Arc::new(cloned)).cast_mut().cast::<c_void>()
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<T>,
        drop_fn: ArcPayloadVTableStorage::<T>::drop_arc,
        clone_fn: Some(Self::clone_arc),
        share_fn: Some(ArcPayloadVTableStorage::<T>::share_arc),
        traced: None,
        drops_user_code: false,
    };
}

pub trait TraceRustPayload: Send + Sync + 'static {
    #[expect(unsafe_code)]
    unsafe fn visit_roots(&self, visitor: &mut dyn RootVisitor);

    fn gc_nursery_dirty(&self) -> &AtomicU8;
}

struct ArcPayloadTracedVTableStorage<T>(PhantomData<T>);

impl<T: TraceRustPayload> ArcPayloadTracedVTableStorage<T> {
    #[expect(unsafe_code)]
    unsafe fn visit_arc(ptr: *mut c_void, visitor: &mut dyn RootVisitor) {
        if !ptr.is_null() {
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
        share_fn: None,
        traced: Some(&Self::TRACED_OPS),
        drops_user_code: false,
    };
}

#[inline]
pub const fn arc_payload_vtable<T: Send + Sync + 'static>() -> &'static RustPayloadVTable {
    &ArcPayloadVTableStorage::<T>::VTABLE
}

#[inline]
pub const fn user_payload_vtable<T: Send + Sync + 'static>() -> &'static RustPayloadVTable {
    &UserPayloadVTableStorage::<T>::VTABLE
}

#[inline]
pub const fn arc_payload_vtable_cloneable<T: Clone + Send + Sync + 'static>()
-> &'static RustPayloadVTable {
    &ArcPayloadCloneableVTableStorage::<T>::VTABLE
}

#[inline]
pub const fn arc_payload_vtable_traced<T: TraceRustPayload>() -> &'static RustPayloadVTable {
    &ArcPayloadTracedVTableStorage::<T>::VTABLE
}

#[expect(unsafe_code)]
unsafe impl Send for RustInstanceData {}
#[expect(unsafe_code)]
unsafe impl Sync for RustInstanceData {}

impl Drop for RustInstanceData {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        if let Some(vtable) = self.vtable.get() {
            unsafe { (vtable.drop_fn)(self.data.get()) };
        }
    }
}

const _: () = assert!(::core::mem::needs_drop::<RustInstanceObject>());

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
        let base = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
        for index in 0..SLOTS {
            let word = u64::try_from(index).unwrap();
            unsafe {
                base.add(32 + 16 * index)
                    .cast::<Value>()
                    .write(Value::from_words([word, word + 100]));
            }
        }
        let instance: Ref<'_, InstanceObject> = unsafe { mem::transmute(base) };
        for index in 0..SLOTS {
            let word = u64::try_from(index).unwrap();
            let slot = unsafe { instance.get_slot_unchecked(index) };
            assert_eq!(slot.get().to_words(), [word, word + 100]);
        }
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
        let orig = unsafe { RustInstanceData::new(raw, Some(vt)) };

        let got_vt = orig.vtable().unwrap();
        assert_eq!((got_vt.type_id)(), TypeId::of::<Tracked>());
        assert!(!ptr::eq(got_vt, arc_payload_vtable::<u64>()));
        assert_ne!((got_vt.type_id)(), TypeId::of::<u64>());
        assert_ne!((got_vt.type_id)(), TypeId::of::<String>());

        let clone_fn = got_vt.clone_fn.expect("cloneable vtable must set clone_fn");
        let cloned_raw = unsafe { clone_fn(orig.data().cast_const()) };
        assert_ne!(cloned_raw, orig.data());
        let forked = unsafe { RustInstanceData::new(cloned_raw, Some(got_vt)) };
        assert_eq!(unsafe { (*forked.data().cast::<Tracked>()).val }, 77);

        drop(orig);
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        drop(forked);
        assert_eq!(drops.load(Ordering::Relaxed), 2);
    }
}
