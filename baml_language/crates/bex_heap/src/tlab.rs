//! Thread-Local Allocation Buffer (TLAB) for per-VM allocation.
//!
//! Each VM owns a block of Gen0 cells and bump-allocates every object from it.
//! A block's words spend the GC budget when the block is taken; what each
//! object keeps alive outside its cell is measured as it is allocated and kept
//! in a local balance, which is settled with the budget in quanta, at every
//! refill, when the owner asks, and when the TLAB is dropped. Ordinary yields
//! preserve unused capacity.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use bex_vm_types::{
    AllocDebt, ClassLayout, HeapPtr, InstanceRef, Meter, OBJECT_CELL_WORDS, Object, RealizedTy,
    TypeHead, Value,
    types::{Array, Map, TypeValue, Variant},
};
use indexmap::IndexMap;

use crate::BexHeap;

/// Words in a TLAB's first block of Gen0 cells: room for 32 object cells,
/// so a VM that barely allocates holds little. Each later block doubles, up
/// to [`MAX_BLOCK_WORDS`]; a cell larger than the next block gets a block of
/// its own size.
pub(crate) const FIRST_BLOCK_WORDS: usize = 32 * OBJECT_CELL_WORDS;

/// Words in a TLAB's largest block of Gen0 cells: room for 1024 object
/// cells. The first block size divides it, so blocks tile a chunk.
pub(crate) const MAX_BLOCK_WORDS: usize = 1024 * OBJECT_CELL_WORDS;

/// The unallocated rest of a TLAB's block of cells.
#[derive(Clone, Copy)]
struct CellBlock {
    next: *mut AtomicU64,
    end: *mut AtomicU64,
}

impl CellBlock {
    const EMPTY: Self = Self {
        next: std::ptr::null_mut(),
        end: std::ptr::null_mut(),
    };

    fn words_left(self) -> usize {
        (self.end.addr() - self.next.addr()) / size_of::<u64>()
    }
}

// SAFETY: a block is reserved for one TLAB alone, which carries it along
// when it moves to another thread.
#[allow(unsafe_code)]
unsafe impl Send for CellBlock {}

/// Payload bytes an allocator may hold unsettled before it settles with the
/// shared budget. Settling is one shared atomic update, so this bounds both
/// how often that happens and how far spending can lag behind allocation.
pub const SETTLE_QUANTUM: isize = 64 * 1024;

/// Thread-Local Allocation Buffer for a BEX VM.
///
/// A TLAB provides fast, lock-free allocation within an exclusive heap region.
/// This is the same strategy used by the JVM, CLR, and Go runtime.
///
/// # Allocation Strategy
///
/// ```text
/// ┌────────────────────────────────────────────────────────────┐
/// │ [cell] [cell ] [cell] [free words] ...          [free]     │
/// │ ◄──── allocated ────► ◄────── available ─────────────►     │
/// │                       ▲                              ▲     │
/// │                   cells.next                    cells.end  │
/// └────────────────────────────────────────────────────────────┘
/// ```
///
/// # Performance
///
/// Object placement uses an exclusive bump pointer. Reservations update the shared
/// allocation budget; no collection runs here.
/// Refill reserves another region from the heap.
///
/// # Example
///
/// ```ignore
/// let heap = BexHeap::new(compile_time_objects);
/// let mut tlab = Tlab::new(Arc::clone(&heap));
///
/// // Fast allocation - just bumps pointer
/// let ptr1 = tlab.alloc_string("hello".to_string());
/// let ptr2 = tlab.alloc_array(bex_vm_types::RealizedTy::int(), vec![Value::int(1), Value::int(2)]);
///
/// // When chunk exhausted, refill gets a new region
/// for _ in 0..2000 {
///     tlab.alloc_string("item".to_string()); // Auto-refills as needed
/// }
/// ```
pub struct Tlab {
    cells: CellBlock,
    /// Words in the next block, or zero before the first: the first size
    /// is taken twice, so cumulative blocks stay powers of two.
    next_block_words: usize,

    /// Reference to the shared heap.
    heap: Arc<BexHeap>,

    /// Payload bytes allocated (less released) since the last settlement.
    debt: AllocDebt,

    /// The heap's full-collection count when `debt` last started from zero.
    /// A full collection takes a census of everything, so a balance that
    /// predates one is already counted and must be discarded, not settled.
    debt_epoch: usize,

    /// Set when a settlement by this TLAB took spending over the budget, until
    /// the owner reads it with [`Self::take_budget_crossed`].
    budget_crossed: bool,
}

impl Tlab {
    /// Create a new TLAB with an initial chunk eagerly reserved from the
    /// heap.
    ///
    /// **Avoid in production code paths.** Reserving a chunk here happens
    /// outside any [`HeapPermitManager`](crate::HeapPermitManager) permit;
    /// if a concurrent GC clears Gen0 before the caller registers as a
    /// holder and acquires its permit, this TLAB's cursor is left pointing
    /// into a freed/cleared region, and subsequent allocations write through
    /// it: undefined behaviour.
    ///
    /// Permit-managed holders (`BexVm`, `FutureManagerInner`, …) must use
    /// [`Tlab::new_empty`] so the first refill happens under a held permit.
    /// `Tlab::new` is retained for standalone heap tests that exercise
    /// TLAB mechanics without the permit infrastructure (those tests
    /// guarantee single-threaded access).
    pub fn new(heap: Arc<BexHeap>) -> Self {
        let mut tlab = Self::new_empty(heap);
        tlab.refill_cells(0);
        tlab
    }

    /// Create a TLAB without allocating an initial chunk.
    ///
    /// The first allocation will trigger a refill. This is the right
    /// constructor for permit-managed holders: it defers the
    /// first block reservation until the holder has been registered with
    /// [`HeapPermitManager`](crate::HeapPermitManager) and acquired its
    /// permit, so a concurrent GC cannot strand the TLAB cursor.
    pub fn new_empty(heap: Arc<BexHeap>) -> Self {
        Self {
            cells: CellBlock::EMPTY,
            next_block_words: 0,
            debt: AllocDebt::new(),
            debt_epoch: heap.gc_budget().full_collections,
            budget_crossed: false,
            heap,
        }
    }

    /// Charge `obj`'s footprint to this allocator's account.
    fn charge(&mut self, obj: &mut Object) {
        let mut charge = Meter::charge();
        obj.measure(&mut charge);
        self.debt.grow(charge.total());
        if self.debt.balance().unsigned_abs() >= SETTLE_QUANTUM.unsigned_abs() {
            self.flush_alloc_debt();
        }
    }

    /// Allocate an object in a cell of its own, returning a HeapPtr to it.
    ///
    /// This is the fast path - just bump the pointer and write.
    /// If the current block is exhausted, refill from the heap.
    #[inline]
    pub fn alloc(&mut self, mut obj: Object) -> HeapPtr {
        assert!(
            !matches!(obj, Object::Instance),
            "an instance is allocated as a cell"
        );
        debug_assert!(
            !matches!(obj, Object::Float(f) if Value::try_inline_float(f).is_some()),
            "a float with an inline encoding must not be boxed; use float_value"
        );
        debug_assert!(
            !matches!(obj, Object::Int(i) if Value::fits_inline(i)),
            "an int with an inline encoding must not be boxed; use int_value"
        );
        // SAFETY: the allocating VM holds a heap permit, so an instance's
        // class object is live.
        unsafe { debug_assert_rust_instance_fits(&obj) };
        // BEP-042: a `rust class` instance of a class with a finalizer joins
        // the collector's finalizable list, as `alloc_instance` registers a
        // field-backed one. Checked before the write moves `obj`.
        // SAFETY: as above.
        let finalizable = unsafe { BexHeap::needs_finalizer_registration(&obj) };
        self.charge(&mut obj);
        let cell = self.alloc_cell(OBJECT_CELL_WORDS);

        // SAFETY: the cell was just carved for this object alone; the pointer
        // names the object written into it.
        let ptr = unsafe {
            self.heap
                .make_heap_ptr(crate::cell_space::write_object_cell(cell, obj))
        };
        if finalizable {
            self.heap.register_finalizable(ptr);
        }
        ptr
    }

    /// Assign a fresh telemetry identity without registering a weak reference.
    /// Call-path creation registers the completed definition on first observation.
    /// Like allocation, this requires the caller to exclude GC.
    pub fn alloc_function(
        &mut self,
        mut function: Box<bex_vm_types::Function>,
    ) -> Result<HeapPtr, btel_types::FunctionIdExhausted> {
        function.telemetry_function_id = Some(self.heap.functions.allocate_id()?);
        function.telemetry_registration = btel_types::FunctionRegistration::default();
        Ok(self.alloc(Object::Function(function)))
    }

    /// Reserve a slot: an address with no object behind it yet. See
    /// [`Reservation`].
    pub fn reserve(&mut self) -> Reservation {
        Reservation {
            ptr: self.alloc(Object::Tombstone),
        }
    }

    /// Fill a reserved slot with `obj`, charged like an allocation. Returns
    /// the address the reservation promised.
    ///
    /// # Safety
    ///
    /// No collection may have run since `reservation` was made: a collection
    /// frees or reuses the nursery slot it names. Holding the heap permit from
    /// `reserve` to `publish`, with no safepoint in between, guarantees that.
    /// `reservation` must come from a TLAB of this heap.
    pub unsafe fn publish(&mut self, reservation: Reservation, mut obj: Object) -> HeapPtr {
        self.charge(&mut obj);
        // SAFETY: the publishing VM holds a heap permit, so an instance's
        // class object is live.
        unsafe { debug_assert_rust_instance_fits(&obj) };
        let finalizable = crate::Finalizable::of(&obj);
        let ptr = reservation.ptr;
        // SAFETY: the caller guarantees the slot is still the one reserved. It
        // holds a tombstone, which nothing reads: the only references to it are
        // addresses, so no borrow of its contents exists while it is replaced.
        let slot = unsafe { ptr.get_mut() };
        debug_assert!(
            matches!(slot, Object::Tombstone),
            "a reserved slot is published once"
        );
        *slot = obj;
        // Publishing rewrites the tombstone in place, so the finalizable list
        // hears of it as of any other rewrite.
        self.heap
            .note_rewrite(crate::Finalizable::Neither, finalizable);
        ptr
    }

    /// [`Self::publish`] for a function, which takes its telemetry identity
    /// here just as [`Self::alloc_function`] gives it at allocation.
    ///
    /// # Safety
    ///
    /// As for [`Self::publish`].
    pub unsafe fn publish_function(
        &mut self,
        reservation: Reservation,
        mut function: Box<bex_vm_types::Function>,
    ) -> Result<HeapPtr, btel_types::FunctionIdExhausted> {
        function.telemetry_function_id = Some(self.heap.functions.allocate_id()?);
        function.telemetry_registration = btel_types::FunctionRegistration::default();
        // SAFETY: the caller upholds `publish`'s contract.
        Ok(unsafe { self.publish(reservation, Object::Function(function)) })
    }

    /// The `Value` of a float: inline when it has an inline encoding,
    /// otherwise a fresh `Object::Float` box (NaN, `±inf`, extreme
    /// magnitudes). The one way to build a float value, which keeps the
    /// representation canonical — see [`Value`].
    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn float_value(&mut self, f: f64) -> Value {
        match Value::try_inline_float(f) {
            Some(v) => v,
            None => self.box_float(f),
        }
    }

    #[cold]
    #[inline(never)]
    fn box_float(&mut self, f: f64) -> Value {
        Value::object(self.alloc(Object::Float(f)))
    }

    /// The `Value` of an int: inline when it fits the inline range, otherwise
    /// a fresh `Object::Int` box. The one way to build an int of arbitrary
    /// magnitude, which keeps the representation canonical — see [`Value`].
    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn int_value(&mut self, i: i64) -> Value {
        match Value::try_inline_int(i) {
            Some(v) => v,
            None => self.box_int(i),
        }
    }

    #[cold]
    #[inline(never)]
    fn box_int(&mut self, i: i64) -> Value {
        Value::object(self.alloc(Object::Int(i)))
    }

    /// Allocate a string object.
    #[inline]
    pub fn alloc_string(&mut self, s: impl Into<bex_str::BexStr>) -> HeapPtr {
        self.alloc(Object::String(s.into()))
    }

    /// Allocate an array object whose elements have static type `element_ty`.
    #[inline]
    pub fn alloc_array(
        &mut self,
        element_ty: bex_vm_types::RealizedTy,
        values: Vec<Value>,
    ) -> HeapPtr {
        self.alloc(Object::Array(Array::new(element_ty, values)))
    }

    #[inline]
    pub fn alloc_tuple(&mut self, tuple: bex_vm_types::Tuple) -> HeapPtr {
        self.alloc(Object::Tuple(tuple))
    }

    /// Allocate a map object whose keys/values have static types `key_ty`/`value_ty`.
    #[inline]
    pub fn alloc_map(
        &mut self,
        key_ty: bex_vm_types::RealizedTy,
        value_ty: bex_vm_types::RealizedTy,
        values: IndexMap<bex_str::BexStr, Value>,
    ) -> HeapPtr {
        let values =
            bex_vm_types::MapData::from_hashed_entries(values.into_iter().map(|(key, value)| {
                let hash = bex_vm_types::map_string_hash(&key);
                (hash, Value::object(self.alloc_string(key)), value)
            }));
        self.alloc(Object::Map(Map::new(key_ty, value_ty, values)))
    }

    /// Allocate an instance with no class type args.
    #[inline]
    pub fn alloc_instance(&mut self, class: HeapPtr, fields: Vec<Value>) -> HeapPtr {
        self.alloc_instance_with_type_args(class, Box::new([]), fields)
    }

    /// Allocate an instance carrying its concrete class type args (De Bruijn
    /// order), with `fields` in declaration order.
    ///
    /// # Panics
    ///
    /// When `fields` does not match the class: a constructor that builds an
    /// instance from values of the wrong kind is a bug, never stored.
    pub fn alloc_instance_with_type_args(
        &mut self,
        class: HeapPtr,
        type_args: Box<[RealizedTy]>,
        fields: Vec<Value>,
    ) -> HeapPtr {
        let instance = self.alloc_instance_zeroed(class, type_args);
        assert_eq!(fields.len(), instance.field_len(), "fields for {class:?}");
        for (field, value) in fields.into_iter().enumerate() {
            if let Err(mismatch) = instance.store_relaxed(field, value) {
                panic!("building an instance of {class:?}: {mismatch:?}");
            }
        }
        self.instance_ptr(instance)
    }

    /// Allocate an instance of `class` whose fields are all zero: null in a
    /// value slot, 0, 0.0 or false in a raw one. The caller stores them.
    pub fn alloc_instance_zeroed(
        &mut self,
        class: HeapPtr,
        type_args: Box<[RealizedTy]>,
    ) -> InstanceRef {
        // SAFETY: the allocating VM holds a heap permit, so the class is live.
        let Object::Class(declaration) = (unsafe { class.get() }) else {
            panic!("instantiating {class:?}, which is not a class");
        };
        let layout = ClassLayout::of(declaration);
        let type_args = match layout.type_args_slot() {
            Some(slot) if !type_args.is_empty() => {
                let head = TypeHead::new(class, declaration.type_tag);
                let ty = TypeValue::new(RealizedTy::Class(head, type_args));
                Some((slot, Value::object(self.alloc_type(ty))))
            }
            _ => None,
        };
        // SAFETY: the cell was just carved for this instance alone.
        let instance = unsafe { InstanceRef::from_cell(self.alloc_cell(layout.words())) };
        unsafe { instance.set_class(class) };
        if let Some((slot, value)) = type_args {
            // SAFETY: the layout gives a generic class this type-args slot.
            unsafe { instance.set_slot_value(slot, value) };
        }
        if declaration.cleanup.is_some() {
            self.heap.register_finalizable(self.instance_ptr(instance));
        }
        instance
    }

    /// Allocate an instance of `class` holding `words`, each already in its
    /// slot's encoding: compiled code's allocation, with nothing to decide at
    /// run time.
    ///
    /// # Safety
    ///
    /// `class` is a live class with no class type arguments and no finalizer,
    /// whose layout is a header and exactly `N` field words.
    #[inline(always)]
    pub unsafe fn alloc_plain_instance<const N: usize>(
        &mut self,
        class: HeapPtr,
        words: [u64; N],
    ) -> HeapPtr {
        #[cfg(debug_assertions)]
        {
            // SAFETY: the caller keeps `class` live.
            let Object::Class(declaration) = (unsafe { class.get() }) else {
                panic!("instantiating {class:?}, which is not a class");
            };
            let layout = ClassLayout::of(declaration);
            debug_assert_eq!(layout.words(), N + 1, "fields for {class:?}");
            debug_assert!(layout.type_args_slot().is_none() && declaration.cleanup.is_none());
        }
        // SAFETY: the cell was just carved for this instance alone.
        let instance = unsafe { InstanceRef::from_cell(self.alloc_cell(N + 1)) };
        unsafe { instance.set_class(class) };
        for (slot, word) in (1..).zip(words) {
            // SAFETY: the layout has `N` field words after the header.
            unsafe { instance.word(slot) }.store(word, Ordering::Relaxed);
        }
        self.instance_ptr(instance)
    }

    /// The pointer naming `instance`, stamped with the heap's epoch like
    /// any other pointer the allocator hands out.
    pub fn instance_ptr(&self, instance: InstanceRef) -> HeapPtr {
        unsafe { self.heap.make_heap_ptr(instance.ptr().as_ptr()) }
    }

    /// Carve `words` zeroed words from this TLAB's block of cells.
    #[inline]
    fn alloc_cell(&mut self, words: usize) -> *mut AtomicU64 {
        #[cfg(feature = "gc_profiling")]
        self.heap.record_alloc();
        if self.cells.words_left() < words {
            self.refill_cells(words);
        }
        let cell = self.cells.next;
        self.cells.next = self.cells.next.wrapping_add(words);
        cell
    }

    #[cold]
    fn refill_cells(&mut self, words: usize) {
        let block = if self.next_block_words == 0 {
            FIRST_BLOCK_WORDS
        } else {
            self.next_block_words
        };
        self.next_block_words = if self.next_block_words == 0 {
            block
        } else {
            (block * 2).min(MAX_BLOCK_WORDS)
        };
        let words = words.max(block);
        let (next, crossed) = self.heap.alloc_cell_block(words, self.debt.take());
        self.budget_crossed |= crossed;
        self.cells = CellBlock {
            next,
            end: next.wrapping_add(words),
        };
    }

    /// Allocate a variant object.
    #[inline]
    pub fn alloc_variant(&mut self, enm: HeapPtr, index: usize) -> HeapPtr {
        self.alloc(Object::Variant(Variant { enm, index }))
    }

    /// Allocate a uint8 array object.
    #[inline]
    pub fn alloc_uint8array(&mut self, data: Vec<u8>) -> HeapPtr {
        self.alloc(Object::Uint8Array(data.into()))
    }

    /// Allocate an arbitrary-precision integer on the heap. Wraps the value in
    /// an `Arc` so the digit slice can be shared by clones without a deep copy.
    #[inline]
    pub fn alloc_bigint(&mut self, value: num_bigint::BigInt) -> HeapPtr {
        self.alloc(Object::Bigint(Arc::new(value)))
    }

    /// Allocate a type descriptor object on the heap.
    ///
    /// Static materialization inside the VM should go through
    /// `BexVm::alloc_static_type`.
    #[inline]
    pub fn alloc_type(&mut self, tv: bex_vm_types::types::TypeValue) -> HeapPtr {
        self.alloc(Object::Type(Box::new(tv)))
    }

    /// Allocate a future object on the heap.
    #[inline]
    pub fn alloc_future(&mut self, future: bex_vm_types::Future) -> HeapPtr {
        self.alloc(Object::Future(future))
    }

    /// Allocate a bound method on the heap.
    #[inline]
    pub fn alloc_bound_method(&mut self, method: bex_vm_types::BoundMethod) -> HeapPtr {
        self.alloc(Object::BoundMethod(method))
    }
}

impl Tlab {
    /// Words left in the current block of cells.
    pub fn remaining(&self) -> usize {
        self.cells.words_left()
    }

    /// Get a reference to the heap.
    pub fn heap(&self) -> &Arc<BexHeap> {
        &self.heap
    }

    /// Invalidate this TLAB, forcing a refill on next allocation.
    /// Called by GC after swapping spaces.
    pub fn invalidate(&mut self) {
        self.cells = CellBlock::EMPTY;
        // A full collection counted everything this balance covers.
        let full_collections = self.heap.gc_budget().full_collections;
        if full_collections != self.debt_epoch {
            self.debt.take();
            self.debt_epoch = full_collections;
            self.budget_crossed = false;
        }
    }

    /// The local balance of payload bytes, for callers that charge growth or
    /// release against it.
    pub fn alloc_debt(&self) -> &AllocDebt {
        &self.debt
    }

    /// Settle the local balance with the shared budget now.
    pub fn flush_alloc_debt(&mut self) {
        let balance = self.debt.take();
        self.budget_crossed |= self.heap.gc_policy.adjust(balance);
    }

    /// Whether a settlement by this TLAB took spending over the budget since
    /// the owner last asked. The owner should reach a safe point promptly.
    pub fn take_budget_crossed(&mut self) -> bool {
        std::mem::take(&mut self.budget_crossed)
    }

    /// Check if this TLAB is valid (has words left in a block).
    pub fn is_valid(&self) -> bool {
        self.cells.words_left() > 0
    }

    /// Read an object by HeapPtr.
    ///
    /// # Safety
    ///
    /// - The pointer must be valid (not collected by GC)
    /// - Caller must ensure no concurrent writes to this object
    pub unsafe fn get_object(&self, idx: HeapPtr) -> &Object {
        // SAFETY: Caller ensures no concurrent writes
        // Delegate to heap's get_object
        unsafe { self.heap.get_object(idx) }
    }
}

impl Drop for Tlab {
    fn drop(&mut self) {
        // What this allocator spent must not vanish with it.
        self.flush_alloc_debt();
    }
}

impl std::fmt::Debug for Tlab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tlab")
            .field("remaining", &self.remaining())
            .finish_non_exhaustive()
    }
}

/// A heap slot with an address but no object yet.
///
/// For a group of objects that name each other: reserve a slot per object so
/// every address is known, build each object complete, then
/// [publish](Tlab::publish) it, with no safepoint in between (which is why
/// publishing is `unsafe`). Until then the slot holds an
/// [`Object::Tombstone`], which nothing may read — the address is for storing,
/// not following. A reservation dropped unpublished leaves its tombstone
/// behind. That is harmless while nothing reachable stores its address, and a
/// use-after-free otherwise, which the collector `debug_assert!`s against.
#[must_use = "a reserved slot holds a tombstone until it is published"]
pub struct Reservation {
    ptr: HeapPtr,
}

impl Reservation {
    /// The address the published object will have.
    #[inline]
    pub fn ptr(&self) -> HeapPtr {
        self.ptr
    }
}

pub trait TlabHolder {
    fn tlab(&self) -> &Tlab;
    fn tlab_mut(&mut self) -> &mut Tlab;

    fn alloc(&mut self, obj: Object) -> HeapPtr {
        self.tlab_mut().alloc(obj)
    }

    /// See [`Tlab::float_value`].
    fn float_value(&mut self, f: f64) -> Value {
        self.tlab_mut().float_value(f)
    }

    /// See [`Tlab::int_value`].
    fn int_value(&mut self, i: i64) -> Value {
        self.tlab_mut().int_value(i)
    }

    fn alloc_string(&mut self, s: impl Into<bex_str::BexStr>) -> HeapPtr {
        self.tlab_mut().alloc_string(s)
    }

    fn alloc_array(&mut self, element_ty: bex_vm_types::RealizedTy, values: Vec<Value>) -> HeapPtr {
        self.tlab_mut().alloc_array(element_ty, values)
    }

    fn alloc_map(
        &mut self,
        key_ty: bex_vm_types::RealizedTy,
        value_ty: bex_vm_types::RealizedTy,
        values: IndexMap<bex_str::BexStr, Value>,
    ) -> HeapPtr {
        self.tlab_mut().alloc_map(key_ty, value_ty, values)
    }

    fn alloc_tuple(&mut self, tuple: bex_vm_types::Tuple) -> HeapPtr {
        self.tlab_mut().alloc_tuple(tuple)
    }

    fn alloc_instance(&mut self, class: HeapPtr, fields: Vec<Value>) -> HeapPtr {
        self.tlab_mut().alloc_instance(class, fields)
    }

    fn alloc_variant(&mut self, enm: HeapPtr, index: usize) -> HeapPtr {
        self.tlab_mut().alloc_variant(enm, index)
    }

    fn alloc_uint8array(&mut self, data: Vec<u8>) -> HeapPtr {
        self.tlab_mut().alloc_uint8array(data)
    }

    fn alloc_bigint(&mut self, value: num_bigint::BigInt) -> HeapPtr {
        self.tlab_mut().alloc_bigint(value)
    }

    fn alloc_type(&mut self, tv: bex_vm_types::types::TypeValue) -> HeapPtr {
        self.tlab_mut().alloc_type(tv)
    }

    fn alloc_future(&mut self, future: bex_vm_types::Future) -> HeapPtr {
        self.tlab_mut().alloc_future(future)
    }

    fn alloc_bound_method(&mut self, method: bex_vm_types::BoundMethod) -> HeapPtr {
        self.tlab_mut().alloc_bound_method(method)
    }
}

/// Asserts that a `rust class` instance entering the heap fits its class
/// ([`RustInstance::fits`](bex_vm_types::RustInstance::fits)).
///
/// # Safety
///
/// If `object` is a `RustInstance`, its class pointer names a live object.
#[inline]
unsafe fn debug_assert_rust_instance_fits(object: &Object) {
    if cfg!(debug_assertions)
        && let Object::RustInstance(instance) = object
    {
        // SAFETY: the caller guarantees the class object is live.
        let Object::Class(class) = (unsafe { instance.class.get() }) else {
            panic!("a `rust class` instance's class pointer names no class")
        };
        assert!(
            instance.fits(class),
            "a `{}` instance holds a {:?} payload at {} type argument(s), which its class \
             does not declare",
            class.path,
            instance.payload.kind(),
            instance.class_type_args.len(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tlab_alloc_single() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from("hello")));
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS - OBJECT_CELL_WORDS);
    }

    #[test]
    fn test_tlab_alloc_multiple() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        for i in 0..10 {
            let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!("obj{i}"))));
        }
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS - 10 * OBJECT_CELL_WORDS);
    }

    #[test]
    fn test_tlab_refill() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let per_block = FIRST_BLOCK_WORDS / OBJECT_CELL_WORDS;
        for i in 0..per_block {
            let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!("obj{i}"))));
        }
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS % OBJECT_CELL_WORDS);

        // Next allocation triggers refill
        let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from("next")));
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS - OBJECT_CELL_WORDS);
    }

    #[test]
    fn test_tlab_with_compile_time_objects() {
        let compile_time: Vec<Object> = vec![
            Object::String(bex_str::BexStr::from("builtin1")),
            Object::String(bex_str::BexStr::from("builtin2")),
        ];
        let heap = BexHeap::new(compile_time);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // First runtime allocation must land outside the compile-time region.
        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from("runtime")));
        assert!(
            !heap.is_compile_time_ptr(ptr),
            "runtime allocation must not overlap compile-time objects"
        );
    }

    #[test]
    fn test_multiple_tlabs_no_overlap() {
        let heap = BexHeap::new(vec![]);
        let heap2 = Arc::clone(&heap);

        let mut tlab1 = Tlab::new(Arc::clone(&heap));
        let mut tlab2 = Tlab::new(heap2);

        // Allocate from both TLABs
        let ptr1 = tlab1.alloc(Object::String(bex_str::BexStr::from("from_tlab1")));
        let ptr2 = tlab2.alloc(Object::String(bex_str::BexStr::from("from_tlab2")));

        // They should get different pointers (different TLAB regions).
        assert_ne!(ptr1, ptr2);
    }

    #[test]
    fn test_tlab_read_object() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from("test_value")));

        // SAFETY: Single-threaded test, no concurrent access
        unsafe {
            let obj = tlab.get_object(ptr);
            match obj {
                Object::String(s) => assert_eq!(s.as_str(), "test_value"),
                _ => panic!("Expected String object"),
            }
        }
    }

    #[test]
    fn test_alloc_string() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let ptr = tlab.alloc_string("hello world");

        unsafe {
            match ptr.get() {
                Object::String(s) => assert_eq!(s.as_str(), "hello world"),
                _ => panic!("Expected String"),
            }
        }
    }

    #[test]
    fn test_alloc_array() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let values = vec![Value::int(1), Value::int(2), Value::int(3)];
        let ptr = tlab.alloc_array(bex_vm_types::RealizedTy::int(), values);

        unsafe {
            match ptr.get() {
                Object::Array(arr) => {
                    assert_eq!(arr.len(), 3);
                    assert_eq!(arr.get(0), Some(Value::int(1)));
                }
                _ => panic!("Expected Array"),
            }
        }
    }

    #[test]
    fn test_alloc_map() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let mut map = IndexMap::new();
        map.insert(bex_str::BexStr::from("key"), Value::int(42));
        let ptr = tlab.alloc_map(
            bex_vm_types::RealizedTy::string(),
            bex_vm_types::RealizedTy::int(),
            map,
        );

        unsafe {
            match ptr.get() {
                Object::Map(m) => {
                    let entries = m.snapshot_entries();
                    assert_eq!(entries.len(), 1);
                    assert_eq!(entries[0].1, Value::int(42));
                    assert!(
                        matches!(entries[0].0.as_object_ptr().unwrap().get(), Object::String(key) if key == "key")
                    );
                }
                _ => panic!("Expected Map"),
            }
        }
    }

    #[test]
    fn test_alloc_instance() {
        use bex_vm_types::types::Class;

        // First allocate a class object
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        // Simulate a class at index 0
        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(
                Vec::new(),
                baml_type::Name::new("TestClass"),
            ),
            body: bex_vm_types::ClassBody::Fields(vec![
                bex_vm_types::ClassField {
                    name: "x".to_string(),
                    field_type: baml_type::RuntimeTy::Int,
                    field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    runtime_type: None,
                    tags: Vec::new(),
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                    json_omit_null: false,
                    redact: false,
                },
                bex_vm_types::ClassField {
                    name: "y".to_string(),
                    field_type: baml_type::RuntimeTy::Int,
                    field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    runtime_type: None,
                    tags: Vec::new(),
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                    json_omit_null: false,
                    redact: false,
                },
            ]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(100),
            cleanup: None,
            methods: IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        })));

        // Allocate an instance of that class
        let fields = vec![Value::int(10), Value::int(20)];
        let instance_ptr = tlab.alloc_instance(class_ptr, fields);

        let inst = unsafe { InstanceRef::of(instance_ptr) }.expect("an instance");
        assert_eq!(inst.class(), class_ptr);
        assert_eq!(inst.field_len(), 2);
        assert_eq!(inst.load_value(0), Value::int(10));
    }

    #[test]
    fn test_alloc_variant() {
        use bex_vm_types::types::Enum;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        // Simulate an enum at index 0
        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Color")),
            variants: vec![
                bex_vm_types::EnumVariant {
                    name: "Red".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    json_rename: None,
                    tags: Vec::new(),
                },
                bex_vm_types::EnumVariant {
                    name: "Green".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    json_rename: None,
                    tags: Vec::new(),
                },
                bex_vm_types::EnumVariant {
                    name: "Blue".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    json_rename: None,
                    tags: Vec::new(),
                },
            ],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        })));

        // Allocate a variant (Color::Green = index 1)
        let variant_ptr = tlab.alloc_variant(enum_ptr, 1);

        unsafe {
            match variant_ptr.get() {
                Object::Variant(v) => {
                    assert_eq!(v.enm, enum_ptr);
                    assert_eq!(v.index, 1);
                }
                _ => panic!("Expected Variant"),
            }
        }
    }

    // ========================================================================
    // Miri-targeted tests
    //
    // These tests are specifically designed to exercise unsafe code paths
    // that Miri can verify for memory safety. They focus on:
    // - TLAB invalidation and refill after GC
    // - Concurrent TLAB allocation patterns
    // ========================================================================

    /// Tests TLAB invalidation and refill after GC.
    ///
    /// This simulates what happens when GC runs and invalidates a VM's TLAB:
    /// 1. VM allocates objects via TLAB
    /// 2. GC runs, moves objects to new space, invalidates TLAB
    /// 3. VM continues allocating (TLAB refills from new space)
    ///
    #[test]
    fn test_miri_tlab_invalidation_and_refill() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        // Allocate some objects before GC
        let obj1 = tlab.alloc_string("before_gc_1".to_string());
        let obj2 = tlab.alloc_string("before_gc_2".to_string());

        assert!(tlab.is_valid());

        let (stats, _remapped, _forwarding) = unsafe { heap.collect_garbage(&[obj1, obj2]) };
        assert_eq!(stats.live_count, 2);

        // Invalidate TLAB (what bex_engine does after GC)
        tlab.invalidate();

        assert!(!tlab.is_valid());
        assert_eq!(tlab.remaining(), 0);

        // Continue allocating - TLAB should refill from new space
        let obj3 = tlab.alloc_string("after_gc_1".to_string());
        let obj4 = tlab.alloc_string("after_gc_2".to_string());

        assert!(tlab.is_valid());

        // Verify new objects are accessible
        unsafe {
            match obj3.get() {
                Object::String(s) => assert_eq!(s, "after_gc_1"),
                _ => panic!("Expected String"),
            }
            match obj4.get() {
                Object::String(s) => assert_eq!(s, "after_gc_2"),
                _ => panic!("Expected String"),
            }
        }
    }

    /// A reservation's address is where its object is published, and the
    /// object is charged when it is published, not when the slot is reserved.
    #[test]
    fn publish_lands_at_the_reserved_address() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);
        let reservation = tlab.reserve();
        let ptr = reservation.ptr();
        let reserved = tlab.alloc_debt().balance();
        // SAFETY: no collection runs between `reserve` and `publish`.
        let published = unsafe {
            tlab.publish(
                reservation,
                Object::String(bex_str::BexStr::from("x".repeat(100))),
            )
        };
        assert_eq!(published, ptr);
        assert!(tlab.alloc_debt().balance() > reserved);
        // SAFETY: just published; no collection has run.
        let Object::String(text) = (unsafe { ptr.get() }) else {
            panic!("expected the published string")
        };
        assert_eq!(text.len(), 100);
    }

    /// A reservation dropped unpublished is garbage like any other slot.
    #[test]
    fn an_unpublished_reservation_is_reclaimed() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let live = tlab.alloc_string("live".to_string());
        drop(tlab.reserve());
        // SAFETY: single-threaded heap; `live` is the only root.
        let (stats, _, _) = unsafe { heap.collect_garbage(&[live]) };
        assert_eq!(stats.live_count, 1);
    }

    /// Reaching a tombstone is a use-after-free: the collector refuses to
    /// carry an unpublished reservation's slot across a collection.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "the collector reached a tombstone")]
    fn collecting_a_reachable_reservation_panics() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let reservation = tlab.reserve();
        // SAFETY: deliberately breaks `publish`'s protocol by rooting the
        // reserved address across a collection.
        let _ = unsafe { heap.collect_garbage(&[reservation.ptr()]) };
    }

    /// Tests concurrent TLAB allocation from multiple threads.
    ///
    /// This verifies that TLABs correctly provide non-overlapping regions
    /// when used from multiple threads simultaneously.
    #[test]
    fn test_miri_concurrent_tlab_allocation() {
        use std::thread;

        let heap = BexHeap::new(vec![]);

        // Spawn threads that each get their own TLAB and allocate
        let handles: Vec<_> = (0..4)
            .map(|thread_id| {
                let heap = Arc::clone(&heap);
                thread::spawn(move || {
                    let mut tlab = Tlab::new(heap);

                    // Each thread allocates multiple objects
                    let mut pointers = Vec::new();
                    for i in 0..10 {
                        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!(
                            "thread_{thread_id}_obj_{i}"
                        ))));
                        pointers.push(ptr);
                    }

                    // Verify all objects are readable
                    for (i, ptr) in pointers.iter().enumerate() {
                        unsafe {
                            match tlab.get_object(*ptr) {
                                Object::String(s) => {
                                    assert_eq!(s, &format!("thread_{thread_id}_obj_{i}"));
                                }
                                _ => panic!("Expected String"),
                            }
                        }
                    }

                    pointers
                })
            })
            .collect();

        // Collect all pointers from all threads
        let all_pointers: Vec<Vec<HeapPtr>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();

        // Verify no overlapping pointers between threads
        let mut seen = std::collections::HashSet::new();
        for thread_pointers in &all_pointers {
            for ptr in thread_pointers {
                assert!(
                    seen.insert(ptr.as_ptr() as usize),
                    "Duplicate pointer {:?} allocated by multiple threads",
                    ptr.as_ptr()
                );
            }
        }

        // Verify all objects are still accessible from the heap
        for (thread_id, thread_pointers) in all_pointers.iter().enumerate() {
            for (i, ptr) in thread_pointers.iter().enumerate() {
                unsafe {
                    match heap.get_object(*ptr) {
                        Object::String(s) => {
                            assert_eq!(s, &format!("thread_{thread_id}_obj_{i}"));
                        }
                        _ => panic!("Expected String"),
                    }
                }
            }
        }
    }

    /// Threads that each outgrow their first TLAB block refill concurrently
    /// without handing out the same cell twice.
    #[test]
    fn test_miri_concurrent_tlab_refill() {
        use std::thread;

        let heap = BexHeap::new(vec![]);

        let handles: Vec<_> = (0..3)
            .map(|thread_id| {
                let heap = Arc::clone(&heap);
                thread::spawn(move || {
                    let mut tlab = Tlab::new(heap);

                    let mut pointers = Vec::new();
                    for i in 0..100 {
                        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!(
                            "t{thread_id}_o{i}"
                        ))));
                        pointers.push(ptr);
                    }

                    pointers
                })
            })
            .collect();

        let all_pointers: Vec<Vec<HeapPtr>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();

        // Verify no overlaps - each pointer should be unique across all threads.
        let mut seen = std::collections::HashSet::new();
        for thread_pointers in &all_pointers {
            for ptr in thread_pointers {
                assert!(
                    seen.insert(*ptr),
                    "Duplicate pointer from concurrent refill"
                );
            }
        }

        assert_eq!(seen.len(), 300);
    }
    /// Several threads allocate through their own TLABs while gen0 grows:
    /// one thread's refill publishes a new block while the others write into
    /// theirs. Every object must read back intact afterwards.
    #[test]
    fn concurrent_allocation_while_gen0_grows_across_directory_slots() {
        const THREADS: usize = 4;
        const PER_THREAD: usize = if cfg!(miri) { 3_100 } else { 6_000 };
        // Small TLABs make every thread refill, and so grow gen0, often.
        let heap = BexHeap::new(vec![]);
        let threads: Vec<_> = (0..THREADS)
            .map(|thread| {
                let heap = Arc::clone(&heap);
                std::thread::spawn(move || {
                    let mut tlab = Tlab::new(heap);
                    (0..PER_THREAD)
                        .map(|i| {
                            let key = u32::try_from(thread * PER_THREAD + i).unwrap();
                            (key, tlab.alloc_string(key.to_string()))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let allocated: Vec<(u32, HeapPtr)> = threads
            .into_iter()
            .flat_map(|thread| thread.join().expect("an allocating thread panicked"))
            .collect();

        // SAFETY: every allocating thread has joined and no collection ran.
        let gen0 = unsafe { &*heap.gen0.get() };
        assert!(
            gen0.chunk_count() >= 2,
            "gen0 should span several chunks, has {}",
            gen0.chunk_count()
        );
        for (key, ptr) in allocated {
            assert!(gen0.contains(ptr.cell_start()));
            // SAFETY: the allocating thread wrote this slot and has joined.
            match unsafe { ptr.get() } {
                Object::String(value) => assert_eq!(value.as_str(), key.to_string()),
                other => panic!("slot for {key} holds {other:?}"),
            }
        }
    }
}
