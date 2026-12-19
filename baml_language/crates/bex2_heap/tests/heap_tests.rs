//! Comprehensive unit and multi-threaded stress tests for the redesigned Layer 2
//! `bex2_heap` built cleanly on top of `bex2_heap_types`.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use baml_type::RealizedTy;
use bex2_heap::{
    ArenaAlloc, GcStats, Heap, ImmediateValue, LARGE_OBJECT_THRESHOLD, LINEAR_GROWTH_THRESHOLD,
    Mutator, ONE_MIB, PackageArenaBuilder, PackageArenaSizer, RootVisitor, SafepointCoordinator,
    StackMaps, class_alloc_size, instance_to_value, map_entries_hashes_ptr, next_space_size_for,
    read_string_object_str, read_string_str, rust_instance_to_value,
};
use bex2_heap_types::{
    ArenaList, ArenaMap, ArenaOption, ArrayObject, BigIntObject, BoundMethodObject, BytesObject,
    CalleeLayout, CellObject, ClassAttributes, ClassKind, ClassObject, ClosureObject, EntryPoint,
    FunctionIdentity, FutureObject, HostClosureObject, InstanceObject, LocalName, MapEntry,
    MapObject, Object, ObjectLayout, PackageArena, PackageKind, PackageObject, RawFunctionObject,
    RawFunctionTypeParam, RealizedFunctionObject, RustInstanceData, RustInstanceObject,
    RustPayloadKind, RustPayloadVTable, SharedStr, SmallStringObject, StringObject,
    StringSliceObject, TAG_TRUNC_CLASS, ThinArc, ThinPtr, TombstoneObject, TruncatedTypeTag,
    TupleObject, TypeObject, TypeTag, Value, write_header,
};

/// Test helper: dummy non-null `EntryPoint` (never called in heap tests).
fn dummy_entry() -> EntryPoint {
    unsafe { EntryPoint::from_ptr(NonNull::dangling()) }
}

/// Test helper: allocates an arena-resident `ClassObject` with `field_count`
/// zero-field metadata slots? Note: we set `field_count` on `ClassObject` and
/// write valid dummy `ClassField`s so `entomb()`/`PackageArena::release` drops
/// every field cleanly with zero UB!
fn build_test_class_in_arena(
    name: &str,
    type_args: u16,
    field_count: u16,
    kind: ClassKind,
    type_tag: TypeTag,
    cleanup: Option<u32>,
) -> (ThinPtr<PackageArena>, ThinPtr<ClassObject>) {
    use baml_type::TyTemplate;
    use bex2_heap_types::{ClassField, ClassFieldAttributes};

    let cls_size = class_alloc_size(usize::from(field_count));
    let mut sizer = PackageArenaSizer::new();
    sizer.alloc_unsized_object::<ClassObject>(cls_size);
    let mut builder = PackageArenaBuilder::new(sizer.capacity());

    let raw = builder.reserve_unsized_slot(cls_size).as_ptr();
    #[allow(clippy::ptr_as_ptr)]
    let prefix =
        ptr::slice_from_raw_parts_mut(raw.cast::<TombstoneObject>(), 0) as *mut ClassObject;
    let cls_ptr = unsafe {
        write_header(raw, ObjectLayout::Class);
        (&raw mut (*prefix).field_count).write(field_count);
        (&raw mut (*prefix).type_args).write(type_args);
        (&raw mut (*prefix).kind).write(kind);
        (&raw mut (*prefix).type_tag).write(type_tag);
        (&raw mut (*prefix).name).write(SharedStr::from(name));
        (&raw mut (*prefix).package).write(None);
        (&raw mut (*prefix).namespace_path).write(None);
        (&raw mut (*prefix).docstring).write(None);
        (&raw mut (*prefix).methods).write(ArenaMap::empty());
        (&raw mut (*prefix).cleanup).write(cleanup.into());
        (&raw mut (*prefix).attrs).write(ClassAttributes {
            description: None,
            alias: None,
            stream_done: false,
            redact: false,
            other: (),
        });
        (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
        let fields_ptr = (&raw mut (*prefix).fields).cast::<ClassField>();
        for i in 0..usize::from(field_count) {
            fields_ptr.add(i).write(ClassField {
                name: SharedStr::from("f"),
                ty: TyTemplate::Int,
                docstring: None,
                attrs: ClassFieldAttributes {
                    description: None,
                    alias: None,
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                    redact: false,
                    other: (),
                },
            });
        }
        let ptr = ThinPtr::<ClassObject>::from_addr(NonNull::new_unchecked(raw.cast()));
        builder.register_object_drop(ptr.cast::<Object>());
        ptr
    };

    let arena = builder.finish();
    (arena, cls_ptr)
}

/// Test helper: builds an arena-resident `PackageObject` + `RawFunctionObject`
/// with `type_param_count` type parameters and `capture_count` cell captures.
fn build_test_function_in_arena(
    type_param_count: usize,
    capture_count: u32,
) -> (
    ThinPtr<PackageArena>,
    ThinPtr<PackageObject>,
    ThinPtr<RawFunctionObject>,
) {
    let mut sizer = PackageArenaSizer::new();
    sizer.alloc_value::<PackageObject>();
    sizer.alloc_slice::<RawFunctionTypeParam>(type_param_count);
    sizer.alloc_value::<RawFunctionObject>();
    let mut builder = PackageArenaBuilder::new(sizer.capacity());
    let arena_ptr = builder.arena_ptr();

    let pkg = builder.write_object(PackageObject::new(
        PackageKind::Ordinary,
        SharedStr::from("test_pkg"),
        SharedStr::from("0.1.0"),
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

    let type_params = builder.write_slice((0..type_param_count).map(|i| RawFunctionTypeParam {
        name: SharedStr::from(format!("T{i}").as_str()),
        bounds: ArenaList::empty(),
    }));

    let func = builder.write_object(RawFunctionObject::new(
        CalleeLayout::EMPTY,
        dummy_entry(),
        FunctionIdentity::Init,
        pkg,
        None,
        None,
        type_params,
        ArenaList::empty(),
        None,
        capture_count,
        0,
    ));

    let arena = builder.finish();
    (arena, pkg, func)
}

/// Arbitrary open-world object tag for tests (`>= 7`).
const TEST_OBJ_TAG: TruncatedTypeTag = TruncatedTypeTag::from_raw(100);

fn val_obj<T: ?Sized>(ptr: ThinPtr<T>) -> Value {
    unsafe { Value::object(TEST_OBJ_TAG, ptr.cast::<Object>()) }
}

// ============================================================================
// 1. Space Sizing & Sentinels
// ============================================================================

#[test]
fn space_sizing_geometric_below_32mib_and_1mib_above() {
    assert_eq!(next_space_size_for(500), 512);
    assert_eq!(next_space_size_for(4096), 4096);
    assert_eq!(next_space_size_for(4097), 8192);
    assert_eq!(
        next_space_size_for(LINEAR_GROWTH_THRESHOLD),
        LINEAR_GROWTH_THRESHOLD
    );
    assert_eq!(
        next_space_size_for(LINEAR_GROWTH_THRESHOLD + 1),
        LINEAR_GROWTH_THRESHOLD + ONE_MIB
    );
    assert_eq!(
        next_space_size_for(LINEAR_GROWTH_THRESHOLD + ONE_MIB + 123),
        LINEAR_GROWTH_THRESHOLD + 2 * ONE_MIB
    );
}

#[test]
fn sentinels_are_valid_permanent_objects_never_moved_by_gc() {
    let mut mutator = Mutator::standalone(8 * 1024);
    let sentinels_arr = mutator.sentinels().empty_array_storage;
    let sentinels_map = mutator.sentinels().empty_map_entries;
    let sentinels_ty = mutator.sentinels().unknown_type;

    unsafe {
        assert_eq!(
            sentinels_arr.as_ref().header().layout,
            ObjectLayout::ArrayStorage
        );
        assert_eq!(*sentinels_arr.as_ref().capacity(), 0);
        assert!(sentinels_arr.as_ref().data().is_empty());
        assert_eq!(sentinels_arr.cast::<Object>().as_ref().size_in_bytes(), 16);

        assert_eq!(
            sentinels_map.as_ref().header().layout,
            ObjectLayout::MapEntries
        );
        assert_eq!(*sentinels_map.as_ref().capacity(), 0);
        assert!(sentinels_map.as_ref().records().is_empty());
        assert_eq!(sentinels_map.cast::<Object>().as_ref().size_in_bytes(), 16);

        assert_eq!(sentinels_ty.as_ref().header().layout, ObjectLayout::Type);
        assert_eq!(sentinels_ty.as_ref().ty, RealizedTy::Unknown);
    }

    // Empty array and empty map point at the real sentinels and keep pointing
    // at those exact addresses across multiple GC cycles.
    let arr = mutator.alloc_array_empty(sentinels_ty);
    let r_arr = mutator.push_root(val_obj(arr));
    let map = mutator.alloc_map(sentinels_ty, sentinels_ty);
    let r_map = mutator.push_root(val_obj(map));

    mutator.collect(0);
    mutator.collect(0);

    unsafe {
        let arr_after = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>();
        assert_eq!(arr_after.as_ref().ptr, sentinels_arr);
        assert_eq!(arr_after.as_ref().ty, sentinels_ty);
        assert_eq!(arr_after.as_ref().len, 0);

        let map_after = mutator
            .get_root(r_map)
            .as_ptr()
            .unwrap()
            .cast::<MapObject>();
        assert_eq!(map_after.as_ref().entries, sentinels_map);
        assert_eq!(map_after.as_ref().key_ty, sentinels_ty);
        assert_eq!(map_after.as_ref().value_ty, sentinels_ty);
        assert_eq!(map_after.as_ref().index, None);
    }
}

// ============================================================================
// 2. Strings, StringSlices, Bytes & Post-STW Sweeping
// ============================================================================

#[test]
fn small_string_shared_string_slice_and_bytes_sweep() {
    let mut mutator = Mutator::standalone(8 * 1024);

    // 1. Short string (<= SmallStringObject::MAX_LEN = 29 bytes) -> SmallStringObject.
    let small_obj = mutator.alloc_string("hello-smol");
    unsafe {
        assert_eq!(small_obj.as_ref().layout(), ObjectLayout::SmallString);
        assert_eq!(read_string_object_str(small_obj), Some("hello-smol"));
    }
    let r_small = mutator.push_root(val_obj(small_obj));

    // Boundary check: exact 29-byte string is still SmallString; 30-byte is StringObject.
    let exact29 = "a".repeat(SmallStringObject::MAX_LEN);
    let s29 = mutator.alloc_string(&exact29);
    unsafe {
        assert_eq!(s29.as_ref().layout(), ObjectLayout::SmallString);
        assert_eq!(read_string_object_str(s29), Some(exact29.as_str()));
    }
    let over29 = "b".repeat(SmallStringObject::MAX_LEN + 1);
    let s30 = mutator.alloc_string(&over29);
    unsafe {
        assert_eq!(s30.as_ref().layout(), ObjectLayout::String);
        assert_eq!(read_string_object_str(s30), Some(over29.as_str()));
    }

    // 2. Long string -> StringObject backed by non-moving SharedStr.
    let long_text = "x".repeat(64);
    let long_obj = mutator.alloc_string(&long_text);
    let long_data_ptr = unsafe {
        assert_eq!(long_obj.as_ref().layout(), ObjectLayout::String);
        long_obj
            .cast::<StringObject>()
            .as_ref()
            .text
            .as_deref()
            .unwrap()
            .as_ptr()
    };
    let r_long = mutator.push_root(val_obj(long_obj));

    // 3. StringSliceObject (both convenience and sub-slice parts).
    let backing = SharedStr::from("prefix-sliced-content-suffix-0123456789");
    let slice_obj = mutator.alloc_string_slice_parts(backing, 7, 14, 14);
    unsafe {
        assert_eq!(
            read_string_object_str(slice_obj.cast::<Object>()),
            Some("sliced-content")
        );
    }
    let r_slice = mutator.push_root(val_obj(slice_obj));

    let full_slice = mutator.alloc_string_slice("owned-slice-content");
    unsafe {
        assert_eq!(
            read_string_object_str(full_slice.cast::<Object>()),
            Some("owned-slice-content")
        );
    }

    // 4. BytesObject wrapping ThinArc<[u8]>: non-moving backing pointer + drop on sweep.
    let bytes_arc = ThinArc::<[u8]>::from(&vec![0xABu8; 8192][..]);
    let bytes_data_ptr = bytes_arc.as_ptr();
    let bytes_obj = mutator.alloc_bytes_from_arc(bytes_arc);
    let r_bytes = mutator.push_root(val_obj(bytes_obj));

    // 5. Unreachable droppables get entombed post-STW.
    let _dead_str = mutator.alloc_string(&"dead-".repeat(20));
    let _dead_slice = mutator.alloc_string_slice("dead-slice-backing-0123456789");
    let _dead_bytes = mutator.alloc_bytes(&vec![0xCDu8; 4096]);

    // First Major GC promotes live Nursery objects into Old-Gen Immix.
    let small_addr_before = mutator.get_root(r_small).as_ptr().unwrap().addr();
    let small_was_nursery = mutator
        .heap()
        .in_nursery(small_addr_before.as_ptr() as usize);
    let report = mutator.collect(0);
    assert!(report.ran_collection);
    if !mutator.heap().is_stress_gc() {
        assert!(report.stats.freed_droppable_count >= 4);
    } else {
        assert!(report.stats.freed_droppable_count >= 1);
    }
    let small_addr_after = mutator.get_root(r_small).as_ptr().unwrap().addr();
    if small_was_nursery {
        assert_ne!(small_addr_after, small_addr_before);
    }
    assert!(
        !mutator
            .heap()
            .in_nursery(small_addr_after.as_ptr() as usize)
    );
    mutator.collect(0);

    unsafe {
        assert_eq!(
            read_string_str(mutator.get_root(r_small)),
            Some("hello-smol")
        );

        let relocated_str = mutator
            .get_root(r_long)
            .as_ptr()
            .unwrap()
            .cast::<StringObject>();
        assert_eq!(
            relocated_str.as_ref().text.as_deref(),
            Some(long_text.as_str())
        );
        assert_eq!(
            relocated_str.as_ref().text.as_deref().unwrap().as_ptr(),
            long_data_ptr
        );

        let relocated_slice = mutator
            .get_root(r_slice)
            .as_ptr()
            .unwrap()
            .cast::<StringSliceObject>();
        assert_eq!(
            read_string_object_str(relocated_slice.cast::<Object>()),
            Some("sliced-content")
        );

        let relocated_bytes = mutator
            .get_root(r_bytes)
            .as_ptr()
            .unwrap()
            .cast::<BytesObject>();
        assert_eq!(relocated_bytes.as_ref().len, 8192);
        assert_eq!(
            relocated_bytes
                .as_ref()
                .as_atomic_slice()
                .as_ptr()
                .cast::<u8>(),
            bytes_data_ptr
        );
    }

    // Pop roots and collect to entomb all remaining droppables cleanly.
    mutator.pop_roots_to(0);
    let report2 = mutator.collect(0);
    assert_eq!(report2.stats.freed_droppable_count, 3);
}

// ============================================================================
// 3. Open-World TypeTag >= 33 & IS_PANIC Preservation
// ============================================================================

#[test]
fn open_world_type_tags_and_panic_flag_survive_gc_forwarding() {
    let mut mutator = Mutator::standalone(8 * 1024);

    let tag_1000 = TruncatedTypeTag::from_raw(1000);
    let tag_max_minus_1 = TruncatedTypeTag::from_raw(u32::MAX - 1);
    #[allow(clippy::cast_possible_truncation)]
    let tag_trunc_class = TruncatedTypeTag::from_raw(TAG_TRUNC_CLASS.raw() as u32);

    let s1 = mutator.alloc_string("tag-1000-string");
    let v1 = unsafe { Value::object(tag_1000, s1) };
    let r1 = mutator.push_root(v1);

    let s2 = mutator.alloc_string("tag-max-minus-1-panic-string-exceeding-29-bytes-for-heap");
    let v2 = unsafe { Value::object(tag_max_minus_1, s2) }.with_panic();
    let r2 = mutator.push_root(v2);

    let (arena, cls) = build_test_class_in_arena(
        "WideTagClass",
        0,
        1,
        ClassKind::PANIC,
        TypeTag::from_raw(u64::from(u32::MAX) + 42),
        None,
    );
    unsafe { mutator.heap().register_owned_arena(arena, None) };

    let inst = unsafe { mutator.alloc_instance(cls, &[], &[Value::int(777)]) };
    let v3 = unsafe { instance_to_value(inst) };
    assert_eq!(v3.type_tag(), tag_trunc_class);
    assert!(v3.is_panic());
    let r3 = mutator.push_root(v3);

    let addr1_before = mutator.get_root(r1).as_ptr().unwrap().addr();
    let addr2_before = mutator.get_root(r2).as_ptr().unwrap().addr();
    let addr3_before = mutator.get_root(r3).as_ptr().unwrap().addr();
    let was_nursery1 = mutator.heap().in_nursery(addr1_before.as_ptr() as usize);
    let was_nursery2 = mutator.heap().in_nursery(addr2_before.as_ptr() as usize);
    let was_nursery3 = mutator.heap().in_nursery(addr3_before.as_ptr() as usize);

    mutator.collect(0);
    mutator.collect(0);
    mutator.collect(0);

    let after1 = mutator.get_root(r1);
    let after2 = mutator.get_root(r2);
    let after3 = mutator.get_root(r3);

    if was_nursery1 {
        assert_ne!(after1.as_ptr().unwrap().addr(), addr1_before);
    }
    assert_eq!(after1.type_tag(), tag_1000);
    assert!(!after1.is_panic());
    assert_eq!(unsafe { read_string_str(after1) }, Some("tag-1000-string"));

    if was_nursery2 {
        assert_ne!(after2.as_ptr().unwrap().addr(), addr2_before);
    }
    assert_eq!(after2.type_tag(), tag_max_minus_1);
    assert!(after2.is_panic());
    assert_eq!(
        unsafe { read_string_str(after2) },
        Some("tag-max-minus-1-panic-string-exceeding-29-bytes-for-heap")
    );

    if was_nursery3 {
        assert_ne!(after3.as_ptr().unwrap().addr(), addr3_before);
    }
    assert_eq!(after3.type_tag(), tag_trunc_class);
    assert!(after3.is_panic());
    unsafe {
        let inst_after = after3.as_ptr().unwrap().cast::<InstanceObject>();
        assert_eq!(
            *inst_after.as_ref().type_tag(),
            TypeTag::from_raw(u64::from(u32::MAX) + 42)
        );
        assert_eq!(inst_after.as_ref().slots()[0].get().as_int(), Some(777));
    }
}

// ============================================================================
// 4. Uniform Post-STW Mut::entomb() on RustInstanceObject
// ============================================================================

#[test]
fn rust_instance_entomb_runs_strictly_post_stw_and_never_on_survivors() {
    struct DropCtx {
        safepoint: Arc<SafepointCoordinator>,
        drops: AtomicUsize,
        saw_stw_active: AtomicBool,
    }

    unsafe extern "C" fn check_post_stw_drop(data: *mut c_void) {
        let ctx = unsafe { &*data.cast::<DropCtx>() };
        if ctx.safepoint.is_stw_requested() {
            ctx.saw_stw_active.store(true, Ordering::SeqCst);
        }
        ctx.drops.fetch_add(1, Ordering::SeqCst);
    }

    static POST_STW_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<DropCtx>,
        drop_fn: check_post_stw_drop,
        clone_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };

    let mut mutator = Mutator::standalone(8 * 1024);
    let (arena, cls) = build_test_class_in_arena(
        "NativeHandle",
        0,
        0,
        ClassKind::RUST,
        TypeTag::from_raw(500),
        None,
    );
    unsafe { mutator.heap().register_owned_arena(arena, None) };

    let live_ctx = Box::new(DropCtx {
        safepoint: Arc::clone(mutator.safepoint()),
        drops: AtomicUsize::new(0),
        saw_stw_active: AtomicBool::new(false),
    });
    let dead_ctx = Box::new(DropCtx {
        safepoint: Arc::clone(mutator.safepoint()),
        drops: AtomicUsize::new(0),
        saw_stw_active: AtomicBool::new(false),
    });

    let live_ri = unsafe {
        let payload = RustInstanceData::new(
            (&raw const *live_ctx).cast_mut().cast::<c_void>(),
            Some(&POST_STW_VTABLE),
        );
        mutator.alloc_rust_instance(cls, payload, &[])
    };
    let r_live = mutator.push_root(unsafe { rust_instance_to_value(live_ri) });

    let _dead_ri = unsafe {
        let payload = RustInstanceData::new(
            (&raw const *dead_ctx).cast_mut().cast::<c_void>(),
            Some(&POST_STW_VTABLE),
        );
        mutator.alloc_rust_instance(cls, payload, &[])
    };

    // Collect multiple times: dead_ri drops ONCE strictly post-STW; live_ri moves and NEVER drops!
    mutator.collect(0);
    mutator.collect(0);

    assert_eq!(dead_ctx.drops.load(Ordering::SeqCst), 1);
    assert!(
        !dead_ctx.saw_stw_active.load(Ordering::SeqCst),
        "entomb() drop_fn MUST run AFTER STW resumes, never during STW!"
    );
    assert_eq!(
        live_ctx.drops.load(Ordering::SeqCst),
        0,
        "surviving RustInstanceObject must NOT be dropped while still reachable!"
    );

    // Dropping the root and collecting now drops live_ri post-STW too.
    mutator.pop_roots_to(r_live);
    mutator.collect(0);
    assert_eq!(live_ctx.drops.load(Ordering::SeqCst), 1);
    assert!(!live_ctx.saw_stw_active.load(Ordering::SeqCst));
}

// ============================================================================
// 5. ClosureObject 8B ClosureCapture Tracing (Generics + CellObjects)
// ============================================================================

#[test]
fn closure_8b_captures_trace_both_type_objects_and_cells() {
    let mut mutator = Mutator::standalone(16 * 1024);
    let (arena, _pkg, func) = build_test_function_in_arena(2, 2);
    unsafe { mutator.heap().register_owned_arena(arena, None) };

    // Allocate 2 TypeObjects in semi-space (so GC WILL relocate them!) and 2 CellObjects!
    let ty0 = mutator.alloc_type(None, RealizedTy::Int);
    let r_ty0 = mutator.push_root(val_obj(ty0));
    let ty1 = mutator.alloc_type(None, RealizedTy::String);
    let r_ty1 = mutator.push_root(val_obj(ty1));

    let s0 = mutator.alloc_string("cell-zero-payload-longer-than-29-bytes");
    let cell0 = mutator.alloc_cell(val_obj(s0));
    let r_c0 = mutator.push_root(val_obj(cell0));

    let s1 = mutator.alloc_string("cell-one-smol");
    let cell1 = mutator.alloc_cell(val_obj(s1));
    let r_c1 = mutator.push_root(val_obj(cell1));

    let ty0_cur = unsafe {
        mutator
            .get_root(r_ty0)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let ty1_cur = unsafe {
        mutator
            .get_root(r_ty1)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let c0_cur = unsafe {
        mutator
            .get_root(r_c0)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
    };
    let c1_cur = unsafe {
        mutator
            .get_root(r_c1)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
    };

    let clo = unsafe { mutator.alloc_closure(func, &[ty0_cur, ty1_cur], &[c0_cur, c1_cur]) };

    // Root ONLY the closure (drop roots to ty0, ty1, cell0, cell1)!
    // Every single capture MUST survive solely via ClosureObject tracing!
    mutator.pop_roots_to(0);
    let r_clo = mutator.push_root(val_obj(clo));

    let ty0_old = ty0_cur.addr();
    let c0_old = c0_cur.addr();
    let ty0_was_nursery = mutator.heap().in_nursery(ty0_old.as_ptr() as usize);
    let c0_was_nursery = mutator.heap().in_nursery(c0_old.as_ptr() as usize);

    mutator.collect(0);
    unsafe {
        let clo_gc1 = mutator
            .get_root(r_clo)
            .as_ptr()
            .unwrap()
            .cast::<ClosureObject>();
        let caps1 = clo_gc1.as_ref().captures();
        if ty0_was_nursery {
            assert_ne!(caps1[0].generic.addr(), ty0_old);
        }
        if c0_was_nursery {
            assert_ne!(caps1[2].cell.addr(), c0_old);
        }
    }
    mutator.collect(0);

    unsafe {
        let clo_after = mutator
            .get_root(r_clo)
            .as_ptr()
            .unwrap()
            .cast::<ClosureObject>();
        let clo_ref = clo_after.as_ref();
        assert_eq!(*clo_ref.function(), func);
        let caps = clo_ref.captures();
        assert_eq!(caps.len(), 4);

        let g0 = caps[0].generic;
        let g1 = caps[1].generic;
        let cell0_after = caps[2].cell;
        let cell1_after = caps[3].cell;

        assert_eq!(g0.as_ref().ty, RealizedTy::Int);
        assert_eq!(g1.as_ref().ty, RealizedTy::String);
        assert_eq!(
            read_string_str(cell0_after.as_ref().value.get()),
            Some("cell-zero-payload-longer-than-29-bytes")
        );
        assert_eq!(
            read_string_str(cell1_after.as_ref().value.get()),
            Some("cell-one-smol")
        );
    }
}

// ============================================================================
// 6. HostClosureObject Tracing (return_ty, throws_ty, params + handle drop)
// ============================================================================

#[test]
fn host_closure_traces_return_throws_params_and_entombs_handle() {
    let mut mutator = Mutator::standalone(16 * 1024);

    let ret_ty = mutator.alloc_type(None, RealizedTy::String);
    let r_ret = mutator.push_root(val_obj(ret_ty));
    let throws_ty = mutator.alloc_type(None, RealizedTy::Never);
    let r_throws = mutator.push_root(val_obj(throws_ty));
    let p0 = mutator.alloc_type(None, RealizedTy::Int);
    let r_p0 = mutator.push_root(val_obj(p0));
    let p1 = mutator.alloc_type(None, RealizedTy::list(RealizedTy::Bool));
    let r_p1 = mutator.push_root(val_obj(p1));

    let ret_cur = unsafe {
        mutator
            .get_root(r_ret)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let throws_cur = unsafe {
        mutator
            .get_root(r_throws)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let p0_cur = unsafe {
        mutator
            .get_root(r_p0)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let p1_cur = unsafe {
        mutator
            .get_root(r_p1)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };

    let handle = ThinArc::new(());
    let hc = mutator.alloc_host_closure(
        CalleeLayout::EMPTY,
        dummy_entry(),
        handle.clone(),
        ret_cur,
        throws_cur,
        &[p0_cur, p1_cur],
    );

    // Root ONLY the HostClosureObject — all 4 TypeObjects must be traced & relocated!
    mutator.pop_roots_to(0);
    let r_hc = mutator.push_root(val_obj(hc));

    let ret_old = ret_cur.addr();
    let throws_old = throws_cur.addr();
    let p0_old = p0_cur.addr();
    let p1_old = p1_cur.addr();
    let ret_nursery = mutator.heap().in_nursery(ret_old.as_ptr() as usize);
    let throws_nursery = mutator.heap().in_nursery(throws_old.as_ptr() as usize);
    let p0_nursery = mutator.heap().in_nursery(p0_old.as_ptr() as usize);
    let p1_nursery = mutator.heap().in_nursery(p1_old.as_ptr() as usize);

    mutator.collect(0);
    unsafe {
        let hc_gc1 = mutator
            .get_root(r_hc)
            .as_ptr()
            .unwrap()
            .cast::<HostClosureObject>()
            .as_ref();
        if ret_nursery {
            assert_ne!(hc_gc1.return_ty().addr(), ret_old);
        }
        if throws_nursery {
            assert_ne!(hc_gc1.throws_ty().addr(), throws_old);
        }
        if p0_nursery {
            assert_ne!(hc_gc1.params()[0].addr(), p0_old);
        }
        if p1_nursery {
            assert_ne!(hc_gc1.params()[1].addr(), p1_old);
        }
    }
    mutator.collect(0);

    unsafe {
        let hc_after = mutator
            .get_root(r_hc)
            .as_ptr()
            .unwrap()
            .cast::<HostClosureObject>();
        let hc_ref = hc_after.as_ref();
        assert_eq!(hc_ref.return_ty().as_ref().ty, RealizedTy::String);
        assert_eq!(hc_ref.throws_ty().as_ref().ty, RealizedTy::Never);
        let params = hc_ref.params();
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].as_ref().ty, RealizedTy::Int);
        assert_eq!(params[1].as_ref().ty, RealizedTy::list(RealizedTy::Bool));
    }

    // Drop HostClosureObject root and collect -> `handle` ThinArc refcount drops back to 1
    // (proven by `ThinArc::get_mut` succeeding!).
    mutator.pop_roots_to(0);
    mutator.collect(0);
    let mut handle = handle;
    assert!(
        ThinArc::get_mut(&mut handle).is_some(),
        "HostClosureObject must release its ThinArc<()> handle via entomb() when unreachable"
    );
}

// ============================================================================
// 7. All Remaining Heap Layouts (Array, Map, Tuple, BoundMethod, RealizedFunction, Future, BigInt)
// ============================================================================

#[test]
fn all_heap_layouts_survive_cheney_copy_and_tombstone_forwarding() {
    unsafe extern "C" fn set_flag(data: *mut c_void) {
        unsafe { &*data.cast::<AtomicBool>() }.store(true, Ordering::SeqCst);
    }
    static SET_FLAG_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<AtomicBool>,
        drop_fn: set_flag,
        clone_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };

    let mut mutator = Mutator::standalone(16 * 1024);
    let unknown_ty = mutator.sentinels().unknown_type;
    let (fn_arena, _pkg, func) = build_test_function_in_arena(1, 0);
    unsafe { mutator.heap().register_owned_arena(fn_arena, None) };
    let (cls_arena, ri_cls) = build_test_class_in_arena(
        "DropFlag",
        0,
        0,
        ClassKind::RUST,
        TypeTag::from_raw(600),
        None,
    );
    unsafe { mutator.heap().register_owned_arena(cls_arena, None) };

    // 1. Array + dead tail clearing!
    let arr = mutator.alloc_array_with_capacity(unknown_ty, 4);
    let r_arr = mutator.push_root(val_obj(arr));
    let s0 = mutator.alloc_string("arr-elem-zero-01234567890123456789");
    let r_s0 = mutator.push_root(val_obj(s0));
    let dead_tail_flag = AtomicBool::new(false);
    let dead_tail_ri = unsafe {
        let payload = RustInstanceData::new(
            (&raw const dead_tail_flag).cast_mut().cast::<c_void>(),
            Some(&SET_FLAG_VTABLE),
        );
        mutator.alloc_rust_instance(ri_cls, payload, &[])
    };
    unsafe {
        let arr_ptr = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>()
            .addr()
            .as_ptr()
            .cast::<ArrayObject>();
        let storage = (*arr_ptr).ptr;
        let data = storage.as_ref().data();
        let no_gc = mutator.no_gc();
        mutator
            .heap()
            .store_slot(no_gc, &data[0], mutator.get_root(r_s0));
        // Slot 1 is past `arr.len` -> GC must clear it to NULL and drop `dead_tail_ri`!
        mutator
            .heap()
            .store_slot(no_gc, &data[1], rust_instance_to_value(dead_tail_ri));
        mutator
            .heap()
            .publish_array_len_and_storage(no_gc, arr_ptr, 1, storage);
    }
    mutator.pop_roots_to(r_arr + 1);

    // 2. Map + MapEntries (with trailing u32 hashes) + MapIndex (cap > 8).
    let map = mutator.alloc_map_with_capacity(unknown_ty, unknown_ty, 16);
    let r_map = mutator.push_root(val_obj(map));
    let k_obj = mutator.alloc_string("map-key-01234567890123456789012345");
    let r_k = mutator.push_root(val_obj(k_obj));
    let v_obj = mutator.alloc_string("map-val-smol");
    unsafe {
        let mut map_mut = mutator
            .get_root(r_map)
            .as_ptr()
            .unwrap()
            .cast::<MapObject>()
            .as_mut();
        assert!(map_mut.index.is_some());
        let entries = map_mut.entries;
        let records = entries.as_ref().records();
        let no_gc = mutator.no_gc();
        mutator
            .heap()
            .store_slot(no_gc, &records[0].key, mutator.get_root(r_k));
        mutator
            .heap()
            .store_slot(no_gc, &records[0].value, val_obj(v_obj));
        *map_entries_hashes_ptr(entries).add(0) = 0x1234_5678;
        map_mut.len = 1;
        map_mut.used = 1;
    }
    mutator.pop_roots_to(r_map + 1);

    // 3. Shared Cell referenced by BOTH Tuple and BoundMethod (tests Tombstone forwarding identity!).
    let cell_inner = mutator.alloc_string("in-cell");
    let cell = mutator.alloc_cell(val_obj(cell_inner));
    let r_cell = mutator.push_root(val_obj(cell));

    let int_ty = mutator.heap().sentinels().int_type;
    let unknown_ty = mutator.heap().sentinels().unknown_type;
    let tup = mutator.alloc_tuple(&[
        (int_ty, Value::int(7)),
        (unknown_ty, mutator.get_root(r_cell)),
    ]);
    let r_tup = mutator.push_root(val_obj(tup));

    let dyn_ty = mutator.alloc_type(None, RealizedTy::Float);
    let r_dyn_ty = mutator.push_root(val_obj(dyn_ty));
    let dyn_ty_cur = unsafe {
        mutator
            .get_root(r_dyn_ty)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let bm = unsafe { mutator.alloc_bound_method(func, mutator.get_root(r_cell), &[dyn_ty_cur]) };
    let r_bm = mutator.push_root(val_obj(bm));

    let dyn_ty_cur2 = unsafe {
        mutator
            .get_root(r_dyn_ty)
            .as_ptr()
            .unwrap()
            .cast::<TypeObject>()
    };
    let rf = unsafe { mutator.alloc_realized_function(func, &[dyn_ty_cur2]) };
    let r_rf = mutator.push_root(val_obj(rf));

    // 4. Future (64B) with task pointer, value, and trace.
    let fake_task = 0xDEAD_BEE0u64;
    let fut = mutator.alloc_future(fake_task);
    let r_fut = mutator.push_root(val_obj(fut));
    let fut_res = mutator.alloc_string("future-result-012345678901234567890");
    let r_fres = mutator.push_root(val_obj(fut_res));
    let fut_trace = mutator.alloc_string("trace-str");
    unsafe {
        let fut_ptr = mutator
            .get_root(r_fut)
            .as_ptr()
            .unwrap()
            .cast::<FutureObject>()
            .addr()
            .as_ptr()
            .cast::<FutureObject>();
        mutator.heap().write_future_settlement(
            mutator.no_gc(),
            fut_ptr,
            mutator.get_root(r_fres),
            Some(fut_trace),
        );
    }

    // 5. BigInt.
    let bi_pos = mutator.alloc_bigint_i128(i128::from(i64::MAX) + 1);
    let r_bi_pos = mutator.push_root(val_obj(bi_pos));
    let bi_neg = mutator.alloc_bigint_i128(-1);
    let r_bi_neg = mutator.push_root(val_obj(bi_neg));

    // Collect twice!
    mutator.collect(0);
    mutator.collect(0);

    assert!(
        dead_tail_flag.load(Ordering::SeqCst),
        "dead ArrayStorage tail slot must be cleared by GC and its RustInstance entombed"
    );

    unsafe {
        // Array
        let arr_after = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>()
            .as_ref();
        assert_eq!(arr_after.len, 1);
        let data = arr_after.ptr.as_ref().data();
        assert_eq!(
            read_string_str(data[0].get_relaxed()),
            Some("arr-elem-zero-01234567890123456789")
        );
        assert!(data[1].get_relaxed().is_null());

        // Map + trailing hash
        let map_after = mutator
            .get_root(r_map)
            .as_ptr()
            .unwrap()
            .cast::<MapObject>()
            .as_ref();
        assert_eq!(map_after.len, 1);
        let recs = map_after.entries.as_ref().records();
        assert_eq!(
            read_string_str(recs[0].key.get_relaxed()),
            Some("map-key-01234567890123456789012345")
        );
        assert_eq!(
            read_string_str(recs[0].value.get_relaxed()),
            Some("map-val-smol")
        );
        assert_eq!(
            *map_entries_hashes_ptr(map_after.entries).add(0),
            0x1234_5678
        );

        // Tuple + BoundMethod share identical relocated CellObject!
        let tup_after = mutator
            .get_root(r_tup)
            .as_ptr()
            .unwrap()
            .cast::<TupleObject>()
            .as_ref();
        assert_eq!(*tup_after.len(), 2);
        assert_eq!(tup_after.data()[0].ty, int_ty);
        assert_eq!(tup_after.data()[0].value.as_int(), Some(7));
        assert_eq!(tup_after.data()[1].ty, unknown_ty);
        let cell_from_tup = tup_after.data()[1].value;

        let bm_after = mutator
            .get_root(r_bm)
            .as_ptr()
            .unwrap()
            .cast::<BoundMethodObject>()
            .as_ref();
        assert_eq!(*bm_after.function(), func);
        assert_eq!(
            cell_from_tup.as_ptr(),
            bm_after.receiver().as_ptr(),
            "TombstoneObject forwarding must preserve shared pointer identity"
        );
        assert_eq!(bm_after.type_args()[0].as_ref().ty, RealizedTy::Float);

        // RealizedFunction shares the same relocated TypeObject!
        let rf_after = mutator
            .get_root(r_rf)
            .as_ptr()
            .unwrap()
            .cast::<RealizedFunctionObject>()
            .as_ref();
        assert_eq!(rf_after.type_args()[0], bm_after.type_args()[0]);

        // Future
        let fut_after = mutator
            .get_root(r_fut)
            .as_ptr()
            .unwrap()
            .cast::<FutureObject>()
            .as_ref();
        assert_eq!(fut_after.task.load(Ordering::Relaxed), fake_task);
        assert_eq!(
            read_string_str(fut_after.value.get_relaxed()),
            Some("future-result-012345678901234567890")
        );
        assert_eq!(
            read_string_object_str(fut_after.trace.unwrap()),
            Some("trace-str")
        );

        // BigInt
        let bi_pos_after = mutator
            .get_root(r_bi_pos)
            .as_ptr()
            .unwrap()
            .cast::<BigIntObject>()
            .as_ref();
        assert_eq!(bi_pos_after.limbs(), &[1u64 << 63, 0]);
        let bi_neg_after = mutator
            .get_root(r_bi_neg)
            .as_ptr()
            .unwrap()
            .cast::<BigIntObject>()
            .as_ref();
        assert_eq!(bi_neg_after.limbs(), &[u64::MAX]);
    }
}

// ============================================================================
// 8. Cleanup-Instance Revival via ClassObject::cleanup: Option<u32>
// ============================================================================

#[test]
fn cleanup_instances_revived_before_entomb_and_rooted_across_nested_gc() {
    static OWNED_DROPPED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static NOTIFY_COUNT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn rust_drop(data: *mut c_void) {
        let flag = unsafe { &*data.cast::<AtomicBool>() };
        flag.store(true, Ordering::SeqCst);
        OWNED_DROPPED_COUNT.fetch_add(1, Ordering::SeqCst);
    }
    static RUST_DROP_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<AtomicBool>,
        drop_fn: rust_drop,
        clone_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };

    fn on_enqueued(ctx: *const c_void) {
        assert!(!ctx.is_null());
        let counter = unsafe { &*ctx.cast::<AtomicUsize>() };
        counter.fetch_add(1, Ordering::SeqCst);
    }

    fn verify_fields(inst: ThinPtr<InstanceObject>) {
        unsafe {
            let inst_ref = inst.as_ref();
            assert_eq!(inst_ref.header().layout, ObjectLayout::Instance);
            let slots = inst_ref.slots();
            let str_val = slots[0].get_relaxed();
            let owned_val = slots[1].get_relaxed();
            let bytes_val = slots[2].get_relaxed();

            assert_eq!(
                read_string_str(str_val),
                Some("shared-live-string-longer-than-29-bytes")
            );

            let ri = owned_val.as_ptr().unwrap().cast::<RustInstanceObject>();
            assert_eq!(ri.as_ref().header().layout, ObjectLayout::RustInstance);
            let dropped_flag = &*ri.as_ref().payload().data().cast::<AtomicBool>();
            assert!(
                !dropped_flag.load(Ordering::SeqCst),
                "RustInstanceObject referenced by queued finalizer must NOT be entombed before cleanup!"
            );

            let b_obj = bytes_val.as_ptr().unwrap().cast::<BytesObject>();
            let leased = b_obj.as_ref().clone_arc().unwrap();
            assert_eq!(&*leased, b"cleanup-bytes-payload");
        }
    }

    OWNED_DROPPED_COUNT.store(0, Ordering::SeqCst);
    NOTIFY_COUNT.store(0, Ordering::SeqCst);

    let mut mutator = Mutator::standalone(16 * 1024);
    let notify_ctx = (&raw const NOTIFY_COUNT).cast::<c_void>();
    unsafe {
        mutator
            .safepoint()
            .set_on_finalizers_enqueued(Some((on_enqueued, notify_ctx)));
    }

    let (cls_arena, cleanup_class) = build_test_class_in_arena(
        "CleanupResource",
        0,
        3,
        ClassKind::empty(),
        TypeTag::from_raw(700),
        Some(0),
    );
    let (ri_arena, ri_class) = build_test_class_in_arena(
        "OwnedFlag",
        0,
        0,
        ClassKind::RUST,
        TypeTag::from_raw(701),
        None,
    );
    unsafe {
        mutator.heap().register_owned_arena(cls_arena, None);
        mutator.heap().register_owned_arena(ri_arena, None);
    }

    let flags = [AtomicBool::new(false), AtomicBool::new(false)];
    let shared_str = mutator.alloc_string("shared-live-string-longer-than-29-bytes");
    let r_shared = mutator.push_root(val_obj(shared_str));

    let mark_before_pair = mutator.root_mark();
    for flag in &flags {
        let owned = unsafe {
            let payload = RustInstanceData::new(
                (&raw const *flag).cast_mut().cast::<c_void>(),
                Some(&RUST_DROP_VTABLE),
            );
            mutator.alloc_rust_instance(ri_class, payload, &[])
        };
        let r_owned = mutator.push_root(unsafe { rust_instance_to_value(owned) });
        let bytes = mutator.alloc_bytes(b"cleanup-bytes-payload");
        let cur_str = mutator.get_root(r_shared);
        let cur_owned = mutator.get_root(r_owned);
        let inst = unsafe {
            mutator.alloc_instance(cleanup_class, &[], &[cur_str, cur_owned, val_obj(bytes)])
        };
        let inst_val = unsafe { instance_to_value(inst) };
        mutator.pop_roots_to(r_owned);
        mutator.push_root(inst_val);
    }

    // Drop roots to both cleanup instances simultaneously, then run GC!
    // GC enqueues both onto `heap.finalizer_queue` and fires `on_enqueued` once.
    mutator.pop_roots_to(mark_before_pair);
    let report = mutator.collect(0);
    assert_eq!(report.stats.revived_cleanup_count, 2);
    assert_eq!(NOTIFY_COUNT.load(Ordering::SeqCst), 1);
    assert_eq!(mutator.heap().finalizer_queue().enqueued_epoch(), 2);
    assert_eq!(mutator.heap().finalizer_queue().len(), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 0);

    // Pop the first queued finalizer, verify its fields, then trigger another GC
    // while the second finalizer stays rooted inside `heap.finalizer_queue`!
    let first = mutator.heap().finalizer_queue().pop().expect("first item");
    assert_eq!(first.cleanup_method_index, 0);
    assert_eq!(first.epoch, 1);
    verify_fields(first.instance);
    mutator.heap().finalizer_queue().mark_completed(first.epoch);

    // First instance is now unreachable -> reclaimed; second stays rooted in FinalizerQueue!
    let report2 = mutator.collect(0);
    assert_eq!(report2.stats.revived_cleanup_count, 0);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 1);
    assert_eq!(mutator.heap().finalizer_queue().len(), 1);

    // Pop the second queued finalizer after GC relocation and verify all fields remain valid!
    let second = mutator.heap().finalizer_queue().pop().expect("second item");
    assert_eq!(second.cleanup_method_index, 0);
    assert_eq!(second.epoch, 2);
    verify_fields(second.instance);
    mutator
        .heap()
        .finalizer_queue()
        .mark_completed(second.epoch);

    // Next GC reclaims the second finalized instance without re-queuing either!
    mutator.collect(0);
    assert!(mutator.heap().finalizer_queue().is_empty());
    assert_eq!(mutator.heap().finalizer_queue().completed_epoch(), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 2);
    assert!(flags[0].load(Ordering::SeqCst));
    assert!(flags[1].load(Ordering::SeqCst));
    mutator.safepoint().clear_on_finalizers_enqueued(notify_ctx);
}

// ============================================================================
// 9. PackageArena Builder + Registration + Root Scanning + Release on Heap::drop
// ============================================================================

#[test]
fn package_arena_global_consts_are_gc_roots_and_owned_arena_releases_on_heap_drop() {
    struct ArenaDropCounter(Arc<AtomicUsize>);
    impl Drop for ArenaDropCounter {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let arena_drops = Arc::new(AtomicUsize::new(0));

    {
        let mut mutator = Mutator::standalone(8 * 1024);
        let unknown_ty = mutator.sentinels().unknown_type;

        // Allocate semi-space objects that will ONLY be rooted via `PackageObject.global_consts`!
        let s = mutator.alloc_string("arena-rooted-global-string-over-29-bytes");
        let r_s = mutator.push_root(val_obj(s));
        let arr = mutator.alloc_array(unknown_ty, &[Value::int(11), mutator.get_root(r_s)]);
        let s_val = mutator.get_root(r_s);
        let arr_val = val_obj(arr);

        // Build a `PackageArena` with `PackageObject.global_consts` holding `s_val` and `arr_val`,
        // plus an `ArenaDrop::list` sentinel to verify `Heap::drop` releases the arena!
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_slice::<ArenaDropCounter>(2);
        sizer.alloc_slice::<MapEntry<LocalName, Value>>(2);
        sizer.alloc_value::<PackageObject>();
        let mut builder = PackageArenaBuilder::new(sizer.capacity());
        let arena_ptr = builder.arena_ptr();

        let _sentinels =
            builder.write_slice((0..2).map(|_| ArenaDropCounter(Arc::clone(&arena_drops))));
        let global_consts = builder.write_map(
            [
                (
                    LocalName {
                        name: SharedStr::from("G_STR"),
                        namespace: SharedStr::from(""),
                    },
                    s_val,
                ),
                (
                    LocalName {
                        name: SharedStr::from("G_ARR"),
                        namespace: SharedStr::from(""),
                    },
                    arr_val,
                ),
            ]
            .into_iter(),
        );
        let pkg = builder.write_object(PackageObject::new(
            PackageKind::Ordinary,
            SharedStr::from("rooted_pkg"),
            SharedStr::from("1.0.0"),
            arena_ptr,
            ArenaList::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            ArenaMap::empty(),
            global_consts,
            ArenaMap::empty(),
            ArenaOption::None,
            ArenaOption::None,
        ));
        let arena = builder.finish();
        unsafe { mutator.heap().register_owned_arena(arena, Some(pkg)) };
        assert_eq!(mutator.heap().arena_count(), 1);

        // Drop ALL mutator roots — ONLY `PackageObject.global_consts` keeps them alive!
        mutator.pop_roots_to(0);

        let old_s_addr = s_val.as_ptr().unwrap().addr();
        let old_arr_addr = arr_val.as_ptr().unwrap().addr();
        let s_nursery = mutator.heap().in_nursery(old_s_addr.as_ptr() as usize);
        let arr_nursery = mutator.heap().in_nursery(old_arr_addr.as_ptr() as usize);

        // First GC promotes Nursery objects into Old-Gen and updates
        // `PackageObject.global_consts` in-place!
        mutator.collect(0);
        unsafe {
            let arena_ref = arena.as_ref().get();
            let pkg_ref = pkg.as_ref();
            let entries = pkg_ref.global_consts.entries(arena_ref).unwrap();
            if s_nursery {
                assert_ne!(entries[0].value.as_ptr().unwrap().addr(), old_s_addr);
            }
            if arr_nursery {
                assert_ne!(entries[1].value.as_ptr().unwrap().addr(), old_arr_addr);
            }
        }

        // Second GC flips back (reusing spare) and keeps both intact!
        mutator.collect(0);

        unsafe {
            let arena_ref = arena.as_ref().get();
            let pkg_ref = pkg.as_ref();
            let entries = pkg_ref.global_consts.entries(arena_ref).unwrap();
            assert_eq!(entries.len(), 2);

            let new_s_val = entries[0].value;
            let new_arr_val = entries[1].value;
            assert_eq!(
                read_string_str(new_s_val),
                Some("arena-rooted-global-string-over-29-bytes")
            );

            let arr_after = new_arr_val.as_ptr().unwrap().cast::<ArrayObject>().as_ref();
            assert_eq!(arr_after.len, 2);
            let data = arr_after.ptr.as_ref().data();
            assert_eq!(data[0].get_relaxed().as_int(), Some(11));
            assert_eq!(data[1].get_relaxed().as_ptr(), new_s_val.as_ptr());
        }

        assert_eq!(arena_drops.load(Ordering::SeqCst), 0);
    }

    // `Heap::drop` must have released the owned `PackageArena`!
    assert_eq!(arena_drops.load(Ordering::SeqCst), 2);
}

// ============================================================================
// 10. StackMaps & ExtraRootVisitorFn
// ============================================================================

#[test]
fn stack_maps_roundtrip_and_extra_root_visitor() {
    struct ExternalSlot(Value);
    unsafe fn visit_slot(ctx: *const c_void, visitor: &mut dyn RootVisitor) {
        let slot = ctx.cast_mut().cast::<ExternalSlot>();
        unsafe { visitor.visit_value(&raw mut (*slot).0, false) };
    }

    let encoded = StackMaps::encode(&[
        (0x1000, &[(0x20, &[8, 25]), (0x40, &[16])]),
        (0x2000, &[(0x10, &[0])]),
    ]);
    let maps = unsafe { StackMaps::decode(encoded.as_ptr()) };
    assert_eq!(maps.site_count(), 3);
    assert_eq!(maps.slots(0x1020), Some(&[8, 25][..]));
    assert_eq!(maps.slots(0x1040), Some(&[16][..]));
    assert_eq!(maps.slots(0x2010), Some(&[0][..]));
    assert_eq!(maps.slots(0x9999), None);

    // ExtraRootVisitorFn relocates an external root Value slot!
    let mut mutator = Mutator::standalone(8 * 1024);
    let s = mutator.alloc_string("extra-visitor-rooted-string-over-29-bytes");
    let ext = ExternalSlot(val_obj(s));
    let old_addr = ext.0.as_ptr().unwrap().addr();
    let old_nursery = mutator.heap().in_nursery(old_addr.as_ptr() as usize);

    unsafe {
        mutator
            .safepoint()
            .set_extra_root_visitor(Some((visit_slot, (&raw const ext).cast::<c_void>())));
    }
    mutator.collect(0);
    mutator.safepoint().clear_extra_root_visitors();

    if old_nursery {
        assert_ne!(ext.0.as_ptr().unwrap().addr(), old_addr);
    }
    assert_eq!(
        unsafe { read_string_str(ext.0) },
        Some("extra-visitor-rooted-string-over-29-bytes")
    );
}

// ============================================================================
// 11. Multi-Threaded STW Safepoint Stress & Tight-Loop Responsiveness
// ============================================================================

static HOOK_CALLS: AtomicUsize = AtomicUsize::new(0);
static HOOK_LAST_LIVE: AtomicUsize = AtomicUsize::new(0);

fn record_gc_complete(start_ticks: u64, end_ticks: u64, stats: GcStats) {
    assert!(end_ticks >= start_ticks);
    assert!(stats.collections > 0);
    assert!(stats.heap_size > 0);
    // The timing fields: requested at `start_ticks`, resumed at `end_ticks`.
    assert_eq!(stats.start_ns, start_ticks);
    assert_eq!(stats.stw_ns, end_ticks - start_ticks);
    assert!(stats.ttsp_ns <= stats.stw_ns);
    assert!(stats.pause_ns <= stats.stw_ns);
    assert!(stats.phase_ns.iter().sum::<u64>() <= stats.pause_ns);
    HOOK_LAST_LIVE.store(stats.live_bytes, Ordering::SeqCst);
    HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn eight_thread_concurrent_tlab_and_stw_gc_stress() {
    const THREADS: usize = 8;
    let heap = Arc::new(Heap::with_initial_size(128 * 1024));
    let safepoint = Arc::new(SafepointCoordinator::new());
    let stress = heap.is_stress_gc();
    let iters = if stress { 25 } else { 1_500 };

    let before_hooks = HOOK_CALLS.load(Ordering::SeqCst);
    safepoint.set_on_gc_complete(Some(record_gc_complete));

    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::with_capacity(THREADS);

    for tid in 0..THREADS {
        let h = Arc::clone(&heap);
        let sp = Arc::clone(&safepoint);
        let bar = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut mutator = Mutator::new(h, sp);
            mutator.in_native(|| {
                bar.wait();
            });

            let mut rooted = Vec::with_capacity(32);
            for i in 0..iters {
                let text = if i % 2 == 0 {
                    format!("w-{tid}-{i:05}")
                } else {
                    format!("worker-long-string-{tid}-iter-{i:05}-padding")
                };
                let obj = mutator.alloc_string(&text);
                let val = val_obj(obj);
                if i % 17 == 0 {
                    if rooted.len() == 16 {
                        mutator.pop_roots_to(0);
                        rooted.clear();
                    }
                    let slot = mutator.push_root(val);
                    rooted.push((slot, text));
                }
                if i % 50 == 0 {
                    let _oversized = mutator.alloc_array_storage(1300);
                }
                if i % 10 == 0 {
                    for &(slot, ref expected) in &rooted {
                        let v = mutator.get_root(slot);
                        let got = unsafe { read_string_str(v) }.unwrap();
                        assert_eq!(got, expected.as_str());
                    }
                }
            }
            mutator.in_native(|| {
                thread::sleep(Duration::from_millis(2));
            });
            mutator.in_idle(|| {
                thread::sleep(Duration::from_millis(2));
            });
        }));
    }

    for h in handles {
        h.join().expect("mutator thread must not panic");
    }

    assert!(
        heap.collections() >= 1,
        "expected concurrent allocations to trigger Stop-The-World GCs"
    );
    assert!(
        HOOK_CALLS.load(Ordering::SeqCst) > before_hooks,
        "expected on_gc_complete hook to fire after STW resumes"
    );
}

#[test]
fn stw_safepoint_responsiveness_against_tight_call_free_loop() {
    let heap = Arc::new(Heap::with_initial_size(64 * 1024));
    let safepoint = Arc::new(SafepointCoordinator::new());
    let done = Arc::new(AtomicBool::new(false));
    let started = Arc::new(Barrier::new(2));
    let loop_polls = Arc::new(AtomicUsize::new(0));
    let loop_iters = Arc::new(AtomicUsize::new(0));

    let h_spinner = Arc::clone(&heap);
    let sp_spinner = Arc::clone(&safepoint);
    let done_spinner = Arc::clone(&done);
    let started_spinner = Arc::clone(&started);
    let polls_spinner = Arc::clone(&loop_polls);
    let iters_spinner = Arc::clone(&loop_iters);

    let spinner = thread::spawn(move || {
        let mut mutator = Mutator::new(h_spinner, sp_spinner);
        let pinned = mutator.alloc_string("spinner-live-root");
        let r_pinned = mutator.push_root(val_obj(pinned));
        mutator.in_native(|| {
            started_spinner.wait();
        });

        while !done_spinner.load(Ordering::Relaxed) {
            iters_spinner.fetch_add(1, Ordering::Relaxed);
            #[allow(clippy::cast_possible_wrap)]
            let flag_signed = mutator.stack_limit().load(Ordering::Relaxed) as isize;
            if flag_signed < 0 {
                polls_spinner.fetch_add(1, Ordering::Relaxed);
                mutator.poll_safepoint();
            }
        }

        let v = mutator.get_root(r_pinned);
        assert_eq!(unsafe { read_string_str(v) }, Some("spinner-live-root"));
    });

    let mut gc_mutator = Mutator::new(Arc::clone(&heap), Arc::clone(&safepoint));
    gc_mutator.in_native(|| {
        started.wait();
    });

    let start_time = Instant::now();
    for _ in 0..50 {
        let prev_iters = loop_iters.load(Ordering::Relaxed);
        while loop_iters.load(Ordering::Relaxed) == prev_iters {
            std::hint::spin_loop();
        }
        gc_mutator.collect(0);
    }
    let elapsed = start_time.elapsed();
    done.store(true, Ordering::Relaxed);
    gc_mutator.in_native(|| {
        spinner.join().expect("spinner thread must not panic");
    });

    assert!(heap.collections() >= 50, "expected >= 50 STW collections");
    assert!(
        loop_polls.load(Ordering::Relaxed) >= 50,
        "expected spinner backedge poll to trap on every STW poison"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "50 STW safepoints against tight loop took too long: {elapsed:?}"
    );
}

#[test]
fn in_native_and_idle_mutators_are_pinned_without_blocking_stw() {
    let heap = Arc::new(Heap::with_initial_size(16 * 1024));
    let safepoint = Arc::new(SafepointCoordinator::new());

    let entered = Arc::new(Barrier::new(3));
    let release = Arc::new(Barrier::new(3));

    let h1 = Arc::clone(&heap);
    let sp1 = Arc::clone(&safepoint);
    let e1 = Arc::clone(&entered);
    let rel1 = Arc::clone(&release);
    let t_native = thread::spawn(move || {
        let mut m = Mutator::new(h1, sp1);
        let s = m.alloc_string("native-pinned-root-string-longer-than-29-bytes");
        let r = m.push_root(val_obj(s));
        m.in_native(|| {
            e1.wait();
            rel1.wait();
        });
        assert_eq!(
            unsafe { read_string_str(m.get_root(r)) },
            Some("native-pinned-root-string-longer-than-29-bytes")
        );
    });

    let h2 = Arc::clone(&heap);
    let sp2 = Arc::clone(&safepoint);
    let e2 = Arc::clone(&entered);
    let rel2 = Arc::clone(&release);
    let t_idle = thread::spawn(move || {
        let mut m = Mutator::new(h2, sp2);
        let s = m.alloc_string("idle-pinned-root-string");
        let r = m.push_root(val_obj(s));
        m.in_idle(|| {
            e2.wait();
            rel2.wait();
        });
        assert_eq!(
            unsafe { read_string_str(m.get_root(r)) },
            Some("idle-pinned-root-string")
        );
    });

    let mut gc_m = Mutator::new(Arc::clone(&heap), Arc::clone(&safepoint));
    gc_m.in_native(|| {
        entered.wait();
    });

    // Both peers are blocked on `release` inside `IN_NATIVE` / `IDLE`!
    // STW GC MUST complete immediately by pinning them with `STW_HOLD` without waiting!
    let before = heap.collections();
    for _ in 0..10 {
        gc_m.collect(0);
    }
    assert_eq!(heap.collections(), before + 10);

    gc_m.in_native(|| {
        release.wait();
        t_native.join().unwrap();
        t_idle.join().unwrap();
    });
}

// ============================================================================
// 12. GenImmix, LOS, Conditional Card Table, Proofs, Defrag & Generic STW
// ============================================================================

#[test]
fn gen_immix_age_mark_promotion_and_noscan_pool() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);

    let cell = mutator.alloc_cell(Value::int(42));
    let r_cell = mutator.push_root(val_obj(cell));
    let bi = mutator.alloc_bigint_i128(123_456_789_012_345_678_901);
    let r_bi = mutator.push_root(val_obj(bi));

    let cell_addr0 = mutator.get_root(r_cell).as_ptr().unwrap().addr().as_ptr() as usize;
    let bi_addr0 = mutator.get_root(r_bi).as_ptr().unwrap().addr().as_ptr() as usize;
    assert!(mutator.heap().in_nursery(cell_addr0));
    assert!(mutator.heap().in_nursery(bi_addr0));

    // 1st Minor GC: objects younger than `age_mark` stay in Nursery (copied to next slot).
    let rep1 = mutator.collect_minor(0);
    assert!(!rep1.stats.is_major);
    assert_eq!(rep1.stats.minor_collections, 1);
    assert_eq!(rep1.stats.major_collections, 0);
    assert_eq!(rep1.stats.promoted_bytes, 0);

    let cell_addr1 = mutator.get_root(r_cell).as_ptr().unwrap().addr().as_ptr() as usize;
    let bi_addr1 = mutator.get_root(r_bi).as_ptr().unwrap().addr().as_ptr() as usize;
    assert_ne!(cell_addr1, cell_addr0);
    assert!(mutator.heap().in_nursery(cell_addr1));
    assert!(mutator.heap().in_nursery(bi_addr1));

    // 2nd Minor GC: survivors below `age_mark` promote into Old-Gen Immix!
    let rep2 = mutator.collect_minor(0);
    assert!(!rep2.stats.is_major);
    assert!(rep2.stats.promoted_bytes >= 64);
    assert!(rep2.stats.old_live_bytes >= 64);

    let cell_addr2 = mutator.get_root(r_cell).as_ptr().unwrap().addr().as_ptr() as usize;
    let bi_addr2 = mutator.get_root(r_bi).as_ptr().unwrap().addr().as_ptr() as usize;
    assert!(mutator.heap().in_old(cell_addr2));
    assert!(mutator.heap().in_old(bi_addr2));
    // Scan object (Cell) and noscan object (BigInt) live in distinct 32 KiB Immix blocks!
    assert_ne!(cell_addr2 >> 15, bi_addr2 >> 15);
    unsafe {
        let cell_ref = mutator
            .get_root(r_cell)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
            .as_ref();
        assert_eq!(cell_ref.value.get_relaxed().as_int(), Some(42));
    }
}

/// Parallel Minor collections resume their labs' partly filled blocks, so a
/// long run of small promotions does not take fresh Old-Gen blocks each time.
#[test]
fn parallel_minor_promotions_reuse_lab_blocks() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);
    mutator.heap().set_gc_threads(4);
    mutator.heap().set_par_always(true);

    let mut committed = Vec::new();
    for i in 0..200 {
        let cell = mutator.alloc_cell(Value::int(i));
        mutator.push_root(val_obj(cell));
        let bi = mutator.alloc_bigint_i128(i128::from(i) << 70);
        mutator.push_root(val_obj(bi));
        mutator.collect_minor(0);
        let rep = mutator.collect_minor(0);
        assert!(!rep.stats.is_major);
        committed.push(rep.stats.old_committed_bytes);
    }
    // 200 cells and bigints fit in a few blocks; a fresh block per collection
    // would commit hundreds.
    let blocks = committed.last().unwrap() / (32 * 1024);
    assert!(
        blocks <= 16,
        "old gen grew to {blocks} blocks: {committed:?}"
    );
}

/// Serial and parallel Minor collections can follow each other: the serial
/// one leaves the parallel labs' partly filled blocks alone.
#[test]
fn serial_and_parallel_minors_alternate() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);
    mutator.heap().set_gc_threads(4);

    let mut roots = Vec::new();
    for i in 0..200 {
        // Off, it stays serial: it copies far fewer objects than the handoff point.
        mutator.heap().set_par_always(i % 2 == 0);
        let cell = mutator.alloc_cell(Value::int(i));
        roots.push(mutator.push_root(val_obj(cell)));
        let bi = mutator.alloc_bigint_i128(i128::from(i) << 70);
        mutator.push_root(val_obj(bi));
        let rep = mutator.collect_minor(0);
        assert!(!rep.stats.is_major);
    }
    mutator.collect_major(0);
    for (i, r) in roots.into_iter().enumerate() {
        let cell = unsafe {
            mutator
                .get_root(r)
                .as_ptr()
                .unwrap()
                .cast::<CellObject>()
                .as_ref()
        };
        assert_eq!(
            cell.value.get_relaxed().as_int(),
            Some(i64::try_from(i).unwrap())
        );
    }
}

/// Pushes a tree of arrays whose leaves hold `first..first + 2^depth` as a root.
fn build_wide_tree(m: &mut Mutator, depth: u32, first: i64) -> usize {
    let ty = m.sentinels().unknown_type;
    if depth == 0 {
        let leaf = m.alloc_array(ty, &[Value::int(first)]);
        return m.push_root(val_obj(leaf));
    }
    let l = build_wide_tree(m, depth - 1, first);
    let r = build_wide_tree(m, depth - 1, first + (1 << (depth - 1)));
    let node = m.alloc_array(ty, &[m.get_root(l), m.get_root(r)]);
    m.pop_roots_to(l);
    m.push_root(val_obj(node))
}

/// Sum of a [`build_wide_tree`] tree's leaves, checking its shape.
fn wide_tree_sum(v: Value, depth: u32) -> i64 {
    let arr = unsafe { v.as_ptr().unwrap().cast::<ArrayObject>().as_ref() };
    let data = unsafe { arr.ptr.as_ref() }.data();
    if depth == 0 {
        assert_eq!(arr.len, 1);
        return data[0].get_relaxed().as_int().unwrap();
    }
    assert_eq!(arr.len, 2);
    wide_tree_sum(data[0].get_relaxed(), depth - 1)
        + wide_tree_sum(data[1].get_relaxed(), depth - 1)
}

/// A parallel Minor collection of a wide graph, big enough for workers to
/// share their to-space work, keeps every object.
#[test]
fn parallel_minor_copies_a_wide_tree() {
    const DEPTH: u32 = 14;
    let mut mutator = Mutator::standalone(1024 * 1024);
    mutator.heap().set_stress_gc(false);
    mutator.heap().set_gc_threads(4);
    mutator.heap().set_par_always(true);
    let root = build_wide_tree(&mut mutator, DEPTH, 0);
    let n = 1i64 << DEPTH;
    for _ in 0..3 {
        assert!(!mutator.collect_minor(0).stats.is_major);
        assert_eq!(
            wide_tree_sum(mutator.get_root(root), DEPTH),
            n * (n - 1) / 2
        );
    }
    mutator.collect_major(0);
    assert_eq!(
        wide_tree_sum(mutator.get_root(root), DEPTH),
        n * (n - 1) / 2
    );
}

/// Minor collections of a 1 MiB large-object array whose every slot holds a
/// young cell: returns each collection's dirty cards scanned, after checking
/// every slot's value.
fn minors_of_a_large_array(threads: usize) -> Vec<usize> {
    const SLOTS: usize = 64 * 1024;
    let mut mutator = Mutator::standalone(4 * 1024 * 1024);
    mutator.heap().set_stress_gc(false);
    mutator.heap().set_gc_threads(threads);
    mutator.heap().set_par_always(threads > 1);
    let ty = mutator.sentinels().unknown_type;
    let arr = mutator.alloc_array_with_capacity(ty, SLOTS);
    let r_arr = mutator.push_root(val_obj(arr));
    let st = unsafe {
        let arr_ptr = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .addr()
            .as_ptr()
            .cast::<ArrayObject>();
        let st = (*arr_ptr).ptr;
        mutator
            .heap()
            .publish_array_len_and_storage(mutator.no_gc(), arr_ptr, SLOTS, st);
        st
    };
    assert!(
        mutator
            .heap()
            .in_large_object_space(st.addr().as_ptr() as usize)
    );
    mutator.collect_major(0);
    // Large objects never move, so `st` stays valid.
    for i in 0..SLOTS {
        let cell = mutator.alloc_cell(Value::int(i64::try_from(i).unwrap()));
        let data = unsafe { st.as_ref() }.data();
        mutator
            .heap()
            .store_slot(mutator.no_gc(), &data[i], val_obj(cell));
    }
    let mut cards = Vec::new();
    // Copied, promoted, then nothing young is left.
    for _ in 0..3 {
        let rep = mutator.collect_minor(0);
        assert!(!rep.stats.is_major);
        cards.push(rep.stats.dirty_cards_scanned);
        let data = unsafe { st.as_ref() }.data();
        for (i, slot) in data.iter().enumerate() {
            let cell = unsafe {
                slot.get_relaxed()
                    .as_ptr()
                    .unwrap()
                    .cast::<CellObject>()
                    .as_ref()
            };
            assert_eq!(
                cell.value.get_relaxed().as_int(),
                Some(i64::try_from(i).unwrap())
            );
        }
    }
    cards
}

/// A parallel Minor collection splits a large object's dirty cards between
/// workers without losing or scanning any card twice: it scans the same cards
/// as the serial one.
#[test]
fn parallel_minor_splits_a_large_objects_cards() {
    let serial = minors_of_a_large_array(0);
    // 1 MiB of slots is 2048 cards: more than one claim's worth.
    assert!(serial[0] >= 2048, "{serial:?}");
    assert_eq!(serial[2], 0, "{serial:?}");
    assert_eq!(minors_of_a_large_array(4), serial);
}

/// A Minor collection of a tree, as the serial collector, the parallel one
/// from its roots (`par_always`), and the serial one handing off to the pool
/// part way: the same survivors, counted the same; threads used per collection.
fn minors_of_a_tree(depth: u32, mode: &str) -> (Vec<usize>, Vec<usize>, usize) {
    // Room for the whole tree, so no collection runs while building it.
    let mut mutator = Mutator::standalone(16 * 1024 * 1024);
    mutator.heap().set_stress_gc(false);
    mutator
        .heap()
        .set_gc_threads(if mode == "serial" { 0 } else { 4 });
    mutator.heap().set_par_always(mode == "par_always");
    let root = build_wide_tree(&mut mutator, depth, 0);
    let (counts, threads) = (0..4)
        .map(|_| {
            let st = mutator.collect_minor(0).stats;
            assert!(!st.is_major);
            (st.survivor_objects, st.gc_threads_used)
        })
        .unzip();
    let n = 1i64 << depth;
    assert_eq!(
        wide_tree_sum(mutator.get_root(root), depth),
        n * (n - 1) / 2
    );
    (counts, threads, mutator.heap().gc_threads())
}

/// Serial, parallel and handed-off Minor collections count the same survivor
/// objects. A big collection hands off; the one after a big one starts in
/// parallel (the second, which promotes the aged tree, and the third, which
/// finds nothing young); the one after a small one is serial again. The
/// thread count follows the expected work: one thread per 20K objects, at
/// least 2 (the handoff expects the 40K copied so far, the next ones the
/// last collection's 65K).
#[test]
fn minors_hand_off_big_collections_to_the_pool() {
    const DEPTH: u32 = 14; // 2 * (2^15 - 1) objects: above the handoff point (40K)
    // Every array and its storage: copied, then promoted, then nothing young left.
    let objects = 2 * ((1 << (DEPTH + 1)) - 1);
    let (serial, serial_threads, _) = minors_of_a_tree(DEPTH, "serial");
    assert_eq!(serial, [objects, objects, 0, 0]);
    assert_eq!(serial_threads, [0, 0, 0, 0]);
    let (par, par_threads, n) = minors_of_a_tree(DEPTH, "par_always");
    assert_eq!(par, serial);
    assert_eq!(par_threads, [n, n, n, n]);
    let (handoff, handoff_threads, n) = minors_of_a_tree(DEPTH, "handoff");
    assert_eq!(handoff, serial);
    if n >= 2 {
        let sized = |objs: usize| (objs / 20_480).clamp(2, n);
        let next = sized(objects);
        assert_eq!(handoff_threads, [sized(40 * 1024), next, next, 0]);
    }
    let (_, small_threads, _) = minors_of_a_tree(8, "handoff");
    assert_eq!(small_threads, [0, 0, 0, 0]);
}

#[test]
fn gen_immix_old_to_young_card_barrier_and_card_cleanup() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);

    // Promote a CellObject into Old-Gen Immix.
    let cell = mutator.alloc_cell(Value::NULL);
    let r_cell = mutator.push_root(val_obj(cell));
    let maj = mutator.collect_major(0);
    assert!(maj.stats.is_major);
    let old_cell_addr = mutator.get_root(r_cell).as_ptr().unwrap().addr().as_ptr() as usize;
    assert!(mutator.heap().in_old(old_cell_addr));

    // Allocate a fresh Young SmallString and store it in the Old-Gen Cell via proof-gated `store_slot`.
    let young_str = mutator.alloc_string("young-in-old-cell");
    let young_addr0 = young_str.addr().as_ptr() as usize;
    assert!(mutator.heap().in_nursery(young_addr0));

    unsafe {
        let cell_ref = mutator
            .get_root(r_cell)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
            .as_ref();
        mutator
            .heap()
            .store_slot(mutator.no_gc(), &cell_ref.value, val_obj(young_str));
    }

    // Minor GC #1: dirty card keeps `young_str` alive, copies it to next Nursery slot,
    // updates `old_cell.value`, and keeps card dirty because target is still Young!
    let rep1 = mutator.collect_minor(0);
    assert!(rep1.stats.dirty_cards_scanned >= 1);
    let str_after1 = unsafe {
        mutator
            .get_root(r_cell)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
            .as_ref()
            .value
            .get_relaxed()
    };
    let young_addr1 = str_after1.as_ptr().unwrap().addr().as_ptr() as usize;
    assert_ne!(young_addr1, young_addr0);
    assert!(mutator.heap().in_nursery(young_addr1));
    assert_eq!(
        unsafe { read_string_str(str_after1) },
        Some("young-in-old-cell")
    );

    // Minor GC #2: `young_str` is promoted to Old-Gen; card becomes clean!
    let rep2 = mutator.collect_minor(0);
    assert!(rep2.stats.dirty_cards_scanned >= 1);
    let str_after2 = unsafe {
        mutator
            .get_root(r_cell)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
            .as_ref()
            .value
            .get_relaxed()
    };
    assert!(
        mutator
            .heap()
            .in_old(str_after2.as_ptr().unwrap().addr().as_ptr() as usize)
    );
    assert_eq!(
        unsafe { read_string_str(str_after2) },
        Some("young-in-old-cell")
    );

    // Minor GC #3: zero dirty cards should remain!
    let rep3 = mutator.collect_minor(0);
    assert_eq!(rep3.stats.dirty_cards_scanned, 0);

    // Proof-gated `store_immediate` writes NULL with zero card dirtying!
    unsafe {
        let cell_ref = mutator
            .get_root(r_cell)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
            .as_ref();
        mutator
            .heap()
            .store_immediate(mutator.no_gc(), &cell_ref.value, ImmediateValue::NULL);
    }
    let rep4 = mutator.collect_minor(0);
    assert_eq!(rep4.stats.dirty_cards_scanned, 0);
}

#[cfg(feature = "gc_verifier")]
#[test]
#[should_panic(expected = "MISSED WRITE BARRIER")]
fn gc_verifier_catches_missed_write_barrier_on_old_to_young_store() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);

    let cell = mutator.alloc_cell(Value::NULL);
    let r_cell = mutator.push_root(val_obj(cell));
    mutator.collect_major(0);

    let young = mutator.alloc_string("unbarriered-young-ref");
    // Deliberately bypass `heap.store_slot(...)` to prove `gc_verifier` catches it!
    unsafe {
        let cell_ref = mutator
            .get_root(r_cell)
            .as_ptr()
            .unwrap()
            .cast::<CellObject>()
            .as_ref();
        cell_ref.value.store_pub_unbarriered(val_obj(young));
    }
    mutator.collect_minor(0);
}

#[test]
fn gen_immix_large_objects_never_move_and_reclaim_on_major() {
    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);
    let unknown_ty = mutator.sentinels().unknown_type;

    // 1024 slots * 16B = 16 KiB > LARGE_OBJECT_THRESHOLD (8 KiB) -> allocates in LOS.
    const { assert!(1024 * 16 > LARGE_OBJECT_THRESHOLD) };
    let arr = mutator.alloc_array_with_capacity(unknown_ty, 1024);
    let r_arr = mutator.push_root(val_obj(arr));
    let large_object_storage_addr0 = unsafe {
        let arr_ptr = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>()
            .addr()
            .as_ptr()
            .cast::<ArrayObject>();
        let st = (*arr_ptr).ptr;
        mutator
            .heap()
            .publish_array_len_and_storage(mutator.no_gc(), arr_ptr, 1024, st);
        st.addr().as_ptr() as usize
    };
    assert!(
        mutator
            .heap()
            .in_large_object_space(large_object_storage_addr0)
    );
    assert!(!mutator.heap().in_nursery(large_object_storage_addr0));

    // Promote ArrayObject header + clean initial LOS cards.
    mutator.collect_major(0);

    // Store a Young string at slot 900 via `store_slot` (only dirties 1 card in the 16 KiB LOS object).
    let young = mutator.alloc_string("in-los-slot-900");
    unsafe {
        let arr_ref = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>()
            .as_ref();
        let data = arr_ref.ptr.as_ref().data();
        mutator
            .heap()
            .store_slot(mutator.no_gc(), &data[900], val_obj(young));
    }

    let rep_min = mutator.collect_minor(0);
    assert!(rep_min.stats.dirty_cards_scanned >= 1);
    assert!(rep_min.stats.large_object_live_bytes >= 16 * 1024);

    // LOS backing storage must NOT move across Minor or Major GC, and slot 900 must stay intact!
    let rep_maj = mutator.collect_major(0);
    assert!(rep_maj.stats.large_object_live_bytes >= 16 * 1024);
    unsafe {
        let arr_ref = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>()
            .as_ref();
        assert_eq!(
            arr_ref.ptr.addr().as_ptr() as usize,
            large_object_storage_addr0
        );
        let v900 = arr_ref.ptr.as_ref().data()[900].get_relaxed();
        assert_eq!(read_string_str(v900), Some("in-los-slot-900"));
    }

    // Drop root to the LOS array -> Major GC must reclaim LOS back to 0 bytes!
    mutator.pop_roots_to(0);
    let rep_reclaim = mutator.collect_major(0);
    assert_eq!(rep_reclaim.stats.large_object_live_bytes, 0);
}

#[test]
fn gen_immix_bounded_defrag_evacuates_swiss_cheese_blocks() {
    let mut mutator = Mutator::standalone(128 * 1024);
    mutator.heap().set_stress_gc(false);

    // Allocate 3200 CellObjects (~100 KiB -> ~4 Immix blocks of 32 KiB) and promote all to Old-Gen.
    let mut roots = Vec::with_capacity(3200);
    for i in 0..3200i64 {
        let c = mutator.alloc_cell(Value::int(i));
        roots.push((i, mutator.push_root(val_obj(c))));
    }
    let maj1 = mutator.collect_major(0);
    let committed_before = maj1.stats.old_committed_bytes;
    assert!(committed_before >= 3 * 32 * 1024);

    // Keep only 1 in every 64 cells (~1.5% live occupancy -> Swiss-cheese blocks below 25% threshold).
    let mut kept = Vec::new();
    for (i, r) in &roots {
        if i % 64 == 0 {
            kept.push((*i, mutator.get_root(*r)));
        }
    }
    mutator.pop_roots_to(0);
    let mut kept_roots = Vec::with_capacity(kept.len());
    for (i, v) in kept {
        kept_roots.push((i, mutator.push_root(v)));
    }

    // Major GC #1 marks & sweeps -> computes low live_bytes on those sparse blocks.
    let maj2 = mutator.collect_major(0);
    // Major GC #2 (or #1 if blocks already eligible) evacuates sparse blocks!
    let maj3 = mutator.collect_major(0);
    let total_evacuated = maj2.stats.defrag_blocks_evacuated + maj3.stats.defrag_blocks_evacuated;
    assert!(
        total_evacuated >= 1,
        "expected bounded Immix defrag to evacuate sparse blocks (maj2={}, maj3={})",
        maj2.stats.defrag_blocks_evacuated,
        maj3.stats.defrag_blocks_evacuated
    );

    // Every surviving cell must still hold its exact integer value after evacuation!
    for (expected, r) in kept_roots {
        let v = mutator.get_root(r);
        let actual = unsafe {
            v.as_ptr()
                .unwrap()
                .cast::<CellObject>()
                .as_ref()
                .value
                .get_relaxed()
                .as_int()
        };
        assert_eq!(actual, Some(expected));
    }
}

/// Defragments Old-Gen cells referenced from heap objects (a 1 MiB large
/// array, several fixup pieces, and small arrays in Immix blocks) after
/// keeping 1 cell in 64; returns the blocks evacuated after checking that
/// every reference reaches its cell.
fn defrag_with_heap_references(threads: usize) -> usize {
    const CELLS: usize = 64 * 1024;
    let mut mutator = Mutator::standalone(4 * 1024 * 1024);
    mutator.heap().set_stress_gc(false);
    mutator.heap().set_gc_threads(threads);
    mutator.heap().set_par_always(threads > 1);
    let ty = mutator.sentinels().unknown_type;
    let arr = mutator.alloc_array_with_capacity(ty, CELLS);
    let r_arr = mutator.push_root(val_obj(arr));
    let st = unsafe {
        let arr_ptr = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .addr()
            .as_ptr()
            .cast::<ArrayObject>();
        let st = (*arr_ptr).ptr;
        mutator
            .heap()
            .publish_array_len_and_storage(mutator.no_gc(), arr_ptr, CELLS, st);
        st
    };
    let slot = |i: usize| unsafe { st.as_ref() }.data()[i].get_relaxed();
    for i in 0..CELLS {
        let cell = mutator.alloc_cell(Value::int(i64::try_from(i).unwrap()));
        let data = unsafe { st.as_ref() }.data();
        mutator
            .heap()
            .store_slot(mutator.no_gc(), &data[i], val_obj(cell));
    }
    mutator.collect_major(0);
    // Every 64th cell, also from a small array in Immix; the others die.
    let kept: Vec<usize> = (0..CELLS).step_by(64).collect();
    let holders: Vec<usize> = kept
        .chunks(16)
        .map(|chunk| {
            let vals: Vec<Value> = chunk.iter().map(|&i| slot(i)).collect();
            let holder = mutator.alloc_array(ty, &vals);
            mutator.push_root(val_obj(holder))
        })
        .collect();
    for i in (0..CELLS).filter(|i| i % 64 != 0) {
        let data = unsafe { st.as_ref() }.data();
        mutator
            .heap()
            .store_immediate(mutator.no_gc(), &data[i], ImmediateValue::NULL);
    }
    let evacuated: usize = (0..3)
        .map(|_| mutator.collect_major(0).stats.defrag_blocks_evacuated)
        .sum();
    let cell_value = |v: Value| {
        unsafe { v.as_ptr().unwrap().cast::<CellObject>().as_ref() }
            .value
            .get_relaxed()
    };
    for (h, chunk) in holders.iter().zip(kept.chunks(16)) {
        let holder = unsafe {
            mutator
                .get_root(*h)
                .as_ptr()
                .unwrap()
                .cast::<ArrayObject>()
                .as_ref()
        };
        let data = unsafe { holder.ptr.as_ref() }.data();
        for (j, &i) in chunk.iter().enumerate() {
            let from_holder = data[j].get_relaxed();
            assert_eq!(
                cell_value(slot(i)).as_int(),
                Some(i64::try_from(i).unwrap())
            );
            assert_eq!(from_holder.as_ptr(), slot(i).as_ptr(), "cell {i}");
        }
    }
    evacuated
}

/// Defragmentation's fixup, run by the Major collection's workers, rewrites
/// every heap reference to a moved object, as the serial one does. (The
/// blocks moved can differ by a few: parallel promotion fills blocks in a
/// different order.)
#[test]
fn parallel_defrag_fixes_heap_references() {
    for threads in [0, 4] {
        let evacuated = defrag_with_heap_references(threads);
        assert!(evacuated >= 4, "{threads} threads: {evacuated}");
    }
}

#[test]
fn gen_immix_generational_droppables_skip_old_on_minor_and_reclaim_on_major() {
    static YOUNG_DROPPED: AtomicBool = AtomicBool::new(false);
    static OLD_DROPPED: AtomicBool = AtomicBool::new(false);
    unsafe extern "C" fn set_flag(ptr: *mut c_void) {
        unsafe { (*(ptr.cast::<AtomicBool>())).store(true, Ordering::SeqCst) };
    }
    static GEN_SET_FLAG_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<AtomicBool>,
        drop_fn: set_flag,
        clone_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };
    YOUNG_DROPPED.store(false, Ordering::SeqCst);
    OLD_DROPPED.store(false, Ordering::SeqCst);

    let mut mutator = Mutator::standalone(64 * 1024);
    mutator.heap().set_stress_gc(false);

    let (arena, cls) = build_test_class_in_arena(
        "GenDropClass",
        0,
        0,
        ClassKind::RUST,
        TypeTag::from_raw(9900),
        None,
    );
    unsafe { mutator.heap().register_owned_arena(arena, None) };

    // Allocate an Old-Gen droppable and promote it via Major GC.
    let old_ri = unsafe {
        let payload = RustInstanceData::new(
            (&raw const OLD_DROPPED).cast_mut().cast::<c_void>(),
            Some(&GEN_SET_FLAG_VTABLE),
        );
        mutator.alloc_rust_instance(cls, payload, &[])
    };
    let r_old = mutator.push_root(unsafe { rust_instance_to_value(old_ri) });
    mutator.collect_major(0);
    assert!(!OLD_DROPPED.load(Ordering::SeqCst));

    // Allocate an unreachable Young droppable in Nursery, then run Minor GC:
    // ONLY the Young droppable must be entombed!
    let _dead_young = unsafe {
        let payload = RustInstanceData::new(
            (&raw const YOUNG_DROPPED).cast_mut().cast::<c_void>(),
            Some(&GEN_SET_FLAG_VTABLE),
        );
        mutator.alloc_rust_instance(cls, payload, &[])
    };
    let _ = r_old;
    mutator.collect_minor(0);
    assert!(YOUNG_DROPPED.load(Ordering::SeqCst));
    assert!(!OLD_DROPPED.load(Ordering::SeqCst));

    // Now drop root to the Old-Gen droppable: Minor GC must NOT touch old_droppables!
    mutator.pop_roots_to(0);
    mutator.collect_minor(0);
    assert!(
        !OLD_DROPPED.load(Ordering::SeqCst),
        "Minor GC must not sweep Old-Gen droppables"
    );

    // Major GC sweeps Old-Gen and entombs the dead Old-Gen droppable post-STW!
    mutator.collect_major(0);
    assert!(
        OLD_DROPPED.load(Ordering::SeqCst),
        "Major GC must entomb dead Old-Gen droppables"
    );
}

#[test]
fn stw_generic_primitive_with_stop_the_world_pauses_peer_workers() {
    let heap = Arc::new(Heap::with_initial_size(64 * 1024));
    let safepoint = Arc::new(SafepointCoordinator::new());

    let ready = Arc::new(Barrier::new(3));
    let done = Arc::new(AtomicBool::new(false));
    let peer_iters = Arc::new(AtomicUsize::new(0));
    let peer_polls = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for _ in 0..2 {
        let peer_heap = Arc::clone(&heap);
        let peer_sp = Arc::clone(&safepoint);
        let peer_ready = Arc::clone(&ready);
        let peer_done = Arc::clone(&done);
        let iters = Arc::clone(&peer_iters);
        let polls = Arc::clone(&peer_polls);
        handles.push(thread::spawn(move || {
            let mut mutator = Mutator::new(peer_heap, peer_sp);
            mutator.in_native(|| {
                peer_ready.wait();
            });
            while !peer_done.load(Ordering::Relaxed) {
                iters.fetch_add(1, Ordering::Relaxed);
                #[allow(clippy::cast_possible_wrap)]
                if (mutator.stack_limit().load(Ordering::Relaxed) as isize) < 0 {
                    polls.fetch_add(1, Ordering::Relaxed);
                    mutator.poll_safepoint();
                }
                std::hint::spin_loop();
            }
        }));
    }

    let mut coord = Mutator::new(Arc::clone(&heap), Arc::clone(&safepoint));
    coord.in_native(|| {
        ready.wait();
    });

    // Invoke the generic STW primitive (used for future hot-swapping / diagnostics)
    // and verify it cleanly pauses peers, passes `&mut StwGuard`, and returns `R`.
    let mut sum = 0usize;
    for i in 1..=5 {
        let prev = peer_iters.load(Ordering::Relaxed);
        while peer_iters.load(Ordering::Relaxed) == prev {
            std::hint::spin_loop();
        }
        let sp = Arc::clone(&safepoint);
        let res = sp.with_stop_the_world(&mut coord, |_stw| i * 10);
        assert_eq!(res, Some(i * 10));
        sum += res.unwrap();
    }
    assert_eq!(sum, 150);

    done.store(true, Ordering::Relaxed);
    coord.in_native(|| {
        for h in handles {
            h.join().unwrap();
        }
    });
    assert!(peer_polls.load(Ordering::Relaxed) >= 5);
}

#[test]
fn young_external_bytes_pressure_runs_minor_gc_without_spurious_major_escalation() {
    let mut mutator = Mutator::standalone(256 * 1024);
    mutator.heap().set_stress_gc(false);

    // Allocate > 2x EXTERNAL_BYTES_GC_THRESHOLD of short-lived young strings.
    // Minor GCs must sweep them and reset young external-byte pressure WITHOUT
    // escalating to a Major GC!
    let chunk = "x".repeat(512 * 1024);
    let iters = (bex2_heap::EXTERNAL_BYTES_GC_THRESHOLD / chunk.len()) * 2 + 4;
    for _ in 0..iters {
        let _dead = mutator.alloc_string(&chunk);
    }

    assert!(
        mutator.heap().minor_collections() >= 2,
        "expected young external-byte pressure to trigger Minor GCs, got {}",
        mutator.heap().minor_collections()
    );
    assert_eq!(
        mutator.heap().major_collections(),
        0,
        "dead young strings must NOT escalate Minor GC into Major GC"
    );

    // Now root > EXTERNAL_BYTES_GC_THRESHOLD of long-lived strings and promote
    // them across two Minor GCs: once promoted to Old-Gen, external-byte pressure
    // MUST escalate to a Major GC!
    let live_iters = (bex2_heap::EXTERNAL_BYTES_GC_THRESHOLD / chunk.len()) + 2;
    let mark = mutator.root_mark();
    for _ in 0..live_iters {
        let s = mutator.alloc_string(&chunk);
        mutator.push_root(val_obj(s));
    }
    mutator.collect_minor(0);
    mutator.collect_minor(0);
    assert!(
        mutator.heap().major_collections() >= 1,
        "promoted Old-Gen external bytes above threshold must escalate to Major GC"
    );
    mutator.pop_roots_to(mark);
}

// ============================================================================
// Wave 1-A Invariant Regression Tests (NB-04/05/107, NB-06, NB-14, NB-69)
// ============================================================================

#[test]
fn major_gc_dead_droppable_never_skips_cards_on_immediate_minor_and_major_gc() {
    static DROPPED: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn on_drop(_p: *mut c_void) {
        DROPPED.fetch_add(1, Ordering::SeqCst);
    }
    static ON_DROP_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<()>,
        drop_fn: on_drop,
        clone_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };
    DROPPED.store(0, Ordering::SeqCst);

    let mut mutator = Mutator::standalone(32 * 1024);
    mutator.heap().set_stress_gc(false);
    let (arena, cls) = build_test_class_in_arena(
        "Host",
        0,
        1,
        ClassKind::empty(),
        TypeTag::from_raw(501),
        None,
    );
    let (rust_arena, rust_cls) = build_test_class_in_arena(
        "DeadRust",
        0,
        0,
        ClassKind::RUST,
        TypeTag::from_raw(502),
        None,
    );
    unsafe {
        mutator.heap().register_owned_arena(arena, None);
        mutator.heap().register_owned_arena(rust_arena, None);
    }

    // Allocate a live InstanceObject and a RustInstanceObject together and promote
    // BOTH into the SAME Old-Gen Immix block via Major GC.
    let host = unsafe { mutator.alloc_instance_zeroed(cls) };
    let r_host = mutator.push_root(val_obj(host));
    let dead_ri = unsafe {
        let data = RustInstanceData::new(ptr::null_mut(), Some(&ON_DROP_VTABLE));
        mutator.alloc_rust_instance(rust_cls, data, &[])
    };
    let r_ri = mutator.push_root(val_obj(dead_ri));

    mutator.collect_major(0);
    let host_old_addr = mutator.get_root(r_host).as_ptr().unwrap().addr().as_ptr() as usize;
    let ri_old_addr = mutator.get_root(r_ri).as_ptr().unwrap().addr().as_ptr() as usize;
    assert!(mutator.heap().in_old(host_old_addr));
    assert!(mutator.heap().in_old(ri_old_addr));
    assert_eq!(DROPPED.load(Ordering::SeqCst), 0);

    // Drop ONLY the RustInstanceObject (leaving `host` live in the same Immix block)
    // and run Major GC: `DeferredDrop` extracts `RustInstanceData` in STW and drops it
    // post-STW, leaving the Immix block immediately active (zero PendingEntomb skip!).
    mutator.pop_roots_to(r_host + 1);
    let maj = mutator.collect_major(0);
    assert!(maj.ran_collection);
    assert_eq!(DROPPED.load(Ordering::SeqCst), 1);

    // Immediately store a brand-new Nursery string into `host` (Old->Young edge in the
    // exact block that just held a dead droppable!) and run Minor GC + Major GC.
    let young_str = mutator.alloc_string("young-payload-after-deferred-drop-0123456789");
    let young_addr = young_str.addr().as_ptr() as usize;
    assert!(mutator.heap().in_nursery(young_addr));
    unsafe {
        let h_ptr = mutator
            .get_root(r_host)
            .as_ptr()
            .unwrap()
            .cast::<InstanceObject>();
        let no_gc = mutator.no_gc();
        let slot = h_ptr.as_ref().get_slot_unchecked(0);
        mutator.heap().store_slot(no_gc, slot, val_obj(young_str));
    }

    // Minor GC MUST scan `host`'s dirty card (and pass `gc_verifier`!), forwarding `young_str`.
    mutator.collect_minor(0);
    unsafe {
        let h_ptr = mutator
            .get_root(r_host)
            .as_ptr()
            .unwrap()
            .cast::<InstanceObject>();
        let field_val = h_ptr.as_ref().get_slot_unchecked(0).get();
        assert_eq!(
            read_string_str(field_val),
            Some("young-payload-after-deferred-drop-0123456789")
        );
    }

    // Immediate follow-up Major GC must also keep everything intact and pass bitmap verification.
    mutator.collect_major(0);
    unsafe {
        let h_ptr = mutator
            .get_root(r_host)
            .as_ptr()
            .unwrap()
            .cast::<InstanceObject>();
        let field_val = h_ptr.as_ref().get_slot_unchecked(0).get();
        assert_eq!(
            read_string_str(field_val),
            Some("young-payload-after-deferred-drop-0123456789")
        );
    }
    mutator.pop_roots_to(0);
}

#[test]
fn alloc_instance_zeroed_large_dirties_large_object_cards_under_gc_verifier() {
    let mut mutator = Mutator::standalone(32 * 1024);
    mutator.heap().set_stress_gc(false);

    // 600 fields * 16 bytes = 9,600 bytes > LARGE_OBJECT_THRESHOLD (8 KiB) -> allocated in LOS!
    let (arena, large_cls) = build_test_class_in_arena(
        "LargeLosInstance",
        0,
        600,
        ClassKind::empty(),
        TypeTag::from_raw(503),
        None,
    );
    unsafe { mutator.heap().register_owned_arena(arena, None) };

    let inst = unsafe { mutator.alloc_instance_zeroed(large_cls) };
    let inst_addr = inst.addr().as_ptr() as usize;
    assert!(
        mutator.heap().in_large_object_space(inst_addr),
        "600-field InstanceObject must allocate in LOS"
    );
    let r_inst = mutator.push_root(val_obj(inst));

    // Store a young Nursery string into a high-index field (near end of the LOS instance)
    // and trigger Minor GC — under `--features gc_verifier` this verifies ALL LOS cards!
    let young = mutator.alloc_string("los-instance-young-field-value-0123456789");
    unsafe {
        let cur_inst = mutator
            .get_root(r_inst)
            .as_ptr()
            .unwrap()
            .cast::<InstanceObject>();
        let no_gc = mutator.no_gc();
        let slot = cur_inst.as_ref().get_slot_unchecked(599);
        mutator.heap().store_slot(no_gc, slot, val_obj(young));
    }

    mutator.collect_minor(0);
    mutator.collect_major(0);

    unsafe {
        let cur_inst = mutator
            .get_root(r_inst)
            .as_ptr()
            .unwrap()
            .cast::<InstanceObject>();
        let val = cur_inst.as_ref().get_slot_unchecked(599).get();
        assert_eq!(
            read_string_str(val),
            Some("los-instance-young-field-value-0123456789")
        );
    }
    mutator.pop_roots_to(0);
}

#[test]
fn intern_type_deduplicates_and_survives_minor_and_major_gc_immortally() {
    let mut mutator = Mutator::standalone(16 * 1024);
    mutator.heap().set_stress_gc(false);

    // Primitive types with `canonical_id = None` fast-path to Sentinels.
    let int_ty = mutator.alloc_type(None, RealizedTy::Int);
    assert_eq!(int_ty, mutator.sentinels().int_type);

    // Compound types deduplicate across `Mutator::alloc_type` and `Heap::intern_type`.
    let list_int_a = mutator.alloc_type(None, RealizedTy::list(RealizedTy::Int));
    let list_int_b = mutator.alloc_type(None, RealizedTy::list(RealizedTy::Int));
    let list_int_c = mutator
        .heap()
        .intern_type(RealizedTy::list(RealizedTy::Int));
    assert_eq!(list_int_a, list_int_b);
    assert_eq!(list_int_a, list_int_c);

    let addr = list_int_a.addr().as_ptr() as usize;
    assert!(!mutator.heap().in_nursery(addr));
    assert!(!mutator.heap().in_old(addr));
    assert!(!mutator.heap().in_large_object_space(addr));

    // Even completely unrooted across Minor + Major GCs, interned TypeObjects stay
    // immortal, never move, and never register in `droppables`.
    let tup = mutator.alloc_tuple(&[(list_int_a, Value::int(42))]);
    let r_tup = mutator.push_root(val_obj(tup));

    let r1 = mutator.collect_minor(0);
    assert_eq!(r1.stats.freed_droppable_count, 0);
    let r2 = mutator.collect_minor(0);
    assert_eq!(r2.stats.freed_droppable_count, 0);
    let r3 = mutator.collect_major(0);
    assert_eq!(r3.stats.freed_droppable_count, 0);

    // Re-interning still returns the exact same pointer, and the TupleSlot still points to it.
    let list_int_after = mutator
        .heap()
        .intern_type(RealizedTy::list(RealizedTy::Int));
    assert_eq!(list_int_after, list_int_a);
    unsafe {
        let cur_tup = mutator
            .get_root(r_tup)
            .as_ptr()
            .unwrap()
            .cast::<TupleObject>();
        let slot = &cur_tup.as_ref().data()[0];
        assert_eq!(slot.ty, list_int_a);
        assert_eq!(slot.ty.as_ref().ty, RealizedTy::list(RealizedTy::Int));
        assert_eq!(slot.value.as_int(), Some(42));
    }
    mutator.pop_roots_to(0);
}

#[test]
fn large_object_bytes_since_major_proactively_triggers_major_gc() {
    // Compact 16 KiB Nursery -> `min_major_trigger == 64 KiB`.
    let mut mutator = Mutator::standalone(16 * 1024);
    mutator.heap().set_stress_gc(false);
    assert_eq!(mutator.heap().major_collections(), 0);

    // Allocate 16 dead ~16 KiB LOS ArrayStorageObjects (~256 KiB total >> 64 KiB trigger)
    // WITHOUT manually calling `collect()`. `large_object_bytes_since_major` must trigger Major GC!
    for _ in 0..16 {
        let storage = mutator.alloc_array_storage(1024);
        assert!(
            mutator
                .heap()
                .in_large_object_space(storage.addr().as_ptr() as usize)
        );
    }

    assert!(
        mutator.heap().major_collections() >= 2,
        "expected LOS allocation pressure to trigger Major GCs automatically, got {}",
        mutator.heap().major_collections()
    );
    // Dead LOS objects must have been reclaimed rather than accumulating all 256 KiB.
    assert!(
        mutator.heap().large_object_live_bytes() < 128 * 1024,
        "expected dead LOS extents to be reclaimed by triggered Major GCs, got {} live bytes",
        mutator.heap().large_object_live_bytes()
    );
}
