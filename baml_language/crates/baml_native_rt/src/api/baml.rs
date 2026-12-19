use std::{
    fmt,
    marker::PhantomData,
    ops::{Deref, DerefMut},
};

use super::{
    Any, Array, BamlType, BigInt, Bytes, Class, Decode, Expected, Holding, IntoBaml, Map, Names,
    Part, Reading, Ref, Roots, Str, TypeKind,
};
use crate::{
    __glue::{self, RawVal},
    BamlCtx, ffi,
};

pub struct Baml<'s> {
    pub(super) roots: Roots,
    _scope: PhantomData<fn(&'s ()) -> &'s ()>,
}

pub struct Handle<'s, T> {
    pub(super) slot: u32,
    _scope: PhantomData<&'s ()>,
    _type: Names<T>,
}

impl<T> Clone for Handle<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Handle<'_, T> {}

impl<T> fmt::Debug for Handle<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Handle<{}>", std::any::type_name::<T>())
    }
}

impl<'s, T> Handle<'s, T> {
    pub(super) const fn new(slot: u32) -> Self {
        Self {
            slot,
            _scope: PhantomData,
            _type: PhantomData,
        }
    }

    pub const fn into_any(self) -> Handle<'s, Any> {
        Handle::new(self.slot)
    }
}

unsafe impl<'s, T> Decode<Holding<'s>> for Handle<'s, T> {
    unsafe fn decode(cx: Holding<'s>, raw: RawVal) -> Self {
        Self::new(unsafe { cx.roots.hold(raw) })
    }
}

impl<'s> Baml<'s> {
    pub(super) const unsafe fn new(roots: Roots) -> Self {
        Self {
            roots,
            _scope: PhantomData,
        }
    }

    pub fn get<T>(&self, handle: &Handle<'_, T>) -> Ref<'_, T> {
        unsafe { Ref::new(self.roots.get(handle.slot)) }
    }

    pub fn get_mut<T>(&mut self, handle: &Handle<'_, T>) -> RefMut<'_, 's, T> {
        RefMut {
            slot: handle.slot,
            baml: self,
            _type: PhantomData,
        }
    }

    pub fn handle<T>(&self, object: Ref<'_, T>) -> Handle<'s, T> {
        Handle::new(unsafe { self.roots.hold(object.raw) })
    }

    pub fn allow_gc(&mut self) {
        unsafe { ffi::baml_native_rt_allow_gc(self.roots.ctx) };
    }

    pub fn scoped<T>(
        &mut self,
        f: impl for<'sub> FnOnce(&mut Baml<'sub>) -> Handle<'sub, T>,
    ) -> Handle<'s, T> {
        unsafe {
            let raw = {
                let _scope = Scope::begin(self.roots);
                let result = f(&mut Baml::new(self.roots));
                self.roots.get(result.slot)
            };
            Handle::new(self.roots.hold(raw))
        }
    }

    pub fn alloc_owned<T: BamlType>(&mut self, value: impl IntoBaml<T>) -> Handle<'s, T> {
        unsafe {
            self.hold_new(|roots| {
                let _guard = __glue::RootMarkGuard::enter(roots.ctx);
                value.encode(roots, Expected::UNKNOWN)
            })
        }
    }

    pub fn alloc_str(&mut self, text: &str) -> Handle<'s, Str> {
        unsafe { self.hold_new(|roots| __glue::__ToRawVal::to_raw(text, roots.ctx)) }
    }

    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> Handle<'s, Bytes> {
        unsafe { self.hold_new(|roots| __glue::alloc_bytes_raw(roots.ctx, bytes)) }
    }

    pub fn alloc_bytes_zeroed(&mut self, len: usize) -> Handle<'s, Bytes> {
        unsafe { self.hold_new(|roots| __glue::alloc_bytes_zeroed_raw(roots.ctx, len)) }
    }

    pub fn alloc_bigint(&mut self, value: BigInt) -> Handle<'s, BigInt> {
        self.alloc_owned(value)
    }

    pub(super) unsafe fn hold_new<T>(
        &mut self,
        create: impl FnOnce(Roots) -> RawVal,
    ) -> Handle<'s, T> {
        let raw = create(self.roots);
        Handle::new(unsafe { self.roots.hold(raw) })
    }
}

struct Scope {
    roots: Roots,
    outer: usize,
}

impl Scope {
    unsafe fn begin(roots: Roots) -> Self {
        let outer = if roots.op.is_null() {
            unsafe { ffi::baml_native_rt_root_mark(roots.ctx) }
        } else {
            unsafe { ffi::baml_native_rt_async_scope_begin(roots.op) as usize }
        };
        Self { roots, outer }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.roots.op.is_null() {
            unsafe { ffi::baml_native_rt_pop_roots_to(self.roots.ctx, self.outer) };
        } else {
            let outer = u32::try_from(self.outer).expect("it came from `begin`");
            unsafe { ffi::baml_native_rt_async_scope_end(self.roots.op, outer) };
        }
    }
}

pub struct RefMut<'b, 's, T> {
    baml: &'b mut Baml<'s>,
    slot: u32,
    _type: Names<T>,
}

impl<'s, T> RefMut<'_, 's, T> {
    pub fn read(&self) -> Ref<'_, T> {
        self.baml.get(&Handle::new(self.slot))
    }

    fn with_slot<R>(&mut self, f: impl FnOnce(Roots, usize) -> R) -> R {
        let roots = self.baml.roots;
        unsafe { roots.with_worker_slot(self.slot, |slot| f(roots, slot)) }
    }

    unsafe fn take<I: BamlType>(
        &mut self,
        take: impl FnOnce(Roots, usize, *mut RawVal) -> u8,
    ) -> Option<I::Held<'s>> {
        let mut raw = RawVal::NULL;
        let found = self.with_slot(|roots, slot| take(roots, slot, &raw mut raw));
        (found != 0).then(|| unsafe { I::Held::decode(self.baml.roots.holding(), raw) })
    }
}

pub(super) unsafe fn check_key(ctx: *mut BamlCtx) {
    let refused = unsafe { ffi::baml_native_rt_drop_exception(ctx) } != 0;
    assert!(
        !refused,
        "Rust cannot use this value as a key of a BAML map"
    );
}

unsafe fn inside<T: BamlType>(roots: Roots, slot: usize, part: Part) -> Expected {
    if T::EXACT {
        return Expected::UNKNOWN;
    }
    unsafe { Expected::of_object(roots, slot).part::<T>(roots, part, 0) }
}

impl<T: BamlType> RefMut<'_, '_, Array<T>> {
    pub fn push(&mut self, item: T::Arg<'_>) {
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            ffi::baml_native_rt_array_push(roots.ctx, list, &raw const item);
        });
    }

    #[must_use = "this is `false` if the index is out of range"]
    pub fn insert(&mut self, index: usize, item: T::Arg<'_>) -> bool {
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            ffi::baml_native_rt_array_insert(roots.ctx, list, index, &raw const item) != 0
        })
    }

    #[must_use = "this is `false` if the index is out of range"]
    pub fn set(&mut self, index: usize, item: T::Arg<'_>) -> bool {
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            ffi::baml_native_rt_array_set(roots.ctx, list, index, &raw const item) != 0
        })
    }
}

impl<'s, T: BamlType> RefMut<'_, 's, Array<T>> {
    pub fn pop(&mut self) -> Option<T::Held<'s>> {
        unsafe {
            self.take::<T>(|roots, list, out| ffi::baml_native_rt_array_pop(roots.ctx, list, out))
        }
    }

    pub fn remove(&mut self, index: usize) -> Option<T::Held<'s>> {
        unsafe {
            self.take::<T>(|roots, list, out| {
                ffi::baml_native_rt_array_remove(roots.ctx, list, index, out)
            })
        }
    }

    pub fn clear(&mut self) {
        self.with_slot(|roots, list| unsafe { ffi::baml_native_rt_array_clear(roots.ctx, list) });
    }
}

impl<'s, K: BamlType, V: BamlType> RefMut<'_, 's, Map<K, V>> {
    pub fn insert(&mut self, key: K::Arg<'_>, value: V::Arg<'_>) {
        self.with_slot(|roots, map| unsafe {
            let key = key.encode(roots, inside::<K>(roots, map, Part::Key));
            let key = __glue::push_root_raw(roots.ctx, key);
            let value = value.encode(roots, inside::<V>(roots, map, Part::Value));
            let key = __glue::get_root_raw(roots.ctx, key);
            ffi::baml_native_rt_map_set(roots.ctx, map, &raw const key, &raw const value);
            check_key(roots.ctx);
        });
    }

    pub fn remove(&mut self, key: K::Arg<'_>) -> Option<V::Held<'s>> {
        unsafe {
            self.take::<V>(|roots, map, out| {
                let key = key.encode(roots, Expected::UNKNOWN);
                let found = ffi::baml_native_rt_map_remove(roots.ctx, map, &raw const key, out);
                check_key(roots.ctx);
                found
            })
        }
    }

    pub fn clear(&mut self) {
        self.with_slot(|roots, map| unsafe { ffi::baml_native_rt_map_clear(roots.ctx, map) });
    }
}

impl RefMut<'_, '_, Bytes> {
    #[must_use = "this is `false` if the index is out of range"]
    pub fn set(&mut self, index: usize, byte: u8) -> bool {
        self.with_slot(|roots, bytes| unsafe {
            ffi::baml_native_rt_bytes_set(roots.ctx, bytes, index, byte) != 0
        })
    }

    #[must_use = "this is `false` if the bytes do not fit"]
    pub fn write_at(&mut self, offset: usize, bytes: &[u8]) -> bool {
        self.with_slot(|roots, slot| unsafe {
            ffi::baml_native_rt_bytes_write_at(roots.ctx, slot, offset, bytes.as_ptr(), bytes.len())
                != 0
        })
    }
}

impl<'b, 's, T: Class> Deref for RefMut<'b, 's, T> {
    type Target = T::FieldsMut<'b, 's>;

    fn deref(&self) -> &Self::Target {
        unsafe { &*std::ptr::from_ref(self).cast() }
    }
}

impl<T: Class> DerefMut for RefMut<'_, '_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *std::ptr::from_mut(self).cast() }
    }
}

impl<T: Class> RefMut<'_, '_, T> {
    #[doc(hidden)]
    pub unsafe fn set_field<F: BamlType>(&mut self, index: usize, value: F::Arg<'_>) {
        let roots = self.baml.roots;
        unsafe {
            let value = roots.with_worker_slot(self.slot, |object| {
                let expected = if F::EXACT {
                    Expected::UNKNOWN
                } else {
                    Expected::of_object(roots, object).part::<F>(roots, Part::Field, index)
                };
                value.encode(roots, expected)
            });
            __glue::instance_set_field(roots.ctx, roots.get(self.slot), index, value);
        }
    }
}

#[derive(Clone, Copy)]
pub struct Type<'s> {
    slot: Option<u32>,
    _scope: PhantomData<&'s ()>,
}

unsafe impl<'a> Decode<Reading<'a>> for Type<'a> {
    unsafe fn decode(_cx: Reading<'a>, _raw: RawVal) -> Self {
        Self {
            slot: None,
            _scope: PhantomData,
        }
    }
}

unsafe impl<'s> Decode<Holding<'s>> for Type<'s> {
    unsafe fn decode(cx: Holding<'s>, raw: RawVal) -> Self {
        Self {
            slot: Some(unsafe { cx.roots.hold(raw) }),
            _scope: PhantomData,
        }
    }
}

impl<'s> Type<'s> {
    fn with_slot<R>(self, baml: &Baml<'s>, f: impl FnOnce(usize) -> R) -> R {
        let slot = self
            .slot
            .expect("a function without `baml` has no use for a `Type`");
        unsafe { baml.roots.with_worker_slot(slot, f) }
    }

    fn parts<const N: usize>(
        self,
        baml: &Baml<'s>,
        find: impl FnOnce(usize, [*mut usize; N]) -> u8,
    ) -> Option<[Self; N]> {
        let ctx = baml.roots.ctx;
        let raws = self.with_slot(baml, |slot| {
            let mut slots = [0; N];
            let found = find(slot, slots.each_mut().map(std::ptr::from_mut));
            (found != 0).then(|| slots.map(|slot| unsafe { __glue::get_root_raw(ctx, slot) }))
        })?;
        Some(raws.map(|raw| unsafe { Self::decode(baml.roots.holding(), raw) }))
    }

    pub fn kind(self, baml: &Baml<'s>) -> TypeKind {
        self.with_slot(baml, |slot| {
            TypeKind::from_u8(unsafe { ffi::baml_native_rt_type_kind(baml.roots.ctx, slot) })
        })
    }

    pub fn display(self, baml: &Baml<'s>) -> String {
        self.with_slot(baml, |slot| unsafe {
            __glue::type_display(baml.roots.ctx, slot)
        })
    }

    pub fn admits<T>(self, baml: &mut Baml<'s>, value: &Handle<'_, T>) -> bool {
        let roots = baml.roots;
        self.with_slot(baml, |ty| {
            unsafe {
                let value = __glue::push_root_raw(roots.ctx, roots.get(value.slot));
                ffi::baml_native_rt_value_is_type(roots.ctx, value, ty) != 0
            }
        })
    }

    pub fn array_elem(self, baml: &mut Baml<'s>) -> Option<Self> {
        let ctx = baml.roots.ctx;
        let [item] = self.parts(baml, |slot, [item]| unsafe {
            ffi::baml_native_rt_type_array_elem(ctx, slot, item)
        })?;
        Some(item)
    }

    pub fn map_kv(self, baml: &mut Baml<'s>) -> Option<(Self, Self)> {
        let ctx = baml.roots.ctx;
        let [key, value] = self.parts(baml, |slot, [key, value]| unsafe {
            ffi::baml_native_rt_type_map_kv(ctx, slot, key, value)
        })?;
        Some((key, value))
    }
}
