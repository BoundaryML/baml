//! End-to-end integration tests for [`bex2_runtime::graft::graft_scion`].

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{
    any::Any,
    convert::Infallible,
    ffi::c_void,
    ptr,
    sync::{Arc, Mutex},
};

use bex2_abi::{
    ArenaDefinition, ArenaImage, DependencyItemKind, HostSymbol, ImageDependency,
    ImageDependencyId, ImageLayout, OSWorker, Runtime, RuntimeAbi, Scion, ScionArch, ScionCode,
    StaticClassDesc, StaticEnumDesc, StaticEnumVariantDesc, StaticFuncDesc, StaticGlobalDesc,
    StaticInterfaceDesc, StaticLangPackage, StaticPackageDesc, StaticPackageKind,
    StaticProgramMetadata, StaticRuntimeTables, StaticTypeAliasDesc, StaticTypeDesc,
    StaticWellKnown,
};
use bex2_heap::StackMaps;
use bex2_heap_types::{
    AbiMutPtr, AbiPtr, BakedGlobalSlotRecipe, BakedPtr, BakedTag, CalleeLayout,
    ClassAttributesRecipe, ClassKind, ClassObject, ClassObjectRecipe, Definition, EdgeKind,
    EdgeRecipe, EnumObject, FixupValue, FunctionIdentityRecipe, ImplRuleObjectRecipe,
    InterfaceObject, LocalNameRecipe, MapEntry, MapEntryRecipe, MethodImplRecipe, Object, OwnArena,
    PackageKindRecipe, PackageObject, PackageObjectRecipe, Place, RawFunctionObject,
    RawFunctionObjectRecipe, RustPayloadKind, StringObject, Symbol, ThinPtr, TypeDesc, TypeObject,
    Value,
};
use bex2_runtime::{
    graft::{
        GraftError, WasmScionHost, commit_prepared_scion, forward_wasm_instantiate, graft_scion,
        prepare_scion,
    },
    ops::resolve_interface_rule,
    static_materialize::{MaterializedProgram, materialize_static_metadata},
};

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

/// Builds a host program with:
/// - pkg 0: `baml` (`Language(Baml)`)
/// - pkg 1: `leaf` (left leaf) — declares `sub::Point` (tag 200), enum `sub::Color::{Red}`,
///   method `sub::Point::score`, free fn `sub::helper`, alias `sub::Alias`, global `sub::G` (slot 1)
/// - pkg 2: `leaf` (right leaf, SAME `claimed_name` as pkg 1!) — declares `sub::Point` (tag 201), global `sub::G` (slot 2)
/// - pkg 3: `mid` — edges `("left", 1)` and `("right", 2)`
/// - pkg 4: `app` (root) — declares `Target` (tag 202) and interface `Describe` (tag 203)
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
            ..Default::default()
        }],
        type_aliases: vec![StaticTypeAliasDesc {
            pkg_idx: 1,
            name: "Alias".to_owned(),
            namespace_path: Some("sub".to_owned()),
            type_tag: 205,
            def_ty_idx: 0,
        }],
        types: vec![StaticTypeDesc::Int],
        functions: vec![
            StaticFuncDesc {
                pkg_idx: 1,
                name: "helper".to_owned(),
                namespace: Some("sub".to_owned()),
                entry_fn_ptr_idx: 0,
                is_free_export: true,
                ..Default::default()
            },
            StaticFuncDesc {
                pkg_idx: 1,
                name: "score".to_owned(),
                namespace: Some("sub".to_owned()),
                entry_fn_ptr_idx: 1,
                is_free_export: false,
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

fn build_cross_package_scion(code: ScionCode, host_app_edge: &str) -> Scion {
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
        class: Symbol::External(host_target_sym),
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
            capture_count: 0,
            body_required_type_args: 0,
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
            attrs: ClassAttributesRecipe {
                description: None,
                alias: None,
                stream_done: false,
                redact: false,
                other: (),
            },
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
fn graft_scion_resolves_cross_namespace_diamond_transitive_and_rollback() {
    let mut host = setup_host();

    let scion = build_cross_package_scion(
        ScionCode::Native {
            arch: host_arch(),
            stack_maps: vec![],
        },
        "app",
    );
    let encoded = borsh::to_vec(&scion).unwrap();
    let decoded: Scion = borsh::from_slice(&encoded).unwrap();
    assert_eq!(decoded, scion);

    let direct_mounts = vec![
        ("mid".to_owned(), unsafe { host.mid_pkg.cast::<Object>() }),
        ("app".to_owned(), unsafe { host.root_pkg.cast::<Object>() }),
    ];

    let grafted = unsafe { graft_scion(&mut host.worker, &decoded, &direct_mounts, true, None) }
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

    assert_ne!(read_u64(32), 0); // sub::Color::Red
    assert_ne!(read_u64(40), 0); // sub::Alias
    assert_eq!(read_u64(48), (dummy_host_fn as *const ()).addr() as u64);
    assert_eq!(read_u64(56), (dummy_method_fn as *const ()).addr() as u64);
    assert_eq!(read_u32(64), 1); // left leaf sub::G
    assert_eq!(read_u32(68), 2); // right leaf sub::G
    assert_eq!(read_u32(72), grafted.global_base);
    assert_eq!(
        unsafe { dyn_pkg_ref.global_slots.as_slice_unchecked() }[0].value,
        grafted.global_base
    );
    assert_ne!(read_u64(80), 0); // LangPackage::Baml

    let target_val = unsafe {
        let mut out = Value::NULL;
        bex2_runtime::alloc_abi::baml_rt_alloc_instance(
            ptr::from_mut(&mut *host.worker).cast(),
            host.host_target_class.addr().as_ptr().cast(),
            &raw mut out,
        );
        out
    };
    let rule =
        unsafe { resolve_interface_rule(&host.worker, target_val, host.host_describe_iface) }
            .expect("grafted rule for host interface Describe on Target should resolve");
    assert_eq!(unsafe { (&*rule).owner }, dyn_pkg);
    assert_eq!(unsafe { (&*rule).interface_type_tag.raw() }, 203);

    let prog = unsafe {
        &*host
            .worker
            .runtime()
            .static_program()
            .cast::<MaterializedProgram>()
    };
    prog.dynamic_packages().rollback_package(grafted.package_id);
    assert!(
        unsafe { resolve_interface_rule(&host.worker, target_val, host.host_describe_iface) }
            .is_none(),
        "rollback must remove dynamic rule targeting preexisting host class"
    );
}

type WasmCallLog = Arc<Mutex<Vec<(u32, u32, u32, u32, Vec<u8>)>>>;

struct MockWasmHost {
    recorded: WasmCallLog,
}

impl WasmScionHost for MockWasmHost {
    fn reserve_code(
        &mut self,
        table_len: u32,
        _site_table: &[u8],
    ) -> Result<(u32, u32, Box<dyn Any + Send + Sync>), String> {
        assert_eq!(table_len, 7);
        Ok((500, 900, Box::new(())))
    }

    fn instantiate(
        &mut self,
        wasm_bytes: &[u8],
        ro_base: u32,
        data_base: u32,
        table_base: u32,
        site_base: u32,
    ) -> Result<(), String> {
        self.recorded.lock().unwrap().push((
            ro_base,
            data_base,
            table_base,
            site_base,
            wasm_bytes.to_vec(),
        ));
        Ok(())
    }
}

#[test]
fn graft_scion_wasm_forwards_all_four_bases() {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let mut wasm_host = MockWasmHost {
        recorded: recorded.clone(),
    };
    let wasm = b"\0asm\x01\0\0\0";
    forward_wasm_instantiate(&mut wasm_host, wasm, 0x0010_0000, 0x0020_0000, 500, 900)
        .expect("representable 32-bit bases must forward cleanly");
    let calls = recorded.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, 0x0010_0000, "ro_base");
    assert_eq!(calls[0].1, 0x0020_0000, "data_base");
    assert_eq!(calls[0].2, 500, "table_base");
    assert_eq!(calls[0].3, 900, "site_base");
    assert_eq!(calls[0].4, wasm);
}

#[test]
fn graft_scion_wasm_rejects_u32_overflow_bases() {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let mut wasm_host = MockWasmHost {
        recorded: recorded.clone(),
    };
    let wasm = b"\0asm\x01\0\0\0";
    let overflow = u64::from(u32::MAX) + 1;

    let err_ro = forward_wasm_instantiate(&mut wasm_host, wasm, overflow, 0x0020_0000, 500, 900)
        .unwrap_err();
    assert!(matches!(err_ro, GraftError::InvalidExtents));

    let err_data = forward_wasm_instantiate(&mut wasm_host, wasm, 0x0010_0000, overflow, 500, 900)
        .unwrap_err();
    assert!(matches!(err_data, GraftError::InvalidExtents));

    assert!(
        recorded.lock().unwrap().is_empty(),
        "overflowing bases must never invoke instantiate"
    );
}

#[test]
fn prepare_scion_wasm_reserves_table_and_reclaims_uncommitted_globals() {
    let mut host = setup_host();

    let scion = build_cross_package_scion(
        ScionCode::Wasm {
            wasm_bytes: b"\0asm\x01\0\0\0".to_vec(),
            table_len: 7,
            site_table: vec![],
        },
        "app",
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

    // Prepare and drop without committing: `Runtime::globals` must not have grown,
    // and the reserved global slot must be reclaimed for the next graft.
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

    // Second prepare + commit must reuse the reclaimed global slot (`initial_globals_len`).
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
    assert_eq!(grafted.global_base as usize, initial_globals_len);
    assert_eq!(
        host.worker.runtime().globals_raw_parts().1,
        initial_globals_len + 1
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
    );
    let mut abi_bytes = borsh::to_vec(&scion.runtime_abi).unwrap();
    abi_bytes[0] ^= 0xff;
    scion.runtime_abi = borsh::from_slice(&abi_bytes).unwrap();

    let err = unsafe { graft_scion(&mut host.worker, &scion, &[], false, None) }.unwrap_err();
    assert!(matches!(err, GraftError::RuntimeAbiMismatch { .. }));
}
