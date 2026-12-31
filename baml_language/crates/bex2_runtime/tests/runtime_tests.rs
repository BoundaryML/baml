#![cfg(not(stackless))]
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

use baml_type::RealizedTy;
use bex2_abi::{
    BigintOp, CLASS_HOOK_CLEANUP, CLASS_HOOK_EQ, CLASS_HOOK_FROM_JSON, CLASS_HOOK_HASH,
    CLASS_HOOK_TO_JSON, CLASS_HOOK_TO_STRING, EXPORT_TABLE_VERSION, ExportTable, ExportedFunc,
    ExportedParam, HOOK_STEP_DONE, HOOK_STEP_TAIL_CALL, HookStepOut, OSWorker, PACK_MODE_SINGLE,
    PACK_MODE_SUBCOMMANDS, PackDispatch, PackTarget, RtPanic, Runtime, StaticClassDesc,
    StaticEnumDesc, StaticEnumVariantDesc, StaticFieldDesc, StaticFuncDesc, StaticHead,
    StaticImplRuleDesc, StaticInterfaceBoundDesc, StaticInterfaceDesc, StaticLangPackage,
    StaticPackageDesc, StaticPackageKind, StaticProgramMetadata, StaticRuntimeTables,
    StaticWellKnown, TAG_OBJ_GENERIC, TAG_OBJ_STRING, TAG_OBJ_TYPE, TrampolineFn, VirtualFrameArgs,
    WellKnownClass, array_storage_data_ptr, closure_captures_ptr, enum_variant_to_value,
    instance_slots_ptr, rust_instance_to_value, tuple_data_ptr, value_as_raw_ptr, value_from_parts,
    value_layout, value_raw_payload, value_to_parts,
};
use bex2_heap::{EXTERNAL_BYTES_GC_THRESHOLD, STACK_MAP_VALUE, StackMaps, object_byte_size};
use bex2_heap_types::{
    AbiFn, AbiMutPtr, AbiPtr, ArrayObject, CalleeLayout, CellObject, ClassObject, ClosureObject,
    EntryPoint, EnumObject, EnumVariantObject, ImageTypeId, InstanceObject, InterfaceObject,
    MapIndexObject, MapObject, Object, ObjectHeader, ObjectLayout, RawFunctionObject,
    RustInstanceData, RustInstanceObject, RustPayloadVTable, SharedValue, StringObject, ThinArc,
    ThinPtr, TypeDesc, TypeObject, Value,
};
use bex2_runtime::{
    alloc_abi::{baml_rt_collect, baml_rt_safepoint_or_overflow, baml_rt_safepoint_poll},
    cli_entry::run_packed_cli,
    json::{parse_json_value, stringify_json_value},
    native_abi::{
        NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT, baml_native_rt_alloc_instance_by_class,
        baml_native_rt_alloc_rust_class_by_class, baml_native_rt_array_new_typed,
        baml_native_rt_array_push, baml_native_rt_async_drop, baml_native_rt_async_poll,
        baml_native_rt_async_root_get, baml_native_rt_async_root_push, baml_native_rt_async_start,
        baml_native_rt_enter_native, baml_native_rt_exit_native, baml_native_rt_get_root,
        baml_native_rt_map_new_typed, baml_native_rt_map_remove, baml_native_rt_map_set,
        baml_native_rt_pop_roots_to, baml_native_rt_push_root, baml_native_rt_root_mark,
        baml_native_rt_throw_panic, baml_rt_init_static_metadata,
    },
    ops::{
        MAX_RECURSION_DEPTH, alloc_num_bigint, array_concat, array_filled, array_get, array_join,
        array_len, array_pop, array_push, array_push_local, array_release_fields,
        array_release_local, array_reverse, array_set, array_slice, baml_rt_bigint_binop,
        baml_rt_bigint_cmp, baml_rt_bigint_neg, baml_rt_bytes_to_string_lossy,
        baml_rt_bytes_zeroes, baml_rt_string_from_utf8, bigint_to_num, deep_copy, format_float,
        format_value_to_string, hash_value, is_type, map_entry_at, map_get, map_get_or_null,
        map_has, map_keys, map_len, map_remove, map_set, map_values, read_str,
        resolve_virtual_field_slot_index, resolve_virtual_trampoline, string_concat, string_eq,
        string_len, string_slice, value_eq, virtual_field_get, virtual_field_set,
    },
    resumable::{
        baml_rt_driver_resume, baml_rt_error_context_to_string_start, baml_rt_json_from_start,
        baml_rt_json_parse_start, baml_rt_json_stringify_start, baml_rt_json_to_start,
        baml_rt_map_set_start, baml_rt_value_to_string_start,
    },
};

unsafe fn drive_resumable_test(
    w: &mut OSWorker,
    start_fn: impl FnOnce(&mut OSWorker, &mut HookStepOut) -> u8,
) -> Value {
    let mut step = HookStepOut::ZERO;
    let mut status = start_fn(w, &mut step);
    while status != HOOK_STEP_DONE {
        let mark = w.root_mark();
        let r_state = w.push_root(step.state_or_result);
        let r_roots = w.push_root(step.roots);
        let r_ta = w.push_root(step.type_args_arr);

        #[allow(clippy::cast_possible_truncation)]
        let argc = (step.argc as usize).min(step.args.len());
        let mut args_buf = step.args;
        let ext_mark = w.external_root_mark();
        let args_base = args_buf.as_mut_ptr();
        for i in 0..argc {
            unsafe { w.push_external_value_root(args_base.add(i)) };
        }

        let trampoline: TrampolineFn = unsafe { std::mem::transmute(step.fn_ptr) };
        let mut hook_ret = Value::NULL;
        let w_ptr = ptr::from_mut(w).cast::<c_void>();
        unsafe {
            trampoline(
                w_ptr,
                args_base.cast_const(),
                argc,
                &raw mut hook_ret,
                ptr::null(),
                0,
            );
        }
        w.pop_external_roots_to(ext_mark);

        if status == HOOK_STEP_TAIL_CALL {
            w.pop_roots_to(mark);
            return hook_ret;
        }
        let cur_state = w.get_root(r_state);
        let cur_roots = w.get_root(r_roots);
        let _ = w.get_root(r_ta);
        w.pop_roots_to(mark);

        let (sh, sp) = value_to_parts(cur_state);
        let (rh, rp) = value_to_parts(cur_roots);
        let (reth, retp) = value_to_parts(hook_ret);
        step = HookStepOut::ZERO;
        status = unsafe { baml_rt_driver_resume(w, sh, sp, rh, rp, reth, retp, &raw mut step) };
    }
    step.state_or_result
}

struct TestMeta {
    node_class: ThinPtr<ClassObject>,
    cleanup_class: ThinPtr<ClassObject>,
    custom_class: ThinPtr<ClassObject>,
    throwing_err_class: ThinPtr<ClassObject>,
    parse_err_class: ThinPtr<ClassObject>,
    decode_err_class: ThinPtr<ClassObject>,
    ser_err_class: ThinPtr<ClassObject>,
    rust_box_class: ThinPtr<ClassObject>,
    timing_class: ThinPtr<ClassObject>,
    color_enum: ThinPtr<EnumObject>,
    color_red: *const EnumVariantObject,
    scorable_iface: ThinPtr<InterfaceObject>,
    bound_box_class: ThinPtr<ClassObject>,
    bounded_named_iface: ThinPtr<InterfaceObject>,
    bounded_container_iface: ThinPtr<InterfaceObject>,
    ty_with_marker: *const TypeObject,
    ty_non_marker: *const TypeObject,
    ty_null: *const TypeObject,
    ty_bool: *const TypeObject,
    ty_int: *const TypeObject,
    ty_float: *const TypeObject,
    ty_string: *const TypeObject,
    ty_bigint: *const TypeObject,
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
    ty_timing: *const TypeObject,
    ty_shared_keys: *const TypeObject,
    ty_shared_keys_hooked: *const TypeObject,
    static_hello_long: *const StringObject,
}

unsafe impl Send for TestMeta {}
unsafe impl Sync for TestMeta {}

static TEST_META: OnceLock<TestMeta> = OnceLock::new();

fn meta() -> &'static TestMeta {
    TEST_META.get_or_init(|| {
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
        const TY_BIGINT: u32 = 18;
        const TY_TIMING: u32 = 19;
        const TY_REST_MAP: u32 = 20;
        const TY_SHARED_KEYS: u32 = 21;
        const TY_SHARED_KEYS_HOOKED: u32 = 22;
        const TY_WITH_MARKER: u32 = 23;
        const TY_NON_MARKER: u32 = 24;
        const TY_PARAM_0: u32 = 25;
        const TY_BOUND_BOX_T: u32 = 26;

        const CLS_NODE: u32 = 0;
        const CLS_CLEANUP: u32 = 1;
        const CLS_CUSTOM: u32 = 2;
        const CLS_THROWING_ERR: u32 = 3;
        const CLS_PARSE_ERR: u32 = 4;
        const CLS_DECODE_ERR: u32 = 5;
        const CLS_SER_ERR: u32 = 6;
        const CLS_RUST_BOX: u32 = 7;
        const CLS_TIMING: u32 = 8;
        const CLS_SHARED_KEYS: u32 = 9;
        const CLS_SHARED_KEYS_HOOKED: u32 = 10;
        const CLS_WITH_MARKER: u32 = 11;
        const CLS_NON_MARKER: u32 = 12;
        const CLS_BOUND_BOX: u32 = 13;

        const IFACE_MARKER: u32 = 1;
        const IFACE_BOUNDED_NAMED: u32 = 2;
        const IFACE_BOUNDED_CONTAINER: u32 = 3;

        const FN_CLEANUP: u32 = 0;
        const FN_CUSTOM_FROM_JSON: u32 = 1;
        const FN_CUSTOM_TO_JSON: u32 = 2;
        const FN_THROWING_FROM_JSON: u32 = 3;
        const FN_THROWING_TO_STRING: u32 = 4;
        const FN_NODE_DESCRIBE: u32 = 5;

        let shared_keys_class = |name: &str, type_tag, tail_ty| {
            let field = |name: &str, ty_idx| StaticFieldDesc {
                name: name.to_owned(),
                ty_idx,
                ..Default::default()
            };
            let id = || Some("id".to_owned());
            StaticClassDesc {
                pkg_idx: 0,
                name: name.to_owned(),
                type_tag,
                fields: vec![
                    field("id", TY_INT),
                    StaticFieldDesc {
                        json_rename: id(),
                        ..field("renamed", TY_INT)
                    },
                    StaticFieldDesc {
                        alias: id(),
                        ..field("aliased", TY_UNKNOWN)
                    },
                    StaticFieldDesc {
                        json_flatten: true,
                        ..field("rest", TY_REST_MAP)
                    },
                    StaticFieldDesc {
                        json_rename: id(),
                        ..field("last", TY_UNKNOWN)
                    },
                    StaticFieldDesc {
                        json_rename: id(),
                        skip: true,
                        ..field("skipped", TY_UNKNOWN)
                    },
                    field("tail", tail_ty),
                ],
                ..Default::default()
            }
        };

        let fn_ptrs: [*const u8; 6] = [
            test_instance_cleanup as *const u8,
            custom_from_json_with_gc as *const u8,
            custom_to_json as *const u8,
            throwing_from_json as *const u8,
            throwing_to_string as *const u8,
            node_describe_gc_impl as *const u8,
        ];

        let program = StaticProgramMetadata {
            root_package_idx: 0,
            packages: vec![
                StaticPackageDesc {
                    kind: StaticPackageKind::Ordinary,
                    name: "test".to_owned(),
                    version: "0.0.0".to_owned(),
                    ..Default::default()
                },
                StaticPackageDesc {
                    kind: StaticPackageKind::Language(StaticLangPackage::Baml),
                    name: "baml".to_owned(),
                    version: "0.0.0".to_owned(),
                    ..Default::default()
                },
            ],
            classes: vec![
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Node".to_owned(),
                    type_tag: 100,
                    fields: vec![
                        StaticFieldDesc {
                            name: "val".to_owned(),
                            ty_idx: TY_INT,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "next".to_owned(),
                            json_omit_null: true,
                            ty_idx: TY_UNKNOWN,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "label".to_owned(),
                            json_rename: Some("node_label".to_owned()),
                            json_omit_null: true,
                            ty_idx: TY_OPT_STRING,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Resource".to_owned(),
                    type_tag: 101,
                    methods: vec![(CLASS_HOOK_CLEANUP.to_owned(), FN_CLEANUP)],
                    cleanup: Some(0),
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Custom".to_owned(),
                    type_tag: 102,
                    fields: vec![StaticFieldDesc {
                        name: "tag".to_owned(),
                        ty_idx: TY_STRING,
                        ..Default::default()
                    }],
                    methods: vec![
                        (CLASS_HOOK_FROM_JSON.to_owned(), FN_CUSTOM_FROM_JSON),
                        (CLASS_HOOK_TO_JSON.to_owned(), FN_CUSTOM_TO_JSON),
                    ],
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "BadErr".to_owned(),
                    type_tag: 103,
                    methods: vec![
                        (CLASS_HOOK_FROM_JSON.to_owned(), FN_THROWING_FROM_JSON),
                        (CLASS_HOOK_TO_STRING.to_owned(), FN_THROWING_TO_STRING),
                    ],
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "ParseError".to_owned(),
                    namespace_path: Some("json".to_owned()),
                    type_tag: 104,
                    fields: vec![StaticFieldDesc {
                        name: "message".to_owned(),
                        ty_idx: TY_STRING,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "DecodeError".to_owned(),
                    namespace_path: Some("json".to_owned()),
                    type_tag: 105,
                    fields: vec![
                        StaticFieldDesc {
                            name: "message".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "path".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "SerializationError".to_owned(),
                    namespace_path: Some("json".to_owned()),
                    type_tag: 106,
                    fields: vec![
                        StaticFieldDesc {
                            name: "message".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "path".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "reason".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "RustBox".to_owned(),
                    type_tag: 107,
                    is_rust: true,
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "Timing".to_owned(),
                    type_tag: 108,
                    fields: vec![
                        StaticFieldDesc {
                            name: "label".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "millis".to_owned(),
                            ty_idx: TY_BIGINT,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                // 9, 10: fields that share the JSON key `id`, without and with a from_json hook
                shared_keys_class("SharedKeys", 109, TY_UNKNOWN),
                shared_keys_class("SharedKeysHooked", 110, TY_CUSTOM),
                // 11, 12, 13: generic bounded interface field resolution classes
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "WithMarker".to_owned(),
                    type_tag: 111,
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "NonMarker".to_owned(),
                    type_tag: 112,
                    ..Default::default()
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "BoundBox".to_owned(),
                    type_tag: 113,
                    type_args: 1,
                    fields: vec![
                        StaticFieldDesc {
                            name: "name".to_owned(),
                            ty_idx: TY_STRING,
                            ..Default::default()
                        },
                        StaticFieldDesc {
                            name: "value".to_owned(),
                            ty_idx: TY_INT,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
            ],
            enums: vec![StaticEnumDesc {
                pkg_idx: 0,
                name: "Color".to_owned(),
                type_tag: 200,
                variants: vec![StaticEnumVariantDesc {
                    index: 0,
                    name: "Red".to_owned(),
                    json_rename: Some("red".to_owned()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            interfaces: vec![
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: "Scorable".to_owned(),
                    type_tag: 300,
                    method_names: vec!["describe".to_owned()],
                    default_fn_indices: vec![None],
                    impl_rules: vec![StaticImplRuleDesc {
                        owner_pkg_idx: 0,
                        for_ty_idx: TY_NODE,
                        method_fn_indices: vec![Some(FN_NODE_DESCRIBE)],
                        field_links: vec![0],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: "Marker".to_owned(),
                    type_tag: 301,
                    impl_rules: vec![StaticImplRuleDesc {
                        owner_pkg_idx: 0,
                        for_ty_idx: TY_WITH_MARKER,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: "BoundedNamed".to_owned(),
                    type_tag: 302,
                    field_count: 1,
                    impl_rules: vec![StaticImplRuleDesc {
                        owner_pkg_idx: 0,
                        for_ty_idx: TY_BOUND_BOX_T,
                        generic_param_bounds: vec![vec![StaticInterfaceBoundDesc {
                            iface_idx: IFACE_MARKER,
                            args_ty_indices: vec![],
                            assoc_bindings: vec![],
                        }]],
                        field_links: vec![1],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                StaticInterfaceDesc {
                    pkg_idx: 0,
                    name: "BoundedContainer".to_owned(),
                    type_tag: 303,
                    type_args: 1,
                    field_count: 1,
                    impl_rules: vec![StaticImplRuleDesc {
                        owner_pkg_idx: 0,
                        for_ty_idx: TY_BOUND_BOX_T,
                        generic_param_bounds: vec![vec![StaticInterfaceBoundDesc {
                            iface_idx: IFACE_MARKER,
                            args_ty_indices: vec![],
                            assoc_bindings: vec![],
                        }]],
                        interface_args_ty_indices: vec![TY_PARAM_0],
                        field_links: vec![2],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            type_aliases: vec![],
            types: vec![
                TypeDesc::Null,                             // 0
                TypeDesc::Bool,                             // 1
                TypeDesc::Int,                              // 2
                TypeDesc::Float,                            // 3
                TypeDesc::String,                           // 4
                TypeDesc::Unknown,                          // 5
                TypeDesc::Array(ImageTypeId(TY_INT)),       // 6
                TypeDesc::Optional(ImageTypeId(TY_STRING)), // 7
                TypeDesc::Optional(ImageTypeId(TY_BOOL)),   // 8
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_NODE),
                    type_args: vec![],
                }, // 9
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_CUSTOM),
                    type_args: vec![],
                }, // 10
                TypeDesc::Array(ImageTypeId(TY_CUSTOM)),    // 11
                TypeDesc::Enum(StaticHead::Enum(0)),        // 12
                TypeDesc::Map {
                    key: ImageTypeId(TY_ENUM),
                    value: ImageTypeId(TY_INT),
                }, // 13
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_THROWING_ERR),
                    type_args: vec![],
                }, // 14
                TypeDesc::Union(vec![ImageTypeId(TY_THROWING_ERR), ImageTypeId(TY_INT)]), // 15
                TypeDesc::Interface {
                    interface: StaticHead::Interface(0),
                    type_args: vec![],
                    assoc_bindings: vec![],
                }, // 16
                TypeDesc::LiteralString("fast".to_owned()), // 17
                TypeDesc::BigInt,                           // 18
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_TIMING),
                    type_args: vec![],
                }, // 19
                TypeDesc::Map {
                    key: ImageTypeId(TY_STRING),
                    value: ImageTypeId(TY_UNKNOWN),
                }, // 20
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_SHARED_KEYS),
                    type_args: vec![],
                }, // 21
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_SHARED_KEYS_HOOKED),
                    type_args: vec![],
                }, // 22
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_WITH_MARKER),
                    type_args: vec![],
                }, // 23
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_NON_MARKER),
                    type_args: vec![],
                }, // 24
                TypeDesc::TypeArgRef(0),                    // 25
                TypeDesc::Class {
                    class: StaticHead::Class(CLS_BOUND_BOX),
                    type_args: vec![ImageTypeId(TY_PARAM_0)],
                }, // 26
            ],
            functions: vec![
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "resource_cleanup".to_owned(),
                    entry_fn_ptr_idx: FN_CLEANUP,
                    ..Default::default()
                },
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "custom_from_json".to_owned(),
                    entry_fn_ptr_idx: FN_CUSTOM_FROM_JSON,
                    ..Default::default()
                },
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "custom_to_json".to_owned(),
                    entry_fn_ptr_idx: FN_CUSTOM_TO_JSON,
                    ..Default::default()
                },
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "throwing_from_json".to_owned(),
                    entry_fn_ptr_idx: FN_THROWING_FROM_JSON,
                    ..Default::default()
                },
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "throwing_to_string".to_owned(),
                    entry_fn_ptr_idx: FN_THROWING_TO_STRING,
                    ..Default::default()
                },
                StaticFuncDesc {
                    pkg_idx: 0,
                    name: "node_describe".to_owned(),
                    entry_fn_ptr_idx: FN_NODE_DESCRIBE,
                    ..Default::default()
                },
            ],
            globals: vec![],
            strings: vec!["hello-static-rodata-string-longer-than-29-bytes".to_owned()],
            well_known: StaticWellKnown::default(),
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
        let mut class_sym_values: Vec<*const u8> = vec![ptr::null(); program.classes.len()];
        let class_sym_ptrs: Vec<*mut *const u8> =
            class_sym_values.iter_mut().map(ptr::from_mut).collect();
        let mut enum_sym_values: Vec<*const u8> = vec![ptr::null(); program.enums.len()];
        let enum_sym_ptrs: Vec<*mut *const u8> =
            enum_sym_values.iter_mut().map(ptr::from_mut).collect();

        let tables = StaticRuntimeTables {
            classes_ptr: AbiMutPtr::new(class_slots.as_mut_ptr().cast()),
            class_count: class_slots.len() as u64,
            enums_ptr: AbiMutPtr::new(enum_slots.as_mut_ptr().cast()),
            enum_count: enum_slots.len() as u64,
            variants_ptr: AbiMutPtr::new(variant_slots.as_mut_ptr().cast()),
            variant_count: variant_slots.len() as u64,
            interfaces_ptr: AbiMutPtr::new(iface_slots.as_mut_ptr().cast()),
            interface_count: iface_slots.len() as u64,
            types_ptr: AbiMutPtr::new(type_slots.as_mut_ptr().cast()),
            type_count: type_slots.len() as u64,
            funcs_ptr: AbiMutPtr::new(func_slots.as_mut_ptr().cast()),
            func_count: func_slots.len() as u64,
            strings_ptr: AbiMutPtr::new(string_slots.as_mut_ptr().cast()),
            string_count: string_slots.len() as u64,
            export_type_patches_ptr: AbiPtr::new(ptr::null()),
            export_type_patch_count: 0,
            class_symbol_slots_ptr: AbiPtr::new(class_sym_ptrs.as_ptr().cast()),
            enum_symbol_slots_ptr: AbiPtr::new(enum_sym_ptrs.as_ptr().cast()),
        };

        unsafe {
            baml_rt_init_static_metadata(
                ptr::null_mut(),
                bytes.as_ptr(),
                bytes.len(),
                fn_ptrs.as_ptr(),
                fn_ptrs.len(),
                &raw const tables,
            );
        }

        for (i, slot) in class_slots.iter().enumerate() {
            let expected = slot
                .expect("class slot populated")
                .addr()
                .as_ptr()
                .cast::<u8>()
                .cast_const();
            assert_eq!(
                class_sym_values[i], expected,
                "class symbol slot {i} mismatch"
            );
        }
        for (i, slot) in enum_slots.iter().enumerate() {
            let expected = slot
                .expect("enum slot populated")
                .addr()
                .as_ptr()
                .cast::<u8>()
                .cast_const();
            assert_eq!(
                enum_sym_values[i], expected,
                "enum symbol slot {i} mismatch"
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
            timing_class: class_slots[CLS_TIMING as usize].expect("Timing class"),
            color_enum: enum_slots[0].expect("Color enum"),
            color_red: variant_slots[0],
            scorable_iface: iface_slots[0].expect("Scorable interface"),
            bound_box_class: class_slots[CLS_BOUND_BOX as usize].expect("BoundBox class"),
            bounded_named_iface: iface_slots[IFACE_BOUNDED_NAMED as usize]
                .expect("BoundedNamed interface"),
            bounded_container_iface: iface_slots[IFACE_BOUNDED_CONTAINER as usize]
                .expect("BoundedContainer interface"),
            ty_with_marker: type_slots[TY_WITH_MARKER as usize],
            ty_non_marker: type_slots[TY_NON_MARKER as usize],
            ty_null: type_slots[TY_NULL as usize],
            ty_bool: type_slots[TY_BOOL as usize],
            ty_int: type_slots[TY_INT as usize],
            ty_float: type_slots[TY_FLOAT as usize],
            ty_string: type_slots[TY_STRING as usize],
            ty_bigint: type_slots[TY_BIGINT as usize],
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
            ty_timing: type_slots[TY_TIMING as usize],
            ty_shared_keys: type_slots[TY_SHARED_KEYS as usize],
            ty_shared_keys_hooked: type_slots[TY_SHARED_KEYS_HOOKED as usize],
            static_hello_long: string_slots[0],
        }
    })
}

fn thin_type(ty: *const TypeObject) -> ThinPtr<TypeObject> {
    let nn = NonNull::new(ty.cast_mut().cast()).expect("non-null test TypeObject");
    unsafe { ThinPtr::from_addr(nn) }
}

unsafe fn alloc_test_rust_inst(
    w: &mut OSWorker,
    class: Option<ThinPtr<ClassObject>>,
    data: *mut c_void,
    vtable: Option<&'static RustPayloadVTable>,
) -> Value {
    let cls = class.unwrap_or_else(|| w.runtime().anonymous_rust_class());
    let payload = unsafe { RustInstanceData::new(data, vtable) };
    let ri = unsafe { w.alloc_rust_instance(cls, payload, &[]) };
    unsafe { rust_instance_to_value(ri) }
}

static OWNED_DROPS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn count_owned_drop(_data: *mut c_void) {
    OWNED_DROPS.fetch_add(1, Ordering::SeqCst);
}

static COUNT_OWNED_DROP_VTABLE: RustPayloadVTable = RustPayloadVTable {
    type_id: std::any::TypeId::of::<()>,
    drop_fn: count_owned_drop,
    clone_fn: None,
    eq_fn: None,
    hash_fn: None,
    share_fn: None,
    traced: None,
    drops_user_code: false,
};

#[test]
fn cheney_gc_stress_cyclic_dag_and_growth() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 512);
    let initial_space_start = w.runtime().heap.space_start();

    let node_a = unsafe { w.alloc_instance_val(m.node_class) };
    let ra = w.push_root(node_a);
    let node_b = unsafe { w.alloc_instance_val(m.node_class) };
    let rb = w.push_root(node_b);
    let shared_str = w.alloc_string_val("shared-payload");
    let rs = w.push_root(shared_str);

    unsafe {
        let a_slots = instance_slots_ptr(value_as_raw_ptr(w.get_root(ra)));
        let b_slots = instance_slots_ptr(value_as_raw_ptr(w.get_root(rb)));
        let s_val = w.get_root(rs);
        let no_gc = w.no_gc();
        w.heap().store_slot(no_gc, &*a_slots.add(0), Value::int(11));
        w.heap().store_slot(no_gc, &*a_slots.add(1), w.get_root(rb));
        w.heap().store_slot(no_gc, &*a_slots.add(2), s_val);

        w.heap().store_slot(no_gc, &*b_slots.add(0), Value::int(22));
        w.heap().store_slot(no_gc, &*b_slots.add(1), w.get_root(ra));
        w.heap().store_slot(no_gc, &*b_slots.add(2), s_val);
    }

    w.set_global(0, w.get_root(ra));
    w.pop_roots_to(0);

    let cell = w.alloc_cell_val(Value::int(999));
    let r_cell = w.push_root(cell);
    let c_val = w.get_root(r_cell);
    let layout = CalleeLayout::new([1, 2, 3, 4, 5, 6]);
    let entry = unsafe { EntryPoint::from_ptr(NonNull::new(0x1234 as *mut u8).unwrap()) };
    let clo = unsafe { w.alloc_closure_from_values(entry, None, layout, &[], &[c_val]) };
    w.set_global(1, clo);
    w.pop_roots_to(0);

    let before_drops = OWNED_DROPS.load(Ordering::SeqCst);
    let sentinel_ptr = ptr::dangling_mut::<c_void>();
    let live_owned =
        unsafe { alloc_test_rust_inst(&mut w, None, sentinel_ptr, Some(&COUNT_OWNED_DROP_VTABLE)) };
    let r_owned = w.push_root(live_owned);
    for _ in 0..10 {
        let _dead = unsafe {
            alloc_test_rust_inst(&mut w, None, sentinel_ptr, Some(&COUNT_OWNED_DROP_VTABLE))
        };
    }

    let arr = w.alloc_array_val(2, thin_type(m.ty_string));
    let r_arr = w.push_root(arr);
    for i in 0..120 {
        let s = w.alloc_string_val(&format!("item-{i:04}"));
        let cur_arr = w.get_root(r_arr);
        unsafe { array_push(&mut w, cur_arr, s) };
    }

    unsafe { baml_rt_collect(w.as_mut()) };

    assert!(
        w.runtime().heap.collections() >= 2,
        "expected multiple GC cycles"
    );
    assert!(
        unsafe { w.runtime().heap.old_live_bytes() } > 512,
        "expected live cyclic DAG + 120-element array promoted to Old-Gen (> 512B)"
    );
    assert_ne!(
        w.runtime().heap.space_start(),
        initial_space_start,
        "active nursery slot should have rotated"
    );

    let a = w.get_global(0);
    assert!(w.runtime().heap.contains(value_as_raw_ptr(a) as usize));
    unsafe {
        let a_slots = instance_slots_ptr(value_as_raw_ptr(a));
        assert_eq!((*a_slots.add(0)).get_relaxed().as_int(), Some(11));
        let b = (*a_slots.add(1)).get_relaxed();
        assert!(w.runtime().heap.contains(value_as_raw_ptr(b) as usize));
        let b_slots = instance_slots_ptr(value_as_raw_ptr(b));
        assert_eq!((*b_slots.add(0)).get_relaxed().as_int(), Some(22));
        assert_eq!(
            value_raw_payload((*b_slots.add(1)).get_relaxed()),
            value_raw_payload(a)
        );
        let la = (*a_slots.add(2)).get_relaxed();
        let lb = (*b_slots.add(2)).get_relaxed();
        assert_eq!(value_raw_payload(la), value_raw_payload(lb));
        assert_eq!(read_str(la), Some("shared-payload"));
    }

    let clo_val = w.get_global(1);
    assert_eq!(
        unsafe { value_layout(clo_val) },
        Some(ObjectLayout::Closure)
    );
    unsafe {
        let clo_raw = value_as_raw_ptr(clo_val);
        let clo_thin = ThinPtr::<ClosureObject>::from_addr(NonNull::new_unchecked(clo_raw.cast()));
        assert_eq!(*clo_thin.as_ref().layout(), layout);
        let cap0 = (*closure_captures_ptr(clo_raw)).cell;
        let cell_ptr = cap0.addr().as_ptr().cast::<CellObject>();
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
        w.runtime()
            .heap
            .contains(value_as_raw_ptr(w.get_root(r_owned)) as usize)
    );
}

#[test]
fn string_slice_small_and_shared_survive_gc() {
    let mut w = OSWorker::with_initial_heap_size(2, StackMaps::empty(), ptr::null(), 64 * 1024);

    let big_parent =
        w.alloc_string_val("abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    assert_eq!(
        unsafe { value_layout(big_parent) },
        Some(ObjectLayout::String)
    );
    let small_slice = unsafe { string_slice(&mut w, big_parent, 5, 10) };
    assert_eq!(
        unsafe { value_layout(small_slice) },
        Some(ObjectLayout::SmallString)
    );
    assert_eq!(unsafe { read_str(small_slice) }, Some("fghij"));

    w.set_global(0, small_slice);
    w.collect(0);

    let settled = w.get_global(0);
    assert_eq!(
        unsafe { value_layout(settled) },
        Some(ObjectLayout::SmallString)
    );
    assert_eq!(unsafe { read_str(settled) }, Some("fghij"));

    let long_parent = w.alloc_string_val(
        "prefix-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-suffix",
    );
    let r_parent = w.push_root(long_parent);
    let cur_parent = w.get_root(r_parent);
    let long_slice = unsafe { string_slice(&mut w, cur_parent, 7, 47) };
    assert_eq!(
        unsafe { value_layout(long_slice) },
        Some(ObjectLayout::StringSlice)
    );
    w.set_global(1, long_slice);
    w.collect(0);

    let after_slice = w.get_global(1);
    assert_eq!(
        unsafe { value_layout(after_slice) },
        Some(ObjectLayout::StringSlice)
    );
    assert_eq!(
        unsafe { read_str(after_slice) },
        Some("0123456789abcdefghijklmnopqrstuvwxyzABCD")
    );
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
    w.runtime().heap.set_stress_gc(false);

    let parent_text = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef!";
    let parent = w.alloc_string_val(parent_text);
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
        assert_eq!(unsafe { value_layout(v) }, Some(ObjectLayout::StringSlice));
        assert_eq!(
            unsafe { read_str(v) },
            Some("0123456789abcdef0123456789abcdef")
        );
    }
}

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
    w.set_global(0, unsafe {
        Value::object(TAG_OBJ_GENERIC, idx.cast::<Object>())
    });
    w.collect(0);
    let raw = value_as_raw_ptr(w.get_global(0));
    let relocated =
        unsafe { ThinPtr::<MapIndexObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    assert_eq!(unsafe { *relocated.as_ref().slot_count() }, initial_slots);
}

#[test]
fn p0_7_and_p0_8_static_string_hash_and_unhashable_key_rejected() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4096);

    let static_val = unsafe {
        Value::object(
            TAG_OBJ_STRING,
            ThinPtr::from_addr(NonNull::new_unchecked(
                m.static_hello_long.cast_mut().cast(),
            )),
        )
    };
    let heap_val = w.alloc_string_val("hello-static-rodata-string-longer-than-29-bytes");
    assert_eq!(
        unsafe { value_layout(heap_val) },
        Some(ObjectLayout::String)
    );

    let h_static = unsafe { hash_value(&mut w, static_val) }.expect("static string hashable");
    let h_heap = unsafe { hash_value(&mut w, heap_val) }.expect("heap string hashable");
    assert_eq!(h_static, h_heap);
    assert_ne!(h_static, 0);

    let heap_obj = value_as_raw_ptr(heap_val).cast::<StringObject>();
    assert_ne!(unsafe { (*heap_obj).hash.get() }, 0);

    let inst = unsafe { w.alloc_instance_val(m.node_class) };
    let r_inst = w.push_root(inst);
    let inst_val = w.get_root(r_inst);
    let h_inst =
        unsafe { hash_value(&mut w, inst_val) }.expect("structural class instance is hashable");
    assert_ne!(h_inst, 0);

    let arr1 = w.alloc_array_val(2, thin_type(m.ty_int));
    let r_arr1 = w.push_root(arr1);
    let arr2 = w.alloc_array_val(2, thin_type(m.ty_int));
    let r_arr2 = w.push_root(arr2);
    for r_arr in [r_arr1, r_arr2] {
        let a = w.get_root(r_arr);
        unsafe { array_push(&mut w, a, Value::int(10)) };
        let a = w.get_root(r_arr);
        unsafe { array_push(&mut w, a, Value::int(20)) };
    }
    let a1 = w.get_root(r_arr1);
    let a2 = w.get_root(r_arr2);
    assert_eq!(
        unsafe { hash_value(&mut w, a1).expect("array is hashable") },
        unsafe { hash_value(&mut w, a2).expect("array is hashable") }
    );

    let kmap1 = w.alloc_map_val(0, thin_type(m.ty_int), thin_type(m.ty_int));
    let r_km1 = w.push_root(kmap1);
    let kmap2 = w.alloc_map_val(0, thin_type(m.ty_int), thin_type(m.ty_int));
    let r_km2 = w.push_root(kmap2);
    let m1 = w.get_root(r_km1);
    unsafe { map_set(&mut w, m1, Value::int(1), Value::int(10)) };
    let m1 = w.get_root(r_km1);
    unsafe { map_set(&mut w, m1, Value::int(2), Value::int(20)) };
    let m2 = w.get_root(r_km2);
    unsafe { map_set(&mut w, m2, Value::int(2), Value::int(20)) };
    let m2 = w.get_root(r_km2);
    unsafe { map_set(&mut w, m2, Value::int(1), Value::int(10)) };
    let km1 = w.get_root(r_km1);
    let km2 = w.get_root(r_km2);
    assert_eq!(
        unsafe { hash_value(&mut w, km1).expect("map is hashable") },
        unsafe { hash_value(&mut w, km2).expect("map is hashable") }
    );

    let rust_inst =
        unsafe { alloc_test_rust_inst(&mut w, Some(m.rust_box_class), ptr::null_mut(), None) };
    let r_rust = w.push_root(rust_inst);
    let rust_inst2 =
        unsafe { alloc_test_rust_inst(&mut w, Some(m.rust_box_class), ptr::null_mut(), None) };
    let r_rust2 = w.push_root(rust_inst2);
    let rust_val = w.get_root(r_rust);
    let rust_val2 = w.get_root(r_rust2);
    let h_rust = unsafe { hash_value(&mut w, rust_val) }.expect("RustInstance is hashable");
    let h_rust_again =
        unsafe { hash_value(&mut w, rust_val) }.expect("RustInstance hash is stable");
    let h_rust2 =
        unsafe { hash_value(&mut w, rust_val2) }.expect("second RustInstance is hashable");
    assert_eq!(h_rust, h_rust_again);
    assert_ne!(h_rust, 0);
    assert_ne!(h_rust, h_rust2);

    let map = w.alloc_map_val(0, thin_type(m.ty_unknown), thin_type(m.ty_int));
    let r_map = w.push_root(map);
    let cur_map = w.get_root(r_map);
    let cur_arr1 = w.get_root(r_arr1);
    unsafe { map_set(&mut w, cur_map, cur_arr1, Value::int(99)) };
    assert!(w.take_exception().is_none());
    let cur_map = w.get_root(r_map);
    let cur_arr2 = w.get_root(r_arr2);
    assert_eq!(
        unsafe { map_get_or_null(&mut w, cur_map, cur_arr2) }.as_int(),
        Some(99)
    );
    let cur_map = w.get_root(r_map);
    let cur_rust = w.get_root(r_rust);
    unsafe { map_set(&mut w, cur_map, cur_rust, Value::int(77)) };
    assert!(w.take_exception().is_none());
    let cur_map = w.get_root(r_map);
    let cur_rust = w.get_root(r_rust);
    assert_eq!(
        unsafe { map_get_or_null(&mut w, cur_map, cur_rust) }.as_int(),
        Some(77)
    );
    let cur_map = w.get_root(r_map);
    let cur_rust2 = w.get_root(r_rust2);
    assert!(unsafe { map_get_or_null(&mut w, cur_map, cur_rust2) }.is_null());
}

#[test]
fn p0_9_all_active_heap_layouts_have_valid_sizes() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let roots = [
        {
            let v = w.alloc_string_val("smol");
            w.push_root(v)
        },
        {
            let v =
                w.alloc_string_val("this-string-is-longer-than-29-bytes-for-heap-string-object");
            w.push_root(v)
        },
        {
            let v = w.alloc_bytes_val(&[1, 2, 3]);
            w.push_root(v)
        },
        {
            let v = w.alloc_bigint_i128_val(42);
            w.push_root(v)
        },
        {
            let v = w.alloc_array_val(4, thin_type(m.ty_int));
            w.push_root(v)
        },
        {
            let v = w.alloc_map_val(4, thin_type(m.ty_string), thin_type(m.ty_int));
            w.push_root(v)
        },
        {
            let v = w.alloc_cell_val(Value::int(1));
            w.push_root(v)
        },
        {
            let v = unsafe { w.alloc_instance_val(m.node_class) };
            w.push_root(v)
        },
        {
            let v = unsafe {
                alloc_test_rust_inst(&mut w, Some(m.rust_box_class), ptr::null_mut(), None)
            };
            w.push_root(v)
        },
        {
            let int_ty = w.sentinels().int_type;
            let v = w.alloc_tuple_val(&[(int_ty, Value::int(7))]);
            w.push_root(v)
        },
    ];

    for r in roots {
        let val = w.get_root(r);
        let addr = value_as_raw_ptr(val) as usize;
        let sz = unsafe { object_byte_size(addr) };
        assert!(
            sz >= 16 && sz % 16 == 0,
            "layout {:?} returned invalid size {sz}",
            unsafe { value_layout(val) }
        );
    }

    let small = w.alloc_string_val("abc");
    let hdr = unsafe { &*(value_as_raw_ptr(small).cast::<ObjectHeader>()) };
    assert_eq!(hdr.layout, ObjectLayout::SmallString);
}

#[test]
fn large_string_slice_small_and_bytes_ops_interoperate_seamlessly() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let large_a = "A".repeat(EXTERNAL_BYTES_GC_THRESHOLD);
    let large_b = "B".repeat(128);
    let va = w.alloc_string_val(&large_a);
    assert_eq!(unsafe { value_layout(va) }, Some(ObjectLayout::String));
    let r_a = w.push_root(va);
    let vb = w.alloc_string_val(&large_b);
    assert_eq!(unsafe { value_layout(vb) }, Some(ObjectLayout::String));
    let r_b = w.push_root(vb);

    let cur_a = w.get_root(r_a);
    let cur_b = w.get_root(r_b);
    let cat = unsafe { string_concat(&mut w, cur_a, cur_b) };
    assert_eq!(unsafe { value_layout(cat) }, Some(ObjectLayout::String));
    assert_eq!(
        unsafe { string_len(cat) },
        i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + 128).unwrap()
    );
    let r_cat = w.push_root(cat);

    let cur_cat = w.get_root(r_cat);
    let start = i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD - 4).unwrap();
    let end = i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + 4).unwrap();
    let sl = unsafe { string_slice(&mut w, cur_cat, start, end) };
    assert_eq!(unsafe { value_layout(sl) }, Some(ObjectLayout::SmallString));
    assert_eq!(unsafe { read_str(sl) }, Some("AAAABBBB"));

    let cur_cat = w.get_root(r_cat);
    let sl_long = unsafe {
        string_slice(
            &mut w,
            cur_cat,
            i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD - 20).unwrap(),
            i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + 20).unwrap(),
        )
    };
    assert_eq!(
        unsafe { value_layout(sl_long) },
        Some(ObjectLayout::StringSlice)
    );
    let r_sl_long = w.push_root(sl_long);
    let eq_str = w.alloc_string_val(&format!("{}{}", "A".repeat(20), "B".repeat(20)));
    assert_eq!(unsafe { value_layout(eq_str) }, Some(ObjectLayout::String));
    let r_eq_str = w.push_root(eq_str);

    let map = w.alloc_map_val(4, thin_type(m.ty_string), thin_type(m.ty_int));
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

    let b1 = w.alloc_bytes_val(&[1, 2, 3, 4, 5]);
    let r_b1 = w.push_root(b1);
    let b2 = w.alloc_bytes_val(&[1, 2, 3, 4, 5]);
    let r_b2 = w.push_root(b2);
    w.collect(0);
    let cb1 = w.get_root(r_b1);
    let cb2 = w.get_root(r_b2);
    assert!(unsafe { value_eq(&mut w, cb1, cb2) });
    assert_eq!(unsafe { hash_value(&mut w, cb1).unwrap() }, unsafe {
        hash_value(&mut w, cb2).unwrap()
    });
}

static CLEANUP_CALLS: AtomicUsize = AtomicUsize::new(0);
static CLEANUP_NON_NULL_WORKER: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn test_instance_cleanup(worker_raw: *mut c_void, _obj: *mut u8) {
    CLEANUP_CALLS.fetch_add(1, Ordering::SeqCst);
    if !worker_raw.is_null() {
        CLEANUP_NON_NULL_WORKER.fetch_add(1, Ordering::SeqCst);
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        let _ = w.alloc_string_val("cleanup-ran");
    }
}

#[test]
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn p0_10_cleanup_fn_receives_valid_worker_on_gc_and_drop() {
    let m = meta();
    let before = CLEANUP_CALLS.load(Ordering::SeqCst);
    let before_non_null = CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst);
    {
        let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
        let sched = bex2_scheduler::BexScheduler::with_worker_count(Arc::clone(w.runtime()), 1);
        let live = unsafe { w.alloc_instance_val(m.cleanup_class) };
        w.set_global(0, live);
        let _dead = unsafe { w.alloc_instance_val(m.cleanup_class) };

        w.collect(0);
        assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 0);
        let target = w.heap().finalizer_queue().enqueued_epoch();
        assert_eq!(target, 1);

        assert!(sched.drain_finalizers_until(&mut w, target, std::time::Duration::from_secs(5)));
        assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 1);
        assert_eq!(
            CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst) - before_non_null,
            1
        );

        sched.drain_all_finalizers_for_exit(&mut w);
        sched.detach();
    }
    assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst) - before, 2);
    assert_eq!(
        CLEANUP_NON_NULL_WORKER.load(Ordering::SeqCst) - before_non_null,
        2
    );
}

#[test]
fn map_insertion_order_rehash_delete_and_gc() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 4096);
    let map = w.alloc_map_val(0, thin_type(m.ty_string), thin_type(m.ty_int));
    w.set_global(0, map);

    for i in 0..40 {
        let k = w.alloc_string_val(&format!("key_{i:02}"));
        let cur_map = w.get_global(0);
        unsafe { map_set(&mut w, cur_map, k, Value::int(i * 10)) };
    }
    assert_eq!(unsafe { map_len(w.get_global(0)) }, 40);

    let k5 = w.alloc_string_val("key_05");
    let cur_map = w.get_global(0);
    unsafe { map_set(&mut w, cur_map, k5, Value::int(555)) };
    assert_eq!(unsafe { map_len(w.get_global(0)) }, 40);

    for i in (0..40).step_by(2) {
        let k = w.alloc_string_val(&format!("key_{i:02}"));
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

    let missing = w.alloc_string_val("does_not_exist");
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

unsafe extern "C" fn custom_from_json_with_gc(
    worker_raw: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    assert_eq!(argc, 1);
    let json_val = unsafe { *args };
    let mark = w.root_mark();
    let r_json = w.push_root(json_val);

    w.collect(0);

    let key = w.alloc_string_val("raw");
    let cur_json = w.get_root(r_json);
    let raw_val = unsafe { map_get_or_null(w, cur_json, key) };
    let raw_str = unsafe { read_str(raw_val).unwrap_or("missing") }.to_string();

    let inst = unsafe { w.alloc_instance_val(m.custom_class) };
    let r_inst = w.push_root(inst);
    let transformed = w.alloc_string_val(&format!("parsed:{raw_str}"));

    let r_trans = w.push_root(transformed);
    w.collect(0);

    let inst_val = w.get_root(r_inst);
    let trans_val = w.get_root(r_trans);
    unsafe {
        w.heap().store_slot(
            w.no_gc(),
            &*instance_slots_ptr(value_as_raw_ptr(inst_val)),
            trans_val,
        );
        *out = inst_val;
    }
    w.pop_roots_to(mark);
}

unsafe extern "C" fn custom_to_json(
    worker_raw: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    assert_eq!(argc, 1);
    let instance = unsafe { *args };
    let mark = w.root_mark();
    let r_inst = w.push_root(instance);

    let map = w.alloc_map_val(2, thin_type(m.ty_string), thin_type(m.ty_string));
    let r_map = w.push_root(map);
    let key = w.alloc_string_val("custom_tag");
    let r_key = w.push_root(key);

    let field_val =
        unsafe { (*instance_slots_ptr(value_as_raw_ptr(w.get_root(r_inst)))).get_relaxed() };
    let cur_map = w.get_root(r_map);
    let cur_key = w.get_root(r_key);
    unsafe { map_set(w, cur_map, cur_key, field_val) };

    unsafe { *out = w.get_root(r_map) };
    w.pop_roots_to(mark);
}

unsafe extern "C" fn throwing_to_string(
    worker_raw: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    w.collect(0);
    w.throw_panic(RtPanic::UserPanic("secondary to_string failure"));
    unsafe { *out = Value::NULL };
}

unsafe extern "C" fn throwing_from_json(
    worker_raw: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let bad_exc = unsafe { w.alloc_instance_val(m.throwing_err_class) };
    w.raise_exception(bad_exc);
    unsafe { *out = Value::NULL };
}

#[test]
fn json_parse_and_stringify_with_gc_in_custom_from_json() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let json_in = w.alloc_string_val(r#"[{"raw":"alpha"},{"raw":"beta"},{"raw":"gamma"}]"#);
    let (jh, jp) = value_to_parts(json_in);
    let val = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_parse_start(w, jh, jp, 0, m.ty_custom_array, step)
        })
    };
    assert!(!w.has_exception(), "custom from_json parse should succeed");

    assert!(w.runtime().heap.collections() >= 6);
    let r_val = w.push_root(val);
    let rooted = w.get_root(r_val);
    let (rh, rp) = value_to_parts(rooted);
    let (ih, ip) = value_to_parts(Value::int(0));

    let json_out_val = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_stringify_start(w, rh, rp, 0, ih, ip, 0, step)
        })
    };
    assert!(
        !w.has_exception(),
        "custom to_json stringify should succeed"
    );
    assert_eq!(
        unsafe { read_str(json_out_val) },
        Some(
            r#"[{"custom_tag":"parsed:alpha"},{"custom_tag":"parsed:beta"},{"custom_tag":"parsed:gamma"}]"#
        )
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
    assert_eq!(node_json, r#"{"val":42,"node_label":"root"}"#);
}

/// A field whose type has a custom `from_json` moves its class from the fast decoder to the
/// resumable one. Both must give every field that reads a JSON key that key's value.
#[test]
fn json_fields_sharing_a_key_decode_alike_with_and_without_from_json_hook() {
    let m = meta();
    // Slots: id, renamed, aliased, rest, last, skipped.
    let cases = [
        (
            r#"{"id":7,"x":1,"tail":{"raw":"t"}}"#,
            0,
            ["7", "7", "null", r#"{"x":1}"#, "7", "7"],
        ),
        (
            r#"{"id":7,"x":1,"tail":{"raw":"t"}}"#,
            1,
            ["7", "7", "7", r#"{"x":1}"#, "7", "null"],
        ),
        // The last of a repeated key wins, for every field that reads it.
        (
            r#"{"id":1,"id":7,"tail":{"raw":"t"}}"#,
            0,
            ["7", "7", "null", "{}", "7", "7"],
        ),
    ];
    for (json, aliased, expected) in cases {
        for (decoder, ty) in [
            ("fast", m.ty_shared_keys),
            ("resumable", m.ty_shared_keys_hooked),
        ] {
            let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);
            let json_in = w.alloc_string_val(json);
            let (jh, jp) = value_to_parts(json_in);
            let val = unsafe {
                drive_resumable_test(w.as_mut(), |w, step| {
                    baml_rt_json_parse_start(w, jh, jp, aliased, ty, step)
                })
            };
            assert!(
                !w.has_exception(),
                "{decoder} decode of {json} (aliased = {aliased}) should succeed"
            );
            let r_val = w.push_root(val);
            let written = unsafe { stringify_json_value(w.as_mut(), val, ptr::null()) };
            let message = written.expect_err("two fields cannot both be written as `id`");
            assert!(
                message.contains("duplicate JSON object key `id`"),
                "{message}"
            );
            let decoded: Vec<String> = (0..expected.len())
                .map(|i| unsafe {
                    let inst = value_as_raw_ptr(w.get_root(r_val));
                    let slot = (*instance_slots_ptr(inst).add(i)).get_relaxed();
                    stringify_json_value(w.as_mut(), slot, ptr::null()).expect("slot stringify")
                })
                .collect();
            assert_eq!(
                decoded, expected,
                "{decoder} decode of {json} (aliased = {aliased})"
            );
        }
    }
}

#[test]
fn p1_3_and_p1_4_json_enum_map_keys_and_clean_union_fallback() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 8192);

    let map_val = unsafe { parse_json_value(w.as_mut(), r#"{"red": 7}"#, m.ty_enum_int_map) }
        .expect("map<Color, int> should parse");
    let r_map = w.push_root(map_val);
    let red_ev = unsafe {
        enum_variant_to_value(ThinPtr::from_addr(NonNull::new_unchecked(
            m.color_red.cast_mut().cast(),
        )))
    };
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

    let union_in = w.alloc_string_val("123");
    let (uh, up) = value_to_parts(union_in);
    let union_val = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_parse_start(w, uh, up, 0, m.ty_union_fallback, step)
        })
    };
    assert!(
        !w.has_exception(),
        "union fallback should succeed after member 0 threw"
    );
    assert_eq!(union_val.as_int(), Some(123));
}

#[test]
fn bigint_json_stringify_and_parse_roundtrip() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);

    let cases = [
        "0",
        "-42",
        "123456789012345678901234567890",
        "-99999999999999999999999999999",
    ];

    for decimal in cases {
        let expected: num_bigint::BigInt = decimal.parse().expect("valid decimal bigint");
        let bi_val = alloc_num_bigint(&mut w, &expected);
        let r_bi = w.push_root(bi_val);

        let cur_bi = w.get_root(r_bi);
        let json_typed = unsafe { stringify_json_value(w.as_mut(), cur_bi, m.ty_bigint) }
            .expect("typed bigint stringify should succeed");
        assert_eq!(json_typed, decimal);

        let cur_bi = w.get_root(r_bi);
        let json_untyped = unsafe { stringify_json_value(w.as_mut(), cur_bi, ptr::null()) }
            .expect("untyped bigint stringify should succeed");
        assert_eq!(json_untyped, decimal);

        let parsed = unsafe { parse_json_value(w.as_mut(), &json_typed, m.ty_bigint) }
            .expect("bigint parse should succeed");
        assert_eq!(unsafe { value_layout(parsed) }, Some(ObjectLayout::BigInt));
        assert_eq!(unsafe { bigint_to_num(parsed) }, expected);

        let r_parsed = w.push_root(parsed);
        let cur_parsed = w.get_root(r_parsed);
        let re_stringified = unsafe { stringify_json_value(w.as_mut(), cur_parsed, m.ty_bigint) }
            .expect("bigint re-stringify should succeed");
        assert_eq!(re_stringified, decimal);

        let quoted = format!("\"{decimal}\"");
        let parsed_str = unsafe { parse_json_value(w.as_mut(), &quoted, m.ty_bigint) }
            .expect("quoted decimal string should parse as bigint");
        assert_eq!(unsafe { bigint_to_num(parsed_str) }, expected);

        w.pop_roots_to(0);
    }

    let huge = "123456789012345678901234567890";
    let dyn_val = unsafe { parse_json_value(w.as_mut(), huge, m.ty_unknown) }
        .expect("dynamic parse of huge integer should succeed");
    assert_eq!(unsafe { value_layout(dyn_val) }, Some(ObjectLayout::BigInt));
    assert_eq!(
        unsafe { stringify_json_value(w.as_mut(), dyn_val, ptr::null()) }
            .expect("dynamic stringify of huge bigint"),
        huge
    );

    assert!(unsafe { parse_json_value(w.as_mut(), "3.14", m.ty_bigint) }.is_err());
    assert!(unsafe { parse_json_value(w.as_mut(), "1e5", m.ty_bigint) }.is_err());
    assert!(unsafe { parse_json_value(w.as_mut(), r#""abc""#, m.ty_bigint) }.is_err());

    for (label, decimal) in [
        ("zero", "0"),
        ("neg", "-42"),
        ("huge_pos", "123456789012345678901234567890"),
        ("huge_neg", "-99999999999999999999999999999"),
    ] {
        let input = format!(r#"{{"label":"{label}","millis":{decimal}}}"#);
        let inst = unsafe { parse_json_value(w.as_mut(), &input, m.ty_timing) }
            .expect("Timing parse should succeed");
        let r_inst = w.push_root(inst);

        let raw = value_as_raw_ptr(w.get_root(r_inst));
        let millis_val = unsafe { (*instance_slots_ptr(raw).add(1)).get_relaxed() };
        assert_eq!(
            unsafe { value_layout(millis_val) },
            Some(ObjectLayout::BigInt)
        );
        let expected: num_bigint::BigInt = decimal.parse().unwrap();
        assert_eq!(unsafe { bigint_to_num(millis_val) }, expected);

        let cur_inst = w.get_root(r_inst);
        let out_typed = unsafe { stringify_json_value(w.as_mut(), cur_inst, m.ty_timing) }
            .expect("Timing typed stringify should succeed");
        assert_eq!(out_typed, input);

        let cur_inst = w.get_root(r_inst);
        let out_untyped = unsafe { stringify_json_value(w.as_mut(), cur_inst, ptr::null()) }
            .expect("Timing untyped stringify should succeed");
        assert_eq!(out_untyped, input);

        let fresh = unsafe { w.alloc_instance_val(m.timing_class) };
        let r_fresh = w.push_root(fresh);
        let lbl_val = w.alloc_string_val(label);
        let r_lbl = w.push_root(lbl_val);
        let bi_val = alloc_num_bigint(&mut w, &expected);
        let cur_fresh = w.get_root(r_fresh);
        let cur_lbl = w.get_root(r_lbl);
        unsafe {
            let slots = instance_slots_ptr(value_as_raw_ptr(cur_fresh));
            let no_gc = w.no_gc();
            w.heap().store_slot(no_gc, &*slots.add(0), cur_lbl);
            w.heap().store_slot(no_gc, &*slots.add(1), bi_val);
        }
        let (fh, fp) = value_to_parts(w.get_root(r_fresh));
        let (ih, ip) = value_to_parts(Value::int(0));
        let c_out = unsafe {
            drive_resumable_test(w.as_mut(), |w, step| {
                baml_rt_json_stringify_start(w, fh, fp, 0, ih, ip, 0, step)
            })
        };
        assert!(!w.has_exception());
        assert_eq!(unsafe { read_str(c_out) }, Some(input.as_str()));

        w.pop_roots_to(0);
    }
}

unsafe extern "C" fn greet_trampoline(
    worker_raw: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    assert_eq!(arg_count, 5);
    w.collect(0);

    let slice = unsafe { std::slice::from_raw_parts(args, arg_count) };
    let name = unsafe { read_str(slice[0]).unwrap_or("?") }.to_string();
    let times = if slice[1].is_omitted() {
        1
    } else {
        slice[1].as_int().unwrap_or(1)
    };
    let custom_tag = if slice[2].is_omitted() {
        "none".to_string()
    } else {
        let slot0 = unsafe { (*instance_slots_ptr(value_as_raw_ptr(slice[2]))).get_relaxed() };
        unsafe { read_str(slot0).unwrap_or("?") }.to_string()
    };
    let verbose = if slice[3].is_omitted() || slice[3].is_null() {
        false
    } else {
        slice[3].as_boolean().unwrap_or(false)
    };
    let mode = if slice[4].is_omitted() {
        "default".to_string()
    } else {
        unsafe { read_str(slice[4]).unwrap_or("?") }.to_string()
    };

    let msg = format!("{name} x{times} [{custom_tag}] v={verbose} mode={mode}");
    unsafe { *out = w.alloc_string_val(&msg) };
}

unsafe extern "C" fn fail_with_gc_ctx_trampoline(
    worker_raw: *mut c_void,
    _args: *const Value,
    _arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let m = meta();
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    let exc = unsafe { w.alloc_instance_val(m.throwing_err_class) };
    let r_exc = w.push_root(exc);
    let ctx = w.alloc_string_val("preserved-heap-context");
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
            name_ptr: AbiPtr::new(b"name".as_ptr()),
            name_len: 4,
            ty: AbiPtr::new(m.ty_string),
            has_default: 0,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: AbiPtr::new(b"times".as_ptr()),
            name_len: 5,
            ty: AbiPtr::new(m.ty_int),
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: AbiPtr::new(b"custom".as_ptr()),
            name_len: 6,
            ty: AbiPtr::new(m.ty_custom),
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: AbiPtr::new(b"verbose".as_ptr()),
            name_len: 7,
            ty: AbiPtr::new(m.ty_opt_bool),
            has_default: 1,
            _pad: [0; 7],
        },
        ExportedParam {
            name_ptr: AbiPtr::new(b"mode".as_ptr()),
            name_len: 4,
            ty: AbiPtr::new(m.ty_lit_fast),
            has_default: 1,
            _pad: [0; 7],
        },
    ]);
    let funcs = Box::new([
        ExportedFunc {
            name_ptr: AbiPtr::new(b"greet".as_ptr()),
            name_len: 5,
            doc_ptr: AbiPtr::new(b"Greet a user".as_ptr()),
            doc_len: 12,
            trampoline: AbiFn::new(greet_trampoline),
            params_ptr: AbiPtr::new(params.as_ptr()),
            param_count: 5,
            return_ty: AbiPtr::new(m.ty_string),
            throws_ty: AbiPtr::new(ptr::null()),
        },
        ExportedFunc {
            name_ptr: AbiPtr::new(b"fail".as_ptr()),
            name_len: 4,
            doc_ptr: AbiPtr::new(b"Always throws".as_ptr()),
            doc_len: 13,
            trampoline: AbiFn::new(fail_with_gc_ctx_trampoline),
            params_ptr: AbiPtr::new(ptr::null()),
            param_count: 0,
            return_ty: AbiPtr::new(m.ty_null),
            throws_ty: AbiPtr::new(ptr::null()),
        },
    ]);
    let table = ExportTable {
        version: EXPORT_TABLE_VERSION,
        _pad: 0,
        funcs_ptr: AbiPtr::new(funcs.as_ptr()),
        func_count: 2,
        types_ptr: AbiPtr::new(ptr::null()),
        type_count: 0,
        globals_ptr: AbiPtr::new(ptr::null()),
        global_count: 0,
    };
    let bad_table = ExportTable {
        version: 999,
        _pad: 0,
        funcs_ptr: AbiPtr::new(funcs.as_ptr()),
        func_count: 2,
        types_ptr: AbiPtr::new(ptr::null()),
        type_count: 0,
        globals_ptr: AbiPtr::new(ptr::null()),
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
    subcommand_ptr: AbiPtr::new(b"greet".as_ptr()),
    subcommand_len: 5,
    func_index: 0,
}];

static SINGLE_DISPATCH: PackDispatch = PackDispatch {
    mode: PACK_MODE_SINGLE,
    flags: 0,
    program_name_ptr: AbiPtr::new(b"greeter".as_ptr()),
    program_name_len: 7,
    targets_ptr: AbiPtr::new(SINGLE_TARGETS.as_ptr()),
    target_count: 1,
};

static SUBCMD_TARGETS: [PackTarget; 2] = [
    PackTarget {
        subcommand_ptr: AbiPtr::new(b"greet".as_ptr()),
        subcommand_len: 5,
        func_index: 0,
    },
    PackTarget {
        subcommand_ptr: AbiPtr::new(b"fail".as_ptr()),
        subcommand_len: 4,
        func_index: 1,
    },
];

static SUBCMD_DISPATCH: PackDispatch = PackDispatch {
    mode: PACK_MODE_SUBCOMMANDS,
    flags: 0,
    program_name_ptr: AbiPtr::new(b"mycli".as_ptr()),
    program_name_len: 5,
    targets_ptr: AbiPtr::new(SUBCMD_TARGETS.as_ptr()),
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

unsafe extern "C" fn node_describe_gc_impl(
    worker_raw: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
    assert_eq!(arg_count, 2);
    w.collect(0);

    let slice = unsafe { std::slice::from_raw_parts(args, arg_count) };
    let v = unsafe {
        (*instance_slots_ptr(value_as_raw_ptr(slice[0])))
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

    let hello = w.alloc_string_val("hello ");
    let r_hello = w.push_root(hello);
    let world = w.alloc_string_val("world");
    let cur_hello = w.get_root(r_hello);
    let concat = unsafe { string_concat(&mut w, cur_hello, world) };
    let r_concat = w.push_root(concat);
    assert_eq!(unsafe { string_len(w.get_root(r_concat)) }, 11);
    let expected = w.alloc_string_val("hello world");
    assert!(unsafe { string_eq(w.get_root(r_concat), expected) });

    let arr = w.alloc_array_val(0, thin_type(m.ty_int));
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
    let sep = w.alloc_string_val(",");
    let cur_comb = w.get_root(r_comb);
    let joined = unsafe { array_join(&mut w, cur_comb, sep) };
    assert_eq!(unsafe { read_str(joined) }, Some("3,20,1,20,3"));

    let cur_arr = w.get_root(r_arr);
    assert!(unsafe { is_type(&mut w, cur_arr, m.ty_int_array) });
    assert!(unsafe { is_type(&mut w, Value::float(1.5), m.ty_float) });
    assert!(unsafe { is_type(&mut w, Value::boolean(true), m.ty_bool) });
    let ev = unsafe { parse_json_value(w.as_mut(), r#""red""#, m.ty_enum).unwrap() };
    assert!(unsafe { is_type(&mut w, ev, m.ty_enum) });

    let n1 = unsafe { w.alloc_instance_val(m.node_class) };
    let rn1 = w.push_root(n1);
    let n2 = unsafe { w.alloc_instance_val(m.node_class) };
    let rn2 = w.push_root(n2);
    let cur1 = w.get_root(rn1);
    let cur2 = w.get_root(rn2);
    unsafe {
        virtual_field_set(
            &mut w,
            cur1,
            Some(m.scorable_iface),
            std::ptr::null(),
            0,
            0,
            Value::int(30),
        );
        virtual_field_set(
            &mut w,
            cur2,
            Some(m.scorable_iface),
            std::ptr::null(),
            0,
            0,
            Value::int(30),
        );
    }
    let cur1 = w.get_root(rn1);
    let cur2 = w.get_root(rn2);
    assert_eq!(
        unsafe {
            virtual_field_get(&mut w, cur1, Some(m.scorable_iface), std::ptr::null(), 0, 0).as_int()
        },
        Some(30)
    );
    assert!(unsafe { is_type(&mut w, cur1, m.ty_iface) });
    assert!(unsafe { value_eq(&mut w, cur1, cur2) });

    let cur1 = w.get_root(rn1);
    let mut frame = VirtualFrameArgs {
        count: 0,
        appended: 0,
        spilled: AbiPtr::default(),
    };
    let fn_ptr = unsafe {
        resolve_virtual_trampoline(
            &mut w,
            cur1,
            Some(m.scorable_iface),
            ptr::null(),
            0,
            0,
            ptr::null_mut(),
            0,
            &raw mut frame,
        )
    };
    assert!(!fn_ptr.is_null(), "Scorable.score must resolve");
    let mut call_args = [w.get_root(rn1), Value::int(12)];
    let ext_mark = w.external_root_mark();
    unsafe { w.push_external_value_root(call_args.as_mut_ptr()) };
    let mut direct_out = Value::NULL;
    let trampoline: TrampolineFn = unsafe { std::mem::transmute(fn_ptr) };
    let w_ptr = ptr::from_mut(w.as_mut()).cast::<c_void>();
    unsafe {
        trampoline(
            w_ptr,
            call_args.as_ptr(),
            call_args.len(),
            &raw mut direct_out,
            ptr::null(),
            0,
        );
    }
    w.pop_external_roots_to(ext_mark);
    assert!(!w.has_exception());
    assert_eq!(direct_out.as_int(), Some(42));

    let arr_obj = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
    let storage = unsafe { (*arr_obj).ptr };
    let first = unsafe { (*array_storage_data_ptr(storage.addr().as_ptr().cast())).get_relaxed() };
    assert_eq!(first.as_int(), Some(1));
}

#[test]
fn p1_8_cycle_guards_prevent_stack_overflow() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let n1 = unsafe { w.alloc_instance_val(m.node_class) };
    let r1 = w.push_root(n1);
    let n2 = unsafe { w.alloc_instance_val(m.node_class) };
    let r2 = w.push_root(n2);
    unsafe {
        let s1 = instance_slots_ptr(value_as_raw_ptr(w.get_root(r1)));
        let s2 = instance_slots_ptr(value_as_raw_ptr(w.get_root(r2)));
        let no_gc = w.no_gc();
        w.heap().store_slot(no_gc, &*s1.add(0), Value::int(1));
        w.heap().store_slot(no_gc, &*s1.add(1), w.get_root(r1));
        w.heap().store_slot(no_gc, &*s2.add(0), Value::int(1));
        w.heap().store_slot(no_gc, &*s2.add(1), w.get_root(r2));
    }

    let v1 = w.get_root(r1);
    let rendered = unsafe { format_value_to_string(&mut w, v1) }.expect("cyclic format");
    assert!(rendered.contains("<...>"));

    let v1 = w.get_root(r1);
    let v2 = w.get_root(r2);
    assert!(unsafe { value_eq(&mut w, v1, v2) });
    assert!(w.take_exception().is_none());

    let v1 = w.get_root(r1);
    let err = unsafe { stringify_json_value(&mut w, v1, m.ty_node) };
    assert!(err.is_err());
}

#[test]
fn geometric_semi_space_sizing_reuses_spare_and_shrinks_when_live_drops() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 4 * 1024);

    for _ in 0..18 {
        let n = unsafe { w.alloc_instance_val(m.node_class) };
        w.push_root(n);
    }

    let rep1 = w.collect(0);
    assert!(rep1.stats.old_live_bytes > 0);
    let addr_a = w.runtime().heap.space_start();
    let (addr_b, spare_size) = unsafe { w.runtime().heap.spare_info() }.expect("spare present");
    assert_eq!(spare_size, w.runtime().heap.space_size());
    assert_ne!(addr_a, addr_b);

    for _ in 0..7 {
        let n = unsafe { w.alloc_instance_val(m.node_class) };
        w.push_root(n);
        let prev = w.runtime().heap.space_start();
        w.collect(0);
        assert_ne!(w.runtime().heap.space_start(), prev);
    }

    for _ in 0..800 {
        let n = unsafe { w.alloc_instance_val(m.node_class) };
        w.push_root(n);
    }
    let peak_rep = w.collect(0);
    let peak_old_live = peak_rep.stats.old_live_bytes;
    let peak_committed = peak_rep.stats.old_committed_bytes;
    assert!(
        peak_old_live >= 64 * 1024,
        "expected >= 64 KiB promoted to Old-Gen, got {peak_old_live}"
    );
    assert!(peak_committed >= 64 * 1024);

    w.pop_roots_to(0);
    let after_rep = w.collect(0);
    assert_eq!(
        after_rep.stats.old_live_bytes, 0,
        "expected all Old-Gen objects to be reclaimed after dropping roots"
    );
    assert_eq!(
        after_rep.stats.live_bytes, 0,
        "expected 0 live bytes after dropping all roots"
    );
}

#[test]
fn safepoint_or_overflow_throws_stack_overflow_panic_when_limit_exceeded() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let (pre_exc, pre_ctx) =
        w.build_panic_with_cause(RtPanic::StackOverflow("stack overflow"), Value::NULL);
    w.runtime().install_stack_overflow_pair(pre_exc, pre_ctx);
    w.collect(0);

    let fake_high_limit = (usize::MAX >> 1) as *mut u8;
    w.set_stack_limit(fake_high_limit);
    unsafe { baml_rt_safepoint_or_overflow(w.as_mut()) };
    let (exc, ctx) = w
        .take_exception()
        .expect("expected StackOverflow panic exception");
    assert!(exc.is_panic(), "StackOverflow must carry IS_PANIC");
    assert_eq!(unsafe { value_layout(exc) }, Some(ObjectLayout::Instance));
    assert!(!ctx.is_null(), "StackOverflow must attach non-null Context");
    assert_eq!(unsafe { value_layout(ctx) }, Some(ObjectLayout::Instance));
    let so_cls = w
        .runtime()
        .well_known_class(WellKnownClass::StackOverflow)
        .expect("StackOverflow class installed");
    let inst_thin = unsafe {
        ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(value_as_raw_ptr(exc).cast()))
    };
    assert_eq!(unsafe { *inst_thin.as_ref().class() }, so_cls);
    let text = unsafe { format_value_to_string(w.as_mut(), exc) }.unwrap_or_default();
    assert!(
        text.contains("StackOverflow") && text.contains("stack overflow"),
        "got: {text}"
    );
}

#[test]
fn eight_thread_wait_free_array_concurrent_readers_writers_and_gc_hammer() {
    const READERS: usize = 4;
    const WRITERS: usize = 4;
    const THREADS: usize = READERS + WRITERS;

    let m = meta();
    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 128 * 1024);
    let stress = runtime.heap.is_stress_gc();
    let writer_iters = if stress { 30 } else { 400 };

    {
        let mut init_w = OSWorker::new(Arc::clone(&runtime));
        let arr = init_w.alloc_array_val(16, thin_type(m.ty_int));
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
                    let _garbage = w.alloc_string_val(&format!("arr-garbage-{wid}-{i}"));
                }
            }
        }));
    }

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

    {
        let mut init_w = OSWorker::new(Arc::clone(&runtime));
        let map = init_w.alloc_map_val(8, thin_type(m.ty_int), thin_type(m.ty_int));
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
                    let _s = w.alloc_string_val(&format!("map-churn-{wid}-{i}"));
                }
            }
        }));
    }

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

/// Threads compare and hash containers that other threads lock and change.
///
/// Global 0 is a map whose writers only store what it already holds, so its
/// hash and what it equals never change. One writer takes a key out of the map in
/// global 1 and puts it back at the end, and all writers push to the array in
/// global 2 and pop from it, so both are always in a state with a known hash.
#[test]
fn eight_thread_structural_eq_and_hash_under_writer_contention() {
    const WRITERS: usize = 4;
    const READERS: usize = 4;
    const KEYS: i64 = 40;

    /// `[key]`: finding it takes a structural comparison.
    fn key(w: &mut OSWorker, i: i64) -> Value {
        let ty = w.sentinels().unknown_type;
        let arr = w.alloc_array_val(1, ty);
        let root = w.push_root(arr);
        unsafe { array_push(w, arr, Value::int(i)) };
        let arr = w.get_root(root);
        w.pop_roots_to(root);
        arr
    }
    fn set(w: &mut OSWorker, slot: usize, i: i64, val: Value) {
        let key = key(w, i);
        let map = w.get_global(slot);
        unsafe { map_set(w, map, key, val) };
    }
    fn remove(w: &mut OSWorker, slot: usize, i: i64) {
        let key = key(w, i);
        let map = w.get_global(slot);
        unsafe { map_remove(w, map, key) };
    }
    fn hash(w: &mut OSWorker, slot: usize) -> u32 {
        let val = w.get_global(slot);
        unsafe { hash_value(w, val) }.expect("hashable")
    }
    fn eq(w: &mut OSWorker, a: usize, b: usize) -> bool {
        let (a, b) = (w.get_global(a), w.get_global(b));
        unsafe { value_eq(w, a, b) }
    }

    let runtime = Runtime::with_initial_heap_size(8, StackMaps::empty(), ptr::null(), 128 * 1024);
    let iters = if runtime.heap.is_stress_gc() {
        20
    } else {
        4000
    };
    let mut w = OSWorker::new(Arc::clone(&runtime));
    let ty = w.sentinels().unknown_type;
    // 3 and 4 equal 0 and, in the end, 1; 5 and 6 never equal 1 and 2.
    for slot in [0, 1, 3, 4, 5] {
        let map = w.alloc_map_val(0, ty, ty);
        w.set_global(slot, map);
        for i in 0..KEYS {
            set(&mut w, slot, i, Value::int(i));
        }
    }
    set(&mut w, 5, 0, Value::int(-1));
    for (slot, first) in [(2, 1), (6, -1)] {
        let arr = w.alloc_array_val(1, ty);
        w.set_global(slot, arr);
        for i in [first, 2, 3] {
            let arr = w.get_global(slot);
            unsafe { array_push(&mut w, arr, Value::int(i)) };
        }
    }
    let fixed = hash(&mut w, 0);
    let mut map_states = vec![hash(&mut w, 1)];
    for i in 0..KEYS / 2 {
        remove(&mut w, 1, i);
        map_states.push(hash(&mut w, 1));
        set(&mut w, 1, i, Value::int(i));
    }
    let mut array_states = vec![hash(&mut w, 2)];
    for _ in 0..WRITERS {
        let arr = w.get_global(2);
        unsafe { array_push(&mut w, arr, Value::int(9)) };
        array_states.push(hash(&mut w, 2));
    }
    for _ in 0..WRITERS {
        let arr = w.get_global(2);
        unsafe { array_pop(&mut w, arr) };
    }
    drop(w);

    let barrier = Barrier::new(WRITERS + READERS);
    let writing = AtomicUsize::new(WRITERS);
    thread::scope(|scope| {
        for id in 0..WRITERS {
            let (runtime, barrier, writing) = (Arc::clone(&runtime), &barrier, &writing);
            scope.spawn(move || {
                let mut w = OSWorker::new(runtime);
                barrier.wait();
                for i in 0..iters {
                    let same = i64::try_from(id * 7 + i).unwrap() % KEYS;
                    set(&mut w, 0, same, Value::int(same));
                    if id == 0 {
                        remove(&mut w, 1, same / 2);
                        set(&mut w, 1, same / 2, Value::int(same / 2));
                    }
                    let arr = w.get_global(2);
                    unsafe { array_push(&mut w, arr, Value::int(9)) };
                    let arr = w.get_global(2);
                    unsafe { array_pop(&mut w, arr) };
                }
                writing.fetch_sub(1, Ordering::Release);
            });
        }
        for _ in 0..READERS {
            let (runtime, barrier, writing) = (Arc::clone(&runtime), &barrier, &writing);
            let (map_states, array_states) = (&map_states, &array_states);
            scope.spawn(move || {
                let mut w = OSWorker::new(runtime);
                barrier.wait();
                while writing.load(Ordering::Acquire) > 0 {
                    assert_eq!(hash(&mut w, 0), fixed);
                    assert!(eq(&mut w, 0, 3) && eq(&mut w, 3, 0));
                    assert!(map_states.contains(&hash(&mut w, 1)));
                    assert!(array_states.contains(&hash(&mut w, 2)));
                    assert!(!eq(&mut w, 1, 5) && !eq(&mut w, 5, 1));
                    assert!(!eq(&mut w, 2, 6) && !eq(&mut w, 6, 2));
                    let key = key(&mut w, KEYS - 1);
                    let map = w.get_global(1);
                    let found = unsafe { map_get_or_null(&mut w, map, key) };
                    assert_eq!(found.as_int(), Some(KEYS - 1));
                    w.poll_safepoint();
                }
            });
        }
    });

    let mut w = OSWorker::new(runtime);
    assert!(eq(&mut w, 0, 3) && eq(&mut w, 1, 4));
    assert_eq!(hash(&mut w, 2), array_states[0]);
}

#[test]
fn atomic_value_128_no_tearing_under_multithreaded_contention() {
    const THREADS: usize = 8;
    const ITERS: usize = 50_000;
    const MAGIC: u64 = 0x1000_0001_0000_0001;

    let make_pair = |tag_val: u64| -> Value {
        let hdr = tag_val & 0x00FF_FFFF_FFFF_FFFF;
        let pay = hdr.wrapping_mul(MAGIC);
        value_from_parts(hdr, pay)
    };
    let check_untorn = |v: Value| {
        let (hdr, pay) = value_to_parts(v);
        assert_eq!(
            pay,
            hdr.wrapping_mul(MAGIC),
            "TORN 128-BIT VALUE READ: header={hdr:#018x}, payload={pay:#018x}"
        );
    };

    let slot = Arc::new(SharedValue::new(make_pair(1)));
    let barrier = Arc::new(Barrier::new(THREADS));
    let exchange_successes = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::with_capacity(THREADS);
    for tid in 0..THREADS {
        let slot = Arc::clone(&slot);
        let barrier = Arc::clone(&barrier);
        let exchange_successes = Arc::clone(&exchange_successes);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for iter in 0..ITERS {
                let tag_val = ((tid as u64 + 1) << 20) | (iter as u64 + 1);
                let next = make_pair(tag_val);
                match (tid + iter) % 4 {
                    0 => {
                        let cur = slot.get();
                        check_untorn(cur);
                        // SAFETY: non-GC test slot holding immediate values.
                        match unsafe { slot.compare_exchange_unbarriered(cur, next) } {
                            Ok(prev) => {
                                check_untorn(prev);
                                exchange_successes.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(actual) => check_untorn(actual),
                        }
                    }
                    1 => {
                        // SAFETY: non-GC test slot holding immediate values.
                        let prev = unsafe { slot.swap_unbarriered(next) };
                        check_untorn(prev);
                        let observed = slot.get();
                        check_untorn(observed);
                    }
                    _ => {
                        // SAFETY: non-GC test slot holding immediate values.
                        unsafe { slot.store_pub_unbarriered(next) };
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
    assert!(exchange_successes.load(Ordering::Relaxed) > 0);
}

#[test]
fn safepoint_poll_never_throws_stack_overflow_and_restores_limit() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let fake_high_limit = (usize::MAX >> 1) as *mut u8;
    w.set_stack_limit(fake_high_limit);
    w.header.stack_limit.store(usize::MAX, Ordering::SeqCst);
    unsafe { baml_rt_safepoint_poll(w.as_mut()) };
    assert!(
        !w.has_exception(),
        "baml_rt_safepoint_poll must never throw StackOverflow"
    );
    assert_eq!(
        w.header.stack_limit.load(Ordering::SeqCst),
        fake_high_limit as usize
    );
}

#[test]
fn string_slice_large_string_survives_gc() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let big = "a".repeat(EXTERNAL_BYTES_GC_THRESHOLD) + "TARGET_SLICE" + &"z".repeat(64);
    let ext = w.alloc_string_val(&big);
    assert_eq!(unsafe { value_layout(ext) }, Some(ObjectLayout::String));

    let out = unsafe {
        string_slice(
            &mut w,
            ext,
            i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD).unwrap(),
            i64::try_from(EXTERNAL_BYTES_GC_THRESHOLD + "TARGET_SLICE".len()).unwrap(),
        )
    };
    assert_eq!(
        unsafe { value_layout(out) },
        Some(ObjectLayout::SmallString)
    );
    assert_eq!(unsafe { read_str(out) }, Some("TARGET_SLICE"));
}

#[test]
fn is_type_guards_cyclic_array_without_stack_overflow() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let unk_ty = w.sentinels().unknown_type;
    let arr = w.alloc_array_val(2, unk_ty);
    let r_arr = w.push_root(arr);
    let cur = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur, cur) };

    let mut ty = RealizedTy::Int;
    for _ in 0..=(MAX_RECURSION_DEPTH + 4) {
        ty = RealizedTy::List(Box::new(ty));
    }
    let deep_arr_ty = TypeObject::new(None, ty);

    let cur = w.get_root(r_arr);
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

    let bad_bytes = w.alloc_bytes_val(&[0xFF, 0xFE, 0xFD]);
    let (bh, bp) = value_to_parts(bad_bytes);
    let mut out2 = Value::int(123);
    unsafe { baml_rt_string_from_utf8(w.as_mut(), bh, bp, &raw mut out2) };
    assert!(w.take_exception().is_some());
    assert!(
        out2.is_null(),
        "baml_rt_string_from_utf8 must zero *out on throw"
    );
}

#[test]
fn bytes_zeroes_throws_when_there_is_not_enough_memory() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    for size in [1 << 60, i64::MAX] {
        let mut out = Value::int(999);
        unsafe { baml_rt_bytes_zeroes(w.as_mut(), size, &raw mut out) };
        assert!(w.take_exception().is_some());
        assert!(out.is_null());
    }
}

/// A second copy could fail to allocate, which aborts instead of throwing.
#[test]
#[cfg(target_os = "linux")]
fn bytes_zeroes_allocates_its_bytes_once() {
    const NAME: &str = "bytes_zeroes_allocates_its_bytes_once";
    const SIZE: usize = 128 << 20;
    // The peak is that of a whole process, so measure in one that does nothing else.
    if std::env::var_os(NAME).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env(NAME, "1")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        return;
    }
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let mut out = Value::NULL;
    unsafe { baml_rt_bytes_zeroes(w.as_mut(), i64::try_from(SIZE).unwrap(), &raw mut out) };
    assert_eq!(unsafe { array_len(out) }, i64::try_from(SIZE).unwrap());
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let peak = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    let peak: usize = peak.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(peak * 1024 < SIZE + SIZE / 2, "peak is {peak} kB");
}

#[test]
fn array_pop_does_not_keep_popped_element_alive_past_gc() {
    static POPPED_DROPS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn drop_elem(_data: *mut c_void) {
        POPPED_DROPS.fetch_add(1, Ordering::SeqCst);
    }
    static DROP_ELEM_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<()>,
        drop_fn: drop_elem,
        clone_fn: None,
        eq_fn: None,
        hash_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };

    POPPED_DROPS.store(0, Ordering::SeqCst);
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let unk_ty = w.sentinels().unknown_type;
    let arr = w.alloc_array_val(4, unk_ty);
    let r_arr = w.push_root(arr);

    let owned = unsafe {
        alloc_test_rust_inst(
            &mut w,
            None,
            ptr::dangling_mut::<c_void>(),
            Some(&DROP_ELEM_VTABLE),
        )
    };
    let cur_arr = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur_arr, owned) };

    w.collect(0);
    assert_eq!(POPPED_DROPS.load(Ordering::SeqCst), 0);

    let cur_arr = w.get_root(r_arr);
    let _popped = unsafe { array_pop(&mut w, cur_arr) };
    w.collect(0);
    assert_eq!(POPPED_DROPS.load(Ordering::SeqCst), 1);
    w.pop_roots_to(0);
}

#[test]
fn bytes_index_get_set_negative_mask_cow_and_oob() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);

    let shared_arc = ThinArc::<[u8]>::from(&[10u8, 20, 30, 40][..]);
    let b = w.alloc_bytes_arc_val(shared_arc.clone());
    let r_b = w.push_root(b);

    assert_eq!(unsafe { array_len(w.get_root(r_b)) }, 4);
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 0).as_int() }, Some(10));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 3).as_int() }, Some(40));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, -1).as_int() }, Some(40));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, -4).as_int() }, Some(10));
    assert!(!w.has_exception());

    let cur = w.get_root(r_b);
    unsafe { array_set(&mut w, cur, 1, Value::int(0x1ab)) };
    assert!(!w.has_exception());
    let cur = w.get_root(r_b);
    unsafe { array_set(&mut w, cur, -1, Value::int(-1)) };
    assert!(!w.has_exception());

    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 1).as_int() }, Some(0xab));
    let cur = w.get_root(r_b);
    assert_eq!(unsafe { array_get(&mut w, cur, 3).as_int() }, Some(255));
    assert_eq!(&*shared_arc, &[10u8, 20, 30, 40]);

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

    let ok = w.alloc_bytes_val("hello 世界".as_bytes());
    let (h, p) = value_to_parts(ok);
    let mut out = Value::NULL;
    unsafe { baml_rt_bytes_to_string_lossy(w.as_mut(), h, p, &raw mut out) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(out) }, Some("hello 世界"));

    let empty = w.alloc_bytes_val(&[]);
    let (eh, ep) = value_to_parts(empty);
    let mut out_empty = Value::NULL;
    unsafe { baml_rt_bytes_to_string_lossy(w.as_mut(), eh, ep, &raw mut out_empty) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(out_empty) }, Some(""));

    let bad = w.alloc_bytes_val(&[b'a', 0x80, b'b']);
    let (bh, bp) = value_to_parts(bad);
    let mut out_bad = Value::NULL;
    unsafe { baml_rt_bytes_to_string_lossy(w.as_mut(), bh, bp, &raw mut out_bad) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(out_bad) }, Some("a\u{FFFD}b"));
}

#[test]
fn json_typed_errors_throw_registered_parse_decode_and_serialization_classes() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    w.runtime()
        .set_well_known_class(WellKnownClass::JsonParseError, Some(m.parse_err_class));
    w.runtime()
        .set_well_known_class(WellKnownClass::JsonDecodeError, Some(m.decode_err_class));
    w.runtime().set_well_known_class(
        WellKnownClass::JsonSerializationError,
        Some(m.ser_err_class),
    );

    let bad_json = w.alloc_string_val("{bad");
    let (h, p) = value_to_parts(bad_json);
    unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_parse_start(w, h, p, 0, m.ty_int, step)
        })
    };
    let (exc, _) = w.take_exception().expect("syntax error must throw");
    assert_eq!(unsafe { value_layout(exc) }, Some(ObjectLayout::Instance));
    let inst_raw = value_as_raw_ptr(exc);
    let inst_thin =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst_raw.cast())) };
    assert_eq!(unsafe { *inst_thin.as_ref().class() }, m.parse_err_class);
    let msg = unsafe { (*instance_slots_ptr(inst_raw)).get_relaxed() };
    assert!(unsafe { read_str(msg) }.is_some_and(|s| !s.is_empty()));

    let bad_shape = w.alloc_string_val("[1, \"oops\"]");
    let (h2, p2) = value_to_parts(bad_shape);
    unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_parse_start(w, h2, p2, 0, m.ty_int_array, step)
        })
    };
    let (exc2, _) = w.take_exception().expect("shape mismatch must throw");
    assert_eq!(unsafe { value_layout(exc2) }, Some(ObjectLayout::Instance));
    let inst2_raw = value_as_raw_ptr(exc2);
    let inst2_thin =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst2_raw.cast())) };
    assert_eq!(unsafe { *inst2_thin.as_ref().class() }, m.decode_err_class);
    let path2 = unsafe { (*instance_slots_ptr(inst2_raw).add(1)).get_relaxed() };
    assert_eq!(unsafe { read_str(path2) }, Some("[1]"));

    let nan_val = Value::float(f64::NAN);
    let (nh, np) = value_to_parts(nan_val);
    let (ih, ip) = value_to_parts(Value::int(0));
    unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_stringify_start(w, nh, np, 0, ih, ip, 0, step)
        })
    };
    let (exc3, _) = w.take_exception().expect("NaN stringify must throw");
    assert_eq!(unsafe { value_layout(exc3) }, Some(ObjectLayout::Instance));
    let inst3_raw = value_as_raw_ptr(exc3);
    let inst3_thin =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst3_raw.cast())) };
    assert_eq!(unsafe { *inst3_thin.as_ref().class() }, m.ser_err_class);
    let reason3 = unsafe { (*instance_slots_ptr(inst3_raw).add(2)).get_relaxed() };
    assert_eq!(unsafe { read_str(reason3) }, Some("non_finite"));
}

#[test]
fn static_metadata_lookup_rust_instance_and_twos_complement_bigint() {
    static BOX_DROPS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn drop_u64(data: *mut c_void) {
        BOX_DROPS.fetch_add(1, Ordering::SeqCst);
        unsafe { drop(Box::from_raw(data.cast::<u64>())) };
    }
    static DROP_U64_VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: std::any::TypeId::of::<u64>,
        drop_fn: drop_u64,
        clone_fn: None,
        eq_fn: None,
        hash_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };

    let m = meta();

    let color_variants = unsafe { m.color_enum.as_ref().variants() };
    assert_eq!(color_variants.len(), 1);
    assert_eq!(
        color_variants[0]
            .addr()
            .cast::<EnumVariantObject>()
            .as_ptr()
            .cast_const(),
        m.color_red
    );

    {
        let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
        let node_cls_raw = m.node_class.addr().as_ptr().cast::<u8>().cast_const();
        let fields = [Value::int(42), Value::NULL];
        let mut inst_val = Value::NULL;
        unsafe {
            baml_native_rt_alloc_instance_by_class(
                w.as_mut(),
                node_cls_raw,
                fields.as_ptr(),
                fields.len(),
                &raw mut inst_val,
            );
        }
        assert_eq!(
            unsafe { value_layout(inst_val) },
            Some(ObjectLayout::Instance)
        );
        let inst_raw = value_as_raw_ptr(inst_val);
        let inst_thin = unsafe {
            ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst_raw.cast()))
        };
        assert_eq!(unsafe { *inst_thin.as_ref().class() }, m.node_class);
        assert_eq!(
            unsafe { (*instance_slots_ptr(inst_raw).add(0)).get_relaxed() }.as_int(),
            Some(42)
        );
    }

    BOX_DROPS.store(0, Ordering::SeqCst);
    {
        let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
        let raw_payload = Box::into_raw(Box::new(0xDEAD_BEEF_CAFE_BABEu64)).cast::<c_void>();
        let rust_cls_raw = m.rust_box_class.addr().as_ptr().cast::<u8>().cast_const();
        let mut val = Value::NULL;
        unsafe {
            baml_native_rt_alloc_rust_class_by_class(
                w.as_mut(),
                rust_cls_raw,
                raw_payload,
                &raw const DROP_U64_VTABLE,
                &raw mut val,
            );
        }
        assert_eq!(
            unsafe { value_layout(val) },
            Some(ObjectLayout::RustInstance)
        );
        let r_val = w.push_root(val);
        w.collect(0);
        assert_eq!(BOX_DROPS.load(Ordering::SeqCst), 0);

        let cur = w.get_root(r_val);
        let ri = unsafe {
            ThinPtr::<RustInstanceObject>::from_addr(NonNull::new_unchecked(
                value_as_raw_ptr(cur).cast(),
            ))
        };
        let extracted = unsafe { ri.as_ref().payload().data().cast_const() };
        assert_eq!(
            unsafe { *extracted.cast::<u64>() },
            0xDEAD_BEEF_CAFE_BABEu64
        );
        w.pop_roots_to(0);
        w.collect(0);
        assert_eq!(BOX_DROPS.load(Ordering::SeqCst), 1);
    }

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    let a = w.alloc_bigint_i128_val(1_000_000_000_000_000_000_000_000i128);
    let ra = w.push_root(a);
    let b = w.alloc_bigint_i128_val(-250_000_000_000_000_000_000_000i128);
    let rb = w.push_root(b);

    let mut sum = Value::NULL;
    let (ah, ap) = value_to_parts(w.get_root(ra));
    let (bh, bp) = value_to_parts(w.get_root(rb));
    unsafe { baml_rt_bigint_binop(w.as_mut(), 0, ah, ap, bh, bp, &raw mut sum) };
    let r_sum = w.push_root(sum);
    let cur_sum = w.get_root(r_sum);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_sum) }.as_deref(),
        Some("750000000000000000000000")
    );

    let mut diff = Value::NULL;
    let (ah, ap) = value_to_parts(w.get_root(ra));
    let (bh, bp) = value_to_parts(w.get_root(rb));
    unsafe { baml_rt_bigint_binop(w.as_mut(), 1, ah, ap, bh, bp, &raw mut diff) };
    let r_diff = w.push_root(diff);
    let cur_diff = w.get_root(r_diff);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_diff) }.as_deref(),
        Some("1250000000000000000000000")
    );

    let mut prod = Value::NULL;
    let (ah, ap) = value_to_parts(w.get_root(ra));
    let (bh, bp) = value_to_parts(w.get_root(rb));
    unsafe { baml_rt_bigint_binop(w.as_mut(), 2, ah, ap, bh, bp, &raw mut prod) };
    let r_prod = w.push_root(prod);
    let cur_prod = w.get_root(r_prod);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_prod) }.as_deref(),
        Some("-250000000000000000000000000000000000000000000000")
    );

    let mut quot = Value::NULL;
    let (ph, pp) = value_to_parts(w.get_root(r_prod));
    let (bh, bp) = value_to_parts(w.get_root(rb));
    unsafe { baml_rt_bigint_binop(w.as_mut(), 3, ph, pp, bh, bp, &raw mut quot) };
    let r_quot = w.push_root(quot);
    let cur_quot = w.get_root(r_quot);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_quot) }.as_deref(),
        Some("1000000000000000000000000")
    );

    let mut neg = Value::NULL;
    let (qh, qp) = value_to_parts(w.get_root(r_quot));
    unsafe { baml_rt_bigint_neg(w.as_mut(), qh, qp, &raw mut neg) };
    assert_eq!(
        unsafe { format_value_to_string(&mut w, neg) }.as_deref(),
        Some("-1000000000000000000000000")
    );
    w.pop_roots_to(0);
}

#[test]
fn native_rt_constants_match_the_runtime() {
    use std::path::Path;

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let native_rt_rs = std::fs::read_to_string(manifest_dir.join("../baml_native_rt/src/lib.rs"))
        .expect("read baml_native_rt/src/lib.rs");

    // Verify `baml_native_rt::__glue` card-table write-barrier constants stay
    let expected_bias_line = format!(
        "pub const CARD_TABLE_BIAS_OFFSET: usize = {};",
        bex2_abi::OS_WORKER_CARD_TABLE_BIAS_OFFSET
    );
    assert!(
        native_rt_rs.contains(&expected_bias_line),
        "baml_native_rt/src/lib.rs CARD_TABLE_BIAS_OFFSET drifted from bex2_abi ({expected_bias_line})"
    );
    assert_eq!(bex2_heap_types::CARD_SHIFT, bex2_abi::CARD_SHIFT);
    assert!(
        native_rt_rs
            .contains("pub use bex2_heap_types::{CARD_DIRTY, CARD_SHIFT, dirty_card_atomic};"),
        "baml_native_rt/src/lib.rs must re-export CARD_DIRTY, CARD_SHIFT, dirty_card_atomic from bex2_heap_types"
    );
}

#[test]
fn string_slice_ascii_utf8_and_string_chars_under_gc() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);

    let small = w.alloc_string_val("hello_world");
    let r_small = w.push_root(small);
    let cur = w.get_root(r_small);
    let s1 = unsafe { string_slice(&mut w, cur, 2, 7) };
    assert_eq!(unsafe { read_str(s1) }, Some("llo_w"));
    let cur = w.get_root(r_small);
    let s2 = unsafe { string_slice(&mut w, cur, -5, 100) };
    assert_eq!(unsafe { read_str(s2) }, Some("world"));

    let big_ascii_src: String = (0..80).map(|i| (b'a' + (i % 26)) as char).collect();
    let big_ascii = w.alloc_string_val(&big_ascii_src);
    let r_big = w.push_root(big_ascii);
    let cur = w.get_root(r_big);
    let big_slice = unsafe { string_slice(&mut w, cur, 5, 50) };
    let r_big_slice = w.push_root(big_slice);
    assert_eq!(
        unsafe { value_layout(w.get_root(r_big_slice)) },
        Some(ObjectLayout::StringSlice)
    );
    assert_eq!(
        unsafe { read_str(w.get_root(r_big_slice)) },
        Some(&big_ascii_src[5..50])
    );
    let cur = w.get_root(r_big_slice);
    let nested = unsafe { string_slice(&mut w, cur, 3, 13) };
    assert_eq!(unsafe { read_str(nested) }, Some(&big_ascii_src[8..18]));

    let utf8_src = "aé🚀z_héllo_🌍_world_0123456789_0123456789";
    let utf8_val = w.alloc_string_val(utf8_src);
    let r_utf8 = w.push_root(utf8_val);
    let cur = w.get_root(r_utf8);
    let u1 = unsafe { string_slice(&mut w, cur, 1, 3) };
    assert_eq!(unsafe { read_str(u1) }, Some("é🚀"));
    let cur = w.get_root(r_utf8);
    let u2 = unsafe { string_slice(&mut w, cur, 5, 13) };
    assert_eq!(unsafe { read_str(u2) }, Some("héllo_🌍_"));
    let cur = w.get_root(r_utf8);
    let u_empty = unsafe { string_slice(&mut w, cur, 10, 4) };
    assert_eq!(unsafe { read_str(u_empty) }, Some(""));

    let empty_s = w.alloc_string_val("");
    let empty_chars = unsafe { bex2_runtime::ops::string_chars(&mut w, empty_s) };
    assert_eq!(unsafe { array_len(empty_chars) }, 0);

    let cur = w.get_root(r_utf8);
    let utf8_chars = unsafe { bex2_runtime::ops::string_chars(&mut w, cur) };
    let r_uchars = w.push_root(utf8_chars);
    let expected_utf8: Vec<String> = utf8_src.chars().map(|c| c.to_string()).collect();
    assert_eq!(
        unsafe { array_len(w.get_root(r_uchars)) },
        i64::try_from(expected_utf8.len()).unwrap()
    );
    for (idx, exp) in expected_utf8.iter().enumerate() {
        let cur = w.get_root(r_uchars);
        let elem = unsafe { array_get(&mut w, cur, i64::try_from(idx).unwrap()) };
        assert_eq!(unsafe { read_str(elem) }, Some(exp.as_str()));
    }

    let long_src: String = (0..640usize)
        .map(|i| (b'a' + u8::try_from(i % 26).unwrap()) as char)
        .collect();
    let long_val = w.alloc_string_val(&long_src);
    let r_long = w.push_root(long_val);
    let cur = w.get_root(r_long);
    let long_chars = unsafe { bex2_runtime::ops::string_chars(&mut w, cur) };
    let r_lchars = w.push_root(long_chars);
    w.collect_minor(0);
    assert_eq!(unsafe { array_len(w.get_root(r_lchars)) }, 640);
    for idx in [0usize, 1, 127, 511, 512, 639] {
        let cur = w.get_root(r_lchars);
        let elem = unsafe { array_get(&mut w, cur, i64::try_from(idx).unwrap()) };
        assert_eq!(
            unsafe { read_str(elem) },
            Some(&long_src[idx..=idx]),
            "mismatch at char index {idx}"
        );
    }

    w.pop_roots_to(0);
}

#[test]
fn layer1_hardening_bytes_cow_vtable_deep_copy_and_cleanup_begin() {
    use std::sync::Mutex;

    use bex2_heap_types::{BytesObject, ObjectHeaderFlags};
    use bex2_runtime::ops::{baml_rt_cleanup_begin, bytes_sort, deep_copy};
    use bex2_scheduler::extract_rust_handle_arc;

    #[derive(Clone)]
    struct CloneableCounter(#[allow(dead_code)] Arc<Mutex<u64>>);
    struct ForkableValue(Mutex<u64>);
    impl Clone for ForkableValue {
        fn clone(&self) -> Self {
            Self(Mutex::new(*self.0.lock().unwrap()))
        }
    }

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);

    let bytes_val = w.alloc_bytes_val(&[40, 10, 30, 20]);
    let r_bytes = w.push_root(bytes_val);
    let lease = {
        let obj = unsafe { &*value_as_raw_ptr(w.get_root(r_bytes)).cast::<BytesObject>() };
        obj.clone_arc().expect("non-empty bytes")
    };
    assert_eq!(&*lease, &[40, 10, 30, 20]);

    let cur = w.get_root(r_bytes);
    unsafe { array_set(&mut w, cur, 0, Value::int(99)) };
    assert_eq!(&*lease, &[40, 10, 30, 20]);
    let cur = w.get_root(r_bytes);
    assert_eq!(unsafe { array_get(&mut w, cur, 0) }.as_int(), Some(99));

    let lease2 = {
        let obj = unsafe { &*value_as_raw_ptr(w.get_root(r_bytes)).cast::<BytesObject>() };
        obj.clone_arc().expect("non-empty bytes")
    };
    assert_eq!(&*lease2, &[99, 10, 30, 20]);
    let cur = w.get_root(r_bytes);
    unsafe { bytes_sort(&mut w, cur) };
    assert_eq!(&*lease2, &[99, 10, 30, 20]);
    for (i, expected) in [10_i64, 20, 30, 99].into_iter().enumerate() {
        let cur = w.get_root(r_bytes);
        assert_eq!(
            unsafe { array_get(&mut w, cur, i64::try_from(i).unwrap()) }.as_int(),
            Some(expected)
        );
    }

    w.collect_minor(0);
    assert_eq!(&*lease, &[40, 10, 30, 20]);
    assert_eq!(&*lease2, &[99, 10, 30, 20]);
    drop(lease);
    drop(lease2);

    let handle_val = w.alloc_rust_handle_cloneable(None, ForkableValue(Mutex::new(10)));
    let r_handle = w.push_root(handle_val);
    assert!(extract_rust_handle_arc::<CloneableCounter>(w.get_root(r_handle)).is_none());
    assert!(extract_rust_handle_arc::<u64>(w.get_root(r_handle)).is_none());
    let orig_arc = extract_rust_handle_arc::<ForkableValue>(w.get_root(r_handle))
        .expect("matching type succeeds");
    assert_eq!(*orig_arc.0.lock().unwrap(), 10);

    let cur = w.get_root(r_handle);
    let copied_val = unsafe { deep_copy(&mut w, cur) };
    let r_copied = w.push_root(copied_val);
    let copied_arc = extract_rust_handle_arc::<ForkableValue>(w.get_root(r_copied))
        .expect("forked handle matches type");
    assert!(!Arc::ptr_eq(&orig_arc, &copied_arc));
    *orig_arc.0.lock().unwrap() = 42;
    assert_eq!(*copied_arc.0.lock().unwrap(), 10);

    let non_clone_val = w.alloc_rust_handle(None, 555_u64);
    let r_nc = w.push_root(non_clone_val);
    let cur_nc = w.get_root(r_nc);
    let nc_copy = unsafe { deep_copy(&mut w, cur_nc) };
    let a1 = extract_rust_handle_arc::<u64>(w.get_root(r_nc)).unwrap();
    let a2 = extract_rust_handle_arc::<u64>(nc_copy).unwrap();
    assert!(Arc::ptr_eq(&a1, &a2));

    let inst = unsafe { w.alloc_instance_val(meta().node_class) };
    let r_inst = w.push_root(inst);
    let (ih, ip) = value_to_parts(w.get_root(r_inst));
    assert_eq!(unsafe { baml_rt_cleanup_begin(ih, ip) }, 1);
    assert!(
        unsafe { w.get_root(r_inst).as_ptr().unwrap().as_ref() }
            .flags()
            .contains(ObjectHeaderFlags::CLEANED_UP)
    );
    assert_eq!(unsafe { baml_rt_cleanup_begin(ih, ip) }, 0);

    w.pop_roots_to(0);
    w.collect(0);
}

#[test]
fn typed_traps_error_context_cause_chaining_and_to_string_under_gc() {
    use bex2_abi::RtTrap;
    use bex2_runtime::ops::{
        baml_rt_preserve_error_context, baml_rt_rethrow, baml_rt_stack_trace_to_string,
        baml_rt_throw, baml_rt_trap,
    };

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);

    unsafe { baml_rt_trap(w.as_mut(), RtTrap::DivisionByZero as u8, 42, 0) };
    let (dbz_exc, dbz_ctx) = w.take_exception().expect("DivisionByZero trap must throw");
    assert!(dbz_exc.is_panic());
    assert!(!dbz_ctx.is_null());
    let dbz_raw = value_as_raw_ptr(dbz_exc);
    assert_eq!(
        unsafe { (*instance_slots_ptr(dbz_raw).add(0)).get_relaxed() }.as_int(),
        Some(42)
    );
    let dbz_ctx_raw = value_as_raw_ptr(dbz_ctx);
    assert_eq!(
        value_to_parts(unsafe { (*instance_slots_ptr(dbz_ctx_raw).add(0)).get_relaxed() }),
        value_to_parts(dbz_exc)
    );
    assert!(unsafe { (*instance_slots_ptr(dbz_ctx_raw).add(2)).get_relaxed() }.is_null());

    unsafe { baml_rt_trap(w.as_mut(), RtTrap::IndexOutOfBounds as u8, -2, 3) };
    let (oob_exc, oob_ctx) = w
        .take_exception()
        .expect("IndexOutOfBounds trap must throw");
    assert!(oob_exc.is_panic());
    assert!(!oob_ctx.is_null());
    let oob_raw = value_as_raw_ptr(oob_exc);
    assert_eq!(
        unsafe { (*instance_slots_ptr(oob_raw).add(0)).get_relaxed() }.as_int(),
        Some(-2)
    );
    assert_eq!(
        unsafe { (*instance_slots_ptr(oob_raw).add(1)).get_relaxed() }.as_int(),
        Some(3)
    );

    unsafe { baml_rt_trap(w.as_mut(), RtTrap::NegativeBitShift as u8, -5, 0) };
    let (nbs_exc, nbs_ctx) = w
        .take_exception()
        .expect("NegativeBitShift trap must throw");
    assert!(nbs_exc.is_panic());
    assert!(!nbs_ctx.is_null());

    unsafe { baml_rt_trap(w.as_mut(), RtTrap::Unreachable as u8, 0, 0) };
    let (unr_exc, unr_ctx) = w.take_exception().expect("Unreachable trap must throw");
    assert!(unr_exc.is_panic());
    assert!(!unr_ctx.is_null());
    let unr_raw = value_as_raw_ptr(unr_exc);
    let unr_msg = unsafe { (*instance_slots_ptr(unr_raw).add(0)).get_relaxed() };
    assert_eq!(
        unsafe { read_str(unr_msg) },
        Some("unreachable code executed")
    );

    let e1 = w.alloc_string_val("first error");
    let (e1h, e1p) = value_to_parts(e1);
    unsafe { baml_rt_throw(w.as_mut(), e1h, e1p) };
    let (exc1, ctx1) = w.take_exception().expect("first throw");
    assert!(!exc1.is_panic());
    assert!(!ctx1.is_null());
    let r_ctx1 = w.push_root(ctx1);
    w.ext.handling_ctx = w.get_root(r_ctx1);
    w.collect(0);

    let e2 = w.alloc_string_val("second error");
    let (e2h, e2p) = value_to_parts(e2);
    unsafe { baml_rt_throw(w.as_mut(), e2h, e2p) };
    let (exc2, ctx2) = w.take_exception().expect("second throw");
    let r_exc2 = w.push_root(exc2);
    let r_ctx2 = w.push_root(ctx2);
    w.collect(0);

    let ctx2_cur = w.get_root(r_ctx2);
    let ctx1_cur = w.get_root(r_ctx1);
    let ctx2_cause =
        unsafe { (*instance_slots_ptr(value_as_raw_ptr(ctx2_cur)).add(2)).get_relaxed() };
    assert_eq!(
        value_to_parts(ctx2_cause),
        value_to_parts(ctx1_cur),
        "throw inside catch must chain previous handling_ctx as cause"
    );

    w.ext.handling_ctx = w.get_root(r_ctx2);
    let wrapped = w.alloc_string_val("wrapped unknown");
    let r_wrapped = w.push_root(wrapped);
    let (eh, ep) = value_to_parts(w.get_root(r_exc2));
    let (wh, wp) = value_to_parts(w.get_root(r_wrapped));
    unsafe { baml_rt_preserve_error_context(w.as_mut(), eh, ep, wh, wp) };
    w.collect(0);
    let (wh2, wp2) = value_to_parts(w.get_root(r_wrapped));
    unsafe { baml_rt_throw(w.as_mut(), wh2, wp2) };
    let (_wexc, wctx) = w.take_exception().expect("wrapped throw");
    let wctx_raw = value_as_raw_ptr(wctx);
    assert_eq!(
        value_to_parts(unsafe { (*instance_slots_ptr(wctx_raw).add(0)).get_relaxed() }),
        value_to_parts(w.get_root(r_wrapped)),
        "preserved context must point error at wrapped target"
    );
    assert_eq!(
        value_to_parts(unsafe { (*instance_slots_ptr(wctx_raw).add(2)).get_relaxed() }),
        value_to_parts(w.get_root(r_ctx1)),
        "preserved context must keep original cause (ctx1), not chain ctx2"
    );
    w.ext.handling_ctx = Value::NULL;

    let ctx1_err =
        unsafe { (*instance_slots_ptr(value_as_raw_ptr(w.get_root(r_ctx1))).add(0)).get_relaxed() };
    let (eh3, ep3) = value_to_parts(ctx1_err);
    let (ch3, cp3) = value_to_parts(w.get_root(r_ctx1));
    unsafe { baml_rt_rethrow(w.as_mut(), eh3, ep3, ch3, cp3) };
    let (_rexc, rctx) = w.take_exception().expect("rethrow");
    assert_eq!(value_to_parts(rctx), value_to_parts(w.get_root(r_ctx1)));

    let (wh3, wp3) = value_to_parts(w.get_root(r_wrapped));
    let (ch4, cp4) = value_to_parts(w.get_root(r_ctx1));
    unsafe { baml_rt_rethrow(w.as_mut(), wh3, wp3, ch4, cp4) };
    let (_rexc2, rctx2) = w.take_exception().expect("reassigned rethrow");
    assert_ne!(value_to_parts(rctx2), value_to_parts(w.get_root(r_ctx1)));

    let trace_val =
        unsafe { (*instance_slots_ptr(value_as_raw_ptr(w.get_root(r_ctx2))).add(1)).get_relaxed() };
    let (th, tp) = value_to_parts(trace_val);
    let mut trace_str = Value::NULL;
    unsafe { baml_rt_stack_trace_to_string(w.as_mut(), th, tp, &raw mut trace_str) };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(trace_str) }, Some(""));

    let (c2h, c2p) = value_to_parts(w.get_root(r_ctx2));
    let ctx_str = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_error_context_to_string_start(w, c2h, c2p, step)
        })
    };
    assert!(!w.has_exception());
    let rendered = unsafe { read_str(ctx_str) }.expect("Context.to_string() returns string");
    assert!(
        rendered.contains("first error")
            && rendered.contains("During handling of the above error, another error occurred:")
            && rendered.contains("second error"),
        "unexpected Context.to_string() output: {rendered:?}"
    );

    w.pop_roots_to(0);
    w.collect(0);
}

#[test]
fn wave5_nb75_throw_panic_sets_user_panic_exception() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let msg = "native rust panic boom";
    unsafe { baml_native_rt_throw_panic(w.as_mut(), msg.as_ptr(), msg.len(), false) };
    assert!(
        w.has_exception(),
        "baml_native_rt_throw_panic must set exception"
    );
    let (exc, _ctx) = w.take_exception().expect("panic exception present");
    assert!(
        exc.is_panic(),
        "baml_native_rt_throw_panic must mark exception as panic"
    );
    let rendered = unsafe { format_value_to_string(&mut w, exc) }.unwrap_or_default();
    assert!(
        rendered.contains(msg),
        "panic payload should preserve message, got: {rendered:?}"
    );
}

#[test]
fn wave5_nb85_async_roots_survive_gc_and_pre_poll_cancel_unlinks_cleanly() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn dummy_poll(
        _fut: *mut c_void,
        _waker_data: *const c_void,
        _worker: *mut bex2_abi::OSWorkerHeader,
        out: *mut Value,
    ) -> u64 {
        if !out.is_null() {
            unsafe { *out = Value::int(7) };
        }
        NATIVE_ASYNC_DONE
    }

    unsafe extern "C" fn dummy_drop(fut: *mut c_void) {
        DROPS.fetch_add(1, Ordering::SeqCst);
        if !fut.is_null() {
            unsafe { drop(Box::from_raw(fut.cast::<u64>())) };
        }
    }

    DROPS.store(0, Ordering::SeqCst);
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);

    let fut1 = Box::into_raw(Box::new(111u64)).cast::<c_void>();
    let op1 = unsafe { baml_native_rt_async_start(w.as_mut(), fut1, dummy_poll, dummy_drop) };
    let fut2 = Box::into_raw(Box::new(222u64)).cast::<c_void>();
    let op2 = unsafe { baml_native_rt_async_start(w.as_mut(), fut2, dummy_poll, dummy_drop) };

    assert!(!w.ext.active_async_op.is_null());

    let s1 = w.alloc_string_val("surviving-async-root-one-exceeding-smol-limit-1234567890");
    let slot1 = unsafe { baml_native_rt_async_root_push(op1, &raw const s1) };
    let s2 = w.alloc_string_val("surviving-async-root-two-exceeding-smol-limit-0987654321");
    let slot2 = unsafe { baml_native_rt_async_root_push(op2, &raw const s2) };

    for _ in 0..3 {
        let _junk = w.alloc_string_val("gc-churn-payload-padding-12345678901234567890");
        w.collect(0);
    }

    let mut got1 = Value::NULL;
    let mut got2 = Value::NULL;
    unsafe {
        baml_native_rt_async_root_get(op1, slot1, &raw mut got1);
        baml_native_rt_async_root_get(op2, slot2, &raw mut got2);
    }
    assert_eq!(
        unsafe { read_str(got1) },
        Some("surviving-async-root-one-exceeding-smol-limit-1234567890")
    );
    assert_eq!(
        unsafe { read_str(got2) },
        Some("surviving-async-root-two-exceeding-smol-limit-0987654321")
    );

    unsafe { baml_native_rt_async_drop(op1) };
    assert_eq!(DROPS.load(Ordering::SeqCst), 1);
    assert!(!w.ext.active_async_op.is_null(), "op2 must still be linked");

    w.collect(0);
    let mut got2_after = Value::NULL;
    unsafe { baml_native_rt_async_root_get(op2, slot2, &raw mut got2_after) };
    assert_eq!(
        unsafe { read_str(got2_after) },
        Some("surviving-async-root-two-exceeding-smol-limit-0987654321")
    );

    let mut out = Value::NULL;
    let status = unsafe { baml_native_rt_async_poll(w.as_mut(), op2, &raw mut out) };
    assert_eq!(status, NATIVE_ASYNC_DONE);
    assert_ne!(status, NATIVE_ASYNC_WAIT);
    assert_eq!(out.as_int(), Some(7));
    assert_eq!(DROPS.load(Ordering::SeqCst), 2);
    assert!(
        w.ext.active_async_op.is_null(),
        "active_async_op must be null once all ops complete/drop"
    );
}

#[test]
fn wave5_nb86_enter_native_allows_concurrent_stw_gc_without_stalling() {
    let runtime = Runtime::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));

    let rt_bg = Arc::clone(&runtime);
    let entered_bg = Arc::clone(&entered);
    let release_bg = Arc::clone(&release);

    let bg = thread::spawn(move || {
        let mut w = OSWorker::new(rt_bg);
        let s = w.alloc_string_val("pinned-across-detach-012345678901234567890123456789");
        let r = w.push_root(s);

        unsafe { baml_native_rt_enter_native(w.as_mut()) };
        entered_bg.store(true, Ordering::Release);

        while !release_bg.load(Ordering::Acquire) {
            thread::yield_now();
        }

        unsafe { baml_native_rt_exit_native(w.as_mut()) };
        let after = w.get_root(r);
        assert_eq!(
            unsafe { read_str(after) },
            Some("pinned-across-detach-012345678901234567890123456789")
        );
        w.pop_roots_to(0);
    });

    while !entered.load(Ordering::Acquire) {
        thread::yield_now();
    }

    let mut gc_worker = OSWorker::new(Arc::clone(&runtime));
    for _ in 0..5 {
        let _junk = gc_worker.alloc_string_val("concurrent-stw-gc-churn-01234567890123456789");
        gc_worker.collect(0);
    }

    release.store(true, Ordering::Release);
    bg.join().expect("detached worker exited cleanly");
}

#[test]
fn wave5_nb92_builders_with_scoped_marks_keep_root_stack_o_1() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);
    let base_mark = unsafe { baml_native_rt_root_mark(w.as_mut()) };

    let mut arr_val = Value::NULL;
    unsafe { baml_native_rt_array_new_typed(w.as_mut(), ptr::null(), 400, &raw mut arr_val) };
    let arr_slot = unsafe { baml_native_rt_push_root(w.as_mut(), &raw const arr_val) };

    let mut map_val = Value::NULL;
    unsafe {
        baml_native_rt_map_new_typed(w.as_mut(), ptr::null(), ptr::null(), 400, &raw mut map_val);
    }
    let map_slot = unsafe { baml_native_rt_push_root(w.as_mut(), &raw const map_val) };

    let mut peak_roots = 0usize;
    for i in 0..400usize {
        let sub_mark = unsafe { baml_native_rt_root_mark(w.as_mut()) };
        let key_str = format!("long-json-key-{i:04}-padding-to-heap-alloc");
        let val_str = format!("long-json-val-{i:04}-padding-to-heap-alloc");
        let k_val = w.alloc_string_val(&key_str);
        let k_slot = unsafe { baml_native_rt_push_root(w.as_mut(), &raw const k_val) };
        let v_val = w.alloc_string_val(&val_str);
        let v_slot = unsafe { baml_native_rt_push_root(w.as_mut(), &raw const v_val) };

        let cur_roots = unsafe { baml_native_rt_root_mark(w.as_mut()) } - base_mark;
        peak_roots = peak_roots.max(cur_roots);

        let mut k_live = Value::NULL;
        let mut v_live = Value::NULL;
        unsafe {
            baml_native_rt_get_root(w.as_mut(), k_slot, &raw mut k_live);
            baml_native_rt_get_root(w.as_mut(), v_slot, &raw mut v_live);
            baml_native_rt_array_push(w.as_mut(), arr_slot, &raw const v_live);
            baml_native_rt_map_set(w.as_mut(), map_slot, &raw const k_live, &raw const v_live);
            baml_native_rt_pop_roots_to(w.as_mut(), sub_mark);
        }
        if i % 50 == 0 {
            w.collect(0);
        }
    }

    assert!(
        peak_roots <= 4,
        "O(depth) builder loop must keep root stack <= 4 slots, observed peak {peak_roots}"
    );
    w.collect(0);

    let mut arr_final = Value::NULL;
    let mut map_final = Value::NULL;
    unsafe {
        baml_native_rt_get_root(w.as_mut(), arr_slot, &raw mut arr_final);
        baml_native_rt_get_root(w.as_mut(), map_slot, &raw mut map_final);
    }
    assert_eq!(unsafe { array_len(arr_final) }, 400);
    assert_eq!(unsafe { map_len(map_final) }, 400);
    let last_elem = unsafe { array_get(&mut w, arr_final, 399) };
    assert_eq!(
        unsafe { read_str(last_elem) },
        Some("long-json-val-0399-padding-to-heap-alloc")
    );
    unsafe { baml_native_rt_pop_roots_to(w.as_mut(), base_mark) };
}

#[test]
fn wave5_root_mark_guard_restores_root_stack_on_mid_marshal_panic() {
    struct TestRootMarkGuard {
        worker: *mut OSWorker,
        mark: usize,
    }
    impl Drop for TestRootMarkGuard {
        fn drop(&mut self) {
            unsafe { baml_native_rt_pop_roots_to(self.worker, self.mark) };
        }
    }

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    let base_mark = unsafe { baml_native_rt_root_mark(w.as_mut()) };
    let worker_ptr: *mut OSWorker = w.as_mut();

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = TestRootMarkGuard {
            worker: worker_ptr,
            mark: unsafe { baml_native_rt_root_mark(worker_ptr) },
        };
        for i in 0..16 {
            let s = unsafe { &mut *worker_ptr }
                .alloc_string_val(&format!("mid-marshal-temp-{i:02}-padding-1234567890"));
            unsafe { baml_native_rt_push_root(worker_ptr, &raw const s) };
            assert!(i != 7, "simulated panic mid-marshaling");
        }
    }));
    assert!(caught.is_err(), "simulated mid-marshal panic must unwind");
    let after_mark = unsafe { baml_native_rt_root_mark(w.as_mut()) };
    assert_eq!(
        after_mark, base_mark,
        "RootMarkGuard must restore root stack depth on panic (base={base_mark}, after={after_mark})"
    );
    w.collect(0);
}

#[cfg(target_arch = "aarch64")]
#[test]
fn rust_closure_trampoline_gc_walks_compiled_caller_and_handles_root_boot() {
    static EXPECTED_RET_PC: AtomicUsize = AtomicUsize::new(0);
    static SAW_ACTIVE_PREV_ANCHOR: AtomicBool = AtomicBool::new(false);
    static ROOT_BOOT_RAN: AtomicBool = AtomicBool::new(false);

    #[unsafe(naked)]
    unsafe extern "C" fn fake_baml_caller(
        _worker: *mut OSWorker,
        _closure_val_ptr: *const Value,
        _survivor_slot: *mut Value,
        _query_ret_pc: usize,
    ) -> usize {
        core::arch::naked_asm!(
            "cbz x3, 2f",
            "adr x0, 3f",
            "ret",
            "2:",
            "stp x29, x30, [sp, #-16]!",
            "mov x29, sp",
            "sub sp, sp, #48",
            "str x2,  [sp, #32]",
            "str x21, [sp, #40]",
            "ldp x9, x10, [x2, #0]",
            "stp x9, x10, [sp, #0]",
            "ldp x9, x10, [x1, #0]",
            "stp x9, x10, [sp, #16]",
            "mov x21, x0",
            "add x1, sp, #16",
            "mov x2, #1",
            "mov x3, xzr",
            "mov x4, xzr",
            "mov x5, xzr",
            "bl {tramp}",
            "3:",
            "ldr x21, [sp, #40]",
            "ldr x2,  [sp, #32]",
            "ldp x9, x10, [sp, #0]",
            "stp x9, x10, [x2, #0]",
            "mov x0, xzr",
            "add sp, sp, #48",
            "ldp x29, x30, [sp], #16",
            "ret",
            tramp = sym bex2_scheduler::baml_rt_rust_closure_trampoline,
        );
    }

    #[unsafe(naked)]
    unsafe extern "C" fn fake_entry_stub(
        _worker: *mut OSWorker,
        _closure_val_ptr: *const Value,
        _survivor_slot: *mut Value,
        _out_seg_anchor_fp: *mut usize,
    ) {
        core::arch::naked_asm!(
            "stp x29, x30, [sp, #-16]!",
            "mov x29, sp",
            "sub sp, sp, #64",
            "stp x3, x0, [sp, #40]",
            "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
            "str x9,  [sp, #0]",
            "str x29, [sp, #8]",
            "stp xzr, xzr, [sp, #16]",
            "str xzr, [sp, #32]",
            "mov x9, sp",
            "str x9,  [x0, #{ANCHOR_HEAD_OFF}]",
            "mov x3, xzr",
            "bl {caller}",
            "ldp x10, x11, [sp, #40]",
            "ldr x9,  [sp, #32]",
            "str x9,  [x10]",
            "ldr x9,  [sp, #0]",
            "str x9,  [x11, #{ANCHOR_HEAD_OFF}]",
            "add sp, sp, #64",
            "ldp x29, x30, [sp], #16",
            "ret",
            ANCHOR_HEAD_OFF = const bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET,
            caller = sym fake_baml_caller,
        );
    }

    unsafe extern "C" fn gc_triggering_rust_closure(
        worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let w = unsafe { &mut *worker };
        assert_eq!(
            w.ext.rust_depth, 1,
            "baml_rt_rust_closure_trampoline must increment rust_depth when called from compiled BAML"
        );
        let head = w.header.anchor_head.get();
        assert!(!head.is_null(), "sentinel AnchorSegment must be installed");
        let head_ref = unsafe { &*head };
        assert_ne!(head_ref.stop_fp.get(), 0);
        assert_eq!(
            head_ref.anchor_fp.get(),
            head_ref.stop_fp.get(),
            "sentinel AnchorSegment must be closed (anchor_fp == stop_fp)"
        );
        let prev = head_ref.prev.get();
        assert!(
            !prev.is_null(),
            "outer C->BAML AnchorSegment must be linked from sentinel.prev"
        );
        let prev_ref = unsafe { &*prev };
        assert_ne!(
            prev_ref.anchor_fp.get(),
            0,
            "baml_rt_rust_closure_trampoline must record compiled caller anchor_fp in prev"
        );
        assert_eq!(
            prev_ref.anchor_pc.get(),
            EXPECTED_RET_PC.load(Ordering::SeqCst),
            "prev.anchor_pc must match compiled caller return address"
        );
        SAW_ACTIVE_PREV_ANCHOR.store(true, Ordering::SeqCst);

        w.collect(0);
        worker
    }

    unsafe extern "C" fn root_boot_rust_closure(
        worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let w = unsafe { &mut *worker };
        assert_eq!(
            w.ext.rust_depth, 0,
            "root-boot Rust closure (anchor_head == null) leaves rust_depth == 0"
        );
        let head = w.header.anchor_head.get();
        assert!(!head.is_null());
        let head_ref = unsafe { &*head };
        assert!(head_ref.prev.get().is_null());
        assert_eq!(head_ref.anchor_fp.get(), head_ref.stop_fp.get());
        w.collect(0);
        if !out.is_null() {
            unsafe { *out = Value::int(777) };
        }
        ROOT_BOOT_RAN.store(true, Ordering::SeqCst);
        worker
    }

    let ret_pc = unsafe { fake_baml_caller(ptr::null_mut(), ptr::null(), ptr::null_mut(), 1) };
    assert_ne!(ret_pc, 0);
    EXPECTED_RET_PC.store(ret_pc, Ordering::SeqCst);
    SAW_ACTIVE_PREV_ANCHOR.store(false, Ordering::SeqCst);
    ROOT_BOOT_RAN.store(false, Ordering::SeqCst);

    let val_bit = u32::try_from(STACK_MAP_VALUE).unwrap();
    let encoded_maps = StackMaps::encode(&[(ret_pc, &[(0, &[val_bit, 16 | val_bit])])]);
    let stack_maps = unsafe { StackMaps::decode(encoded_maps.as_ptr()) };

    let mut w = OSWorker::with_initial_heap_size(0, stack_maps, ptr::null(), 32 * 1024);

    let payload = "nursery_survivor_across_rust_closure_gc_walk";
    let mut survivor = w.alloc_string_val(payload);
    let before_addr = survivor
        .as_ptr()
        .expect("long string must be heap-allocated in nursery")
        .addr()
        .as_ptr() as usize;

    let closure_val = {
        let mark = unsafe { baml_native_rt_root_mark(w.as_mut()) };
        unsafe { baml_native_rt_push_root(w.as_mut(), &raw const survivor) };
        let clo = bex2_scheduler::alloc_rust_task_closure(&mut w, gc_triggering_rust_closure, &[]);
        unsafe { baml_native_rt_get_root(w.as_mut(), mark, &raw mut survivor) };
        unsafe { baml_native_rt_pop_roots_to(w.as_mut(), mark) };
        clo
    };

    let mut restored_outer_anchor_fp = usize::MAX;
    unsafe {
        fake_entry_stub(
            w.as_mut(),
            &raw const closure_val,
            &raw mut survivor,
            &raw mut restored_outer_anchor_fp,
        );
    }

    assert!(SAW_ACTIVE_PREV_ANCHOR.load(Ordering::SeqCst));
    assert_eq!(
        restored_outer_anchor_fp, 0,
        "outer AnchorSegment.anchor_fp must be cleared on return"
    );
    assert!(
        w.header.anchor_head.is_null(),
        "worker.header.anchor_head must be restored to null"
    );
    let after_addr = survivor
        .as_ptr()
        .expect("forwarded survivor must still be a heap string")
        .addr()
        .as_ptr() as usize;
    assert_ne!(
        after_addr, before_addr,
        "Minor GC must have evacuated and forwarded the compiled caller's spilled nursery object"
    );
    assert_eq!(
        unsafe { read_str(survivor) },
        Some(payload),
        "compiled caller's spilled nursery StringObject must remain intact after GC"
    );

    let boot_clo = bex2_scheduler::alloc_rust_task_closure(&mut w, root_boot_rust_closure, &[]);
    let mut boot_out = Value::NULL;
    unsafe {
        bex2_scheduler::baml_rt_rust_closure_trampoline(
            ptr::from_mut(w.as_mut()).cast::<c_void>(),
            &raw const boot_clo,
            1,
            &raw mut boot_out,
            ptr::null(),
            0,
        );
    }
    assert!(ROOT_BOOT_RAN.load(Ordering::SeqCst));
    assert_eq!(boot_out.as_int(), Some(777));
    assert!(w.header.anchor_head.is_null());
}

#[test]
fn nb56_self_referencing_and_dag_format_bounds() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let unk_ty = w.sentinels().unknown_type;
    let arr = w.alloc_array_val(2, unk_ty);
    let r_arr = w.push_root(arr);
    let arr_val = w.get_root(r_arr);
    unsafe {
        array_push(&mut w, arr_val, Value::int(7));
        let arr_val = w.get_root(r_arr);
        array_push(&mut w, arr_val, arr_val);
    }
    let (ah, ap) = value_to_parts(w.get_root(r_arr));
    let rendered_val = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_value_to_string_start(w, ah, ap, step)
        })
    };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(rendered_val) }, Some("[7, <...>]"));

    //    while exponential binary DAG terminates cleanly at the 64 KiB cap with `<...>`.
    let unk_ty = w.sentinels().unknown_type;
    let leaf = w.alloc_array_val(1, unk_ty);
    let r_leaf = w.push_root(leaf);
    let leaf_val = w.get_root(r_leaf);
    unsafe { array_push(&mut w, leaf_val, Value::int(1)) };

    let small_dag = w.alloc_array_val(2, unk_ty);
    let r_small = w.push_root(small_dag);
    let small_val = w.get_root(r_small);
    let leaf_val = w.get_root(r_leaf);
    unsafe {
        array_push(&mut w, small_val, leaf_val);
        let small_val = w.get_root(r_small);
        let leaf_val = w.get_root(r_leaf);
        array_push(&mut w, small_val, leaf_val);
    }
    let (sh, sp) = value_to_parts(w.get_root(r_small));
    let small_rendered = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_value_to_string_start(w, sh, sp, step)
        })
    };
    assert_eq!(unsafe { read_str(small_rendered) }, Some("[[1], [1]]"));

    // Build depth-16 binary DAG (2^16 leaves, past the 64 KiB cap).
    let mut cur_r = r_leaf;
    for _ in 0..16 {
        let next = w.alloc_array_val(2, unk_ty);
        let r_next = w.push_root(next);
        let next_val = w.get_root(r_next);
        let cur_val = w.get_root(cur_r);
        unsafe {
            array_push(&mut w, next_val, cur_val);
            let next_val = w.get_root(r_next);
            let cur_val = w.get_root(cur_r);
            array_push(&mut w, next_val, cur_val);
        }
        cur_r = r_next;
    }
    let (dh, dp) = value_to_parts(w.get_root(cur_r));
    let dag_rendered = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_value_to_string_start(w, dh, dp, step)
        })
    };
    assert!(!w.has_exception());
    let dag_str = unsafe { read_str(dag_rendered) }.expect("DAG renders to string");
    assert!(
        dag_str.contains("<...>"),
        "exponential DAG must hit 64 KiB cap: {dag_str}"
    );
    w.pop_roots_to(0);
}

fn materialize_mini_program(
    program: &StaticProgramMetadata,
    fn_ptrs: &[*const u8],
) -> (Vec<Option<ThinPtr<ClassObject>>>, Vec<*const TypeObject>) {
    let bytes = borsh::to_vec(program).expect("borsh serialize StaticProgramMetadata");
    let mut class_slots: Vec<Option<ThinPtr<ClassObject>>> = vec![None; program.classes.len()];
    let mut type_slots: Vec<*const TypeObject> = vec![ptr::null(); program.types.len()];
    let mut func_slots: Vec<*const RawFunctionObject> = vec![ptr::null(); program.functions.len()];
    let mut class_sym_values: Vec<*const u8> = vec![ptr::null(); program.classes.len()];
    let class_sym_ptrs: Vec<*mut *const u8> =
        class_sym_values.iter_mut().map(ptr::from_mut).collect();

    let tables = StaticRuntimeTables {
        classes_ptr: AbiMutPtr::new(class_slots.as_mut_ptr().cast()),
        class_count: class_slots.len() as u64,
        enums_ptr: AbiMutPtr::new(ptr::null_mut()),
        enum_count: 0,
        variants_ptr: AbiMutPtr::new(ptr::null_mut()),
        variant_count: 0,
        interfaces_ptr: AbiMutPtr::new(ptr::null_mut()),
        interface_count: 0,
        types_ptr: AbiMutPtr::new(type_slots.as_mut_ptr().cast()),
        type_count: type_slots.len() as u64,
        funcs_ptr: AbiMutPtr::new(func_slots.as_mut_ptr().cast()),
        func_count: func_slots.len() as u64,
        strings_ptr: AbiMutPtr::new(ptr::null_mut()),
        string_count: 0,
        export_type_patches_ptr: AbiPtr::new(ptr::null()),
        export_type_patch_count: 0,
        class_symbol_slots_ptr: AbiPtr::new(class_sym_ptrs.as_ptr().cast()),
        enum_symbol_slots_ptr: AbiPtr::new(ptr::null()),
    };
    unsafe {
        baml_rt_init_static_metadata(
            ptr::null_mut(),
            bytes.as_ptr(),
            bytes.len(),
            fn_ptrs.as_ptr(),
            fn_ptrs.len(),
            &raw const tables,
        );
    }
    (class_slots, type_slots)
}

#[test]
fn nb34_and_nb57_hooked_map_set_single_lookup_and_bounded_mutation_retry() {
    static HASH_CALLS: AtomicUsize = AtomicUsize::new(0);
    static EQ_CALLS: AtomicUsize = AtomicUsize::new(0);
    static MUTATE_TARGET_ROOT: AtomicUsize = AtomicUsize::new(usize::MAX);
    static MUTATE_COUNTER: AtomicUsize = AtomicUsize::new(0);
    static MUTATE_SAME_HASH: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn counting_hash(
        _worker: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        HASH_CALLS.fetch_add(1, Ordering::SeqCst);
        unsafe { *out = Value::int(777) };
    }

    unsafe extern "C" fn counting_eq(
        worker_raw: *mut c_void,
        args: *const Value,
        argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        assert_eq!(argc, 2);
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        // Swapped out so that the insertion of a `HookKey` below does not mutate again.
        let map_root_idx = MUTATE_TARGET_ROOT.swap(usize::MAX, Ordering::SeqCst);
        if map_root_idx != usize::MAX {
            let n = MUTATE_COUNTER.fetch_add(1, Ordering::SeqCst);
            let val = Value::int(i64::try_from(n).unwrap_or(0));
            if MUTATE_SAME_HASH.load(Ordering::SeqCst) {
                let recv = NonNull::new(value_as_raw_ptr(unsafe { *args })).expect("receiver");
                let recv = unsafe { ThinPtr::<InstanceObject>::from_addr(recv.cast()) };
                let class = unsafe { *recv.as_ref().class() };
                let k = unsafe { w.alloc_instance_val(class) };
                let id = Value::int(1000 + i64::try_from(n).unwrap_or(0));
                unsafe {
                    w.heap()
                        .store_slot(w.no_gc(), &*instance_slots_ptr(value_as_raw_ptr(k)), id);
                };
                let (mh, mp) = value_to_parts(w.get_root(map_root_idx));
                let (kh, kp) = value_to_parts(k);
                let (vh, vp) = value_to_parts(val);
                unsafe {
                    drive_resumable_test(w, |w, step| {
                        baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
                    })
                };
            } else {
                let k = w.alloc_string_val(&format!("bump_{n}"));
                let cur_map = w.get_root(map_root_idx);
                unsafe { map_set(w, cur_map, k, val) };
            }
            EQ_CALLS.store(n + 1, Ordering::SeqCst);
            MUTATE_TARGET_ROOT.store(map_root_idx, Ordering::SeqCst);
        } else {
            EQ_CALLS.fetch_add(1, Ordering::SeqCst);
        }
        let slice = unsafe { std::slice::from_raw_parts(args, 2) };
        let a = unsafe { (*instance_slots_ptr(value_as_raw_ptr(slice[0]))).get_relaxed() };
        let b = unsafe { (*instance_slots_ptr(value_as_raw_ptr(slice[1]))).get_relaxed() };
        unsafe { *out = Value::boolean(a.as_int() == b.as_int()) };
    }

    unsafe extern "C" fn dummy_hasher_new(
        _worker: *mut OSWorker,
        _argv: *const Value,
        out: *mut Value,
    ) {
        unsafe { *out = Value::int(1) };
    }

    unsafe extern "C" fn dummy_hasher_finish(
        _worker: *mut OSWorker,
        _argv: *const Value,
        out: *mut Value,
    ) {
        unsafe { *out = Value::int(777) };
    }

    let fn_ptrs = [
        (counting_hash as *const ()).cast::<u8>(),
        (counting_eq as *const ()).cast::<u8>(),
        (dummy_hasher_new as *const ()).cast::<u8>(),
        (dummy_hasher_finish as *const ()).cast::<u8>(),
    ];
    let desc = StaticProgramMetadata {
        packages: vec![StaticPackageDesc {
            kind: StaticPackageKind::Ordinary,
            name: "map_hook_test".to_owned(),
            version: "0.0.0".to_owned(),
            ..Default::default()
        }],
        root_package_idx: 0,
        types: vec![TypeDesc::Int],
        functions: vec![
            StaticFuncDesc {
                pkg_idx: 0,
                name: "Key.$hook.hash".to_owned(),
                entry_fn_ptr_idx: 0,
                ..Default::default()
            },
            StaticFuncDesc {
                pkg_idx: 0,
                name: "Key.$hook.eq".to_owned(),
                entry_fn_ptr_idx: 1,
                ..Default::default()
            },
            StaticFuncDesc {
                pkg_idx: 0,
                name: "DefaultHasher.new".to_owned(),
                entry_fn_ptr_idx: 2,
                ..Default::default()
            },
            StaticFuncDesc {
                pkg_idx: 0,
                name: "DefaultHasher._finish".to_owned(),
                entry_fn_ptr_idx: 3,
                ..Default::default()
            },
        ],
        classes: vec![
            StaticClassDesc {
                pkg_idx: 0,
                name: "HookKey".to_owned(),
                type_tag: 500,
                fields: vec![StaticFieldDesc {
                    name: "id".to_owned(),
                    ty_idx: 0,
                    ..Default::default()
                }],
                methods: vec![
                    (CLASS_HOOK_HASH.to_owned(), 0),
                    (CLASS_HOOK_EQ.to_owned(), 1),
                ],
                ..Default::default()
            },
            StaticClassDesc {
                pkg_idx: 0,
                name: "DefaultHasher".to_owned(),
                type_tag: 502,
                is_rust: true,
                methods: vec![
                    ("$hasher.new".to_owned(), 2),
                    ("$hasher._finish".to_owned(), 3),
                ],
                ..Default::default()
            },
        ],
        enums: vec![],
        type_aliases: vec![],
        interfaces: vec![],
        globals: vec![],
        strings: vec![],
        well_known: StaticWellKnown::default(),
    };
    let (classes, _) = materialize_mini_program(&desc, &fn_ptrs);
    let key_cls = classes[0].expect("HookKey class");
    let hasher_cls = classes[1].expect("DefaultHasher class");

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);
    w.runtime()
        .set_well_known_class(WellKnownClass::DefaultHasher, Some(hasher_cls));
    let unk_ty = w.sentinels().unknown_type;
    let m = w.alloc_map_val(4, unk_ty, unk_ty);
    let r_map = w.push_root(m);

    let make_key = |w: &mut OSWorker, id: i64| -> Value {
        let inst = unsafe { w.alloc_instance_val(key_cls) };
        unsafe {
            w.heap().store_slot(
                w.no_gc(),
                &*instance_slots_ptr(value_as_raw_ptr(inst)),
                Value::int(id),
            );
        }
        inst
    };

    MUTATE_TARGET_ROOT.store(usize::MAX, Ordering::SeqCst);
    let k1 = make_key(&mut w, 1);
    let r_k1 = w.push_root(k1);
    let (mh, mp) = value_to_parts(w.get_root(r_map));
    let (kh, kp) = value_to_parts(w.get_root(r_k1));
    let (vh, vp) = value_to_parts(Value::int(10));
    let prev0 = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
        })
    };
    assert!(!w.has_exception());
    assert!(prev0.is_null(), "first insert has no previous value");

    HASH_CALLS.store(0, Ordering::SeqCst);
    EQ_CALLS.store(0, Ordering::SeqCst);
    let k2 = make_key(&mut w, 1);
    let r_k2 = w.push_root(k2);
    let (mh, mp) = value_to_parts(w.get_root(r_map));
    let (kh, kp) = value_to_parts(w.get_root(r_k2));
    let (vh, vp) = value_to_parts(Value::int(20));
    let prev1 = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
        })
    };
    assert!(!w.has_exception());
    assert_eq!(
        prev1.as_int(),
        Some(10),
        "NB-34: map_set must return previous value"
    );
    assert_eq!(
        HASH_CALLS.load(Ordering::SeqCst),
        1,
        "NB-34: must hash key exactly once"
    );
    assert_eq!(
        EQ_CALLS.load(Ordering::SeqCst),
        1,
        "NB-34: must compare key exactly once"
    );

    EQ_CALLS.store(0, Ordering::SeqCst);
    MUTATE_TARGET_ROOT.store(r_map, Ordering::SeqCst);
    let (mh, mp) = value_to_parts(w.get_root(r_map));
    let (kh, kp) = value_to_parts(w.get_root(r_k2));
    let (vh, vp) = value_to_parts(Value::int(25));
    let prev2 = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
        })
    };
    assert!(!w.has_exception());
    assert_eq!(prev2.as_int(), Some(20));
    assert_eq!(EQ_CALLS.load(Ordering::SeqCst), 1);

    // NB-57: an `Equals` hook that keeps adding keys with the same hash must abort
    // cleanly after 64 retries.
    EQ_CALLS.store(0, Ordering::SeqCst);
    MUTATE_COUNTER.store(0, Ordering::SeqCst);
    MUTATE_SAME_HASH.store(true, Ordering::SeqCst);
    MUTATE_TARGET_ROOT.store(r_map, Ordering::SeqCst);
    let (mh, mp) = value_to_parts(w.get_root(r_map));
    let (kh, kp) = value_to_parts(w.get_root(r_k2));
    let (vh, vp) = value_to_parts(Value::int(30));
    let _ = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
        })
    };
    MUTATE_TARGET_ROOT.store(usize::MAX, Ordering::SeqCst);
    let (exc, _) = w
        .take_exception()
        .expect("NB-57: mutating Equals hook must throw bounded panic");
    assert!(exc.is_panic());
    let rendered = unsafe { format_value_to_string(&mut w, exc) }.unwrap_or_default();
    assert!(
        rendered.contains("Map mutated concurrently or recursively"),
        "unexpected NB-57 panic message: {rendered:?}"
    );
    assert_eq!(
        EQ_CALLS.load(Ordering::SeqCst),
        65,
        "NB-57: initial attempt + 64 retries = 65 eq calls"
    );

    let k = w.get_root(r_k1);
    let m = w.get_root(r_map);
    unsafe { map_set(&mut w, m, k, Value::int(99)) };
    assert!(w.take_exception().expect("sync map_set panic").0.is_panic());

    let k = w.get_root(r_k1);
    let v = Value::int(100);
    unsafe { baml_native_rt_map_set(w.as_mut(), r_map, &raw const k, &raw const v) };
    assert!(
        w.take_exception()
            .expect("baml_native_rt_map_set panic")
            .0
            .is_panic()
    );

    let (m, k) = (w.get_root(r_map), w.get_root(r_k1));
    assert!(!unsafe { map_has(&mut w, m, k) } && w.take_exception().is_some());
    let (m, k) = (w.get_root(r_map), w.get_root(r_k1));
    assert!(unsafe { map_get_or_null(&mut w, m, k) }.is_null() && w.take_exception().is_some());
    let (m, k) = (w.get_root(r_map), w.get_root(r_k1));
    assert!(unsafe { map_get(&mut w, m, k) }.is_null() && w.take_exception().is_some());
    let (m, k) = (w.get_root(r_map), w.get_root(r_k1));
    assert!(unsafe { map_remove(&mut w, m, k) }.is_null() && w.take_exception().is_some());

    // Rust's `Map::remove` says that it cannot compare the key, not that it is missing.
    let k = w.get_root(r_k1);
    let mut out = Value::NULL;
    let found = unsafe { baml_native_rt_map_remove(w.as_mut(), r_map, &raw const k, &raw mut out) };
    assert_eq!(found, 0);
    let (exc, _) = w.take_exception().expect("baml_native_rt_map_remove panic");
    let message = unsafe { format_value_to_string(&mut w, exc) }.unwrap_or_default();
    assert!(
        message.contains("Rust code cannot use a value of type `"),
        "got: {message:?}"
    );
    let (m, k) = (w.get_root(r_map), w.get_root(r_k1));
    assert!(
        unsafe { bex2_runtime::ops::map_get_or_insert(&mut w, m, k, Value::int(1)) }.is_null()
            && w.take_exception().is_some()
    );

    let cyc = w.alloc_array_val(1, unk_ty);
    let r_cyc = w.push_root(cyc);
    let c0 = w.get_root(r_cyc);
    unsafe { array_push(&mut w, c0, c0) };
    for r_bad in [r_k1, r_cyc] {
        w.throw_panic(bex2_abi::RtPanic::UserPanic("PRIOR_EXC"));
        let (m, k) = (w.get_root(r_map), w.get_root(r_bad));
        assert!(!unsafe { map_has(&mut w, m, k) });
        let (prior, _) = w.take_exception().expect("prior exception preserved");
        let prior_msg = unsafe { format_value_to_string(&mut w, prior) }.unwrap_or_default();
        assert!(prior_msg.contains("PRIOR_EXC"), "got: {prior_msg:?}");
    }

    let ri = w.alloc_rust_handle_cloneable(None, 42u64);
    let r_ri = w.push_root(ri);
    let field_hook = unsafe { w.alloc_instance_val(key_cls) };
    let r_fh = w.push_root(field_hook);
    unsafe {
        w.heap().store_slot(
            w.no_gc(),
            &*instance_slots_ptr(value_as_raw_ptr(w.get_root(r_fh))),
            w.get_root(r_ri),
        );
    }
    let fm = w.alloc_map_val(4, unk_ty, unk_ty);
    let r_fm = w.push_root(fm);
    let (mh, mp) = value_to_parts(w.get_root(r_fm));
    let (kh, kp) = value_to_parts(w.get_root(r_fh));
    let (vh, vp) = value_to_parts(Value::int(9));
    let _ = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            bex2_runtime::resumable::baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
        })
    };
    let fm_val = w.get_root(r_fm);
    let _ = unsafe { deep_copy(&mut w, fm_val) };
    assert!(
        !w.has_exception(),
        "handle hidden behind Hash hook must not fail deep_copy"
    );

    let hk = w.alloc_tuple_val(&[(unk_ty, w.get_root(r_k1)), (unk_ty, w.get_root(r_ri))]);
    let r_hk = w.push_root(hk);
    let hm = w.alloc_map_val(4, unk_ty, unk_ty);
    let r_hm = w.push_root(hm);
    let (mh, mp) = value_to_parts(w.get_root(r_hm));
    let (kh, kp) = value_to_parts(w.get_root(r_hk));
    let (vh, vp) = value_to_parts(Value::int(42));
    let _ = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            bex2_runtime::resumable::baml_rt_map_set_start(w, mh, mp, kh, kp, vh, vp, step)
        })
    };
    assert!(!w.has_exception());
    let hm_val = w.get_root(r_hm);
    let _ = unsafe { deep_copy(&mut w, hm_val) };
    assert!(
        w.take_exception()
            .expect("hooked+cloned key must throw in deep_copy")
            .0
            .is_panic()
    );

    w.pop_roots_to(0);
}

#[test]
fn nb52_cli_entry_runs_hooks_on_clean_bex_task() {
    static SAW_CLEAN_TASK_IN_TO_JSON: AtomicBool = AtomicBool::new(false);
    static SAW_CLEAN_TASK_IN_TO_STRING: AtomicBool = AtomicBool::new(false);
    static NB52_CLS: OnceLock<ThinPtr<ClassObject>> = OnceLock::new();

    unsafe extern "C" fn check_task_to_json(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        if !w.ext.current_task.is_null() && w.ext.rust_depth == 0 {
            SAW_CLEAN_TASK_IN_TO_JSON.store(true, Ordering::SeqCst);
        }
        let s = w.alloc_string_val("on-bex-task-ok");
        unsafe { *out = s };
    }

    unsafe extern "C" fn check_task_to_string(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        if !w.ext.current_task.is_null() && w.ext.rust_depth == 0 {
            SAW_CLEAN_TASK_IN_TO_STRING.store(true, Ordering::SeqCst);
        }
        let s = w.alloc_string_val("on-bex-task-exc");
        unsafe { *out = s };
    }

    unsafe extern "C" fn return_hooked_obj(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        let cls = *NB52_CLS.get().unwrap();
        let inst = unsafe { w.alloc_instance_val(cls) };
        unsafe { *out = inst };
    }

    unsafe extern "C" fn throw_hooked_obj(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        let cls = *NB52_CLS.get().unwrap();
        let inst = unsafe { w.alloc_instance_val(cls) };
        w.raise_exception(inst);
        unsafe { *out = Value::NULL };
    }

    let fn_ptrs = [
        (check_task_to_json as *const ()).cast::<u8>(),
        (check_task_to_string as *const ()).cast::<u8>(),
    ];
    let desc = StaticProgramMetadata {
        packages: vec![StaticPackageDesc {
            kind: StaticPackageKind::Ordinary,
            name: "nb52_test".to_owned(),
            version: "0.0.0".to_owned(),
            ..Default::default()
        }],
        root_package_idx: 0,
        types: vec![TypeDesc::Class {
            class: StaticHead::Class(0),
            type_args: vec![],
        }],
        functions: vec![
            StaticFuncDesc {
                pkg_idx: 0,
                name: "Susp.$hook.to_json".to_owned(),
                entry_fn_ptr_idx: 0,
                ..Default::default()
            },
            StaticFuncDesc {
                pkg_idx: 0,
                name: "Susp.$hook.to_string".to_owned(),
                entry_fn_ptr_idx: 1,
                ..Default::default()
            },
        ],
        classes: vec![StaticClassDesc {
            pkg_idx: 0,
            name: "Susp".to_owned(),
            type_tag: 501,
            methods: vec![
                (CLASS_HOOK_TO_JSON.to_owned(), 0),
                (CLASS_HOOK_TO_STRING.to_owned(), 1),
            ],
            ..Default::default()
        }],
        enums: vec![],
        type_aliases: vec![],
        interfaces: vec![],
        globals: vec![],
        strings: vec![],
        well_known: StaticWellKnown::default(),
    };
    let (classes, types) = materialize_mini_program(&desc, &fn_ptrs);
    let _ = NB52_CLS.set(classes[0].expect("Susp class"));
    let ty_slot = types[0];

    let fn_name = "main";
    let exported = [ExportedFunc {
        name_ptr: AbiPtr::new(fn_name.as_ptr()),
        name_len: fn_name.len() as u64,
        doc_ptr: AbiPtr::new(ptr::null()),
        doc_len: 0,
        params_ptr: AbiPtr::new(ptr::null()),
        param_count: 0,
        return_ty: AbiPtr::new(ty_slot),
        throws_ty: AbiPtr::new(ptr::null()),
        trampoline: AbiFn::new(return_hooked_obj),
    }];
    let export_table = ExportTable {
        version: EXPORT_TABLE_VERSION,
        _pad: 0,
        funcs_ptr: AbiPtr::new(exported.as_ptr()),
        func_count: exported.len() as u64,
        types_ptr: AbiPtr::new(ptr::null()),
        type_count: 0,
        globals_ptr: AbiPtr::new(ptr::null()),
        global_count: 0,
    };
    let targets = [PackTarget {
        subcommand_ptr: AbiPtr::new(ptr::null()),
        subcommand_len: 0,
        func_index: 0,
    }];
    let prog = "nb52-app";
    let dispatch = PackDispatch {
        mode: PACK_MODE_SINGLE,
        flags: 0,
        program_name_ptr: AbiPtr::new(prog.as_ptr()),
        program_name_len: prog.len() as u64,
        targets_ptr: AbiPtr::new(targets.as_ptr()),
        target_count: targets.len() as u64,
    };
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    let code = unsafe {
        run_packed_cli(
            &["nb52-app".to_owned()],
            &raw const export_table,
            &raw const dispatch,
            ptr::null(),
            ptr::null(),
            None,
            0,
            &mut out_buf,
            &mut err_buf,
        )
    };
    assert_eq!(code, 0, "stderr: {}", String::from_utf8_lossy(&err_buf));
    assert_eq!(
        String::from_utf8_lossy(&out_buf).trim(),
        "\"on-bex-task-ok\""
    );
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    assert!(SAW_CLEAN_TASK_IN_TO_JSON.load(Ordering::SeqCst));

    let exported_err = [ExportedFunc {
        name_ptr: AbiPtr::new(fn_name.as_ptr()),
        name_len: fn_name.len() as u64,
        doc_ptr: AbiPtr::new(ptr::null()),
        doc_len: 0,
        params_ptr: AbiPtr::new(ptr::null()),
        param_count: 0,
        return_ty: AbiPtr::new(ty_slot),
        throws_ty: AbiPtr::new(ptr::null()),
        trampoline: AbiFn::new(throw_hooked_obj),
    }];
    let export_table_err = ExportTable {
        version: EXPORT_TABLE_VERSION,
        _pad: 0,
        funcs_ptr: AbiPtr::new(exported_err.as_ptr()),
        func_count: exported_err.len() as u64,
        types_ptr: AbiPtr::new(ptr::null()),
        type_count: 0,
        globals_ptr: AbiPtr::new(ptr::null()),
        global_count: 0,
    };
    let mut out_buf2 = Vec::new();
    let mut err_buf2 = Vec::new();
    let code2 = unsafe {
        run_packed_cli(
            &["nb52-app".to_owned()],
            &raw const export_table_err,
            &raw const dispatch,
            ptr::null(),
            ptr::null(),
            None,
            0,
            &mut out_buf2,
            &mut err_buf2,
        )
    };
    assert_eq!(code2, 1);
    assert!(
        String::from_utf8_lossy(&err_buf2).contains("on-bex-task-exc"),
        "stderr: {}",
        String::from_utf8_lossy(&err_buf2)
    );
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    assert!(SAW_CLEAN_TASK_IN_TO_STRING.load(Ordering::SeqCst));
}

#[test]
fn wave4b_nb22_nb33_nb36_nb40_nb41_nb126_nb127_regression_suite() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 128 * 1024);

    assert_eq!(format_float(1.0), "1.0");
    assert_eq!(format_float(-0.0), "-0.0");
    assert_eq!(format_float(100.0), "100.0");
    assert_eq!(format_float(1e16), "10000000000000000.0");
    assert_eq!(format_float(-7.0), "-7.0");
    assert_eq!(format_float(0.5), "0.5");
    assert_eq!(format_float(f64::NAN), "NaN");
    assert_eq!(format_float(f64::INFINITY), "Infinity");
    assert_eq!(format_float(f64::NEG_INFINITY), "-Infinity");

    let str_val = w.alloc_string_val("hello");
    assert_eq!(
        unsafe { format_value_to_string(&mut w, str_val) }.as_deref(),
        Some("hello")
    );
    let str_ty = w.sentinels().string_type;
    let arr = w.alloc_array_val(1, str_ty);
    let r_arr = w.push_root(arr);
    let str_val2 = w.alloc_string_val("hello");
    let cur_arr = w.get_root(r_arr);
    let new_len = unsafe { array_push(&mut w, cur_arr, str_val2) };
    assert_eq!(new_len, 1);
    let cur_arr = w.get_root(r_arr);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, cur_arr) }.as_deref(),
        Some("[\"hello\"]")
    );
    let int_ty = w.sentinels().int_type;
    let tup1 = w.alloc_tuple_val(&[(int_ty, Value::int(7))]);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, tup1) }.as_deref(),
        Some("(7,)")
    );
    let bytes_val = w.alloc_bytes_val(&[10, 20, 30]);
    assert_eq!(
        unsafe { format_value_to_string(&mut w, bytes_val) }.as_deref(),
        Some("[10, 20, 30]")
    );
    let big_bytes = w.alloc_bytes_val(&vec![1u8; 300]);
    let big_bytes_str = unsafe { format_value_to_string(&mut w, big_bytes) }.unwrap();
    assert!(big_bytes_str.ends_with(", <...>]"));

    let check_cmp = |a: i128, b: i128, w: &mut OSWorker| {
        let va = w.alloc_bigint_i128_val(a);
        let ra = w.push_root(va);
        let vb = w.alloc_bigint_i128_val(b);
        let (ah, ap) = value_to_parts(w.get_root(ra));
        let (bh, bp) = value_to_parts(vb);
        let got = baml_rt_bigint_cmp(ah, ap, bh, bp);
        let expected = match a.cmp(&b) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        };
        assert_eq!(got, expected, "bigint_cmp({a}, {b})");
    };
    let boundaries = [
        i128::MIN,
        -1_000_000_000_000_000_000_000i128,
        i128::from(i64::MIN) - 1,
        i128::from(i64::MIN),
        -1,
        0,
        1,
        i128::from(i64::MAX),
        i128::from(i64::MAX) + 1,
        1_000_000_000_000_000_000_000i128,
        i128::MAX,
    ];
    for &a in &boundaries {
        for &b in &boundaries {
            check_cmp(a, b, &mut w);
        }
    }
    let big_shift = alloc_num_bigint(&mut w, &(num_bigint::BigInt::from(1) << 100usize));
    let r_shift = w.push_root(big_shift);
    let neg5 = w.alloc_bigint_i128_val(-5);
    let (lh, lp) = value_to_parts(neg5);
    let (rh, rp) = value_to_parts(w.get_root(r_shift));
    let mut out = Value::NULL;
    unsafe {
        baml_rt_bigint_binop(
            w.as_mut(),
            u32::from(BigintOp::Shr as u8),
            lh,
            lp,
            rh,
            rp,
            &raw mut out,
        );
    };
    assert!(w.take_exception().is_none());
    assert_eq!(unsafe { bigint_to_num(out) }, num_bigint::BigInt::from(-1));

    let one = w.alloc_bigint_i128_val(1);
    let (oh, op) = value_to_parts(one);
    unsafe { baml_rt_bigint_binop(w.as_mut(), 99, oh, op, oh, op, &raw mut out) };
    assert!(w.take_exception().is_some());

    let k_ty = w.sentinels().string_type;
    let v_ty = w.sentinels().int_type;
    let map_val = w.alloc_map_val(4, k_ty, v_ty);
    let r_m = w.push_root(map_val);
    for i in 0..12 {
        let key_val = w.alloc_string_val(&format!("k{i}"));
        let cur_m = w.get_root(r_m);
        unsafe { map_set(&mut w, cur_m, key_val, Value::int(i * 10)) };
    }
    let cur_m = w.get_root(r_m);
    let copied = unsafe { deep_copy(&mut w, cur_m) };
    let r_copied = w.push_root(copied);
    assert_eq!(unsafe { map_len(w.get_root(r_copied)) }, 12);
    let k_new = w.alloc_string_val("extra");
    let cur_copied = w.get_root(r_copied);
    unsafe { map_set(&mut w, cur_copied, k_new, Value::int(999)) };
    assert_eq!(unsafe { map_len(w.get_root(r_m)) }, 12);
    assert_eq!(unsafe { map_len(w.get_root(r_copied)) }, 13);

    let cur_m = w.get_root(r_m);
    let entry5 = unsafe { map_entry_at(&mut w, cur_m, 5) };
    assert_eq!(unsafe { value_layout(entry5) }, Some(ObjectLayout::Tuple));
    let slots = unsafe { tuple_data_ptr(value_as_raw_ptr(entry5)) };
    assert_eq!(unsafe { (*slots.add(0)).ty }, k_ty);
    assert_eq!(unsafe { (*slots.add(1)).ty }, v_ty);
    assert_eq!(unsafe { read_str((*slots.add(0)).value) }, Some("k5"));
    assert_eq!(unsafe { (*slots.add(1)).value.as_int() }, Some(50));

    let k2 = w.alloc_string_val("k2");
    let cur_m = w.get_root(r_m);
    unsafe { map_remove(&mut w, cur_m, k2) };
    let cur_m = w.get_root(r_m);
    let entry2 = unsafe { map_entry_at(&mut w, cur_m, 2) };
    let slots2 = unsafe { tuple_data_ptr(value_as_raw_ptr(entry2)) };
    assert_eq!(unsafe { read_str((*slots2.add(0)).value) }, Some("k3"));
    assert_eq!(unsafe { (*slots2.add(1)).value.as_int() }, Some(30));
    let cur_m = w.get_root(r_m);
    assert!(unsafe { map_entry_at(&mut w, cur_m, 99) }.is_null());
}

#[test]
fn nb40_no_direct_map_backing_access_outside_ops() {
    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read_dir bex2_runtime/src") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    let src_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let ops_rs = src_root.join("ops.rs");
    let mut files = Vec::new();
    collect_rs_files(&src_root, &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for file in files {
        if file == ops_rs {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("read source file");
        for (line_no, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("snapshot_map_backing")
                || code.contains("MapEntriesObject")
                || code.contains(".entries")
            {
                violations.push(format!(
                    "{}:{}: {}",
                    file.display(),
                    line_no + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "NB-40 violation — direct MapObject backing access outside ops.rs:\n{}",
        violations.join("\n")
    );
}

#[test]
fn wave4a_nb20_nb23_nb24_nb39_nb41_regression_suite() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);
    w.runtime()
        .set_well_known_class(WellKnownClass::JsonParseError, Some(m.parse_err_class));
    w.runtime().set_well_known_class(
        WellKnownClass::JsonSerializationError,
        Some(m.ser_err_class),
    );

    assert!(!unsafe { is_type(&mut w, Value::int(42), ptr::null()) });
    assert!(!unsafe { is_type(&mut w, Value::NULL, ptr::null()) });

    let int_ty = w.sentinels().int_type;
    let empty_ints = unsafe { array_filled(&mut w, 0, Value::int(0), int_ty) };
    let r_empty = w.push_root(empty_ints);
    let cur_empty = w.get_root(r_empty);
    assert!(unsafe { is_type(&mut w, cur_empty, m.ty_int_array) });
    assert!(!unsafe { is_type(&mut w, cur_empty, m.ty_custom_array) });

    for special in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let (vh, vp) = value_to_parts(Value::float(special));
        let jval = unsafe {
            drive_resumable_test(w.as_mut(), |w, step| {
                baml_rt_json_from_start(w, vh, vp, 0, 0, 0, step)
            })
        };
        assert!(!w.has_exception(), "json.from must preserve {special}");
        let (jh, jp) = value_to_parts(jval);
        let decoded = unsafe {
            drive_resumable_test(w.as_mut(), |w, step| {
                baml_rt_json_to_start(w, jh, jp, 0, m.ty_float, 0, step)
            })
        };
        assert!(!w.has_exception(), "json.to<float> must preserve {special}");
        let f = decoded.as_float().expect("float");
        if special.is_nan() {
            assert!(f.is_nan());
        } else {
            assert_eq!(f.to_bits(), special.to_bits());
        }
    }

    let (vh, vp) = value_to_parts(Value::int(1));
    for bad_spec in [None, Some(-1i64), Some(11i64)] {
        let bad_indent = match bad_spec {
            Some(n) => Value::int(n),
            None => w.alloc_string_val("abc"),
        };
        let (ih, ip) = value_to_parts(bad_indent);
        unsafe {
            drive_resumable_test(w.as_mut(), |w, step| {
                baml_rt_json_stringify_start(w, vh, vp, 0, ih, ip, 0, step)
            })
        };
        let (exc, _) = w.take_exception().expect("invalid indent must throw");
        let raw = value_as_raw_ptr(exc);
        let reason = unsafe { (*instance_slots_ptr(raw).add(2)).get_relaxed() };
        assert_eq!(unsafe { read_str(reason) }, Some("indent"));
    }
    let too_long = w.alloc_string_val("           ");
    let (ih, ip) = value_to_parts(too_long);
    unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_stringify_start(w, vh, vp, 0, ih, ip, 0, step)
        })
    };
    let (exc, _) = w.take_exception().expect("11-space indent must throw");
    let raw = value_as_raw_ptr(exc);
    let reason = unsafe { (*instance_slots_ptr(raw).add(2)).get_relaxed() };
    assert_eq!(unsafe { read_str(reason) }, Some("indent"));

    let arr = w.alloc_array_val(2, int_ty);
    let r_arr = w.push_root(arr);
    let cur = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur, Value::int(1)) };
    let cur = w.get_root(r_arr);
    unsafe { array_push(&mut w, cur, Value::int(2)) };
    let (ah, ap) = value_to_parts(w.get_root(r_arr));
    let (ih, ip) = value_to_parts(Value::int(2));
    let formatted = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_stringify_start(w, ah, ap, 0, ih, ip, 0, step)
        })
    };
    assert!(!w.has_exception());
    assert_eq!(unsafe { read_str(formatted) }, Some("[\n  1,\n  2\n]"));

    let overflow_json = w.alloc_string_val("1e400");
    let (oh, op) = value_to_parts(overflow_json);
    unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_json_parse_start(w, oh, op, 0, m.ty_float, step)
        })
    };
    let (exc_ovf, _) = w
        .take_exception()
        .expect("1e400 must throw ParseError, not decode as NaN");
    let ovf_raw = value_as_raw_ptr(exc_ovf);
    let ovf_inst =
        unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(ovf_raw.cast())) };
    assert_eq!(unsafe { *ovf_inst.as_ref().class() }, m.parse_err_class);
}

fn make_hooked_class(
    pkg: &str,
    name: &str,
    type_tag: u64,
    hook: &str,
    fn_ptr: *const u8,
) -> ThinPtr<ClassObject> {
    let desc = StaticProgramMetadata {
        packages: vec![StaticPackageDesc {
            kind: StaticPackageKind::Ordinary,
            name: pkg.to_owned(),
            version: "0.0.0".to_owned(),
            ..Default::default()
        }],
        root_package_idx: 0,
        types: vec![TypeDesc::Class {
            class: StaticHead::Class(0),
            type_args: vec![],
        }],
        functions: vec![StaticFuncDesc {
            pkg_idx: 0,
            name: format!("{name}.{hook}"),
            entry_fn_ptr_idx: 0,
            ..Default::default()
        }],
        classes: vec![StaticClassDesc {
            pkg_idx: 0,
            name: name.to_owned(),
            type_tag,
            methods: vec![(hook.to_owned(), 0)],
            ..Default::default()
        }],
        enums: vec![],
        type_aliases: vec![],
        interfaces: vec![],
        globals: vec![],
        strings: vec![],
        well_known: StaticWellKnown::default(),
    };
    materialize_mini_program(&desc, &[fn_ptr]).0[0].unwrap()
}

#[test]
fn future_identity_id_unified_across_runtime_and_scheduler() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);
    let f1 = w.alloc_future_val(0);
    let r_f1 = w.push_root(f1);
    let f2 = w.alloc_future_val(0);
    let r_f2 = w.push_root(f2);

    let v1 = w.get_root(r_f1);
    let _ = unsafe { hash_value(&mut w, v1) };
    let id1 = unsafe {
        bex2_scheduler::future_identity_id(
            bex2_scheduler::value_as_future(w.get_root(r_f1)).unwrap(),
        )
    };
    let id2 = unsafe {
        bex2_scheduler::future_identity_id(
            bex2_scheduler::value_as_future(w.get_root(r_f2)).unwrap(),
        )
    };
    assert!(id1 != 0 && id2 != 0 && id1 != id2);
    let (v1, v2) = (w.get_root(r_f1), w.get_root(r_f2));
    assert!(!unsafe { value_eq(&mut w, v1, v2) });
    let v1 = w.get_root(r_f1);
    assert!(unsafe { value_eq(&mut w, v1, v1) });
}

/// Every level holds the next one twice, so a walk without a memo never ends.
/// Most levels are past the recursion limit, and the driver collects as it goes.
#[test]
fn deep_shared_graph_hashes_once_per_container_across_collections() {
    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 256 * 1024);
    let mut w = OSWorker::new(Arc::clone(&runtime));
    let ty = w.sentinels().unknown_type;
    let bottom = w.alloc_array_val(1, ty);
    let r_bottom = w.push_root(bottom);
    unsafe { array_push(&mut w, bottom, Value::int(1)) };
    let bottom = w.get_root(r_bottom);
    let r_top = w.push_root(bottom);
    for _ in 0..6000 {
        let level = w.alloc_array_val(2, ty);
        let r_level = w.push_root(level);
        for _ in 0..2 {
            let (level, child) = (w.get_root(r_level), w.get_root(r_top));
            unsafe { array_push(&mut w, level, child) };
        }
        let level = w.get_root(r_level);
        w.set_root(r_top, level);
        w.pop_roots_to(r_level);
    }
    let top = w.get_root(r_top);
    let hash = unsafe { hash_value(&mut w, top) }.expect("acyclic");

    runtime.heap.set_stress_gc(true);
    let epoch = runtime.heap.gc_epoch();
    let top = w.get_root(r_top);
    assert_eq!(unsafe { hash_value(&mut w, top) }, Ok(hash));
    assert!(runtime.heap.gc_epoch() > epoch + 4, "the walk must collect");

    let (bottom, top) = (w.get_root(r_bottom), w.get_root(r_top));
    unsafe { array_push(&mut w, bottom, top) };
    let top = w.get_root(r_top);
    let err = unsafe { hash_value(&mut w, top) }.expect_err("cyclic");
    assert!(err.contains("cyclic array"), "{err}");
}

/// Every level holds the next one twice and the last one holds the first, so no
/// pair can be compared without assuming that a pair above it is equal.
#[test]
fn cyclic_shared_graphs_compare_once_per_pair() {
    let runtime = Runtime::with_initial_heap_size(1, StackMaps::empty(), ptr::null(), 256 * 1024);
    let mut w = OSWorker::new(Arc::clone(&runtime));
    let ty = w.sentinels().unknown_type;
    let [a, b, other] = [1, 1, 2].map(|leaf| {
        let bottom = w.alloc_array_val(2, ty);
        let r_bottom = w.push_root(bottom);
        unsafe { array_push(&mut w, bottom, Value::int(leaf)) };
        let bottom = w.get_root(r_bottom);
        let r_top = w.push_root(bottom);
        for _ in 0..2000 {
            let level = w.alloc_array_val(2, ty);
            let r_level = w.push_root(level);
            for _ in 0..2 {
                let (level, child) = (w.get_root(r_level), w.get_root(r_top));
                unsafe { array_push(&mut w, level, child) };
            }
            let level = w.get_root(r_level);
            w.set_root(r_top, level);
            w.pop_roots_to(r_level);
        }
        let (bottom, top) = (w.get_root(r_bottom), w.get_root(r_top));
        unsafe { array_push(&mut w, bottom, top) };
        r_top
    });
    for stress in [false, true] {
        runtime.heap.set_stress_gc(stress);
        let (va, vb) = (w.get_root(a), w.get_root(b));
        assert!(unsafe { value_eq(&mut w, va, vb) });
        let (va, vo) = (w.get_root(a), w.get_root(other));
        assert!(!unsafe { value_eq(&mut w, va, vo) });
    }
}

#[test]
fn deep_copy_rehashes_only_affected_composite_keys() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 128 * 1024);
    let (unk_ty, int_ty) = (w.sentinels().unknown_type, w.sentinels().int_type);

    let m = w.alloc_map_val(16, unk_ty, int_ty);
    let r_m = w.push_root(m);
    let ri = w.alloc_rust_handle_cloneable(None, 1u64);
    let r_ri = w.push_root(ri);
    let orig_keys: Vec<usize> = (0..12i64)
        .map(|i| {
            let k = w.alloc_tuple_val(&[(unk_ty, w.get_root(r_ri)), (int_ty, Value::int(i))]);
            let r_k = w.push_root(k);
            let (cm, ck) = (w.get_root(r_m), w.get_root(r_k));
            unsafe { map_set(&mut w, cm, ck, Value::int(i * 10)) };
            r_k
        })
        .collect();

    let dag0 = w.alloc_array_val(1, unk_ty);
    let r_dag = w.push_root(dag0);
    let d0 = w.get_root(r_dag);
    unsafe { array_push(&mut w, d0, Value::int(7)) };
    for _ in 0..20 {
        let n = w.alloc_array_val(2, unk_ty);
        let r_n = w.push_root(n);
        for _ in 0..2 {
            let (cn, cd) = (w.get_root(r_n), w.get_root(r_dag));
            unsafe { array_push(&mut w, cn, cd) };
        }
        let nv = w.get_root(r_n);
        w.set_root(r_dag, nv);
        w.pop_roots_to(r_n);
    }
    let dm = w.alloc_map_val(4, unk_ty, int_ty);
    let r_dag_map = w.push_root(dm);
    let (cdm, cdag) = (w.get_root(r_dag_map), w.get_root(r_dag));
    unsafe { map_set(&mut w, cdm, cdag, Value::int(1)) };

    let t0 = std::time::Instant::now();
    let triple = w.alloc_tuple_val(&[
        (unk_ty, w.get_root(r_m)),
        (unk_ty, w.get_root(r_ri)),
        (unk_ty, w.get_root(r_dag_map)),
    ]);
    let r_triple = w.push_root(triple);
    let tv = w.get_root(r_triple);
    let cp = unsafe { deep_copy(&mut w, tv) };
    let r_cp = w.push_root(cp);
    assert!(!w.has_exception() && t0.elapsed() < std::time::Duration::from_secs(2));

    let cp_raw = value_as_raw_ptr(w.get_root(r_cp));
    let (cm0, cri0) = unsafe {
        (
            (*tuple_data_ptr(cp_raw).add(0)).value,
            (*tuple_data_ptr(cp_raw).add(1)).value,
        )
    };
    let (r_cm, r_cri) = (w.push_root(cm0), w.push_root(cri0));
    for (idx, &r_ok) in orig_keys.iter().enumerate() {
        let i = i64::try_from(idx).unwrap();
        let pr = w.alloc_tuple_val(&[(unk_ty, w.get_root(r_cri)), (int_ty, Value::int(i))]);
        let r_pr = w.push_root(pr);
        let (cm, cpr) = (w.get_root(r_cm), w.get_root(r_pr));
        assert_eq!(
            unsafe { map_get_or_null(&mut w, cm, cpr) }.as_int(),
            Some(i * 10)
        );
        let (cm, cok) = (w.get_root(r_cm), w.get_root(r_ok));
        assert!(unsafe { map_get_or_null(&mut w, cm, cok) }.is_null());
        w.pop_roots_to(r_pr);
    }
}

#[test]
fn eq_driver_dag_memo_sync_4096_fallback_and_hook_map_len_mutation() {
    static MUTATE_MAP_ROOT: AtomicUsize = AtomicUsize::new(0);
    static MUTATED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn mutating_eq(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        if !MUTATED.swap(true, Ordering::SeqCst) {
            let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
            let r_map = MUTATE_MAP_ROOT.load(Ordering::SeqCst);
            let k = w.alloc_string_val("extra");
            let m = w.get_root(r_map);
            unsafe { map_set(w, m, k, Value::int(0)) };
        }
        if !out.is_null() {
            unsafe { *out = Value::boolean(true) };
        }
    }

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 256 * 1024);
    let (unk_ty, int_ty) = (w.sentinels().unknown_type, w.sentinels().int_type);

    let build_diamond = |w: &mut OSWorker, leaf_int: i64, depth: usize| -> usize {
        let leaf = w.alloc_array_val(1, unk_ty);
        let r_cur = w.push_root(leaf);
        let cur = w.get_root(r_cur);
        unsafe { array_push(w, cur, Value::int(leaf_int)) };
        for _ in 0..depth {
            let n = w.alloc_array_val(2, unk_ty);
            let r_n = w.push_root(n);
            let (cn, cc) = (w.get_root(r_n), w.get_root(r_cur));
            unsafe { array_push(w, cn, cc) };
            let (cn, cc) = (w.get_root(r_n), w.get_root(r_cur));
            unsafe { array_push(w, cn, cc) };
            let nv = w.get_root(r_n);
            w.set_root(r_cur, nv);
            w.pop_roots_to(r_n);
        }
        r_cur
    };
    let (r_a, r_b, r_c) = (
        build_diamond(&mut w, 42, 140),
        build_diamond(&mut w, 42, 140),
        build_diamond(&mut w, 99, 140),
    );
    let t0 = std::time::Instant::now();
    let (va, vb) = (w.get_root(r_a), w.get_root(r_b));
    assert!(unsafe { value_eq(&mut w, va, vb) });
    let (va, vc) = (w.get_root(r_a), w.get_root(r_c));
    assert!(!unsafe { value_eq(&mut w, va, vc) });
    assert!(t0.elapsed() < std::time::Duration::from_secs(2));

    let build_4096 = |w: &mut OSWorker| -> usize {
        let outer = w.alloc_array_val(4096, unk_ty);
        let r_outer = w.push_root(outer);
        for _ in 0..4096 {
            let inner = w.alloc_array_val(1, int_ty);
            let r_in = w.push_root(inner);
            let ci = w.get_root(r_in);
            unsafe { array_push(w, ci, Value::int(0)) };
            let (co, ci) = (w.get_root(r_outer), w.get_root(r_in));
            unsafe { array_push(w, co, ci) };
            w.pop_roots_to(r_in);
        }
        r_outer
    };
    let (r_x, r_y) = (build_4096(&mut w), build_4096(&mut w));
    let (vx, vy) = (w.get_root(r_x), w.get_root(r_y));
    assert!(unsafe { value_eq(&mut w, vx, vy) });
    let m = w.alloc_map_val(4, unk_ty, int_ty);
    let r_map = w.push_root(m);
    let (cm, vx) = (w.get_root(r_map), w.get_root(r_x));
    unsafe { map_set(&mut w, cm, vx, Value::int(77)) };
    assert!(!w.has_exception());
    let (cm, vy) = (w.get_root(r_map), w.get_root(r_y));
    assert_eq!(unsafe { map_get(&mut w, cm, vy) }.as_int(), Some(77));
    assert!(!w.has_exception());

    MUTATED.store(false, Ordering::SeqCst);
    let cls = make_hooked_class(
        "mut_eq",
        "M",
        512,
        CLASS_HOOK_EQ,
        (mutating_eq as *const ()).cast::<u8>(),
    );
    let hl = unsafe { w.alloc_instance_val(cls) };
    let r_hl = w.push_root(hl);
    let hr = unsafe { w.alloc_instance_val(cls) };
    let r_hr = w.push_root(hr);
    let ml = w.alloc_map_val(4, unk_ty, unk_ty);
    let r_ml = w.push_root(ml);
    let mr = w.alloc_map_val(4, unk_ty, unk_ty);
    let r_mr = w.push_root(mr);
    MUTATE_MAP_ROOT.store(r_mr, Ordering::SeqCst);
    for (rm, rh) in [(r_ml, r_hl), (r_mr, r_hr)] {
        let pair = w.alloc_array_val(2, unk_ty);
        let r_pair = w.push_root(pair);
        let (cp, ch) = (w.get_root(r_pair), w.get_root(rh));
        unsafe { array_push(&mut w, cp, ch) };
        let (cp, cm) = (w.get_root(r_pair), w.get_root(rm));
        unsafe { array_push(&mut w, cp, cm) };
        let k = w.alloc_string_val("k");
        let (cm, cp) = (w.get_root(rm), w.get_root(r_pair));
        unsafe { map_set(&mut w, cm, k, cp) };
        w.pop_roots_to(r_pair);
    }
    let (lh, lp) = value_to_parts(w.get_root(r_ml));
    let (rh, rp) = value_to_parts(w.get_root(r_mr));
    let eq_res = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            bex2_runtime::resumable::baml_rt_value_eq_start(w, lh, lp, rh, rp, step)
        })
    };
    assert_eq!(eq_res.as_boolean(), Some(false));

    let cell = w.alloc_cell_val(Value::NULL);
    let r_cell = w.push_root(cell);
    let cv = w.get_root(r_cell);
    unsafe {
        let cell_obj = &*value_as_raw_ptr(cv).cast::<bex2_heap_types::CellObject>();
        w.heap().store_slot(w.no_gc(), &cell_obj.value, cv);
    }
    assert!(!unsafe { value_eq(&mut w, cv, Value::int(1)) });

    let cv = w.get_root(r_cell);
    let left = w.alloc_cell_val(cv);
    let r_left = w.push_root(left);
    let cv = w.get_root(r_cell);
    let right = w.alloc_cell_val(cv);
    let left = w.get_root(r_left);
    assert!(unsafe { value_eq(&mut w, left, right) });
}

#[test]
fn format_container_node_and_output_byte_budgets_and_missing_key_to_string() {
    static HOOK_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn custom_to_string(
        worker_raw: *mut c_void,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
        let w = unsafe { &mut *worker_raw.cast::<OSWorker>() };
        let s = w.alloc_string_val("TAIL_HOOK");
        if !out.is_null() {
            unsafe { *out = s };
        }
    }

    HOOK_CALLS.store(0, Ordering::SeqCst);
    let tail_cls = make_hooked_class(
        "fmt_tail_hook",
        "Tail",
        509,
        CLASS_HOOK_TO_STRING,
        (custom_to_string as *const ()).cast::<u8>(),
    );

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 128 * 1024);
    let unk_ty = w.sentinels().unknown_type;

    let arr = w.alloc_array_val(310, unk_ty);
    let r_arr = w.push_root(arr);
    for i in 0..300i64 {
        let ca = w.get_root(r_arr);
        unsafe { array_push(&mut w, ca, Value::int(i)) };
    }
    let tail = unsafe { w.alloc_instance_val(tail_cls) };
    let r_tail = w.push_root(tail);
    let (ca, ct) = (w.get_root(r_arr), w.get_root(r_tail));
    unsafe { array_push(&mut w, ca, ct) };
    let (ah, ap) = value_to_parts(w.get_root(r_arr));
    let rendered = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_value_to_string_start(w, ah, ap, step)
        })
    };
    let text = unsafe { read_str(rendered) }.expect("rendered string");
    assert_eq!(HOOK_CALLS.load(Ordering::SeqCst), 1);
    assert!(text.ends_with(", 299, TAIL_HOOK]") && !text.contains("<...>"));

    let big_str = w.alloc_string_val(&"a".repeat(16 * 1024));
    let r_big_str = w.push_root(big_str);
    let huge = w.alloc_array_val(65_536, unk_ty);
    let r_huge = w.push_root(huge);
    for _ in 0..65_536 {
        let (ch, cs) = (w.get_root(r_huge), w.get_root(r_big_str));
        unsafe { array_push(&mut w, ch, cs) };
    }
    let ch = w.get_root(r_huge);
    let bounded = unsafe { format_value_to_string(&mut w, ch) }.expect("bounded");
    assert!(bounded.len() <= 128 * 1024 && bounded.ends_with("<...>]"));

    let empty = w.alloc_map_val(4, unk_ty, unk_ty);
    let r_empty = w.push_root(empty);
    let (ce, ct) = (w.get_root(r_empty), w.get_root(r_tail));
    assert!(unsafe { map_get(&mut w, ce, ct) }.is_null());
    let (exc, _) = w.take_exception().expect("missing key ToString panic");
    let msg = unsafe { format_value_to_string(&mut w, exc) }.unwrap_or_default();
    assert!(
        msg.contains("ToString") && !msg.contains("Hash/Equals"),
        "got: {msg:?}"
    );

    // 4. A hook that follows a 256-byte buffer in an array still runs.
    HOOK_CALLS.store(0, Ordering::SeqCst);
    let b256 = w.alloc_bytes_val(&[0u8; 256]);
    let r_b256 = w.push_root(b256);
    let ba = w.alloc_array_val(2, unk_ty);
    let r_ba = w.push_root(ba);
    let (cba, cb) = (w.get_root(r_ba), w.get_root(r_b256));
    unsafe { array_push(&mut w, cba, cb) };
    let (cba, ct) = (w.get_root(r_ba), w.get_root(r_tail));
    unsafe { array_push(&mut w, cba, ct) };
    let (ah, ap) = value_to_parts(w.get_root(r_ba));
    let rendered = unsafe {
        drive_resumable_test(w.as_mut(), |w, step| {
            baml_rt_value_to_string_start(w, ah, ap, step)
        })
    };
    let text = unsafe { read_str(rendered) }.expect("rendered");
    assert_eq!(HOOK_CALLS.load(Ordering::SeqCst), 1);
    assert!(text.ends_with(", TAIL_HOOK]"));
}

#[test]
fn local_arrays_release_the_storage_they_outgrow() {
    const LEN: i64 = 20_000;
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 << 20);
    w.runtime().heap.set_stress_gc(false);
    let unk_ty = w.sentinels().unknown_type;
    let collections = w.runtime().heap.collections();
    let arr = w.alloc_array_val(0, unk_ty);
    let r_arr = w.push_root(arr);
    for i in 0..LEN {
        let cur = w.get_root(r_arr);
        assert_eq!(
            unsafe { array_push_local(&mut w, cur, Value::int(i)) },
            i + 1
        );
    }
    let cur = w.get_root(r_arr);
    for i in 0..LEN {
        assert_eq!(unsafe { array_get(&mut w, cur, i) }.as_int(), Some(i));
    }
    let capacity = 32_768;
    let live = w.runtime().heap.large_object_live_bytes();
    assert!(
        (capacity * 16..capacity * 16 + 4096).contains(&live),
        "only the storage in use is live, got {live} bytes"
    );

    let m = meta();
    let holder = unsafe { w.alloc_instance_val(m.node_class) };
    let r_holder = w.push_root(holder);
    let small = w.alloc_array_val(2, unk_ty);
    let fields = unsafe { instance_slots_ptr(value_as_raw_ptr(w.get_root(r_holder))) };
    unsafe {
        let no_gc = w.no_gc();
        w.heap().store_slot(no_gc, &*fields, w.get_root(r_arr));
        w.heap().store_slot(no_gc, &*fields.add(1), small);
    }
    let holder = w.get_root(r_holder);
    let cur = w.get_root(r_arr);
    unsafe { array_release_fields(&mut w, holder) };
    assert_eq!(w.runtime().heap.large_object_live_bytes(), 0);
    assert_eq!(
        w.runtime().heap.collections(),
        collections,
        "a collection ran, so the early releases were not what freed the storage"
    );
    assert_eq!(unsafe { array_len(cur) }, 0);
    unsafe { array_release_fields(&mut w, Value::int(3)) };
    unsafe { array_release_local(&mut w, cur) };
    assert_eq!(unsafe { array_len(cur) }, 0);
    assert_eq!(
        unsafe { array_push_local(&mut w, cur, Value::int(7)) },
        1,
        "a released array is empty, not broken"
    );
}

#[test]
fn string_slice_finds_character_bounds_in_non_ascii_text() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 16 * 1024);
    let text = "a\u{e9}\u{4e2d}\u{1f600}z".repeat(30);
    let chars: Vec<char> = text.chars().collect();
    let val = w.alloc_string_val(&text);
    w.push_root(val);
    for start in [0, 1, 31, 32, 33, 64, 97, 149, 150] {
        for end in [0, 1, 32, 65, 149, 150, 9999] {
            let cur = w.get_root(0);
            let got = unsafe {
                string_slice(
                    &mut w,
                    cur,
                    i64::try_from(start).unwrap(),
                    i64::try_from(end).unwrap(),
                )
            };
            let end = end.min(chars.len()).max(start);
            let want: String = chars[start..end].iter().collect();
            assert_eq!(unsafe { read_str(got) }, Some(want.as_str()));
            assert_eq!(
                unsafe { string_len(got) },
                i64::try_from(end - start).unwrap()
            );
        }
    }
    w.pop_roots_to(0);
}

#[test]
fn callable_realized_ty_covers_all_callable_kinds() {
    use baml_type::{FunctionParamMode, Name, RealizedFunctionParamTy, RealizedTy, TyTemplate};
    use bex2_abi::{
        StaticClassDesc, StaticFieldDesc, StaticFuncDesc, StaticPackageDesc, StaticPackageKind,
        StaticParamDesc, StaticProgramMetadata, StaticWellKnown, TAG_OBJ_FUNCTION, TAG_OBJ_TYPE,
    };
    use bex2_heap_types::{CalleeLayout, EntryPoint, Object, ThinArc, TypeHead};
    use bex2_runtime::{
        materialize_static_metadata,
        reflect::{callable_realized_ty, value_concrete_ty},
    };

    unsafe extern "C" fn dummy_trampoline(
        _w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _tas: *const Value,
        _ntas: usize,
    ) {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
    }

    // Types:
    // 0: Int, 1: String, 2: Bool, 3: Float, 4: Never, 5: TypeArgRef(0), 6: TypeArgRef(1),
    // 7: Array(TypeArgRef(0)), 8: Class(Box, [TypeArgRef(0)]), 9: Class(Box, [TypeArgRef(1)])
    let desc = StaticProgramMetadata {
        root_package_idx: 0,
        packages: vec![StaticPackageDesc {
            kind: StaticPackageKind::Ordinary,
            name: "test".to_owned(),
            version: "0.0.0".to_owned(),
            edges: Vec::new(),
            surface: None,
        }],
        classes: vec![StaticClassDesc {
            pkg_idx: 0,
            name: "Box".to_owned(),
            namespace_path: None,
            docstring: None,
            type_tag: 0x3000,
            type_args: 1,
            is_rust: false,
            is_panic: false,
            fields: vec![StaticFieldDesc {
                name: "value".to_owned(),
                alias: None,
                docstring: None,
                json_rename: None,
                skip: false,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                ty_idx: 5,
                tags: Vec::new(),
            }],
            methods: Vec::new(),
            cleanup: None,
            tags: Vec::new(),
        }],
        enums: Vec::new(),
        interfaces: Vec::new(),
        type_aliases: Vec::new(),
        types: vec![
            TypeDesc::Int,
            TypeDesc::String,
            TypeDesc::Bool,
            TypeDesc::Float,
            TypeDesc::Never,
            TypeDesc::TypeArgRef(0),
            TypeDesc::TypeArgRef(1),
            TypeDesc::Array(ImageTypeId(5)),
            TypeDesc::Class {
                class: StaticHead::Class(0),
                type_args: vec![ImageTypeId(5)],
            },
            TypeDesc::Class {
                class: StaticHead::Class(0),
                type_args: vec![ImageTypeId(6)],
            },
        ],
        functions: vec![
            // 0: Raw concrete fn(x: int, opt?: string) -> bool throws float
            StaticFuncDesc {
                pkg_idx: 0,
                name: "plain".to_owned(),
                entry_fn_ptr_idx: 0,
                params: vec![
                    StaticParamDesc {
                        name: "x".to_owned(),
                        is_kwarg: false,
                        ty_idx: 0,
                    },
                    StaticParamDesc {
                        name: "opt".to_owned(),
                        is_kwarg: true,
                        ty_idx: 1,
                    },
                ],
                ret_ty_idx: Some(2),
                throws_ty_idx: Some(3),
                ..StaticFuncDesc::default()
            },
            // 1: Generic fn<T, U>(a: T, b: U) -> T[] throws U
            StaticFuncDesc {
                pkg_idx: 0,
                name: "pair".to_owned(),
                entry_fn_ptr_idx: 0,
                type_arg_count: 2,
                params: vec![
                    StaticParamDesc {
                        name: "a".to_owned(),
                        is_kwarg: false,
                        ty_idx: 5,
                    },
                    StaticParamDesc {
                        name: "b".to_owned(),
                        is_kwarg: false,
                        ty_idx: 6,
                    },
                ],
                ret_ty_idx: Some(7),
                throws_ty_idx: Some(6),
                ..StaticFuncDesc::default()
            },
            // 2: Generic lambda<T>(v: T) -> T throws never (1 capture)
            StaticFuncDesc {
                pkg_idx: 0,
                name: "lam".to_owned(),
                entry_fn_ptr_idx: 0,
                type_arg_count: 1,
                capture_count: 1,
                params: vec![StaticParamDesc {
                    name: "v".to_owned(),
                    is_kwarg: false,
                    ty_idx: 5,
                }],
                ret_ty_idx: Some(5),
                throws_ty_idx: Some(4),
                ..StaticFuncDesc::default()
            },
            // 3: Generic class method Box<T>.map<U>(self: Box<T>, u: U) -> Box<U> throws never
            StaticFuncDesc {
                pkg_idx: 0,
                name: "Box.map".to_owned(),
                entry_fn_ptr_idx: 0,
                type_arg_count: 2,
                params: vec![
                    StaticParamDesc {
                        name: "self".to_owned(),
                        is_kwarg: false,
                        ty_idx: 8,
                    },
                    StaticParamDesc {
                        name: "u".to_owned(),
                        is_kwarg: false,
                        ty_idx: 6,
                    },
                ],
                ret_ty_idx: Some(9),
                throws_ty_idx: Some(4),
                ..StaticFuncDesc::default()
            },
        ],
        globals: Vec::new(),
        strings: Vec::new(),
        well_known: StaticWellKnown::default(),
    };

    let fn_ptr = (dummy_trampoline as *const ()).cast::<u8>();
    let meta_bytes = borsh::to_vec(&desc).unwrap();
    let mut class_slots: Vec<Option<ThinPtr<ClassObject>>> = vec![None; desc.classes.len()];
    let mut type_slots: Vec<*const TypeObject> = vec![ptr::null(); desc.types.len()];
    let mut func_slots: Vec<*const RawFunctionObject> = vec![ptr::null(); desc.functions.len()];
    let tables = StaticRuntimeTables {
        classes_ptr: AbiMutPtr::new(class_slots.as_mut_ptr().cast()),
        class_count: class_slots.len() as u64,
        enums_ptr: AbiMutPtr::new(ptr::null_mut()),
        enum_count: 0,
        variants_ptr: AbiMutPtr::new(ptr::null_mut()),
        variant_count: 0,
        interfaces_ptr: AbiMutPtr::new(ptr::null_mut()),
        interface_count: 0,
        types_ptr: AbiMutPtr::new(type_slots.as_mut_ptr().cast()),
        type_count: type_slots.len() as u64,
        funcs_ptr: AbiMutPtr::new(func_slots.as_mut_ptr().cast()),
        func_count: func_slots.len() as u64,
        strings_ptr: AbiMutPtr::new(ptr::null_mut()),
        string_count: 0,
        export_type_patches_ptr: AbiPtr::new(ptr::null()),
        export_type_patch_count: 0,
        class_symbol_slots_ptr: AbiPtr::new(ptr::null()),
        enum_symbol_slots_ptr: AbiPtr::new(ptr::null()),
    };
    let _prog = unsafe { materialize_static_metadata(&meta_bytes, &[fn_ptr], &tables) };

    let raw_fn_at = |i: usize| -> ThinPtr<bex2_heap_types::RawFunctionObject> {
        let p = func_slots[i];
        unsafe { ThinPtr::from_addr(NonNull::new(p.cast_mut().cast()).unwrap()) }
    };
    let box_cls: ThinPtr<ClassObject> = class_slots[0].unwrap();
    let box_head = unsafe { TypeHead::new(*box_cls.as_ref().type_tag(), box_cls.cast::<Object>()) };
    let entry = unsafe { EntryPoint::from_ptr(NonNull::new(fn_ptr.cast_mut()).unwrap()) };

    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 128 * 1024);
    let int_ty = w.sentinels().int_type;
    let str_ty = w.sentinels().string_type;
    let bool_ty = w.sentinels().bool_type;
    let float_ty = w.sentinels().float_type;
    let unk_ty = w.sentinels().unknown_type;

    // 1. RawFunction
    let raw_val = unsafe { Value::object(TAG_OBJ_FUNCTION, raw_fn_at(0).cast::<Object>()) };
    let expected_raw = RealizedTy::Function {
        params: Box::new([
            RealizedFunctionParamTy {
                name: Some(Name::new("x")),
                ty: RealizedTy::Int,
                mode: FunctionParamMode::Required,
            },
            RealizedFunctionParamTy {
                name: Some(Name::new("opt")),
                ty: RealizedTy::String,
                mode: FunctionParamMode::Optional,
            },
        ]),
        ret: Box::new(RealizedTy::Bool),
        throws: Box::new(RealizedTy::Float),
    };
    assert_eq!(
        callable_realized_ty(&w, raw_val),
        Some(expected_raw.clone())
    );
    assert_eq!(value_concrete_ty(&w, raw_val), Some(expected_raw));

    // 2. RealizedFunction (fully specialized vs partially specialized)
    let bound2_layout = CalleeLayout::new([2, 0, 1, 0, 0, 0]);
    let rf_full = unsafe {
        let p = w.alloc_realized_function_with_entry(
            bound2_layout,
            entry,
            raw_fn_at(1),
            &[int_ty, str_ty],
        );
        Value::object(TAG_OBJ_FUNCTION, p.cast::<Object>())
    };
    assert_eq!(
        callable_realized_ty(&w, rf_full),
        Some(RealizedTy::Function {
            params: Box::new([
                RealizedFunctionParamTy {
                    name: Some(Name::new("a")),
                    ty: RealizedTy::Int,
                    mode: FunctionParamMode::Required,
                },
                RealizedFunctionParamTy {
                    name: Some(Name::new("b")),
                    ty: RealizedTy::String,
                    mode: FunctionParamMode::Required,
                },
            ]),
            ret: Box::new(RealizedTy::List(Box::new(RealizedTy::Int))),
            throws: Box::new(RealizedTy::String),
        })
    );

    let bound1_layout = CalleeLayout::new([1, 0, 1, 0, 0, 0]);
    let rf_partial = unsafe {
        let p = w.alloc_realized_function_with_entry(
            bound1_layout,
            entry,
            raw_fn_at(1),
            &[int_ty, unk_ty],
        );
        Value::object(TAG_OBJ_FUNCTION, p.cast::<Object>())
    };
    assert_eq!(
        callable_realized_ty(&w, rf_partial),
        None,
        "partially specialized RealizedFunction must not fabricate Unknown for unbound type args"
    );

    // 3. Closure (generic closure capturing T = String + synthetic_closure_fn_with_signature)
    let str_ty_val = unsafe { Value::object(TAG_OBJ_TYPE, str_ty.cast::<Object>()) };
    let clo_val = unsafe {
        w.alloc_closure_from_values(
            entry,
            Some(raw_fn_at(2)),
            bound1_layout,
            &[str_ty_val],
            &[Value::int(42)],
        )
    };
    assert_eq!(
        callable_realized_ty(&w, clo_val),
        Some(RealizedTy::Function {
            params: Box::new([RealizedFunctionParamTy {
                name: Some(Name::new("v")),
                ty: RealizedTy::String,
                mode: FunctionParamMode::Required,
            }]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        })
    );

    let synth_raw = w.runtime().synthetic_closure_fn_with_signature(
        0,
        1,
        &[("n".to_owned(), false, TyTemplate::Int)],
        TyTemplate::Bool,
        TyTemplate::String,
    );
    let synth_clo = unsafe {
        w.alloc_closure_from_values(
            entry,
            Some(synth_raw),
            CalleeLayout::EMPTY,
            &[],
            &[Value::int(1)],
        )
    };
    assert_eq!(
        callable_realized_ty(&w, synth_clo),
        Some(RealizedTy::Function {
            params: Box::new([RealizedFunctionParamTy {
                name: Some(Name::new("n")),
                ty: RealizedTy::Int,
                mode: FunctionParamMode::Required,
            }]),
            ret: Box::new(RealizedTy::Bool),
            throws: Box::new(RealizedTy::String),
        })
    );

    // 4. BoundMethod on generic Box<int>.map<bool>
    let int_ty_val = unsafe { Value::object(TAG_OBJ_TYPE, int_ty.cast::<Object>()) };
    let box_inst = unsafe {
        let inst = w.alloc_instance(box_cls, &[int_ty_val], &[Value::int(7)]);
        bex2_heap::instance_to_value(inst)
    };
    let bm_val = unsafe {
        w.alloc_bound_method_val(
            entry,
            raw_fn_at(3),
            bound2_layout,
            box_inst,
            &[int_ty, bool_ty],
        )
    };
    assert_eq!(
        callable_realized_ty(&w, bm_val),
        Some(RealizedTy::Function {
            params: Box::new([RealizedFunctionParamTy {
                name: Some(Name::new("u")),
                ty: RealizedTy::Bool,
                mode: FunctionParamMode::Required,
            }]),
            ret: Box::new(RealizedTy::Class(box_head, Box::new([RealizedTy::Bool]))),
            throws: Box::new(RealizedTy::Never),
        })
    );

    // 5. HostClosure
    let handle = ThinArc::new(());
    let hc_val = unsafe {
        let hc = w.alloc_host_closure(
            CalleeLayout::EMPTY,
            entry,
            handle,
            bool_ty,
            float_ty,
            &[int_ty, str_ty],
        );
        Value::object(TAG_OBJ_FUNCTION, hc.cast::<Object>())
    };
    assert_eq!(
        callable_realized_ty(&w, hc_val),
        Some(RealizedTy::Function {
            params: Box::new([
                RealizedFunctionParamTy {
                    name: None,
                    ty: RealizedTy::Int,
                    mode: FunctionParamMode::Required,
                },
                RealizedFunctionParamTy {
                    name: None,
                    ty: RealizedTy::String,
                    mode: FunctionParamMode::Required,
                },
            ]),
            ret: Box::new(RealizedTy::Bool),
            throws: Box::new(RealizedTy::Float),
        })
    );
}

#[test]
fn future_object_ty_populated_for_all_spawn_paths() {
    use baml_type::{RealizedTy, TyTemplate};
    use bex2_abi::{
        StaticClassDesc, StaticFieldDesc, StaticPackageDesc, StaticPackageKind,
        StaticProgramMetadata, StaticWellKnown, TAG_OBJ_FUNCTION, TAG_OBJ_TYPE,
    };
    use bex2_heap_types::{CalleeLayout, EntryPoint, FutureObject, Object, ThinArc};
    use bex2_runtime::reflect::{
        callable_future_ty_val, register_scheduler_future_ty_hook, value_concrete_ty,
    };

    unsafe extern "C" fn immediate_trampoline(
        _w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _tas: *const Value,
        _ntas: usize,
    ) {
        if !out.is_null() {
            unsafe { *out = Value::int(99) };
        }
    }

    register_scheduler_future_ty_hook();

    // Build two Plan classes:
    // 0: Plan<T, E> with 2 type args + 6 fields
    // 1: UntypedPlan with 0 type args + 6 fields (exercises fallback to Plan.body)
    let make_plan_fields = || {
        [
            "body",
            "semaphores",
            "cancel_tokens",
            "root",
            "os_thread",
            "name",
        ]
        .into_iter()
        .map(|n| StaticFieldDesc {
            name: n.to_owned(),
            alias: None,
            docstring: None,
            json_rename: None,
            skip: false,
            json_flatten: false,
            json_fallback: false,
            json_omit_null: false,
            ty_idx: 0,
            tags: Vec::new(),
        })
        .collect()
    };
    let desc = StaticProgramMetadata {
        root_package_idx: 0,
        packages: vec![StaticPackageDesc {
            kind: StaticPackageKind::Ordinary,
            name: "test".to_owned(),
            version: "0.0.0".to_owned(),
            edges: Vec::new(),
            surface: None,
        }],
        classes: vec![
            StaticClassDesc {
                pkg_idx: 0,
                name: "Plan".to_owned(),
                namespace_path: None,
                docstring: None,
                type_tag: 0x3100,
                type_args: 2,
                is_rust: false,
                is_panic: false,
                fields: make_plan_fields(),
                methods: Vec::new(),
                cleanup: None,
                tags: Vec::new(),
            },
            StaticClassDesc {
                pkg_idx: 0,
                name: "UntypedPlan".to_owned(),
                namespace_path: None,
                docstring: None,
                type_tag: 0x3101,
                type_args: 0,
                is_rust: false,
                is_panic: false,
                fields: make_plan_fields(),
                methods: Vec::new(),
                cleanup: None,
                tags: Vec::new(),
            },
        ],
        enums: Vec::new(),
        interfaces: Vec::new(),
        type_aliases: Vec::new(),
        types: vec![TypeDesc::Unknown],
        functions: Vec::new(),
        globals: Vec::new(),
        strings: Vec::new(),
        well_known: StaticWellKnown::default(),
    };
    let (class_slots, _) = materialize_mini_program(&desc, &[]);
    let typed_plan_cls: ThinPtr<ClassObject> = class_slots[0].unwrap();
    let untyped_plan_cls: ThinPtr<ClassObject> = class_slots[1].unwrap();

    let rt = bex2_abi::Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = bex2_scheduler::Scheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut w = OSWorker::new(Arc::clone(&rt));

    let fn_ptr = (immediate_trampoline as *const ()).cast::<u8>();
    let entry = unsafe { EntryPoint::from_ptr(NonNull::new(fn_ptr.cast_mut()).unwrap()) };
    let int_ty = w.sentinels().int_type;
    let str_ty = w.sentinels().string_type;
    let bool_ty = w.sentinels().bool_type;
    let float_ty = w.sentinels().float_type;
    let int_ty_val = unsafe { Value::object(TAG_OBJ_TYPE, int_ty.cast::<Object>()) };
    let str_ty_val = unsafe { Value::object(TAG_OBJ_TYPE, str_ty.cast::<Object>()) };

    let assert_fut_ty =
        |w: &OSWorker,
         fut_val: Value,
         expected_ok: RealizedTy<bex2_heap_types::TypeHead>,
         expected_err: RealizedTy<bex2_heap_types::TypeHead>| {
            let fut_ptr = value_as_raw_ptr(fut_val).cast::<FutureObject>();
            let ty_ptr =
                unsafe { (*fut_ptr).ty }.expect("FutureObject.ty must be populated (not None)");
            let expected = RealizedTy::Future(Box::new(expected_ok), Box::new(expected_err));
            let actual = unsafe { ty_ptr.as_ref().ty.clone() };
            assert_eq!(actual, expected);
            assert_eq!(value_concrete_ty(w, fut_val), Some(expected));
        };

    // 1. Plain spawn with explicit TypeObject (baml_rt_spawn_closure_typed path)
    let raw_int_bool =
        rt.synthetic_closure_fn_with_signature(0, 0, &[], TyTemplate::Int, TyTemplate::Bool);
    let clo_int_bool = unsafe {
        w.alloc_closure_from_values(entry, Some(raw_int_bool), CalleeLayout::EMPTY, &[], &[])
    };
    let r_clo = w.push_root(clo_int_bool);
    let explicit_ty_ptr = w.alloc_type(
        None,
        RealizedTy::Future(Box::new(RealizedTy::String), Box::new(RealizedTy::Float)),
    );
    let explicit_ty_val = unsafe { Value::object(TAG_OBJ_TYPE, explicit_ty_ptr.cast::<Object>()) };
    let clo1 = w.get_root(r_clo);
    let fut1 = unsafe { sched.spawn_closure_direct(&mut w, clo1, explicit_ty_val) };
    assert_fut_ty(&w, fut1, RealizedTy::String, RealizedTy::Float);

    // 2. Untyped spawn_closure_direct(..., Value::NULL) synthesizes from Closure signature
    let clo2 = w.get_root(r_clo);
    let fut2 = unsafe { sched.spawn_closure_direct(&mut w, clo2, Value::NULL) };
    assert_fut_ty(&w, fut2, RealizedTy::Int, RealizedTy::Bool);

    // 3. Untyped spawn_closure_direct(..., Value::NULL) with generic Closure capturing T = String
    let raw_generic_clo = rt.synthetic_closure_fn_with_signature(
        1,
        0,
        &[],
        TyTemplate::TypeArgRef(0),
        TyTemplate::Never,
    );
    let clo_generic = unsafe {
        w.alloc_closure_from_values(
            entry,
            Some(raw_generic_clo),
            CalleeLayout::new([1, 0, 1, 0, 0, 0]),
            &[str_ty_val],
            &[],
        )
    };
    let fut3 = unsafe { sched.spawn_closure_direct(&mut w, clo_generic, Value::NULL) };
    assert_fut_ty(&w, fut3, RealizedTy::String, RealizedTy::Never);

    // 4. Untyped spawn_closure_direct(..., Value::NULL) with HostClosure
    let hc_val = unsafe {
        let hc = w.alloc_host_closure(
            CalleeLayout::EMPTY,
            entry,
            ThinArc::new(()),
            bool_ty,
            float_ty,
            &[],
        );
        Value::object(TAG_OBJ_FUNCTION, hc.cast::<Object>())
    };
    let fut4 = unsafe { sched.spawn_closure_direct(&mut w, hc_val, Value::NULL) };
    assert_fut_ty(&w, fut4, RealizedTy::Bool, RealizedTy::Float);

    // 5. Plan-bearing spawn with Plan<Int, String> type args
    let empty_arr = w.alloc_array_val(0, w.sentinels().unknown_type);
    let r_empty = w.push_root(empty_arr);
    let typed_plan = unsafe {
        let e = w.get_root(r_empty);
        let c = w.get_root(r_clo);
        let inst = w.alloc_instance(
            typed_plan_cls,
            &[int_ty_val, str_ty_val],
            &[c, e, e, Value::boolean(false), Value::NULL, Value::NULL],
        );
        bex2_heap::instance_to_value(inst)
    };
    let packed_typed: u64 = (0u64..6).fold(0u64, |acc, i| acc | ((2 + i) << (10 * i)));
    let fut5 = unsafe { sched.spawn_plan_direct(&mut w, typed_plan, packed_typed) };
    assert_fut_ty(&w, fut5, RealizedTy::Int, RealizedTy::String);

    // 6. Plan-bearing spawn without Plan type args falls back to Plan.body signature
    let untyped_plan = unsafe {
        let e = w.get_root(r_empty);
        let c = w.get_root(r_clo);
        let inst = w.alloc_instance(
            untyped_plan_cls,
            &[],
            &[c, e, e, Value::boolean(false), Value::NULL, Value::NULL],
        );
        bex2_heap::instance_to_value(inst)
    };
    let packed_untyped: u64 = (0u64..6).fold(0u64, |acc, i| acc | (i << (10 * i)));
    let fut6 = unsafe { sched.spawn_plan_direct(&mut w, untyped_plan, packed_untyped) };
    assert_fut_ty(&w, fut6, RealizedTy::Int, RealizedTy::Bool);

    // 7. spawn_call_typed (baml_native_rt_call_start path)
    let clo_val = w.get_root(r_clo);
    let call_ty_val = callable_future_ty_val(&mut w, clo_val);
    let fut7 = unsafe { sched.spawn_call_typed(&mut w, fn_ptr, &[], &[], call_ty_val) };
    assert_fut_ty(&w, fut7, RealizedTy::Int, RealizedTy::Bool);

    sched.detach();
}

#[test]
fn map_get_opt_and_try_remove_handle_structural_nested_map_keys() {
    let m = meta();
    let mut worker =
        OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let k1 = worker.alloc_map_val(0, thin_type(m.ty_int), thin_type(m.ty_int));
    let r_k1 = worker.push_root(k1);
    let k2 = worker.alloc_map_val(0, thin_type(m.ty_int), thin_type(m.ty_int));
    let r_k2 = worker.push_root(k2);
    let k_missing = worker.alloc_map_val(0, thin_type(m.ty_int), thin_type(m.ty_int));
    let r_km = worker.push_root(k_missing);
    unsafe {
        let mk1 = worker.get_root(r_k1);
        map_set(&mut worker, mk1, Value::int(1), Value::int(2));
        let mk2 = worker.get_root(r_k2);
        map_set(&mut worker, mk2, Value::int(1), Value::int(2));
        let mkm = worker.get_root(r_km);
        map_set(&mut worker, mkm, Value::int(1), Value::int(999));
    }

    let outer = worker.alloc_map_val(0, thin_type(m.ty_unknown), thin_type(m.ty_unknown));
    let r_outer = worker.push_root(outer);
    // Store `Value::NULL` under `k1` so we also verify absent vs present `null`.
    unsafe {
        let om = worker.get_root(r_outer);
        let key = worker.get_root(r_k1);
        map_set(&mut worker, om, key, Value::NULL);
    }
    assert!(worker.take_exception().is_none());

    // Look up with separately allocated equivalent map key `k2`: must find `Some(Value::NULL)`.
    let (om, k2_val) = (worker.get_root(r_outer), worker.get_root(r_k2));
    let found = unsafe { bex2_runtime::ops::map_get_opt(&mut worker, om, k2_val) }
        .expect("structural map key lookup must succeed");
    assert!(
        found.is_some_and(Value::is_null),
        "expected Some(null), got {found:?}"
    );
    // Absent structural map key must return `Ok(None)`.
    let (om, km_val) = (worker.get_root(r_outer), worker.get_root(r_km));
    let absent = unsafe { bex2_runtime::ops::map_get_opt(&mut worker, om, km_val) }
        .expect("absent structural map key lookup must succeed");
    assert!(absent.is_none());

    // Remove using separately allocated equivalent map key `k2`: must return `Some(Value::NULL)`.
    let (om, k2_val) = (worker.get_root(r_outer), worker.get_root(r_k2));
    let removed = unsafe { bex2_runtime::ops::map_try_remove(&mut worker, om, k2_val) }
        .expect("structural map key removal must succeed");
    assert!(removed.is_some_and(Value::is_null));
    // Second removal returns `Ok(None)`.
    let (om, k2_val) = (worker.get_root(r_outer), worker.get_root(r_k2));
    let removed_again = unsafe { bex2_runtime::ops::map_try_remove(&mut worker, om, k2_val) }
        .expect("second removal must succeed");
    assert!(removed_again.is_none());

    // Re-insert `k1 -> 42`, raise a pending exception, and verify fallback
    // rejects without falsely reporting `Some(NULL)` or clearing the exception.
    unsafe {
        let om = worker.get_root(r_outer);
        let key = worker.get_root(r_k1);
        map_set(&mut worker, om, key, Value::int(42));
    }
    worker.throw_panic(bex2_abi::RtPanic::UserPanic("preexisting"));
    let (om, k2_val) = (worker.get_root(r_outer), worker.get_root(r_k2));
    assert!(
        unsafe { bex2_runtime::ops::map_get_opt(&mut worker, om, k2_val) }.is_err(),
        "pending exception must prevent fallback lookup from reporting Some(NULL)"
    );
    assert!(
        worker.has_exception(),
        "pending exception must be preserved on worker"
    );
    let (om, k2_val) = (worker.get_root(r_outer), worker.get_root(r_k2));
    assert!(
        unsafe { bex2_runtime::ops::map_try_remove(&mut worker, om, k2_val) }.is_err(),
        "pending exception must prevent fallback removal from reporting Some(NULL)"
    );
    assert!(
        worker.has_exception(),
        "pending exception must be preserved on worker"
    );
    let _ = worker.take_exception();
    // Entry must still be intact after the aborted removal.
    let (om, k2_val) = (worker.get_root(r_outer), worker.get_root(r_k2));
    let still_there = unsafe { bex2_runtime::ops::map_get_opt(&mut worker, om, k2_val) }
        .expect("lookup after clearing exception must succeed");
    assert_eq!(still_there.and_then(Value::as_int), Some(42));
}

#[test]
fn resolve_virtual_field_slot_enforces_generic_param_bounds() {
    let m = meta();
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024);

    let with_marker_ty = unsafe { Value::object(TAG_OBJ_TYPE, thin_type(m.ty_with_marker).cast()) };
    let non_marker_ty = unsafe { Value::object(TAG_OBJ_TYPE, thin_type(m.ty_non_marker).cast()) };

    let ok_name = w.alloc_string_val("alpha");
    let r_ok_name = w.push_root(ok_name);
    let ok_box = unsafe {
        let name = w.get_root(r_ok_name);
        let inst = w.alloc_instance(m.bound_box_class, &[with_marker_ty], &[name, Value::int(7)]);
        bex2_heap::instance_to_value(inst)
    };
    let r_ok_box = w.push_root(ok_box);

    let bad_name = w.alloc_string_val("secret");
    let r_bad_name = w.push_root(bad_name);
    let bad_box = unsafe {
        let name = w.get_root(r_bad_name);
        let inst = w.alloc_instance(m.bound_box_class, &[non_marker_ty], &[name, Value::int(99)]);
        bex2_heap::instance_to_value(inst)
    };
    let r_bad_box = w.push_root(bad_box);

    // Conforming BoundBox<WithMarker>: resolves both non-generic `BoundedNamed`
    // (slot 1) and generic `BoundedContainer<T>` (slot 2).
    let cur_ok = w.get_root(r_ok_box);
    assert_eq!(
        unsafe { resolve_virtual_field_slot_index(&w, cur_ok, m.bounded_named_iface, 0) },
        Ok(1)
    );
    assert_eq!(
        unsafe { resolve_virtual_field_slot_index(&w, cur_ok, m.bounded_container_iface, 0) },
        Ok(2)
    );
    assert_eq!(
        unsafe {
            read_str(virtual_field_get(
                &mut w,
                cur_ok,
                Some(m.bounded_named_iface),
                ptr::null(),
                0,
                0,
            ))
        },
        Some("alpha")
    );
    let cur_ok = w.get_root(r_ok_box);
    assert_eq!(
        unsafe {
            virtual_field_get(
                &mut w,
                cur_ok,
                Some(m.bounded_container_iface),
                ptr::null(),
                0,
                0,
            )
            .as_int()
        },
        Some(7)
    );
    let updated = w.alloc_string_val("beta");
    let cur_ok = w.get_root(r_ok_box);
    unsafe {
        virtual_field_set(
            &mut w,
            cur_ok,
            Some(m.bounded_named_iface),
            ptr::null(),
            0,
            0,
            updated,
        );
    }
    assert!(w.take_exception().is_none());
    let cur_ok = w.get_root(r_ok_box);
    assert_eq!(
        unsafe {
            read_str(virtual_field_get(
                &mut w,
                cur_ok,
                Some(m.bounded_named_iface),
                ptr::null(),
                0,
                0,
            ))
        },
        Some("beta")
    );

    // Non-conforming BoundBox<NonMarker>: rejected on both non-generic and generic
    // bounded interfaces.
    let cur_bad = w.get_root(r_bad_box);
    assert_eq!(
        unsafe { resolve_virtual_field_slot_index(&w, cur_bad, m.bounded_named_iface, 0) },
        Err("not_implementing")
    );
    assert_eq!(
        unsafe { resolve_virtual_field_slot_index(&w, cur_bad, m.bounded_container_iface, 0) },
        Err("not_implementing")
    );

    // BAML virtual_field_get / virtual_field_set also reject non-conforming receivers.
    let _ = unsafe {
        virtual_field_get(
            &mut w,
            cur_bad,
            Some(m.bounded_named_iface),
            ptr::null(),
            0,
            0,
        )
    };
    assert!(
        w.take_exception().is_some(),
        "virtual_field_get must reject non-conforming receiver"
    );

    let hacked = w.alloc_string_val("mutated");
    let cur_bad = w.get_root(r_bad_box);
    unsafe {
        virtual_field_set(
            &mut w,
            cur_bad,
            Some(m.bounded_named_iface),
            ptr::null(),
            0,
            0,
            hacked,
        );
    }
    assert!(
        w.take_exception().is_some(),
        "virtual_field_set must reject non-conforming receiver"
    );

    // Verify slot 1 on BoundBox<NonMarker> was not mutated.
    let cur_bad = w.get_root(r_bad_box);
    let slot1 = unsafe { (*instance_slots_ptr(value_as_raw_ptr(cur_bad)).add(1)).get_relaxed() };
    assert_eq!(unsafe { read_str(slot1) }, Some("secret"));
}

/// Rust removes keys by the same equality that stored them, also
/// where comparing them takes the resumable driver: a map inside the key, or
/// more nested containers than one comparison step visits.
#[test]
fn rust_map_remove_finds_keys_that_need_the_resumable_driver() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 1 << 20);
    let unk = w.sentinels().unknown_type;
    let map_key = |w: &mut OSWorker| {
        let key = w.alloc_map_val(0, unk, unk);
        let r_key = w.push_root(key);
        unsafe { map_set(w, key, Value::int(1), Value::int(10)) };
        r_key
    };
    let wide_key = |w: &mut OSWorker| {
        let key = w.alloc_array_val(0, unk);
        let r_key = w.push_root(key);
        for _ in 0..5000 {
            let item = w.alloc_array_val(0, unk);
            unsafe { array_push(w, w.get_root(r_key), item) };
        }
        r_key
    };
    let make: [&dyn Fn(&mut OSWorker) -> usize; 2] = [&map_key, &wide_key];
    for make in make {
        // A key whose value is null is there too.
        for value in [Value::int(77), Value::NULL] {
            let mark = w.root_mark();
            let map = w.alloc_map_val(0, unk, unk);
            let r_map = w.push_root(map);
            let (r_stored, r_equal) = (make(&mut w), make(&mut w));
            let mut out = Value::int(0);
            let key = w.get_root(r_stored);
            unsafe { baml_native_rt_map_set(&raw mut *w, r_map, &raw const key, &raw const value) };
            for present in [1, 0] {
                let key = w.get_root(r_equal);
                let found = unsafe {
                    baml_native_rt_map_remove(&raw mut *w, r_map, &raw const key, &raw mut out)
                };
                assert_eq!((found, w.has_exception()), (present, false));
            }
            assert_eq!(out.as_int(), value.as_int());
            assert_eq!(unsafe { map_len(w.get_root(r_map)) }, 0);
            w.pop_roots_to(mark);
        }
    }
}

#[test]
fn a_map_gives_back_the_room_of_deleted_entries() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 1 << 20);
    let unk = w.sentinels().unknown_type;
    let map = w.alloc_map_val(0, unk, unk);
    let r_map = w.push_root(map);
    let capacity = |w: &OSWorker| {
        let map = value_as_raw_ptr(w.get_root(r_map)).cast::<MapObject>();
        unsafe { *(*map).entries.as_ref().capacity() }
    };
    for i in 0..10_000 {
        let map = w.get_root(r_map);
        unsafe { map_set(&mut w, map, Value::int(i), Value::int(i)) };
    }
    assert_eq!(capacity(&w), 16_384);
    for i in 10..10_000 {
        let map = w.get_root(r_map);
        unsafe { map_remove(&mut w, map, Value::int(i)) };
    }
    for i in 10_000..20_000 {
        let map = w.get_root(r_map);
        unsafe {
            map_set(&mut w, map, Value::int(i), Value::int(i));
            let map = w.get_root(r_map);
            map_remove(&mut w, map, Value::int(i));
        }
    }
    assert!(capacity(&w) <= 32, "{}", capacity(&w));
    for i in 0..10 {
        let map = w.get_root(r_map);
        let found = unsafe { map_get_or_null(&mut w, map, Value::int(i)) };
        assert_eq!(found.as_int(), Some(i));
    }
    assert_eq!(unsafe { map_len(w.get_root(r_map)) }, 10);
}

/// Whether the outer or the inner map is copied first.
#[test]
fn deep_copy_rehashes_map_keys_that_contain_identities() {
    for flip in [false, true] {
        let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 1 << 20);
        let ty = w.sentinels().unknown_type;
        let handle = w.alloc_rust_handle_cloneable(None, 1u64);
        let r_handle = w.push_root(handle);
        let inner = w.alloc_map_val(0, ty, ty);
        let r_inner = w.push_root(inner);
        let handle = w.get_root(r_handle);
        unsafe { map_set(&mut w, inner, handle, Value::int(1)) };
        let outer = w.alloc_map_val(0, ty, ty);
        let r_outer = w.push_root(outer);
        let inner = w.get_root(r_inner);
        unsafe { map_set(&mut w, outer, inner, Value::int(2)) };
        let (outer, inner) = (w.get_root(r_outer), w.get_root(r_inner));
        let tup = if flip {
            [(ty, outer), (ty, inner)]
        } else {
            [(ty, inner), (ty, outer)]
        };
        let tup = w.alloc_tuple_val(&tup);
        let copy = unsafe { deep_copy(&mut w, tup) };
        let r_copy = w.push_root(copy);
        let slot = |w: &OSWorker, i: usize| unsafe {
            (*tuple_data_ptr(value_as_raw_ptr(w.get_root(r_copy))).add(i)).value
        };
        let (outer_copy, inner_copy) = if flip {
            (slot(&w, 0), slot(&w, 1))
        } else {
            (slot(&w, 1), slot(&w, 0))
        };
        assert_ne!(
            value_raw_payload(inner_copy),
            value_raw_payload(w.get_root(r_inner))
        );
        assert_eq!(
            unsafe { map_get_or_null(&mut w, outer_copy, inner_copy) }.as_int(),
            Some(2),
            "flip={flip}"
        );
    }
}

#[test]
fn deep_copy_keeps_contents_and_sharing_while_the_gc_moves_them() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 128 * 1024);
    let ty = w.sentinels().unknown_type;
    let array = w.alloc_array_val(0, ty);
    let r_array = w.push_root(array);
    for i in 0..5_000i64 {
        let mark = w.root_mark();
        let map = w.alloc_map_val(0, ty, ty);
        let r_map = w.push_root(map);
        for j in 0..(i % 12) {
            let string =
                w.alloc_string_val(&format!("a string value too long to be inline {i} {j}"));
            let tup = w.alloc_tuple_val(&[(ty, Value::int(j)), (ty, string)]);
            let map = w.get_root(r_map);
            unsafe { map_set(&mut w, map, tup, tup) };
        }
        for _ in 0..2 {
            let (array, map) = (w.get_root(r_array), w.get_root(r_map));
            unsafe { array_push(&mut w, array, map) };
        }
        w.pop_roots_to(mark);
    }
    let before = w.heap().collections();
    let array = w.get_root(r_array);
    let copy = unsafe { deep_copy(&mut w, array) };
    let r_copy = w.push_root(copy);
    assert!(w.heap().collections() > before);
    for i in 0..10_000i64 {
        let (array, copy) = (w.get_root(r_array), w.get_root(r_copy));
        let (original, copied) =
            unsafe { (array_get(&mut w, array, i), array_get(&mut w, copy, i)) };
        assert_ne!(value_raw_payload(original), value_raw_payload(copied));
        if i % 2 == 1 {
            let prev = unsafe { array_get(&mut w, copy, i - 1) };
            assert_eq!(
                value_raw_payload(prev),
                value_raw_payload(copied),
                "sharing kept"
            );
        }
        assert!(unsafe { value_eq(&mut w, original, copied) }, "entry {i}");
    }
}
