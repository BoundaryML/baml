//! Comprehensive tests & multi-worker stress suite for `bex2_runtime`:
//! - All Cheney GC, `SmolString`/`String`/`StringSlice`, `StackMaps`, Map, JSON, virtual
//!   dispatch, cycle guard, static metadata materialization, and CLI entry regression tests.
//! - 8-thread wait-free `ArrayObject` concurrent readers + writers (`push`/`pop`/`get`) + GC hammer test.
//! - 8-thread epoch seqlock `MapObject` concurrent readers + writers (`set`/`remove`/`get`/`has`) + GC hammer test.
//! - Large `StringObject` / `StringSliceObject` + `BytesObject` operations (`eq`, `hash`, `concat`, `slice`, `json`).
//! - `baml_rt_safepoint_or_overflow` STW safepoint & stack-overflow panic tests.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Barrier, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

use baml_heap2_types::{
    ArrayObject, ArrayStorageObject, CalleeLayout, CellObject, ClassObject, ClosureObject,
    EXPORT_TABLE_VERSION, EntryPoint, EnumObject, EnumVariantObject, ExportTable, ExportedFunc,
    ExportedParam, InstanceObject, InterfaceObject, LangPackage, MapIndexObject, ObjectHeader,
    ObjectLayout, PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS, PackDispatch, PackTarget, PackageKind,
    RawFunctionObject, STACK_MAP_VALUE, SharedValue, StaticClassDesc, StaticClassHooks,
    StaticEnumDesc, StaticEnumVariantDesc, StaticFieldDesc, StaticFuncDesc, StaticImplRuleDesc,
    StaticInterfaceDesc, StaticPackageDesc, StaticProgramMetadata, StaticRuntimeTables,
    StaticTypeDesc, StringObject, ThinArc, ThinPtr, TypeObject, Value, tag,
};
use baml_type::RealizedTy;
use bex2_heap::{EXTERNAL_BYTES_GC_THRESHOLD, OSWorker, Runtime, StackMaps, object_byte_size};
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
    native_abi::{
        baml_native_rt_alloc_rust_class, baml_native_rt_lookup_class, baml_native_rt_lookup_enum,
        baml_native_rt_rust_class_ptr, baml_rt_init_static_metadata,
    },
    ops::{
        MAX_RECURSION_DEPTH, array_concat, array_get, array_join, array_len, array_pop, array_push,
        array_reverse, array_set, array_slice, baml_rt_bigint_binop, baml_rt_bigint_neg,
        baml_rt_bytes_to_string_lossy, baml_rt_bytes_zeroes, baml_rt_string_from_utf8,
        baml_rt_virtual_call, format_value_to_string, hash_value, is_type, map_get,
        map_get_or_null, map_has, map_keys, map_len, map_remove, map_set, map_values, read_str,
        string_concat, string_eq, string_len, string_slice, value_eq, virtual_call,
        virtual_field_get, virtual_field_set,
    },
};

// ============================================================================
// Materialized Test Metadata Fixture (exercises `baml_rt_init_static_metadata`)
// ============================================================================

struct TestMeta {
    // Classes
    node_class: ThinPtr<ClassObject>,
    cleanup_class: ThinPtr<ClassObject>,
    custom_class: ThinPtr<ClassObject>,
    throwing_err_class: ThinPtr<ClassObject>,
    parse_err_class: ThinPtr<ClassObject>,
    decode_err_class: ThinPtr<ClassObject>,
    ser_err_class: ThinPtr<ClassObject>,
    rust_box_class: ThinPtr<ClassObject>,
    // Enums & Variants
    color_enum: ThinPtr<EnumObject>,
    color_red: *const EnumVariantObject,
    // Interfaces
    scorable_iface: ThinPtr<InterfaceObject>,
    // Types
    ty_null: *const TypeObject,
    ty_bool: *const TypeObject,
    ty_int: *const TypeObject,
    ty_float: *const TypeObject,
    ty_string: *const TypeObject,
    ty_unknown: *const TypeObject,
    ty_int_array: *const TypeObject,
    ty_opt_bool: *const TypeObject,
    ty_node: *const TypeObject,
    ty_custom: *const TypeObject,
    ty_custom_array: *const TypeObject,
    ty_enum: *const TypeObject,
    ty_enum_int_map: *const TypeObject,
    ty_union_fallback: *const TypeObject,
    ty_iface: *const TypeObject,
    ty_lit_fast: *const TypeObject,
    // Static Strings
    static_hello_long: *const StringObject,
}

unsafe impl Send for TestMeta {}
unsafe impl Sync for TestMeta {}

static TEST_META: OnceLock<TestMeta> = OnceLock::new();

fn meta() -> &'static TestMeta {
    TEST_META.get_or_init(|| {
        // Indices into `types`:
        const TY_NULL: u32 = 0;
        const TY_BOOL: u32 = 1;
        const TY_INT: u32 = 2;
        const TY_FLOAT: u32 = 3;
        const TY_STRING: u32 = 4;
        const TY_UNKNOWN: u32 = 5;
        const TY_INT_ARRAY: u32 = 6;
        const TY_OPT_STRING: u32 = 7;
        const TY_OPT_BOOL: u32 = 8;
        const TY_NODE: u32 = 9;
        const TY_CUSTOM: u32 = 10;
        const TY_CUSTOM_ARRAY: u32 = 11;
        const TY_ENUM: u32 = 12;
        const TY_ENUM_INT_MAP: u32 = 13;
        const TY_THROWING_ERR: u32 = 14;
        const TY_UNION_FALLBACK: u32 = 15;
        const TY_IFACE: u32 = 16;
        const TY_LIT_FAST: u32 = 17;

        // Indices into `classes`:
        const CLS_NODE: u32 = 0;
        const CLS_CLEANUP: u32 = 1;
        const CLS_CUSTOM: u32 = 2;
        const CLS_THROWING_ERR: u32 = 3;
        const CLS_PARSE_ERR: u32 = 4;
        const CLS_DECODE_ERR: u32 = 5;
        const CLS_SER_ERR: u32 = 6;
        const CLS_RUST_BOX: u32 = 7;

        // Indices into `fn_ptrs`:
        const FN_CLEANUP: u32 = 0;
        const FN_CUSTOM_FROM_JSON: u32 = 1;
        const FN_CUSTOM_TO_JSON: u32 = 2;
        const FN_THROWING_FROM_JSON: u32 = 3;
        const FN_THROWING_TO_STRING: u32 = 4;
        const FN_NODE_DESCRIBE: u32 = 5;

        let fn_ptrs: [*const u8; 6] = [
            test_instance_cleanup as *const u8,
            custom_from_json_with_gc as *const u8,
            custom_to_json as *const u8,
            throwing_from_json as *const u8,
            throwing_to_string as *const u8,
            node_describe_gc_impl as *const u8,
        ];

        let program = StaticProgramMetadata {
            packages: vec![
                StaticPackageDesc {
                    kind: PackageKind::Ordinary,
                    name: "test".to_owned(),
                    version: "0.0.0".to_owned(),
                },
                StaticPackageDesc {
                    kind: PackageKind::Language(LangPackage::Baml),
                    name: "baml".to_owned(),
                    version: "0.0.0".to_owned(),
                },
            ],
            classes: vec![
                // 0: test.Node { val: int, next: unknown (omit_null), label: string? (rename="node_label", omit_null) }
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Node".to_owned(),
                    namespace_path: None,
                    type_tag: 100,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![
                        StaticFieldDesc {
                            name: "val".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: false,
                            ty_idx: TY_INT,
                        },
                        StaticFieldDesc {
                            name: "next".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: true,
                            ty_idx: TY_UNKNOWN,
                        },
                        StaticFieldDesc {
                            name: "label".to_owned(),
                            alias: None,
                            json_rename: Some("node_label".to_owned()),
                            skip: false,
                            json_omit_null: true,
                            ty_idx: TY_OPT_STRING,
                        },
                    ],
                    hooks: StaticClassHooks::default(),
                },
                // 1: test.Resource (with cleanup hook)
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Resource".to_owned(),
                    namespace_path: None,
                    type_tag: 101,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![],
                    hooks: StaticClassHooks {
                        cleanup: Some(FN_CLEANUP),
                        ..StaticClassHooks::default()
                    },
                },
                // 2: test.Custom { tag: string } with from_json + to_json hooks
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Custom".to_owned(),
                    namespace_path: None,
                    type_tag: 102,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![StaticFieldDesc {
                        name: "tag".to_owned(),
                        alias: None,
                        json_rename: None,
                        skip: false,
                        json_omit_null: false,
                        ty_idx: TY_STRING,
                    }],
                    hooks: StaticClassHooks {
                        from_json: Some(FN_CUSTOM_FROM_JSON),
                        to_json: Some(FN_CUSTOM_TO_JSON),
                        ..StaticClassHooks::default()
                    },
                },
                // 3: test.BadErr with throwing from_json + throwing to_string
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "BadErr".to_owned(),
                    namespace_path: None,
                    type_tag: 103,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![],
                    hooks: StaticClassHooks {
                        from_json: Some(FN_THROWING_FROM_JSON),
                        to_string: Some(FN_THROWING_TO_STRING),
                        ..StaticClassHooks::default()
                    },
                },
                // 4: baml.json.ParseError { message: string }
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "ParseError".to_owned(),
                    namespace_path: Some("json".to_owned()),
                    type_tag: 104,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![StaticFieldDesc {
                        name: "message".to_owned(),
                        alias: None,
                        json_rename: None,
                        skip: false,
                        json_omit_null: false,
                        ty_idx: TY_STRING,
                    }],
                    hooks: StaticClassHooks::default(),
                },
                // 5: baml.json.DecodeError { message: string, path: string }
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "DecodeError".to_owned(),
                    namespace_path: Some("json".to_owned()),
                    type_tag: 105,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![
                        StaticFieldDesc {
                            name: "message".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: false,
                            ty_idx: TY_STRING,
                        },
                        StaticFieldDesc {
                            name: "path".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: false,
                            ty_idx: TY_STRING,
                        },
                    ],
                    hooks: StaticClassHooks::default(),
                },
                // 6: baml.json.SerializationError { message: string, path: string, reason: string }
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "SerializationError".to_owned(),
                    namespace_path: Some("json".to_owned()),
                    type_tag: 106,
                    type_args: 0,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![
                        StaticFieldDesc {
                            name: "message".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: false,
                            ty_idx: TY_STRING,
                        },
                        StaticFieldDesc {
                            name: "path".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: false,
                            ty_idx: TY_STRING,
                        },
                        StaticFieldDesc {
                            name: "reason".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: false,
                            json_omit_null: false,
                            ty_idx: TY_STRING,
                        },
                    ],
                    hooks: StaticClassHooks::default(),
                },
                // 7: test.RustBox (rust class)
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "RustBox".to_owned(),
                    namespace_path: None,
                    type_tag: 107,
                    type_args: 0,
                    is_rust: true,
                    is_panic: false,
                    fields: vec![],
                    hooks: StaticClassHooks::default(),
                },
            ],
            enums: vec![StaticEnumDesc {
                pkg_idx: 0,
                name: "Color".to_owned(),
                namespace_path: None,
                type_tag: 200,
                variants: vec![StaticEnumVariantDesc {
                    index: 0,
                    name: "Red".to_owned(),
                    alias: None,
                    json_rename: Some("red".to_owned()),
                    skip: false,
                }],
            }],
            interfaces: vec![StaticInterfaceDesc {
                pkg_idx: 0,
                name: "Scorable".to_owned(),
                namespace_path: None,
                type_tag: 300,
                type_args: 0,
                method_names: vec!["describe".to_owned()],
                default_fn_indices: vec![None],
                impl_rules: vec![StaticImplRuleDesc {
                    owner_pkg_idx: 0,
                    for_ty_idx: TY_NODE,
                    interface_args_ty_indices: vec![],
                    method_fn_indices: vec![Some(0)],
                    field_links: vec![0],
                }],
            }],
            types: vec![
                StaticTypeDesc::Null,                                 // 0
                StaticTypeDesc::Bool,                                 // 1
                StaticTypeDesc::Int,                                  // 2
                StaticTypeDesc::Float,                                // 3
                StaticTypeDesc::String,                               // 4
                StaticTypeDesc::Unknown,                              // 5
                StaticTypeDesc::Array(TY_INT),                        // 6
                StaticTypeDesc::Optional(TY_STRING),                  // 7
                StaticTypeDesc::Optional(TY_BOOL),                    // 8
                StaticTypeDesc::Class(CLS_NODE, vec![]),              // 9
                StaticTypeDesc::Class(CLS_CUSTOM, vec![]),            // 10
                StaticTypeDesc::Array(TY_CUSTOM),                     // 11
                StaticTypeDesc::Enum(0),                              // 12
                StaticTypeDesc::Map(TY_ENUM, TY_INT),                 // 13
                StaticTypeDesc::Class(CLS_THROWING_ERR, vec![]),      // 14
                StaticTypeDesc::Union(vec![TY_THROWING_ERR, TY_INT]), // 15
                StaticTypeDesc::Interface(0, vec![]),                 // 16
                StaticTypeDesc::LiteralString("fast".to_owned()),     // 17
            ],
            functions: vec![StaticFuncDesc {
                pkg_idx: 0,
                name: "node_describe".to_owned(),
                namespace: None,
                entry_fn_ptr_idx: FN_NODE_DESCRIBE,
                capture_count: 0,
            }],
            strings: vec!["hello-static-rodata-string-longer-than-29-bytes".to_owned()],
        };

        let bytes = borsh::to_vec(&program).expect("borsh serialize StaticProgramMetadata");
        let mut class_slots: Vec<Option<ThinPtr<ClassObject>>> = vec![None; program.classes.len()];
        let mut enum_slots: Vec<Option<ThinPtr<EnumObject>>> = vec![None; program.enums.len()];
        let mut variant_slots: Vec<*const EnumVariantObject> = vec![ptr::null(); 1];
        let mut iface_slots: Vec<Option<ThinPtr<InterfaceObject>>> =
            vec![None; program.interfaces.len()];
        let mut type_slots: Vec<*const TypeObject> = vec![ptr::null(); program.types.len()];
        let mut func_slots: Vec<*const RawFunctionObject> =
            vec![ptr::null(); program.functions.len()];
        let mut string_slots: Vec<*const StringObject> = vec![ptr::null(); program.strings.len()];

        let tables = StaticRuntimeTables {
            classes_ptr: class_slots.as_mut_ptr(),
            class_count: class_slots.len(),
            enums_ptr: enum_slots.as_mut_ptr(),
            enum_count: enum_slots.len(),
            variants_ptr: variant_slots.as_mut_ptr(),
            variant_count: variant_slots.len(),
            interfaces_ptr: iface_slots.as_mut_ptr(),
            interface_count: iface_slots.len(),
            types_ptr: type_slots.as_mut_ptr(),
            type_count: type_slots.len(),
            funcs_ptr: func_slots.as_mut_ptr(),
            func_count: func_slots.len(),
            strings_ptr: string_slots.as_mut_ptr(),
            string_count: string_slots.len(),
            export_type_patches_ptr: ptr::null(),
            export_type_patch_count: 0,
        };

        unsafe {
            baml_rt_init_static_metadata(
                bytes.as_ptr(),
                bytes.len(),
                fn_ptrs.as_ptr(),
                fn_ptrs.len(),
                &raw const tables,
            );
        }

        TestMeta {
            node_class: class_slots[CLS_NODE as usize].expect("Node class"),
            cleanup_class: class_slots[CLS_CLEANUP as usize].expect("Resource class"),
            custom_class: class_slots[CLS_CUSTOM as usize].expect("Custom class"),
            throwing_err_class: class_slots[CLS_THROWING_ERR as usize].expect("BadErr class"),
            parse_err_class: class_slots[CLS_PARSE_ERR as usize].expect("ParseError class"),
            decode_err_class: class_slots[CLS_DECODE_ERR as usize].expect("DecodeError class"),
            ser_err_class: class_slots[CLS_SER_ERR as usize].expect("SerializationError class"),
            rust_box_class: class_slots[CLS_RUST_BOX as usize].expect("RustBox class"),
            color_enum: enum_slots[0].expect("Color enum"),
            color_red: variant_slots[0],
            scorable_iface: iface_slots[0].expect("Scorable interface"),
            ty_null: type_slots[TY_NULL as usize],
            ty_bool: type_slots[TY_BOOL as usize],
            ty_int: type_slots[TY_INT as usize],
            ty_float: type_slots[TY_FLOAT as usize],
            ty_string: type_slots[TY_STRING as usize],
            ty_unknown: type_slots[TY_UNKNOWN as usize],
            ty_int_array: type_slots[TY_INT_ARRAY as usize],
            ty_opt_bool: type_slots[TY_OPT_BOOL as usize],
            ty_node: type_slots[TY_NODE as usize],
            ty_custom: type_slots[TY_CUSTOM as usize],
            ty_custom_array: type_slots[TY_CUSTOM_ARRAY as usize],
            ty_enum: type_slots[TY_ENUM as usize],
            ty_enum_int_map: type_slots[TY_ENUM_INT_MAP as usize],
            ty_union_fallback: type_slots[TY_UNION_FALLBACK as usize],
            ty_iface: type_slots[TY_IFACE as usize],
            ty_lit_fast: type_slots[TY_LIT_FAST as usize],
            static_hello_long: string_slots[0],
        }
    })
}

fn thin_type(ty: *const TypeObject) -> Option<ThinPtr<TypeObject>> {
    NonNull::new(ty.cast_mut().cast()).map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

// ============================================================================
// 1. Cheney GC Stress Test (cyclic/DAG graph, growth, RustInstance drop)
// ============================================================================

static OWNED_DROPS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn count_owned_drop(_data: *mut c_void) {
    OWNED_DROPS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn cheney_gc_stress_cyclic_dag_and_growth() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 512);
    let initial_space_start = w.runtime.heap.space_start();

    let node_a = unsafe { w.alloc_instance(m.node_class) };
    let ra = w.push_root(node_a);
    let node_b = unsafe { w.alloc_instance(m.node_class) };
    let rb = w.push_root(node_b);
    let shared_str = w.alloc_string("shared-payload");
    let rs = w.push_root(shared_str);

    unsafe {
        let a_slots = InstanceObject::slots_ptr_raw(w.get_root(ra).as_ptr_unchecked());
        let b_slots = InstanceObject::slots_ptr_raw(w.get_root(rb).as_ptr_unchecked());
        let s_val = w.get_root(rs);
        (*a_slots.add(0)).store_pub(Value::int(11));
        (*a_slots.add(1)).store_pub(w.get_root(rb));
        (*a_slots.add(2)).store_pub(s_val);

        (*b_slots.add(0)).store_pub(Value::int(22));
        (*b_slots.add(1)).store_pub(w.get_root(ra));
        (*b_slots.add(2)).store_pub(s_val);
    }

    w.set_global(0, w.get_root(ra));
    w.pop_roots_to(0);

    let cell = w.alloc_cell(Value::int(999));
    let r_cell = w.push_root(cell);
    let c_val = w.get_root(r_cell);
    let layout = CalleeLayout::new([1, 2, 3, 4, 5, 6]);
    let entry = EntryPoint::from_ptr(NonNull::new(0x1234 as *mut u8).unwrap());
    let clo = w.alloc_closure(entry, None, layout, &[c_val]);
    w.set_global(1, clo);
    w.pop_roots_to(0);

    let before_drops = OWNED_DROPS.load(Ordering::SeqCst);
    let sentinel_ptr = ptr::dangling_mut::<c_void>();
    let live_owned =
        unsafe { w.alloc_rust_instance(None, sentinel_ptr, Some(count_owned_drop), &[]) };
    let r_owned = w.push_root(live_owned);
    for _ in 0..10 {
        let _dead =
            unsafe { w.alloc_rust_instance(None, sentinel_ptr, Some(count_owned_drop), &[]) };
    }

    let arr = w.alloc_array(2, thin_type(m.ty_string));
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
    assert!(w.runtime.heap.contains(a.as_ptr_unchecked() as usize));
    unsafe {
        let a_slots = InstanceObject::slots_ptr_raw(a.as_ptr_unchecked());
        assert_eq!((*a_slots.add(0)).get_relaxed().as_int(), Some(11));
        let b = (*a_slots.add(1)).get_relaxed();
        assert!(w.runtime.heap.contains(b.as_ptr_unchecked() as usize));
        let b_slots = InstanceObject::slots_ptr_raw(b.as_ptr_unchecked());
        assert_eq!((*b_slots.add(0)).get_relaxed().as_int(), Some(22));
        assert_eq!(
            (*b_slots.add(1)).get_relaxed().raw_payload(),
            a.raw_payload()
        );
        let la = (*a_slots.add(2)).get_relaxed();
        let lb = (*b_slots.add(2)).get_relaxed();
        assert_eq!(la.raw_payload(), lb.raw_payload());
        assert_eq!(read_str(la), Some("shared-payload"));
    }

    let clo_val = w.get_global(1);
    assert_eq!(clo_val.type_id(), tag::CLOSURE);
    unsafe {
        let clo_raw = clo_val.as_ptr_unchecked();
        let clo_thin = ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(clo_raw.cast()));
        assert_eq!(*clo_thin.as_ref().layout(), layout);
        let cap0 = (*ClosureObject::captures_ptr_raw(clo_raw)).get_relaxed();
        assert_eq!(cap0.type_id(), tag::CELL);
        let cell_ptr = cap0.as_ptr_unchecked().cast::<CellObject>();
        assert_eq!((*cell_ptr).value.get_relaxed().as_int(), Some(999));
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
    assert!(
        w.runtime
            .heap
            .contains(w.get_root(r_owned).as_ptr_unchecked() as usize)
    );
}

#[test]
fn string_slice_smol_and_shared_survive_gc() {
    let mut w = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 64 * 1024);

    // Slicing <= 29 bytes out of a StringObject yields a SmolStringObject that survives GC
    // even after the parent is unreachable.
    let big_parent =
        w.alloc_string("abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    assert_eq!(big_parent.type_id(), tag::STRING);
    let small_slice = unsafe { string_slice(&mut w, big_parent, 5, 10) };
    assert_eq!(small_slice.type_id(), tag::SMOL_STRING);
    assert_eq!(unsafe { read_str(small_slice) }, Some("fghij"));

    w.set_global(0, small_slice);
    w.collect(0);

    let settled = w.get_global(0);
    assert_eq!(settled.type_id(), tag::SMOL_STRING);
    assert_eq!(unsafe { read_str(settled) }, Some("fghij"));

    // Slicing > 29 bytes out of a StringObject produces a StringSliceObject sharing the SharedStr
    // backing buffer; both survive GC cleanly with zero parent pointer chasing.
    let long_parent = w.alloc_string(
        "prefix-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-suffix",
    );
    let r_parent = w.push_root(long_parent);
    let cur_parent = w.get_root(r_parent);
    let long_slice = unsafe { string_slice(&mut w, cur_parent, 7, 47) };
    assert_eq!(long_slice.type_id(), tag::STRING_SLICE);
    w.set_global(1, long_slice);
    w.collect(0);

    let after_slice = w.get_global(1);
    assert_eq!(after_slice.type_id(), tag::STRING_SLICE);
    assert_eq!(
        unsafe { read_str(after_slice) },
        Some("0123456789abcdefghijklmnopqrstuvwxyzABCD")
    );
    // Drop the parent root and collect again: StringSliceObject keeps SharedStr alive independently!
    w.pop_roots_to(0);
    w.collect(0);
    assert_eq!(
        unsafe { read_str(w.get_global(1)) },
        Some("0123456789abcdefghijklmnopqrstuvwxyzABCD")
    );
}

#[test]
fn p0_1_slice_tight_space_never_overflows() {
    let mut w = OSWorker::with_initial_heap_size(3, StackMaps::empty(), ptr::null(), 176);
    w.runtime.heap.set_stress_gc(false);

    let parent_text = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef!";
    let parent = w.alloc_string(parent_text);
    let r_parent = w.push_root(parent);

    let cur_p = w.get_root(r_parent);
    let s0 = unsafe { string_slice(&mut w, cur_p, 0, 32) };
    w.set_global(0, s0);
    let cur_p = w.get_root(r_parent);
    let s1 = unsafe { string_slice(&mut w, cur_p, 32, 64) };
    w.set_global(1, s1);
    let cur_p = w.get_root(r_parent);
    let s2 = unsafe { string_slice(&mut w, cur_p, 64, 96) };
    w.set_global(2, s2);

    w.pop_roots_to(0);
    w.collect(0);

    for idx in 0..3 {
        let v = w.get_global(idx);
        assert_eq!(v.type_id(), tag::STRING_SLICE);
        assert_eq!(
            unsafe { read_str(v) },
            Some("0123456789abcdef0123456789abcdef")
        );
    }
}

// ============================================================================
// 2. StackMaps, MapIndex, Hashing, Exhaustive Tags, Cleanup, String/Bytes Ops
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
fn p0_6_alloc_map_index_one_slot_survives_gc() {
    let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let idx = w.alloc_map_index(1);
    let initial_slots = unsafe { *idx.as_ref().slot_count() };
    assert!(initial_slots >= 2);
    w.set_global(0, Value::ptr(tag::MAP_INDEX, idx.addr().as_ptr()));
    w.collect(0);
    let raw = w.get_global(0).as_ptr_unchecked();
    let relocated =
        unsafe { ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    assert_eq!(unsafe { *relocated.as_ref().slot_count() }, initial_slots);
}

#[test]
fn p0_7_and_p0_8_static_string_hash_and_unhashable_key_rejected() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4096);

    let static_val = Value::ptr(tag::STRING, m.static_hello_long.cast::<()>());
    let heap_val = w.alloc_string("hello-static-rodata-string-longer-than-29-bytes");
    assert_eq!(heap_val.type_id(), tag::STRING);

    let h_static = unsafe { hash_value(&w, static_val) }.expect("static string hashable");
    let h_heap = unsafe { hash_value(&w, heap_val) }.expect("heap string hashable");
    assert_eq!(h_static, h_heap);
    assert_ne!(h_static, 0);

    let heap_obj = heap_val.as_ptr_unchecked().cast::<StringObject>();
    assert_ne!(unsafe { (*heap_obj).hash.get() }, 0);

    let inst = unsafe { w.alloc_instance(m.node_class) };
    let r_inst = w.push_root(inst);
    assert!(unsafe { hash_value(&w, w.get_root(r_inst)) }.is_err());

    let map = w.alloc_map(0, thin_type(m.ty_unknown), thin_type(m.ty_int));
    let r_map = w.push_root(map);
    let cur_map = w.get_root(r_map);
    let cur_inst = w.get_root(r_inst);
    unsafe { map_set(&mut w, cur_map, cur_inst, Value::int(1)) };
    assert!(w.take_exception().is_some());
}

#[test]
fn p0_9_all_active_heap_layouts_have_valid_sizes() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    // Allocate real instances of every GC heap layout and check `object_byte_size`.
    let values = [
        w.alloc_string("smol"),
        w.alloc_string("this-string-is-longer-than-29-bytes-for-heap-string-object"),
        w.alloc_bytes(&[1, 2, 3]),
        w.alloc_bigint_i128(42),
        w.alloc_array(4, thin_type(m.ty_int)),
        w.alloc_map(4, thin_type(m.ty_string), thin_type(m.ty_int)),
        w.alloc_cell(Value::int(1)),
        unsafe { w.alloc_instance(m.node_class) },
        unsafe { w.alloc_rust_instance(Some(m.rust_box_class), ptr::null_mut(), None, &[]) },
        w.alloc_tuple(&[Value::int(7)]),
    ];

    for val in values {
        let addr = val.as_ptr_unchecked() as usize;
        let sz = unsafe { object_byte_size(addr) };
        assert!(
            sz >= 16 && sz % 16 == 0,
            "tag {} returned invalid size {sz}",
            val.type_id()
        );
    }

    // Verify ObjectHeader layout byte matches expected layout for SmolString.
    let smol = w.alloc_string("abc");
    let hdr = unsafe { *(smol.as_ptr_unchecked().cast::<ObjectHeader>()) };
    assert_eq!(hdr.layout, ObjectLayout::SmolString);
}

#[test]
fn large_string_slice_smol_and_bytes_ops_interoperate_seamlessly() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let large_a = "A".repeat(EXTERNAL_BYTES_GC_THRESHOLD);
    let large_b = "B".repeat(128);
    let va = w.alloc_string(&large_a);
    assert_eq!(va.type_id(), tag::STRING);
    let r_a = w.push_root(va);
    let vb = w.alloc_string(&large_b);
    assert_eq!(vb.type_id(), tag::STRING);
    let r_b = w.push_root(vb);

    // Concat produces StringObject and matches byte content.
    let cur_a = w.get_root(r_a);
    let cur_b = w.get_root(r_b);
    let cat = unsafe { string_concat(&mut w, cur_a, cur_b) };
    assert_eq!(cat.type_id(), tag::STRING);
    assert_eq!(
        unsafe { string_len(cat) },
        i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + 128).unwrap()
    );
    let r_cat = w.push_root(cat);

    // Slicing <= 29 bytes produces a SmolStringObject.
    let cur_cat = w.get_root(r_cat);
    let start = i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD - 4).unwrap();
    let end = i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + 4).unwrap();
    let sl = unsafe { string_slice(&mut w, cur_cat, start, end) };
    assert_eq!(sl.type_id(), tag::SMOL_STRING);
    assert_eq!(unsafe { read_str(sl) }, Some("AAAABBBB"));

    // Slicing > 29 bytes produces a StringSliceObject whose hash matches an equal StringObject!
    let cur_cat = w.get_root(r_cat);
    let sl_long = unsafe {
        string_slice(
            &mut w,
            cur_cat,
            i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD - 20).unwrap(),
            i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + 20).unwrap(),
        )
    };
    assert_eq!(sl_long.type_id(), tag::STRING_SLICE);
    let r_sl_long = w.push_root(sl_long);
    let eq_str = w.alloc_string(&format!("{}{}", "A".repeat(20), "B".repeat(20)));
    assert_eq!(eq_str.type_id(), tag::STRING);
    let r_eq_str = w.push_root(eq_str);

    // Map lookup across StringSliceObject and StringObject keys!
    let map = w.alloc_map(4, thin_type(m.ty_string), thin_type(m.ty_int));
    let r_map = w.push_root(map);
    let cur_map = w.get_root(r_map);
    let cur_sl_long = w.get_root(r_sl_long);
    unsafe { map_set(&mut w, cur_map, cur_sl_long, Value::int(777)) };
    let cur_map = w.get_root(r_map);
    let cur_eq_str = w.get_root(r_eq_str);
    assert!(unsafe { map_has(&mut w, cur_map, cur_eq_str) });
    assert_eq!(
        unsafe { map_get_or_null(&mut w, cur_map, cur_eq_str).as_int() },
        Some(777)
    );
    let cur_sl_long = w.get_root(r_sl_long);
    assert!(unsafe { string_eq(cur_sl_long, cur_eq_str) });
    assert!(unsafe { value_eq(&mut w, cur_sl_long, cur_eq_str) });
    assert!(unsafe { is_type(&mut w, cur_sl_long, m.ty_string) });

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

#[test]
fn p0_10_cleanup_fn_receives_valid_worker_on_gc_and_drop() {
    let m = meta();
    let before = CLEANUP_CALLS.load(Ordering::SeqCst);
    let before_non_null = CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst);
    {
        let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
        let live = unsafe { w.alloc_instance(m.cleanup_class) };
        w.set_global(0, live);
        let _dead = unsafe { w.alloc_instance(m.cleanup_class) };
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
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let map = w.alloc_map(0, thin_type(m.ty_string), thin_type(m.ty_int));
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
// 4. JSON Parse & Stringify + Custom `from_json` / `to_json` Hooks
// ============================================================================

unsafe extern "C" fn custom_from_json_with_gc(
    worker_raw: *mut c_void,
    json_hdr: usize,
    json_pay: usize,
    out: *mut Value,
) {
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let json_val = Value::from_parts(json_hdr, json_pay);
    let mark = w.root_mark();
    let r_json = w.push_root(json_val);

    w.collect(0);

    let key = w.alloc_string("raw");
    let cur_json = w.get_root(r_json);
    let raw_val = unsafe { map_get_or_null(w, cur_json, key) };
    let raw_str = unsafe { read_str(raw_val).unwrap_or("missing") }.to_string();

    let inst = unsafe { w.alloc_instance(m.custom_class) };
    let r_inst = w.push_root(inst);
    let transformed = w.alloc_string(&format!("parsed:{raw_str}"));

    let r_trans = w.push_root(transformed);
    w.collect(0);

    let inst_val = w.get_root(r_inst);
    let trans_val = w.get_root(r_trans);
    unsafe {
        (*InstanceObject::slots_ptr_raw(inst_val.as_ptr_unchecked())).store_pub(trans_val);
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
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let instance = Value::from_parts(inst_hdr, inst_pay);
    let mark = w.root_mark();
    let r_inst = w.push_root(instance);

    let map = w.alloc_map(2, thin_type(m.ty_string), thin_type(m.ty_string));
    let r_map = w.push_root(map);
    let key = w.alloc_string("custom_tag");
    let r_key = w.push_root(key);

    let field_val = unsafe {
        (*InstanceObject::slots_ptr_raw(w.get_root(r_inst).as_ptr_unchecked())).get_relaxed()
    };
    let cur_map = w.get_root(r_map);
    let cur_key = w.get_root(r_key);
    unsafe { map_set(w, cur_map, cur_key, field_val) };

    unsafe { *out = w.get_root(r_map) };
    w.pop_roots_to(mark);
}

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
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let bad_exc = unsafe { w.alloc_instance(m.throwing_err_class) };
    w.set_exception(bad_exc);
    unsafe { *out = Value::NULL };
}

#[test]
fn json_parse_and_stringify_with_gc_in_custom_from_json() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let val = unsafe {
        parse_json_value(
            w.as_mut(),
            r#"[{"raw":"alpha"},{"raw":"beta"},{"raw":"gamma"}]"#,
            m.ty_custom_array,
        )
    }
    .expect("custom from_json parse should succeed");

    assert!(w.runtime.heap.collections() >= 6);
    let r_val = w.push_root(val);
    let rooted = w.get_root(r_val);

    let json_out = unsafe { stringify_json_value(w.as_mut(), rooted, m.ty_custom_array) }
        .expect("custom to_json stringify should succeed");
    assert_eq!(
        json_out,
        r#"[{"custom_tag":"parsed:alpha"},{"custom_tag":"parsed:beta"},{"custom_tag":"parsed:gamma"}]"#
    );

    let node = unsafe {
        parse_json_value(
            w.as_mut(),
            r#"{"val": 42, "node_label": "root"}"#,
            m.ty_node,
        )
    }
    .expect("node parse");
    let node_json =
        unsafe { stringify_json_value(w.as_mut(), node, m.ty_node) }.expect("node stringify");
    assert_eq!(node_json, r#"{"node_label":"root","val":42}"#);
}

#[test]
fn p1_3_and_p1_4_json_enum_map_keys_and_clean_union_fallback() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let map_val = unsafe { parse_json_value(w.as_mut(), r#"{"red": 7}"#, m.ty_enum_int_map) }
        .expect("map<Color, int> should parse");
    let r_map = w.push_root(map_val);
    let red_ev = Value::ptr(tag::ENUM_VARIANT, m.color_red.cast::<()>());
    let cur_map = w.get_root(r_map);
    assert_eq!(
        unsafe { map_get_or_null(&mut w, cur_map, red_ev).as_int() },
        Some(7)
    );
    let cur_map = w.get_root(r_map);
    let roundtrip = unsafe { stringify_json_value(w.as_mut(), cur_map, m.ty_enum_int_map) }
        .expect("enum map stringify");
    assert_eq!(roundtrip, r#"{"red":7}"#);

    let bad = unsafe { parse_json_value(w.as_mut(), r#"{"blue": 7}"#, m.ty_enum_int_map) };
    assert!(bad.is_err());

    let union_val = unsafe { parse_json_value(w.as_mut(), "123", m.ty_union_fallback) }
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
        let slot0 =
            unsafe { (*InstanceObject::slots_ptr_raw(slice[2].as_ptr_unchecked())).get_relaxed() };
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
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let exc = unsafe { w.alloc_instance(m.throwing_err_class) };
    let r_exc = w.push_root(exc);
    let ctx = w.alloc_string("preserved-heap-context");
    let cur_exc = w.get_root(r_exc);
    w.pop_roots_to(r_exc);
    w.set_exception_with_context(cur_exc, ctx);
    unsafe { *out = Value::NULL };
}

struct GreetTables {
    _params: Box<[ExportedParam; 5]>,
    _funcs: Box<[ExportedFunc; 2]>,
    table: ExportTable,
    bad_table: ExportTable,
}

fn make_greet_tables() -> GreetTables {
    let m = meta();
    let params = Box::new([
        ExportedParam {
            name_ptr: b"name".as_ptr(),
            name_len: 4,
            ty: m.ty_string,
            has_default: 0,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"times".as_ptr(),
            name_len: 5,
            ty: m.ty_int,
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"custom".as_ptr(),
            name_len: 6,
            ty: m.ty_custom,
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"verbose".as_ptr(),
            name_len: 7,
            ty: m.ty_opt_bool,
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: b"mode".as_ptr(),
            name_len: 4,
            ty: m.ty_lit_fast,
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
            return_ty: m.ty_string,
        },
        ExportedFunc {
            name_ptr: b"fail".as_ptr(),
            name_len: 4,
            doc_ptr: b"Always throws".as_ptr(),
            doc_len: 13,
            trampoline: fail_with_gc_ctx_trampoline,
            params_ptr: ptr::null(),
            param_count: 0,
            return_ty: m.ty_null,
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
    let v = unsafe {
        (*InstanceObject::slots_ptr_raw(slice[0].as_ptr_unchecked()))
            .get_relaxed()
            .as_int()
            .unwrap_or(0)
    };
    let bonus = slice[1].as_int().unwrap_or(0);
    unsafe { *out = Value::int(v + bonus) };
}

#[test]
fn ops_strings_arrays_eq_type_tests_and_virtual_dispatch() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let hello = w.alloc_string("hello ");
    let r_hello = w.push_root(hello);
    let world = w.alloc_string("world");
    let cur_hello = w.get_root(r_hello);
    let concat = unsafe { string_concat(&mut w, cur_hello, world) };
    assert_eq!(unsafe { string_len(concat) }, 11);
    let expected = w.alloc_string("hello world");
    assert!(unsafe { string_eq(concat, expected) });

    let arr = w.alloc_array(0, thin_type(m.ty_int));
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
    assert!(unsafe { is_type(&mut w, cur_arr, m.ty_int_array) });
    assert!(unsafe { is_type(&mut w, Value::float(1.5), m.ty_float) });
    assert!(unsafe { is_type(&mut w, Value::bool(true), m.ty_bool) });
    let ev = unsafe { parse_json_value(w.as_mut(), r#""red""#, m.ty_enum).unwrap() };
    assert!(unsafe { is_type(&mut w, ev, m.ty_enum) });

    let n1 = unsafe { w.alloc_instance(m.node_class) };
    let rn1 = w.push_root(n1);
    let n2 = unsafe { w.alloc_instance(m.node_class) };
    let rn2 = w.push_root(n2);
    let cur1 = w.get_root(rn1);
    let cur2 = w.get_root(rn2);
    unsafe {
        virtual_field_set(&mut w, cur1, Some(m.scorable_iface), 0, Value::int(30));
        virtual_field_set(&mut w, cur2, Some(m.scorable_iface), 0, Value::int(30));
    }
    let cur1 = w.get_root(rn1);
    let cur2 = w.get_root(rn2);
    assert_eq!(
        unsafe { virtual_field_get(&mut w, cur1, Some(m.scorable_iface), 0).as_int() },
        Some(30)
    );
    assert!(unsafe { is_type(&mut w, cur1, m.ty_iface) });
    assert!(unsafe { value_eq(&mut w, cur1, cur2) });

    let extra_arg = [Value::int(12)];
    let (h1, p1) = w.get_root(rn1).to_parts();
    let mut call_out = Value::NULL;
    unsafe {
        baml_rt_virtual_call(
            w.as_mut(),
            h1,
            p1,
            Some(m.scorable_iface),
            0,
            extra_arg.as_ptr(),
            extra_arg.len(),
            &raw mut call_out,
        );
    }
    assert!(!w.has_exception());
    assert_eq!(call_out.as_int(), Some(42));

    let cur1 = w.get_root(rn1);
    let direct_out = unsafe { virtual_call(&mut w, cur1, Some(m.scorable_iface), 0, &extra_arg) };
    assert_eq!(direct_out.as_int(), Some(42));

    let arr_obj = w.get_root(r_arr).as_ptr_unchecked().cast::<ArrayObject>();
    let storage = unsafe { (*arr_obj).ptr.expect("array storage present") };
    let first = unsafe {
        (*ArrayStorageObject::data_ptr_raw(storage.addr().as_ptr().cast())).get_relaxed()
    };
    assert_eq!(first.as_int(), Some(1));
}

#[test]
fn p1_8_cycle_guards_prevent_stack_overflow() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let n1 = unsafe { w.alloc_instance(m.node_class) };
    let r1 = w.push_root(n1);
    let n2 = unsafe { w.alloc_instance(m.node_class) };
    let r2 = w.push_root(n2);
    unsafe {
        let s1 = InstanceObject::slots_ptr_raw(w.get_root(r1).as_ptr_unchecked());
        let s2 = InstanceObject::slots_ptr_raw(w.get_root(r2).as_ptr_unchecked());
        (*s1.add(0)).store_pub(Value::int(1));
        (*s1.add(1)).store_pub(w.get_root(r1));
        (*s2.add(0)).store_pub(Value::int(1));
        (*s2.add(1)).store_pub(w.get_root(r2));
    }

    let v1 = w.get_root(r1);
    let rendered = unsafe { format_value_to_string(&mut w, v1) }.expect("cyclic format");
    assert!(rendered.contains("<...>"));

    let v1 = w.get_root(r1);
    let v2 = w.get_root(r2);
    assert!(!unsafe { value_eq(&mut w, v1, v2) });
    assert!(w.take_exception().is_some());

    let v1 = w.get_root(r1);
    let err = unsafe { stringify_json_value(&mut w, v1, m.ty_node) };
    assert!(err.is_err());
}

#[test]
fn geometric_semi_space_sizing_reuses_spare_and_shrinks_when_live_drops() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4 * 1024);

    for _ in 0..18 {
        let n = unsafe { w.alloc_instance(m.node_class) };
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

    for _ in 0..7 {
        let n = unsafe { w.alloc_instance(m.node_class) };
        w.push_root(n);
        w.collect(0);
        assert_eq!(w.runtime.heap.space_size(), 8 * 1024);
        let cur = w.runtime.heap.space_start();
        assert!(cur == addr_a || cur == addr_b);
    }

    // Grow much further, then drop all live roots and verify heap shrinks back toward initial size!
    for _ in 0..200 {
        let n = unsafe { w.alloc_instance(m.node_class) };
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

    let m = meta();
    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 128 * 1024);
    let stress = runtime.heap.is_stress_gc();
    let writer_iters = if stress { 30 } else { 400 };

    // Initialize shared ArrayObject in global slot 0 with 16 initial tagged ints.
    {
        let mut init_w = OSWorker::new(Arc::clone(&runtime));
        let arr = init_w.alloc_array(16, thin_type(m.ty_int));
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

    let m = meta();
    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 128 * 1024);
    let stress = runtime.heap.is_stress_gc();
    let writer_iters = if stress { 25 } else { 300 };

    // Initialize shared MapObject in global slot 0 with 32 baseline int->int keys.
    {
        let mut init_w = OSWorker::new(Arc::clone(&runtime));
        let map = init_w.alloc_map(8, thin_type(m.ty_int), thin_type(m.ty_int));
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

    // 4 Readers: lock-free epoch seqlock `map_has`, `map_get_or_null`, `map_get`!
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
    const THREADS: usize = 8;
    const ITERS: usize = 50_000;
    const MAGIC: u64 = 0x1000_0001_0000_0001;

    let make_pair = |tag_val: u64| -> Value {
        // Keep the top byte zero so Value::BUSY_WORD is never set in test values.
        let hdr = tag_val & 0x00FF_FFFF_FFFF_FFFF;
        let pay = hdr.wrapping_mul(MAGIC);
        #[allow(clippy::cast_possible_truncation)]
        Value::from_parts(hdr as usize, pay as usize)
    };
    let check_untorn = |v: Value| {
        let (hdr, pay) = v.to_parts();
        assert_eq!(
            pay as u64,
            (hdr as u64).wrapping_mul(MAGIC),
            "TORN 128-BIT VALUE READ: header={hdr:#018x}, payload={pay:#018x}"
        );
    };

    let slot = Arc::new(SharedValue::new(make_pair(1)));
    let barrier = Arc::new(Barrier::new(THREADS));
    let cas_successes = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::with_capacity(THREADS);
    for tid in 0..THREADS {
        let slot = Arc::clone(&slot);
        let barrier = Arc::clone(&barrier);
        let cas_successes = Arc::clone(&cas_successes);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for iter in 0..ITERS {
                let tag_val = ((tid as u64 + 1) << 20) | (iter as u64 + 1);
                let next = make_pair(tag_val);
                match (tid + iter) % 4 {
                    0 => {
                        let cur = slot.get();
                        check_untorn(cur);
                        match slot.compare_exchange(cur, next) {
                            Ok(prev) => {
                                check_untorn(prev);
                                cas_successes.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(actual) => check_untorn(actual),
                        }
                    }
                    1 => {
                        let prev = slot.swap(next);
                        check_untorn(prev);
                        let observed = slot.get();
                        check_untorn(observed);
                    }
                    _ => {
                        slot.store_pub(next);
                        let observed = slot.get_relaxed();
                        check_untorn(observed);
                    }
                }
            }
        }));
    }

    for h in handles {
        h.join().expect("worker thread must not panic");
    }
    let final_val = slot.get_relaxed();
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
fn alloc_string_slice_large_string_survives_gc() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let big = "a".repeat(EXTERNAL_BYTES_GC_THRESHOLD) + "TARGET_SLICE" + &"z".repeat(64);
    let ext = w.alloc_string(&big);
    assert_eq!(ext.type_id(), tag::STRING);

    let (ph, pp) = ext.to_parts();
    let mut out = Value::NULL;
    unsafe {
        baml_rt_alloc_string_slice(
            w.as_mut(),
            ph,
            pp,
            EXTERNAL_BYTES_GC_THRESHOLD,
            "TARGET_SLICE".len(),
            &raw mut out,
        );
    }
    assert_eq!(out.type_id(), tag::SMOL_STRING);
    assert_eq!(unsafe { read_str(out) }, Some("TARGET_SLICE"));
}

#[test]
fn is_type_guards_cyclic_array_without_stack_overflow() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let arr = w.alloc_array(2, None);
    let r_arr = w.push_root(arr);
    // Build a self-referential array: a[0] = a.
    let cur = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur, cur) };

    // Build a deeply nested list type exceeding MAX_RECURSION_DEPTH.
    let mut ty = RealizedTy::Int;
    for _ in 0..=(MAX_RECURSION_DEPTH + 4) {
        ty = RealizedTy::List(Box::new(ty));
    }
    let deep_arr_ty = TypeObject::new(None, ty);

    let cur = w.get_root(r_arr);
    // Must terminate cleanly via MAX_RECURSION_DEPTH without overflowing the stack.
    let matched = unsafe { is_type(&mut w, cur, &raw const deep_arr_ty) };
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
    let arr = w.alloc_array(4, None);
    let r_arr = w.push_root(arr);

    let owned =
        unsafe { w.alloc_rust_instance(None, ptr::dangling_mut::<c_void>(), Some(drop_elem), &[]) };
    let cur_arr = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur_arr, owned) };

    // While in array, GC keeps RustInstanceObject alive.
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
    let shared_arc = ThinArc::<[u8]>::from(&[10u8, 20, 30, 40][..]);
    let b = w.alloc_bytes_from_arc(shared_arc.clone());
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
    // Original shared ThinArc must remain untouched thanks to copy-on-write!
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
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    unsafe {
        baml_rt_register_json_error_classes(
            w.as_mut(),
            Some(m.parse_err_class),
            Some(m.decode_err_class),
            Some(m.ser_err_class),
        );
    }

    // 1. Syntax error -> ParseError { message }
    let bad_json = w.alloc_string("{bad");
    let (h, p) = bad_json.to_parts();
    let mut out = Value::NULL;
    unsafe { baml_rt_json_parse(w.as_mut(), h, p, m.ty_int, &raw mut out) };
    let (exc, _) = w.take_exception().expect("syntax error must throw");
    assert_eq!(exc.type_id(), tag::INSTANCE);
    let inst_raw = exc.as_ptr_unchecked();
    let inst_thin =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst_raw.cast())) };
    assert_eq!(unsafe { *inst_thin.as_ref().class() }, m.parse_err_class);
    let msg = unsafe { (*InstanceObject::slots_ptr_raw(inst_raw)).get_relaxed() };
    assert!(unsafe { read_str(msg) }.is_some_and(|s| !s.is_empty()));

    // 2. Shape mismatch in array element -> DecodeError { message, path: "[1]" }
    let bad_shape = w.alloc_string("[1, \"oops\"]");
    let (h2, p2) = bad_shape.to_parts();
    unsafe { baml_rt_json_parse(w.as_mut(), h2, p2, m.ty_int_array, &raw mut out) };
    let (exc2, _) = w.take_exception().expect("shape mismatch must throw");
    assert_eq!(exc2.type_id(), tag::INSTANCE);
    let inst2_raw = exc2.as_ptr_unchecked();
    let inst2_thin =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst2_raw.cast())) };
    assert_eq!(unsafe { *inst2_thin.as_ref().class() }, m.decode_err_class);
    let path2 = unsafe { (*InstanceObject::slots_ptr_raw(inst2_raw).add(1)).get_relaxed() };
    assert_eq!(unsafe { read_str(path2) }, Some("[1]"));

    // 3. Serialization error on non-finite float -> SerializationError { message, path: "", reason: "non_finite" }
    let nan_val = Value::float(f64::NAN);
    let (nh, np) = nan_val.to_parts();
    unsafe { baml_rt_json_stringify(w.as_mut(), nh, np, ptr::null(), &raw mut out) };
    let (exc3, _) = w.take_exception().expect("NaN stringify must throw");
    assert_eq!(exc3.type_id(), tag::INSTANCE);
    let inst3_raw = exc3.as_ptr_unchecked();
    let inst3_thin =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst3_raw.cast())) };
    assert_eq!(unsafe { *inst3_thin.as_ref().class() }, m.ser_err_class);
    let reason3 = unsafe { (*InstanceObject::slots_ptr_raw(inst3_raw).add(2)).get_relaxed() };
    assert_eq!(unsafe { read_str(reason3) }, Some("non_finite"));
}

#[test]
fn static_metadata_lookup_rust_instance_and_twos_complement_bigint() {
    static BOX_DROPS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn drop_u64(data: *mut c_void) {
        BOX_DROPS.fetch_add(1, Ordering::SeqCst);
        unsafe { drop(Box::from_raw(data.cast::<u64>())) };
    }

    let m = meta();

    // 1. C-ABI class & enum lookup return exact 8-byte Option<ThinPtr<T>>.
    let looked_up_cls =
        unsafe { baml_native_rt_lookup_class(b"test".as_ptr(), 4, b"RustBox".as_ptr(), 7) };
    assert_eq!(looked_up_cls, Some(m.rust_box_class));

    let looked_up_enum =
        unsafe { baml_native_rt_lookup_enum(b"test".as_ptr(), 4, b"Color".as_ptr(), 5) };
    assert_eq!(looked_up_enum, Some(m.color_enum));

    // 2. RustInstanceObject allocation + data extraction + finalization through native_abi.
    BOX_DROPS.store(0, Ordering::SeqCst);
    {
        let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
        let raw_payload = Box::into_raw(Box::new(0xDEAD_BEEF_CAFE_BABEu64)).cast::<c_void>();
        let mut val = Value::NULL;
        unsafe {
            baml_native_rt_alloc_rust_class(
                w.as_mut(),
                b"test".as_ptr(),
                4,
                b"RustBox".as_ptr(),
                7,
                raw_payload,
                drop_u64,
                &raw mut val,
            );
        }
        assert_eq!(val.type_id(), tag::RUST_INSTANCE);
        let r_val = w.push_root(val);
        w.collect(0);
        assert_eq!(BOX_DROPS.load(Ordering::SeqCst), 0);

        let cur = w.get_root(r_val);
        let extracted = unsafe { baml_native_rt_rust_class_ptr(&raw const cur) };
        assert_eq!(
            unsafe { *extracted.cast::<u64>() },
            0xDEAD_BEEF_CAFE_BABEu64
        );
        w.pop_roots_to(0);
        w.collect(0);
        assert_eq!(BOX_DROPS.load(Ordering::SeqCst), 1);
    }

    // 3. Two's-complement BigInt arithmetic (positive, negative, large > 128-bit).
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    let a = w.alloc_bigint_i128(1_000_000_000_000_000_000_000_000i128);
    let ra = w.push_root(a);
    let b = w.alloc_bigint_i128(-250_000_000_000_000_000_000_000i128);
    let rb = w.push_root(b);

    let mut sum = Value::NULL;
    let (ah, ap) = w.get_root(ra).to_parts();
    let (bh, bp) = w.get_root(rb).to_parts();
    unsafe { baml_rt_bigint_binop(w.as_mut(), 0, ah, ap, bh, bp, &raw mut sum) };
    let r_sum = w.push_root(sum);
    let cur_sum = w.get_root(r_sum);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_sum) }.as_deref(),
        Some("750000000000000000000000")
    );

    let mut diff = Value::NULL;
    let (ah, ap) = w.get_root(ra).to_parts();
    let (bh, bp) = w.get_root(rb).to_parts();
    unsafe { baml_rt_bigint_binop(w.as_mut(), 1, ah, ap, bh, bp, &raw mut diff) };
    let r_diff = w.push_root(diff);
    let cur_diff = w.get_root(r_diff);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_diff) }.as_deref(),
        Some("1250000000000000000000000")
    );

    let mut prod = Value::NULL;
    let (ah, ap) = w.get_root(ra).to_parts();
    let (bh, bp) = w.get_root(rb).to_parts();
    unsafe { baml_rt_bigint_binop(w.as_mut(), 2, ah, ap, bh, bp, &raw mut prod) };
    let r_prod = w.push_root(prod);
    let cur_prod = w.get_root(r_prod);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_prod) }.as_deref(),
        Some("-250000000000000000000000000000000000000000000000")
    );

    let mut quot = Value::NULL;
    let (ph, pp) = w.get_root(r_prod).to_parts();
    let (bh, bp) = w.get_root(rb).to_parts();
    unsafe { baml_rt_bigint_binop(w.as_mut(), 3, ph, pp, bh, bp, &raw mut quot) };
    let r_quot = w.push_root(quot);
    let cur_quot = w.get_root(r_quot);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_quot) }.as_deref(),
        Some("1000000000000000000000000")
    );

    let mut neg = Value::NULL;
    let (qh, qp) = w.get_root(r_quot).to_parts();
    unsafe { baml_rt_bigint_neg(w.as_mut(), qh, qp, &raw mut neg) };
    assert_eq!(
        unsafe { format_value_to_string(&mut w, neg) }.as_deref(),
        Some("-1000000000000000000000000")
    );
    w.pop_roots_to(0);
}
