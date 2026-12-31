//! Shared [`Runtime`] and per-thread [`OSWorker`] (`Mutator<WorkerRuntimeHeader>`)
//! layered directly on `bex2_heap`.

use std::{
    cell::UnsafeCell,
    collections::HashMap,
    ffi::c_void,
    mem::{align_of, offset_of, size_of},
    ops::{Deref, DerefMut},
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, OnceLock, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
    },
};

use baml_type::TyTemplate;
use bex2_heap::{
    ArenaAlloc, Heap, INITIAL_SPACE_SIZE, MUTATOR_ANCHOR_HEAD_OFFSET,
    MUTATOR_CARD_TABLE_BIAS_OFFSET, MUTATOR_STACK_LIMIT_OFFSET, MUTATOR_TLAB_BUMP_OFFSET,
    MUTATOR_TLAB_LIMIT_OFFSET, Mutator, MutatorExt, PackageArenaBuilder, PackageArenaSizer,
    RootVisitor, SafepointCoordinator, StackMaps, class_alloc_size, instance_to_value,
    rust_instance_to_value,
};
use bex2_heap_types::{
    AbiArc, AbiMutPtr, AbiPtr, AbiUsize, ArenaList, ArenaMap, ArenaOption, CalleeLayout,
    CellObject, ClassField, ClassFieldAttributes, ClassKind, ClassObject, EntryPoint, EnumObject,
    FunctionIdentity, Object, ObjectLayout, PackageKind, PackageObject, RawFunctionObject,
    RawFunctionTypeParam, RawFunctionValueParam, RustInstanceData, RustPayloadKind, SharedStr,
    ThinArc, ThinPtr, TombstoneObject, TypeObject, TypeTag, Value, write_header,
};
use rustc_hash::FxHashMap;

use crate::{
    abi::{
        TAG_OBJ_ARRAY, TAG_OBJ_BIGINT, TAG_OBJ_BYTES, TAG_OBJ_CELL, TAG_OBJ_FUNCTION,
        TAG_OBJ_FUTURE, TAG_OBJ_GENERIC, TAG_OBJ_MAP, TAG_OBJ_STRING, TAG_OBJ_TUPLE, UnwindTable,
        value_layout,
    },
    static_meta::WellKnownClass,
};

/// Allocates an arena-owned [`ClassObject`] with no package, docstring,
/// methods or cleanup inside a dedicated [`bex2_heap_types::PackageArena`]
/// registered on `heap`, with untyped (`Unknown`) `fields`.
fn alloc_synthetic_class(
    heap: &Heap,
    name: &str,
    namespace: Option<&str>,
    kind: ClassKind,
    type_tag: TypeTag,
    fields: &[&str],
) -> ThinPtr<ClassObject> {
    let cls_size = class_alloc_size(fields.len());
    let mut sizer = PackageArenaSizer::new();
    sizer.alloc_unsized_object::<ClassObject>(cls_size);
    let mut builder = PackageArenaBuilder::new(sizer.capacity());

    let field_count = u16::try_from(fields.len()).expect("synthetic field count fits in u16");

    let raw = builder.reserve_unsized_slot(cls_size).as_ptr();
    #[allow(clippy::ptr_as_ptr)]
    let prefix =
        ptr::slice_from_raw_parts_mut(raw.cast::<TombstoneObject>(), 0) as *mut ClassObject;
    let cls_ptr = unsafe {
        write_header(raw, ObjectLayout::Class);
        (&raw mut (*prefix).field_count).write(field_count);
        (&raw mut (*prefix).type_args).write(0);
        (&raw mut (*prefix).kind).write(kind);
        (&raw mut (*prefix).type_tag).write(type_tag);
        (&raw mut (*prefix).name).write(SharedStr::from(name));
        (&raw mut (*prefix).package).write(None);
        (&raw mut (*prefix).namespace_path).write(namespace.map(SharedStr::from));
        (&raw mut (*prefix).docstring).write(None);
        (&raw mut (*prefix).methods).write(ArenaMap::empty());
        (&raw mut (*prefix).cleanup).write(ArenaOption::None);
        (&raw mut (*prefix).tags).write(bex2_heap_types::ArenaList::empty());
        (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
        let fields_ptr = (&raw mut (*prefix).fields).cast::<ClassField>();
        for (fi, &fname) in fields.iter().enumerate() {
            fields_ptr.add(fi).write(ClassField {
                name: SharedStr::from(fname),
                ty: TyTemplate::Unknown,
                docstring: None,
                attrs: ClassFieldAttributes {
                    alias: None,
                    skip: false,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                },
                tags: bex2_heap_types::ArenaList::empty(),
            });
        }
        let ptr = ThinPtr::<ClassObject>::from_addr(NonNull::new_unchecked(raw.cast()));
        builder.register_object_drop(ptr.cast::<Object>());
        ptr
    };

    let arena = builder.finish();
    unsafe { heap.register_owned_arena(arena, None) };
    cls_ptr
}

/// Allocates the 0-field `ClassKind::RUST` sentinel [`ClassObject`] used for
/// untyped internal `$rust_type` handles (`alloc_rust_handle(None, ...)`).
fn alloc_anonymous_rust_class(heap: &Heap) -> ThinPtr<ClassObject> {
    alloc_synthetic_class(
        heap,
        "$rust_type",
        None,
        ClassKind::RUST,
        TypeTag::from_raw(u64::from(TAG_OBJ_GENERIC.raw())),
        &[],
    )
}

/// Allocates a minimal arena-owned [`ClassObject`] for a [`WellKnownClass`] when
/// running bare Rust unit tests that did not materialize stdlib metadata.
fn alloc_synthetic_well_known_class(heap: &Heap, wk: WellKnownClass) -> ThinPtr<ClassObject> {
    let (ns, name) = wk.baml_path();
    let mut kind = ClassKind::empty();
    if wk.is_panic() {
        kind |= ClassKind::PANIC;
    }
    if wk.is_rust() {
        kind |= ClassKind::RUST;
    }
    // Synthetic non-colliding nominal tag above `CLASS_BASE`.
    let synth_tag = TypeTag::from_raw(0x7FFF_FF00 + wk.index() as u64);
    alloc_synthetic_class(heap, name, Some(ns), kind, synth_tag, wk.field_names())
}

/// Process-wide callback registered by `bex2_runtime` to trace the intrusive chain
/// of active BEP-092 `NativeAsyncOp` root tables attached to `BexTask::active_async_op`
/// or `WorkerRuntimeHeader::active_async_op`.
pub type AsyncOpRootVisitorFn = unsafe fn(head: *mut c_void, visitor: &mut dyn RootVisitor);

static ASYNC_OP_ROOT_VISITOR: OnceLock<AsyncOpRootVisitorFn> = OnceLock::new();

/// Registers the process-wide callback used during Stop-The-World GC to trace
/// active native async operation root tables (`NB-85`).
#[inline]
pub fn register_async_op_root_visitor(f: AsyncOpRootVisitorFn) {
    let _ = ASYNC_OP_ROOT_VISITOR.set(f);
}

/// Visits an intrusive chain of active native async operations rooted at `head`.
///
/// # Safety
/// Must only be called during Stop-The-World GC while mutators are paused, with
/// `head` either null or pointing to a valid chain of ops registered via
/// [`register_async_op_root_visitor`].
#[inline]
pub unsafe fn visit_active_async_op_roots(head: *mut c_void, visitor: &mut dyn RootVisitor) {
    if !head.is_null()
        && let Some(&f) = ASYNC_OP_ROOT_VISITOR.get()
    {
        unsafe { f(head, visitor) };
    }
}

/// Stop-The-World GC root visitor for [`Runtime::globals`] and the pre-allocated
/// [`Runtime::stack_overflow_pair`].
unsafe fn visit_runtime_globals(context: *const c_void, visitor: &mut dyn RootVisitor) {
    if context.is_null() {
        return;
    }
    let rt = unsafe { &*context.cast::<Runtime>() };
    let globals = unsafe { &mut *rt.globals.get() };
    for slot in globals.iter_mut() {
        unsafe { visitor.visit_value(ptr::from_mut(slot), false) };
    }
    let so_pair = unsafe { &mut *rt.stack_overflow_pair.get() };
    unsafe {
        visitor.visit_value(&raw mut so_pair[0], false);
        visitor.visit_value(&raw mut so_pair[1], false);
    }
}

/// Well-known builtin class and enum descriptors registered once during
/// static metadata materialization and read lock-free thereafter.
pub struct WellKnownClasses {
    pub classes: [AtomicPtr<u8>; WellKnownClass::COUNT],
    pub ordering_enum: AtomicPtr<u8>,
}

impl WellKnownClasses {
    pub const fn new() -> Self {
        Self {
            classes: [const { AtomicPtr::new(ptr::null_mut()) }; WellKnownClass::COUNT],
            ordering_enum: AtomicPtr::new(ptr::null_mut()),
        }
    }
}

impl Default for WellKnownClasses {
    fn default() -> Self {
        Self::new()
    }
}

/// Process-wide shared runtime owning the Cheney [`Heap`], [`SafepointCoordinator`],
/// program globals, unwind table, well-known class cache, and optional scheduler pointer.
pub struct Runtime {
    pub heap: Arc<Heap>,
    pub safepoint: Arc<SafepointCoordinator>,
    pub stack_maps: StackMaps,
    pub unwind_table: *const UnwindTable,
    pub scheduler: AtomicPtr<c_void>,
    /// Opaque pointer to the `'static` immutable `MaterializedProgram` anchored
    /// by `bex2_runtime` (`null` before `baml_rt_init_static_metadata`).
    static_program: AtomicPtr<c_void>,
    pub well_known: WellKnownClasses,
    globals: UnsafeCell<Box<[Value]>>,
    /// Synchronized mirror of `globals.len()`, updated on [`Self::grow_globals`]
    /// so non-STW callers (such as `prepare_scion` in `IN_NATIVE`) can read the
    /// length without racing against slice reallocation.
    globals_len: AtomicUsize,
    /// Pre-allocated `(StackOverflow, Context)` pair for zero-allocation stack
    /// overflow reporting (`NB-70` + `NB-18`), forwarded in-place by STW GC.
    stack_overflow_pair: UnsafeCell<[Value; 2]>,
    stack_overflow_ready: AtomicBool,
    stack_overflow_init_lock: Mutex<()>,
    synthetic_well_known_lock: Mutex<()>,
    anonymous_rust_class: ThinPtr<ClassObject>,
    synthetic_closure_fns: Mutex<HashMap<SyntheticClosureKey, ThinPtr<RawFunctionObject>>>,
    /// Optional per-runtime CLI `argv` override configured by embedders or
    /// `cli_entry`; falls back to `std::env::args()` when `None`.
    argv: RwLock<Option<Vec<String>>>,
    /// Monotonic `baml.spawn.TaskId` allocator scoped to this [`Runtime`] so IDs
    /// remain unique across slab recycling and scheduler replacement.
    next_task_id: AtomicU64,
}

type SyntheticClosureKey = (u32, u32, Vec<Option<String>>);

#[inline]
fn load_class_ptr(slot: &AtomicPtr<u8>) -> Option<ThinPtr<ClassObject>> {
    NonNull::new(slot.load(Ordering::Acquire).cast::<()>())
        .map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

#[inline]
fn store_class_ptr(slot: &AtomicPtr<u8>, cls: Option<ThinPtr<ClassObject>>) {
    let raw = cls.map_or(ptr::null_mut(), |p| p.addr().as_ptr().cast::<u8>());
    slot.store(raw, Ordering::Release);
}

#[inline]
fn load_enum_ptr(slot: &AtomicPtr<u8>) -> Option<ThinPtr<EnumObject>> {
    NonNull::new(slot.load(Ordering::Acquire).cast::<()>())
        .map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

#[inline]
fn store_enum_ptr(slot: &AtomicPtr<u8>, en: Option<ThinPtr<EnumObject>>) {
    let raw = en.map_or(ptr::null_mut(), |p| p.addr().as_ptr().cast::<u8>());
    slot.store(raw, Ordering::Release);
}

unsafe impl Send for Runtime {}
unsafe impl Sync for Runtime {}

impl Runtime {
    /// Creates a new [`Runtime`] with the default 8 MiB initial semi-space.
    pub fn new(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
    ) -> Arc<Self> {
        Self::with_initial_heap_size(global_count, stack_maps, unwind_table, INITIAL_SPACE_SIZE)
    }

    /// Creates a new [`Runtime`] with an explicit initial semi-space byte size.
    pub fn with_initial_heap_size(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
        initial_heap_size: usize,
    ) -> Arc<Self> {
        #[cfg(target_arch = "x86_64")]
        assert!(
            std::arch::is_x86_feature_detected!("cmpxchg16b"),
            "bex2 requires x86-64 CMPXCHG16B (CX16) support for lock-free 128-bit GC slots"
        );
        let heap = Arc::new(Heap::with_initial_size(initial_heap_size));
        let anonymous_rust_class = alloc_anonymous_rust_class(&heap);
        let safepoint = Arc::new(SafepointCoordinator::with_stack_maps(stack_maps.clone()));

        let globals = vec![Value::NULL; global_count].into_boxed_slice();
        let rt = Arc::new(Self {
            heap,
            safepoint,
            stack_maps,
            unwind_table,
            scheduler: AtomicPtr::new(ptr::null_mut()),
            static_program: AtomicPtr::new(ptr::null_mut()),
            well_known: WellKnownClasses::new(),
            globals: UnsafeCell::new(globals),
            globals_len: AtomicUsize::new(global_count),
            stack_overflow_pair: UnsafeCell::new([Value::NULL, Value::NULL]),
            stack_overflow_ready: AtomicBool::new(false),
            stack_overflow_init_lock: Mutex::new(()),
            synthetic_well_known_lock: Mutex::new(()),
            anonymous_rust_class,
            synthetic_closure_fns: Mutex::new(HashMap::new()),
            argv: RwLock::new(None),
            next_task_id: AtomicU64::new(1),
        });

        let rt_ptr = Arc::as_ptr(&rt).cast::<c_void>();
        unsafe {
            rt.safepoint
                .add_extra_root_visitor(visit_runtime_globals, rt_ptr);
        }
        rt
    }

    /// Installs the immutable `'static` `MaterializedProgram` pointer.
    ///
    /// # Safety
    /// `ptr` must be null or point to a validly initialized `'static`
    /// `MaterializedProgram` that outlives this [`Runtime`].
    #[inline]
    pub unsafe fn set_static_program(&self, ptr: *mut c_void) {
        self.static_program.store(ptr, Ordering::Release);
    }

    /// Returns the installed `MaterializedProgram` pointer (or null before initialization).
    #[inline]
    pub fn static_program(&self) -> *mut c_void {
        self.static_program.load(Ordering::Acquire)
    }

    /// Grows the global slot array to at least `len` slots, keeping every
    /// value; new slots hold `null`. Returns the new `(globals_ptr,
    /// globals_len)`.
    ///
    /// # Safety
    ///
    /// The array is reallocated. No worker may hold the old `globals_ptr`
    /// afterwards: the caller refreshes every worker's cached pointer
    /// ([`OSWorker::refresh_globals`]) before any of them runs compiled code
    /// again, and no collection may run concurrently.
    pub unsafe fn grow_globals(&self, len: usize) -> (*mut Value, usize) {
        // SAFETY: the caller excludes concurrent readers and the collector.
        let slot = unsafe { &mut *self.globals.get() };
        if slot.len() < len {
            let mut grown = Vec::with_capacity(len);
            grown.extend_from_slice(slot);
            grown.resize(len, Value::NULL);
            *slot = grown.into_boxed_slice();
            self.globals_len.store(slot.len(), Ordering::Release);
        }
        (slot.as_mut_ptr(), slot.len())
    }

    /// Configures the CLI `argv` list owned by this [`Runtime`], read by
    /// `baml.sys.argv()`.
    pub fn set_argv(&self, args: Vec<String>) {
        *self.argv.write().unwrap_or_else(PoisonError::into_inner) = Some(args);
    }

    /// Returns this [`Runtime`]'s configured CLI `argv`, falling back to
    /// `std::env::args().collect()` when [`Runtime::set_argv`] has not been called.
    pub fn argv(&self) -> Vec<String> {
        if let Some(args) = self
            .argv
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            args.clone()
        } else {
            std::env::args().collect()
        }
    }

    /// Allocates the next unique, non-zero, monotonically increasing `TaskId`
    /// for this [`Runtime`].
    #[inline]
    pub fn alloc_task_id(&self) -> u64 {
        self.next_task_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Returns the current number of global slots in a thread-safe manner
    /// without reading `self.globals` directly.
    #[inline]
    pub fn globals_len(&self) -> usize {
        self.globals_len.load(Ordering::Acquire)
    }

    /// Returns `(globals_ptr, globals_len)` for caching in [`WorkerRuntimeHeader`].
    #[inline]
    pub fn globals_raw_parts(&self) -> (*mut Value, usize) {
        let slice = unsafe { &mut *self.globals.get() };
        (slice.as_mut_ptr(), slice.len())
    }

    /// Returns the sentinel [`ClassObject`] for untyped `$rust_type` handles.
    #[inline]
    pub const fn anonymous_rust_class(&self) -> ThinPtr<ClassObject> {
        self.anonymous_rust_class
    }

    /// Returns a cached arena-resident [`RawFunctionObject`] describing a synthetic
    /// closure with `type_arg_count` type arguments and `capture_count` cell captures.
    pub fn synthetic_closure_fn(
        &self,
        type_arg_count: u32,
        capture_count: u32,
    ) -> ThinPtr<RawFunctionObject> {
        self.synthetic_closure_fn_with_params(type_arg_count, capture_count, &[])
    }

    /// Returns a cached arena-resident [`RawFunctionObject`] describing a synthetic
    /// closure with `type_arg_count` type arguments, `capture_count` cell captures,
    /// and optional/positional `param_layout` (`None` = positional, `Some(name)` = kwarg).
    pub fn synthetic_closure_fn_with_params(
        &self,
        type_arg_count: u32,
        capture_count: u32,
        param_layout: &[Option<String>],
    ) -> ThinPtr<RawFunctionObject> {
        let key = (type_arg_count, capture_count, param_layout.to_vec());
        let mut guard = self.synthetic_closure_fns.lock().unwrap();
        if let Some(&existing) = guard.get(&key) {
            return existing;
        }
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_value::<PackageObject>();
        sizer.alloc_slice::<RawFunctionTypeParam>(type_arg_count as usize);
        if !param_layout.is_empty() {
            sizer.alloc_slice::<RawFunctionValueParam>(param_layout.len());
        }
        sizer.alloc_value::<RawFunctionObject>();
        let mut builder = PackageArenaBuilder::new(sizer.capacity());
        let arena_ptr = builder.arena_ptr();

        let pkg = builder.write_object(PackageObject::new(
            PackageKind::Ordinary,
            SharedStr::from("$synthetic"),
            SharedStr::from("0.0.0"),
            arena_ptr,
            ArenaList::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaOption::None,
            ArenaOption::None,
        ));
        let type_args = builder.write_slice((0..type_arg_count).map(|_| RawFunctionTypeParam {
            name: SharedStr::from("T"),
            bounds: ArenaList::empty(),
        }));
        let value_args = if param_layout.is_empty() {
            ArenaList::empty()
        } else {
            builder.write_slice(param_layout.iter().enumerate().map(|(i, opt)| match opt {
                Some(name) => RawFunctionValueParam {
                    name: SharedStr::from(name.as_str()),
                    is_kwarg: true,
                    ty: TyTemplate::Unknown,
                },
                None => RawFunctionValueParam {
                    name: SharedStr::from(format!("arg{i}").as_str()),
                    is_kwarg: false,
                    ty: TyTemplate::Unknown,
                },
            }))
        };
        let entry = unsafe { EntryPoint::from_ptr(NonNull::dangling()) };
        let func = builder.write_object(RawFunctionObject::new(
            CalleeLayout::EMPTY,
            entry,
            FunctionIdentity::Init,
            pkg,
            None,
            None,
            type_args,
            value_args,
            None,
            ArenaList::empty(),
            capture_count,
            0,
            false,
        ));
        let arena = builder.finish();
        unsafe { self.heap.register_owned_arena(arena, None) };
        guard.insert(key, func);
        func
    }

    /// Returns the registered [`ClassObject`] for `kind`, if materialized.
    #[inline]
    pub fn well_known_class(&self, kind: WellKnownClass) -> Option<ThinPtr<ClassObject>> {
        load_class_ptr(&self.well_known.classes[kind.index()])
    }

    /// Registers the [`ClassObject`] for `kind`.
    #[inline]
    pub fn set_well_known_class(&self, kind: WellKnownClass, cls: Option<ThinPtr<ClassObject>>) {
        store_class_ptr(&self.well_known.classes[kind.index()], cls);
    }

    /// Returns the registered [`ClassObject`] for `kind` on the lock-free fast
    /// path, lazily synthesizing an arena-owned fallback ONLY for bare Rust
    /// unit tests that did not materialize stdlib metadata.
    #[inline]
    pub fn resolve_or_synth_well_known(&self, kind: WellKnownClass) -> ThinPtr<ClassObject> {
        if let Some(cls) = self.well_known_class(kind) {
            return cls;
        }
        self.synth_well_known_slow(kind)
    }

    #[cold]
    #[inline(never)]
    fn synth_well_known_slow(&self, kind: WellKnownClass) -> ThinPtr<ClassObject> {
        let _guard = self.synthetic_well_known_lock.lock().unwrap();
        if let Some(cls) = self.well_known_class(kind) {
            return cls;
        }
        let cls = alloc_synthetic_well_known_class(&self.heap, kind);
        self.set_well_known_class(kind, Some(cls));
        cls
    }

    /// Returns the registered `baml.ops.Ordering` enum, if any.
    #[inline]
    pub fn ordering_enum(&self) -> Option<ThinPtr<EnumObject>> {
        load_enum_ptr(&self.well_known.ordering_enum)
    }

    /// Registers the `baml.ops.Ordering` enum.
    #[inline]
    pub fn set_ordering_enum(&self, en: Option<ThinPtr<EnumObject>>) {
        store_enum_ptr(&self.well_known.ordering_enum, en);
    }

    /// Returns `true` if the pre-allocated `(StackOverflow, Context)` pair has
    /// already been installed on this runtime.
    #[inline]
    pub fn has_stack_overflow_pair(&self) -> bool {
        self.stack_overflow_ready.load(Ordering::Acquire)
    }

    /// Returns the pre-allocated `(StackOverflow, Context)` pair with zero
    /// allocations, GC, or locks.
    #[inline]
    pub fn stack_overflow_pair(&self) -> Option<(Value, Value)> {
        if !self.stack_overflow_ready.load(Ordering::Acquire) {
            return None;
        }
        let pair = unsafe { *self.stack_overflow_pair.get() };
        Some((pair[0], pair[1]))
    }

    /// Installs the pre-allocated `(StackOverflow, Context)` pair once.
    ///
    /// Must be called with no allocation/safepoint occurring inside this function
    /// (caller allocates `exc` and `ctx` first).
    pub fn install_stack_overflow_pair(&self, exc: Value, ctx: Value) {
        let _guard = self.stack_overflow_init_lock.lock().unwrap();
        if self.stack_overflow_ready.load(Ordering::Relaxed) {
            return;
        }
        let pair = unsafe { &mut *self.stack_overflow_pair.get() };
        pair[0] = exc;
        pair[1] = ctx;
        self.stack_overflow_ready.store(true, Ordering::Release);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let rt_ptr = ptr::from_ref(self).cast::<c_void>();
        self.safepoint
            .remove_extra_root_visitor(visit_runtime_globals, rt_ptr);
    }
}

/// Fixed `#[repr(C, align(16))]` runtime/scheduler ABI extension embedded inline
/// at offset `+48` of [`OSWorker`] (`Mutator<WorkerRuntimeHeader>`).
///
/// Compiled code and naked scheduler assembly access both [`bex2_heap::MutatorHeader`]
/// (`+0..+48`) and these fields (`+48..`) off one pinned register (`x21` on aarch64,
/// `r15` on `x86_64`) with zero extra indirection.
///
/// Pointer-sized fields use 8-byte ABI newtypes (`AbiPtr`, `AbiMutPtr`, `AbiArc`,
/// `AbiUsize`) and counts are `u64`, so all compiled-code offsets `+0..+272` are
/// identical on wasm32 and 64-bit targets.
/// Per-worker `WorkerRuntimeHeader::park_flags` bit: when set and
/// `current_task == null` (`rust_depth == 0`), an unexpected suspension in an
/// inline non-waiting host call sets [`PARK_FLAG_INLINE_PARKED`] and unwinds
/// with an exception instead of aborting the host process.
pub const PARK_FLAG_INLINE_ERROR: u32 = 1 << 0;

/// Set by `return_to_scheduler` alongside a pending exception when
/// [`PARK_FLAG_INLINE_ERROR`] prevented an abort during an inline host call.
pub const PARK_FLAG_INLINE_PARKED: u32 = 1 << 1;

#[repr(C, align(16))]
#[expect(clippy::pub_underscore_fields)]
pub struct WorkerRuntimeHeader {
    /// Cached base pointer to the shared `Runtime` global `Value` slots (`OSWorker` offset +48).
    pub globals_ptr: AbiMutPtr<Value>,
    /// Number of program global `Value` slots (`OSWorker` offset +56).
    pub globals_len: u64,
    /// Active thrown exception value (`OSWorker` offset +64; automatically GC-traced).
    pub thrown_value: Value,
    /// Optional context / stack-trace value attached to the exception (`OSWorker` offset +80; automatically GC-traced).
    pub thrown_context: Value,
    /// Worker status word (`OSWorker` offset +96). Byte 0 ([`WORKER_STATUS_EXCEPTION`])
    /// is non-zero when an uncaught exception is pending. Byte 1
    /// ([`WORKER_STATUS_SUSPENDING`]) is non-zero while a wasm task is unwinding to the
    /// driver to suspend; native code never sets it.
    pub has_exception: u64,
    /// Dense `0..N-1` worker index (`OSWorker` offset +104).
    pub worker_id: u32,
    /// Non-zero while executing inside a synchronous C->BAML callback (`OSWorker` offset +108).
    pub rust_depth: u32,
    /// Active `*mut BexTask` pointer, or null when on `scheduler_sp` / idle (`OSWorker` offset +112).
    pub current_task: AbiMutPtr<c_void>,
    /// Saved OS-thread stack pointer where Rust scheduler & GC code execute (`OSWorker` offset +120).
    pub scheduler_sp: AbiUsize,
    /// Back-pointer to the process-wide shared `Runtime` (`OSWorker` offset +128).
    pub runtime_ptr: AbiPtr<c_void>,
    /// Per-worker scheduler / debug flags (`OSWorker` offset +136).
    pub park_flags: u32,
    /// Explicit alignment padding (`OSWorker` offset +140).
    pub _pad0: u32,
    /// Per-worker optional telemetry producer pointer; null when telemetry is off (`OSWorker` offset +144).
    pub telemetry_state: AbiMutPtr<c_void>,
    /// Windows x64 TEB save area; null on Unix (`OSWorker` offset +152).
    pub scheduler_teb_save: AbiMutPtr<c_void>,
    /// Innermost active `catch` handler's `baml.errors.Context` (`OSWorker` offset +160; GC-traced).
    pub handling_ctx: Value,
    /// Conversion target error recorded by `preserve_error_context` (`OSWorker` offset +176; GC-traced).
    pub transfer_target: Value,
    /// Handler `baml.errors.Context` paired with `transfer_target` (`OSWorker` offset +192; GC-traced).
    pub transfer_ctx: Value,
    /// Immediate synchronous result slot for `Bep092CallAbi::Async` fast-path completion
    /// (`OSWorker` offset +208; automatically GC-traced, cleared immediately by caller).
    pub async_fast_result: Value,
    /// Strong handle keeping the process-wide shared [`Runtime`] alive (`OSWorker` offset +224).
    pub runtime: AbiArc<Runtime>,
    /// Fallback intrusive head of active BEP-092 `NativeAsyncOp`s when `current_task` is null
    /// (standalone `OSWorker` without a `BexTask`; GC-traced in `visit_roots`; `OSWorker` offset +232).
    pub active_async_op: AbiMutPtr<c_void>,
    /// Boxed result delivered to a resumed wasm frame, or produced by a completed one
    /// (`OSWorker` offset +240; GC-traced). Unused on native targets.
    pub resume_value: Value,
    /// Linear-memory frame pointer of the innermost compiled wasm frame that made a
    /// runtime call (`OSWorker` offset +256). Unused on native targets.
    pub top_fp: AbiUsize,
    /// Preemption fuel for wasm loop back edges (`OSWorker` offset +264). Unused on native targets.
    pub fuel: i32,
    /// Explicit alignment padding (`OSWorker` offset +268).
    pub _pad1: u32,
    /// Lowest address of the running task's linear-memory stack (`OSWorker` offset +272).
    /// `stack_limit` may lie above it: see `baml_rt_stack_suspend`. Unused on native targets.
    pub stack_floor: AbiUsize,
    /// Arguments and type arguments of the indirect call this worker is about to make
    /// (`OSWorker` offset +280; trailing target-sized Rust fields start here).
    ///
    /// Not GC-traced: compiled code passes pointers into it straight to a trampoline, which
    /// loads every argument before it can allocate, suspend, or make another call. Living
    /// outside the GC heap, it may hold `Value::OMITTED`.
    pub call_args: Vec<Value>,
    /// Lazily assigned monotonic `TaskId` (`0` = unassigned) for direct invocations
    /// running without a `BexTask` (e.g., Windows x86-64 CLI entry or standalone
    /// worker tests). Scoped to one direct invocation and reset on entry/exit.
    pub direct_task_id: u64,
    /// What `baml_rt_eval_type_template` returned, by the program's address, the template's
    /// index in it and the address of each frame type argument it read.
    ///
    /// Not GC-traced: a [`TypeObject`] is not a GC object. Every one lives, unmoved and
    /// unchanged, until the heap drops (interned, in a package arena, or a sentinel), and the
    /// heap outlives this worker, so an address names one type for as long as the entry lives.
    pub type_template_cache: FxHashMap<Box<[usize]>, ThinPtr<TypeObject>>,
    /// What `resolve_virtual_trampoline` resolved: by the program's address, the interface,
    /// method and frame capacity, the receiver's class and the address of each receiver
    /// and interface type argument, the entry point and the address of each frame type
    /// argument it wrote.
    ///
    /// Not GC-traced: classes, interfaces and functions live in package arenas, and a
    /// [`TypeObject`] is not a GC object (interned, in a package arena, or a sentinel). Every
    /// one lives, unmoved and unchanged, until the heap drops, and the heap outlives this
    /// worker, so an address names one object for as long as the entry lives.
    pub virtual_cache: FxHashMap<Box<[usize]>, VirtualCacheEntry>,
}

/// A resolution in [`WorkerRuntimeHeader::virtual_cache`].
pub struct VirtualCacheEntry {
    /// The entry point of the method the call resolved to.
    pub entry: usize,
    /// The address of each frame type argument, in order.
    pub frame: Box<[usize]>,
}

unsafe impl Send for WorkerRuntimeHeader {}

impl MutatorExt for WorkerRuntimeHeader {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        unsafe {
            visitor.visit_value(&raw mut self.thrown_value, false);
            visitor.visit_value(&raw mut self.thrown_context, false);
            visitor.visit_value(&raw mut self.handling_ctx, false);
            visitor.visit_value(&raw mut self.transfer_target, false);
            visitor.visit_value(&raw mut self.transfer_ctx, false);
            visitor.visit_value(&raw mut self.async_fast_result, false);
            visitor.visit_value(&raw mut self.resume_value, false);
            visit_active_async_op_roots(self.active_async_op.get(), visitor);
        }
    }
}

/// Per-OS-thread execution worker: transparent newtype over
/// [`Mutator<WorkerRuntimeHeader>`] with [`bex2_heap::MutatorHeader`] at
/// `+0..+48` and [`WorkerRuntimeHeader`] at `+48..`.
#[repr(transparent)]
pub struct OSWorker(pub Mutator<WorkerRuntimeHeader>);

impl Deref for OSWorker {
    type Target = Mutator<WorkerRuntimeHeader>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for OSWorker {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Alias kept for C-ABI entrypoints that accept the worker pointer at offset 0.
pub type OSWorkerHeader = OSWorker;

// ============================================================================
// Pinned OSWorker Byte Offsets (Compiled Code & Naked Scheduler Assembly)
// ============================================================================

pub use bex2_heap::{CARD_SHIFT, LARGE_OBJECT_THRESHOLD};

pub const OS_WORKER_ALLOCATION_CURSOR_OFFSET: usize = MUTATOR_TLAB_BUMP_OFFSET;
pub const OS_WORKER_ALLOCATION_LIMIT_OFFSET: usize = MUTATOR_TLAB_LIMIT_OFFSET;
pub const OS_WORKER_STACK_LIMIT_OFFSET: usize = MUTATOR_STACK_LIMIT_OFFSET;
pub const OS_WORKER_ANCHOR_HEAD_OFFSET: usize = MUTATOR_ANCHOR_HEAD_OFFSET;
pub const OS_WORKER_CARD_TABLE_BIAS_OFFSET: usize = MUTATOR_CARD_TABLE_BIAS_OFFSET;

const EXT_BASE: usize = offset_of!(Mutator<WorkerRuntimeHeader>, ext);
pub const OS_WORKER_GLOBALS_PTR_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, globals_ptr);
pub const OS_WORKER_GLOBALS_LEN_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, globals_len);
pub const OS_WORKER_THROWN_VALUE_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, thrown_value);
pub const OS_WORKER_THROWN_CONTEXT_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, thrown_context);
pub const OS_WORKER_HAS_EXCEPTION_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, has_exception);
pub const OS_WORKER_ID_OFFSET: usize = EXT_BASE + offset_of!(WorkerRuntimeHeader, worker_id);
pub const OS_WORKER_RUST_DEPTH_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, rust_depth);
pub const OS_WORKER_CURRENT_TASK_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, current_task);
pub const OS_WORKER_SCHEDULER_SP_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, scheduler_sp);
pub const OS_WORKER_RUNTIME_OFFSET: usize = EXT_BASE + offset_of!(WorkerRuntimeHeader, runtime_ptr);
pub const OS_WORKER_PARK_FLAGS_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, park_flags);
pub const OS_WORKER_TELEMETRY_STATE_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, telemetry_state);
pub const OS_WORKER_SCHEDULER_TEB_SAVE_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, scheduler_teb_save);
pub const OS_WORKER_HANDLING_CTX_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, handling_ctx);
pub const OS_WORKER_TRANSFER_TARGET_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, transfer_target);
pub const OS_WORKER_TRANSFER_CTX_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, transfer_ctx);
pub const OS_WORKER_ASYNC_FAST_RESULT_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, async_fast_result);
pub const OS_WORKER_RUNTIME_ARC_OFFSET: usize = EXT_BASE + offset_of!(WorkerRuntimeHeader, runtime);
pub const OS_WORKER_ACTIVE_ASYNC_OP_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, active_async_op);

/// The worker status word: [`OS_WORKER_HAS_EXCEPTION_OFFSET`] under the name the wasm
/// design uses. A `u64` whose byte 0 is the exception flag and byte 1 the suspending flag.
pub const OS_WORKER_STATUS_OFFSET: usize = OS_WORKER_HAS_EXCEPTION_OFFSET;
/// Byte of the status word that is non-zero while a wasm task is suspending.
pub const OS_WORKER_SUSPENDING_OFFSET: usize = OS_WORKER_STATUS_OFFSET + 1;
/// Bit of the status word (read as a little-endian `u64`) for a pending exception.
pub const WORKER_STATUS_EXCEPTION: u64 = 0x0000_0000_0000_0001;
/// Mask of byte 0 of the status word (exception pending).
pub const WORKER_STATUS_EXCEPTION_MASK: u64 = 0x0000_0000_0000_00ff;
/// Bit of the status word (read as a little-endian `u64`) for a suspending wasm task.
pub const WORKER_STATUS_SUSPENDING: u64 = 0x0000_0000_0000_0100;
/// Mask of byte 1 of the status word (suspending).
pub const WORKER_STATUS_SUSPENDING_MASK: u64 = 0x0000_0000_0000_ff00;

/// Offset of the boxed resume [`Value`] (16 bytes, 16-byte aligned).
pub const OS_WORKER_RESUME_VALUE_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, resume_value);
/// Offset of the top compiled frame pointer (8-byte slot; 32-bit address on wasm).
pub const OS_WORKER_TOP_FP_OFFSET: usize = EXT_BASE + offset_of!(WorkerRuntimeHeader, top_fp);
/// Offset of the `i32` preemption fuel counter.
pub const OS_WORKER_FUEL_OFFSET: usize = EXT_BASE + offset_of!(WorkerRuntimeHeader, fuel);
/// Lowest address of the running wasm task's stack.
pub const OS_WORKER_STACK_FLOOR_OFFSET: usize =
    EXT_BASE + offset_of!(WorkerRuntimeHeader, stack_floor);

const _: () = assert!(offset_of!(Mutator<WorkerRuntimeHeader>, header) == 0);
const _: () = assert!(size_of::<OSWorker>() == size_of::<Mutator<WorkerRuntimeHeader>>());
const _: () = assert!(align_of::<OSWorker>() == align_of::<Mutator<WorkerRuntimeHeader>>());
const _: () = assert!(EXT_BASE == 48);
const _: () = assert!(OS_WORKER_ALLOCATION_CURSOR_OFFSET == 0);
const _: () = assert!(OS_WORKER_ALLOCATION_LIMIT_OFFSET == 8);
const _: () = assert!(OS_WORKER_STACK_LIMIT_OFFSET == 16);
const _: () = assert!(OS_WORKER_ANCHOR_HEAD_OFFSET == 24);
// SYNC: `baml_native_rt::__glue::CARD_TABLE_BIAS_OFFSET` mirrors `+32` (asserted in `bex2_runtime/tests/runtime_tests.rs`).
const _: () = assert!(OS_WORKER_CARD_TABLE_BIAS_OFFSET == 32);
const _: () = assert!(OS_WORKER_GLOBALS_PTR_OFFSET == 48);
const _: () = assert!(OS_WORKER_GLOBALS_LEN_OFFSET == 56);
const _: () = assert!(OS_WORKER_THROWN_VALUE_OFFSET == 64);
const _: () = assert!(OS_WORKER_THROWN_CONTEXT_OFFSET == 80);
const _: () = assert!(OS_WORKER_HAS_EXCEPTION_OFFSET == 96);
const _: () = assert!(OS_WORKER_ID_OFFSET == 104);
const _: () = assert!(OS_WORKER_RUST_DEPTH_OFFSET == 108);
const _: () = assert!(OS_WORKER_CURRENT_TASK_OFFSET == 112);
const _: () = assert!(OS_WORKER_SCHEDULER_SP_OFFSET == 120);
const _: () = assert!(OS_WORKER_RUNTIME_OFFSET == 128);
const _: () = assert!(OS_WORKER_PARK_FLAGS_OFFSET == 136);
const _: () = assert!(OS_WORKER_TELEMETRY_STATE_OFFSET == 144);
const _: () = assert!(OS_WORKER_SCHEDULER_TEB_SAVE_OFFSET == 152);
const _: () = assert!(OS_WORKER_HANDLING_CTX_OFFSET == 160);
const _: () = assert!(OS_WORKER_TRANSFER_TARGET_OFFSET == 176);
const _: () = assert!(OS_WORKER_TRANSFER_CTX_OFFSET == 192);
const _: () = assert!(OS_WORKER_ASYNC_FAST_RESULT_OFFSET == 208);
const _: () = assert!(OS_WORKER_RUNTIME_ARC_OFFSET == 224);
const _: () = assert!(OS_WORKER_ACTIVE_ASYNC_OP_OFFSET == 232);
const _: () = assert!(OS_WORKER_STATUS_OFFSET == 96);
const _: () = assert!(OS_WORKER_SUSPENDING_OFFSET == 97);
const _: () = assert!(OS_WORKER_RESUME_VALUE_OFFSET == 240);
const _: () = assert!(OS_WORKER_TOP_FP_OFFSET == 256);
const _: () = assert!(OS_WORKER_FUEL_OFFSET == 264);
const _: () = assert!(OS_WORKER_STACK_FLOOR_OFFSET == 272);
const _: () = assert!(align_of::<OSWorker>() == 128);
// All compiled-code-visible fields live before `call_args` at offset 232 inside `WorkerRuntimeHeader`.
const _: () = assert!(offset_of!(WorkerRuntimeHeader, call_args) == 232);

// ============================================================================
// OSWorker Runtime Convenience Methods
// ============================================================================

impl OSWorker {
    /// Creates a new [`OSWorker`] attached to `runtime`.
    pub fn new(runtime: Arc<Runtime>) -> Box<Self> {
        let (heap, safepoint, ext) = Self::parts(runtime);
        let mut mutator = Mutator::with_ext(heap, safepoint, ext);
        mutator.ext.worker_id = mutator.mutator_id();
        // SAFETY: `OSWorker` is `#[repr(transparent)]` over `Mutator<WorkerRuntimeHeader>`,
        // so the Box allocation has identical layout and address (keeping the registered pointer valid).
        let mut worker = unsafe { Box::from_raw(Box::into_raw(mutator).cast::<Self>()) };
        // Re-read `(globals_ptr, globals_len)` after mutator registration: any STW
        // `grow_globals` that raced before `register_mutator` has already completed,
        // and no subsequent STW can reallocate globals while this registered worker
        // is `SAFEPOINT_RUNNING`.
        worker.refresh_globals();
        worker
    }

    /// Builds an [`OSWorker`] attached to `runtime` in place at `slot`, for the
    /// single worker of the stackless runtime, which lives in a `static`.
    ///
    /// # Safety
    /// As for [`Mutator::init_in_place`]: `slot` must be writable, aligned, hold
    /// no live worker, and never move afterwards.
    pub unsafe fn init_in_place(slot: *mut Self, runtime: Arc<Runtime>) {
        let (heap, safepoint, ext) = Self::parts(runtime);
        let mutator = slot.cast::<Mutator<WorkerRuntimeHeader>>();
        // SAFETY: `OSWorker` is a transparent wrapper; the caller guarantees `slot`.
        unsafe {
            Mutator::init_in_place(mutator, heap, safepoint, ext);
            (*mutator).ext.worker_id = (*mutator).mutator_id();
            (*slot).refresh_globals();
        }
    }

    fn parts(
        runtime: Arc<Runtime>,
    ) -> (
        Arc<bex2_heap::Heap>,
        Arc<SafepointCoordinator>,
        WorkerRuntimeHeader,
    ) {
        let runtime_ptr = Arc::as_ptr(&runtime).cast::<c_void>();
        let heap = Arc::clone(&runtime.heap);
        let safepoint = Arc::clone(&runtime.safepoint);
        let ext = WorkerRuntimeHeader {
            // Populated via `refresh_globals()` immediately after mutator
            // registration so we never read `Runtime::globals` concurrently
            // with an STW `grow_globals` before this worker is registered.
            globals_ptr: AbiMutPtr::null(),
            globals_len: 0,
            thrown_value: Value::NULL,
            thrown_context: Value::NULL,
            has_exception: 0,
            worker_id: 0,
            rust_depth: 0,
            current_task: AbiMutPtr::null(),
            scheduler_sp: AbiUsize::ZERO,
            runtime_ptr: AbiPtr::new(runtime_ptr),
            park_flags: 0,
            _pad0: 0,
            telemetry_state: AbiMutPtr::null(),
            scheduler_teb_save: AbiMutPtr::null(),
            handling_ctx: Value::NULL,
            transfer_target: Value::NULL,
            transfer_ctx: Value::NULL,
            async_fast_result: Value::NULL,
            runtime: AbiArc::new(runtime),
            active_async_op: AbiMutPtr::null(),
            resume_value: Value::NULL,
            top_fp: AbiUsize::ZERO,
            fuel: 0,
            _pad1: 0,
            stack_floor: AbiUsize::ZERO,
            call_args: Vec::new(),
            direct_task_id: 0,
            type_template_cache: FxHashMap::default(),
            virtual_cache: FxHashMap::default(),
        };
        (heap, safepoint, ext)
    }

    /// Creates a standalone single-worker [`Runtime`] + [`OSWorker`] with the default 8 MiB heap.
    pub fn new_standalone(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
    ) -> Box<Self> {
        let rt = Runtime::new(global_count, stack_maps, unwind_table);
        Self::new(rt)
    }

    /// Creates a standalone single-worker [`Runtime`] + [`OSWorker`] with an explicit heap size.
    pub fn with_initial_heap_size(
        global_count: usize,
        stack_maps: StackMaps,
        unwind_table: *const UnwindTable,
        initial_heap_size: usize,
    ) -> Box<Self> {
        let rt = Runtime::with_initial_heap_size(
            global_count,
            stack_maps,
            unwind_table,
            initial_heap_size,
        );
        Self::new(rt)
    }

    /// Returns the shared [`Runtime`] attached to this worker.
    #[inline]
    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.ext.runtime
    }

    /// Returns a stable monotonic `TaskId` for the current direct (non-`BexTask`)
    /// invocation on this worker, lazily allocating one from [`Runtime::alloc_task_id`].
    #[inline]
    pub fn direct_task_id(&mut self) -> u64 {
        if self.ext.direct_task_id == 0 {
            self.ext.direct_task_id = self.ext.runtime.alloc_task_id();
        }
        self.ext.direct_task_id
    }

    /// Replaces this worker's direct-invocation `TaskId` (returning the previous
    /// value so nested direct invocations can save and restore cleanly).
    #[inline]
    pub fn replace_direct_task_id(&mut self, id: u64) -> u64 {
        std::mem::replace(&mut self.ext.direct_task_id, id)
    }

    /// Updates the active task's stack-overflow limit without clobbering STW poison.
    #[inline]
    pub fn set_task_stack_limit(&mut self, limit: *mut u8) {
        self.set_stack_limit(limit);
    }

    /// Returns `true` if an uncaught exception is currently pending on this worker
    /// (byte 0 of the status word).
    #[inline]
    pub const fn has_exception(&self) -> bool {
        self.0.ext.has_exception & WORKER_STATUS_EXCEPTION_MASK != 0
    }

    /// Returns `true` if the running wasm task is unwinding to the driver to
    /// suspend (byte 1 of the status word). Always `false` on native targets.
    #[inline]
    pub const fn is_suspending(&self) -> bool {
        self.0.ext.has_exception & WORKER_STATUS_SUSPENDING_MASK != 0
    }

    /// Sets the suspending byte of the status word, leaving the exception byte alone.
    #[inline]
    pub fn set_suspending(&mut self) {
        self.ext.has_exception =
            (self.ext.has_exception & !WORKER_STATUS_SUSPENDING_MASK) | WORKER_STATUS_SUSPENDING;
    }

    /// Clears the suspending byte of the status word, leaving the exception byte alone.
    #[inline]
    pub fn clear_suspending(&mut self) {
        self.ext.has_exception &= !WORKER_STATUS_SUSPENDING_MASK;
    }

    /// The linear-memory frame pointer of the innermost compiled wasm frame that
    /// made a runtime call (`0` when no compiled frame is active).
    #[inline]
    pub fn top_fp(&self) -> usize {
        self.ext.top_fp.get()
    }

    /// Sets the top compiled frame pointer.
    #[inline]
    pub fn set_top_fp(&mut self, fp: usize) {
        self.ext.top_fp.set(fp);
    }

    /// The boxed value delivered to, or produced by, a resumed wasm frame.
    #[inline]
    pub fn resume_value(&self) -> Value {
        self.ext.resume_value
    }

    /// Stores the boxed value for the next resumed wasm frame.
    #[inline]
    pub fn set_resume_value(&mut self, value: Value) {
        self.ext.resume_value = value;
    }

    /// The remaining preemption fuel.
    #[inline]
    pub fn fuel(&self) -> i32 {
        self.ext.fuel
    }

    /// Refills the preemption fuel.
    #[inline]
    pub fn set_fuel(&mut self, fuel: i32) {
        self.ext.fuel = fuel;
    }

    /// Sets a pending exception with an attached non-null `baml.errors.Context`.
    #[inline]
    pub fn set_exception_with_context(&mut self, value: Value, context: Value) {
        debug_assert!(
            !context.is_null(),
            "exception context must be a non-null baml.errors.Context"
        );
        self.ext.thrown_value = value;
        self.ext.thrown_context = context;
        self.ext.has_exception =
            (self.ext.has_exception & !WORKER_STATUS_EXCEPTION_MASK) | WORKER_STATUS_EXCEPTION;
    }

    /// Clears any pending exception on this worker.
    #[inline]
    pub fn clear_exception(&mut self) {
        self.ext.thrown_value = Value::NULL;
        self.ext.thrown_context = Value::NULL;
        self.ext.has_exception &= !WORKER_STATUS_EXCEPTION_MASK;
    }

    /// Takes and clears any pending `(thrown_value, thrown_context)`.
    #[inline]
    pub fn take_exception(&mut self) -> Option<(Value, Value)> {
        self.0.debug_assert_owner_thread();
        if !self.has_exception() {
            return None;
        }
        let val = self.ext.thrown_value;
        let ctx = self.ext.thrown_context;
        self.clear_exception();
        Some((val, ctx))
    }

    /// Reloads the cached `globals_ptr`/`globals_len` from the runtime after
    /// [`Runtime::grow_globals`].
    #[inline]
    pub fn refresh_globals(&mut self) {
        let (ptr, len) = self.ext.runtime.globals_raw_parts();
        self.ext.globals_ptr = AbiMutPtr::new(ptr);
        self.ext.globals_len = len as u64;
    }

    /// Reads program global slot `idx`.
    #[inline]
    pub fn get_global(&self, idx: usize) -> Value {
        assert!(
            (idx as u64) < self.ext.globals_len,
            "global index {idx} out of bounds"
        );
        unsafe { *self.ext.globals_ptr.add(idx) }
    }

    /// Writes program global slot `idx`.
    #[inline]
    pub fn set_global(&mut self, idx: usize, val: Value) {
        assert!(
            (idx as u64) < self.ext.globals_len,
            "global index {idx} out of bounds"
        );
        unsafe { *self.ext.globals_ptr.add(idx) = val };
    }

    // ========================================================================
    // Value-Returning Typed Allocator Wrappers
    // ========================================================================

    /// Allocates an immutable UTF-8 string (`SmallString` or `String`) as a [`Value`].
    #[inline]
    pub fn alloc_string_val(&mut self, s: &str) -> Value {
        let obj = self.alloc_string(s);
        unsafe { Value::object(TAG_OBJ_STRING, obj) }
    }

    /// Allocates a `StringSliceObject` referencing `[offset .. offset + byte_len]` as a [`Value`].
    #[inline]
    pub fn alloc_string_slice_val(
        &mut self,
        text: SharedStr,
        offset: u32,
        byte_len: u32,
        char_len: u32,
    ) -> Value {
        let obj = self.alloc_string_slice_parts(text, offset, byte_len, char_len);
        unsafe { Value::object(TAG_OBJ_STRING, obj.cast::<Object>()) }
    }

    /// Allocates a `BytesObject` copying `bytes` as a [`Value`].
    #[inline]
    pub fn alloc_bytes_val(&mut self, bytes: &[u8]) -> Value {
        let obj = self.alloc_bytes(bytes);
        unsafe { Value::object(TAG_OBJ_BYTES, obj.cast::<Object>()) }
    }

    /// Allocates a `BytesObject` wrapping `arc` as a [`Value`].
    #[inline]
    pub fn alloc_bytes_arc_val(&mut self, arc: ThinArc<[u8]>) -> Value {
        let obj = self.alloc_bytes_from_arc(arc);
        unsafe { Value::object(TAG_OBJ_BYTES, obj.cast::<Object>()) }
    }

    /// Allocates a `BigIntObject` from two's-complement `limbs` as a [`Value`].
    #[inline]
    pub fn alloc_bigint_val(&mut self, limbs: &[u64]) -> Value {
        let obj = self.alloc_bigint(limbs);
        unsafe { Value::object(TAG_OBJ_BIGINT, obj.cast::<Object>()) }
    }

    /// Allocates a `BigIntObject` from an `i128` as a [`Value`].
    #[inline]
    pub fn alloc_bigint_i128_val(&mut self, v: i128) -> Value {
        let obj = self.alloc_bigint_i128(v);
        unsafe { Value::object(TAG_OBJ_BIGINT, obj.cast::<Object>()) }
    }

    /// Allocates an empty `ArrayObject` with explicit element type `elem_ty`
    /// and initial storage capacity `cap`, returned as a [`Value`].
    #[inline]
    pub fn alloc_array_val(&mut self, cap: usize, elem_ty: ThinPtr<TypeObject>) -> Value {
        let arr = self.alloc_array_with_capacity(elem_ty, cap);
        unsafe { Value::object(TAG_OBJ_ARRAY, arr.cast::<Object>()) }
    }

    /// [`Self::alloc_array_val`], or `None` if `cap` elements do not fit in the heap.
    #[inline]
    pub fn try_alloc_array_val(
        &mut self,
        cap: usize,
        elem_ty: ThinPtr<TypeObject>,
    ) -> Option<Value> {
        let arr = self.try_alloc_array_with_capacity(elem_ty, cap)?;
        Some(unsafe { Value::object(TAG_OBJ_ARRAY, arr.cast::<Object>()) })
    }

    /// Allocates an empty `MapObject` with explicit key/value types `key_ty`/`val_ty`
    /// and initial capacity `cap`, returned as a [`Value`].
    #[inline]
    pub fn alloc_map_val(
        &mut self,
        cap: usize,
        key_ty: ThinPtr<TypeObject>,
        val_ty: ThinPtr<TypeObject>,
    ) -> Value {
        let map = self.alloc_map_with_capacity(key_ty, val_ty, cap);
        unsafe { Value::object(TAG_OBJ_MAP, map.cast::<Object>()) }
    }

    /// Allocates a `TupleObject` with explicit per-slot [`TypeObject`]s, returned as a [`Value`].
    #[inline]
    pub fn alloc_tuple_val(&mut self, elems: &[(ThinPtr<TypeObject>, Value)]) -> Value {
        let tup = self.alloc_tuple(elems);
        unsafe { Value::object(TAG_OBJ_TUPLE, tup.cast::<Object>()) }
    }

    /// Allocates a `CellObject` holding `val`, returned as a [`Value`].
    #[inline]
    pub fn alloc_cell_val(&mut self, val: Value) -> Value {
        let cell = self.alloc_cell(val);
        unsafe { Value::object(TAG_OBJ_CELL, cell.cast::<Object>()) }
    }

    /// Allocates a `FutureObject` linked to `task`, returned as a [`Value`].
    #[inline]
    pub fn alloc_future_val(&mut self, task: u64) -> Value {
        self.alloc_future_val_typed(task, None)
    }

    /// Allocates a `FutureObject` linked to `task` with realized `Future<T, E>`
    /// runtime type `ty`, returned as a [`Value`].
    #[inline]
    pub fn alloc_future_val_typed(&mut self, task: u64, ty: Option<ThinPtr<TypeObject>>) -> Value {
        let fut = self.alloc_future_typed(task, ty);
        unsafe { Value::object(TAG_OBJ_FUTURE, fut.cast::<Object>()) }
    }

    /// Allocates a zero-initialized `InstanceObject` for `class`, returned as a [`Value`].
    #[inline]
    pub unsafe fn alloc_instance_val(&mut self, class: ThinPtr<ClassObject>) -> Value {
        let inst = unsafe { self.alloc_instance_zeroed(class) };
        unsafe { instance_to_value(inst) }
    }

    /// Allocates a `RustInstanceObject` owning an `Arc<T>` stored directly via
    /// `Arc::into_raw` + [`bex2_heap_types::arc_payload_vtable`] (no double-boxing),
    /// dropped post-STW via `entomb()` when unreachable, returned as a [`Value`].
    pub fn alloc_rust_arc<T: Send + Sync + 'static>(
        &mut self,
        class: Option<ThinPtr<ClassObject>>,
        arc: Arc<T>,
    ) -> Value {
        let cls = class.unwrap_or_else(|| self.ext.runtime.anonymous_rust_class());
        let raw = Arc::into_raw(arc).cast_mut().cast::<c_void>();
        let payload =
            unsafe { RustInstanceData::new(raw, Some(bex2_heap_types::arc_payload_vtable::<T>())) };
        let ri = unsafe { self.alloc_rust_instance(cls, payload, &[]) };
        unsafe { rust_instance_to_value(ri) }
    }

    /// Allocates a `RustInstanceObject` owning a GC-traced `Arc<T>` stored directly
    /// via `Arc::into_raw` + [`bex2_heap_types::arc_payload_vtable_traced`] with
    /// reified `type_args`, returned as a [`Value`].
    pub fn alloc_rust_arc_traced<T: bex2_heap_types::TraceRustPayload>(
        &mut self,
        class: Option<ThinPtr<ClassObject>>,
        arc: Arc<T>,
        type_args: &[ThinPtr<TypeObject>],
    ) -> Value {
        let cls = class.unwrap_or_else(|| self.ext.runtime.anonymous_rust_class());
        let raw = Arc::into_raw(arc).cast_mut().cast::<c_void>();
        let payload = unsafe {
            RustInstanceData::new(raw, Some(bex2_heap_types::arc_payload_vtable_traced::<T>()))
        };
        let ri = unsafe { self.alloc_rust_instance(cls, payload, type_args) };
        if !self.heap().in_nursery(ri.addr().as_ptr() as usize) {
            // SAFETY: `raw` is live inside `ri` and owned by `Arc<T>`.
            unsafe { (&*raw.cast::<T>()).gc_nursery_dirty() }.fetch_or(
                bex2_heap_types::TRACE_PAYLOAD_OLD_GEN_BIT,
                Ordering::Release,
            );
        }
        unsafe { rust_instance_to_value(ri) }
    }

    /// Allocates a `RustInstanceObject` owning `value` inside a single `Arc<T>`
    /// (dropped post-STW via `entomb()` when unreachable), returned as a [`Value`].
    pub fn alloc_rust_handle<T: Send + Sync + 'static>(
        &mut self,
        class: Option<ThinPtr<ClassObject>>,
        value: T,
    ) -> Value {
        self.alloc_rust_arc(class, Arc::new(value))
    }

    /// Allocates a `RustInstanceObject` owning a `Clone` value inside an `Arc<T>`
    /// with a cloneable vtable so `baml.deep_copy` forks the Rust payload.
    pub fn alloc_rust_handle_cloneable<T: Clone + Send + Sync + 'static>(
        &mut self,
        class: Option<ThinPtr<ClassObject>>,
        value: T,
    ) -> Value {
        let cls = class.unwrap_or_else(|| self.ext.runtime.anonymous_rust_class());
        let raw = Arc::into_raw(Arc::new(value)).cast_mut().cast::<c_void>();
        let payload = unsafe {
            RustInstanceData::new(
                raw,
                Some(bex2_heap_types::arc_payload_vtable_cloneable::<T>()),
            )
        };
        let ri = unsafe { self.alloc_rust_instance(cls, payload, &[]) };
        unsafe { rust_instance_to_value(ri) }
    }

    /// Allocates a `BoundMethodObject` binding `receiver` and `type_args`, returned as a [`Value`].
    #[inline]
    pub unsafe fn alloc_bound_method_val(
        &mut self,
        entry: EntryPoint,
        function: ThinPtr<RawFunctionObject>,
        layout: CalleeLayout,
        receiver: Value,
        type_args: &[ThinPtr<TypeObject>],
    ) -> Value {
        let bm = unsafe {
            self.alloc_bound_method_with_entry(layout, entry, function, receiver, type_args)
        };
        unsafe { Value::object(TAG_OBJ_FUNCTION, bm.cast::<Object>()) }
    }

    /// Allocates a `ClosureObject` from `type_arg_vals` (each a `TypeObject` Value)
    /// and `capture_vals` (each either already a `CellObject` Value or a plain Value
    /// boxed into a fresh `CellObject`), returned as a [`Value`].
    ///
    /// When `function` is `None`, obtains a cached synthetic arena-resident
    /// [`RawFunctionObject`] matching `(type_arg_vals.len(), capture_vals.len())`.
    pub unsafe fn alloc_closure_from_values(
        &mut self,
        entry: EntryPoint,
        function: Option<ThinPtr<RawFunctionObject>>,
        layout: CalleeLayout,
        type_arg_vals: &[Value],
        capture_vals: &[Value],
    ) -> Value {
        let func_ptr = function.unwrap_or_else(|| {
            let ta_len = u32::try_from(type_arg_vals.len()).expect("closure type_args > u32");
            let cap_len = u32::try_from(capture_vals.len()).expect("closure captures > u32");
            self.ext.runtime.synthetic_closure_fn(ta_len, cap_len)
        });

        let mark = self.root_mark();
        let ta_start = mark;
        for &tv in type_arg_vals {
            self.push_root(tv);
        }
        let cap_start = self.root_mark();
        for &cv in capture_vals {
            self.push_root(cv);
        }

        // Ensure every capture slot is a `CellObject` (boxing non-Cell values cleanly
        // while keeping all remaining arguments rooted across GC).
        for i in 0..capture_vals.len() {
            let cur = self.get_root(cap_start + i);
            let is_cell = unsafe { value_layout(cur) } == Some(ObjectLayout::Cell);
            if !is_cell {
                let boxed = self.alloc_cell_val(cur);
                self.set_root(cap_start + i, boxed);
            }
        }

        let unknown_ty = self.sentinels().unknown_type;
        let mut ty_ptrs = Vec::with_capacity(type_arg_vals.len());
        for i in 0..type_arg_vals.len() {
            let tv = self.get_root(ta_start + i);
            let ptr = if unsafe { value_layout(tv) } == Some(ObjectLayout::Type) {
                unsafe { tv.as_object().cast::<TypeObject>() }
            } else {
                unknown_ty
            };
            ty_ptrs.push(ptr);
        }

        let mut cell_ptrs = Vec::with_capacity(capture_vals.len());
        for i in 0..capture_vals.len() {
            let cv = self.get_root(cap_start + i);
            let ptr = unsafe { cv.as_object().cast::<CellObject>() };
            cell_ptrs.push(ptr);
        }

        let clo =
            unsafe { self.alloc_closure_with_entry(layout, entry, func_ptr, &ty_ptrs, &cell_ptrs) };
        self.pop_roots_to(mark);
        unsafe { Value::object(TAG_OBJ_FUNCTION, clo.cast::<Object>()) }
    }
}
