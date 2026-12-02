//! Comprehensive tests & adversarial regression suite for `baml_runtime`:
//! Cheney GC, slice settling, stack maps, maps, JSON (with GC-triggering `from_json_fn`),
//! virtual dispatch, cross-platform C-ABI, cycle guards, and `cli_entry`.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use baml_runtime::{
    cli_entry::run_packed_cli,
    heap::{StackMaps, object_byte_size},
    json::{parse_json_value, stringify_json_value},
    mutator::{Mutator, baml_rt_collect},
    ops::{
        array_concat, array_get, array_join, array_len, array_pop, array_push, array_reverse,
        array_set, array_slice, baml_rt_virtual_call, format_value_to_string, hash_value, is_type,
        map_get, map_get_or_null, map_has, map_keys, map_len, map_remove, map_set, map_values,
        read_str, string_concat, string_eq, string_len, string_slice, value_eq, virtual_call,
        virtual_field_get, virtual_field_set,
    },
};
use baml_runtime_abi::{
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
        _pad: 0,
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
    _pad: 0,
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
    _pad: 0,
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
    _pad: 0,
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
    _pad: 0,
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
    let mut m = Mutator::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 512);
    let initial_space_start = m.heap.space.start as usize;

    let node_a = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let ra = m.push_root(node_a);
    let node_b = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let rb = m.push_root(node_b);
    let shared_str = m.alloc_string("shared-payload");
    let rs = m.push_root(shared_str);

    unsafe {
        let a_ptr = m.get_root(ra).as_ptr_unchecked().cast::<InstanceObject>();
        let b_ptr = m.get_root(rb).as_ptr_unchecked().cast::<InstanceObject>();
        let s_val = m.get_root(rs);
        let a_slots = InstanceObject::slots_ptr(a_ptr);
        *a_slots.add(0) = Value::int(11);
        *a_slots.add(1) = m.get_root(rb);
        *a_slots.add(2) = s_val;

        let b_slots = InstanceObject::slots_ptr(b_ptr);
        *b_slots.add(0) = Value::int(22);
        *b_slots.add(1) = m.get_root(ra);
        *b_slots.add(2) = s_val;
    }

    m.set_global(0, m.get_root(ra));
    m.pop_roots_to(0);

    let cell = m.alloc_cell(Value::int(999));
    let r_cell = m.push_root(cell);
    let c_val = m.get_root(r_cell);
    let clo = m.alloc_closure(0x1234 as *const u8, ptr::null(), 7, &[c_val]);
    m.set_global(1, clo);
    m.pop_roots_to(0);

    let before_drops = OWNED_DROPS.load(Ordering::SeqCst);
    let live_owned = m.alloc_owned(ptr::null_mut(), Some(count_owned_drop));
    let r_owned = m.push_root(live_owned);
    for _ in 0..10 {
        let _dead = m.alloc_owned(ptr::null_mut(), Some(count_owned_drop));
    }

    let arr = m.alloc_array(2, &raw const TY_STRING);
    let r_arr = m.push_root(arr);
    for i in 0..120 {
        let s = m.alloc_string(&format!("item-{i:04}"));
        let cur_arr = m.get_root(r_arr);
        unsafe { array_push(&mut m, cur_arr, s) };
    }

    unsafe { baml_rt_collect(m.as_mut()) };

    assert!(m.heap.collections >= 2, "expected multiple GC cycles");
    assert!(m.heap.space.size > 512, "expected semi-space to grow");
    assert_ne!(
        m.heap.space.start as usize, initial_space_start,
        "active space should have moved"
    );

    let a = m.get_global(0);
    assert!(m.heap.space.contains(a.payload.0));
    unsafe {
        let a_ptr = a.as_ptr_unchecked().cast::<InstanceObject>();
        let a_slots = InstanceObject::slots_ptr(a_ptr);
        assert_eq!((*a_slots.add(0)).as_int(), Some(11));
        let b = *a_slots.add(1);
        assert!(m.heap.space.contains(b.payload.0));
        let b_ptr = b.as_ptr_unchecked().cast::<InstanceObject>();
        let b_slots = InstanceObject::slots_ptr(b_ptr);
        assert_eq!((*b_slots.add(0)).as_int(), Some(22));
        assert_eq!((*b_slots.add(1)).payload.0, a.payload.0);
        let la = *a_slots.add(2);
        let lb = *b_slots.add(2);
        assert_eq!(la.payload.0, lb.payload.0);
        assert_eq!(read_str(la), Some("shared-payload"));
    }

    let clo_val = m.get_global(1);
    assert_eq!(clo_val.type_id(), tag::CLOSURE);
    assert_eq!(clo_val.header.payload_27(), 7);
    unsafe {
        let clo_ptr = clo_val.as_ptr_unchecked().cast::<ClosureObject>();
        let cap0 = *ClosureObject::captures_ptr(clo_ptr);
        assert_eq!(cap0.type_id(), tag::CELL);
        let cell_ptr = cap0.as_ptr_unchecked().cast::<CellObject>();
        assert_eq!((*cell_ptr).value.as_int(), Some(999));
    }

    let cur_arr = m.get_root(r_arr);
    assert_eq!(unsafe { array_len(cur_arr) }, 120);
    for i in 0..120 {
        let elem = unsafe { array_get(&mut m, cur_arr, i) };
        assert_eq!(
            unsafe { read_str(elem) },
            Some(format!("item-{i:04}").as_str())
        );
    }

    let after_drops = OWNED_DROPS.load(Ordering::SeqCst);
    assert_eq!(after_drops - before_drops, 10);
    assert!(m.heap.space.contains(m.get_root(r_owned).payload.0));
}

#[test]
fn string_slice_settling_flattens_orphan_and_preserves_pinned_parent() {
    let mut m = Mutator::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 64 * 1024);

    // Case 1: orphan slice much smaller than parent -> flattens to tag::STRING!
    let big_parent =
        m.alloc_string("abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    let small_slice = unsafe { string_slice(&mut m, big_parent, 5, 10) };
    assert_eq!(small_slice.type_id(), tag::STRING_SLICE);
    assert_eq!(unsafe { read_str(small_slice) }, Some("fghij"));

    m.set_global(0, small_slice);
    m.collect(0);

    let settled = m.get_global(0);
    assert_eq!(
        settled.type_id(),
        tag::STRING,
        "orphan slice smaller than parent should flatten into a StringObject with tag STRING"
    );
    assert_eq!(unsafe { read_str(settled) }, Some("fghij"));

    // Case 2: parent IS directly rooted -> slice stays STRING_SLICE pointing to relocated parent.
    let pinned_parent = m.alloc_string("hello-world-pinned-parent");
    let r_parent = m.push_root(pinned_parent);
    let cur_parent = m.get_root(r_parent);
    let pinned_slice = unsafe { string_slice(&mut m, cur_parent, 6, 11) };
    m.set_global(1, pinned_slice);
    m.collect(0);

    let after_slice = m.get_global(1);
    let after_parent = m.get_root(r_parent);
    assert_eq!(after_slice.type_id(), tag::STRING_SLICE);
    assert_eq!(unsafe { read_str(after_slice) }, Some("world"));
    unsafe {
        let s_obj = after_slice.as_ptr_unchecked().cast::<StringSliceObject>();
        assert_eq!((*s_obj).parent as usize, after_parent.payload.0);
    }
}

/// P0-1 regression: parent `byte_len = 49` (`alloc_size` = 80B) with 3 live 16-byte slices
/// (combined `alloc_size` = 3 * 32 = 96B > 80B) inside a tight space must NOT overflow to-space!
#[test]
fn p0_1_slice_settling_tight_space_never_overflows() {
    // Tight initial space: parent (80B) + 3 slices (3 * 32B = 96B) = 176B exact!
    let mut m = Mutator::with_initial_heap_size(3, StackMaps::empty(), ptr::null(), 176);
    m.heap.stress_gc = false; // test exact 176B tight-fit copy_into!

    let parent_text = "0123456789abcdef0123456789abcdef0123456789abcdef!"; // 49 bytes
    assert_eq!(parent_text.len(), 49);
    let parent = m.alloc_string(parent_text);
    let r_parent = m.push_root(parent);

    let cur_p = m.get_root(r_parent);
    let s0 = unsafe { string_slice(&mut m, cur_p, 0, 16) };
    m.set_global(0, s0);
    let cur_p = m.get_root(r_parent);
    let s1 = unsafe { string_slice(&mut m, cur_p, 16, 32) };
    m.set_global(1, s1);
    let cur_p = m.get_root(r_parent);
    let s2 = unsafe { string_slice(&mut m, cur_p, 32, 48) };
    m.set_global(2, s2);

    // Drop direct root to parent so ONLY the 3 slices keep it reachable!
    m.pop_roots_to(0);

    // Must succeed without overflowing the 176B to-space: keeps parent (80B) instead of 3*32B (96B)!
    m.collect(0);

    for (idx, expected) in [
        (0, "0123456789abcdef"),
        (1, "0123456789abcdef"),
        (2, "0123456789abcdef"),
    ] {
        let v = m.get_global(idx);
        assert_eq!(v.type_id(), tag::STRING_SLICE);
        assert_eq!(unsafe { read_str(v) }, Some(expected));
    }
}

// ============================================================================
// 2. StackMaps, P0-6 MapIndex, P0-7/P0-8 Hashing, P0-9 Exhaustive Tags, P0-10 Cleanup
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
    let mut m = Mutator::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let idx = m.alloc_map_index(1);
    assert_eq!(unsafe { (*idx).bucket_count }, 2);
    m.set_global(0, Value::ptr(tag::MAP_INDEX, idx.cast::<u8>()));
    m.collect(0);
    let relocated = m.get_global(0).as_ptr_unchecked().cast::<MapIndexObject>();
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

    let mut m = Mutator::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4096);

    // Simulated static `.rodata` StringObject allocated outside `m.heap.space`.
    let static_s = StaticString {
        header: ObjectHeader::new(tag::STRING), // uncached hash = 0
        byte_len: 5,
        bytes: *b"hello\0\0\0\0\0\0\0\0\0\0\0",
    };
    let static_val = Value::ptr(tag::STRING, (&raw const static_s).cast_mut().cast::<u8>());
    let heap_val = m.alloc_string("hello");

    let h_static = unsafe { hash_value(&m, static_val) }.expect("static string hashable");
    let h_heap = unsafe { hash_value(&m, heap_val) }.expect("heap string hashable");
    assert_eq!(h_static, h_heap);
    // Static string header must remain UNMODIFIED (never written to .rodata!).
    assert_eq!(static_s.header.payload_27(), 0);
    // Heap string header DOES get cached!
    let heap_obj = heap_val.as_ptr_unchecked().cast::<StringObject>();
    assert_ne!(unsafe { (*heap_obj).header.payload_27() }, 0);

    // Unhashable object (InstanceObject) must return Err and throw on map_set!
    let inst = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let r_inst = m.push_root(inst);
    assert!(unsafe { hash_value(&m, m.get_root(r_inst)) }.is_err());

    let map = m.alloc_map(0, &raw const TY_UNKNOWN, &raw const TY_INT);
    let r_map = m.push_root(map);
    let cur_map = m.get_root(r_map);
    let cur_inst = m.get_root(r_inst);
    unsafe { map_set(&mut m, cur_map, cur_inst, Value::int(1)) };
    assert!(m.take_exception().is_some());
}

#[test]
fn p0_9_all_heap_tags_exhaustively_handled_by_gc() {
    // Allocate a zeroed 16-byte-aligned buffer big enough for any fixed-header object.
    #[repr(C, align(16))]
    struct DummyObj([u64; 32]);
    let mut buf = DummyObj([0; 32]);
    let addr = (&raw mut buf) as usize;

    for id in tag::FIRST_HEAP_TAG..tag::TAGS_END {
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

static CLEANUP_CALLS: AtomicUsize = AtomicUsize::new(0);
static CLEANUP_NON_NULL_MUTATOR: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn test_instance_cleanup(mutator_raw: *mut c_void, _obj: *mut u8) {
    CLEANUP_CALLS.fetch_add(1, Ordering::SeqCst);
    if !mutator_raw.is_null() {
        CLEANUP_NON_NULL_MUTATOR.fetch_add(1, Ordering::SeqCst);
        // Verify we can safely allocate inside cleanup_fn without aliasing UB!
        let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
        let _ = m.alloc_string("cleanup-ran");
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
fn p0_10_cleanup_fn_receives_valid_mutator_on_gc_and_drop() {
    let before = CLEANUP_CALLS.load(Ordering::SeqCst);
    let before_non_null = CLEANUP_NON_NULL_MUTATOR.load(Ordering::SeqCst);
    {
        let mut m = Mutator::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
        let live = unsafe { m.alloc_instance(&raw const CLEANUP_CLASS) };
        m.set_global(0, live);
        let _dead = unsafe { m.alloc_instance(&raw const CLEANUP_CLASS) };
        m.collect(0);
        // Dead instance cleaned up during GC with valid non-null mutator!
        assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 1);
        assert_eq!(
            CLEANUP_NON_NULL_MUTATOR.load(Ordering::SeqCst) - before_non_null,
            1
        );
    }
    // Live instance cleaned up during `Drop for Mutator` with valid non-null mutator!
    assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 2);
    assert_eq!(
        CLEANUP_NON_NULL_MUTATOR.load(Ordering::SeqCst) - before_non_null,
        2
    );
}

// ============================================================================
// 3. Map Insertion Order, Collisions, Removal, Rehash & GC Test
// ============================================================================

#[test]
fn map_insertion_order_rehash_delete_and_gc() {
    let mut m = Mutator::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let map = m.alloc_map(0, &raw const TY_STRING, &raw const TY_INT);
    m.set_global(0, map);

    for i in 0..40 {
        let k = m.alloc_string(&format!("key_{i:02}"));
        let cur_map = m.get_global(0);
        unsafe { map_set(&mut m, cur_map, k, Value::int(i * 10)) };
    }
    assert_eq!(unsafe { map_len(m.get_global(0)) }, 40);

    let k5 = m.alloc_string("key_05");
    let cur_map = m.get_global(0);
    unsafe { map_set(&mut m, cur_map, k5, Value::int(555)) };
    assert_eq!(unsafe { map_len(m.get_global(0)) }, 40);

    for i in (0..40).step_by(2) {
        let k = m.alloc_string(&format!("key_{i:02}"));
        let cur_map = m.get_global(0);
        let removed = unsafe { map_remove(&mut m, cur_map, k) };
        assert_eq!(removed.as_int(), Some(i * 10));
    }
    assert_eq!(unsafe { map_len(m.get_global(0)) }, 20);

    m.collect(0);

    let cur_map = m.get_global(0);
    let keys_arr = unsafe { map_keys(&mut m, cur_map) };
    let r_keys = m.push_root(keys_arr);
    let cur_map = m.get_global(0);
    let vals_arr = unsafe { map_values(&mut m, cur_map) };
    let r_vals = m.push_root(vals_arr);

    assert_eq!(unsafe { array_len(m.get_root(r_keys)) }, 20);
    for idx in 0..20i64 {
        let orig = idx * 2 + 1;
        let k_arr = m.get_root(r_keys);
        let v_arr = m.get_root(r_vals);
        let k = unsafe { array_get(&mut m, k_arr, idx) };
        let v = unsafe { array_get(&mut m, v_arr, idx) };
        assert_eq!(
            unsafe { read_str(k) },
            Some(format!("key_{orig:02}").as_str())
        );
        let expected = if orig == 5 { 555 } else { orig * 10 };
        assert_eq!(v.as_int(), Some(expected));
    }

    let missing = m.alloc_string("does_not_exist");
    assert!(!unsafe { map_has(&m, m.get_global(0), missing) });
    assert!(unsafe { map_get_or_null(&m, m.get_global(0), missing).is_null() });
    let cur_map = m.get_global(0);
    let _ = unsafe { map_get(&mut m, cur_map, missing) };
    assert!(m.take_exception().is_some());
}

// ============================================================================
// 4. JSON Parse & Stringify + Custom `from_json_fn` / `to_json_fn` + P1-3/P1-4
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
    mutator_raw: *mut c_void,
    json_hdr: usize,
    json_pay: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    let json_val = Value::from_parts(json_hdr, json_pay);
    let mark = m.root_mark();
    let r_json = m.push_root(json_val);

    // Force an immediate Cheney GC cycle right inside FromJson!
    m.collect(0);

    let key = m.alloc_string("raw");
    let cur_json = m.get_root(r_json);
    let raw_val = unsafe { map_get_or_null(m, cur_json, key) };
    let raw_str = unsafe { read_str(raw_val).unwrap_or("missing") }.to_string();

    let inst = unsafe { m.alloc_instance(&raw const CUSTOM_CLASS) };
    let r_inst = m.push_root(inst);
    let transformed = m.alloc_string(&format!("parsed:{raw_str}"));

    let r_trans = m.push_root(transformed);
    m.collect(0);

    let inst_val = m.get_root(r_inst);
    let trans_val = m.get_root(r_trans);
    unsafe {
        let ptr = inst_val.as_ptr_unchecked().cast::<InstanceObject>();
        *InstanceObject::slots_ptr(ptr) = trans_val;
        *out = inst_val;
    }
    m.pop_roots_to(mark);
}

unsafe extern "C" fn custom_to_json(
    mutator_raw: *mut c_void,
    inst_hdr: usize,
    inst_pay: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    let instance = Value::from_parts(inst_hdr, inst_pay);
    let mark = m.root_mark();
    let r_inst = m.push_root(instance);

    let map = m.alloc_map(2, &raw const TY_STRING, &raw const TY_STRING);
    let r_map = m.push_root(map);
    let key = m.alloc_string("custom_tag");
    let r_key = m.push_root(key);

    let cur_inst = m
        .get_root(r_inst)
        .as_ptr_unchecked()
        .cast::<InstanceObject>();
    let field_val = unsafe { *InstanceObject::slots_ptr(cur_inst) };
    let cur_map = m.get_root(r_map);
    let cur_key = m.get_root(r_key);
    unsafe { map_set(m, cur_map, cur_key, field_val) };

    unsafe { *out = m.get_root(r_map) };
    m.pop_roots_to(mark);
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
    _pad: 0,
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
    _pad: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_CUSTOM_ARR_ARGS.as_ptr().cast(),
    args_len: 1,
    literal_tag: 0,
    literal_payload: 0,
};

// Enum Color { Red @json("red") }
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
    _pad: 0,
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
    _pad: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_ENUM_MAP_ARGS.as_ptr().cast(),
    args_len: 2,
    literal_tag: 0,
    literal_payload: 0,
};

// Throwing class whose `to_string_fn` ALSO throws (P1-3 & P0-3 test!)
unsafe extern "C" fn throwing_to_string(
    mutator_raw: *mut c_void,
    _inst_hdr: usize,
    _inst_pay: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    m.collect(0); // also force GC!
    m.throw_message("secondary to_string failure");
    unsafe { *out = Value::NULL };
}

unsafe extern "C" fn throwing_from_json(
    mutator_raw: *mut c_void,
    _json_hdr: usize,
    _json_pay: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    let bad_exc = unsafe { m.alloc_instance(&raw const THROWING_ERR_CLASS) };
    m.set_exception(bad_exc);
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
    _pad: 0,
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
    _pad: 0,
    class: ptr::null(),
    interface: ptr::null(),
    args_ptr: TY_UNION_FALLBACK_ARGS.as_ptr().cast(),
    args_len: 2,
    literal_tag: 0,
    literal_payload: 0,
};

#[test]
fn json_parse_and_stringify_with_gc_in_custom_from_json() {
    let mut m = Mutator::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let val = unsafe {
        parse_json_value(
            m.as_mut(),
            r#"[{"raw":"alpha"},{"raw":"beta"},{"raw":"gamma"}]"#,
            &raw const TY_CUSTOM_ARRAY,
        )
    }
    .expect("custom from_json parse should succeed");

    assert!(m.heap.collections >= 6, "each element triggers 2 GC cycles");
    let r_val = m.push_root(val);
    let rooted = m.get_root(r_val);

    let json_out = unsafe { stringify_json_value(m.as_mut(), rooted, &raw const TY_CUSTOM_ARRAY) }
        .expect("custom to_json stringify should succeed");
    assert_eq!(
        json_out,
        r#"[{"custom_tag":"parsed:alpha"},{"custom_tag":"parsed:beta"},{"custom_tag":"parsed:gamma"}]"#
    );

    // Standard class with json_name + json_omit_nulls.
    let node = unsafe {
        parse_json_value(
            m.as_mut(),
            r#"{"val": 42, "node_label": "root"}"#,
            &raw const TY_NODE,
        )
    }
    .expect("node parse");
    let node_json = unsafe { stringify_json_value(m.as_mut(), node, &raw const TY_NODE) }
        .expect("node stringify");
    assert_eq!(node_json, r#"{"node_label":"root","val":42}"#);
}

/// P1-3 & P1-4 regression: `map<Enum, int>` JSON parsing (strict key validation) +
/// union with throwing `from_json_fn` member clears secondary exception cleanly!
#[test]
fn p1_3_and_p1_4_json_enum_map_keys_and_clean_union_fallback() {
    let mut m = Mutator::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    // Valid enum map key ("red" -> Color::Red).
    let map_val =
        unsafe { parse_json_value(m.as_mut(), r#"{"red": 7}"#, &raw const TY_ENUM_INT_MAP) }
            .expect("map<Color, int> should parse");
    let r_map = m.push_root(map_val);
    let red_ev = Value::ptr(
        tag::ENUM_VARIANT,
        (&raw const ENUM_VAR_A).cast_mut().cast::<u8>(),
    );
    assert_eq!(
        unsafe { map_get_or_null(&m, m.get_root(r_map), red_ev).as_int() },
        Some(7)
    );
    let cur_map = m.get_root(r_map);
    let roundtrip =
        unsafe { stringify_json_value(m.as_mut(), cur_map, &raw const TY_ENUM_INT_MAP) }
            .expect("enum map stringify");
    assert_eq!(roundtrip, r#"{"red":7}"#);

    // Invalid enum map key must fail cleanly (NOT silently become a string key!).
    let bad = unsafe { parse_json_value(m.as_mut(), r#"{"blue": 7}"#, &raw const TY_ENUM_INT_MAP) };
    assert!(bad.is_err());

    // Union where member 0's `from_json_fn` throws an error whose `to_string_fn` ALSO throws:
    // member 1 (`int`) succeeds AND `m.has_exception()` must be false afterwards!
    let union_val = unsafe { parse_json_value(m.as_mut(), "123", &raw const TY_UNION_FALLBACK) }
        .expect("union fallback should succeed after member 0 threw");
    assert_eq!(union_val.as_int(), Some(123));
    assert!(
        !m.has_exception(),
        "secondary exception from throwing to_string_fn must be cleared"
    );
}

// ============================================================================
// 5. CLI Entry Tests (P0-2, P0-3, P1-6 regressions included!)
// ============================================================================

unsafe extern "C" fn greet_trampoline(
    mutator_raw: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    assert_eq!(argc, 5);

    // P0-2 regression: trigger GC *BEFORE* reading ANY argument from `args`!
    // If `call_args` weren't rooted in place via external Value roots, reading
    // `args[0]` or `args[2]` after `m.collect(0)` would dereference stale from-space!
    m.collect(0);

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
    unsafe { *out = m.alloc_string(&msg) };
}

unsafe extern "C" fn fail_with_gc_ctx_trampoline(
    mutator_raw: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    // P0-3 regression: throw an exception whose `to_string_fn` triggers GC + throws,
    // accompanied by a heap-allocated `ctx` string that MUST survive GC!
    let exc = unsafe { m.alloc_instance(&raw const THROWING_ERR_CLASS) };
    let r_exc = m.push_root(exc);
    let ctx = m.alloc_string("preserved-heap-context");
    let cur_exc = m.get_root(r_exc);
    m.pop_roots_to(r_exc);
    m.set_exception_with_context(cur_exc, ctx);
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
        _pad: 0,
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

    // 1. Single mode with `--param value` and defaulted params (trampoline forces GC before reading args!).
    let (code, out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--name", "Ada"]);
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out, "Ada x1 [none] v=false mode=default\n");

    // 2. `--custom` triggers GC mid-parse while `--times` is omitted + bare `--verbose` (`bool?`) + bare `--mode fast` (`LiteralString`)!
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

    // 3. P1-6: `--name -h` treats `-h` as value, NOT help; `--times -5` accepts negative int!
    let (code, out, err) = run_cli(
        &SINGLE_DISPATCH,
        &["greeter", "--name", "-h", "--times", "-5"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(out, "-h x-5 [none] v=false mode=default\n");

    // 4. P1-6: `--name --times 5` rejects missing value before next `--flag`!
    let (code, _out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--name", "--times", "5"]);
    assert_eq!(code, 2);
    assert!(err.contains("missing value for `--name`"));

    // 5. P1-6: duplicate `--name` rejected (exit 2).
    let (code, _out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--name", "A", "--name", "B"]);
    assert_eq!(code, 2);
    assert!(err.contains("duplicate argument `--name`"));

    // 6. `--json-args` support.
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

    // 7. Missing required param -> exit 2.
    let (code, _out, err) = run_cli(&SINGLE_DISPATCH, &["greeter", "--times", "5"]);
    assert_eq!(code, 2);
    assert!(err.contains("missing required parameter `--name`"));

    // 8. Bad export table version -> exit 2.
    let (code, _out, err) = run_cli_with_table(
        &tables.bad_table,
        &SINGLE_DISPATCH,
        &["greeter", "--name", "A"],
    );
    assert_eq!(code, 2);
    assert!(err.contains("unsupported export table version"));

    // 9. Subcommands mode `--help` includes subcommand name in usage!
    let (code, out, _err) = run_cli(&SUBCMD_DISPATCH, &["mycli", "greet", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("Usage: mycli greet [OPTIONS]"));

    // 10. P0-3 regression: `fail` throws an exception whose `to_string_fn` triggers GC + throws,
    // while `ctx` is a heap string that MUST remain rooted and printed cleanly!
    let (code, _out, err) = run_cli(&SUBCMD_DISPATCH, &["mycli", "fail"]);
    assert_eq!(code, 1);
    assert!(err.contains("<unprintable exception>"));
    assert!(err.contains("preserved-heap-context"));
}

// ============================================================================
// 6. Ops, Virtual Dispatch (with P0-2 GC test!) & P1-8 Cycle Guard Tests
// ============================================================================

unsafe extern "C" fn node_describe_gc_impl(
    mutator_raw: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) {
    let m = unsafe { &mut *mutator_raw.cast::<Mutator>() };
    assert_eq!(argc, 2);
    // P0-2 regression for virtual_call: collect BEFORE reading receiver (`args[0]`) and `args[1]`!
    m.collect(0);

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
    _pad: 0,
    class: ptr::null(),
    interface: &raw const TEST_IFACE,
    args_ptr: ptr::null(),
    args_len: 0,
    literal_tag: 0,
    literal_payload: 0,
};

#[test]
fn ops_strings_arrays_eq_type_tests_and_virtual_dispatch() {
    let mut m = Mutator::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let a = m.alloc_string("hello ");
    let ra = m.push_root(a);
    let b = m.alloc_string("world");
    let cur_a = m.get_root(ra);
    let c = unsafe { string_concat(&mut m, cur_a, b) };
    assert_eq!(unsafe { string_len(c) }, 11);
    let expected = m.alloc_string("hello world");
    assert!(unsafe { string_eq(c, expected) });

    let arr = m.alloc_array(0, &raw const TY_INT);
    let r_arr = m.push_root(arr);
    for i in 1..=4 {
        let cur = m.get_root(r_arr);
        unsafe { array_push(&mut m, cur, Value::int(i)) };
    }
    let cur = m.get_root(r_arr);
    unsafe { array_set(&mut m, cur, 1, Value::int(20)) };
    assert_eq!(unsafe { array_get(&mut m, cur, 1).as_int() }, Some(20));
    assert_eq!(unsafe { array_pop(&mut m, cur).as_int() }, Some(4));

    let cur = m.get_root(r_arr);
    let rev = unsafe { array_reverse(&mut m, cur) };
    let r_rev = m.push_root(rev);
    let cur_rev = m.get_root(r_rev);
    let sliced = unsafe { array_slice(&mut m, cur_rev, 0, 2) };
    let r_sliced = m.push_root(sliced);
    let cur_sl = m.get_root(r_sliced);
    let cur_arr = m.get_root(r_arr);
    let combined = unsafe { array_concat(&mut m, cur_sl, cur_arr) };
    let r_comb = m.push_root(combined);
    let sep = m.alloc_string(",");
    let cur_comb = m.get_root(r_comb);
    let joined = unsafe { array_join(&mut m, cur_comb, sep) };
    assert_eq!(unsafe { read_str(joined) }, Some("3,20,1,20,3"));

    let cur_arr = m.get_root(r_arr);
    assert!(unsafe { is_type(&mut m, cur_arr, &raw const TY_INT_ARRAY) });
    assert!(unsafe { is_type(&mut m, Value::float(1.5), &raw const TY_FLOAT) });
    assert!(unsafe { is_type(&mut m, Value::bool(true), &raw const TY_BOOL) });
    let ev = unsafe { parse_json_value(m.as_mut(), r#""red""#, &raw const TY_ENUM).unwrap() };
    assert!(unsafe { is_type(&mut m, ev, &raw const TY_ENUM) });

    let n1 = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let rn1 = m.push_root(n1);
    let n2 = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let rn2 = m.push_root(n2);
    let cur1 = m.get_root(rn1);
    let cur2 = m.get_root(rn2);
    unsafe {
        virtual_field_set(&mut m, cur1, &raw const TEST_IFACE, 0, Value::int(30));
        virtual_field_set(&mut m, cur2, &raw const TEST_IFACE, 0, Value::int(30));
    }
    let cur1 = m.get_root(rn1);
    let cur2 = m.get_root(rn2);
    assert_eq!(
        unsafe { virtual_field_get(&mut m, cur1, &raw const TEST_IFACE, 0).as_int() },
        Some(30)
    );
    assert!(unsafe { is_type(&mut m, cur1, &raw const TY_IFACE) });
    assert!(unsafe { value_eq(&mut m, cur1, cur2) });

    // Test both Rust helper and cross-platform C-ABI `baml_rt_virtual_call` with GC inside method!
    let extra_arg = [Value::int(12)];
    let (h1, p1) = m.get_root(rn1).to_parts();
    let mut call_out = Value::NULL;
    unsafe {
        baml_rt_virtual_call(
            m.as_mut(),
            h1,
            p1,
            &raw const TEST_IFACE,
            0,
            extra_arg.as_ptr(),
            extra_arg.len(),
            &raw mut call_out,
        );
    }
    assert!(!m.has_exception());
    assert_eq!(call_out.as_int(), Some(42));

    let cur1 = m.get_root(rn1);
    let direct_out = unsafe { virtual_call(&mut m, cur1, &raw const TEST_IFACE, 0, &extra_arg) };
    assert_eq!(direct_out.as_int(), Some(42));

    let arr_obj = m.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
    let first = unsafe { *ArrayStorageObject::data_ptr((*arr_obj).storage) };
    assert_eq!(first.as_int(), Some(1));
}

/// P1-8 regression: cyclic graphs terminate cleanly in formatting, equality, and JSON stringify.
#[test]
fn p1_8_cycle_guards_prevent_stack_overflow() {
    let mut m = Mutator::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let n1 = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let r1 = m.push_root(n1);
    let n2 = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
    let r2 = m.push_root(n2);
    // Two distinct cyclic objects with identical structure (so pointer identity shortcut doesn't fire!).
    unsafe {
        let p1 = m.get_root(r1).as_ptr_unchecked().cast::<InstanceObject>();
        let p2 = m.get_root(r2).as_ptr_unchecked().cast::<InstanceObject>();
        *InstanceObject::slots_ptr(p1).add(0) = Value::int(1);
        *InstanceObject::slots_ptr(p1).add(1) = m.get_root(r1);
        *InstanceObject::slots_ptr(p2).add(0) = Value::int(1);
        *InstanceObject::slots_ptr(p2).add(1) = m.get_root(r2);
    }

    // 1. Formatting truncates cleanly with `<...>`.
    let v1 = m.get_root(r1);
    let rendered = unsafe { format_value_to_string(&mut m, v1) }.expect("cyclic format");
    assert!(rendered.contains("<...>"));

    // 2. Structural equality terminates cleanly with RecursionError instead of overflowing stack.
    let v1 = m.get_root(r1);
    let v2 = m.get_root(r2);
    assert!(!unsafe { value_eq(&mut m, v1, v2) });
    assert!(m.take_exception().is_some());

    // 3. JSON stringify returns Err instead of overflowing stack.
    let v1 = m.get_root(r1);
    let err = unsafe { stringify_json_value(&mut m, v1, &raw const TY_NODE) };
    assert!(err.is_err());
}

/// Regression: `Heap::next_space_size` must step geometrically (powers of two) so
/// gradual high-water live-set creep reuses `heap.spare` instead of reallocating a
/// fresh OS semi-space buffer on every tiny increment.
#[test]
fn geometric_semi_space_sizing_reuses_spare_under_gradual_growth() {
    let mut m = Mutator::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4 * 1024);

    // Build a live baseline (~1,152 bytes: 18 nodes * 64 B) so `4 * live` (~4.6 KiB)
    // exceeds the 4 KiB initial space and rounds geometrically to 8 KiB.
    for _ in 0..18 {
        let n = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
        m.push_root(n);
    }

    // Collections bring both active `space` and `spare` to 8 KiB.
    m.collect(0);
    m.collect(0);
    m.collect(0);

    assert_eq!(m.heap.space.size, 8 * 1024);
    let addr_a = m.heap.space.start as usize;
    let addr_b = m
        .heap
        .spare
        .as_ref()
        .expect("spare semi-space present")
        .start as usize;
    assert_eq!(m.heap.spare.as_ref().unwrap().size, 8 * 1024);
    assert_ne!(addr_a, addr_b);

    // Creep the live set up by one node per GC cycle (up to 28 * 64 = 1,792 B live,
    // so `4 * (live + 64) <= 8 KiB`). Previously, 16-byte rounding bumped
    // `next_space_size` on every cycle, missing `spare.size >= required` every GC.
    for _ in 0..10 {
        let n = unsafe { m.alloc_instance(&raw const NODE_CLASS) };
        m.push_root(n);
        m.collect(0);
        assert_eq!(m.heap.space.size, 8 * 1024);
        let cur = m.heap.space.start as usize;
        assert!(
            cur == addr_a || cur == addr_b,
            "expected spare semi-space reuse across gradual live-set growth, got fresh buffer {cur:#x}"
        );
    }
}

/// Multi-threaded 128-bit tear-resistance stress test: 8 OS threads concurrently
/// issue `atomic_store_value`, `atomic_store_value_pub`, `atomic_load_value`,
/// `atomic_load_value_relaxed`, and `atomic_cas_value` on a single shared
/// 16-byte-aligned `Value` slot using distinct `(header, payload)` pairs
/// satisfying `payload == header * 0x1000_0001_0000_0001`, asserting ZERO torn
/// reads across hundreds of thousands of iterations.
#[test]
fn atomic_value_128_no_tearing_under_multithreaded_contention() {
    use std::{
        cell::UnsafeCell,
        sync::{Arc, Barrier},
        thread,
    };

    use baml_runtime_abi::{
        atomic_cas_value, atomic_load_value, atomic_load_value_relaxed, atomic_store_value,
        atomic_store_value_pub,
    };

    const THREADS: usize = 8;
    const ITERS: usize = 100_000;
    const MAGIC: u64 = 0x1000_0001_0000_0001;

    struct SharedSlot(UnsafeCell<Value>);
    unsafe impl Sync for SharedSlot {}

    let make_pair = |tag: u64| -> Value {
        let pay = tag.wrapping_mul(MAGIC);
        #[allow(clippy::cast_possible_truncation)]
        Value::from_parts(tag as usize, pay as usize)
    };
    let check_untorn = |v: Value| {
        let hdr = v.header.0 as u64;
        let pay = v.payload.0 as u64;
        assert_eq!(
            pay,
            hdr.wrapping_mul(MAGIC),
            "TORN 128-BIT VALUE READ: header={hdr:#018x}, payload={pay:#018x} (expected {:#018x})",
            hdr.wrapping_mul(MAGIC),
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
                let tag = ((tid as u64 + 1) << 20) | (iter as u64 + 1);
                let next = make_pair(tag);
                match (tid + iter) % 4 {
                    0 => {
                        let cur = unsafe { atomic_load_value(ptr) };
                        check_untorn(cur);
                        match unsafe { atomic_cas_value(ptr, cur, next) } {
                            Ok(prev) => {
                                check_untorn(prev);
                                cas_successes.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(actual) => {
                                check_untorn(actual);
                            }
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
    assert!(
        cas_successes.load(Ordering::Relaxed) > 0,
        "expected at least one successful 128-bit CAS under contention"
    );
}
