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
    gc_core::{RootMarkGuard, TableScope, TableSlot, WorkerRoots},
};

/// Access to BAML's objects. Objects can be created and changed, and the
/// collector may run whenever one is created.
#[repr(transparent)]
pub struct Baml<'s> {
    scope: TableScope<'s>,
}

/// An object that stays valid when the collector moves it.
pub struct Handle<'s, T> {
    pub(super) slot: TableSlot<'s>,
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
    pub(super) const fn from_slot(slot: TableSlot<'s>) -> Self {
        Self {
            slot,
            _type: PhantomData,
        }
    }

    pub(super) const fn new(slot: u32) -> Self {
        Self::from_slot(TableSlot::from_raw(slot))
    }

    /// The same object, without its type.
    pub const fn into_any(self) -> Handle<'s, Any> {
        Handle::from_slot(self.slot)
    }
}

unsafe impl<'s, T> Decode<Holding<'s>> for Handle<'s, T> {
    unsafe fn decode(cx: Holding<'s>, raw: RawVal) -> Self {
        Self::new(unsafe { cx.roots.hold(raw) })
    }
}

impl<'s> Baml<'s> {
    /// # Safety
    /// `roots.ctx()` must be the running worker, and `'s` must end before the
    /// entries that are added to `roots` are released.
    pub(super) const unsafe fn new(roots: Roots) -> Self {
        Self {
            scope: unsafe { TableScope::new(roots.table()) },
        }
    }

    pub(super) const fn from_scope_mut<'a>(scope: &'a mut TableScope<'s>) -> &'a mut Self {
        // SAFETY: `Baml<'s>` is `#[repr(transparent)]` over `TableScope<'s>`.
        unsafe { &mut *std::ptr::from_mut(scope).cast::<Self>() }
    }

    #[inline]
    const fn roots(&self) -> Roots {
        Roots::from_table(self.scope.table())
    }

    /// Opens an object for reading.
    pub fn get<T>(&self, handle: &Handle<'_, T>) -> Ref<'_, T> {
        Ref::from_core(self.scope.get(handle.slot))
    }

    /// Opens an object for changing.
    pub fn get_mut<T>(&mut self, handle: &Handle<'_, T>) -> RefMut<'_, 's, T> {
        RefMut {
            slot: handle.slot.raw(),
            baml: self,
            _type: PhantomData,
        }
    }

    /// Turns a [`Ref`] into a handle, which can outlive it.
    pub fn handle<T>(&self, object: Ref<'_, T>) -> Handle<'s, T> {
        Handle::from_slot(self.scope.hold(object.core()))
    }

    /// Lets the collector run if it is waiting.
    pub fn allow_gc(&mut self) {
        self.scope.allow_gc();
    }

    /// Runs `f` and then releases the handles it made, except the one it returns.
    pub fn scoped<T>(
        &mut self,
        f: impl for<'sub> FnOnce(&mut Baml<'sub>) -> Handle<'sub, T>,
    ) -> Handle<'s, T> {
        Handle::from_slot(self.scope.scoped(|sub| f(Baml::from_scope_mut(sub)).slot))
    }

    /// Creates the BAML object for a Rust value.
    pub fn alloc_owned<T: BamlType>(&mut self, value: impl IntoBaml<T>) -> Handle<'s, T> {
        // SAFETY: `&mut self` means that no `Ref` is alive, so `value` has none.
        unsafe {
            self.hold_new(|roots| {
                let _guard = RootMarkGuard::enter(roots.ctx());
                value.encode(roots, Expected::UNKNOWN)
            })
        }
    }

    pub fn alloc_str(&mut self, text: &str) -> Handle<'s, Str> {
        // SAFETY: As for `alloc_owned`.
        unsafe { self.hold_new(|roots| roots.worker_roots().alloc_string(text)) }
    }

    pub fn alloc_bytes(&mut self, bytes: &[u8]) -> Handle<'s, Bytes> {
        // SAFETY: As for `alloc_owned`.
        unsafe { self.hold_new(|roots| roots.worker_roots().alloc_bytes(bytes)) }
    }

    /// # Panics
    /// If there is not enough memory.
    pub fn alloc_bytes_zeroed(&mut self, len: usize) -> Handle<'s, Bytes> {
        // SAFETY: As for `alloc_owned`.
        unsafe { self.hold_new(|roots| roots.worker_roots().alloc_bytes_zeroed(len)) }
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
        Handle::from_slot(unsafe {
            self.scope
                .hold_new(|table| create(Roots::from_table(table)))
        })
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

    fn with_slot<R>(&mut self, f: impl FnOnce(Roots, usize) -> R) -> R {
        let roots = self.baml.roots();
        // SAFETY: `slot` came from a handle that is still valid.
        unsafe { roots.with_worker_slot(self.slot, |slot| f(roots, slot)) }
    }

    /// Takes the item that `take` returns, if any.
    ///
    /// # Safety
    /// `take` must return a live `I` or `None`.
    unsafe fn take<I: BamlType>(
        &mut self,
        take: impl FnOnce(Roots, usize) -> Option<RawVal>,
    ) -> Option<I::Held<'s>> {
        let raw = self.with_slot(take)?;
        // SAFETY: Nothing ran since `take` that could move the item.
        Some(unsafe { I::Held::decode(self.baml.roots().holding(), raw) })
    }
}

/// Panics if the runtime refused the key it was just given. Otherwise the
/// error would stay behind and show up in other BAML code.
pub(super) unsafe fn check_key(worker: WorkerRoots) {
    let refused = unsafe { worker.drop_exception() };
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
        // SAFETY: The object is a list of `T`.
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            roots.worker_roots().array_push(list, item);
        });
    }

    /// Adds an item before index `index`. Returns `false` if that is out of range.
    #[must_use = "this is `false` if the index is out of range"]
    pub fn insert(&mut self, index: usize, item: T::Arg<'_>) -> bool {
        // SAFETY: The object is a list of `T`.
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            roots.worker_roots().array_insert(list, index, item)
        })
    }

    /// Replaces the item at `index`. Returns `false` if that is out of range.
    #[must_use = "this is `false` if the index is out of range"]
    pub fn set(&mut self, index: usize, item: T::Arg<'_>) -> bool {
        // SAFETY: The object is a list of `T`.
        self.with_slot(|roots, list| unsafe {
            let item = item.encode(roots, inside::<T>(roots, list, Part::Item));
            roots.worker_roots().array_set(list, index, item)
        })
    }
}

impl<'s, T: BamlType> RefMut<'_, 's, Array<T>> {
    /// Removes the last item.
    pub fn pop(&mut self) -> Option<T::Held<'s>> {
        // SAFETY: The object is a list of `T`.
        unsafe { self.take::<T>(|roots, list| roots.worker_roots().array_pop(list)) }
    }

    /// Removes the item at `index`.
    pub fn remove(&mut self, index: usize) -> Option<T::Held<'s>> {
        // SAFETY: The object is a list of `T`.
        unsafe { self.take::<T>(|roots, list| roots.worker_roots().array_remove(list, index)) }
    }

    pub fn clear(&mut self) {
        // SAFETY: The object is a list.
        self.with_slot(|roots, list| unsafe { roots.worker_roots().array_clear(list) });
    }
}

impl<'s, K: BamlType, V: BamlType> RefMut<'_, 's, Map<K, V>> {
    /// Sets the value of `key`, whether or not the map has it.
    pub fn insert(&mut self, key: K::Arg<'_>, value: V::Arg<'_>) {
        // SAFETY: The object is a map of `K` to `V`.
        self.with_slot(|roots, map| unsafe {
            let worker = roots.worker_roots();
            let key = key.encode(roots, inside::<K>(roots, map, Part::Key));
            let key = worker.push(key);
            let value = value.encode(roots, inside::<V>(roots, map, Part::Value));
            let key = worker.get(key);
            worker.map_set(map, key, value);
            check_key(worker);
        });
    }

    /// Removes `key` and returns its value.
    pub fn remove(&mut self, key: K::Arg<'_>) -> Option<V::Held<'s>> {
        // SAFETY: The object is a map of `K` to `V`.
        unsafe {
            self.take::<V>(|roots, map| {
                let worker = roots.worker_roots();
                let key = key.encode(roots, Expected::UNKNOWN);
                let found = worker.map_remove(map, key);
                check_key(worker);
                found
            })
        }
    }

    pub fn clear(&mut self) {
        // SAFETY: The object is a map.
        self.with_slot(|roots, map| unsafe { roots.worker_roots().map_clear(map) });
    }
}

impl RefMut<'_, '_, Bytes> {
    /// Replaces the byte at `index`. Returns `false` if that is out of range.
    #[must_use = "this is `false` if the index is out of range"]
    pub fn set(&mut self, index: usize, byte: u8) -> bool {
        // SAFETY: The object is a `uint8array`.
        self.with_slot(|roots, bytes| unsafe { roots.worker_roots().bytes_set(bytes, index, byte) })
    }

    /// Writes `bytes` from index `offset` on. Returns `false`, and writes
    /// nothing, if they do not fit.
    #[must_use = "this is `false` if the bytes do not fit"]
    pub fn write_at(&mut self, offset: usize, bytes: &[u8]) -> bool {
        // SAFETY: The object is a `uint8array`.
        self.with_slot(|roots, slot| unsafe {
            roots.worker_roots().bytes_write_at(slot, offset, bytes)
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
        let roots = self.baml.roots();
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
            __glue::instance_set_field(roots.ctx(), roots.get(self.slot), index, value);
        }
    }
}

/// The type that a type parameter stands for in this call.
///
/// Only code with a [`Baml`] can look at it.
#[derive(Clone, Copy)]
pub struct Type<'s> {
    slot: Option<TableSlot<'s>>,
}

unsafe impl<'a> Decode<Reading<'a>> for Type<'a> {
    unsafe fn decode(_cx: Reading<'a>, _raw: RawVal) -> Self {
        Self { slot: None }
    }
}

unsafe impl<'s> Decode<Holding<'s>> for Type<'s> {
    unsafe fn decode(cx: Holding<'s>, raw: RawVal) -> Self {
        Self {
            slot: Some(TableSlot::from_raw(unsafe { cx.roots.hold(raw) })),
        }
    }
}

impl<'s> Type<'s> {
    fn slot(self) -> TableSlot<'s> {
        self.slot
            .expect("a function without `baml` has no use for a `Type`")
    }

    pub fn kind(self, baml: &Baml<'s>) -> TypeKind {
        // SAFETY: `slot` holds a type in this call's root table.
        unsafe { baml.scope.table().type_kind(self.slot().raw()) }
    }

    /// The type as it is written in BAML.
    pub fn display(self, baml: &Baml<'s>) -> String {
        // SAFETY: `slot` holds a type in this call's root table.
        unsafe { baml.scope.table().type_display(self.slot().raw()) }
    }

    /// Whether `value` fits this type.
    pub fn admits<T>(self, baml: &mut Baml<'s>, value: &Handle<'_, T>) -> bool {
        // SAFETY: Both slots are entries of this call's root table.
        unsafe {
            baml.scope
                .table()
                .value_is_type(value.slot.raw(), self.slot().raw())
        }
    }

    /// `T` if this is `T[]`.
    pub fn array_elem(self, baml: &mut Baml<'s>) -> Option<Self> {
        // SAFETY: `slot` holds a type in this call's root table.
        let elem = unsafe { baml.scope.table().type_array_elem(self.slot().raw()) }?;
        Some(Self {
            slot: Some(TableSlot::from_raw(elem)),
        })
    }

    /// `K` and `V` if this is `map<K, V>`.
    pub fn map_kv(self, baml: &mut Baml<'s>) -> Option<(Self, Self)> {
        // SAFETY: `slot` holds a type in this call's root table.
        let (k, v) = unsafe { baml.scope.table().type_map_kv(self.slot().raw()) }?;
        Some((
            Self {
                slot: Some(TableSlot::from_raw(k)),
            },
            Self {
                slot: Some(TableSlot::from_raw(v)),
            },
        ))
    }
}
