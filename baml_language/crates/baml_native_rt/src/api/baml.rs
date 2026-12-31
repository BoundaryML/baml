//! Creating and changing objects.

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

/// Access to BAML's objects. Objects can be created and changed, and the
/// collector may run whenever one is created.
pub struct Baml<'s> {
    pub(super) roots: Roots,
    _scope: PhantomData<fn(&'s ()) -> &'s ()>,
}

/// An object that stays valid when the collector moves it.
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

    /// The same object, without its type.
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
    /// # Safety
    /// `roots.ctx` must be the running worker, and `'s` must end before the
    /// entries that are added to `roots` are released.
    pub(super) const unsafe fn new(roots: Roots) -> Self {
        Self {
            roots,
            _scope: PhantomData,
        }
    }

    /// Opens an object for reading.
    pub fn get<T>(&self, handle: &Handle<'_, T>) -> Ref<'_, T> {
        // SAFETY: The handle's entry is still there, and holds a `T`. The
        // collector needs `&mut self`.
        unsafe { Ref::new(self.roots.get(handle.slot)) }
    }

    /// Opens an object for changing.
    pub fn get_mut<T>(&mut self, handle: &Handle<'_, T>) -> RefMut<'_, 's, T> {
        RefMut {
            slot: handle.slot,
            baml: self,
            _type: PhantomData,
        }
    }

    /// Turns a [`Ref`] into a handle, which can outlive it.
    pub fn handle<T>(&self, object: Ref<'_, T>) -> Handle<'s, T> {
        // SAFETY: A `Ref` is a live value, and adding a root does not collect.
        Handle::new(unsafe { self.roots.hold(object.raw) })
    }

    /// Lets the collector run if it is waiting.
    pub fn allow_gc(&mut self) {
        // SAFETY: `&mut self` means that no `Ref` is alive.
        unsafe { ffi::baml_native_rt_allow_gc(self.roots.ctx) };
    }

    /// Runs `f` and then releases the handles it made, except the one it returns.
    pub fn scoped<T>(
        &mut self,
        f: impl for<'sub> FnOnce(&mut Baml<'sub>) -> Handle<'sub, T>,
    ) -> Handle<'s, T> {
        // SAFETY: `'sub` ends with the call, so only the result is left of the
        // entries that are released, and nothing runs before it is held again.
        unsafe {
            let raw = {
                let _scope = Scope::begin(self.roots);
                let result = f(&mut Baml::new(self.roots));
                self.roots.get(result.slot)
            };
            Handle::new(self.roots.hold(raw))
        }
    }

    /// Creates the BAML object for a Rust value.
    pub fn alloc_owned<T: BamlType>(&mut self, value: impl IntoBaml<T>) -> Handle<'s, T> {
        // SAFETY: `&mut self` means that no `Ref` is alive, so `value` has none.
        unsafe {
            self.hold_new(|roots| {
                let _guard = __glue::RootMarkGuard::enter(roots.ctx);
                value.encode(roots, Expected::UNKNOWN)
            })
        }
    }

    pub fn alloc_str(&mut self, text: &str) -> Handle<'s, Str> {
        // SAFETY: As for `alloc_owned`.
        unsafe { self.hold_new(|roots| __glue::__ToRawVal::to_raw(text, roots.ctx)) }
    }

    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> Handle<'s, Bytes> {
        // SAFETY: As for `alloc_owned`.
        unsafe { self.hold_new(|roots| __glue::alloc_bytes_raw(roots.ctx, bytes)) }
    }

    /// # Panics
    /// If there is not enough memory.
    pub fn alloc_bytes_zeroed(&mut self, len: usize) -> Handle<'s, Bytes> {
        // SAFETY: As for `alloc_owned`.
        unsafe { self.hold_new(|roots| __glue::alloc_bytes_zeroed_raw(roots.ctx, len)) }
    }

    pub fn alloc_bigint(&mut self, value: BigInt) -> Handle<'s, BigInt> {
        self.alloc_owned(value)
    }

    /// # Safety
    /// `create` must return a `T`.
    pub(super) unsafe fn hold_new<T>(
        &mut self,
        create: impl FnOnce(Roots) -> RawVal,
    ) -> Handle<'s, T> {
        let raw = create(self.roots);
        Handle::new(unsafe { self.roots.hold(raw) })
    }
}

/// Releases the entries that were added since it began, also on a panic.
struct Scope {
    roots: Roots,
    /// What was there before, as the runtime describes it.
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

/// An object that is open for changes. [`Baml`] cannot be used meanwhile.
pub struct RefMut<'b, 's, T> {
    baml: &'b mut Baml<'s>,
    slot: u32,
    _type: Names<T>,
}

impl<'s, T> RefMut<'_, 's, T> {
    /// The object as it is now.
    pub fn read(&self) -> Ref<'_, T> {
        self.baml.get(&Handle::new(self.slot))
    }

    /// Gives `f` the root table and the object's index on the worker's stack.
    fn with_slot<R>(&mut self, f: impl FnOnce(Roots, usize) -> R) -> R {
        let roots = self.baml.roots;
        // SAFETY: `slot` came from a handle that is still valid.
        unsafe { roots.with_worker_slot(self.slot, |slot| f(roots, slot)) }
    }

    /// Takes the item that `take` writes, if it returns other than 0.
    ///
    /// # Safety
    /// `take` must write an `I`, or return 0.
    unsafe fn take<I: BamlType>(
        &mut self,
        take: impl FnOnce(Roots, usize, *mut RawVal) -> u8,
    ) -> Option<I::Held<'s>> {
        let mut raw = RawVal::NULL;
        let found = self.with_slot(|roots, slot| take(roots, slot, &raw mut raw));
        // SAFETY: Nothing ran since `take` that could move the item.
        (found != 0).then(|| unsafe { I::Held::decode(self.baml.roots.holding(), raw) })
    }
}

/// Panics if the runtime refused the key it was just given. Otherwise the
/// error would stay behind and show up in other BAML code.
pub(super) unsafe fn check_key(ctx: *mut BamlCtx) {
    let refused = unsafe { ffi::baml_native_rt_drop_exception(ctx) } != 0;
    assert!(
        !refused,
        "Rust cannot use this value as a key of a BAML map"
    );
}

/// The type that the list or map at `slot` has for a `T` inside it.
unsafe fn inside<T: BamlType>(roots: Roots, slot: usize, part: Part) -> Expected {
    if T::EXACT {
        return Expected::UNKNOWN;
    }
    unsafe { Expected::of_object(roots, slot).part::<T>(roots, part, 0) }
}

impl<T: BamlType> RefMut<'_, '_, Array<T>> {
    pub fn push(&mut self, item: T::Arg<'_>) {
        // SAFETY: The object is a list of `T`.
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            ffi::baml_native_rt_array_push(roots.ctx, list, &raw const item);
        });
    }

    /// Adds an item before index `index`. Returns `false` if that is out of range.
    #[must_use = "this is `false` if the index is out of range"]
    pub fn insert(&mut self, index: usize, item: T::Arg<'_>) -> bool {
        // SAFETY: The object is a list of `T`.
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            ffi::baml_native_rt_array_insert(roots.ctx, list, index, &raw const item) != 0
        })
    }

    /// Replaces the item at `index`. Returns `false` if that is out of range.
    #[must_use = "this is `false` if the index is out of range"]
    pub fn set(&mut self, index: usize, item: T::Arg<'_>) -> bool {
        // SAFETY: The object is a list of `T`.
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            ffi::baml_native_rt_array_set(roots.ctx, list, index, &raw const item) != 0
        })
    }
}

impl<'s, T: BamlType> RefMut<'_, 's, Array<T>> {
    /// Removes the last item.
    pub fn pop(&mut self) -> Option<T::Held<'s>> {
        // SAFETY: The object is a list of `T`.
        unsafe {
            self.take::<T>(|roots, list, out| ffi::baml_native_rt_array_pop(roots.ctx, list, out))
        }
    }

    /// Removes the item at `index`.
    pub fn remove(&mut self, index: usize) -> Option<T::Held<'s>> {
        // SAFETY: The object is a list of `T`.
        unsafe {
            self.take::<T>(|roots, list, out| {
                ffi::baml_native_rt_array_remove(roots.ctx, list, index, out)
            })
        }
    }

    pub fn clear(&mut self) {
        // SAFETY: The object is a list.
        self.with_slot(|roots, list| unsafe { ffi::baml_native_rt_array_clear(roots.ctx, list) });
    }
}

impl<'s, K: BamlType, V: BamlType> RefMut<'_, 's, Map<K, V>> {
    /// Sets the value of `key`, whether or not the map has it.
    pub fn insert(&mut self, key: K::Arg<'_>, value: V::Arg<'_>) {
        // SAFETY: The object is a map of `K` to `V`.
        self.with_slot(|roots, map| unsafe {
            let key = key.encode(roots, inside::<K>(roots, map, Part::Key));
            let key = __glue::push_root_raw(roots.ctx, key);
            let value = value.encode(roots, inside::<V>(roots, map, Part::Value));
            let key = __glue::get_root_raw(roots.ctx, key);
            ffi::baml_native_rt_map_set(roots.ctx, map, &raw const key, &raw const value);
            check_key(roots.ctx);
        });
    }

    /// Removes `key` and returns its value.
    pub fn remove(&mut self, key: K::Arg<'_>) -> Option<V::Held<'s>> {
        // SAFETY: The object is a map of `K` to `V`.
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
        // SAFETY: The object is a map.
        self.with_slot(|roots, map| unsafe { ffi::baml_native_rt_map_clear(roots.ctx, map) });
    }
}

impl RefMut<'_, '_, Bytes> {
    /// Replaces the byte at `index`. Returns `false` if that is out of range.
    #[must_use = "this is `false` if the index is out of range"]
    pub fn set(&mut self, index: usize, byte: u8) -> bool {
        // SAFETY: The object is a `uint8array`.
        self.with_slot(|roots, bytes| unsafe {
            ffi::baml_native_rt_bytes_set(roots.ctx, bytes, index, byte) != 0
        })
    }

    /// Writes `bytes` from index `offset` on. Returns `false`, and writes
    /// nothing, if they do not fit.
    #[must_use = "this is `false` if the bytes do not fit"]
    pub fn write_at(&mut self, offset: usize, bytes: &[u8]) -> bool {
        // SAFETY: The object is a `uint8array`.
        self.with_slot(|roots, slot| unsafe {
            ffi::baml_native_rt_bytes_write_at(roots.ctx, slot, offset, bytes.as_ptr(), bytes.len())
                != 0
        })
    }
}

impl<'b, 's, T: Class> Deref for RefMut<'b, 's, T> {
    type Target = T::FieldsMut<'b, 's>;

    fn deref(&self) -> &Self::Target {
        // SAFETY: `Class` requires `FieldsMut` to have the layout of `RefMut`.
        unsafe { &*std::ptr::from_ref(self).cast() }
    }
}

impl<T: Class> DerefMut for RefMut<'_, '_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: As for `deref`.
        unsafe { &mut *std::ptr::from_mut(self).cast() }
    }
}

impl<T: Class> RefMut<'_, '_, T> {
    /// # Safety
    /// Field `index` must have type `F`.
    #[doc(hidden)]
    pub unsafe fn set_field<F: BamlType>(&mut self, index: usize, value: F::Arg<'_>) {
        let roots = self.baml.roots;
        // SAFETY: The object is read after `encode`, which may move it.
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

/// The type that a type parameter stands for in this call.
///
/// Only code with a [`Baml`] can look at it.
#[derive(Clone, Copy)]
pub struct Type<'s> {
    /// `None` in a function without `baml`.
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
        // SAFETY: `slot` is an entry of this call's table.
        unsafe { baml.roots.with_worker_slot(slot, f) }
    }

    /// Reads the types that `find` put on the worker's stack.
    fn parts<const N: usize>(
        self,
        baml: &Baml<'s>,
        find: impl FnOnce(usize, [*mut usize; N]) -> u8,
    ) -> Option<[Self; N]> {
        let ctx = baml.roots.ctx;
        let raws = self.with_slot(baml, |slot| {
            let mut slots = [0; N];
            let found = find(slot, slots.each_mut().map(std::ptr::from_mut));
            // SAFETY: `find` set every slot if it found something.
            (found != 0).then(|| slots.map(|slot| unsafe { __glue::get_root_raw(ctx, slot) }))
        })?;
        // SAFETY: Nothing ran that could move the types.
        Some(raws.map(|raw| unsafe { Self::decode(baml.roots.holding(), raw) }))
    }

    pub fn kind(self, baml: &Baml<'s>) -> TypeKind {
        self.with_slot(baml, |slot| {
            // SAFETY: `slot` holds a type.
            TypeKind::from_u8(unsafe { ffi::baml_native_rt_type_kind(baml.roots.ctx, slot) })
        })
    }

    /// The type as it is written in BAML.
    pub fn display(self, baml: &Baml<'s>) -> String {
        // SAFETY: `slot` holds a type.
        self.with_slot(baml, |slot| unsafe {
            __glue::type_display(baml.roots.ctx, slot)
        })
    }

    /// Whether `value` fits this type.
    pub fn admits<T>(self, baml: &mut Baml<'s>, value: &Handle<'_, T>) -> bool {
        let roots = baml.roots;
        self.with_slot(baml, |ty| {
            // SAFETY: Both slots are entries of this call's table.
            unsafe {
                let value = __glue::push_root_raw(roots.ctx, roots.get(value.slot));
                ffi::baml_native_rt_value_is_type(roots.ctx, value, ty) != 0
            }
        })
    }

    /// `T` if this is `T[]`.
    pub fn array_elem(self, baml: &mut Baml<'s>) -> Option<Self> {
        let ctx = baml.roots.ctx;
        // SAFETY: `slot` holds a type, and `item` is valid for a write.
        let [item] = self.parts(baml, |slot, [item]| unsafe {
            ffi::baml_native_rt_type_array_elem(ctx, slot, item)
        })?;
        Some(item)
    }

    /// `K` and `V` if this is `map<K, V>`.
    pub fn map_kv(self, baml: &mut Baml<'s>) -> Option<(Self, Self)> {
        let ctx = baml.roots.ctx;
        // SAFETY: As for `array_elem`.
        let [key, value] = self.parts(baml, |slot, [key, value]| unsafe {
            ffi::baml_native_rt_type_map_kv(ctx, slot, key, value)
        })?;
        Some((key, value))
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::ptr;

    use bex2_abi::OSWorker;
    use bex2_heap::StackMaps;

    use super::*;
    use crate::BamlStr;

    fn with_baml(test: impl FnOnce(&mut Baml<'_>)) {
        let mut worker = OSWorker::new_standalone(0, StackMaps::empty(), ptr::null());
        let ctx = ptr::from_mut(&mut *worker).cast::<BamlCtx>();
        let _guard = unsafe { __glue::RootMarkGuard::enter(ctx) };
        // SAFETY: `worker` outlives the call, and its roots are released after it.
        test(&mut unsafe {
            Baml::new(Roots {
                ctx,
                op: ptr::null_mut(),
            })
        });
    }

    #[test]
    fn bytes_change_in_place_without_changing_kept_copies() {
        with_baml(|baml| {
            let buf = baml.alloc_bytes_zeroed(4);
            assert_eq!(&*baml.get(&buf).keep(), &[0, 0, 0, 0]);
            assert!(baml.get_mut(&buf).set(1, 0xAB));
            assert!(!baml.get_mut(&buf).set(4, 0xFF));
            let kept = baml.get(&buf).keep();
            assert_eq!(&*kept, &[0, 0xAB, 0, 0]);
            // `kept` shares the storage, so this has to copy it first.
            assert!(baml.get_mut(&buf).write_at(2, &[0xCD, 0xEF]));
            assert!(!baml.get_mut(&buf).write_at(3, &[1, 2]));
            assert_eq!(&*kept, &[0, 0xAB, 0, 0]);
            assert_eq!(&*baml.get(&buf).keep(), &[0, 0xAB, 0xCD, 0xEF]);
        });
    }

    #[test]
    fn lists_change_in_place() {
        with_baml(|baml| {
            let list = baml.alloc_owned::<Array<i64>>(Vec::<i64>::new());
            let mut open = baml.get_mut(&list);
            open.push(10);
            open.push(20);
            assert!(open.set(1, 30));
            assert!(!open.set(99, 40));
            assert!(open.insert(0, 5));
            assert!(!open.insert(99, 6));
            assert_eq!(open.read().iter().collect::<Vec<_>>(), [5, 10, 30]);
            assert_eq!(open.pop(), Some(30));
            assert_eq!(open.remove(0), Some(5));
            assert_eq!(open.remove(9), None);
            open.clear();
            assert_eq!(open.pop(), None);
            assert!(baml.get(&list).is_empty());
        });
    }

    #[test]
    fn maps_change_in_place() {
        with_baml(|baml| {
            let map = baml.alloc_owned::<Map<Str, i64>>(Vec::<(BamlStr, i64)>::new());
            let mut open = baml.get_mut(&map);
            open.insert("k".into(), 7);
            assert_eq!(open.read().get("k"), Some(7));
            open.insert("k".into(), 8);
            assert_eq!(open.read().len(), 1);
            assert_eq!(open.remove("k".into()), Some(8));
            assert_eq!(open.remove("k".into()), None);
            assert_eq!(open.read().get("k"), None);
            open.insert("k".into(), 7);
            open.clear();
            assert_eq!(baml.get(&map).len(), 0);
        });
    }
}
