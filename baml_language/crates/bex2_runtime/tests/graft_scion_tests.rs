//! End-to-end integration tests for [`bex2_runtime::graft`].

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{any::Any, convert::Infallible, ffi::c_void, ptr, sync::Arc};

use baml_type::TyTemplate;
use bex2_abi::{
    ArenaDefinition, ArenaImage, CLASS_HOOK_TO_STRING, DependencyItemKind, HostSymbol,
    ImageDependency, ImageDependencyId, ImageLayout, OSWorker, Runtime, RuntimeAbi, Scion,
    ScionArch, ScionCode, StaticClassDesc, StaticEnumDesc, StaticEnumVariantDesc, StaticFuncDesc,
    StaticGlobalDesc, StaticHead, StaticImplRuleDesc, StaticInterfaceDesc, StaticLangPackage,
    StaticPackageDesc, StaticPackageKind, StaticProgramMetadata, StaticRuntimeTables,
    StaticTypeAliasDesc, StaticWellKnown,
};
use bex2_heap::StackMaps;
use bex2_heap_types::{
    AbiMutPtr, AbiPtr, BakedGlobalSlotRecipe, BakedPtr, BakedTag, CalleeLayout, ClassKind,
    ClassObject, ClassObjectRecipe, Definition, EdgeKind, EdgeRecipe, EnumObject, FixupValue,
    FunctionIdentityRecipe, ImplRuleObjectRecipe, InterfaceMethodRecipe, InterfaceObject,
    InterfaceObjectRecipe, LocalNameRecipe, MapEntry, MapEntryRecipe, MethodImplRecipe, Object,
    OwnArena, PackageKindRecipe, PackageObject, PackageObjectRecipe, Place, Pointer,
    RawFunctionObject, RawFunctionObjectRecipe, RustPayloadKind, SharedStr, StringObject, Symbol,
    ThinPtr, TypeDesc, TypeObject, Value,
};
use bex2_runtime::{
    graft::{GraftError, GraftedScion, commit_prepared_scion, prepare_scion},
    ops::resolve_interface_rule,
    static_materialize::{MaterializedProgram, materialize_static_metadata},
};

/// Prepares and commits a native scion.
unsafe fn graft_scion(
    worker: &mut OSWorker,
    scion: &Scion,
    direct_mounts: &[(String, ThinPtr<Object>)],
    staged: bool,
) -> Result<GraftedScion, GraftError> {
    unsafe {
        let prepared = prepare_scion(worker, scion, direct_mounts, None)?;
        commit_prepared_scion(worker, prepared, staged)
    }
}

unsafe extern "C" fn dummy_host_fn(
    _worker: *mut c_void,
    _args: *const Value,
    _arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    unsafe { *out = Value::int(111) };
}

unsafe extern "C" fn dummy_method_fn(
    _worker: *mut c_void,
    _args: *const Value,
    _arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    unsafe { *out = Value::int(222) };
}

struct Tables {
    classes: Vec<Option<ThinPtr<ClassObject>>>,
    enums: Vec<Option<ThinPtr<EnumObject>>>,
    variants: Vec<*const u8>,
    ifaces: Vec<Option<ThinPtr<InterfaceObject>>>,
    types: Vec<*const TypeObject>,
    funcs: Vec<*const RawFunctionObject>,
    strings: Vec<*const StringObject>,
    raw: StaticRuntimeTables,
}

impl Tables {
    fn new(meta: &StaticProgramMetadata) -> Box<Self> {
        let mut t = Box::new(Self {
            classes: vec![None; meta.classes.len()],
            enums: vec![None; meta.enums.len()],
            variants: vec![ptr::null(); meta.enums.iter().map(|e| e.variants.len()).sum()],
            ifaces: vec![None; meta.interfaces.len()],
            types: vec![ptr::null(); meta.types.len()],
            funcs: vec![ptr::null(); meta.functions.len()],
            strings: vec![ptr::null(); meta.strings.len()],
            raw: unsafe { std::mem::zeroed() },
        });
        t.raw = StaticRuntimeTables {
            classes_ptr: AbiMutPtr::new(t.classes.as_mut_ptr().cast()),
            class_count: t.classes.len() as u64,
            enums_ptr: AbiMutPtr::new(t.enums.as_mut_ptr().cast()),
            enum_count: t.enums.len() as u64,
            variants_ptr: AbiMutPtr::new(t.variants.as_mut_ptr().cast()),
            variant_count: t.variants.len() as u64,
            interfaces_ptr: AbiMutPtr::new(t.ifaces.as_mut_ptr().cast()),
            interface_count: t.ifaces.len() as u64,
            types_ptr: AbiMutPtr::new(t.types.as_mut_ptr().cast()),
            type_count: t.types.len() as u64,
            funcs_ptr: AbiMutPtr::new(t.funcs.as_mut_ptr().cast()),
            func_count: t.funcs.len() as u64,
            strings_ptr: AbiMutPtr::new(t.strings.as_mut_ptr().cast()),
            string_count: t.strings.len() as u64,
            export_type_patches_ptr: AbiPtr::null(),
            export_type_patch_count: 0,
            class_symbol_slots_ptr: AbiPtr::null(),
            enum_symbol_slots_ptr: AbiPtr::null(),
        };
        t
    }
}

struct TestHost {
    worker: Box<OSWorker>,
    root_pkg: ThinPtr<PackageObject>,
    left_leaf: ThinPtr<PackageObject>,
    right_leaf: ThinPtr<PackageObject>,
    mid_pkg: ThinPtr<PackageObject>,
    host_describe_iface: ThinPtr<InterfaceObject>,
    host_target_class: ThinPtr<ClassObject>,
    _tables: Box<Tables>,
}

fn setup_host() -> TestHost {
    let meta = StaticProgramMetadata {
        root_package_idx: 4,
        packages: vec![
            StaticPackageDesc {
                kind: StaticPackageKind::Language(StaticLangPackage::Baml),
                name: "baml".to_owned(),
                version: "0.0.0".to_owned(),
                edges: vec![],
                surface: Some(b"baml-surface".to_vec()),
            },
            StaticPackageDesc {
                kind: StaticPackageKind::Ordinary,
                name: "leaf".to_owned(),
                version: "1.0.0".to_owned(),
                edges: vec![],
                surface: Some(b"left-leaf-surface".to_vec()),
            },
            StaticPackageDesc {
                kind: StaticPackageKind::Ordinary,
                name: "leaf".to_owned(),
                version: "2.0.0".to_owned(),
                edges: vec![],
                surface: Some(b"right-leaf-surface".to_vec()),
            },
            StaticPackageDesc {
                kind: StaticPackageKind::Ordinary,
                name: "mid".to_owned(),
                version: "1.0.0".to_owned(),
                edges: vec![("left".to_owned(), 1), ("right".to_owned(), 2)],
                surface: Some(b"mid-surface".to_vec()),
            },
            StaticPackageDesc {
                kind: StaticPackageKind::Ordinary,
                name: "app".to_owned(),
                version: "1.0.0".to_owned(),
                edges: vec![("mid".to_owned(), 3)],
                surface: Some(b"app-surface".to_vec()),
            },
        ],
        classes: vec![
            StaticClassDesc {
                pkg_idx: 1,
                name: "Point".to_owned(),
                namespace_path: Some("sub".to_owned()),
                type_tag: 200,
                methods: vec![("score".to_owned(), 1)],
                ..Default::default()
            },
            StaticClassDesc {
                pkg_idx: 2,
                name: "Point".to_owned(),
                namespace_path: Some("sub".to_owned()),
                type_tag: 201,
                ..Default::default()
            },
            StaticClassDesc {
                pkg_idx: 4,
                name: "Target".to_owned(),
                type_tag: 202,
                ..Default::default()
            },
        ],
        enums: vec![StaticEnumDesc {
            pkg_idx: 1,
            name: "Color".to_owned(),
            namespace_path: Some("sub".to_owned()),
            type_tag: 204,
            variants: vec![StaticEnumVariantDesc {
                index: 0,
                name: "Red".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        interfaces: vec![StaticInterfaceDesc {
            pkg_idx: 4,
            name: "Describe".to_owned(),
            type_tag: 203,
            method_names: vec!["describe".to_owned()],
            default_fn_indices: vec![None],
            default_impl_fn_indices: Some(vec![Some(0)]),
            impl_rules: vec![StaticImplRuleDesc {
                owner_pkg_idx: 4,
                for_ty_idx: 1,
                method_fn_indices: vec![Some(1)],
                ..Default::default()
            }],
            ..Default::default()
        }],
        type_aliases: vec![StaticTypeAliasDesc {
            pkg_idx: 1,
            name: "Alias".to_owned(),
            namespace_path: Some("sub".to_owned()),
            type_tag: 205,
            def_ty_idx: 0,
        }],
        types: vec![
            TypeDesc::Int,
            TypeDesc::Class {
                class: StaticHead::Class(0),
                type_args: vec![],
            },
        ],
        functions: vec![
            StaticFuncDesc {
                pkg_idx: 1,
                name: "helper".to_owned(),
                namespace: Some("sub".to_owned()),
                entry_fn_ptr_idx: 0,
                is_free_export: true,
                is_macro: false,
                ..Default::default()
            },
            StaticFuncDesc {
                pkg_idx: 1,
                name: "score".to_owned(),
                namespace: Some("sub".to_owned()),
                entry_fn_ptr_idx: 1,
                is_free_export: false,
                is_macro: false,
                ..Default::default()
            },
        ],
        globals: vec![
            StaticGlobalDesc {
                pkg_idx: 1,
                namespace_path: Some("sub".to_owned()),
                name: "G".to_owned(),
                slot: 1,
            },
            StaticGlobalDesc {
                pkg_idx: 2,
                namespace_path: Some("sub".to_owned()),
                name: "G".to_owned(),
                slot: 2,
            },
        ],
        strings: vec![],
        well_known: StaticWellKnown::default(),
    };

    let meta_bytes = borsh::to_vec(&meta).unwrap();
    let tables = Tables::new(&meta);
    let fn_ptrs = [dummy_host_fn as *const u8, dummy_method_fn as *const u8];
    let prog = unsafe { materialize_static_metadata(&meta_bytes, &fn_ptrs, &tables.raw) };

    let root_pkg = prog.packages()[4];
    let mid_pkg = prog.packages()[3];
    let left_leaf = prog.packages()[1];
    let right_leaf = prog.packages()[2];
    let host_describe_iface = prog.interfaces()[0];
    let host_target_class = prog.classes()[2];

    let runtime = Runtime::new(4, StackMaps::empty(), ptr::null());
    let leaked = Box::leak(Box::new(prog));
    unsafe { runtime.set_static_program(ptr::from_mut(leaked).cast()) };
    let worker = OSWorker::new(runtime);

    TestHost {
        worker,
        root_pkg,
        left_leaf,
        right_leaf,
        mid_pkg,
        host_describe_iface,
        host_target_class,
        _tables: tables,
    }
}

fn host_arch() -> ScionArch {
    #[cfg(target_arch = "aarch64")]
    {
        ScionArch::Aarch64
    }
    #[cfg(target_arch = "x86_64")]
    {
        ScionArch::X86_64
    }
}

/// `foreign_target` implements the host's `Describe` for the host's `Target`
/// rather than for the scion's `DynWidget`, which the compiler rejects (E0139).
fn build_cross_package_scion(code: ScionCode, host_app_edge: &str, foreign_target: bool) -> Scion {
    let mut arena = ArenaDefinition::<Infallible, HostSymbol>::default();

    let dependencies = vec![
        ImageDependency::Direct {
            package: 0,
            edge: "mid".to_owned(),
        },
        ImageDependency::Transitive {
            parent: ImageDependencyId(0),
            edge: "left".to_owned(),
        },
        ImageDependency::Transitive {
            parent: ImageDependencyId(0),
            edge: "right".to_owned(),
        },
        ImageDependency::Language(bex2_heap_types::LangPackage::Baml),
        ImageDependency::Direct {
            package: 0,
            edge: host_app_edge.to_owned(),
        },
    ];

    let ns_sub = arena.text("sub");
    let ns_empty = arena.text("");
    let t_point = arena.text("Point");
    let t_color = arena.text("Color");
    let t_red = arena.text("Red");
    let t_alias = arena.text("Alias");
    let t_helper = arena.text("helper");
    let t_score = arena.text("score");
    let t_g = arena.text("G");
    let t_describe = arena.text("Describe");
    let t_target = arena.text("Target");

    let left_point_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::Class,
        namespace: ns_sub,
        name: t_point,
        member: None,
    };
    let right_point_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(2),
        kind: DependencyItemKind::Class,
        namespace: ns_sub,
        name: t_point,
        member: None,
    };
    let left_point_tag_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::ClassTag,
        namespace: ns_sub,
        name: t_point,
        member: None,
    };
    let right_point_tag_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(2),
        kind: DependencyItemKind::ClassTag,
        namespace: ns_sub,
        name: t_point,
        member: None,
    };
    let left_color_red_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::EnumVariant,
        namespace: ns_sub,
        name: t_color,
        member: Some(t_red),
    };
    let left_alias_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::TypeAlias,
        namespace: ns_sub,
        name: t_alias,
        member: None,
    };
    let left_helper_entry_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::FunctionEntry,
        namespace: ns_sub,
        name: t_helper,
        member: None,
    };
    let left_score_entry_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::ClassMethodEntry,
        namespace: ns_sub,
        name: t_point,
        member: Some(t_score),
    };
    let left_g_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(1),
        kind: DependencyItemKind::GlobalSlot,
        namespace: ns_sub,
        name: t_g,
        member: None,
    };
    let right_g_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(2),
        kind: DependencyItemKind::GlobalSlot,
        namespace: ns_sub,
        name: t_g,
        member: None,
    };
    let host_describe_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(4),
        kind: DependencyItemKind::Interface,
        namespace: ns_empty,
        name: t_describe,
        member: None,
    };
    let host_describe_tag_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(4),
        kind: DependencyItemKind::InterfaceTag,
        namespace: ns_empty,
        name: t_describe,
        member: None,
    };
    let host_target_sym = HostSymbol::DependencyItem {
        dep: ImageDependencyId(4),
        kind: DependencyItemKind::Class,
        namespace: ns_empty,
        name: t_target,
        member: None,
    };

    let _probe = arena.data.push(Definition {
        align: 8,
        contents: bex2_abi::DataContents::Bytes(vec![0u8; 88]),
        fixups: vec![
            (
                0,
                FixupValue::Address {
                    target: Symbol::External(left_point_sym),
                    addend: 0,
                },
            ),
            (
                8,
                FixupValue::Address {
                    target: Symbol::External(right_point_sym),
                    addend: 0,
                },
            ),
            (
                16,
                FixupValue::ForeignTag(Symbol::External(left_point_tag_sym)),
            ),
            (
                24,
                FixupValue::ForeignTag(Symbol::External(right_point_tag_sym)),
            ),
            (
                32,
                FixupValue::Address {
                    target: Symbol::External(left_color_red_sym),
                    addend: 0,
                },
            ),
            (
                40,
                FixupValue::Address {
                    target: Symbol::External(left_alias_sym),
                    addend: 0,
                },
            ),
            (
                48,
                FixupValue::Address {
                    target: Symbol::External(left_helper_entry_sym),
                    addend: 0,
                },
            ),
            (
                56,
                FixupValue::Address {
                    target: Symbol::External(left_score_entry_sym),
                    addend: 0,
                },
            ),
            (64, FixupValue::ForeignGlobal(Symbol::External(left_g_sym))),
            (68, FixupValue::ForeignGlobal(Symbol::External(right_g_sym))),
            (72, FixupValue::OwnGlobal { offset: 0 }),
            (
                80,
                FixupValue::Address {
                    target: Symbol::External(HostSymbol::Dependency(ImageDependencyId(3))),
                    addend: 0,
                },
            ),
        ],
    });

    let pkg_place = Place::<PackageObject>::new(&mut arena);
    let cls_place = Place::<ClassObject>::new(&mut arena);
    let fn_place = Place::<RawFunctionObject>::new(&mut arena);
    let (pkg_ptr, cls_ptr, fn_ptr) = (pkg_place.pointer(), cls_place.pointer(), fn_place.pointer());

    let target_ty = arena.type_desc(TypeDesc::Class {
        class: if foreign_target {
            Symbol::External(host_target_sym)
        } else {
            Symbol::Defined(cls_ptr.allocation())
        },
        type_args: vec![],
    });

    fn_place.fill(
        RawFunctionObjectRecipe {
            layout: CalleeLayout::new([0; 6]),
            entry: Symbol::External(left_helper_entry_sym),
            identity: FunctionIdentityRecipe::Free(LocalNameRecipe {
                name: "dyn_describe".to_owned(),
                namespace: String::new(),
            }),
            owner: pkg_ptr.into(),
            namespace: None,
            docstring: None,
            type_args: vec![],
            value_args: vec![],
            signature: None,
            tags: Vec::new(),
            capture_count: 0,
            body_required_type_args: 0,
            is_macro: false,
        },
        &mut arena,
    );

    cls_place.fill_tailed(
        ClassObjectRecipe {
            field_count: 0,
            type_args: 0,
            kind: ClassKind::empty(),
            type_tag: BakedTag::Own { offset: 0 },
            name: "DynWidget".to_owned(),
            package: Some(pkg_ptr.into()),
            namespace_path: Some("dyn_ns".to_owned()),
            docstring: None,
            methods: vec![],
            cleanup: None,
            tags: Vec::new(),
            rust_payload: RustPayloadKind::None,
            fields: vec![],
        },
        &mut arena,
    );

    pkg_place.fill(
        PackageObjectRecipe {
            kind: PackageKindRecipe::Ordinary,
            claimed_name: "dyn_consumer".to_owned(),
            claimed_version: "0.1.0".to_owned(),
            arena: OwnArena,
            dependencies: vec![
                EdgeRecipe {
                    name: "mid".to_owned(),
                    target: BakedPtr::Outside(HostSymbol::Dependency(ImageDependencyId(0))),
                    kind: EdgeKind::Dependency,
                },
                EdgeRecipe {
                    name: host_app_edge.to_owned(),
                    target: BakedPtr::Outside(HostSymbol::Dependency(ImageDependencyId(4))),
                    kind: EdgeKind::Dependency,
                },
            ],
            classes: vec![MapEntryRecipe {
                key: LocalNameRecipe {
                    name: "DynWidget".to_owned(),
                    namespace: "dyn_ns".to_owned(),
                },
                value: cls_ptr.into(),
            }],
            enums: vec![],
            free_functions: vec![MapEntryRecipe {
                key: LocalNameRecipe {
                    name: "dyn_describe".to_owned(),
                    namespace: String::new(),
                },
                value: fn_ptr.into(),
            }],
            interfaces: vec![],
            impl_rules: vec![MapEntryRecipe {
                key: BakedPtr::Outside(host_describe_sym),
                value: vec![ImplRuleObjectRecipe {
                    interface_type_tag: BakedTag::Outside(host_describe_tag_sym),
                    interface: BakedPtr::Outside(host_describe_sym),
                    owner: pkg_ptr.into(),
                    for_ty_pattern: target_ty,
                    generic_param_bounds: vec![],
                    interface_args: vec![],
                    interface_assoc: vec![],
                    methods: vec![Some(MethodImplRecipe {
                        function: fn_ptr.into(),
                        frame: vec![],
                    })],
                    field_links: vec![],
                }],
            }],
            type_aliases: vec![],
            global_consts: vec![],
            global_slots: vec![MapEntryRecipe {
                key: LocalNameRecipe {
                    name: "DYN_G".to_owned(),
                    namespace: String::new(),
                },
                value: BakedGlobalSlotRecipe::Own { offset: 0 },
            }],
            surface: Some(b"dyn-consumer-package-interface".to_vec()),
            metadata: None,
        },
        &mut arena,
    );

    arena.read_only.push(Definition {
        align: 8,
        contents: b"scion-ro-const!!".to_vec(),
        fixups: vec![],
    });
    arena.packages.push(pkg_ptr.allocation());
    let (laid_out, _layout) = ImageLayout::lay_out(arena).expect("layout scion");

    Scion {
        image: ArenaImage {
            contents: laid_out,
            dependencies,
        },
        runtime_abi: RuntimeAbi::CURRENT,
        own_globals: 1,
        init_fn: None,
        interface_meta: Vec::new(),
        diagnostics: Vec::new(),
        code,
    }
}

#[test]
fn graft_scion_resolves_cross_namespace_diamond_transitive() {
    let mut host = setup_host();

    let scion = build_cross_package_scion(
        ScionCode::Native {
            arch: host_arch(),
            stack_maps: vec![],
        },
        "app",
        false,
    );
    let encoded = borsh::to_vec(&scion).unwrap();
    let decoded: Scion = borsh::from_slice(&encoded).unwrap();
    assert_eq!(decoded, scion);

    let direct_mounts = vec![
        ("mid".to_owned(), unsafe { host.mid_pkg.cast::<Object>() }),
        ("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() }),
    ];

    let grafted = unsafe { graft_scion(&mut host.worker, &decoded, &direct_mounts, true) }
        .expect("graft_scion succeeds");
    assert_eq!(grafted.packages.len(), 1);
    let dyn_pkg = grafted.packages[0];
    let dyn_pkg_ref = unsafe { dyn_pkg.as_ref() };

    assert_eq!(&*dyn_pkg_ref.claimed_name, "dyn_consumer");
    assert_eq!(
        dyn_pkg_ref
            .surface
            .as_option()
            .map(bex2_heap_types::PackageSurface::bytes),
        Some(b"dyn-consumer-package-interface".as_slice())
    );

    let arena_ref = unsafe { grafted.arena.as_ref() };
    let data_start = arena_ref.sections().data.range_in(grafted.arena).start as *const u8;
    let read_u64 = |off: usize| unsafe { data_start.add(off).cast::<u64>().read_unaligned() };
    let read_u32 = |off: usize| unsafe { data_start.add(off).cast::<u32>().read_unaligned() };

    let left_point_expected = unsafe {
        host.left_leaf
            .as_ref()
            .classes
            .as_slice_unchecked()
            .iter()
            .find(|MapEntry { key, .. }| &*key.namespace == "sub" && &*key.name == "Point")
            .unwrap()
            .value
    };
    let right_point_expected = unsafe {
        host.right_leaf
            .as_ref()
            .classes
            .as_slice_unchecked()
            .iter()
            .find(|MapEntry { key, .. }| &*key.namespace == "sub" && &*key.name == "Point")
            .unwrap()
            .value
    };
    assert_ne!(left_point_expected, right_point_expected);

    assert_eq!(
        read_u64(0),
        left_point_expected.addr().as_ptr().addr() as u64
    );
    assert_eq!(
        read_u64(8),
        right_point_expected.addr().as_ptr().addr() as u64
    );
    assert_eq!(read_u64(16), 200);
    assert_eq!(read_u64(24), 201);

    assert_ne!(read_u64(32), 0);
    assert_ne!(read_u64(40), 0);
    assert_eq!(read_u64(48), (dummy_host_fn as *const ()).addr() as u64);
    assert_eq!(read_u64(56), (dummy_method_fn as *const ()).addr() as u64);
    assert_eq!(read_u32(64), 1);
    assert_eq!(read_u32(68), 2);
    assert_eq!(read_u32(72), grafted.global_base);
    assert_eq!(
        unsafe { dyn_pkg_ref.global_slots.as_slice_unchecked() }[0].value,
        grafted.global_base
    );
    assert_ne!(read_u64(80), 0);

    let (_, dyn_widget) = class_entries(dyn_pkg)[0];
    let target_val = unsafe {
        let mut out = Value::NULL;
        bex2_runtime::alloc_abi::baml_rt_alloc_instance(
            ptr::from_mut(&mut *host.worker).cast(),
            dyn_widget.addr().as_ptr().cast(),
            &raw mut out,
        );
        out
    };
    let rule =
        unsafe { resolve_interface_rule(&host.worker, target_val, host.host_describe_iface) }
            .expect("grafted rule for host interface Describe on DynWidget should resolve");
    assert_eq!(unsafe { (&*rule).owner }, dyn_pkg);
    assert_eq!(unsafe { (&*rule).interface_type_tag.raw() }, 203);
}

#[test]
#[should_panic(expected = "E0139")]
fn graft_scion_refuses_a_rule_that_breaks_the_orphan_rule() {
    let mut host = setup_host();
    let scion = build_cross_package_scion(
        ScionCode::Native {
            arch: host_arch(),
            stack_maps: vec![],
        },
        "app",
        true,
    );
    let mounts = vec![
        ("mid".to_owned(), unsafe { host.mid_pkg.cast::<Object>() }),
        ("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() }),
    ];
    let _ = unsafe { graft_scion(&mut host.worker, &scion, &mounts, true) };
}

#[test]
fn prepare_scion_wasm_reserves_table_and_can_be_dropped() {
    let mut host = setup_host();

    let scion = build_cross_package_scion(
        ScionCode::Wasm {
            wasm_bytes: b"\0asm\x01\0\0\0".to_vec(),
            table_len: 7,
            site_table: vec![],
        },
        "app",
        false,
    );
    let direct_mounts = vec![
        ("mid".to_owned(), unsafe { host.mid_pkg.cast::<Object>() }),
        ("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() }),
    ];

    let initial_globals_len = host.worker.runtime().globals_raw_parts().1;
    let mut reserve_cb = |table_len: u32, _site_table: &[u8]| {
        assert_eq!(table_len, 7);
        Ok((500u32, 900u32, Box::new(()) as Box<dyn Any + Send + Sync>))
    };

    // Prepare and drop without committing: `Runtime::globals` must not have grown.
    let dropped_prepared = unsafe {
        prepare_scion(
            &mut host.worker,
            &scion,
            &direct_mounts,
            Some(&mut reserve_cb),
        )
    }
    .expect("first prepare_scion succeeds");
    assert_eq!(dropped_prepared.wasm_table_base, 500);
    assert_eq!(dropped_prepared.wasm_site_base, 900);
    assert_ne!(dropped_prepared.ro_base, 0);
    assert_ne!(dropped_prepared.data_base, 0);
    assert_ne!(dropped_prepared.ro_base, dropped_prepared.data_base);
    assert_eq!(
        host.worker.runtime().globals_raw_parts().1,
        initial_globals_len,
        "prepare_scion must not grow Runtime::globals before commit"
    );
    drop(dropped_prepared);

    // The next graft gets ids of its own.
    let prepared = unsafe {
        prepare_scion(
            &mut host.worker,
            &scion,
            &direct_mounts,
            Some(&mut reserve_cb),
        )
    }
    .expect("second prepare_scion succeeds");
    let grafted = unsafe { commit_prepared_scion(&mut host.worker, prepared, false) }
        .expect("commit_prepared_scion succeeds");
    assert_eq!(grafted.packages.len(), 1);
    assert_eq!(grafted.global_base as usize, initial_globals_len + 1);
    assert_eq!(
        host.worker.runtime().globals_raw_parts().1,
        initial_globals_len + 2
    );
}

#[test]
fn graft_scion_rejects_mismatched_runtime_abi() {
    let mut host = setup_host();
    let mut scion = build_cross_package_scion(
        ScionCode::Native {
            arch: host_arch(),
            stack_maps: vec![],
        },
        "app",
        false,
    );
    let mut abi_bytes = borsh::to_vec(&scion.runtime_abi).unwrap();
    abi_bytes[0] ^= 0xff;
    scion.runtime_abi = borsh::from_slice(&abi_bytes).unwrap();

    let err = unsafe { graft_scion(&mut host.worker, &scion, &[], false) }.unwrap_err();
    assert!(matches!(err, GraftError::RuntimeAbiMismatch { .. }));
}

fn program(worker: &OSWorker) -> &'static MaterializedProgram {
    unsafe {
        &*worker
            .runtime()
            .static_program()
            .cast::<MaterializedProgram>()
    }
}

fn new_instance(worker: &mut OSWorker, class: ThinPtr<ClassObject>) -> Value {
    let mut out = Value::NULL;
    unsafe {
        bex2_runtime::alloc_abi::baml_rt_alloc_instance(
            ptr::from_mut(worker).cast(),
            class.addr().as_ptr().cast(),
            &raw mut out,
        );
    }
    out
}

fn class_entries(pkg: ThinPtr<PackageObject>) -> Vec<(String, ThinPtr<ClassObject>)> {
    let pkg = unsafe { pkg.as_ref() };
    unsafe { pkg.classes.as_slice_unchecked() }
        .iter()
        .map(|MapEntry { key, value }| (key.name.to_string(), *value))
        .collect()
}

fn local_name(name: &str) -> LocalNameRecipe<HostSymbol> {
    LocalNameRecipe {
        name: name.to_owned(),
        namespace: String::new(),
    }
}

fn function_recipe(
    name: &str,
    entry: HostSymbol,
    owner: Pointer<PackageObject>,
) -> RawFunctionObjectRecipe<HostSymbol> {
    RawFunctionObjectRecipe {
        layout: CalleeLayout::EMPTY,
        entry: Symbol::External(entry),
        identity: FunctionIdentityRecipe::Free(local_name(name)),
        owner: owner.into(),
        namespace: None,
        is_macro: false,
        docstring: None,
        type_args: vec![],
        value_args: vec![],
        signature: None,
        tags: Vec::new(),
        capture_count: 0,
        body_required_type_args: 0,
    }
}

fn class_recipe(
    name: &str,
    package: Pointer<PackageObject>,
    methods: Vec<MapEntryRecipe<SharedStr, ThinPtr<RawFunctionObject>, HostSymbol>>,
) -> ClassObjectRecipe<HostSymbol> {
    ClassObjectRecipe {
        field_count: 0,
        type_args: 0,
        kind: ClassKind::empty(),
        type_tag: BakedTag::Own { offset: 0 },
        name: name.to_owned(),
        package: Some(package.into()),
        namespace_path: None,
        docstring: None,
        methods,
        cleanup: None,
        tags: Vec::new(),
        rust_payload: RustPayloadKind::None,
        fields: vec![],
    }
}

fn package_recipe(name: &str, mount: &str) -> PackageObjectRecipe<HostSymbol> {
    PackageObjectRecipe {
        kind: PackageKindRecipe::Ordinary,
        claimed_name: name.to_owned(),
        claimed_version: "0.1.0".to_owned(),
        arena: OwnArena,
        dependencies: vec![EdgeRecipe {
            name: mount.to_owned(),
            target: BakedPtr::Outside(HostSymbol::Dependency(ImageDependencyId(0))),
            kind: EdgeKind::Dependency,
        }],
        classes: vec![],
        enums: vec![],
        free_functions: vec![],
        interfaces: vec![],
        impl_rules: vec![],
        type_aliases: vec![],
        global_consts: vec![],
        global_slots: vec![],
        surface: None,
        metadata: None,
    }
}

fn finish_scion(
    arena: ArenaDefinition<Infallible, HostSymbol>,
    dependencies: Vec<ImageDependency>,
    own_globals: u32,
) -> Scion {
    let (contents, _layout) = ImageLayout::lay_out(arena).expect("layout scion");
    Scion {
        image: ArenaImage {
            contents,
            dependencies,
        },
        runtime_abi: RuntimeAbi::CURRENT,
        own_globals,
        init_fn: None,
        interface_meta: Vec::new(),
        diagnostics: Vec::new(),
        code: ScionCode::Native {
            arch: host_arch(),
            stack_maps: vec![],
        },
    }
}

fn build_dyn_a_scion() -> Scion {
    let mut arena = ArenaDefinition::<Infallible, HostSymbol>::default();
    let ns_empty = arena.text("");
    let ns_sub = arena.text("sub");
    let app_item = |kind, name| HostSymbol::DependencyItem {
        dep: ImageDependencyId(0),
        kind,
        namespace: ns_empty,
        name,
        member: None,
    };
    let t_describe = arena.text("Describe");
    let describe = app_item(DependencyItemKind::Interface, t_describe);
    let describe_tag = app_item(DependencyItemKind::InterfaceTag, t_describe);
    let target = app_item(DependencyItemKind::Class, arena.text("Target"));
    let score_entry = HostSymbol::DependencyItem {
        dep: ImageDependencyId(2),
        kind: DependencyItemKind::ClassMethodEntry,
        namespace: ns_sub,
        name: arena.text("Point"),
        member: Some(arena.text("score")),
    };

    let pkg_place = Place::<PackageObject>::new(&mut arena);
    let cls_place = Place::<ClassObject>::new(&mut arena);
    let iface_place = Place::<InterfaceObject>::new(&mut arena);
    let fn_place = Place::<RawFunctionObject>::new(&mut arena);
    let (pkg, cls, iface, func) = (
        pkg_place.pointer(),
        cls_place.pointer(),
        iface_place.pointer(),
        fn_place.pointer(),
    );
    let new_a_ty = arena.type_desc(TypeDesc::Class {
        class: Symbol::Defined(cls.allocation()),
        type_args: vec![],
    });
    let target_ty = arena.type_desc(TypeDesc::Class {
        class: Symbol::External(target),
        type_args: vec![],
    });
    let rule = |interface, interface_type_tag, for_ty_pattern| ImplRuleObjectRecipe {
        interface_type_tag,
        interface,
        owner: pkg.into(),
        for_ty_pattern,
        generic_param_bounds: vec![],
        interface_args: vec![],
        interface_assoc: vec![],
        methods: vec![Some(MethodImplRecipe {
            function: func.into(),
            frame: vec![],
        })],
        field_links: vec![],
    };

    fn_place.fill(
        function_recipe("implementation", score_entry, pkg),
        &mut arena,
    );
    cls_place.fill_tailed(
        class_recipe(
            "NewA",
            pkg,
            vec![MapEntryRecipe {
                key: CLASS_HOOK_TO_STRING.to_owned(),
                value: func.into(),
            }],
        ),
        &mut arena,
    );
    iface_place.fill_tailed(
        InterfaceObjectRecipe {
            type_args: 0,
            field_count: 0,
            associated_types: 0,
            type_tag: BakedTag::Own { offset: 1 },
            name: "Greet".to_owned(),
            package: pkg.into(),
            namespace_path: None,
            static_rules: vec![rule(iface.into(), BakedTag::Own { offset: 1 }, target_ty)],
            dynamic_rules: (),
            method_count: 1,
            is_tuple_compare: 0,
            has_default_impl: 0,
            default_impl_methods: vec![],
            methods: vec![InterfaceMethodRecipe {
                name: "greet".to_owned(),
                default_fn: None,
            }],
        },
        &mut arena,
    );
    pkg_place.fill(
        PackageObjectRecipe {
            classes: vec![MapEntryRecipe {
                key: local_name("NewA"),
                value: cls.into(),
            }],
            interfaces: vec![MapEntryRecipe {
                key: local_name("Greet"),
                value: iface.into(),
            }],
            impl_rules: vec![MapEntryRecipe {
                key: BakedPtr::Outside(describe),
                value: vec![rule(
                    BakedPtr::Outside(describe),
                    BakedTag::Outside(describe_tag),
                    new_a_ty,
                )],
            }],
            global_slots: vec![MapEntryRecipe {
                key: local_name("total"),
                value: BakedGlobalSlotRecipe::Own { offset: 0 },
            }],
            ..package_recipe("dyn_a", "app")
        },
        &mut arena,
    );
    arena.packages.push(pkg.allocation());
    finish_scion(
        arena,
        vec![
            ImageDependency::Direct {
                package: 0,
                edge: "app".to_owned(),
            },
            ImageDependency::Transitive {
                parent: ImageDependencyId(0),
                edge: "mid".to_owned(),
            },
            ImageDependency::Transitive {
                parent: ImageDependencyId(1),
                edge: "left".to_owned(),
            },
        ],
        1,
    )
}

fn build_thing_scion(name: &str, mount: &str, uses_mounted_thing: bool) -> Scion {
    let mut arena = ArenaDefinition::<Infallible, HostSymbol>::default();
    if uses_mounted_thing {
        let namespace = arena.text("");
        let mut fixups = Vec::new();
        for (at, kind, item) in [
            (0, DependencyItemKind::Class, "Thing"),
            (8, DependencyItemKind::Function, "make"),
        ] {
            let target = Symbol::External(HostSymbol::DependencyItem {
                dep: ImageDependencyId(0),
                kind,
                namespace,
                name: arena.text(item),
                member: None,
            });
            fixups.push((at, FixupValue::Address { target, addend: 0 }));
        }
        arena.data.push(Definition {
            align: 8,
            contents: bex2_abi::DataContents::Bytes(vec![0u8; 16]),
            fixups,
        });
    }
    let pkg_place = Place::<PackageObject>::new(&mut arena);
    let cls_place = Place::<ClassObject>::new(&mut arena);
    let fn_place = Place::<RawFunctionObject>::new(&mut arena);
    let (pkg, cls, func) = (pkg_place.pointer(), cls_place.pointer(), fn_place.pointer());
    arena.type_desc(TypeDesc::Class {
        class: Symbol::Defined(cls.allocation()),
        type_args: vec![],
    });
    let entry = HostSymbol::Dependency(ImageDependencyId(0));
    fn_place.fill(function_recipe("make", entry, pkg), &mut arena);
    cls_place.fill_tailed(class_recipe("Thing", pkg, vec![]), &mut arena);
    pkg_place.fill(
        PackageObjectRecipe {
            classes: vec![MapEntryRecipe {
                key: local_name("Thing"),
                value: cls.into(),
            }],
            free_functions: vec![MapEntryRecipe {
                key: local_name("make"),
                value: func.into(),
            }],
            ..package_recipe(name, mount)
        },
        &mut arena,
    );
    arena.packages.push(pkg.allocation());
    finish_scion(
        arena,
        vec![ImageDependency::Direct {
            package: 0,
            edge: mount.to_owned(),
        }],
        0,
    )
}

fn class_tag_at(prog: &MaterializedProgram, ty_idx: usize) -> Option<u64> {
    prog.type_template(ty_idx).map(|template| match template {
        TyTemplate::Class(head, _) => head.type_tag().raw(),
        other => panic!("expected a class type, found {other:?}"),
    })
}

fn class_tag(class: ThinPtr<ClassObject>) -> u64 {
    unsafe { class.as_ref() }.type_tag().raw()
}

#[test]
fn grafted_declarations_are_new_and_dispatch_crosses_the_host_boundary() {
    let mut host = setup_host();
    let app_mount = vec![("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() })];
    let w = &mut *host.worker;
    let prog = program(w);
    w.set_global(0, Value::int(7));
    let initial_globals = w.runtime().globals_raw_parts().1;
    let host_types = prog.types().len();

    let grafted =
        unsafe { graft_scion(w, &build_dyn_a_scion(), &app_mount, false) }.expect("dyn_a grafts");
    let pkg = grafted.packages[0];

    let [(name, new_a)] = class_entries(pkg).try_into().expect("one class");
    assert_eq!(name, "NewA");
    assert_eq!(*unsafe { new_a.as_ref() }.package(), Some(pkg));
    assert_eq!(
        class_entries(host.root_pkg),
        vec![("Target".to_owned(), host.host_target_class)]
    );

    assert_eq!(prog.package_by_runtime_id(4), Some(host.root_pkg));
    assert_eq!(prog.package_by_runtime_id(grafted.package_id), Some(pkg));
    assert_eq!(prog.package_by_runtime_id(grafted.package_id + 1), None);

    let describe = host.host_describe_iface;
    let pkg_ref = unsafe { pkg.as_ref() };
    let greet = unsafe { pkg_ref.interfaces.as_slice_unchecked() }[0].value;
    let new_a_val = new_instance(w, new_a);
    let rule = unsafe { resolve_interface_rule(w, new_a_val, describe) }
        .expect("NewA implements the host interface Describe");
    assert_eq!(unsafe { (&*rule).owner }, pkg);
    let target_val = new_instance(w, host.host_target_class);
    assert!(unsafe { resolve_interface_rule(w, target_val, greet) }.is_some());
    assert!(unsafe { resolve_interface_rule(w, new_a_val, greet) }.is_none());
    assert!(unsafe { resolve_interface_rule(w, target_val, describe) }.is_none());

    let (_, point) = class_entries(host.left_leaf)[0];
    let point_val = new_instance(w, point);
    let rule = unsafe { resolve_interface_rule(w, point_val, describe) }
        .expect("the host's own Describe rule is kept");
    assert_eq!(unsafe { (&*rule).owner }, host.root_pkg);

    let hooks = prog.class_hooks(*unsafe { new_a.as_ref() }.type_tag());
    assert_eq!(hooks.to_string, Some(dummy_method_fn as *const u8));

    let total = grafted.global_base as usize;
    assert_eq!(total, initial_globals);
    assert_eq!(w.runtime().globals_raw_parts().1, initial_globals + 1);
    assert_eq!(w.get_global(0).as_int(), Some(7));
    w.set_global(total, Value::int(9));
    assert_eq!(w.get_global(total).as_int(), Some(9));
    assert_eq!(w.get_global(0).as_int(), Some(7));

    assert_eq!(class_tag_at(prog, host_types), Some(class_tag(new_a)));
    assert_eq!(
        class_tag_at(prog, host_types + 1),
        Some(class_tag(host.host_target_class))
    );
    assert_eq!(class_tag_at(prog, host_types + 2), None);
}

#[test]
fn independent_grafts_do_not_collide_and_a_third_mounts_one() {
    let mut host = setup_host();
    let app_mount = vec![("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() })];
    let w = &mut *host.worker;
    let prog = program(w);
    let host_types = prog.types().len();

    let b = unsafe {
        graft_scion(
            w,
            &build_thing_scion("dyn_b", "app", false),
            &app_mount,
            false,
        )
    }
    .expect("b grafts");
    let c = unsafe {
        graft_scion(
            w,
            &build_thing_scion("dyn_c", "app", false),
            &app_mount,
            false,
        )
    }
    .expect("c grafts");
    let (pkg_b, pkg_c) = (b.packages[0], c.packages[0]);
    assert_ne!(pkg_b, pkg_c);
    assert_ne!(b.package_id, c.package_id);
    let (_, thing_b) = class_entries(pkg_b)[0];
    let (_, thing_c) = class_entries(pkg_c)[0];
    assert_ne!(thing_b, thing_c);
    assert_ne!(class_tag(thing_b), class_tag(thing_c));
    assert_eq!(class_tag_at(prog, host_types), Some(class_tag(thing_b)));
    assert_eq!(class_tag_at(prog, host_types + 1), Some(class_tag(thing_c)));
    let make_of = |pkg: ThinPtr<PackageObject>| {
        let pkg = unsafe { pkg.as_ref() };
        let functions = unsafe { pkg.free_functions.as_slice_unchecked() };
        functions[0].value
    };
    let (make_b, make_c) = (make_of(pkg_b), make_of(pkg_c));
    assert_ne!(make_b, make_c);
    assert_eq!(
        prog.dynamic_packages().loaded_packages(),
        vec![(b.package_id, pkg_b), (c.package_id, pkg_c)]
    );

    let b_mount = vec![("b".to_owned(), unsafe { pkg_b.cast::<Object>() })];
    let d = unsafe { graft_scion(w, &build_thing_scion("dyn_d", "b", true), &b_mount, false) }
        .expect("d grafts");
    let data = unsafe { d.arena.as_ref() }
        .sections()
        .data
        .range_in(d.arena)
        .start as *const u64;
    assert_eq!(
        unsafe { data.read_unaligned() },
        thing_b.addr().as_ptr().addr() as u64
    );
    assert_eq!(
        unsafe { data.add(1).read_unaligned() },
        make_b.addr().as_ptr().addr() as u64
    );
    assert_ne!(class_entries(d.packages[0])[0].1, thing_b);
    assert_eq!(class_entries(pkg_b), vec![("Thing".to_owned(), thing_b)]);
}

#[test]
fn graft_scion_rejects_a_dependency_that_is_not_mounted() {
    let mut host = setup_host();
    let app_mount = vec![("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() })];
    let w = &mut *host.worker;
    let scion = build_thing_scion("dyn_b", "app", false);

    let err = unsafe { graft_scion(w, &scion, &[], false) }.unwrap_err();
    assert!(matches!(err, GraftError::MissingDirectMount { edge } if edge == "app"));
    assert!(program(w).dynamic_packages().loaded_packages().is_empty());

    unsafe { graft_scion(w, &scion, &app_mount, false) }
        .expect("the same scion grafts once its dependency is mounted");
}

#[test]
fn staged_graft_is_hidden_until_published_and_keeps_lexical_lookup() {
    let mut host = setup_host();
    let app_mount = vec![("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() })];
    let w = &mut *host.worker;
    let prog = program(w);
    let registry = prog.dynamic_packages();

    let failed = unsafe {
        graft_scion(
            w,
            &build_thing_scion("dyn_failed", "app", false),
            &app_mount,
            true,
        )
    }
    .expect("staged graft");
    let failed_pkg = failed.packages[0];
    assert!(registry.loaded_packages().is_empty());
    assert_eq!(
        prog.package_by_runtime_id(failed.package_id),
        Some(failed_pkg)
    );

    let ok = unsafe {
        graft_scion(
            w,
            &build_thing_scion("dyn_ok", "app", false),
            &app_mount,
            true,
        )
    }
    .expect("second staged graft");
    assert_ne!(ok.package_id, failed.package_id);
    assert!(registry.loaded_packages().is_empty());
    registry.publish_package(ok.package_id, ok.packages[0]);
    assert_eq!(
        registry.loaded_packages(),
        vec![(ok.package_id, ok.packages[0])]
    );
}

#[test]
fn repeated_loads_extend_the_rule_table_of_a_host_interface_in_place() {
    use std::sync::atomic::{AtomicBool, Ordering};

    const LOADS: usize = 200;
    let mut host = setup_host();
    let app_mount = vec![("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() })];
    let describe = host.host_describe_iface;
    let w = &mut *host.worker;
    let scion = build_dyn_a_scion();
    let rules = || {
        let table = unsafe { describe.as_ref() }.dynamic_rules().load();
        table.map(|table| (table, unsafe { table.as_ref() }.rules()))
    };

    let mut tables = Vec::new();
    let mut newest = Vec::new();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let mut seen = 0;
                while !done.load(Ordering::Acquire) {
                    let Some((_, rules)) = rules() else { continue };
                    assert!(seen <= rules.len(), "a rule disappeared");
                    seen = rules.len();
                    for rule in rules {
                        assert_eq!(unsafe { rule.as_ref() }.interface, describe);
                    }
                }
            });
        }
        for load in 1..=LOADS {
            unsafe { graft_scion(w, &scion, &app_mount, false) }.expect("grafts");
            let (table, rules) = rules().expect("the load added a rule");
            assert_eq!(rules.len(), load);
            newest.push(rules[load - 1]);
            assert_eq!(rules, newest, "rules stay in load order");
            if tables.last() != Some(&table) {
                tables.push(table);
            }
        }
        done.store(true, Ordering::Release);
    });
    assert!(
        tables.len() <= 9,
        "{LOADS} loads made {} rule tables",
        tables.len()
    );
}

fn resolve_first_method(
    w: &mut OSWorker,
    receiver: Value,
    iface: ThinPtr<InterfaceObject>,
) -> *const c_void {
    let mut frame = [Value::NULL; 16];
    let mut out_frame = bex2_abi::VirtualFrameArgs {
        count: 0,
        appended: 0,
        spilled: AbiPtr::default(),
    };
    unsafe {
        bex2_runtime::ops::resolve_virtual_trampoline(
            w,
            receiver,
            Some(iface),
            ptr::null(),
            0,
            0,
            frame.as_mut_ptr(),
            frame.len(),
            &raw mut out_frame,
        )
    }
}

/// A worker that takes a freed worker's address must not take its cache state:
/// the first program's package load does not count for the second program's.
#[test]
fn a_package_load_invalidates_a_worker_that_reuses_a_freed_workers_address() {
    let load = |host: &mut TestHost| {
        let modules = vec![("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() })];
        unsafe { graft_scion(&mut host.worker, &build_dyn_a_scion(), &modules, false) }.unwrap();
    };
    let mut first = setup_host();
    load(&mut first);
    let target = new_instance(&mut first.worker, first.host_target_class);
    let describe = first.host_describe_iface;
    resolve_first_method(&mut first.worker, target, describe);

    // The second program's worker is made right after the first's is freed, so
    // it normally takes its address.
    let mut second = setup_host();
    let runtime = Arc::clone(second.worker.runtime());
    drop(std::mem::replace(
        &mut second.worker,
        OSWorker::new(Arc::clone(&runtime)),
    ));
    drop(first.worker);
    second.worker = OSWorker::new(runtime);
    let describe = second.host_describe_iface;
    let target = new_instance(&mut second.worker, second.host_target_class);
    let answer = dummy_host_fn as *const c_void;
    assert_eq!(
        resolve_first_method(&mut second.worker, target, describe),
        answer
    );

    // No legal package changes an answer the host already has, so make the
    // remembered one wrong: only a cleared cache gives the right one again.
    let cache = second.worker.ext.virtual_cache.get_mut();
    assert_eq!(cache.len(), 1);
    for remembered in cache.values_mut() {
        remembered.entry = dummy_method_fn as *const c_void as usize;
    }
    load(&mut second);
    let target = new_instance(&mut second.worker, second.host_target_class);
    assert_eq!(
        resolve_first_method(&mut second.worker, target, describe),
        answer
    );
}
