//! What the JSON encoder ([`crate::json_encode`]) and the display formatter
//! ([`crate::display`]) share to walk a value: where they keep the values they
//! still need, and how they read a container's children.
//!
//! Both walkers are heap-allocated state machines, so nesting depth never uses
//! the Rust stack and a walk can stop at a class with a custom BAML hook, let
//! the hook run as an ordinary call, and carry on from the same place.

use std::{collections::HashSet, ptr::NonNull};

use bex2_abi::{
    OSWorker, array_storage_data_ptr, instance_slots_ptr, tuple_data_ptr, value_as_raw_ptr,
    value_layout,
};
use bex2_heap_types::{
    ArrayObject, ClassObject, InstanceObject, ObjectLayout, Ref, ThinPtr, TupleObject, Value,
};

use crate::ops::{
    HookKind, has_custom_structural_hook, snapshot_array_len_and_storage,
    snapshot_map_entries_rooted,
};

/// A stack of GC roots addressed by index.
///
/// A walk starts on the worker's own root stack ([`WorkerRoots`]). That stack
/// must be back at its old height before a hook runs, so a walk that reaches a
/// hook moves its roots, at the same indices, to a store that outlives the call
/// and continues there.
pub(crate) trait Roots {
    fn len(&self, w: &OSWorker) -> usize;
    fn get(&self, w: &OSWorker, idx: usize) -> Value;
    /// Pushes `val` and returns its index. May allocate.
    fn push(&self, w: &mut OSWorker, val: Value) -> usize;
    /// Pushes every key and value of the map at `r_map` (`k0, v0, k1, v1, …`)
    /// and returns the index of `k0` and the number of entries.
    fn push_map_entries(&self, w: &mut OSWorker, r_map: usize) -> (usize, usize);
    fn truncate(&self, w: &mut OSWorker, len: usize);
}

/// [`Roots`] on the worker's root stack, counted from the height it had when
/// this was made.
pub(crate) struct WorkerRoots {
    base: usize,
}

impl WorkerRoots {
    pub(crate) fn new(w: &OSWorker) -> Self {
        Self {
            base: w.root_mark(),
        }
    }
}

impl Roots for WorkerRoots {
    #[inline]
    fn len(&self, w: &OSWorker) -> usize {
        w.root_mark() - self.base
    }

    #[inline]
    fn get(&self, w: &OSWorker, idx: usize) -> Value {
        w.get_root(self.base + idx)
    }

    #[inline]
    fn push(&self, w: &mut OSWorker, val: Value) -> usize {
        w.push_root(val) - self.base
    }

    fn push_map_entries(&self, w: &mut OSWorker, r_map: usize) -> (usize, usize) {
        let first = self.len(w);
        // SAFETY: `r_map` is a live root holding a map.
        let entries = unsafe { snapshot_map_entries_rooted(w, self.base + r_map) };
        for &(k, v, _) in &entries {
            w.push_root(k);
            w.push_root(v);
        }
        (first, entries.len())
    }

    #[inline]
    fn truncate(&self, w: &mut OSWorker, len: usize) {
        w.pop_roots_to(self.base + len);
    }
}

/// Whether instances of generic classes are checked for hooks from specialized
/// or conditional impls.
///
/// That check needs the whole type algebra. `baml_wasm` proves at compile time
/// whether a program has any such hook, and installs the full codec if it does.
/// Without the full codec, [`HookLookup::ClassOnly`] still sees every hook
/// declared on a class itself.
#[derive(Clone, Copy)]
pub(crate) struct HookLookup(fn(&OSWorker, Ref<'_, ClassObject>, Value, HookKind) -> bool);

impl HookLookup {
    /// Every hook, those of generic impls included.
    pub(crate) fn all() -> Self {
        // SAFETY: walkers pass a live instance of the class.
        Self(|w, cls, val, kind| unsafe { has_custom_structural_hook(w, cls, val, kind) })
    }

    /// Only hooks declared on the class itself.
    pub(crate) fn class_only() -> Self {
        Self(|w, cls, _, kind| crate::ops::lookup_class_hook(w, cls, kind).is_some())
    }

    /// No hooks: every value gets its structural form.
    pub(crate) fn none() -> Self {
        Self(|_, _, _, _| false)
    }

    #[inline]
    pub(crate) fn has_hook(
        self,
        w: &OSWorker,
        cls: Ref<'_, ClassObject>,
        val: Value,
        kind: HookKind,
    ) -> bool {
        (self.0)(w, cls, val, kind)
    }
}

/// The current value of field `i` of `inst`, an instance of `cls`.
///
/// # Safety
/// `inst` must be a live `Instance` of `cls`, which has more than `i` fields.
pub(crate) unsafe fn instance_field(inst: Value, cls: Ref<'_, ClassObject>, i: usize) -> Value {
    let type_args = usize::from(*cls.type_args());
    unsafe { (*instance_slots_ptr(value_as_raw_ptr(inst)).add(type_args + i)).get_relaxed() }
}

/// The containers a walk is inside of, for finding cycles.
///
/// Holds root indices, because the collector moves objects. Short stacks are
/// scanned; deeper ones are also indexed by address, rebuilt after each
/// collection, so a list nested 100,000 levels deep stays linear.
pub(crate) struct ActiveContainers {
    roots: Vec<usize>,
    addrs: HashSet<usize>,
    gc_epoch: u64,
}

impl ActiveContainers {
    const SCAN_MAX: usize = 32;

    pub(crate) fn new() -> Self {
        Self {
            roots: Vec::new(),
            addrs: HashSet::new(),
            gc_epoch: 0,
        }
    }

    /// Enters the container at root `r`. Returns `false`, changing nothing, if
    /// the walk is already inside it.
    pub(crate) fn enter(&mut self, w: &OSWorker, roots: &impl Roots, r: usize) -> bool {
        let addr = value_as_raw_ptr(roots.get(w, r)) as usize;
        let addr_of = |&r: &usize| value_as_raw_ptr(roots.get(w, r)) as usize;
        if self.roots.len() < Self::SCAN_MAX {
            if self.roots.iter().any(|r| addr_of(r) == addr) {
                return false;
            }
        } else {
            let epoch = w.heap().gc_epoch();
            if self.addrs.len() != self.roots.len() || self.gc_epoch != epoch {
                self.addrs.clear();
                self.addrs.extend(self.roots.iter().map(addr_of));
                self.gc_epoch = epoch;
            }
            if !self.addrs.insert(addr) {
                return false;
            }
        }
        self.roots.push(r);
        true
    }

    /// Leaves the container entered last.
    pub(crate) fn leave(&mut self, w: &OSWorker, roots: &impl Roots) {
        if let Some(r) = self.roots.pop()
            && !self.addrs.is_empty()
        {
            // After a collection the address is stale and nothing is removed;
            // `enter` sees the new epoch and rebuilds.
            self.addrs
                .remove(&(value_as_raw_ptr(roots.get(w, r)) as usize));
        }
    }
}

/// What a walk steps through in order: the elements of an array or a tuple, or
/// the fields of an instance.
#[derive(Clone, Copy)]
pub(crate) enum Items {
    Array,
    Tuple,
    Fields { type_args: usize, count: usize },
}

impl Items {
    /// The items of `val`, or `None` for a value of any other layout.
    ///
    /// # Safety
    /// `val` must be live.
    pub(crate) unsafe fn of(val: Value) -> Option<Self> {
        match unsafe { value_layout(val) }? {
            ObjectLayout::Array => Some(Self::Array),
            ObjectLayout::Tuple => Some(Self::Tuple),
            ObjectLayout::Instance => {
                let inst = unsafe {
                    ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(
                        value_as_raw_ptr(val).cast(),
                    ))
                };
                let cls = unsafe { inst.as_ref().class().as_ref() };
                Some(Self::Fields {
                    type_args: usize::from(*cls.type_args()),
                    count: usize::from(*cls.field_count()),
                })
            }
            _ => None,
        }
    }

    /// How many items `val` has now, and item `i` if that is one of them. Only
    /// the length of an array can change.
    ///
    /// # Safety
    /// `val` must be live, and either the value `self` was made of or one of the
    /// same layout and, for an instance, the same class.
    pub(crate) unsafe fn at(self, val: Value, i: usize) -> (usize, Option<Value>) {
        let raw = value_as_raw_ptr(val);
        match self {
            Self::Array => {
                let (len, storage) =
                    unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
                let item = (i < len).then(|| unsafe {
                    (*array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()).add(i))
                        .get_relaxed()
                });
                (len, item)
            }
            Self::Tuple => {
                let len = unsafe {
                    *ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast()))
                        .as_ref()
                        .len()
                } as usize;
                let item = (i < len).then(|| unsafe { (*tuple_data_ptr(raw).add(i)).value });
                (len, item)
            }
            Self::Fields { type_args, count } => {
                let item = (i < count).then(|| unsafe {
                    (*instance_slots_ptr(raw).add(type_args + i)).get_relaxed()
                });
                (count, item)
            }
        }
    }
}

/// Element `i` of `arr`, or `None` past its current end.
///
/// # Safety
/// `arr` must be a live `Array`.
pub(crate) unsafe fn array_element(arr: Value, i: usize) -> Option<Value> {
    unsafe { Items::Array.at(arr, i) }.1
}

/// Element `i` of `tup`, or `None` past its end.
///
/// # Safety
/// `tup` must be a live `Tuple`.
pub(crate) unsafe fn tuple_element(tup: Value, i: usize) -> Option<Value> {
    unsafe { Items::Tuple.at(tup, i) }.1
}
