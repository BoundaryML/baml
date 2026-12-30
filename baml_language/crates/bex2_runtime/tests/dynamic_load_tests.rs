//! Merge-mode registration of packages loaded at run time
//! ([`bex2_runtime::dynamic`]). Runs under both execution models.

#![allow(unsafe_code, clippy::cast_ptr_alignment)]

use std::{ffi::c_void, ptr};

use bex2_abi::{
    CLASS_HOOK_TO_STRING, OSWorker, Runtime, StaticClassDesc, StaticFuncDesc, StaticGlobalDesc,
    StaticImplRuleDesc, StaticInterfaceDesc, StaticLangPackage, StaticLinkKeys, StaticPackageDesc,
    StaticPackageKind, StaticProgramMetadata, StaticRuntimeTables, StaticTypeDesc,
};
use bex2_heap::StackMaps;
use bex2_heap_types::{
    AbiMutPtr, AbiPtr, ClassObject, EnumObject, InterfaceObject, PackageObject, RawFunctionObject,
    StringObject, ThinPtr, TypeObject, Value,
};
use bex2_runtime::{
    dynamic::{
        DynamicModule, LoadError, register_dynamic_program, register_dynamic_program_with_publish,
    },
    materialize_static_metadata,
    native_abi::baml_native_rt_alloc_instance_by_class,
    ops::resolve_interface_rule,
};

unsafe extern "C" fn dummy_a(_w: *mut c_void, _argv: *const Value, _out: *mut Value) {}
unsafe extern "C" fn dummy_b(_w: *mut c_void, _argv: *const Value, _out: *mut Value) {}
unsafe extern "C" fn dummy_c(_w: *mut c_void, _argv: *const Value, _out: *mut Value) {}

const TAG_SHARED: u64 = 100;
const TAG_DESCRIBE: u64 = 300;

/// The writable tables a module's registration fills, kept alive with it.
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

fn pkg(name: &str) -> StaticPackageDesc {
    StaticPackageDesc {
        kind: StaticPackageKind::Ordinary,
        name: name.to_owned(),
        version: "0.0.0".to_owned(),
        ..Default::default()
    }
}

fn baml_pkg() -> StaticPackageDesc {
    StaticPackageDesc {
        kind: StaticPackageKind::Language(StaticLangPackage::Baml),
        name: "baml".to_owned(),
        version: "0.0.0".to_owned(),
        ..Default::default()
    }
}

fn class(pkg_idx: u32, name: &str, tag: u64) -> StaticClassDesc {
    StaticClassDesc {
        pkg_idx,
        name: name.to_owned(),
        type_tag: tag,
        ..Default::default()
    }
}

fn func(pkg_idx: u32, name: &str, entry: u32, free: bool) -> StaticFuncDesc {
    StaticFuncDesc {
        pkg_idx,
        name: name.to_owned(),
        entry_fn_ptr_idx: entry,
        is_free_export: free,
        is_macro: false,
        ..Default::default()
    }
}

fn global(pkg_idx: u32, name: &str, slot: u32) -> StaticGlobalDesc {
    StaticGlobalDesc {
        pkg_idx,
        name: name.to_owned(),
        slot,
        namespace_path: None,
    }
}

/// `app` (id 0) declares class `Shared`, interface `Describe` with a rule for
/// `Shared`, function `describe_shared`, and global `counter` (slot 0).
fn host_meta() -> StaticProgramMetadata {
    StaticProgramMetadata {
        root_package_idx: 0,
        packages: vec![pkg("app"), baml_pkg()],
        classes: vec![class(0, "Shared", TAG_SHARED)],
        interfaces: vec![StaticInterfaceDesc {
            pkg_idx: 0,
            name: "Describe".to_owned(),
            type_tag: TAG_DESCRIBE,
            method_names: vec!["describe".to_owned()],
            default_fn_indices: vec![None],
            impl_rules: vec![StaticImplRuleDesc {
                owner_pkg_idx: 0,
                for_ty_idx: 0,
                method_fn_indices: vec![Some(0)],
                ..Default::default()
            }],
            ..Default::default()
        }],
        types: vec![StaticTypeDesc::Class(0, vec![])],
        functions: vec![func(0, "describe_shared", 0, true)],
        globals: vec![global(0, "counter", 0)],
        ..Default::default()
    }
}

fn host_keys() -> StaticLinkKeys {
    StaticLinkKeys {
        packages: vec![0, 1],
        defines: vec![0, 1],
        functions: vec![Some((0, 0))],
        impl_rules: vec![vec![(0, 0)]],
        type_index_base: 0,
    }
}

struct Host {
    worker: Box<OSWorker>,
    shared: ThinPtr<ClassObject>,
    describe: ThinPtr<InterfaceObject>,
    describe_shared: *const RawFunctionObject,
    _tables: Box<Tables>,
}

fn host() -> Host {
    let meta = host_meta();
    let bytes = borsh::to_vec(&meta).unwrap();
    let tables = Tables::new(&meta);
    let fn_ptrs = [dummy_a as *const u8];
    let program = unsafe { materialize_static_metadata(&bytes, &fn_ptrs, &tables.raw) };
    let runtime = Runtime::new(1, StackMaps::default(), ptr::null());
    let program = Box::leak(Box::new(program));
    program.dynamic_packages().set_host_link_keys(host_keys());
    unsafe { runtime.set_static_program(ptr::from_mut(program).cast()) };
    let worker = OSWorker::new(runtime);
    Host {
        worker,
        shared: tables.classes[0].unwrap(),
        describe: tables.ifaces[0].unwrap(),
        describe_shared: tables.funcs[0],
        _tables: tables,
    }
}

/// A loaded module's inputs, kept alive for the test.
struct Module {
    bytes: Vec<u8>,
    keys: StaticLinkKeys,
    tables: Box<Tables>,
    fn_ptrs: Vec<*const u8>,
}

impl Module {
    fn new(meta: &StaticProgramMetadata, keys: StaticLinkKeys, fn_ptrs: Vec<*const u8>) -> Self {
        let bytes = borsh::to_vec(meta).unwrap();
        let tables = Tables::new(meta);
        Self {
            bytes,
            keys,
            tables,
            fn_ptrs,
        }
    }

    fn load(
        &self,
        w: &mut OSWorker,
        package_id: u32,
        globals_end: u32,
    ) -> Result<ThinPtr<PackageObject>, LoadError> {
        let module = DynamicModule {
            meta_bytes: &self.bytes,
            fn_ptrs: &self.fn_ptrs,
            tables: &self.tables.raw,
            keys: &self.keys,
            package_id,
            globals_end,
            surface: Some(format!("surface of {package_id}").into_bytes().into()),
        };
        unsafe { register_dynamic_program(w, module) }.map(|p| p.package)
    }
}

/// Package `dyn_a` (id 2), compiled against `app`: class `NewA` (tag 1000)
/// with a `to_string` hook, a rule `Describe for NewA`, a new interface
/// `Greet` (tag 1001) with a rule for the host class `Shared`, and global
/// `total` (slot 1).
fn module_a(type_index_base: u32) -> Module {
    let mut new_a = class(1, "NewA", 1000);
    new_a.methods = vec![(CLASS_HOOK_TO_STRING.to_owned(), 3)];
    let meta = StaticProgramMetadata {
        root_package_idx: 1,
        packages: vec![pkg("app"), pkg("dyn_a")],
        classes: vec![class(0, "Shared", TAG_SHARED), new_a],
        interfaces: vec![
            StaticInterfaceDesc {
                pkg_idx: 0,
                name: "Describe".to_owned(),
                type_tag: TAG_DESCRIBE,
                method_names: vec!["describe".to_owned()],
                default_fn_indices: vec![None],
                impl_rules: vec![
                    StaticImplRuleDesc {
                        owner_pkg_idx: 0,
                        for_ty_idx: 0,
                        method_fn_indices: vec![Some(0)],
                        ..Default::default()
                    },
                    StaticImplRuleDesc {
                        owner_pkg_idx: 1,
                        for_ty_idx: 1,
                        method_fn_indices: vec![Some(1)],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            StaticInterfaceDesc {
                pkg_idx: 1,
                name: "Greet".to_owned(),
                type_tag: 1001,
                method_names: vec!["greet".to_owned()],
                default_fn_indices: vec![None],
                impl_rules: vec![StaticImplRuleDesc {
                    owner_pkg_idx: 1,
                    for_ty_idx: 0,
                    method_fn_indices: vec![Some(2)],
                    ..Default::default()
                }],
                ..Default::default()
            },
        ],
        types: vec![
            StaticTypeDesc::Class(0, vec![]),
            StaticTypeDesc::Class(1, vec![]),
        ],
        functions: vec![
            func(0, "describe_shared", 0, true),
            func(1, "describe_new_a", 1, true),
            func(1, "greet_shared", 2, true),
            func(1, "NewA.$to_string", 3, false),
        ],
        globals: vec![global(0, "counter", 0), global(1, "total", 1)],
        ..Default::default()
    };
    let keys = StaticLinkKeys {
        packages: vec![0, 2],
        defines: vec![2],
        functions: vec![Some((0, 0)), Some((2, 0)), Some((2, 1)), None],
        impl_rules: vec![vec![(0, 0), (2, 0)], vec![(2, 1)]],
        type_index_base,
    };
    Module::new(
        &meta,
        keys,
        vec![
            dummy_a as *const u8,
            dummy_b as *const u8,
            dummy_c as *const u8,
            dummy_c as *const u8,
        ],
    )
}

/// Package `id` with one class of tag `tag` and one free function, compiled
/// against `app` only.
fn standalone_module(id: u32, tag: u64, type_index_base: u32) -> Module {
    let meta = StaticProgramMetadata {
        root_package_idx: 1,
        packages: vec![pkg("app"), pkg(&format!("dyn_{id}"))],
        classes: vec![class(1, "Thing", tag)],
        types: vec![StaticTypeDesc::Class(0, vec![])],
        functions: vec![func(1, "make", 0, true)],
        ..Default::default()
    };
    let keys = StaticLinkKeys {
        packages: vec![0, id],
        defines: vec![id],
        functions: vec![Some((id, 0))],
        impl_rules: vec![],
        type_index_base,
    };
    Module::new(&meta, keys, vec![dummy_b as *const u8])
}

fn new_instance(w: &mut OSWorker, cls: ThinPtr<ClassObject>) -> Value {
    let mut out = Value::NULL;
    unsafe {
        baml_native_rt_alloc_instance_by_class(
            w,
            cls.addr().as_ptr().cast::<u8>().cast_const(),
            ptr::null(),
            0,
            &raw mut out,
        );
    }
    out
}

fn program(w: &OSWorker) -> &'static bex2_runtime::MaterializedProgram {
    unsafe {
        &*w.runtime()
            .static_program()
            .cast::<bex2_runtime::MaterializedProgram>()
    }
}

fn class_names(pkg: ThinPtr<PackageObject>) -> Vec<String> {
    let pkg = unsafe { pkg.as_ref() };
    unsafe { pkg.classes.as_slice_unchecked() }
        .iter()
        .map(|entry| entry.key.name.to_string())
        .collect()
}

#[test]
fn merge_registration_binds_shared_declarations_and_creates_new_ones() {
    let mut host = host();
    let w = &mut *host.worker;
    w.set_global(0, Value::int(7));

    let host_types = u32::try_from(program(w).types().len()).unwrap();
    let a = module_a(host_types);
    let pkg_a = a.load(w, 2, 2).expect("module a loads");

    // Shared declarations are the host's objects.
    assert_eq!(a.tables.classes[0], Some(host.shared));
    assert_eq!(a.tables.ifaces[0], Some(host.describe));
    assert_eq!(a.tables.funcs[0], host.describe_shared);

    // New declarations exist and belong to the new package.
    let new_a = a.tables.classes[1].expect("NewA");
    assert_ne!(new_a, host.shared);
    let new_a_ref = unsafe { new_a.as_ref() };
    assert_eq!(*new_a_ref.package(), Some(pkg_a));
    assert_eq!(class_names(pkg_a), vec!["NewA".to_owned()]);
    let pkg_ref = unsafe { pkg_a.as_ref() };
    assert_eq!(&*pkg_ref.claimed_name, "dyn_a");
    assert_eq!(
        pkg_ref.surface.get().map(|s| s.bytes().to_vec()),
        Some(b"surface of 2".to_vec())
    );
    // The host package is unchanged.
    let app = program(w).root_package().unwrap();
    assert_eq!(class_names(app), vec!["Shared".to_owned()]);

    // Packages by runtime id.
    assert_eq!(program(w).package_by_runtime_id(0), Some(app));
    assert_eq!(program(w).package_by_runtime_id(2), Some(pkg_a));
    assert_eq!(program(w).package_by_runtime_id(3), None);

    // Dispatch across the boundary, both directions.
    let a_val = new_instance(w, new_a);
    let rule = unsafe { resolve_interface_rule(w, a_val, host.describe) }
        .expect("NewA implements the host interface Describe");
    let rule = unsafe { &*rule };
    assert_eq!(
        unsafe { rule.owner.as_ref() }.claimed_name.to_string(),
        "dyn_a"
    );
    let shared_val = new_instance(w, host.shared);
    assert!(unsafe { resolve_interface_rule(w, shared_val, host.describe) }.is_some());
    let greet = a.tables.ifaces[1].expect("Greet");
    assert!(
        unsafe { resolve_interface_rule(w, shared_val, greet) }.is_some(),
        "the host class Shared implements the dynamic interface Greet"
    );
    assert!(unsafe { resolve_interface_rule(w, a_val, greet) }.is_none());

    // Hooks of the new class are found by tag.
    let hooks = program(w).class_hooks(*new_a_ref.type_tag());
    assert_eq!(hooks.to_string, Some(dummy_c as *const u8));

    // Globals grew and kept their values.
    assert_eq!(w.runtime().globals_raw_parts().1, 2);
    assert_eq!(w.get_global(0).as_int(), Some(7));
    w.set_global(1, Value::int(9));
    assert_eq!(w.get_global(1).as_int(), Some(9));
    assert_eq!(w.get_global(0).as_int(), Some(7));

    // Type indices past the host's resolve to the module's types.
    let ty = program(w)
        .type_object(host_types as usize + 1)
        .expect("type of NewA");
    assert_eq!(ty.addr().as_ptr().cast_const(), a.tables.types[1].cast());
    assert!(program(w).type_object(host_types as usize + 2).is_none());
}

#[test]
fn independent_packages_do_not_collide_and_a_third_mounts_one() {
    let mut host = host();
    let w = &mut *host.worker;
    let base = u32::try_from(program(w).types().len()).unwrap();

    let b = standalone_module(3, 2000, base);
    let c = standalone_module(4, 2001, base + 1);
    let pkg_b = b.load(w, 3, 1).expect("b loads");
    let pkg_c = c.load(w, 4, 1).expect("c loads");
    assert_ne!(pkg_b, pkg_c);
    let thing_b = b.tables.classes[0].unwrap();
    let thing_c = c.tables.classes[0].unwrap();
    assert_ne!(thing_b, thing_c);
    assert_ne!(b.tables.funcs[0], c.tables.funcs[0]);
    assert_eq!(
        program(w)
            .dynamic_packages()
            .loaded_packages()
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );

    // `d` (id 5) is compiled against `b`: it describes b's class and function.
    let meta = StaticProgramMetadata {
        root_package_idx: 2,
        packages: vec![pkg("app"), pkg("dyn_3"), pkg("dyn_5")],
        classes: vec![class(1, "Thing", 2000), class(2, "Wrapper", 2002)],
        types: vec![
            StaticTypeDesc::Class(0, vec![]),
            StaticTypeDesc::Class(1, vec![]),
        ],
        functions: vec![func(1, "make", 0, true), func(2, "wrap", 1, true)],
        ..Default::default()
    };
    let keys = StaticLinkKeys {
        packages: vec![0, 3, 5],
        defines: vec![5],
        functions: vec![Some((3, 0)), Some((5, 0))],
        impl_rules: vec![],
        type_index_base: base + 2,
    };
    let d = Module::new(
        &meta,
        keys,
        vec![dummy_b as *const u8, dummy_c as *const u8],
    );
    let pkg_d = d.load(w, 5, 1).expect("d loads");
    assert_eq!(d.tables.classes[0], Some(thing_b));
    assert_eq!(d.tables.funcs[0], b.tables.funcs[0]);
    assert_eq!(class_names(pkg_d), vec!["Wrapper".to_owned()]);
    assert_eq!(class_names(pkg_b), vec!["Thing".to_owned()]);
}

#[test]
fn registration_rejects_unknown_and_duplicate_packages() {
    let mut host = host();
    let w = &mut *host.worker;
    let base = u32::try_from(program(w).types().len()).unwrap();

    let mut missing = standalone_module(6, 3000, base);
    missing.keys.packages = vec![99, 6];
    assert_eq!(missing.load(w, 6, 1), Err(LoadError::MissingPackage(99)));

    let first = standalone_module(7, 3001, base);
    first.load(w, 7, 1).expect("first load");
    let again = standalone_module(7, 3002, base + 1);
    assert_eq!(again.load(w, 7, 1), Err(LoadError::DuplicatePackage(7)));

    let overlapping = standalone_module(8, 3003, base);
    assert_eq!(
        overlapping.load(w, 8, 1),
        Err(LoadError::TypeIndexOverlap {
            base,
            end: base + 1
        })
    );
}

#[test]
fn staged_package_hidden_until_published_and_rollback_removes_it() {
    let mut host = host();
    let w = &mut *host.worker;
    let base = u32::try_from(program(w).types().len()).unwrap();

    // Register with `publish_immediately = false` (simulating pre-$init staging).
    let staged = standalone_module(21, 4000, base);
    let dyn_mod = DynamicModule {
        meta_bytes: &staged.bytes,
        fn_ptrs: &staged.fn_ptrs,
        tables: &staged.tables.raw,
        keys: &staged.keys,
        package_id: 21,
        globals_end: 1,
        surface: None,
    };
    let loaded =
        unsafe { register_dynamic_program_with_publish(w, dyn_mod, false) }.expect("staged load");

    // Must NOT be advertised in `loaded_packages()` before `$init` succeeds.
    assert!(
        program(w)
            .dynamic_packages()
            .loaded_packages()
            .iter()
            .all(|(id, _)| *id != 21),
        "uninitialized package must stay out of loaded_packages()"
    );
    assert!(
        program(w).dynamic_packages().package(21).is_none(),
        "uninitialized package must not be returned by package()"
    );
    assert_eq!(
        program(w).package_by_runtime_id(21),
        Some(loaded.package),
        "lexical lookup must resolve the staged package during `$init`"
    );

    // Simulating `$init` failure: rollback removes the package from published
    // discovery while preserving lexical `package_by_runtime_id` for any
    // callable carried by the thrown initializer exception.
    program(w).dynamic_packages().rollback_package(21);
    assert!(program(w).dynamic_packages().package(21).is_none());
    assert_eq!(
        program(w).package_by_runtime_id(21),
        Some(loaded.package),
        "rolled-back package must remain reachable by lexical lookup for escaped callables"
    );
    assert!(
        program(w)
            .dynamic_packages()
            .loaded_packages()
            .iter()
            .all(|(id, _)| *id != 21)
    );

    // Register a second package, then publish after `$init` succeeds.
    let ok_mod = standalone_module(22, 4001, base + 1);
    let dyn_mod2 = DynamicModule {
        meta_bytes: &ok_mod.bytes,
        fn_ptrs: &ok_mod.fn_ptrs,
        tables: &ok_mod.tables.raw,
        keys: &ok_mod.keys,
        package_id: 22,
        globals_end: 1,
        surface: None,
    };
    let loaded2 = unsafe { register_dynamic_program_with_publish(w, dyn_mod2, false) }
        .expect("staged load 2");
    assert!(program(w).dynamic_packages().package(22).is_none());
    program(w)
        .dynamic_packages()
        .publish_package(22, loaded2.package);
    assert_eq!(
        program(w).dynamic_packages().package(22),
        Some(loaded2.package)
    );
    assert!(
        program(w)
            .dynamic_packages()
            .loaded_packages()
            .iter()
            .any(|(id, p)| *id == 22 && *p == loaded2.package)
    );
    let _ = loaded;
}
