//! Runtime [`Mutator`] wrapping the pinned-register [`MutatorHeader`] ABI prefix,
//! Cheney [`Heap`], root stacks, globals, and cross-platform C-ABI allocation entrypoints.

use std::{ffi::c_void, mem::offset_of, ptr};

use baml_runtime_abi::{
    exports::UnwindTable,
    layout::{
        ARRAY_SIZE, BOUND_METHOD_SIZE, BYTES_SIZE, CELL_SIZE, MAP_BUCKET_EMPTY, MAP_SIZE,
        OWNED_SIZE, ROOT_IS_VALUE, STRING_SLICE_SIZE,
    },
    object::{
        ArrayObject, ArrayStorageObject, BoundMethodObject, BytesObject, BytesStorageObject,
        CellObject, ClassObject, ClosureObject, InstanceObject, MapEntriesObject, MapEntry,
        MapIndexObject, MapObject, MutatorHeader, OwnedObject, StringObject, StringSliceObject,
        TupleObject, TypeObject, checked_align_up_16,
    },
    value::{ObjectHeader, VALUE_ALIGN, Value, tag},
};

use crate::heap::{self, Anchor, GcRoots, Heap, INITIAL_SPACE_SIZE, StackMaps};

/// Per-worker runtime state whose `header` prefix lives at offset 0 for direct
/// access from Cranelift-compiled code via the pinned mutator register.
#[repr(C)]
pub struct Mutator {
    /// Fixed C-ABI prefix at offset 0 (`alloc_ptr`, `alloc_limit`, `stack_limit`,
    /// frame anchor, globals slice, exception slots).
    pub header: MutatorHeader,
    /// Two-space Cheney garbage-collected heap.
    pub heap: Heap,
    /// Decoded stack maps for compiled frames.
    pub stack_maps: StackMaps,
    /// Optional sorted unwind table for exception landing pads.
    pub unwind_table: *const UnwindTable,
    /// Internal LIFO value root stack used by Rust runtime operations.
    pub root_values: Vec<Value>,
    /// External registered root slot addresses (`slot` or `slot | ROOT_IS_VALUE`).
    pub external_roots: Vec<usize>,
    /// Process command-line arguments exposed via `baml_rt_argv`.
    pub argv: Vec<String>,
    /// Upper stack bound for compiled frame-pointer walking.
    pub stack_base: usize,
}

const _: () = assert!(offset_of!(Mutator, header) == 0);

impl Mutator {
    /// Creates a new `Mutator` with `global_count` zero-initialized (`null`) globals
    /// and the default 8 MiB initial semi-space.
    pub fn new(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
    ) -> Box<Self> {
        Self::with_initial_heap_size(global_count, stack_maps, unwind_table, INITIAL_SPACE_SIZE)
    }

    /// Creates a new `Mutator` with an explicit initial semi-space size (useful for tests).
    pub fn with_initial_heap_size(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
        initial_heap_size: usize,
    ) -> Box<Self> {
        let heap = Heap::with_initial_size(initial_heap_size);
        let alloc_ptr = heap.space.start;
        let alloc_limit = heap.space.limit();
        let globals_ptr = if global_count == 0 {
            ptr::null_mut()
        } else {
            Box::into_raw(vec![Value::NULL; global_count].into_boxed_slice()).cast::<Value>()
        };

        Box::new(Self {
            header: MutatorHeader {
                alloc_ptr,
                alloc_limit,
                stack_limit: ptr::null_mut(),
                anchor_sp: 0,
                anchor_pc: 0,
                anchor_fp: 0,
                globals_ptr,
                globals_len: global_count,
                thrown_value: Value::NULL,
                thrown_context: Value::NULL,
                has_exception: 0,
                _pad: 0,
            },
            heap,
            stack_maps,
            unwind_table,
            root_values: Vec::with_capacity(64),
            external_roots: Vec::new(),
            argv: Vec::new(),
            stack_base: 0,
        })
    }

    // ========================================================================
    // Globals accessors (routed through `header.globals_ptr` to avoid aliasing)
    // ========================================================================

    /// Returns the number of program global slots.
    #[inline]
    pub fn global_count(&self) -> usize {
        self.header.globals_len
    }

    /// Reads program global slot `idx`.
    #[inline]
    pub fn get_global(&self, idx: usize) -> Value {
        assert!(
            idx < self.header.globals_len,
            "global index {idx} out of bounds (len {})",
            self.header.globals_len
        );
        unsafe { *self.header.globals_ptr.add(idx) }
    }

    /// Writes program global slot `idx`.
    #[inline]
    pub fn set_global(&mut self, idx: usize, val: Value) {
        assert!(
            idx < self.header.globals_len,
            "global index {idx} out of bounds (len {})",
            self.header.globals_len
        );
        unsafe {
            *self.header.globals_ptr.add(idx) = val;
        }
    }

    /// Resets the compiled frame anchor after a compiled call returns.
    #[inline]
    pub fn clear_anchor(&mut self) {
        self.header.anchor_sp = 0;
        self.header.anchor_pc = 0;
        self.header.anchor_fp = 0;
    }

    // ========================================================================
    // Root stack helpers
    // ========================================================================

    /// Pushes a [`Value`] onto the GC-traced LIFO root stack and returns its slot index.
    #[inline]
    pub fn push_root(&mut self, val: Value) -> usize {
        let idx = self.root_values.len();
        self.root_values.push(val);
        idx
    }

    /// Reads the current (possibly GC-relocated) [`Value`] at root slot `idx`.
    #[inline]
    pub fn get_root(&self, idx: usize) -> Value {
        self.root_values[idx]
    }

    /// Updates root slot `idx` with `val`.
    #[inline]
    pub fn set_root(&mut self, idx: usize, val: Value) {
        self.root_values[idx] = val;
    }

    /// Returns the current root-stack depth mark for later restoration via [`Self::pop_roots_to`].
    #[inline]
    pub fn root_mark(&self) -> usize {
        self.root_values.len()
    }

    /// Restores the root stack to a previously saved `mark`.
    #[inline]
    pub fn pop_roots_to(&mut self, mark: usize) {
        debug_assert!(mark <= self.root_values.len());
        self.root_values.truncate(mark);
    }

    /// Registers an external raw pointer root (`*mut usize`).
    ///
    /// # Safety
    /// `slot` must remain valid until unregistered via [`Self::pop_external_root`].
    #[inline]
    pub unsafe fn push_external_word_root(&mut self, slot: *mut usize) {
        debug_assert_eq!((slot as usize) & ROOT_IS_VALUE, 0);
        self.external_roots.push(slot as usize);
    }

    /// Registers an external [`Value`] root (`*mut Value`, tagged with `ROOT_IS_VALUE`).
    ///
    /// # Safety
    /// `slot` must remain valid until unregistered via [`Self::pop_external_root`].
    #[inline]
    pub unsafe fn push_external_value_root(&mut self, slot: *mut Value) {
        debug_assert_eq!((slot as usize) & ROOT_IS_VALUE, 0);
        self.external_roots.push((slot as usize) | ROOT_IS_VALUE);
    }

    /// Pops the most recently pushed external root.
    #[inline]
    pub fn pop_external_root(&mut self) {
        self.external_roots.pop();
    }

    /// Returns the current external root depth for later truncation.
    #[inline]
    pub fn external_root_mark(&self) -> usize {
        self.external_roots.len()
    }

    /// Restores the external root stack to a previously saved `mark`.
    #[inline]
    pub fn pop_external_roots_to(&mut self, mark: usize) {
        debug_assert!(mark <= self.external_roots.len());
        self.external_roots.truncate(mark);
    }

    // ========================================================================
    // Exception state helpers
    // ========================================================================

    /// Returns `true` if an uncaught exception is currently pending.
    #[inline]
    pub fn has_exception(&self) -> bool {
        self.header.has_exception != 0
    }

    /// Sets the pending exception value (with null context).
    #[inline]
    pub fn set_exception(&mut self, value: Value) {
        self.header.thrown_value = value;
        self.header.thrown_context = Value::NULL;
        self.header.has_exception = 1;
    }

    /// Sets the pending exception value and context.
    #[inline]
    pub fn set_exception_with_context(&mut self, value: Value, context: Value) {
        self.header.thrown_value = value;
        self.header.thrown_context = context;
        self.header.has_exception = 1;
    }

    /// Clears and returns the pending exception `(value, context)` if one is set.
    #[inline]
    pub fn take_exception(&mut self) -> Option<(Value, Value)> {
        if self.header.has_exception == 0 {
            return None;
        }
        let val = self.header.thrown_value;
        let ctx = self.header.thrown_context;
        self.header.thrown_value = Value::NULL;
        self.header.thrown_context = Value::NULL;
        self.header.has_exception = 0;
        Some((val, ctx))
    }

    /// Throws a string error message as a BAML string exception.
    pub fn throw_message(&mut self, msg: &str) {
        let s = self.alloc_string(msg);
        self.set_exception(s);
    }

    // ========================================================================
    // Allocation & GC
    // ========================================================================

    /// Forces a Cheney GC cycle, ensuring at least `needed` bytes remain free.
    ///
    /// Executes deferred `OwnedObject` drops and `InstanceObject` cleanup hooks
    /// after releasing all borrows on `self.heap`, with a valid `*mut Mutator`
    /// and pinned old spaces.
    pub fn collect(&mut self, needed: usize) {
        let anchor = Anchor {
            sp: self.header.anchor_sp,
            pc: self.header.anchor_pc,
            fp: self.header.anchor_fp,
        };
        let roots = GcRoots {
            stack_maps: &self.stack_maps,
            anchor,
            stack_base: self.stack_base,
            globals_ptr: self.header.globals_ptr,
            globals_len: self.header.globals_len,
            root_values: &mut self.root_values,
            external_roots: &self.external_roots,
            thrown_value: &mut self.header.thrown_value,
            thrown_context: &mut self.header.thrown_context,
        };

        let mut pending = unsafe {
            heap::collect(
                &mut self.heap,
                &mut self.header.alloc_ptr,
                &mut self.header.alloc_limit,
                roots,
                needed,
            )
        };

        // Execute owned-object drops (plain C destructors).
        for (drop_fn, data) in pending.owned_drops.drain(..) {
            unsafe { drop_fn(data) };
        }

        // Execute instance cleanup hooks with a valid, unaliased `*mut Mutator`
        // while `pending.pinned_old_spaces` stays alive on the stack.
        for (cleanup_fn, old_obj) in pending.instance_cleanups.drain(..) {
            let m_ptr = ptr::from_mut(self).cast::<c_void>();
            unsafe { cleanup_fn(m_ptr, old_obj) };
        }

        // Reclaim one pinned old space into `heap.spare` if none is cached.
        if let Some(last_old) = pending.pinned_old_spaces.pop() {
            if self.heap.spare.is_none() {
                self.heap.spare = Some(last_old);
            }
        }
    }

    /// Allocates `size` bytes (rounded up to 16) from the active semi-space,
    /// zero-initialized, collecting if necessary.
    pub fn alloc_raw(&mut self, size: usize) -> *mut u8 {
        let aligned = checked_align_up_16(size.max(VALUE_ALIGN)).expect("allocation size overflow");
        let ptr_addr = self.header.alloc_ptr as usize;
        let limit_addr = self.header.alloc_limit as usize;

        if self.heap.stress_gc
            || self.heap.should_collect_for_owned()
            || ptr_addr.saturating_add(aligned) > limit_addr
        {
            self.collect(aligned);
        }

        // A `CleanupFn` running during `self.collect` may allocate and advance
        // `alloc_ptr`; loop until `aligned` bytes are guaranteed to fit.
        while (self.header.alloc_ptr as usize).saturating_add(aligned)
            > (self.header.alloc_limit as usize)
        {
            self.collect(aligned);
        }

        let result = self.header.alloc_ptr;
        debug_assert!((result as usize) + aligned <= (self.header.alloc_limit as usize));
        unsafe {
            self.header.alloc_ptr = result.add(aligned);
            ptr::write_bytes(result, 0, aligned);
        }
        result
    }

    /// Allocates a new `InstanceObject` for `class` with all slots initialized to `null`.
    ///
    /// # Safety
    /// `class` must be a valid pointer to a [`ClassObject`].
    pub unsafe fn alloc_instance(&mut self, mut class: *const ClassObject) -> Value {
        let mut class_word = class as usize;
        let slot_count = unsafe { (*class).slot_count() };
        let is_panic = unsafe { (*class).is_panic != 0 };
        let has_cleanup = unsafe { (*class).has_cleanup != 0 };
        let size = InstanceObject::alloc_size(slot_count);

        unsafe { self.push_external_word_root(&raw mut class_word) };
        let raw = self.alloc_raw(size);
        self.pop_external_root();
        class = class_word as *const ClassObject;

        let obj = raw.cast::<InstanceObject>();
        let mut hdr = ObjectHeader::new(tag::INSTANCE);
        if is_panic {
            hdr = hdr.with_panic();
        }
        unsafe {
            (*obj).header = hdr;
            (*obj).class = class;
            let slots = InstanceObject::slots_ptr(obj);
            for i in 0..slot_count {
                *slots.add(i) = Value::NULL;
            }
        }
        if has_cleanup {
            self.heap.cleanup_instances.push(obj);
        }
        Value::from_object_header(hdr, raw)
    }

    /// Allocates an immutable UTF-8 `StringObject` copying `s`.
    pub fn alloc_string(&mut self, s: &str) -> Value {
        let bytes = s.as_bytes();
        let size = StringObject::alloc_size(bytes.len());
        let raw = self.alloc_raw(size);
        let obj = raw.cast::<StringObject>();
        let hdr = ObjectHeader::new(tag::STRING);
        unsafe {
            (*obj).header = hdr;
            (*obj).byte_len = bytes.len();
            if !bytes.is_empty() {
                ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    StringObject::data_ptr_mut(obj),
                    bytes.len(),
                );
            }
        }
        Value::ptr(tag::STRING, raw)
    }

    /// Allocates a `StringSliceObject` referencing `[byte_offset .. byte_offset + byte_len]`
    /// inside `parent`.
    ///
    /// # Safety
    /// `parent` must point to a valid [`StringObject`], and the byte range must be valid UTF-8.
    pub unsafe fn alloc_string_slice(
        &mut self,
        parent: *mut StringObject,
        byte_offset: usize,
        byte_len: usize,
    ) -> Value {
        let mut parent_word = parent as usize;
        unsafe { self.push_external_word_root(&raw mut parent_word) };
        let raw = self.alloc_raw(STRING_SLICE_SIZE);
        self.pop_external_root();

        let obj = raw.cast::<StringSliceObject>();
        unsafe {
            (*obj).header = ObjectHeader::new(tag::STRING_SLICE);
            (*obj).parent = parent_word as *mut StringObject;
            (*obj).byte_offset = byte_offset;
            (*obj).byte_len = byte_len;
        }
        Value::ptr(tag::STRING_SLICE, raw)
    }

    /// Allocates a backing [`ArrayStorageObject`] with capacity `cap` (slots initialized to `null`).
    pub fn alloc_array_storage(&mut self, cap: usize) -> *mut ArrayStorageObject {
        let size = ArrayStorageObject::alloc_size(cap);
        let raw = self.alloc_raw(size);
        let storage = raw.cast::<ArrayStorageObject>();
        unsafe {
            (*storage).header = ObjectHeader::new(tag::ARRAY_STORAGE);
            (*storage).cap = cap;
        }
        storage
    }

    /// Allocates an empty [`ArrayObject`] with initial capacity `initial_cap`.
    pub fn alloc_array(&mut self, initial_cap: usize, elem_ty: *const TypeObject) -> Value {
        let mut ty_word = elem_ty as usize;
        unsafe { self.push_external_word_root(&raw mut ty_word) };

        let storage = if initial_cap > 0 {
            self.alloc_array_storage(initial_cap)
        } else {
            ptr::null_mut()
        };
        let mut storage_word = storage as usize;
        unsafe { self.push_external_word_root(&raw mut storage_word) };

        let raw = self.alloc_raw(ARRAY_SIZE);
        self.pop_external_root(); // storage_word
        self.pop_external_root(); // ty_word

        let arr = raw.cast::<ArrayObject>();
        unsafe {
            (*arr).header = ObjectHeader::new(tag::ARRAY);
            (*arr).len = 0;
            (*arr).cap = initial_cap;
            (*arr).elem_ty = ty_word as *const TypeObject;
            (*arr).storage = storage_word as *mut ArrayStorageObject;
        }
        Value::ptr(tag::ARRAY, raw)
    }

    /// Allocates a [`MapEntriesObject`] with capacity `cap`.
    pub fn alloc_map_entries(&mut self, cap: usize) -> *mut MapEntriesObject {
        let size = MapEntriesObject::alloc_size(cap);
        let raw = self.alloc_raw(size);
        let entries = raw.cast::<MapEntriesObject>();
        unsafe {
            (*entries).header = ObjectHeader::new(tag::MAP_ENTRIES);
            (*entries).cap = cap;
            let data = MapEntriesObject::entries_ptr(entries);
            for i in 0..cap {
                *data.add(i) = MapEntry::default();
            }
        }
        entries
    }

    /// Allocates a [`MapIndexObject`] with `bucket_count` buckets (`0` or a power of two `>= 2`),
    /// initialized to [`MAP_BUCKET_EMPTY`].
    pub fn alloc_map_index(&mut self, bucket_count: usize) -> *mut MapIndexObject {
        let normalized = if bucket_count == 0 {
            0
        } else {
            bucket_count.max(2).next_power_of_two()
        };
        let size = MapIndexObject::alloc_size(normalized);
        let raw = self.alloc_raw(size);
        let idx = raw.cast::<MapIndexObject>();
        unsafe {
            (*idx).header = ObjectHeader::new(tag::MAP_INDEX);
            (*idx).bucket_count = normalized;
            let buckets = MapIndexObject::buckets_ptr(idx);
            for i in 0..normalized {
                *buckets.add(i) = MAP_BUCKET_EMPTY;
            }
        }
        idx
    }

    /// Allocates an empty [`MapObject`] with initial entry capacity `initial_cap`.
    pub fn alloc_map(
        &mut self,
        initial_cap: usize,
        key_ty: *const TypeObject,
        val_ty: *const TypeObject,
    ) -> Value {
        let mut key_ty_word = key_ty as usize;
        let mut val_ty_word = val_ty as usize;
        unsafe {
            self.push_external_word_root(&raw mut key_ty_word);
            self.push_external_word_root(&raw mut val_ty_word);
        }

        let (cap, entries, index) = if initial_cap > 0 {
            let cap = initial_cap.next_power_of_two().max(4);
            let entries = self.alloc_map_entries(cap);
            let mut entries_word = entries as usize;
            unsafe { self.push_external_word_root(&raw mut entries_word) };
            let bucket_count = (cap * 2).next_power_of_two();
            let index = self.alloc_map_index(bucket_count);
            self.pop_external_root();
            (cap, entries_word as *mut MapEntriesObject, index)
        } else {
            (0, ptr::null_mut(), ptr::null_mut())
        };

        let mut entries_word = entries as usize;
        let mut index_word = index as usize;
        unsafe {
            self.push_external_word_root(&raw mut entries_word);
            self.push_external_word_root(&raw mut index_word);
        }

        let raw = self.alloc_raw(MAP_SIZE);

        self.pop_external_root(); // index_word
        self.pop_external_root(); // entries_word
        self.pop_external_root(); // val_ty_word
        self.pop_external_root(); // key_ty_word

        let map = raw.cast::<MapObject>();
        unsafe {
            (*map).header = ObjectHeader::new(tag::MAP);
            (*map).len = 0;
            (*map).used = 0;
            (*map).cap = cap;
            (*map).key_ty = key_ty_word as *const TypeObject;
            (*map).val_ty = val_ty_word as *const TypeObject;
            (*map).entries = entries_word as *mut MapEntriesObject;
            (*map).index = index_word as *mut MapIndexObject;
        }
        Value::ptr(tag::MAP, raw)
    }

    /// Allocates a [`BytesObject`] copying `data`.
    pub fn alloc_bytes(&mut self, data: &[u8]) -> Value {
        let storage = if data.is_empty() {
            ptr::null_mut()
        } else {
            let raw_s = self.alloc_raw(BytesStorageObject::alloc_size(data.len()));
            let s = raw_s.cast::<BytesStorageObject>();
            unsafe {
                (*s).header = ObjectHeader::new(tag::BYTES_STORAGE);
                (*s).cap = data.len();
                ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    BytesStorageObject::data_ptr(s),
                    data.len(),
                );
            }
            s
        };

        let mut storage_word = storage as usize;
        unsafe { self.push_external_word_root(&raw mut storage_word) };
        let raw = self.alloc_raw(BYTES_SIZE);
        self.pop_external_root();

        let obj = raw.cast::<BytesObject>();
        unsafe {
            (*obj).header = ObjectHeader::new(tag::BYTES);
            (*obj).len = data.len();
            (*obj).cap = data.len();
            (*obj).storage = storage_word as *mut BytesStorageObject;
        }
        Value::ptr(tag::BYTES, raw)
    }

    /// Allocates a [`TupleObject`] containing `elems` (rooted across allocation).
    pub fn alloc_tuple(&mut self, elems: &[Value]) -> Value {
        let mark = self.root_mark();
        for &e in elems {
            self.push_root(e);
        }
        let raw = self.alloc_raw(TupleObject::alloc_size(elems.len()));
        let tup = raw.cast::<TupleObject>();
        unsafe {
            (*tup).header = ObjectHeader::new(tag::TUPLE);
            (*tup).len = elems.len();
            let slots = TupleObject::slots_ptr(tup);
            for i in 0..elems.len() {
                *slots.add(i) = self.get_root(mark + i);
            }
        }
        self.pop_roots_to(mark);
        Value::ptr(tag::TUPLE, raw)
    }

    /// Allocates a [`ClosureObject`] capturing `captures` (rooted across allocation).
    pub fn alloc_closure(
        &mut self,
        fn_ptr: *const u8,
        frame_ptr: *const u8,
        layout_id: u32,
        captures: &[Value],
    ) -> Value {
        let mark = self.root_mark();
        for &c in captures {
            self.push_root(c);
        }
        let raw = self.alloc_raw(ClosureObject::alloc_size(captures.len()));
        let clo = raw.cast::<ClosureObject>();
        let hdr = ObjectHeader::with_payload(tag::CLOSURE, layout_id);
        unsafe {
            (*clo).header = hdr;
            (*clo).fn_ptr = fn_ptr;
            (*clo).frame_ptr = frame_ptr;
            (*clo).capture_count = captures.len();
            let dst = ClosureObject::captures_ptr(clo);
            for i in 0..captures.len() {
                *dst.add(i) = self.get_root(mark + i);
            }
        }
        self.pop_roots_to(mark);
        Value::from_object_header(hdr, raw)
    }

    /// Allocates a [`CellObject`] initialized with `initial` (rooted across allocation).
    pub fn alloc_cell(&mut self, initial: Value) -> Value {
        let mark = self.root_mark();
        let idx = self.push_root(initial);
        let raw = self.alloc_raw(CELL_SIZE);
        let val = self.get_root(idx);
        self.pop_roots_to(mark);

        let cell = raw.cast::<CellObject>();
        unsafe {
            (*cell).header = ObjectHeader::new(tag::CELL);
            (*cell).value = val;
        }
        Value::ptr(tag::CELL, raw)
    }

    /// Allocates a [`BoundMethodObject`] binding `receiver` (rooted across allocation).
    pub fn alloc_bound_method(
        &mut self,
        fn_ptr: *const u8,
        layout_id: u32,
        receiver: Value,
    ) -> Value {
        let mark = self.root_mark();
        let idx = self.push_root(receiver);
        let raw = self.alloc_raw(BOUND_METHOD_SIZE);
        let recv = self.get_root(idx);
        self.pop_roots_to(mark);

        let bm = raw.cast::<BoundMethodObject>();
        let hdr = ObjectHeader::with_payload(tag::BOUND_METHOD, layout_id);
        unsafe {
            (*bm).header = hdr;
            (*bm).fn_ptr = fn_ptr;
            (*bm).receiver = recv;
        }
        Value::from_object_header(hdr, raw)
    }

    /// Allocates an [`OwnedObject`] tracked for finalization when unreachable.
    pub fn alloc_owned(
        &mut self,
        data: *mut c_void,
        drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> Value {
        let raw = self.alloc_raw(OWNED_SIZE);
        let obj = raw.cast::<OwnedObject>();
        unsafe {
            (*obj).header = ObjectHeader::new(tag::OWNED);
            (*obj).drop_fn = drop_fn;
            (*obj).data = data;
        }
        self.heap.owned_objects.push(obj);
        self.heap.owned_since_gc += 1;
        Value::ptr(tag::OWNED, raw)
    }
}

impl Drop for Mutator {
    fn drop(&mut self) {
        // Drain any live cleanup-registered instances while `self` and `self.heap.space` are valid.
        let cleanups = std::mem::take(&mut self.heap.cleanup_instances);
        for inst_ptr in cleanups {
            if inst_ptr.is_null() {
                continue;
            }
            let cleanup_fn = unsafe {
                let class = (*inst_ptr).class;
                if class.is_null() {
                    None
                } else {
                    (*class).cleanup_fn
                }
            };
            if let Some(f) = cleanup_fn {
                let m_ptr = ptr::from_mut(self).cast::<c_void>();
                unsafe { f(m_ptr, inst_ptr.cast::<u8>()) };
            }
        }
        // Reclaim the raw-allocated globals buffer after all cleanups finish.
        if !self.header.globals_ptr.is_null() && self.header.globals_len > 0 {
            let slice_ptr =
                ptr::slice_from_raw_parts_mut(self.header.globals_ptr, self.header.globals_len);
            self.header.globals_ptr = ptr::null_mut();
            self.header.globals_len = 0;
            unsafe {
                drop(Box::from_raw(slice_ptr));
            }
        }
    }
}

// ============================================================================
// Cross-Platform C-ABI Allocation & GC Entrypoints
// (scalar `(hdr, pay)` inputs + explicit `out: *mut Value` outputs)
// ============================================================================

/// Slow-path raw bump allocation called from Cranelift-compiled code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc(mutator: *mut Mutator, size: usize) -> *mut u8 {
    unsafe { (*mutator).alloc_raw(size) }
}

/// Allocates a class instance initialized to `null` slots.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_instance(
    mutator: *mut Mutator,
    class: *const ClassObject,
    out: *mut Value,
) {
    let val = unsafe { (*mutator).alloc_instance(class) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `StringObject` from a UTF-8 `(ptr, len)` byte slice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_string(
    mutator: *mut Mutator,
    ptr: *const u8,
    len: usize,
    out: *mut Value,
) {
    let bytes = if len == 0 || ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let s = std::str::from_utf8(bytes).unwrap_or("");
    let val = unsafe { (*mutator).alloc_string(s) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `StringSliceObject` referencing a parent string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_string_slice(
    mutator: *mut Mutator,
    parent_hdr: usize,
    parent_pay: usize,
    byte_offset: usize,
    byte_len: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator };
    let parent = Value::from_parts(parent_hdr, parent_pay);
    let val = match parent.type_id() {
        tag::STRING => {
            let p = parent.as_ptr_unchecked().cast::<StringObject>();
            unsafe { m.alloc_string_slice(p, byte_offset, byte_len) }
        }
        tag::STRING_SLICE => {
            let s = parent.as_ptr_unchecked().cast::<StringSliceObject>();
            let root_parent = unsafe { (*s).parent };
            let root_off = unsafe { (*s).byte_offset.saturating_add(byte_offset) };
            unsafe { m.alloc_string_slice(root_parent, root_off, byte_len) }
        }
        _ => m.alloc_string(""),
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates an empty `ArrayObject` with initial capacity `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_array(
    mutator: *mut Mutator,
    cap: usize,
    elem_ty: *const TypeObject,
    out: *mut Value,
) {
    let val = unsafe { (*mutator).alloc_array(cap, elem_ty) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates an empty `MapObject` with initial capacity `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_map(
    mutator: *mut Mutator,
    cap: usize,
    key_ty: *const TypeObject,
    val_ty: *const TypeObject,
    out: *mut Value,
) {
    let val = unsafe { (*mutator).alloc_map(cap, key_ty, val_ty) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `TupleObject` from an array of `len` values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_tuple(
    mutator: *mut Mutator,
    elems: *const Value,
    len: usize,
    out: *mut Value,
) {
    let slice = if len == 0 || elems.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(elems, len) }
    };
    let val = unsafe { (*mutator).alloc_tuple(slice) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `ClosureObject` from `capture_count` captured values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_closure(
    mutator: *mut Mutator,
    fn_ptr: *const u8,
    frame_ptr: *const u8,
    layout_id: u32,
    captures: *const Value,
    capture_count: usize,
    out: *mut Value,
) {
    let slice = if capture_count == 0 || captures.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(captures, capture_count) }
    };
    let val = unsafe { (*mutator).alloc_closure(fn_ptr, frame_ptr, layout_id, slice) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `CellObject` holding `initial`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_cell(
    mutator: *mut Mutator,
    initial_hdr: usize,
    initial_pay: usize,
    out: *mut Value,
) {
    let val = unsafe { (*mutator).alloc_cell(Value::from_parts(initial_hdr, initial_pay)) };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Allocates a `BoundMethodObject` binding `receiver`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_alloc_bound_method(
    mutator: *mut Mutator,
    fn_ptr: *const u8,
    layout_id: u32,
    receiver_hdr: usize,
    receiver_pay: usize,
    out: *mut Value,
) {
    let val = unsafe {
        (*mutator).alloc_bound_method(
            fn_ptr,
            layout_id,
            Value::from_parts(receiver_hdr, receiver_pay),
        )
    };
    if !out.is_null() {
        unsafe { *out = val };
    }
}

/// Explicitly triggers a Cheney garbage-collection cycle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_collect(mutator: *mut Mutator) {
    unsafe { (*mutator).collect(0) };
}
