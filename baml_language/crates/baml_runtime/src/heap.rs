//! Cheney two-space copying garbage collector, stack-map decoder, and slice settling.
//!
//! Faithfully implements the stop-the-world copying collector from `gc.md`:
//! - 8 MiB initial semi-space (`INITIAL_SPACE_SIZE`), growing to at least
//!   `4 * (live + needed)` (`SPACE_PER_LIVE`), keeping the old space as a spare.
//! - Exhaustive tag-driven copying and scanning directly off `ObjectHeader` for
//!   every heap tag in `FIRST_HEAP_TAG..TAGS_END`.
//! - Binary-searched [`StackMaps`] and frame-pointer stack walking (`STACK_MAP_VALUE = 1`).
//! - External root pointers (`ROOT_IS_VALUE = 1`) plus `Mutator::root_values`.
//! - `StringSliceObject` settling (`settle_slices`) accumulating 16-byte allocation
//!   units in bits `32..58` of `StringObject::header` so flattening is mathematically
//!   guaranteed never to overflow to-space, and rewriting flattened slice tags to `STRING`.
//! - Post-swap finalizer deferral (`PendingFinalizers`) so `CleanupFn` runs with a
//!   valid, unaliased `*mut Mutator` while old spaces stay pinned.

use std::{
    alloc::{Layout, alloc, dealloc, handle_alloc_error},
    ffi::c_void,
    ptr,
};

#[cfg(feature = "checks")]
use baml_runtime_abi::value::TYPE_ID_MASK;
use baml_runtime_abi::{
    layout::{
        ARRAY_SIZE, BOUND_METHOD_SIZE, BYTES_SIZE, CELL_SIZE, CLASS_SIZE, ENUM_SIZE,
        ENUM_VARIANT_SIZE, FUTURE_SIZE, HOST_CLOSURE_SIZE, INTERFACE_SIZE, MAP_SIZE, OWNED_SIZE,
        PACKAGE_SIZE, RAW_FUNCTION_SIZE, ROOT_IS_VALUE, STACK_MAP_VALUE, STRING_SLICE_SIZE,
        TYPE_SIZE,
    },
    object::{
        AnchorSegment, ArrayObject, ArrayStorageObject, BigintObject, BoundMethodObject,
        BytesObject, BytesStorageObject, CellObject, ClassObject, CleanupFn, ClosureObject,
        EnumVariantObject, FutureObject, InstanceObject, MapEntriesObject, MapIndexObject,
        MapObject, OwnedObject, PlainObject, RealizedFunctionObject, RustInstanceObject,
        StringObject, StringSliceObject, TupleObject, TypeObject, checked_align_up_16,
    },
    value::{HEADER_PAYLOAD_MASK, ObjectHeader, VALUE_ALIGN, Value, ValueHeader, WORD_SIZE, tag},
};

/// Initial semi-space size (8 MiB), matching `gc.md`.
pub const INITIAL_SPACE_SIZE: usize = 8 * 1024 * 1024;

/// Multiplier applied to `(live + needed)` when sizing the next semi-space.
pub const SPACE_PER_LIVE: usize = 4;

/// Minimum number of newly allocated `OwnedObject`s before forcing a collection.
pub const OWNED_GC_THRESHOLD: usize = 128;

/// A contiguous 16-byte-aligned semi-space backed by the global allocator.
pub struct Space {
    pub start: *mut u8,
    pub size: usize,
}

impl Space {
    /// Allocates a new semi-space of at least `size` bytes (rounded up to 16).
    pub fn new(size: usize) -> Self {
        let aligned =
            checked_align_up_16(size.max(VALUE_ALIGN)).expect("semi-space allocation overflow");
        let layout = Layout::from_size_align(aligned, VALUE_ALIGN).expect("valid space layout");
        let start = unsafe { alloc(layout) };
        if start.is_null() {
            handle_alloc_error(layout);
        }
        Self {
            start,
            size: aligned,
        }
    }

    /// Exclusive end address of this space.
    #[inline]
    pub fn limit(&self) -> *mut u8 {
        unsafe { self.start.add(self.size) }
    }

    /// Returns `true` if `addr` lies within `[start, start + size)`.
    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        let start = self.start as usize;
        addr >= start && addr < start + self.size
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        if !self.start.is_null() && self.size > 0 {
            let layout =
                Layout::from_size_align(self.size, VALUE_ALIGN).expect("valid space layout");
            unsafe { dealloc(self.start, layout) };
        }
    }
}

/// Single encoded call-site entry `(ret_offset, slot_words)` for [`StackMaps::encode`].
pub type StackMapSite<'a> = (usize, &'a [u32]);

/// Single encoded function entry `(func_addr, sites)` for [`StackMaps::encode`].
pub type StackMapFunc<'a> = (usize, &'a [StackMapSite<'a>]);

/// Decoded stack-map table sorted by return address for binary-search lookup.
///
/// Binary table encoding (64-bit `usize` words):
/// `[func_count, (func_addr, site_count, (ret_offset, slot_count, slot_0, ...)*)*]`
/// where each `slot_i` is `sp_offset | (STACK_MAP_VALUE if 16B Value)`.
#[derive(Debug, Default, Clone)]
pub struct StackMaps {
    /// `(return_address, first_offset_idx, slot_count)`, sorted by `return_address`.
    sites: Vec<(usize, u32, u32)>,
    /// Flat array of encoded stack-frame slot offsets.
    offsets: Vec<u32>,
}

impl StackMaps {
    /// Creates an empty stack-map table.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Decodes a static stack-map table emitted by Cranelift.
    ///
    /// Returns an empty table if `table_ptr` is null.
    ///
    /// # Safety
    /// If non-null, `table_ptr` must point to a valid encoded stack-map table.
    pub unsafe fn decode(table_ptr: *const usize) -> Self {
        if table_ptr.is_null() {
            return Self::empty();
        }
        let mut cursor = table_ptr;
        let read_word = |p: &mut *const usize| -> usize {
            let v = unsafe { **p };
            *p = unsafe { p.add(1) };
            v
        };

        let func_count = read_word(&mut cursor);
        let mut sites = Vec::new();
        let mut offsets = Vec::new();

        for _ in 0..func_count {
            let func_addr = read_word(&mut cursor);
            let site_count = read_word(&mut cursor);
            for _ in 0..site_count {
                let ret_offset = read_word(&mut cursor);
                let slot_count = read_word(&mut cursor);
                #[allow(clippy::cast_possible_truncation)]
                let first = offsets.len() as u32;
                for _ in 0..slot_count {
                    #[allow(clippy::cast_possible_truncation)]
                    offsets.push(read_word(&mut cursor) as u32);
                }
                #[allow(clippy::cast_possible_truncation)]
                sites.push((func_addr.wrapping_add(ret_offset), first, slot_count as u32));
            }
        }

        sites.sort_unstable_by_key(|site| site.0);
        Self { sites, offsets }
    }

    /// Encodes stack-map entries into the flat word table format (for tests & tooling).
    pub fn encode(funcs: &[StackMapFunc<'_>]) -> Vec<usize> {
        let mut out = Vec::new();
        out.push(funcs.len());
        for &(func_addr, sites) in funcs {
            out.push(func_addr);
            out.push(sites.len());
            for &(ret_offset, slots) in sites {
                out.push(ret_offset);
                out.push(slots.len());
                for &slot in slots {
                    out.push(slot as usize);
                }
            }
        }
        out
    }

    /// Looks up the root-slot list for a call-site `return_address`.
    #[inline]
    pub fn slots(&self, return_address: usize) -> Option<&[u32]> {
        match self
            .sites
            .binary_search_by_key(&return_address, |site| site.0)
        {
            Ok(idx) => {
                let (_, first, count) = self.sites[idx];
                let start = first as usize;
                let end = start + count as usize;
                Some(&self.offsets[start..end])
            }
            Err(_) => None,
        }
    }

    /// Returns the number of decoded call sites.
    pub fn site_count(&self) -> usize {
        self.sites.len()
    }
}

/// Finalizers and pinned old spaces returned by [`collect`] so the caller
/// (`Mutator::collect`) can execute `CleanupFn` hooks after releasing borrows
/// on `Heap`, with a valid `*mut Mutator` pointer and pinned old-space memory.
pub struct PendingFinalizers {
    /// Old from-space(s) kept alive while `instance_cleanups` run.
    pub pinned_old_spaces: Vec<Space>,
    /// Unreachable `OwnedObject` destructors `(drop_fn, data)`.
    pub owned_drops: Vec<(unsafe extern "C" fn(*mut c_void), *mut c_void)>,
    /// Unreachable `InstanceObject` cleanup hooks `(cleanup_fn, old_obj_ptr)`.
    pub instance_cleanups: Vec<(CleanupFn, *mut u8)>,
}

/// Two-space Cheney heap state owned by a [`crate::Mutator`].
pub struct Heap {
    pub space: Space,
    pub spare: Option<Space>,
    pub next_space_size: usize,
    /// All live `OwnedObject` pointers in the active space (swept after each GC).
    pub owned_objects: Vec<*mut OwnedObject>,
    /// Number of `OwnedObject`s allocated since the last GC.
    pub owned_since_gc: usize,
    /// Number of `OwnedObject`s that survived the last GC.
    pub owned_live_after_gc: usize,
    /// All live instances whose `ClassObject::has_cleanup != 0`.
    pub cleanup_instances: Vec<*mut InstanceObject>,
    /// Total completed GC cycles.
    pub collections: u64,
    /// When `true`, triggers a GC cycle on every allocation (from `BAML_GC_STRESS=1`).
    pub stress_gc: bool,
}

impl Heap {
    /// Creates a new heap with the specified initial semi-space size.
    pub fn with_initial_size(initial_size: usize) -> Self {
        let size =
            checked_align_up_16(initial_size.max(VALUE_ALIGN)).expect("initial heap size overflow");
        let stress_gc = std::env::var("BAML_GC_STRESS")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Self {
            space: Space::new(size),
            spare: None,
            next_space_size: size,
            owned_objects: Vec::new(),
            owned_since_gc: 0,
            owned_live_after_gc: 0,
            cleanup_instances: Vec::new(),
            collections: 0,
            stress_gc,
        }
    }

    /// Creates a new heap with the default 8 MiB initial semi-space.
    pub fn new() -> Self {
        Self::with_initial_size(INITIAL_SPACE_SIZE)
    }

    /// Returns `true` if enough `OwnedObject`s have been allocated to warrant a GC.
    #[inline]
    pub fn should_collect_for_owned(&self) -> bool {
        let limit = OWNED_GC_THRESHOLD.max(self.owned_live_after_gc.saturating_mul(2));
        self.owned_since_gc >= limit
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        // Run finalizers on any remaining owned objects when the mutator tears down.
        for ptr in self.owned_objects.drain(..) {
            if !ptr.is_null() {
                unsafe {
                    if let Some(drop_fn) = (*ptr).drop_fn {
                        drop_fn((*ptr).data);
                    }
                }
            }
        }
    }
}

/// Root sources supplied to a Cheney collection cycle.
pub struct GcRoots<'a> {
    pub stack_maps: &'a StackMaps,
    pub anchor_head: *const AnchorSegment,
    pub globals_ptr: *mut Value,
    pub globals_len: usize,
    pub root_values: &'a mut [Value],
    pub external_roots: &'a [usize],
    pub thrown_value: &'a mut Value,
    pub thrown_context: &'a mut Value,
}

/// Rounds a target semi-space size up to the next power of two (at least
/// [`VALUE_ALIGN`], saturating to the largest 16-byte-aligned `usize` on
/// overflow) so gradual live-set growth steps geometrically and reuses
/// `heap.spare` instead of reallocating a fresh OS buffer on every tiny
/// high-water increment.
#[inline]
fn geometric_space_size(target: usize) -> usize {
    target
        .max(VALUE_ALIGN)
        .checked_next_power_of_two()
        .unwrap_or(usize::MAX & !(VALUE_ALIGN - 1))
}

/// Runs a full stop-the-world Cheney collection, ensuring at least `needed` bytes
/// remain free after the cycle.
///
/// Updates `*alloc_ptr` and `*alloc_limit` to the new active semi-space and
/// returns [`PendingFinalizers`] to be executed after borrows on `Heap` are dropped.
pub unsafe fn collect(
    heap: &mut Heap,
    alloc_ptr: &mut *mut u8,
    alloc_limit: &mut *mut u8,
    mut roots: GcRoots<'_>,
    needed: usize,
) -> PendingFinalizers {
    let mut pending = PendingFinalizers {
        pinned_old_spaces: Vec::new(),
        owned_drops: Vec::new(),
        instance_cleanups: Vec::new(),
    };

    let used = (*alloc_ptr as usize).saturating_sub(heap.space.start as usize);
    unsafe { copy_into(heap, alloc_ptr, alloc_limit, &mut roots, used, &mut pending) };

    let live = (*alloc_ptr as usize).saturating_sub(heap.space.start as usize);
    let target = (live.saturating_add(needed)).saturating_mul(SPACE_PER_LIVE);
    let grown_target = geometric_space_size(target);
    heap.next_space_size = heap.space.size.max(grown_target);

    if live.saturating_add(needed) > heap.space.size {
        unsafe {
            copy_into(
                heap,
                alloc_ptr,
                alloc_limit,
                &mut roots,
                live.saturating_add(needed),
                &mut pending,
            );
        }
    }

    pending
}

unsafe fn copy_into(
    heap: &mut Heap,
    alloc_ptr: &mut *mut u8,
    alloc_limit: &mut *mut u8,
    roots: &mut GcRoots<'_>,
    min_size: usize,
    pending: &mut PendingFinalizers,
) {
    let required = checked_align_up_16(heap.next_space_size.max(min_size).max(VALUE_ALIGN))
        .expect("to-space size overflow");
    let to_space = match heap.spare.take() {
        Some(spare) if spare.size >= required => spare,
        _ => Space::new(required),
    };

    let from_start = heap.space.start as usize;
    let from_end = from_start + heap.space.size;
    let to_start = to_space.start as usize;
    let to_end = to_start + to_space.size;

    let mut copier = Copier {
        from_start,
        from_end,
        to_start,
        to_end,
        to_alloc: to_start,
        seen_slices: Vec::new(),
    };

    // 1. Walk compiled stack frames across all linked anchor segments.
    unsafe { copier.walk_stack(roots.stack_maps, roots.anchor_head) };

    // 2. Walk program globals via raw pointer (avoids aliasing compiled globals_ptr).
    if !roots.globals_ptr.is_null() {
        for i in 0..roots.globals_len {
            unsafe { copier.forward_value(roots.globals_ptr.add(i), false) };
        }
    }

    // 3. Walk Mutator's internal LIFO Value root stack.
    for slot in roots.root_values.iter_mut() {
        unsafe { copier.forward_value(ptr::from_mut(slot), false) };
    }

    // 4. Walk registered external root slots (word or Value, per ROOT_IS_VALUE).
    for &entry in roots.external_roots {
        if entry & ROOT_IS_VALUE == 0 {
            unsafe { copier.forward_word(entry as *mut usize) };
        } else {
            unsafe { copier.forward_value((entry & !ROOT_IS_VALUE) as *mut Value, false) };
        }
    }

    // 5. Walk active exception slots on the mutator header.
    unsafe {
        copier.forward_value(ptr::from_mut(roots.thrown_value), false);
        copier.forward_value(ptr::from_mut(roots.thrown_context), false);
    }

    // 6. Cheney breadth-first scan loop over copied to-space objects.
    let mut scan_ptr = copier.to_start;
    while scan_ptr < copier.to_alloc {
        let obj_size = unsafe { copier.scan_object(scan_ptr) };
        debug_assert!(obj_size >= VALUE_ALIGN && obj_size % VALUE_ALIGN == 0);
        scan_ptr += obj_size;
    }

    // 7. Settle StringSliceObjects (flatten orphan slices when strictly smaller than parent).
    let any_flattened = unsafe { copier.settle_slices() };

    // If flattening promoted any StringSliceObject -> StringObject, rewrite every
    // pointing slot so its address and tag (STRING) match the new StringObject.
    if any_flattened {
        unsafe { copier.rewrite_flattened_slices(roots) };
    }

    // 8. Sweep OwnedObjects: defer drops of unreachable objects, update live pointers.
    let mut surviving_owned = Vec::new();
    for old_ptr in heap.owned_objects.drain(..) {
        if old_ptr.is_null() {
            continue;
        }
        let addr = old_ptr as usize;
        if addr >= from_start && addr < from_end {
            let hdr = unsafe { (*old_ptr).header };
            if hdr.is_forwarded() {
                surviving_owned.push(hdr.forwarding_addr() as *mut OwnedObject);
            } else if let Some(drop_fn) = unsafe { (*old_ptr).drop_fn } {
                pending
                    .owned_drops
                    .push((drop_fn, unsafe { (*old_ptr).data }));
            }
        } else {
            surviving_owned.push(old_ptr);
        }
    }
    heap.owned_live_after_gc = surviving_owned.len();
    heap.owned_since_gc = 0;
    heap.owned_objects = surviving_owned;

    // 9. Sweep cleanup-registered InstanceObjects: defer cleanup_fn to post-swap phase.
    let mut surviving_cleanup = Vec::new();
    let mut has_instance_cleanups = false;
    for old_ptr in heap.cleanup_instances.drain(..) {
        if old_ptr.is_null() {
            continue;
        }
        let addr = old_ptr as usize;
        if addr >= from_start && addr < from_end {
            let hdr = unsafe { (*old_ptr).header };
            if hdr.is_forwarded() {
                surviving_cleanup.push(hdr.forwarding_addr() as *mut InstanceObject);
            } else {
                unsafe {
                    let class = (*old_ptr).class;
                    if !class.is_null() {
                        let real_class = resolve_class_ptr(class, from_start, from_end);
                        if let Some(cleanup_fn) = (*real_class).cleanup_fn {
                            pending
                                .instance_cleanups
                                .push((cleanup_fn, old_ptr.cast::<u8>()));
                            has_instance_cleanups = true;
                        }
                    }
                }
            }
        } else {
            surviving_cleanup.push(old_ptr);
        }
    }
    heap.cleanup_instances = surviving_cleanup;

    // 10. Swap active semi-space. If any instance cleanups reference old_space, keep it
    // pinned until after finalizers run; otherwise retain immediately as `heap.spare`.
    let old_space = std::mem::replace(&mut heap.space, to_space);
    if has_instance_cleanups {
        pending.pinned_old_spaces.push(old_space);
    } else {
        heap.spare = Some(old_space);
    }
    *alloc_ptr = copier.to_alloc as *mut u8;
    *alloc_limit = heap.space.limit();
    heap.collections += 1;
}

/// Computes the exact 16-byte-aligned byte size of any heap object from its header.
///
/// Covers EVERY tag in `tag::FIRST_HEAP_TAG..tag::TAGS_END`.
pub unsafe fn object_byte_size(
    addr: usize,
    hdr: ObjectHeader,
    from_start: usize,
    from_end: usize,
) -> usize {
    match hdr.type_id() {
        tag::INSTANCE => unsafe {
            let inst = addr as *const InstanceObject;
            let class = resolve_class_ptr((*inst).class, from_start, from_end);
            InstanceObject::alloc_size((*class).slot_count())
        },
        tag::STRING => unsafe {
            let s = addr as *const StringObject;
            StringObject::alloc_size((*s).byte_len)
        },
        tag::STRING_SLICE => STRING_SLICE_SIZE,
        tag::ARRAY => ARRAY_SIZE,
        tag::ARRAY_STORAGE => unsafe {
            let storage = addr as *const ArrayStorageObject;
            ArrayStorageObject::alloc_size((*storage).cap)
        },
        tag::MAP => MAP_SIZE,
        tag::MAP_ENTRIES => unsafe {
            let entries = addr as *const MapEntriesObject;
            MapEntriesObject::alloc_size((*entries).cap)
        },
        tag::MAP_INDEX => unsafe {
            let idx = addr as *const MapIndexObject;
            MapIndexObject::alloc_size((*idx).bucket_count)
        },
        tag::BYTES => BYTES_SIZE,
        tag::BYTES_STORAGE => unsafe {
            let storage = addr as *const BytesStorageObject;
            BytesStorageObject::alloc_size((*storage).cap)
        },
        tag::CELL => CELL_SIZE,
        tag::TUPLE => unsafe {
            let tup = addr as *const TupleObject;
            TupleObject::alloc_size((*tup).len)
        },
        tag::CLOSURE => unsafe {
            let clo = addr as *const ClosureObject;
            ClosureObject::alloc_size((*clo).capture_count)
        },
        tag::BOUND_METHOD => BOUND_METHOD_SIZE,
        tag::RAW_FUNCTION => RAW_FUNCTION_SIZE,
        tag::REALIZED_FUNCTION => unsafe {
            let rf = addr as *const RealizedFunctionObject;
            RealizedFunctionObject::alloc_size((*rf).type_arg_count)
        },
        tag::HOST_CLOSURE => HOST_CLOSURE_SIZE,
        tag::RUST_INSTANCE => unsafe {
            let ri = addr as *const RustInstanceObject;
            RustInstanceObject::alloc_size((*ri).generic_count)
        },
        tag::FUTURE => FUTURE_SIZE,
        tag::ENUM_VARIANT => ENUM_VARIANT_SIZE,
        tag::ENUM => ENUM_SIZE,
        tag::CLASS => CLASS_SIZE,
        tag::INTERFACE => INTERFACE_SIZE,
        tag::TYPE => TYPE_SIZE,
        tag::PACKAGE => PACKAGE_SIZE,
        tag::BIGINT => unsafe {
            let bi = addr as *const BigintObject;
            #[allow(clippy::cast_possible_truncation)]
            BigintObject::alloc_size((*bi).limb_count as usize)
        },
        tag::OWNED => OWNED_SIZE,
        tag::PLAIN => unsafe {
            let p = addr as *const PlainObject;
            #[allow(clippy::cast_possible_truncation)]
            PlainObject::alloc_size((*p).words as usize)
        },
        other => panic!("GC encountered unknown heap object tag {other} at {addr:#x}"),
    }
}

#[inline]
unsafe fn resolve_class_ptr(
    class: *const ClassObject,
    from_start: usize,
    from_end: usize,
) -> *const ClassObject {
    let addr = class as usize;
    if addr >= from_start && addr < from_end {
        let hdr = unsafe { (*class).header };
        if hdr.is_forwarded() {
            return hdr.forwarding_addr() as *const ClassObject;
        }
    }
    class
}

struct Copier {
    from_start: usize,
    from_end: usize,
    to_start: usize,
    to_end: usize,
    to_alloc: usize,
    seen_slices: Vec<*mut StringSliceObject>,
}

impl Copier {
    #[inline]
    fn in_from_space(&self, addr: usize) -> bool {
        addr >= self.from_start && addr < self.from_end
    }

    #[inline]
    fn in_to_space(&self, addr: usize) -> bool {
        addr >= self.to_start && addr < self.to_alloc
    }

    unsafe fn walk_stack(&mut self, maps: &StackMaps, anchor_head: *const AnchorSegment) {
        let mut seg = anchor_head;
        while !seg.is_null() {
            let (stop_fp, mut sp, mut pc, mut fp) = unsafe {
                (
                    (*seg).stop_fp,
                    (*seg).anchor_sp,
                    (*seg).anchor_pc,
                    (*seg).anchor_fp,
                )
            };
            if fp != 0 {
                while fp != 0 && fp != stop_fp {
                    if let Some(entries) = maps.slots(pc) {
                        for &entry in entries {
                            let entry = entry as usize;
                            if entry & STACK_MAP_VALUE == 0 {
                                unsafe { self.forward_word((sp + entry) as *mut usize) };
                            } else {
                                unsafe {
                                    self.forward_value(
                                        (sp + (entry & !STACK_MAP_VALUE)) as *mut Value,
                                        true,
                                    );
                                }
                            }
                        }
                    }
                    sp = fp + 2 * WORD_SIZE;
                    pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
                    fp = unsafe { *(fp as *const usize) };
                }
            }
            seg = unsafe { (*seg).prev.cast_const() };
        }
    }

    unsafe fn forward_word(&mut self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if addr == 0 || !self.in_from_space(addr) {
            return;
        }
        let new_addr = unsafe { self.copy_object(addr) };
        unsafe { *slot = new_addr };
    }

    unsafe fn forward_value(&mut self, slot: *mut Value, in_frame: bool) {
        let val = unsafe { *slot };

        #[cfg(feature = "checks")]
        {
            assert!(
                !val.header.is_busy(),
                "GC invariant violation: BUSY_BIT set on slot {slot:p}"
            );
            if !val.is_heap_ptr() {
                assert_eq!(
                    val.header.0 & !TYPE_ID_MASK,
                    0,
                    "GC invariant violation: stray upper bits in immediate tag {:#x} at {slot:p}",
                    val.header.0
                );
                if !in_frame {
                    assert!(
                        !val.is_omitted(),
                        "GC invariant violation: OMITTED value outside stack frame at {slot:p}"
                    );
                }
            }
        }
        let _ = in_frame;

        if !val.is_heap_ptr() {
            return;
        }

        let addr = val.payload.0;
        #[cfg(feature = "checks")]
        assert!(
            addr != 0,
            "GC invariant violation: null payload for heap tag {} at {slot:p}",
            val.type_id()
        );
        #[cfg(not(feature = "checks"))]
        if addr == 0 {
            return;
        }

        #[cfg(feature = "checks")]
        {
            let target_hdr = unsafe { *(addr as *const ObjectHeader) };
            let real_hdr = if target_hdr.is_forwarded() {
                unsafe { *(target_hdr.forwarding_addr() as *const ObjectHeader) }
            } else {
                target_hdr
            };
            assert_eq!(
                val.header.0,
                tag::tag_of_header(real_hdr.0),
                "GC invariant violation: value tag {:#x} mismatches object header {:#x} at {slot:p}",
                val.header.0,
                real_hdr.0
            );
        }

        if !self.in_from_space(addr) {
            return;
        }

        let new_addr = unsafe { self.copy_object(addr) };
        unsafe {
            (*slot).payload.0 = new_addr;
        }
    }

    unsafe fn copy_object(&mut self, old_addr: usize) -> usize {
        let hdr_ptr = old_addr as *mut ObjectHeader;
        let hdr = unsafe { *hdr_ptr };
        if hdr.is_forwarded() {
            return hdr.forwarding_addr();
        }

        let size = unsafe { object_byte_size(old_addr, hdr, self.from_start, self.from_end) };
        debug_assert!(size >= VALUE_ALIGN && size % VALUE_ALIGN == 0);
        assert!(
            self.to_alloc + size <= self.to_end,
            "to-space overflow during Cheney copy (need {size}, avail {})",
            self.to_end.saturating_sub(self.to_alloc)
        );

        let new_addr = self.to_alloc;
        self.to_alloc += size;

        unsafe {
            ptr::copy_nonoverlapping(old_addr as *const u8, new_addr as *mut u8, size);
            *hdr_ptr = ObjectHeader::forwarded(new_addr);
        }
        new_addr
    }

    /// Scans one object already residing in to-space and returns its byte size.
    unsafe fn scan_object(&mut self, addr: usize) -> usize {
        let hdr = unsafe { *(addr as *const ObjectHeader) };
        let size = unsafe { object_byte_size(addr, hdr, self.from_start, self.from_end) };

        match hdr.type_id() {
            tag::INSTANCE => unsafe {
                let inst = addr as *mut InstanceObject;
                self.forward_word(ptr::addr_of_mut!((*inst).class).cast::<usize>());
                let class = (*inst).class;
                let slot_count = (*class).slot_count();
                let slots = InstanceObject::slots_ptr(inst);
                for i in 0..slot_count {
                    self.forward_value(slots.add(i), false);
                }
            },
            tag::STRING_SLICE => {
                // Defer forwarding parent until settle_slices so slices don't pin dead parents.
                self.seen_slices.push(addr as *mut StringSliceObject);
            }
            tag::ARRAY => unsafe {
                let arr = addr as *mut ArrayObject;
                self.forward_word(ptr::addr_of_mut!((*arr).elem_ty).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*arr).storage).cast::<usize>());
            },
            tag::ARRAY_STORAGE => unsafe {
                let storage = addr as *mut ArrayStorageObject;
                let cap = (*storage).cap;
                let data = ArrayStorageObject::data_ptr(storage);
                for i in 0..cap {
                    self.forward_value(data.add(i), false);
                }
            },
            tag::MAP => unsafe {
                let map = addr as *mut MapObject;
                self.forward_word(ptr::addr_of_mut!((*map).key_ty).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*map).val_ty).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*map).entries).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*map).index).cast::<usize>());
            },
            tag::MAP_ENTRIES => unsafe {
                let entries_obj = addr as *mut MapEntriesObject;
                let cap = (*entries_obj).cap;
                let entries = MapEntriesObject::entries_ptr(entries_obj);
                for i in 0..cap {
                    let entry = entries.add(i);
                    self.forward_value(ptr::addr_of_mut!((*entry).key), false);
                    self.forward_value(ptr::addr_of_mut!((*entry).val), false);
                }
            },
            tag::BYTES => unsafe {
                let bytes = addr as *mut BytesObject;
                self.forward_word(ptr::addr_of_mut!((*bytes).storage).cast::<usize>());
            },
            tag::CELL => unsafe {
                let cell = addr as *mut CellObject;
                self.forward_value(ptr::addr_of_mut!((*cell).value), false);
            },
            tag::TUPLE => unsafe {
                let tup = addr as *mut TupleObject;
                let len = (*tup).len;
                let slots = TupleObject::slots_ptr(tup);
                for i in 0..len {
                    self.forward_value(slots.add(i), false);
                }
            },
            tag::CLOSURE => unsafe {
                let clo = addr as *mut ClosureObject;
                let count = (*clo).capture_count;
                let captures = ClosureObject::captures_ptr(clo);
                for i in 0..count {
                    self.forward_value(captures.add(i), false);
                }
            },
            tag::BOUND_METHOD => unsafe {
                let bm = addr as *mut BoundMethodObject;
                self.forward_value(ptr::addr_of_mut!((*bm).receiver), false);
            },
            tag::REALIZED_FUNCTION => unsafe {
                let rf = addr as *mut RealizedFunctionObject;
                self.forward_word(ptr::addr_of_mut!((*rf).raw_fn).cast::<usize>());
                let count = (*rf).type_arg_count;
                let args = RealizedFunctionObject::type_args_ptr(rf);
                for i in 0..count {
                    self.forward_word(args.add(i).cast::<usize>());
                }
            },
            tag::RUST_INSTANCE => unsafe {
                let ri = addr as *mut RustInstanceObject;
                self.forward_word(ptr::addr_of_mut!((*ri).class).cast::<usize>());
                let count = (*ri).generic_count;
                let generics = RustInstanceObject::generics_ptr(ri);
                for i in 0..count {
                    self.forward_word(generics.add(i).cast::<usize>());
                }
            },
            tag::FUTURE => unsafe {
                let fut = addr as *mut FutureObject;
                self.forward_value(ptr::addr_of_mut!((*fut).value), false);
            },
            tag::ENUM_VARIANT => unsafe {
                let ev = addr as *mut EnumVariantObject;
                self.forward_word(ptr::addr_of_mut!((*ev).enum_class).cast::<usize>());
            },
            tag::TYPE => unsafe {
                let ty = addr as *mut TypeObject;
                self.forward_word(ptr::addr_of_mut!((*ty).class).cast::<usize>());
                self.forward_word(ptr::addr_of_mut!((*ty).interface).cast::<usize>());
            },
            // Pointer-free objects
            tag::STRING
            | tag::MAP_INDEX
            | tag::BYTES_STORAGE
            | tag::BIGINT
            | tag::OWNED
            | tag::PLAIN
            | tag::RAW_FUNCTION
            | tag::HOST_CLOSURE
            | tag::CLASS
            | tag::ENUM
            | tag::INTERFACE
            | tag::PACKAGE => {}
            other => panic!("GC scan encountered unknown tag {other} at {addr:#x}"),
        }

        size
    }

    /// Settles all live `StringSliceObject`s encountered during this cycle.
    ///
    /// Pass 1 accumulates exact 16-byte allocation units (`StringObject::alloc_size(len) >> 4`)
    /// per unreached from-space parent in bits `32..58` of `parent.header`.
    /// Pass 2 makes a single per-parent decision:
    /// - If `combined_alloc_units < parent_alloc_units`, EVERY slice of that parent is
    ///   flattened into a standalone `StringObject` (guaranteed to fit in `to_space` because
    ///   `combined_bytes < parent_alloc_bytes` and `parent` was inside `from_space`).
    /// - Otherwise, the parent itself is copied once into `to_space` and every slice of it
    ///   points to the relocated parent.
    unsafe fn settle_slices(&mut self) -> bool {
        if self.seen_slices.is_empty() {
            return false;
        }

        // Pass 1: accumulate exact 16-byte allocation units per unreached parent.
        for &slice_ptr in &self.seen_slices {
            let parent = unsafe { (*slice_ptr).parent };
            let parent_addr = parent as usize;
            if parent.is_null() || !self.in_from_space(parent_addr) {
                continue;
            }
            let hdr = unsafe { (*parent).header };
            if hdr.is_forwarded() {
                unsafe {
                    (*slice_ptr).parent = hdr.forwarding_addr() as *mut StringObject;
                }
                continue;
            }

            let cur_units = if hdr.is_slice_marked() {
                hdr.payload_27() as usize
            } else {
                0
            };
            let slice_len = unsafe { (*slice_ptr).byte_len };
            let slice_units = StringObject::alloc_size(slice_len) >> 4;
            let sum_units = cur_units
                .saturating_add(slice_units)
                .min(HEADER_PAYLOAD_MASK);
            #[allow(clippy::cast_possible_truncation)]
            let marked =
                ObjectHeader::with_payload(tag::STRING, sum_units as u32).with_slice_mark();
            unsafe { (*parent).header = marked };
        }

        // Pass 2: uniform per-parent flatten vs copy-parent decision.
        let mut any_flattened = false;
        let slices = std::mem::take(&mut self.seen_slices);

        for slice_ptr in slices {
            let parent = unsafe { (*slice_ptr).parent };
            let parent_addr = parent as usize;
            if parent.is_null() || !self.in_from_space(parent_addr) {
                continue;
            }

            let hdr = unsafe { (*parent).header };
            if hdr.is_forwarded() {
                unsafe {
                    (*slice_ptr).parent = hdr.forwarding_addr() as *mut StringObject;
                }
                continue;
            }

            let parent_len = unsafe { (*parent).byte_len };
            let parent_units = StringObject::alloc_size(parent_len) >> 4;
            let combined_units = if hdr.is_slice_marked() {
                hdr.payload_27() as usize
            } else {
                HEADER_PAYLOAD_MASK
            };

            if combined_units < HEADER_PAYLOAD_MASK && combined_units < parent_units {
                // Strictly smaller in 16-byte allocated size than keeping `parent` alive:
                // guaranteed to fit within `to_space` for ALL slices of `parent`!
                let slice_len = unsafe { (*slice_ptr).byte_len };
                let flat_size = StringObject::alloc_size(slice_len);
                assert!(
                    self.to_alloc + flat_size <= self.to_end,
                    "to-space overflow flattening StringSliceObject (need {flat_size}, avail {})",
                    self.to_end.saturating_sub(self.to_alloc)
                );

                let new_str_addr = self.to_alloc;
                self.to_alloc += flat_size;
                let new_str = new_str_addr as *mut StringObject;
                unsafe {
                    ptr::write_bytes(new_str_addr as *mut u8, 0, flat_size);
                    (*new_str).header = ObjectHeader::new(tag::STRING);
                    (*new_str).byte_len = slice_len;
                    let src = StringObject::data_ptr(parent).add((*slice_ptr).byte_offset);
                    let dst = StringObject::data_ptr_mut(new_str);
                    ptr::copy_nonoverlapping(src, dst, slice_len);

                    // Mark the slice in to-space as forwarded to the new StringObject.
                    (*slice_ptr).header = ObjectHeader::forwarded(new_str_addr);
                }
                any_flattened = true;
            } else {
                // Keep parent alive: clear SLICE_MARK_BIT and cached count, then copy parent.
                unsafe { (*parent).header = ObjectHeader::new(tag::STRING) };
                let new_parent = unsafe { self.copy_object(parent_addr) };
                unsafe { (*slice_ptr).parent = new_parent as *mut StringObject };
            }
        }

        any_flattened
    }

    /// Rewrites all pointers and `Value` tags pointing to flattened `StringSliceObject`s
    /// so they point directly at the newly allocated `StringObject` with tag `STRING`.
    unsafe fn rewrite_flattened_slices(&self, roots: &mut GcRoots<'_>) {
        // 1. Rewrite roots: stack frames, globals, root_values, external_roots, exceptions.
        unsafe {
            self.rewrite_stack_slices(roots.stack_maps, roots.anchor_head);
        }
        if !roots.globals_ptr.is_null() {
            for i in 0..roots.globals_len {
                unsafe { self.rewrite_value_slice(roots.globals_ptr.add(i)) };
            }
        }
        for slot in roots.root_values.iter_mut() {
            unsafe { self.rewrite_value_slice(ptr::from_mut(slot)) };
        }
        for &entry in roots.external_roots {
            if entry & ROOT_IS_VALUE == 0 {
                unsafe { self.rewrite_word_slice(entry as *mut usize) };
            } else {
                unsafe { self.rewrite_value_slice((entry & !ROOT_IS_VALUE) as *mut Value) };
            }
        }
        unsafe {
            self.rewrite_value_slice(ptr::from_mut(roots.thrown_value));
            self.rewrite_value_slice(ptr::from_mut(roots.thrown_context));
        }

        // 2. Rewrite every object slot in to-space, skipping flattened slice shells.
        let mut scan = self.to_start;
        while scan < self.to_alloc {
            let hdr = unsafe { *(scan as *const ObjectHeader) };
            if hdr.is_forwarded() {
                scan += STRING_SLICE_SIZE;
                continue;
            }
            let size = unsafe { object_byte_size(scan, hdr, self.from_start, self.from_end) };
            unsafe { self.rewrite_object_slices(scan, hdr) };
            scan += size;
        }

        // 3. Neutralize flattened StringSliceObject shells into valid dead PlainObjects
        // so no stale FORWARDED_BIT remains anywhere in to-space.
        let mut clean = self.to_start;
        while clean < self.to_alloc {
            let hdr_ptr = clean as *mut ObjectHeader;
            let hdr = unsafe { *hdr_ptr };
            if hdr.is_forwarded() {
                let plain = clean as *mut PlainObject;
                unsafe {
                    (*plain).header = ObjectHeader::new(tag::PLAIN);
                    (*plain).words = 2; // 16 + 2*8 = 32 bytes == STRING_SLICE_SIZE
                }
                clean += STRING_SLICE_SIZE;
            } else {
                let size = unsafe { object_byte_size(clean, hdr, self.from_start, self.from_end) };
                clean += size;
            }
        }
    }

    unsafe fn rewrite_stack_slices(&self, maps: &StackMaps, anchor_head: *const AnchorSegment) {
        let mut seg = anchor_head;
        while !seg.is_null() {
            let (stop_fp, mut sp, mut pc, mut fp) = unsafe {
                (
                    (*seg).stop_fp,
                    (*seg).anchor_sp,
                    (*seg).anchor_pc,
                    (*seg).anchor_fp,
                )
            };
            if fp != 0 {
                while fp != 0 && fp != stop_fp {
                    if let Some(entries) = maps.slots(pc) {
                        for &entry in entries {
                            let entry = entry as usize;
                            if entry & STACK_MAP_VALUE == 0 {
                                unsafe { self.rewrite_word_slice((sp + entry) as *mut usize) };
                            } else {
                                unsafe {
                                    self.rewrite_value_slice(
                                        (sp + (entry & !STACK_MAP_VALUE)) as *mut Value,
                                    );
                                }
                            }
                        }
                    }
                    sp = fp + 2 * WORD_SIZE;
                    pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
                    fp = unsafe { *(fp as *const usize) };
                }
            }
            seg = unsafe { (*seg).prev.cast_const() };
        }
    }

    #[inline]
    unsafe fn rewrite_word_slice(&self, slot: *mut usize) {
        let addr = unsafe { *slot };
        if self.in_to_space(addr) {
            let hdr = unsafe { *(addr as *const ObjectHeader) };
            #[cfg(feature = "checks")]
            assert!(
                !hdr.is_forwarded(),
                "GC invariant violation: raw untagged word root at {slot:p} pointed to flattened StringSliceObject at {addr:#x}"
            );
            #[cfg(not(feature = "checks"))]
            if hdr.is_forwarded() {
                unsafe {
                    *slot = hdr.forwarding_addr();
                }
            }
        }
    }

    #[inline]
    unsafe fn rewrite_value_slice(&self, slot: *mut Value) {
        let val = unsafe { *slot };
        if val.type_id() == tag::STRING_SLICE {
            let addr = val.payload.0;
            if self.in_to_space(addr) {
                let hdr = unsafe { *(addr as *const ObjectHeader) };
                if hdr.is_forwarded() {
                    unsafe {
                        (*slot).header = ValueHeader::new(tag::STRING);
                        (*slot).payload.0 = hdr.forwarding_addr();
                    }
                }
            }
        }
    }

    unsafe fn rewrite_object_slices(&self, addr: usize, hdr: ObjectHeader) {
        match hdr.type_id() {
            tag::INSTANCE => unsafe {
                let inst = addr as *mut InstanceObject;
                let slot_count = (*(*inst).class).slot_count();
                let slots = InstanceObject::slots_ptr(inst);
                for i in 0..slot_count {
                    self.rewrite_value_slice(slots.add(i));
                }
            },
            tag::ARRAY_STORAGE => unsafe {
                let storage = addr as *mut ArrayStorageObject;
                let data = ArrayStorageObject::data_ptr(storage);
                for i in 0..(*storage).cap {
                    self.rewrite_value_slice(data.add(i));
                }
            },
            tag::MAP_ENTRIES => unsafe {
                let entries_obj = addr as *mut MapEntriesObject;
                let entries = MapEntriesObject::entries_ptr(entries_obj);
                for i in 0..(*entries_obj).cap {
                    let entry = entries.add(i);
                    self.rewrite_value_slice(ptr::addr_of_mut!((*entry).key));
                    self.rewrite_value_slice(ptr::addr_of_mut!((*entry).val));
                }
            },
            tag::CELL => unsafe {
                let cell = addr as *mut CellObject;
                self.rewrite_value_slice(ptr::addr_of_mut!((*cell).value));
            },
            tag::TUPLE => unsafe {
                let tup = addr as *mut TupleObject;
                let slots = TupleObject::slots_ptr(tup);
                for i in 0..(*tup).len {
                    self.rewrite_value_slice(slots.add(i));
                }
            },
            tag::CLOSURE => unsafe {
                let clo = addr as *mut ClosureObject;
                let captures = ClosureObject::captures_ptr(clo);
                for i in 0..(*clo).capture_count {
                    self.rewrite_value_slice(captures.add(i));
                }
            },
            tag::BOUND_METHOD => unsafe {
                let bm = addr as *mut BoundMethodObject;
                self.rewrite_value_slice(ptr::addr_of_mut!((*bm).receiver));
            },
            tag::FUTURE => unsafe {
                let fut = addr as *mut FutureObject;
                self.rewrite_value_slice(ptr::addr_of_mut!((*fut).value));
            },
            _ => {}
        }
    }
}
