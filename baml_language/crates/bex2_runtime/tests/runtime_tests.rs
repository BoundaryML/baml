//! Comprehensive tests & multi-worker stress suite for `bex2_runtime`:
//! - All Cheney GC, slice settling, `StackMaps`, Map, JSON, virtual dispatch, cycle guard,
//!   and CLI entry regression tests.
//! - 8-thread wait-free `ArrayObject` concurrent readers + writers (`push`/`pop`/`get`) + GC hammer test.
//! - 8-thread 27-bit header seqlock `MapObject` concurrent readers + writers (`set`/`remove`/`get`/`has`) + GC hammer test.
//! - `ExternalStringObject` (`>= 4 KiB`) + `BytesObject` operations (`eq`, `hash`, `concat`, `slice`, `json`).
//! - `baml_rt_safepoint_or_overflow` STW safepoint & stack-overflow panic tests.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

use bex2_heap::{EXTERNAL_STRING_THRESHOLD, OSWorker, Runtime, StackMaps, object_byte_size};
use bex2_heap_types::{
    exports::{
        EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam, PACK_MODE_SINGLE,
        PACK_MODE_SUBCOMMANDS, PackDispatch, PackTarget,
    },
    layout::{FIELD_FLAG_OPTIONAL, STACK_MAP_VALUE},
    object::{
        ArrayObject, ArrayStorageObject, CellObject, ClassObject, ClosureObject, EnumVariantObject,
        FieldDesc, ImplRuleDesc, InstanceObject, InterfaceObject, MapIndexObject, StringObject,
        StringSliceObject, TypeKind, TypeObject,
    },
    value::{ObjectHeader, Value, tag},
};
use bex2_runtime::{
    alloc_abi::{
        baml_rt_alloc_string_slice, baml_rt_collect, baml_rt_safepoint_or_overflow,
        baml_rt_safepoint_poll,
    },
    cli_entry::run_packed_cli,
    json::{
        baml_rt_json_parse, baml_rt_json_stringify, baml_rt_register_json_error_classes,
        parse_json_value, stringify_json_value,
    },
    ops::{
        array_concat, array_get, array_join, array_len, array_pop, array_push, array_reverse,
        array_set, array_slice, baml_rt_bytes_to_string_lossy, baml_rt_bytes_zeroes,
        baml_rt_string_from_utf8, baml_rt_virtual_call, format_value_to_string, hash_value,
        is_type, map_get, map_get_or_null, map_has, map_keys, map_len, map_remove, map_set,
        map_values, read_str, string_concat, string_eq, string_len, string_slice, value_eq,
        virtual_call, virtual_field_get, virtual_field_set,
    },
};

#[repr(transparent)]
struct SyncPtr<T>(*const T);
unsafe impl<T> Sync for SyncPtr<T> {}

// ============================================================================
// Static test type descriptors
// ============================================================================

const fn prim_type(kind: TypeKind) -> TypeObject {
    TypeObject {
        header: ObjectHeader::new(tag::TYPE),
        kind,
        flags: 0,
        class: ptr::null(),
        interface: ptr::null(),
        args_ptr: ptr::null(),
        args_len: 0,
        literal_tag: 0,
        literal_payload: 0,
    }
}

static TY_NULL: TypeObject = prim_type(TypeKind::Null);
static TY_BOOL: TypeObject = prim_type(TypeKind::Bool);
static TY_INT: TypeObject = prim_type(TypeKind::Int);
static TY_FLOAT: TypeObject = prim_type(TypeKind::Float);
static TY_STRING: TypeObject = prim_type(TypeKind::String);
static TY_UNKNOWN: TypeObject = prim_type(TypeKind::Unknown);

static TY_INT_ARR_ARGS: [SyncPtr<TypeObject>; 1] = [SyncPtr(&raw const TY_INT)];
static TY_INT_ARRAY: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Array,
    flags: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_INT_ARR_ARGS.as_ptr().cast(),
    args_len: 1,
    literal_tag: 0,
    literal_payload: 0,
};

static TY_OPT_STRING_ARGS: [SyncPtr<TypeObject>; 1] = [SyncPtr(&raw const TY_STRING)];
static TY_OPT_STRING: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Optional,
    flags: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_OPT_STRING_ARGS.as_ptr().cast(),
    args_len: 1,
    literal_tag: 0,
    literal_payload: 0,
};

static TY_OPT_BOOL_ARGS: [SyncPtr<TypeObject>; 1] = [SyncPtr(&raw const TY_BOOL)];
static TY_OPT_BOOL: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Optional,
    flags: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_OPT_BOOL_ARGS.as_ptr().cast(),
    args_len: 1,
    literal_tag: 0,
    literal_payload: 0,
};

// Node { val: int, next: Node?, label: string }
static NODE_FIELDS: [FieldDesc; 3] = [
    FieldDesc {
        name_ptr: b"val".as_ptr(),
        name_len: 3,
        json_name_ptr: ptr::null(),
        json_name_len: 0,
        ty: &raw const TY_INT,
        flags: 0,
        _pad: 0,
    },
    FieldDesc {
        name_ptr: b"next".as_ptr(),
        name_len: 4,
        json_name_ptr: ptr::null(),
        json_name_len: 0,
        ty: &raw const TY_UNKNOWN,
        flags: FIELD_FLAG_OPTIONAL,
        _pad: 0,
    },
    FieldDesc {
        name_ptr: b"label".as_ptr(),
        name_len: 5,
        json_name_ptr: b"node_label".as_ptr(),
        json_name_len: 10,
        ty: &raw const TY_OPT_STRING,
        flags: FIELD_FLAG_OPTIONAL,
        _pad: 0,
    },
];

static NODE_CLASS: ClassObject = ClassObject {
    header: ObjectHeader::new(tag::CLASS),
    name_ptr: b"Node".as_ptr(),
    name_len: 4,
    package_ptr: b"test".as_ptr(),
    package_len: 4,
    field_count: 3,
    generic_count: 0,
    is_enum: 0,
    has_cleanup: 0,
    is_panic: 0,
    json_omit_nulls: 1,
    _pad: 0,
    fields_ptr: NODE_FIELDS.as_ptr(),
    cleanup_fn: None,
    from_json_fn: None,
    to_json_fn: None,
    eq_fn: None,
    to_string_fn: None,
    variants_ptr: ptr::null(),
    variant_count: 0,
};

static TY_NODE: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Class,
    flags: 0,
    class: &raw const NODE_CLASS,
    interface: ptr::null(),
    args_ptr: ptr::null(),
    args_len: 0,
    literal_tag: 0,
    literal_payload: 0,
};

// ============================================================================
// 1. Cheney GC Stress Test (cyclic/DAG graph, growth, owned drop)
// ============================================================================

static OWNED_DROPS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn count_owned_drop(_data: *mut c_void) {
    OWNED_DROPS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn cheney_gc_stress_cyclic_dag_and_growth() {
    let mut w = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 512);
    let initial_space_start = w.runtime.heap.space_start();

    let node_a = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let ra = w.push_root(node_a);
    let node_b = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let rb = w.push_root(node_b);
    let shared_str = w.alloc_string("shared-payload");
    let rs = w.push_root(shared_str);

    unsafe {
        let a_ptr = w.get_root(ra).as_ptr_unchecked().cast::<InstanceObject>();
        let b_ptr = w.get_root(rb).as_ptr_unchecked().cast::<InstanceObject>();
        let s_val = w.get_root(rs);
        let a_slots = InstanceObject::slots_ptr(a_ptr);
        *a_slots.add(0) = Value::int(11);
        *a_slots.add(1) = w.get_root(rb);
        *a_slots.add(2) = s_val;

        let b_slots = InstanceObject::slots_ptr(b_ptr);
        *b_slots.add(0) = Value::int(22);
        *b_slots.add(1) = w.get_root(ra);
        *b_slots.add(2) = s_val;
    }

    w.set_global(0, w.get_root(ra));
    w.pop_roots_to(0);

    let cell = w.alloc_cell(Value::int(999));
    let r_cell = w.push_root(cell);
    let c_val = w.get_root(r_cell);
    let clo = w.alloc_closure(0x1234 as *const u8, ptr::null(), 7, &[c_val]);
    w.set_global(1, clo);
    w.pop_roots_to(0);

    let before_drops = OWNED_DROPS.load(Ordering::SeqCst);
    let live_owned = w.alloc_owned(ptr::null_mut(), Some(count_owned_drop));
    let r_owned = w.push_root(live_owned);
    for _ in 0..10 {
        let _dead = w.alloc_owned(ptr::null_mut(), Some(count_owned_drop));
    }

    let arr = w.alloc_array(2, &raw const TY_STRING);
    let r_arr = w.push_root(arr);
    for i in 0..120 {
        let s = w.alloc_string(&format!("item-{i:04}"));
        let cur_arr = w.get_root(r_arr);
        unsafe { array_push(&mut w, cur_arr, s) };
    }

    unsafe { baml_rt_collect(w.as_mut()) };

    assert!(
        w.runtime.heap.collections() >= 2,
        "expected multiple GC cycles"
    );
    assert!(
        w.runtime.heap.space_size() > 512,
        "expected semi-space to grow"
    );
    assert_ne!(
        w.runtime.heap.space_start(),
        initial_space_start,
        "active space should have moved"
    );

    let a = w.get_global(0);
    assert!(w.runtime.heap.contains(a.payload.0));
    unsafe {
        let a_ptr = a.as_ptr_unchecked().cast::<InstanceObject>();
        let a_slots = InstanceObject::slots_ptr(a_ptr);
        assert_eq!((*a_slots.add(0)).as_int(), Some(11));
        let b = *a_slots.add(1);
        assert!(w.runtime.heap.contains(b.payload.0));
        let b_ptr = b.as_ptr_unchecked().cast::<InstanceObject>();
        let b_slots = InstanceObject::slots_ptr(b_ptr);
        assert_eq!((*b_slots.add(0)).as_int(), Some(22));
        assert_eq!((*b_slots.add(1)).payload.0, a.payload.0);
        let la = *a_slots.add(2);
        let lb = *b_slots.add(2);
        assert_eq!(la.payload.0, lb.payload.0);
        assert_eq!(read_str(la), Some("shared-payload"));
    }

    let clo_val = w.get_global(1);
    assert_eq!(clo_val.type_id(), tag::CLOSURE);
    assert_eq!(clo_val.header.payload_27(), 7);
    unsafe {
        let clo_ptr = clo_val.as_ptr_unchecked().cast::<ClosureObject>();
        let cap0 = *ClosureObject::captures_ptr(clo_ptr);
        assert_eq!(cap0.type_id(), tag::CELL);
        let cell_ptr = cap0.as_ptr_unchecked().cast::<CellObject>();
        assert_eq!((*cell_ptr).value.as_int(), Some(999));
    }

    let cur_arr = w.get_root(r_arr);
    assert_eq!(unsafe { array_len(cur_arr) }, 120);
    for i in 0..120 {
        let elem = unsafe { array_get(&mut w, cur_arr, i) };
        assert_eq!(
            unsafe { read_str(elem) },
            Some(format!("item-{i:04}").as_str())
        );
    }

    let after_drops = OWNED_DROPS.load(Ordering::SeqCst);
    assert_eq!(after_drops - before_drops, 10);
    assert!(w.runtime.heap.contains(w.get_root(r_owned).payload.0));
}

#[test]
fn string_slice_settling_flattens_orphan_and_preserves_pinned_parent() {
    let mut w = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 64 * 1024);

    let big_parent =
        w.alloc_string("abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    let small_slice = unsafe { string_slice(&mut w, big_parent, 5, 10) };
    assert_eq!(small_slice.type_id(), tag::STRING_SLICE);
    assert_eq!(unsafe { read_str(small_slice) }, Some("fghij"));

    w.set_global(0, small_slice);
    w.collect(0);

    let settled = w.get_global(0);
    assert_eq!(settled.type_id(), tag::STRING);
    assert_eq!(unsafe { read_str(settled) }, Some("fghij"));

    let pinned_parent = w.alloc_string("hello-world-pinned-parent");
    let r_parent = w.push_root(pinned_parent);
    let cur_parent = w.get_root(r_parent);
    let pinned_slice = unsafe { string_slice(&mut w, cur_parent, 6, 11) };
    w.set_global(1, pinned_slice);
    w.collect(0);

    let after_slice = w.get_global(1);
    let after_parent = w.get_root(r_parent);
    assert_eq!(after_slice.type_id(), tag::STRING_SLICE);
    assert_eq!(unsafe { read_str(after_slice) }, Some("world"));
    unsafe {
        let s_obj = after_slice.as_ptr_unchecked().cast::<StringSliceObject>();
        assert_eq!((*s_obj).parent as usize, after_parent.payload.0);
    }
}

#[test]
fn p0_1_slice_settling_tight_space_never_overflows() {
    let mut w = OSWorker::with_initial_heap_size(3, StackMaps::empty(), ptr::null(), 176);
    w.runtime.heap.set_stress_gc(false);

    let parent_text = "0123456789abcdef0123456789abcdef0123456789abcdef!"; // 49 bytes
    assert_eq!(parent_text.len(), 49);
    let parent = w.alloc_string(parent_text);
    let r_parent = w.push_root(parent);

    let cur_p = w.get_root(r_parent);
    let s0 = unsafe { string_slice(&mut w, cur_p, 0, 16) };
    w.set_global(0, s0);
    let cur_p = w.get_root(r_parent);
    let s1 = unsafe { string_slice(&mut w, cur_p, 16, 32) };
    w.set_global(1, s1);
    let cur_p = w.get_root(r_parent);
    let s2 = unsafe { string_slice(&mut w, cur_p, 32, 48) };
    w.set_global(2, s2);

    w.pop_roots_to(0);
    w.collect(0);

    for (idx, expected) in [
        (0, "0123456789abcdef"),
        (1, "0123456789abcdef"),
        (2, "0123456789abcdef"),
    ] {
        let v = w.get_global(idx);
        assert_eq!(v.type_id(), tag::STRING_SLICE);
        assert_eq!(unsafe { read_str(v) }, Some(expected));
    }
}

// ============================================================================
// 2. StackMaps, MapIndex, Hashing, Exhaustive Tags, Cleanup, ExternalString Ops
// ============================================================================

#[test]
fn stack_maps_encode_decode_binary_search() {
    let val_bit = u32::try_from(STACK_MAP_VALUE).unwrap();
    let slot_word_16: u32 = 0x10;
    let slot_val_32: u32 = 0x20 | val_bit;
    let slot_val_48: u32 = 0x30 | val_bit;

    let encoded = StackMaps::encode(&[
        (
            0x2000,
            &[(0x40, &[slot_word_16]), (0x10, &[slot_val_32, slot_val_48])],
        ),
        (0x1000, &[(0x08, &[slot_word_16, slot_val_32])]),
    ]);

    let decoded = unsafe { StackMaps::decode(encoded.as_ptr()) };
    assert_eq!(decoded.site_count(), 3);
    assert_eq!(
        decoded.slots(0x1008),
        Some(&[slot_word_16, slot_val_32][..])
    );
    assert_eq!(decoded.slots(0x2010), Some(&[slot_val_32, slot_val_48][..]));
    assert_eq!(decoded.slots(0x2040), Some(&[slot_word_16][..]));
    assert_eq!(decoded.slots(0x9999), None);
}

#[test]
fn p0_6_alloc_map_index_one_bucket_survives_gc() {
    let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let idx = w.alloc_map_index(1);
    assert_eq!(unsafe { (*idx).bucket_count }, 2);
    w.set_global(0, Value::ptr(tag::MAP_INDEX, idx.cast::<u8>()));
    w.collect(0);
    let relocated = w.get_global(0).as_ptr_unchecked().cast::<MapIndexObject>();
    assert_eq!(unsafe { (*relocated).bucket_count }, 2);
}

#[test]
fn p0_7_and_p0_8_rodata_string_hash_and_unhashable_key_rejected() {
    #[repr(C, align(16))]
    struct StaticString {
        header: ObjectHeader,
        byte_len: usize,
        bytes: [u8; 16],
    }

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4096);

    let static_s = StaticString {
        header: ObjectHeader::new(tag::STRING),
        byte_len: 5,
        bytes: *b"hello\0\0\0\0\0\0\0\0\0\0\0",
    };
    let static_val = Value::ptr(tag::STRING, (&raw const static_s).cast_mut().cast::<u8>());
    let heap_val = w.alloc_string("hello");

    let h_static = unsafe { hash_value(&w, static_val) }.expect("static string hashable");
    let h_heap = unsafe { hash_value(&w, heap_val) }.expect("heap string hashable");
    assert_eq!(h_static, h_heap);
    assert_eq!(static_s.header.payload_27(), 0);
    let heap_obj = heap_val.as_ptr_unchecked().cast::<StringObject>();
    assert_ne!(unsafe { (*heap_obj).header.payload_27() }, 0);

    let inst = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let r_inst = w.push_root(inst);
    assert!(unsafe { hash_value(&w, w.get_root(r_inst)) }.is_err());

    let map = w.alloc_map(0, &raw const TY_UNKNOWN, &raw const TY_INT);
    let r_map = w.push_root(map);
    let cur_map = w.get_root(r_map);
    let cur_inst = w.get_root(r_inst);
    unsafe { map_set(&mut w, cur_map, cur_inst, Value::int(1)) };
    assert!(w.take_exception().is_some());
}

#[test]
fn p0_9_all_active_heap_tags_exhaustively_handled_by_gc() {
    #[repr(C, align(16))]
    struct DummyObj([u64; 32]);
    let mut buf = DummyObj([0; 32]);
    let addr = (&raw mut buf) as usize;

    for id in tag::FIRST_HEAP_TAG..tag::TAGS_END {
        if !tag::is_heap_tag(id) {
            continue;
        }
        buf.0.fill(0);
        let hdr = ObjectHeader::new(id);
        unsafe { *(addr as *mut ObjectHeader) = hdr };
        if id == tag::INSTANCE {
            unsafe {
                let inst = addr as *mut InstanceObject;
                (*inst).class = &raw const NODE_CLASS;
            }
        }
        let sz = unsafe { object_byte_size(addr, hdr, 0, 0) };
        assert!(
            sz >= 16 && sz % 16 == 0,
            "tag {id} returned invalid size {sz}"
        );
    }
}

#[test]
fn external_string_and_bytes_ops_interoperate_seamlessly() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let large_a = "A".repeat(EXTERNAL_STRING_THRESHOLD);
    let large_b = "B".repeat(128);
    let va = w.alloc_string(&large_a);
    assert_eq!(va.type_id(), tag::EXTERNAL_STRING);
    let r_a = w.push_root(va);
    let vb = w.alloc_string(&large_b);
    assert_eq!(vb.type_id(), tag::STRING);
    let r_b = w.push_root(vb);

    // Concat produces ExternalStringObject and matches byte content.
    let cur_a = w.get_root(r_a);
    let cur_b = w.get_root(r_b);
    let cat = unsafe { string_concat(&mut w, cur_a, cur_b) };
    assert_eq!(cat.type_id(), tag::EXTERNAL_STRING);
    assert_eq!(
        unsafe { string_len(cat) },
        i64::try_from(EXTERNAL_STRING_THRESHOLD + 128).unwrap()
    );
    let r_cat = w.push_root(cat);

    // Slicing ExternalStringObject produces a small inline StringObject.
    let cur_cat = w.get_root(r_cat);
    let start = i64::try_from(EXTERNAL_STRING_THRESHOLD - 4).unwrap();
    let end = i64::try_from(EXTERNAL_STRING_THRESHOLD + 4).unwrap();
    let sl = unsafe { string_slice(&mut w, cur_cat, start, end) };
    assert_eq!(unsafe { read_str(sl) }, Some("AAAABBBB"));

    // Hashing ExternalStringObject matches inline string hash & works as Map key!
    let map = w.alloc_map(4, &raw const TY_STRING, &raw const TY_INT);
    let r_map = w.push_root(map);
    let cur_map = w.get_root(r_map);
    let cur_a = w.get_root(r_a);
    unsafe { map_set(&mut w, cur_map, cur_a, Value::int(777)) };
    let same_inline_or_ext = w.alloc_inline_string(large_a.as_bytes());
    assert_eq!(same_inline_or_ext.type_id(), tag::STRING);
    let cur_map = w.get_root(r_map);
    assert!(unsafe { map_has(&mut w, cur_map, same_inline_or_ext) });
    assert_eq!(
        unsafe { map_get_or_null(&mut w, cur_map, same_inline_or_ext).as_int() },
        Some(777)
    );
    let cur_a = w.get_root(r_a);
    assert!(unsafe { string_eq(cur_a, same_inline_or_ext) });
    assert!(unsafe { value_eq(&mut w, cur_a, same_inline_or_ext) });
    assert!(unsafe { is_type(&mut w, cur_a, &raw const TY_STRING) });

    // BytesObject equality and map key hashing.
    let b1 = w.alloc_bytes(&[1, 2, 3, 4, 5]);
    let r_b1 = w.push_root(b1);
    let b2 = w.alloc_bytes(&[1, 2, 3, 4, 5]);
    let r_b2 = w.push_root(b2);
    w.collect(0);
    let cb1 = w.get_root(r_b1);
    let cb2 = w.get_root(r_b2);
    assert!(unsafe { value_eq(&mut w, cb1, cb2) });
    assert_eq!(unsafe { hash_value(&w, cb1).unwrap() }, unsafe {
        hash_value(&w, cb2).unwrap()
    });
}

static CLEANUP_CALLS: AtomicUsize = AtomicUsize::new(0);
static CLEANUP_NON_NULL_WORKER: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn test_instance_cleanup(worker_raw: *mut c_void, _obj: *mut u8) {
    CLEANUP_CALLS.fetch_add(1, Ordering::SeqCst);
    if !worker_raw.is_null() {
        CLEANUP_NON_NULL_WORKER.fetch_add(1, Ordering::SeqCst);
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        let _ = w.alloc_string("cleanup-ran");
    }
}

static CLEANUP_CLASS: ClassObject = ClassObject {
    header: ObjectHeader::new(tag::CLASS),
    name_ptr: b"Resource".as_ptr(),
    name_len: 8,
    package_ptr: b"test".as_ptr(),
    package_len: 4,
    field_count: 0,
    generic_count: 0,
    is_enum: 0,
    has_cleanup: 1,
    is_panic: 0,
    json_omit_nulls: 0,
    _pad: 0,
    fields_ptr: ptr::null(),
    cleanup_fn: Some(test_instance_cleanup),
    from_json_fn: None,
    to_json_fn: None,
    eq_fn: None,
    to_string_fn: None,
    variants_ptr: ptr::null(),
    variant_count: 0,
};

#[test]
fn p0_10_cleanup_fn_receives_valid_worker_on_gc_and_drop() {
    let before = CLEANUP_CALLS.load(Ordering::SeqCst);
    let before_non_null = CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst);
    {
        let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
        let live = unsafe { w.alloc_instance(&raw const CLEANUP_CLASS) };
        w.set_global(0, live);
        let _dead = unsafe { w.alloc_instance(&raw const CLEANUP_CLASS) };
        w.collect(0);
        assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 1);
        assert_eq!(
            CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst) - before_non_null,
            1
        );
    }
    assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 2);
    assert_eq!(
        CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst) - before_non_null,
        2
    );
}

// ============================================================================
// 3. Map Insertion Order, Collisions, Removal, Rehash & GC Test
// ============================================================================

#[test]
fn map_insertion_order_rehash_delete_and_gc() {
    let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let map = w.alloc_map(0, &raw const TY_STRING, &raw const TY_INT);
    w.set_global(0, map);

    for i in 0..40 {
        let k = w.alloc_string(&format!("key_{i:02}"));
        let cur_map = w.get_global(0);
        unsafe { map_set(&mut w, cur_map, k, Value::int(i * 10)) };
    }
    assert_eq!(unsafe { map_len(w.get_global(0)) }, 40);

    let k5 = w.alloc_string("key_05");
    let cur_map = w.get_global(0);
    unsafe { map_set(&mut w, cur_map, k5, Value::int(555)) };
    assert_eq!(unsafe { map_len(w.get_global(0)) }, 40);

    for i in (0..40).step_by(2) {
        let k = w.alloc_string(&format!("key_{i:02}"));
        let cur_map = w.get_global(0);
        let removed = unsafe { map_remove(&mut w, cur_map, k) };
        assert_eq!(removed.as_int(), Some(i * 10));
    }
    assert_eq!(unsafe { map_len(w.get_global(0)) }, 20);

    w.collect(0);

    let cur_map = w.get_global(0);
    let keys_arr = unsafe { map_keys(&mut w, cur_map) };
    let r_keys = w.push_root(keys_arr);
    let cur_map = w.get_global(0);
    let vals_arr = unsafe { map_values(&mut w, cur_map) };
    let r_vals = w.push_root(vals_arr);

    assert_eq!(unsafe { array_len(w.get_root(r_keys)) }, 20);
    for idx in 0..20i64 {
        let orig = idx * 2 + 1;
        let k_arr = w.get_root(r_keys);
        let v_arr = w.get_root(r_vals);
        let k = unsafe { array_get(&mut w, k_arr, idx) };
        let v = unsafe { array_get(&mut w, v_arr, idx) };
        assert_eq!(
            unsafe { read_str(k) },
            Some(format!("key_{orig:02}").as_str())
        );
        let expected = if orig == 5 { 555 } else { orig * 10 };
        assert_eq!(v.as_int(), Some(expected));
    }

    let missing = w.alloc_string("does_not_exist");
    let r_missing = w.push_root(missing);
    let cur_map = w.get_global(0);
    let cur_missing = w.get_root(r_missing);
    assert!(!unsafe { map_has(&mut w, cur_map, cur_missing) });
    let cur_map = w.get_global(0);
    let cur_missing = w.get_root(r_missing);
    assert!(unsafe { map_get_or_null(&mut w, cur_map, cur_missing).is_null() });
    let cur_map = w.get_global(0);
    let cur_missing = w.get_root(r_missing);
    let _ = unsafe { map_get(&mut w, cur_map, cur_missing) };
    assert!(w.take_exception().is_some());
}

// ============================================================================
// 4. JSON Parse & Stringify + Custom `from_json_fn` / `to_json_fn`
// ============================================================================

static CUSTOM_FIELDS: [FieldDesc; 1] = [FieldDesc {
    name_ptr: b"tag".as_ptr(),
    name_len: 3,
    json_name_ptr: ptr::null(),
    json_name_len: 0,
    ty: &raw const TY_STRING,
    flags: 0,
    _pad: 0,
}];

unsafe extern "C" fn custom_from_json_with_gc(
    worker_raw: *mut c_void,
    json_hdr: usize,
    json_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let json_val = Value::from_parts(json_hdr, json_pay);
    let mark = w.root_mark();
    let r_json = w.push_root(json_val);

    w.collect(0);

    let key = w.alloc_string("raw");
    let cur_json = w.get_root(r_json);
    let raw_val = unsafe { map_get_or_null(w, cur_json, key) };
    let raw_str = unsafe { read_str(raw_val).unwrap_or("missing") }.to_string();

    let inst = unsafe { w.alloc_instance(&raw const CUSTOM_CLASS) };
    let r_inst = w.push_root(inst);
    let transformed = w.alloc_string(&format!("parsed:{raw_str}"));

    let r_trans = w.push_root(transformed);
    w.collect(0);

    let inst_val = w.get_root(r_inst);
    let trans_val = w.get_root(r_trans);
    unsafe {
        let ptr = inst_val.as_ptr_unchecked().cast::<InstanceObject>();
        *InstanceObject::slots_ptr(ptr) = trans_val;
        *out = inst_val;
    }
    w.pop_roots_to(mark);
}

unsafe extern "C" fn custom_to_json(
    worker_raw: *mut c_void,
    inst_hdr: usize,
    inst_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let instance = Value::from_parts(inst_hdr, inst_pay);
    let mark = w.root_mark();
    let r_inst = w.push_root(instance);

    let map = w.alloc_map(2, &raw const TY_STRING, &raw const TY_STRING);
    let r_map = w.push_root(map);
    let key = w.alloc_string("custom_tag");
    let r_key = w.push_root(key);

    let cur_inst = w
        .get_root(r_inst)
        .as_ptr_unchecked()
        .cast::<InstanceObject>();
    let field_val = unsafe { *InstanceObject::slots_ptr(cur_inst) };
    let cur_map = w.get_root(r_map);
    let cur_key = w.get_root(r_key);
    unsafe { map_set(w, cur_map, cur_key, field_val) };

    unsafe { *out = w.get_root(r_map) };
    w.pop_roots_to(mark);
}

static CUSTOM_CLASS: ClassObject = ClassObject {
    header: ObjectHeader::new(tag::CLASS),
    name_ptr: b"Custom".as_ptr(),
    name_len: 6,
    package_ptr: b"test".as_ptr(),
    package_len: 4,
    field_count: 1,
    generic_count: 0,
    is_enum: 0,
    has_cleanup: 0,
    is_panic: 0,
    json_omit_nulls: 0,
    _pad: 0,
    fields_ptr: CUSTOM_FIELDS.as_ptr(),
    cleanup_fn: None,
    from_json_fn: Some(custom_from_json_with_gc),
    to_json_fn: Some(custom_to_json),
    eq_fn: None,
    to_string_fn: None,
    variants_ptr: ptr::null(),
    variant_count: 0,
};

static TY_CUSTOM: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Class,
    flags: 0,
    class: &raw const CUSTOM_CLASS,
    interface: ptr::null(),
    args_ptr: ptr::null(),
    args_len: 0,
    literal_tag: 0,
    literal_payload: 0,
};

static TY_CUSTOM_ARR_ARGS: [SyncPtr<TypeObject>; 1] = [SyncPtr(&raw const TY_CUSTOM)];
static TY_CUSTOM_ARRAY: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Array,
    flags: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_CUSTOM_ARR_ARGS.as_ptr().cast(),
    args_len: 1,
    literal_tag: 0,
    literal_payload: 0,
};

static ENUM_VAR_A: EnumVariantObject = EnumVariantObject {
    header: ObjectHeader::new(tag::ENUM_VARIANT),
    enum_class: &raw const ENUM_CLASS,
    discriminant: 0,
    _pad: 0,
    name_ptr: b"Red".as_ptr(),
    name_len: 3,
    json_name_ptr: b"red".as_ptr(),
    json_name_len: 3,
};

static ENUM_VARIANTS: [SyncPtr<EnumVariantObject>; 1] = [SyncPtr(&raw const ENUM_VAR_A)];

static ENUM_CLASS: ClassObject = ClassObject {
    header: ObjectHeader::new(tag::CLASS),
    name_ptr: b"Color".as_ptr(),
    name_len: 5,
    package_ptr: b"test".as_ptr(),
    package_len: 4,
    field_count: 0,
    generic_count: 0,
    is_enum: 1,
    has_cleanup: 0,
    is_panic: 0,
    json_omit_nulls: 0,
    _pad: 0,
    fields_ptr: ptr::null(),
    cleanup_fn: None,
    from_json_fn: None,
    to_json_fn: None,
    eq_fn: None,
    to_string_fn: None,
    variants_ptr: ENUM_VARIANTS.as_ptr().cast(),
    variant_count: 1,
};

static TY_ENUM: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Enum,
    flags: 0,
    class: &raw const ENUM_CLASS,
    interface: ptr::null(),
    args_ptr: ptr::null(),
    args_len: 0,
    literal_tag: 0,
    literal_payload: 0,
};

static TY_ENUM_MAP_ARGS: [SyncPtr<TypeObject>; 2] =
    [SyncPtr(&raw const TY_ENUM), SyncPtr(&raw const TY_INT)];
static TY_ENUM_INT_MAP: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Map,
    flags: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_ENUM_MAP_ARGS.as_ptr().cast(),
    args_len: 2,
    literal_tag: 0,
    literal_payload: 0,
};

unsafe extern "C" fn throwing_to_string(
    worker_raw: *mut c_void,
    _inst_hdr: usize,
    _inst_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    w.collect(0);
    w.throw_message("secondary to_string failure");
    unsafe { *out = Value::NULL };
}

unsafe extern "C" fn throwing_from_json(
    worker_raw: *mut c_void,
    _json_hdr: usize,
    _json_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let bad_exc = unsafe { w.alloc_instance(&raw const THROWING_ERR_CLASS) };
    w.set_exception(bad_exc);
    unsafe { *out = Value::NULL };
}

static THROWING_ERR_CLASS: ClassObject = ClassObject {
    header: ObjectHeader::new(tag::CLASS),
    name_ptr: b"BadErr".as_ptr(),
    name_len: 6,
    package_ptr: b"test".as_ptr(),
    package_len: 4,
    field_count: 0,
    generic_count: 0,
    is_enum: 0,
    has_cleanup: 0,
    is_panic: 0,
    json_omit_nulls: 0,
    _pad: 0,
    fields_ptr: ptr::null(),
    cleanup_fn: None,
    from_json_fn: Some(throwing_from_json),
    to_json_fn: None,
    eq_fn: None,
    to_string_fn: Some(throwing_to_string),
    variants_ptr: ptr::null(),
    variant_count: 0,
};

static TY_THROWING_ERR: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Class,
    flags: 0,
    class: &raw const THROWING_ERR_CLASS,
    interface: ptr::null(),
    args_ptr: ptr::null(),
    args_len: 0,
    literal_tag: 0,
    literal_payload: 0,
};

static TY_UNION_FALLBACK_ARGS: [SyncPtr<TypeObject>; 2] = [
    SyncPtr(&raw const TY_THROWING_ERR),
    SyncPtr(&raw const TY_INT),
];
static TY_UNION_FALLBACK: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Union,
    flags: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_UNION_FALLBACK_ARGS.as_ptr().cast(),
    args_len: 2,
    literal_tag: 0,
    literal_payload: 0,
};

#[test]
fn json_parse_and_stringify_with_gc_in_custom_from_json() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let val = unsafe {
        parse_json_value(
            w.as_mut(),
            r#"[{"raw":"alpha"},{"raw":"beta"},{"raw":"gamma"}]"#,
            &raw const TY_CUSTOM_ARRAY,
        )
    }
    .expect("custom from_json parse should succeed");

    assert!(w.runtime.heap.collections() >= 6);
    let r_val = w.push_root(val);
    let rooted = w.get_root(r_val);

    let json_out = unsafe { stringify_json_value(w.as_mut(), rooted, &raw const TY_CUSTOM_ARRAY) }
        .expect("custom to_json stringify should succeed");
    assert_eq!(
        json_out,
        r#"[{"custom_tag":"parsed:alpha"},{"custom_tag":"parsed:beta"},{"custom_tag":"parsed:gamma"}]"#
    );

    let node = unsafe {
        parse_json_value(
            w.as_mut(),
            r#"{"val": 42, "node_label": "root"}"#,
            &raw const TY_NODE,
        )
    }
    .expect("node parse");
    let node_json = unsafe { stringify_json_value(w.as_mut(), node, &raw const TY_NODE) }
        .expect("node stringify");
    assert_eq!(node_json, r#"{"node_label":"root","val":42}"#);
}

#[test]
fn p1_3_and_p1_4_json_enum_map_keys_and_clean_union_fallback() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let map_val =
        unsafe { parse_json_value(w.as_mut(), r#"{"red": 7}"#, &raw const TY_ENUM_INT_MAP) }
            .expect("map<Color, int> should parse");
    let r_map = w.push_root(map_val);
    let red_ev = Value::ptr(
        tag::ENUM_VARIANT,
        (&raw const ENUM_VAR_A).cast_mut().cast::<u8>(),
    );
    let cur_map = w.get_root(r_map);
    assert_eq!(
        unsafe { map_get_or_null(&mut w, cur_map, red_ev).as_int() },
        Some(7)
    );
    let cur_map = w.get_root(r_map);
    let roundtrip =
        unsafe { stringify_json_value(w.as_mut(), cur_map, &raw const TY_ENUM_INT_MAP) }
            .expect("enum map stringify");
    assert_eq!(roundtrip, r#"{"red":7}"#);

    let bad = unsafe { parse_json_value(w.as_mut(), r#"{"blue": 7}"#, &raw const TY_ENUM_INT_MAP) };
    assert!(bad.is_err());

    let union_val = unsafe { parse_json_value(w.as_mut(), "123", &raw const TY_UNION_FALLBACK) }
        .expect("union fallback should succeed after member 0 threw");
    assert_eq!(union_val.as_int(), Some(123));
    assert!(!w.has_exception());
}

// ============================================================================
// 5. CLI Entry Tests
// ============================================================================

unsafe extern "C" fn greet_trampoline(
    worker_raw: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    assert_eq!(argc, 5);
    w.collect(0);

    let slice = unsafe { std::slice::from_raw_parts(args, argc) };
    let name = unsafe { read_str(slice[0]).unwrap_or("?") }.to_string();
    let times = if slice[1].is_omitted() {
        1
    } else {
        slice[1].as_int().unwrap_or(1)
    };
    let custom_tag = if slice[2].is_omitted() {
        "none".to_string()
    } else {
        let inst = slice[2].as_ptr_unchecked().cast::<InstanceObject>();
        let slot0 = unsafe { *InstanceObject::slots_ptr(inst) };
        unsafe { read_str(slot0).unwrap_or("?") }.to_string()
    };
    let verbose = if slice[3].is_omitted() || slice[3].is_null() {
        false
    } else {
        slice[3].as_bool().unwrap_or(false)
    };
    let mode = if slice[4].is_omitted() {
        "default".to_string()
    } else {
        unsafe { read_str(slice[4]).unwrap_or("?") }.to_string()
    };

    let msg = format!("{name} x{times} [{custom_tag}] v={verbose} mode={mode}");
    unsafe { *out = w.alloc_string(&msg) };
}

unsafe extern "C" fn fail_with_gc_ctx_trampoline(
    worker_raw: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let exc = unsafe { w.alloc_instance(&raw const THROWING_ERR_CLASS) };
    let r_exc = w.push_root(exc);
    let ctx = w.alloc_string("preserved-heap-context");
    let cur_exc = w.get_root(r_exc);
    w.pop_roots_to(r_exc);
    w.set_exception_with_context(cur_exc, ctx);
    unsafe { *out = Value::NULL };
}

static LIT_FAST: &[u8] = b"fast";

struct GreetTables {
    _ty_lit_fast: Box<TypeObject>,
    _params: Box<[ExportedParam; 5]>,
    _funcs: Box<[ExportedFunc; 2]>,
    table: ExportTable,
    bad_table: ExportTable,
}

fn make_greet_tables() -> GreetTables {
    let ty_lit_fast = Box::new(TypeObject {
        header: ObjectHeader::new(tag::TYPE),
        kind: TypeKind::LiteralString,
        flags: 0,
        class: ptr::null(),
        interface: ptr::null(),
        args_ptr: ptr::null(),
        args_len: 0,
        literal_tag: LIT_FAST.len(),
        literal_payload: LIT_FAST.as_ptr() as usize,
    });
    let params = Box::new([
        ExportedParam {
            name_ptr: b"name".as_ptr(),
            name_len: 4,
            ty: &raw const TY_STRING,
            has_default: 0,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"times".as_ptr(),
            name_len: 5,
            ty: &raw const TY_INT,
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"custom".as_ptr(),
            name_len: 6,
            ty: &raw const TY_CUSTOM,
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"verbose".as_ptr(),
            name_len: 7,
            ty: &raw const TY_OPT_BOOL,
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"mode".as_ptr(),
            name_len: 4,
            ty: ptr::from_ref(ty_lit_fast.as_ref()),
            has_default: 1,
            _pad: [0; 7],
        },
    ]);
    let funcs = Box::new([
        ExportedFunc {
            name_ptr: b"greet".as_ptr(),
            name_len: 5,
            doc_ptr: b"Greet a user".as_ptr(),
            doc_len: 12,
            trampoline: greet_trampoline,
            params_ptr: params.as_ptr(),
            param_count: 5,
            return_ty: &raw const TY_STRING,
        },
        ExportedFunc {
            name_ptr: b"fail".as_ptr(),
            name_len: 4,
            doc_ptr: b"Always throws".as_ptr(),
            doc_len: 13,
            trampoline: fail_with_gc_ctx_trampoline,
            params_ptr: ptr::null(),
            param_count: 0,
            return_ty: &raw const TY_NULL,
        },
    ]);
    let table = ExportTable {
        version: EXPORT_TABLE_VERSION,
        _pad: 0,
        funcs_ptr: funcs.as_ptr(),
        func_count: 2,
        types_ptr: ptr::null(),
        type_count: 0,
        globals_ptr: ptr::null(),
        global_count: 0,
    };
    let bad_table = ExportTable {
        version: 999,
        _pad: 0,
        funcs_ptr: funcs.as_ptr(),
        func_count: 2,
        types_ptr: ptr::null(),
        type_count: 0,
        globals_ptr: ptr::null(),
        global_count: 0,
    };
    GreetTables {
        _ty_lit_fast: ty_lit_fast,
        _params: params,
        _funcs: funcs,
        table,
        bad_table,
    }
}

static SINGLE_TARGETS: [PackTarget; 1] = [PackTarget {
    subcommand_ptr: b"greet".as_ptr(),
    subcommand_len: 5,
    func_index: 0,
}];

static SINGLE_DISPATCH: PackDispatch = PackDispatch {
    mode: PACK_MODE_SINGLE,
    _pad: 0,
    program_name_ptr: b"greeter".as_ptr(),
    program_name_len: 7,
    targets_ptr: SINGLE_TARGETS.as_ptr(),
    target_count: 1,
};

static SUBCMD_TARGETS: [PackTarget; 2] = [
    PackTarget {
        subcommand_ptr: b"greet".as_ptr(),
        subcommand_len: 5,
        func_index: 0,
    },
    PackTarget {
        subcommand_ptr: b"fail".as_ptr(),
        subcommand_len: 4,
        func_index: 1,
    },
];

static SUBCMD_DISPATCH: PackDispatch = PackDispatch {
    mode: PACK_MODE_SUBCOMMANDS,
    _pad: 0,
    program_name_ptr: b"mycli".as_ptr(),
    program_name_len: 5,
    targets_ptr: SUBCMD_TARGETS.as_ptr(),
    target_count: 2,
};

fn run_cli_with_table(
    table: &ExportTable,
    dispatch: &PackDispatch,
    argv: &[&str],
) -> (i32, String, String) {
    let args: Vec<String> = argv.iter().map(|s| (*s).to_string()).collect();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = unsafe {
        run_packed_cli(
            &args,
            ptr::from_ref(table),
            ptr::from_ref(dispatch),
            ptr::null(),
            ptr::null(),
            None,
            0,
            &mut out,
            &mut err,
        )
    };
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn cli_entry_single_subcommands_defaults_json_args_gc_and_p1_6_edge_cases() {
    let tables = make_greet_tables();
    let run_cli =
        |dispatch: &PackDispatch, argv: &[&str]| run_cli_with_table(&tables.table, dispatch, argv);

    let (code, out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--name", "Ada"]);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out, "Ada x1 [none] v=false mode=default\n");

    let (code, out, err) = run_cli(
        &SINGLE_DISPATCH,
        &[
            "greeter",
            "--name=Grace",
            r#"--custom={"raw":"hopper"}"#,
            "--verbose",
            "--mode",
            "fast",
        ],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out, "Grace x1 [parsed:hopper] v=true mode=fast\n");

    let (code, out, err) = run_cli(
        &SINGLE_DISPATCH,
        &["greeter", "--name", "-h", "--times", "-5"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out, "-h x-5 [none] v=false mode=default\n");

    let (code, _out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--name", "--times", "5"]);
    assert_eq!(code, 2);
    assert!(err.contains("missing value for `--name`"));

    let (code, _out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--name", "A", "--name", "B"]);
    assert_eq!(code, 2);
    assert!(err.contains("duplicate argument `--name`"));

    let (code, out, err) = run_cli(
        &SINGLE_DISPATCH,
        &[
            "greeter",
            "--json-args",
            r#"{"name":"Linus","times":2,"custom":{"raw":"git"}}"#,
        ],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out, "Linus x2 [parsed:git] v=false mode=default\n");

    let (code, _out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--times", "5"]);
    assert_eq!(code, 2);
    assert!(err.contains("missing required parameter `--name`"));

    let (code, _out, err) = run_cli_with_table(
        &tables.bad_table,
        &SINGLE_DISPATCH,
        &["greeter", "--name", "A"],
    );
    assert_eq!(code, 2);
    assert!(err.contains("unsupported export table version"));

    let (code, out, _err) = run_cli(&SUBCMD_DISPATCH, &["mycli", "greet", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("Usage: mycli greet [OPTIONS]"));

    let (code, _out, err) = run_cli(&SUBCMD_DISPATCH, &["mycli", "fail"]);
    assert_eq!(code, 1);
    assert!(err.contains("<unprintable exception>"));
    assert!(err.contains("preserved-heap-context"));
}

// ============================================================================
// 6. Ops, Virtual Dispatch, Cycle Guards, Geometric Sizing, Safepoint Overflow
// ============================================================================

unsafe extern "C" fn node_describe_gc_impl(
    worker_raw: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    assert_eq!(argc, 2);
    w.collect(0);

    let slice = unsafe { std::slice::from_raw_parts(args, argc) };
    let inst = slice[0].as_ptr_unchecked().cast::<InstanceObject>();
    let v = unsafe { (*InstanceObject::slots_ptr(inst)).as_int().unwrap_or(0) };
    let bonus = slice[1].as_int().unwrap_or(0);
    unsafe { *out = Value::int(v + bonus) };
}

static NODE_RULE_METHODS: [SyncPtr<u8>; 1] = [SyncPtr(node_describe_gc_impl as *const u8)];
static NODE_RULE_FIELDS: [u32; 1] = [0];

static IFACE_RULES: [ImplRuleDesc; 1] = [ImplRuleDesc {
    for_class: &raw const NODE_CLASS,
    for_ty: &raw const TY_NODE,
    methods_ptr: NODE_RULE_METHODS.as_ptr().cast(),
    method_count: 1,
    field_offsets_ptr: NODE_RULE_FIELDS.as_ptr(),
    field_count: 1,
}];

static TEST_IFACE: InterfaceObject = InterfaceObject {
    header: ObjectHeader::new(tag::INTERFACE),
    name_ptr: b"Scorable".as_ptr(),
    name_len: 8,
    method_count: 1,
    field_count: 1,
    default_methods_ptr: ptr::null(),
    rules_ptr: IFACE_RULES.as_ptr(),
    rule_count: 1,
};

static TY_IFACE: TypeObject = TypeObject {
    header: ObjectHeader::new(tag::TYPE),
    kind: TypeKind::Interface,
    flags: 0,
    class: ptr::null(),
    interface: &raw const TEST_IFACE,
    args_ptr: ptr::null(),
    args_len: 0,
    literal_tag: 0,
    literal_payload: 0,
};

#[test]
fn ops_strings_arrays_eq_type_tests_and_virtual_dispatch() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let a = w.alloc_string("hello ");
    let ra = w.push_root(a);
    let b = w.alloc_string("world");
    let cur_a = w.get_root(ra);
    let c = unsafe { string_concat(&mut w, cur_a, b) };
    assert_eq!(unsafe { string_len(c) }, 11);
    let expected = w.alloc_string("hello world");
    assert!(unsafe { string_eq(c, expected) });

    let arr = w.alloc_array(0, &raw const TY_INT);
    let r_arr = w.push_root(arr);
    for i in 1..=4 {
        let cur = w.get_root(r_arr);
        unsafe { array_push(&mut w, cur, Value::int(i)) };
    }
    let cur = w.get_root(r_arr);
    unsafe { array_set(&mut w, cur, 1, Value::int(20)) };
    assert_eq!(unsafe { array_get(&mut w, cur, 1).as_int() }, Some(20));
    assert_eq!(unsafe { array_pop(&mut w, cur).as_int() }, Some(4));

    let cur = w.get_root(r_arr);
    let rev = unsafe { array_reverse(&mut w, cur) };
    let r_rev = w.push_root(rev);
    let cur_rev = w.get_root(r_rev);
    let sliced = unsafe { array_slice(&mut w, cur_rev, 0, 2) };
    let r_sliced = w.push_root(sliced);
    let cur_sl = w.get_root(r_sliced);
    let cur_arr = w.get_root(r_arr);
    let combined = unsafe { array_concat(&mut w, cur_sl, cur_arr) };
    let r_comb = w.push_root(combined);
    let sep = w.alloc_string(",");
    let cur_comb = w.get_root(r_comb);
    let joined = unsafe { array_join(&mut w, cur_comb, sep) };
    assert_eq!(unsafe { read_str(joined) }, Some("3,20,1,20,3"));

    let cur_arr = w.get_root(r_arr);
    assert!(unsafe { is_type(&mut w, cur_arr, &raw const TY_INT_ARRAY) });
    assert!(unsafe { is_type(&mut w, Value::float(1.5), &raw const TY_FLOAT) });
    assert!(unsafe { is_type(&mut w, Value::bool(true), &raw const TY_BOOL) });
    let ev = unsafe { parse_json_value(w.as_mut(), r#""red""#, &raw const TY_ENUM).unwrap() };
    assert!(unsafe { is_type(&mut w, ev, &raw const TY_ENUM) });

    let n1 = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let rn1 = w.push_root(n1);
    let n2 = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let rn2 = w.push_root(n2);
    let cur1 = w.get_root(rn1);
    let cur2 = w.get_root(rn2);
    unsafe {
        virtual_field_set(&mut w, cur1, &raw const TEST_IFACE, 0, Value::int(30));
        virtual_field_set(&mut w, cur2, &raw const TEST_IFACE, 0, Value::int(30));
    }
    let cur1 = w.get_root(rn1);
    let cur2 = w.get_root(rn2);
    assert_eq!(
        unsafe { virtual_field_get(&mut w, cur1, &raw const TEST_IFACE, 0).as_int() },
        Some(30)
    );
    assert!(unsafe { is_type(&mut w, cur1, &raw const TY_IFACE) });
    assert!(unsafe { value_eq(&mut w, cur1, cur2) });

    let extra_arg = [Value::int(12)];
    let (h1, p1) = w.get_root(rn1).to_parts();
    let mut call_out = Value::NULL;
    unsafe {
        baml_rt_virtual_call(
            w.as_mut(),
            h1,
            p1,
            &raw const TEST_IFACE,
            0,
            extra_arg.as_ptr(),
            extra_arg.len(),
            &raw mut call_out,
        );
    }
    assert!(!w.has_exception());
    assert_eq!(call_out.as_int(), Some(42));

    let cur1 = w.get_root(rn1);
    let direct_out = unsafe { virtual_call(&mut w, cur1, &raw const TEST_IFACE, 0, &extra_arg) };
    assert_eq!(direct_out.as_int(), Some(42));

    let arr_obj = w.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
    let first = unsafe { *ArrayStorageObject::data_ptr((*arr_obj).storage) };
    assert_eq!(first.as_int(), Some(1));
}

#[test]
fn p1_8_cycle_guards_prevent_stack_overflow() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let n1 = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let r1 = w.push_root(n1);
    let n2 = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
    let r2 = w.push_root(n2);
    unsafe {
        let p1 = w.get_root(r1).as_ptr_unchecked().cast::<InstanceObject>();
        let p2 = w.get_root(r2).as_ptr_unchecked().cast::<InstanceObject>();
        *InstanceObject::slots_ptr(p1).add(0) = Value::int(1);
        *InstanceObject::slots_ptr(p1).add(1) = w.get_root(r1);
        *InstanceObject::slots_ptr(p2).add(0) = Value::int(1);
        *InstanceObject::slots_ptr(p2).add(1) = w.get_root(r2);
    }

    let v1 = w.get_root(r1);
    let rendered = unsafe { format_value_to_string(&mut w, v1) }.expect("cyclic format");
    assert!(rendered.contains("<...>"));

    let v1 = w.get_root(r1);
    let v2 = w.get_root(r2);
    assert!(!unsafe { value_eq(&mut w, v1, v2) });
    assert!(w.take_exception().is_some());

    let v1 = w.get_root(r1);
    let err = unsafe { stringify_json_value(&mut w, v1, &raw const TY_NODE) };
    assert!(err.is_err());
}

#[test]
fn geometric_semi_space_sizing_reuses_spare_and_shrinks_when_live_drops() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4 * 1024);

    for _ in 0..18 {
        let n = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
        w.push_root(n);
    }

    w.collect(0);
    w.collect(0);
    w.collect(0);

    assert_eq!(w.runtime.heap.space_size(), 8 * 1024);
    let addr_a = w.runtime.heap.space_start();
    let (addr_b, spare_size) = unsafe { w.runtime.heap.spare_info() }.expect("spare present");
    assert_eq!(spare_size, 8 * 1024);
    assert_ne!(addr_a, addr_b);

    for _ in 0..10 {
        let n = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
        w.push_root(n);
        w.collect(0);
        assert_eq!(w.runtime.heap.space_size(), 8 * 1024);
        let cur = w.runtime.heap.space_start();
        assert!(cur == addr_a || cur == addr_b);
    }

    // Grow much further, then drop all live roots and verify heap shrinks back toward initial size!
    for _ in 0..200 {
        let n = unsafe { w.alloc_instance(&raw const NODE_CLASS) };
        w.push_root(n);
    }
    w.collect(0);
    w.collect(0);
    let peak = w.runtime.heap.space_size();
    assert!(peak >= 64 * 1024);

    w.pop_roots_to(0);
    w.collect(0);
    w.collect(0);
    assert!(
        w.runtime.heap.space_size() < peak,
        "expected heap space to shrink after live data dropped (peak={peak}, now={})",
        w.runtime.heap.space_size()
    );
}

#[test]
fn safepoint_or_overflow_throws_stack_overflow_panic_when_limit_exceeded() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    // Simulate a task stack limit above current SP (non-poisoned positive limit).
    let fake_high_limit = (usize::MAX >> 1) as *mut u8;
    w.set_stack_limit(fake_high_limit);
    unsafe { baml_rt_safepoint_or_overflow(&raw mut w.header) };
    let (exc, _ctx) = w
        .take_exception()
        .expect("expected StackOverflow panic exception");
    let text = unsafe { read_str(exc) }.unwrap_or("");
    assert!(text.contains("StackOverflow"), "got: {text}");
}

// ============================================================================
// 7. Multi-Threaded Container Stress Tests (Wait-Free Array + Seqlock Map + GC)
// ============================================================================

#[test]
fn eight_thread_wait_free_array_concurrent_readers_writers_and_gc_hammer() {
    const READERS: usize = 4;
    const WRITERS: usize = 4;
    const THREADS: usize = READERS + WRITERS;

    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 128 * 1024);
    let stress = runtime.heap.is_stress_gc();
    let writer_iters = if stress { 30 } else { 400 };

    // Initialize shared ArrayObject in global slot 0 with 16 initial tagged ints.
    {
        let mut init_w = OSWorker::new(Arc::clone(&runtime));
        let arr = init_w.alloc_array(16, &raw const TY_INT);
        init_w.set_global(0, arr);
        for i in 0..16i64 {
            let cur = init_w.get_global(0);
            unsafe { array_push(&mut init_w, cur, Value::int(i * 1000)) };
        }
    }

    let barrier = Arc::new(Barrier::new(THREADS));
    let writers_done = Arc::new(AtomicBool::new(false));
    let total_reads = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::with_capacity(THREADS);

    // 4 Writers: hammer `array_push`, `array_set`, `array_pop` + periodic allocations/GCs.
    for wid in 0..WRITERS {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut w = OSWorker::new(rt);
            bar.wait();
            for i in 0..writer_iters {
                let encoded = i64::try_from((wid + 1) * 1_000_000 + i).unwrap();
                let arr = w.get_global(0);
                unsafe { array_push(&mut w, arr, Value::int(encoded)) };

                let arr = w.get_global(0);
                let len = unsafe { array_len(arr) };
                if len > 4 {
                    unsafe { array_set(&mut w, arr, 0, Value::int(encoded)) };
                    let _ = w.take_exception();
                }

                if i % 3 == 0 {
                    let arr = w.get_global(0);
                    let popped = unsafe { array_pop(&mut w, arr) };
                    assert!(popped.is_null() || popped.as_int().is_some());
                }

                if i % 25 == 0 {
                    let _garbage = w.alloc_string(&format!("arr-garbage-{wid}-{i}"));
                }
            }
        }));
    }

    // 4 Readers: wait-free `array_len` + `array_get` in a tight loop while writers grow/shrink & GC runs!
    for _rid in 0..READERS {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        let done = Arc::clone(&writers_done);
        let reads = Arc::clone(&total_reads);
        handles.push(thread::spawn(move || {
            let mut w = OSWorker::new(rt);
            bar.wait();
            let mut local_reads = 0usize;
            while !done.load(Ordering::Relaxed) {
                w.poll_safepoint();
                let arr = w.get_global(0);
                let len = unsafe { array_len(arr) };
                if len > 0 {
                    let idx = i64::try_from(local_reads % usize::try_from(len).unwrap()).unwrap();
                    let val = unsafe { array_get(&mut w, arr, idx) };
                    if w.take_exception().is_none() {
                        // Every observed element must be a valid untorn INT or NULL (from concurrent pop).
                        assert!(
                            val.as_int().is_some() || val.is_null(),
                            "observed corrupted Value from wait-free array_get: {val:?}"
                        );
                    }
                    local_reads += 1;
                }
            }
            reads.fetch_add(local_reads, Ordering::Relaxed);
        }));
    }

    for h in handles.drain(0..WRITERS) {
        h.join().expect("writer thread must not panic");
    }
    writers_done.store(true, Ordering::Release);
    for h in handles {
        h.join().expect("reader thread must not panic");
    }

    assert!(total_reads.load(Ordering::Relaxed) > 0);
    // Final integrity check on shared array.
    let mut verify_w = OSWorker::new(Arc::clone(&runtime));
    verify_w.collect(0);
    let arr = verify_w.get_global(0);
    let final_len = unsafe { array_len(arr) };
    assert!(final_len > 0);
    for i in 0..final_len {
        let v = unsafe { array_get(&mut verify_w, arr, i) };
        assert!(v.as_int().is_some(), "slot {i} corrupted: {v:?}");
    }
}

#[test]
fn eight_thread_seqlock_map_concurrent_readers_writers_and_gc_hammer() {
    const READERS: usize = 4;
    const WRITERS: usize = 4;
    const THREADS: usize = READERS + WRITERS;

    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 128 * 1024);
    let stress = runtime.heap.is_stress_gc();
    let writer_iters = if stress { 25 } else { 300 };

    // Initialize shared MapObject in global slot 0 with 32 baseline int->int keys.
    {
        let mut init_w = OSWorker::new(Arc::clone(&runtime));
        let map = init_w.alloc_map(8, &raw const TY_INT, &raw const TY_INT);
        init_w.set_global(0, map);
        for k in 0..32i64 {
            let cur = init_w.get_global(0);
            unsafe { map_set(&mut init_w, cur, Value::int(k), Value::int(k * 10)) };
        }
    }

    let barrier = Arc::new(Barrier::new(THREADS));
    let writers_done = Arc::new(AtomicBool::new(false));
    let total_reads = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::with_capacity(THREADS);

    // 4 Writers: insert, update, remove, trigger rehashes & STW GCs!
    for wid in 0..WRITERS {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut w = OSWorker::new(rt);
            bar.wait();
            for i in 0..writer_iters {
                let k = i64::try_from((wid * 512) + (i % 128) + 32).unwrap();
                let v = k * 10;
                let map = w.get_global(0);
                unsafe { map_set(&mut w, map, Value::int(k), Value::int(v)) };

                // Also update a stable baseline key in place (value always stays `base * 10`).
                let base_k = i64::try_from(i % 32).unwrap();
                let map = w.get_global(0);
                unsafe { map_set(&mut w, map, Value::int(base_k), Value::int(base_k * 10)) };

                if i % 4 == 0 {
                    let rem_k = i64::try_from((wid * 512) + ((i / 2) % 128) + 32).unwrap();
                    let map = w.get_global(0);
                    let removed = unsafe { map_remove(&mut w, map, Value::int(rem_k)) };
                    assert!(
                        removed.is_null() || removed.as_int() == Some(rem_k * 10),
                        "unexpected removed value {removed:?} for key {rem_k}"
                    );
                }

                if i % 20 == 0 {
                    let _s = w.alloc_string(&format!("map-churn-{wid}-{i}"));
                }
            }
        }));
    }

    // 4 Readers: lock-free 27-bit header seqlock `map_has`, `map_get_or_null`, `map_get`!
    for _rid in 0..READERS {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        let done = Arc::clone(&writers_done);
        let reads = Arc::clone(&total_reads);
        handles.push(thread::spawn(move || {
            let mut w = OSWorker::new(rt);
            bar.wait();
            let mut local_reads = 0usize;
            while !done.load(Ordering::Relaxed) {
                w.poll_safepoint();
                let base_k = i64::try_from(local_reads % 32).unwrap();
                let map = w.get_global(0);
                assert!(
                    unsafe { map_has(&mut w, map, Value::int(base_k)) },
                    "stable baseline key {base_k} must always be found"
                );
                let map = w.get_global(0);
                let v = unsafe { map_get(&mut w, map, Value::int(base_k)) };
                assert!(!w.has_exception());
                assert_eq!(
                    v.as_int(),
                    Some(base_k * 10),
                    "seqlock read returned inconsistent value for baseline key {base_k}"
                );

                // Probe a dynamically mutated key: must be either absent (NULL) or exact `k * 10`!
                let dyn_k = i64::try_from(32 + (local_reads % 128)).unwrap();
                let map = w.get_global(0);
                let dv = unsafe { map_get_or_null(&mut w, map, Value::int(dyn_k)) };
                assert!(
                    dv.is_null() || dv.as_int() == Some(dyn_k * 10),
                    "seqlock read returned corrupted value {dv:?} for dynamic key {dyn_k}"
                );
                local_reads += 1;
            }
            reads.fetch_add(local_reads, Ordering::Relaxed);
        }));
    }

    for h in handles.drain(0..WRITERS) {
        h.join().expect("map writer thread must not panic");
    }
    writers_done.store(true, Ordering::Release);
    for h in handles {
        h.join().expect("map reader thread must not panic");
    }

    assert!(total_reads.load(Ordering::Relaxed) > 0);
    let mut verify_w = OSWorker::new(Arc::clone(&runtime));
    verify_w.collect(0);
    let map = verify_w.get_global(0);
    for k in 0..32i64 {
        let v = unsafe { map_get(&mut verify_w, map, Value::int(k)) };
        assert!(!verify_w.has_exception());
        assert_eq!(v.as_int(), Some(k * 10));
    }
}

#[test]
fn atomic_value_128_no_tearing_under_multithreaded_contention() {
    use std::cell::UnsafeCell;

    use bex2_heap_types::{
        atomic_cas_value, atomic_load_value, atomic_load_value_relaxed, atomic_store_value,
        atomic_store_value_pub,
    };

    const THREADS: usize = 8;
    const ITERS: usize = 50_000;
    const MAGIC: u64 = 0x1000_0001_0000_0001;

    struct SharedSlot(UnsafeCell<Value>);
    unsafe impl Sync for SharedSlot {}

    let make_pair = |tag_val: u64| -> Value {
        let pay = tag_val.wrapping_mul(MAGIC);
        #[allow(clippy::cast_possible_truncation)]
        Value::from_parts(tag_val as usize, pay as usize)
    };
    let check_untorn = |v: Value| {
        let hdr = v.header.0 as u64;
        let pay = v.payload.0 as u64;
        assert_eq!(
            pay,
            hdr.wrapping_mul(MAGIC),
            "TORN 128-BIT VALUE READ: header={hdr:#018x}, payload={pay:#018x}"
        );
    };

    let slot = Arc::new(SharedSlot(UnsafeCell::new(make_pair(1))));
    let barrier = Arc::new(Barrier::new(THREADS));
    let cas_successes = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::with_capacity(THREADS);
    for tid in 0..THREADS {
        let slot = Arc::clone(&slot);
        let barrier = Arc::clone(&barrier);
        let cas_successes = Arc::clone(&cas_successes);
        handles.push(thread::spawn(move || {
            let ptr = slot.0.get();
            barrier.wait();
            for iter in 0..ITERS {
                let tag_val = ((tid as u64 + 1) << 20) | (iter as u64 + 1);
                let next = make_pair(tag_val);
                match (tid + iter) % 4 {
                    0 => {
                        let cur = unsafe { atomic_load_value(ptr) };
                        check_untorn(cur);
                        match unsafe { atomic_cas_value(ptr, cur, next) } {
                            Ok(prev) => {
                                check_untorn(prev);
                                cas_successes.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(actual) => check_untorn(actual),
                        }
                    }
                    1 => {
                        unsafe { atomic_store_value(ptr, next) };
                        let observed = unsafe { atomic_load_value(ptr) };
                        check_untorn(observed);
                    }
                    _ => {
                        unsafe { atomic_store_value_pub(ptr, next) };
                        let observed = unsafe { atomic_load_value_relaxed(ptr) };
                        check_untorn(observed);
                    }
                }
            }
        }));
    }

    for h in handles {
        h.join().expect("worker thread must not panic");
    }
    let final_val = unsafe { atomic_load_value_relaxed(slot.0.get()) };
    check_untorn(final_val);
    assert!(cas_successes.load(Ordering::Relaxed) > 0);
}

#[test]
fn safepoint_poll_never_throws_stack_overflow_and_restores_limit() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let fake_high_limit = (usize::MAX >> 1) as *mut u8;
    w.set_stack_limit(fake_high_limit);
    // Simulate a poisoned stack limit on a loop backedge poll.
    w.stack_limit_atomic().store(usize::MAX, Ordering::SeqCst);
    unsafe { baml_rt_safepoint_poll(&raw mut w.header) };
    assert!(
        !w.has_exception(),
        "baml_rt_safepoint_poll must never throw StackOverflow"
    );
    assert_eq!(
        w.stack_limit_atomic().load(Ordering::SeqCst),
        fake_high_limit as usize
    );
}

#[test]
fn alloc_string_slice_external_string_roots_parent_across_gc() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let big = "a".repeat(EXTERNAL_STRING_THRESHOLD) + "TARGET_SLICE" + &"z".repeat(64);
    let ext = w.alloc_string(&big);
    assert_eq!(ext.type_id(), tag::EXTERNAL_STRING);

    let (ph, pp) = ext.to_parts();
    let mut out = Value::NULL;
    unsafe {
        baml_rt_alloc_string_slice(
            w.as_mut(),
            ph,
            pp,
            EXTERNAL_STRING_THRESHOLD,
            "TARGET_SLICE".len(),
            &raw mut out,
        );
    }
    assert_eq!(unsafe { read_str(out) }, Some("TARGET_SLICE"));
}

#[test]
fn is_type_guards_cyclic_array_without_stack_overflow() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let arr = w.alloc_array(2, ptr::null());
    let r_arr = w.push_root(arr);
    // Build a self-referential array: a[0] = a.
    let cur = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur, cur) };

    // Construct a cyclic `TypeObject` describing an array of itself (`T = T[]`).
    let mut self_ty_ptr: *const TypeObject = ptr::null();
    let mut arr_ty = TypeObject {
        header: ObjectHeader::new(tag::TYPE),
        kind: TypeKind::Array,
        flags: 0,
        class: ptr::null(),
        interface: ptr::null(),
        args_ptr: &raw const self_ty_ptr,
        args_len: 1,
        literal_tag: 0,
        literal_payload: 0,
    };
    self_ty_ptr = &raw const arr_ty;
    arr_ty.args_ptr = &raw const self_ty_ptr;

    let cur = w.get_root(r_arr);
    // Must terminate cleanly via MAX_RECURSION_DEPTH without overflowing the stack.
    let matched = unsafe { is_type(&mut w, cur, &raw const arr_ty) };
    assert!(!matched);
    w.pop_roots_to(0);
}

#[test]
fn bytes_zeroes_and_string_from_utf8_zero_out_slot_on_throw() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);

    let mut out = Value::int(999);
    unsafe { baml_rt_bytes_zeroes(w.as_mut(), -5, &raw mut out) };
    assert!(w.take_exception().is_some());
    assert!(
        out.is_null(),
        "baml_rt_bytes_zeroes must zero *out on throw"
    );

    let bad_bytes = w.alloc_bytes(&[0xFF, 0xFE, 0xFD]);
    let (bh, bp) = bad_bytes.to_parts();
    let mut out2 = Value::int(123);
    unsafe { baml_rt_string_from_utf8(w.as_mut(), bh, bp, &raw mut out2) };
    assert!(w.take_exception().is_some());
    assert!(
        out2.is_null(),
        "baml_rt_string_from_utf8 must zero *out on throw"
    );
}

#[test]
fn array_pop_does_not_keep_popped_element_alive_past_gc() {
    static POPPED_DROPS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn drop_elem(_data: *mut c_void) {
        POPPED_DROPS.fetch_add(1, Ordering::SeqCst);
    }

    POPPED_DROPS.store(0, Ordering::SeqCst);
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let arr = w.alloc_array(4, ptr::null());
    let r_arr = w.push_root(arr);

    let owned = w.alloc_owned(ptr::null_mut(), Some(drop_elem));
    let cur_arr = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur_arr, owned) };

    // While in array, GC keeps OwnedObject alive.
    w.collect(0);
    assert_eq!(POPPED_DROPS.load(Ordering::SeqCst), 0);

    // Pop and discard the returned Value; next GC clears dead tail slot and drops it!
    let cur_arr = w.get_root(r_arr);
    let _popped = unsafe { array_pop(&mut w, cur_arr) };
    w.collect(0);
    assert_eq!(POPPED_DROPS.load(Ordering::SeqCst), 1);
    w.pop_roots_to(0);
}

#[test]
fn bytes_index_get_set_negative_mask_cow_and_oob() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);

    // 1. Basic reads, negative indexing, and array_len on BytesObject.
    let shared_arc: Arc<[u8]> = Arc::from(&[10u8, 20, 30, 40][..]);
    let b = w.alloc_bytes_from_arc(Arc::clone(&shared_arc));
    let r_b = w.push_root(b);

    assert_eq!(unsafe { array_len(w.get_root(r_b)) }, 4);
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 0) }, Value::int(10));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 3) }, Value::int(40));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, -1) }, Value::int(40));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, -4) }, Value::int(10));
    assert!(!w.has_exception());

    // 2. Write with `& 0xff` masking (both > 255 and negative) and COW safety when Arc is shared.
    let cur = w.get_root(r_b);
    unsafe { array_set(&mut w, cur, 1, Value::int(0x1ab)) };
    assert!(!w.has_exception());
    let cur = w.get_root(r_b);
    unsafe { array_set(&mut w, cur, -1, Value::int(-1)) };
    assert!(!w.has_exception());

    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 1) }, Value::int(0xab));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 3) }, Value::int(255));
    // Original shared Arc must remain untouched thanks to copy-on-write!
    assert_eq!(&*shared_arc, &[10u8, 20, 30, 40]);

    // 3. Out-of-bounds read & write throw IndexOutOfBounds.
    let cur = w.get_root(r_b);
    let _ = unsafe { array_get(&mut w, cur, 4) };
    assert!(w.take_exception().is_some());

    let cur = w.get_root(r_b);
    let _ = unsafe { array_get(&mut w, cur, -5) };
    assert!(w.take_exception().is_some());

    let cur = w.get_root(r_b);
    unsafe { array_set(&mut w, cur, 99, Value::int(1)) };
    assert!(w.take_exception().is_some());

    w.pop_roots_to(0);
}

#[test]
fn bytes_to_string_lossy_decodes_utf8_and_replaces_invalid() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);

    // Valid UTF-8
    let ok = w.alloc_bytes("hello 世界".as_bytes());
    let (h, p) = ok.to_parts();
    let mut out = Value::NULL;
    unsafe { baml_rt_bytes_to_string_lossy(w.as_mut(), h, p, &raw mut out) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(out) }, Some("hello 世界"));

    // Empty bytes
    let empty = w.alloc_bytes(&[]);
    let (eh, ep) = empty.to_parts();
    let mut out_empty = Value::NULL;
    unsafe { baml_rt_bytes_to_string_lossy(w.as_mut(), eh, ep, &raw mut out_empty) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(out_empty) }, Some(""));

    // Invalid UTF-8 bytes -> U+FFFD replacement character
    let bad = w.alloc_bytes(&[b'a', 0x80, b'b']);
    let (bh, bp) = bad.to_parts();
    let mut out_bad = Value::NULL;
    unsafe { baml_rt_bytes_to_string_lossy(w.as_mut(), bh, bp, &raw mut out_bad) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(out_bad) }, Some("a\u{FFFD}b"));
}

#[test]
fn json_typed_errors_throw_registered_parse_decode_and_serialization_classes() {
    static PARSE_CLS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: b"ParseError".as_ptr(),
        name_len: 10,
        package_ptr: b"baml".as_ptr(),
        package_len: 4,
        generic_count: 0,
        field_count: 1,
        is_enum: 0,
        has_cleanup: 0,
        is_panic: 0,
        fields_ptr: ptr::null(),
        json_omit_nulls: 0,
        _pad: 0,
        cleanup_fn: None,
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variants_ptr: ptr::null(),
        variant_count: 0,
    };
    static DECODE_CLS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: b"DecodeError".as_ptr(),
        name_len: 11,
        package_ptr: b"baml".as_ptr(),
        package_len: 4,
        generic_count: 0,
        field_count: 2,
        is_enum: 0,
        has_cleanup: 0,
        is_panic: 0,
        fields_ptr: ptr::null(),
        json_omit_nulls: 0,
        _pad: 0,
        cleanup_fn: None,
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variants_ptr: ptr::null(),
        variant_count: 0,
    };
    static SER_CLS: ClassObject = ClassObject {
        header: ObjectHeader::new(tag::CLASS),
        name_ptr: b"SerializationError".as_ptr(),
        name_len: 18,
        package_ptr: b"baml".as_ptr(),
        package_len: 4,
        generic_count: 0,
        field_count: 3,
        is_enum: 0,
        has_cleanup: 0,
        is_panic: 0,
        fields_ptr: ptr::null(),
        json_omit_nulls: 0,
        _pad: 0,
        cleanup_fn: None,
        from_json_fn: None,
        to_json_fn: None,
        eq_fn: None,
        to_string_fn: None,
        variants_ptr: ptr::null(),
        variant_count: 0,
    };

    static INT_TY: TypeObject = prim_type(TypeKind::Int);
    static ARR_INT_ELEM: SyncPtr<TypeObject> = SyncPtr(&raw const INT_TY);
    static ARR_INT_TY: TypeObject = TypeObject {
        header: ObjectHeader::new(tag::TYPE),
        kind: TypeKind::Array,
        flags: 0,
        class: ptr::null(),
        interface: ptr::null(),
        args_ptr: (&raw const ARR_INT_ELEM).cast(),
        args_len: 1,
        literal_tag: 0,
        literal_payload: 0,
    };

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    unsafe {
        baml_rt_register_json_error_classes(
            w.as_mut(),
            &raw const PARSE_CLS,
            &raw const DECODE_CLS,
            &raw const SER_CLS,
        );
    }

    // 1. Syntax error -> ParseError { message }
    let bad_json = w.alloc_string("{bad");
    let (h, p) = bad_json.to_parts();
    let mut out = Value::NULL;
    unsafe { baml_rt_json_parse(w.as_mut(), h, p, &raw const INT_TY, &raw mut out) };
    let (exc, _) = w.take_exception().expect("syntax error must throw");
    assert_eq!(exc.type_id(), tag::INSTANCE);
    let inst = exc.as_ptr_unchecked().cast::<InstanceObject>();
    assert_eq!(unsafe { (*inst).class }, &raw const PARSE_CLS);
    let msg = unsafe { *InstanceObject::slots_ptr(inst) };
    assert!(unsafe { read_str(msg) }.is_some_and(|s| !s.is_empty()));

    // 2. Shape mismatch in array element -> DecodeError { message, path: "[1]" }
    let bad_shape = w.alloc_string("[1, \"oops\"]");
    let (h2, p2) = bad_shape.to_parts();
    unsafe { baml_rt_json_parse(w.as_mut(), h2, p2, &raw const ARR_INT_TY, &raw mut out) };
    let (exc2, _) = w.take_exception().expect("shape mismatch must throw");
    assert_eq!(exc2.type_id(), tag::INSTANCE);
    let inst2 = exc2.as_ptr_unchecked().cast::<InstanceObject>();
    assert_eq!(unsafe { (*inst2).class }, &raw const DECODE_CLS);
    let path2 = unsafe { *InstanceObject::slots_ptr(inst2).add(1) };
    assert_eq!(unsafe { read_str(path2) }, Some("[1]"));

    // 3. Serialization error on non-finite float -> SerializationError { message, path: "", reason: "non_finite" }
    let nan_val = Value::float(f64::NAN);
    let (nh, np) = nan_val.to_parts();
    unsafe { baml_rt_json_stringify(w.as_mut(), nh, np, ptr::null(), &raw mut out) };
    let (exc3, _) = w.take_exception().expect("NaN stringify must throw");
    assert_eq!(exc3.type_id(), tag::INSTANCE);
    let inst3 = exc3.as_ptr_unchecked().cast::<InstanceObject>();
    assert_eq!(unsafe { (*inst3).class }, &raw const SER_CLS);
    let reason3 = unsafe { *InstanceObject::slots_ptr(inst3).add(2) };
    assert_eq!(unsafe { read_str(reason3) }, Some("non_finite"));
}
