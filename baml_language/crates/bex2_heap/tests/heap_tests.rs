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
    GcStats, Heap, LINEAR_GROWTH_THRESHOLD, Mutator, ONE_MIB, PackageArenaBuilder,
    PackageArenaSizer, RootVisitor, SafepointCoordinator, StackMaps, class_alloc_size,
    instance_to_value, map_entries_hashes_ptr, next_space_size_for, read_string_object_str,
    read_string_str, rust_instance_to_value,
};
use bex2_heap_types::{
    ArenaList, ArenaMap, ArrayObject, BigIntObject, BoundMethodObject, BytesObject, CalleeLayout,
    CellObject, ClassAttributes, ClassKind, ClassObject, ClosureObject, EntryPoint,
    FunctionIdentity, FutureObject, HostClosureObject, InstanceObject, LocalName, MapObject,
    Object, ObjectLayout, PackageArena, PackageKind, PackageObject, RawFunctionObject,
    RawFunctionTypeParam, RealizedFunctionObject, RustInstanceData, RustInstanceObject,
    RustPayloadKind, SharedStr, SmolStringObject, StringObject, StringSliceObject, TAG_TRUNC_CLASS,
    Task, ThinArc, ThinPtr, TombstoneObject, TruncatedTypeTag, TupleObject, TypeObject, TypeTag,
    Value, write_header,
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
    sizer.reserve_unsized_object::<ClassObject>(cls_size);
    let mut builder = PackageArenaBuilder::with_capacity(sizer.finish());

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
        (&raw mut (*prefix).methods).write(ArenaMap::empty());
        (&raw mut (*prefix).cleanup).write(cleanup);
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
    sizer.reserve_object::<PackageObject>();
    sizer.reserve_slice::<RawFunctionTypeParam>(type_param_count);
    sizer.reserve_object::<RawFunctionObject>();
    let mut builder = PackageArenaBuilder::with_capacity(sizer.finish());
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
        None,
        None,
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
        capture_count,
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
fn smol_string_shared_string_slice_and_bytes_sweep() {
    let mut mutator = Mutator::standalone(8 * 1024);

    // 1. Short string (<= SmolStringObject::MAX_LEN = 29 bytes) -> SmolStringObject.
    let smol_obj = mutator.alloc_string("hello-smol");
    unsafe {
        assert_eq!(smol_obj.as_ref().layout(), ObjectLayout::SmolString);
        assert_eq!(read_string_object_str(smol_obj), Some("hello-smol"));
    }
    let r_smol = mutator.push_root(val_obj(smol_obj));

    // Boundary check: exact 29-byte string is still SmolString; 30-byte is StringObject.
    let exact29 = "a".repeat(SmolStringObject::MAX_LEN);
    let s29 = mutator.alloc_string(&exact29);
    unsafe {
        assert_eq!(s29.as_ref().layout(), ObjectLayout::SmolString);
        assert_eq!(read_string_object_str(s29), Some(exact29.as_str()));
    }
    let over29 = "b".repeat(SmolStringObject::MAX_LEN + 1);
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

    // First flip must relocate live objects into the other semi-space.
    let smol_addr_before = mutator.get_root(r_smol).as_ptr().unwrap().addr();
    let report = mutator.collect(0);
    assert!(report.ran_collection);
    if !mutator.heap().is_stress_gc() {
        assert!(report.stats.freed_droppable_count >= 4);
    } else {
        assert!(report.stats.freed_droppable_count >= 1);
    }
    assert_ne!(
        mutator.get_root(r_smol).as_ptr().unwrap().addr(),
        smol_addr_before
    );
    mutator.collect(0);

    unsafe {
        assert_eq!(
            read_string_str(mutator.get_root(r_smol)),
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
        assert_eq!(relocated_bytes.as_ref().as_slice().as_ptr(), bytes_data_ptr);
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

    mutator.collect(0);
    mutator.collect(0);
    mutator.collect(0);

    let after1 = mutator.get_root(r1);
    let after2 = mutator.get_root(r2);
    let after3 = mutator.get_root(r3);

    assert_ne!(after1.as_ptr().unwrap().addr(), addr1_before);
    assert_eq!(after1.type_tag(), tag_1000);
    assert!(!after1.is_panic());
    assert_eq!(unsafe { read_string_str(after1) }, Some("tag-1000-string"));

    assert_ne!(after2.as_ptr().unwrap().addr(), addr2_before);
    assert_eq!(after2.type_tag(), tag_max_minus_1);
    assert!(after2.is_panic());
    assert_eq!(
        unsafe { read_string_str(after2) },
        Some("tag-max-minus-1-panic-string-exceeding-29-bytes-for-heap")
    );

    assert_ne!(after3.as_ptr().unwrap().addr(), addr3_before);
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
            Some(check_post_stw_drop),
        );
        mutator.alloc_rust_instance(cls, payload, &[])
    };
    let r_live = mutator.push_root(unsafe { rust_instance_to_value(live_ri) });

    let _dead_ri = unsafe {
        let payload = RustInstanceData::new(
            (&raw const *dead_ctx).cast_mut().cast::<c_void>(),
            Some(check_post_stw_drop),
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

    mutator.collect(0);
    unsafe {
        let clo_gc1 = mutator
            .get_root(r_clo)
            .as_ptr()
            .unwrap()
            .cast::<ClosureObject>();
        let caps1 = clo_gc1.as_ref().captures();
        assert_ne!(caps1[0].generic.addr(), ty0_old);
        assert_ne!(caps1[2].cell.addr(), c0_old);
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

    mutator.collect(0);
    unsafe {
        let hc_gc1 = mutator
            .get_root(r_hc)
            .as_ptr()
            .unwrap()
            .cast::<HostClosureObject>()
            .as_ref();
        assert_ne!(hc_gc1.return_ty().addr(), ret_old);
        assert_ne!(hc_gc1.throws_ty().addr(), throws_old);
        assert_ne!(hc_gc1.params()[0].addr(), p0_old);
        assert_ne!(hc_gc1.params()[1].addr(), p1_old);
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
            Some(set_flag),
        );
        mutator.alloc_rust_instance(ri_cls, payload, &[])
    };
    unsafe {
        let mut arr_mut = mutator
            .get_root(r_arr)
            .as_ptr()
            .unwrap()
            .cast::<ArrayObject>()
            .as_mut();
        let storage = arr_mut.ptr;
        let data = storage.as_ref().data();
        data[0].store_pub(mutator.get_root(r_s0));
        // Slot 1 is past `arr.len` -> GC must clear it to NULL and drop `dead_tail_ri`!
        data[1].store_pub(rust_instance_to_value(dead_tail_ri));
        arr_mut.len = 1;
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
        records[0].key.store_pub(mutator.get_root(r_k));
        records[0].value.store_pub(val_obj(v_obj));
        *map_entries_hashes_ptr(entries).add(0) = 0x1234_5678;
        map_mut.len = 1;
        map_mut.used = 1;
    }
    mutator.pop_roots_to(r_map + 1);

    // 3. Shared Cell referenced by BOTH Tuple and BoundMethod (tests Tombstone forwarding identity!).
    let cell_inner = mutator.alloc_string("in-cell");
    let cell = mutator.alloc_cell(val_obj(cell_inner));
    let r_cell = mutator.push_root(val_obj(cell));

    let tup = mutator.alloc_tuple(&[Value::int(7), mutator.get_root(r_cell)]);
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
    let fake_task = 0xDEAD_BEE0usize as *mut Task;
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
        (*fut_ptr).value.store_pub(mutator.get_root(r_fres));
        (*fut_ptr).trace = Some(fut_trace);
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
        assert_eq!(tup_after.data()[0].ty, unknown_ty);
        assert_eq!(tup_after.data()[0].value.as_int(), Some(7));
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
    static CLEANUP_RUNS: AtomicUsize = AtomicUsize::new(0);
    static CLEANUP_SAW_VALID_FIELDS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn rust_drop(data: *mut c_void) {
        let flag = unsafe { &*data.cast::<AtomicBool>() };
        flag.store(true, Ordering::SeqCst);
        OWNED_DROPPED_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    unsafe fn on_cleanup(mutator_raw: *mut c_void, inst: ThinPtr<InstanceObject>, method_idx: u32) {
        let mutator = unsafe { &mut *mutator_raw.cast::<Mutator<()>>() };
        assert_eq!(method_idx, 0);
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
            let dropped_flag = &*ri.as_ref().payload().data.cast::<AtomicBool>();
            assert!(
                !dropped_flag.load(Ordering::SeqCst),
                "RustInstanceObject referenced by cleanup instance must NOT be entombed before cleanup!"
            );

            let b_obj = bytes_val.as_ptr().unwrap().cast::<BytesObject>();
            assert_eq!(b_obj.as_ref().as_slice(), b"cleanup-bytes-payload");
        }

        CLEANUP_SAW_VALID_FIELDS.fetch_add(1, Ordering::SeqCst);
        let run_idx = CLEANUP_RUNS.fetch_add(1, Ordering::SeqCst);
        // Trigger a nested GC inside the first cleanup callback to verify the
        // second queued cleanup instance stays rooted and gets relocated cleanly!
        if run_idx == 0 {
            mutator.collect(0);
        }
    }

    OWNED_DROPPED_COUNT.store(0, Ordering::SeqCst);
    CLEANUP_RUNS.store(0, Ordering::SeqCst);
    CLEANUP_SAW_VALID_FIELDS.store(0, Ordering::SeqCst);

    let mut mutator = Mutator::standalone(16 * 1024);
    mutator.safepoint().set_cleanup_callback(Some(on_cleanup));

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
                Some(rust_drop),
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
    mutator.pop_roots_to(mark_before_pair);
    mutator.collect(0);
    assert_eq!(CLEANUP_RUNS.load(Ordering::SeqCst), 2);
    assert_eq!(CLEANUP_SAW_VALID_FIELDS.load(Ordering::SeqCst), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 0);

    // Next GC reclaims the finalized instances and entombs their RustInstanceObjects,
    // without EVER re-running cleanup!
    mutator.collect(0);
    assert_eq!(CLEANUP_RUNS.load(Ordering::SeqCst), 2);
    assert_eq!(OWNED_DROPPED_COUNT.load(Ordering::SeqCst), 2);
    assert!(flags[0].load(Ordering::SeqCst));
    assert!(flags[1].load(Ordering::SeqCst));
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
        sizer.reserve_slice::<ArenaDropCounter>(2);
        sizer.reserve_map::<LocalName, Value>(2);
        sizer.reserve_object::<PackageObject>();
        let mut builder = PackageArenaBuilder::with_capacity(sizer.finish());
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
            None,
            None,
        ));
        let arena = builder.finish();
        unsafe { mutator.heap().register_owned_arena(arena, Some(pkg)) };
        assert_eq!(mutator.heap().arena_count(), 1);

        // Drop ALL mutator roots — ONLY `PackageObject.global_consts` keeps them alive!
        mutator.pop_roots_to(0);

        let old_s_addr = s_val.as_ptr().unwrap().addr();
        let old_arr_addr = arr_val.as_ptr().unwrap().addr();

        // First GC must move both objects into the other semi-space and update
        // `PackageObject.global_consts` in-place!
        mutator.collect(0);
        unsafe {
            let arena_ref = arena.as_ref().get();
            let pkg_ref = pkg.as_ref();
            let entries = pkg_ref.global_consts.entries(arena_ref).unwrap();
            assert_ne!(entries[0].1.as_ptr().unwrap().addr(), old_s_addr);
            assert_ne!(entries[1].1.as_ptr().unwrap().addr(), old_arr_addr);
        }

        // Second GC flips back (reusing spare) and keeps both intact!
        mutator.collect(0);

        unsafe {
            let arena_ref = arena.as_ref().get();
            let pkg_ref = pkg.as_ref();
            let entries = pkg_ref.global_consts.entries(arena_ref).unwrap();
            assert_eq!(entries.len(), 2);

            let new_s_val = entries[0].1;
            let new_arr_val = entries[1].1;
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

    unsafe {
        mutator
            .safepoint()
            .set_extra_root_visitor(Some((visit_slot, (&raw const ext).cast::<c_void>())));
    }
    mutator.collect(0);
    mutator.safepoint().clear_extra_root_visitors();

    assert_ne!(ext.0.as_ptr().unwrap().addr(), old_addr);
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
