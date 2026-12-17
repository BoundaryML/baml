//! End-to-end tests for `baml_rust_workspace`:
//!
//! 1. Multi-crate full matrix (all 4 owners, all 4 `async x gc` modes, all 4 `throws`
//!    shapes, generics, split namespace/class across crates, Rust keyword escaping,
//!    cross-package dep `.bmeta` types + visible `is_panic` classes) verified with
//!    a real `cargo check --offline --workspace` on the generated `baml_native/`!
//! 2. Idempotent disk sync, preserving author edits in `Cargo.toml` and `crates/*`,
//!    and pruning stale `generated/bindings_*` + `generated/glue_*` directories.
//! 3. Strict mode rejecting non-owned types without `//rust:gc`.
//! 4. `external_crates` skipping `"baml_runtime"` scaffolds/glue.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use baml_base::{
    ClaimedIdentity, LangPackage, Name, RustDirective, RustDirectives, RustPayloadKind,
};
use baml_bcu::{
    BcuMeta, BcuModule, ExportedClassBody, ExportedFieldAttrs, ExportedType, FuncKey,
    FunctionThrowSets, LocalClassDecl, LocalClassField, LocalEnumDecl, LocalEnumVariant, LocalFunc,
    LocalTypeDecl, LocalTypeDef, PackageInterface, RustClassMeta, RustFnMeta, SymbolTable,
    TypeDefId, TypeDefRef,
    mir::{
        BuiltinKind, CallLayout, ClassCrossing, FunctionOrigin, MirFunction, MirFunctionKind,
        RuntimeSignature, RuntimeTy, TyTemplate,
    },
};
use baml_rust_workspace::{
    CodegenError, CodegenOptions, RuntimeDepSpec, generate_workspace, sync_workspace_to_disk,
};
use baml_type::{
    Ty, WireName,
    wire::{DepSlot, Digest, Locator},
};
use indexmap::IndexMap;
use tempfile::TempDir;

fn baml_native_rt_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .join("baml_native_rt")
}

fn default_test_opts() -> CodegenOptions {
    CodegenOptions {
        runtime_dep: RuntimeDepSpec::Path(baml_native_rt_path()),
        external_crates: BTreeSet::new(),
        emit_scaffolds: true,
        implicit_gc_fallback: false,
        lang_package: None,
    }
}

fn run_cargo_check_offline(native_dir: &Path) {
    // Seed the generated workspace with the repo's Cargo.lock so `--offline`
    // resolves exact cached crate versions instead of failing when crates.io
    // publishes newer semver-compatible patches not present in the offline cache.
    let workspace_lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    fs::copy(&workspace_lock, native_dir.join("Cargo.lock")).unwrap_or_else(|e| {
        panic!(
            "failed to copy {} into {}: {e}",
            workspace_lock.display(),
            native_dir.display()
        )
    });

    let target_dir = native_dir.join("target");
    let output = Command::new("cargo")
        .arg("check")
        .arg("--offline")
        .arg("--workspace")
        .current_dir(native_dir)
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("failed to invoke cargo");

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "cargo check --offline --workspace failed in {}\n--- STDOUT ---\n{stdout}\n--- STDERR ---\n{stderr}",
            native_dir.display()
        );
    }
}

fn make_field(name: &str, template: TyTemplate) -> LocalClassField {
    LocalClassField {
        name: Name::new(name),
        ty: RuntimeTy::Null,
        template,
        description: None,
        alias: None,
        docstring: None,
        skip: false,
        stream_done: false,
        must_exist: false,
        json_rename: None,
        json_flatten: false,
        json_fallback: false,
        json_omit_null: false,
        redact: false,
    }
}

fn make_class_decl(
    fields: Vec<LocalClassField>,
    rust: Option<RustClassMeta>,
    is_panic: bool,
    generic_param_count: u32,
) -> LocalClassDecl {
    LocalClassDecl {
        fields,
        description: None,
        alias: None,
        docstring: None,
        stream_done: false,
        redact: false,
        is_panic,
        declared_crossing: ClassCrossing::Fields,
        media: None,
        rust_type__vm_only: None,
        rust,
        generic_param_count,
        methods: Vec::new(),
        cleanup: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_rust_fn(
    key: FuncKey,
    crate_name: Option<&str>,
    directives: RustDirectives,
    param_names: &[&str],
    param_types: Vec<TyTemplate>,
    return_type: TyTemplate,
    throws_type: TyTemplate,
    type_param_names: &[&str],
) -> LocalFunc {
    let arity = param_names.len();
    let kind = if directives.has(RustDirective::Async) && !directives.has(RustDirective::Gc) {
        BuiltinKind::Io
    } else {
        BuiltinKind::Vm
    };
    LocalFunc {
        key,
        file: None,
        body: MirFunction {
            arity,
            span: None,
            kind: MirFunctionKind::Builtin {
                kind,
                native_key__vm_only: None,
                rust: Some(RustFnMeta {
                    crate_name: crate_name.map(Name::new),
                    directives,
                }),
            },
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::default(),
            signature: Some(RuntimeSignature {
                param_names: param_names.iter().map(|s| (*s).to_string()).collect(),
                param_types,
                param_has_default: vec![false; arity],
                return_type,
                throws_type,
                docstring: None,
                display_type_params: Vec::new(),
                type_param_names: type_param_names.iter().map(|s| (*s).to_string()).collect(),
                generic_param_bounds: Vec::new(),
                display_param_types: Vec::new(),
                display_return_type: String::new(),
            }),
            origin: FunctionOrigin::default(),
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        },
    }
}

fn make_baml_prelude_meta() -> BcuMeta {
    let mut types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<WireName>>> = IndexMap::new();

    // `baml.panics.DivisionByZero` (is_panic = true, owned fields)
    let panics_ns = vec![Name::new("panics")];
    let mut panic_items = IndexMap::new();
    panic_items.insert(
        Name::new("DivisionByZero"),
        ExportedType::Class {
            qtn: WireName::qualified(
                DepSlot::SELF,
                panics_ns.clone(),
                Name::new("DivisionByZero"),
            ),
            body: ExportedClassBody::Fields(vec![(
                Name::new("message"),
                Ty::String,
                ExportedFieldAttrs::default(),
            )]),
            methods: Vec::new(),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: true,
        },
    );
    types.insert(panics_ns, panic_items);

    // `baml.http.Header` (plain class) and `baml.http.OpaqueBody` (`rust class`)
    let http_ns = vec![Name::new("http")];
    let mut http_items = IndexMap::new();
    http_items.insert(
        Name::new("Header"),
        ExportedType::Class {
            qtn: WireName::qualified(DepSlot::SELF, http_ns.clone(), Name::new("Header")),
            body: ExportedClassBody::Fields(vec![
                (Name::new("name"), Ty::String, ExportedFieldAttrs::default()),
                (
                    Name::new("value"),
                    Ty::String,
                    ExportedFieldAttrs::default(),
                ),
            ]),
            methods: Vec::new(),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: false,
        },
    );
    http_items.insert(
        Name::new("OpaqueBody"),
        ExportedType::Class {
            qtn: WireName::qualified(DepSlot::SELF, http_ns.clone(), Name::new("OpaqueBody")),
            body: ExportedClassBody::RustType(RustPayloadKind::HttpBody),
            methods: Vec::new(),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: false,
        },
    );
    types.insert(http_ns, http_items);

    BcuMeta {
        claimed: ClaimedIdentity {
            name: Some("baml".to_string()),
            ..ClaimedIdentity::default()
        },
        compiler_version: "0.0.0-test".to_string(),
        dependencies: Vec::new(),
        rows: PackageInterface {
            types,
            functions: IndexMap::new(),
            values: IndexMap::new(),
            throw_sets: FunctionThrowSets::default(),
            namespaces: BTreeSet::new(),
            impls: Vec::new(),
            reexports: IndexMap::new(),
        },
    }
}

fn make_dep_lib_meta() -> BcuMeta {
    let mut types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<WireName>>> = IndexMap::new();
    let mut root_items = IndexMap::new();
    root_items.insert(
        Name::new("Color"),
        ExportedType::Enum {
            qtn: WireName::qualified(DepSlot::SELF, vec![], Name::new("Color")),
            variants: vec![Name::new("Red"), Name::new("Green"), Name::new("Blue")],
        },
    );
    root_items.insert(
        Name::new("User"),
        ExportedType::Class {
            qtn: WireName::qualified(DepSlot::SELF, vec![], Name::new("User")),
            body: ExportedClassBody::Fields(vec![
                (Name::new("id"), Ty::Int, ExportedFieldAttrs::default()),
                (
                    Name::new("color"),
                    Ty::Enum(WireName::qualified(
                        DepSlot::SELF,
                        vec![],
                        Name::new("Color"),
                    )),
                    ExportedFieldAttrs::default(),
                ),
            ]),
            methods: Vec::new(),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: false,
        },
    );
    types.insert(vec![], root_items);

    BcuMeta {
        claimed: ClaimedIdentity {
            name: Some("acme_lib".to_string()),
            ..ClaimedIdentity::default()
        },
        compiler_version: "0.0.0-test".to_string(),
        dependencies: Vec::new(),
        rows: PackageInterface {
            types,
            functions: IndexMap::new(),
            values: IndexMap::new(),
            throw_sets: FunctionThrowSets::default(),
            namespaces: BTreeSet::new(),
            impls: Vec::new(),
            reexports: IndexMap::new(),
        },
    }
}

fn build_full_matrix_bcu() -> (BcuModule, BcuMeta, BcuMeta) {
    let baml_meta = make_baml_prelude_meta();
    let acme_meta = make_dep_lib_meta();

    // Local type defs:
    // 0: Point (plain class, with Rust keyword field `type`)
    // 1: ParseError (plain error class)
    // 2: OverflowError (plain error class)
    // 3: IoError (plain error class)
    // 4: Counter (`rust "fast" class`)
    // 5: Status (local enum with keyword variant `match`)
    // 6: Boxed<T> (generic plain class)
    // 7: LocalPanic (local is_panic = true class)
    // 8: RuntimeOnlyHandle (`rust "baml_runtime" class`)
    let point_tid = TypeDefId::new(0);
    let parse_err_tid = TypeDefId::new(1);
    let overflow_err_tid = TypeDefId::new(2);
    let io_err_tid = TypeDefId::new(3);
    let counter_tid = TypeDefId::new(4);
    let status_tid = TypeDefId::new(5);
    let boxed_tid = TypeDefId::new(6);
    let local_panic_tid = TypeDefId::new(7);
    let _rt_handle_tid = TypeDefId::new(8);

    // Imported type defs (starting at local_len = 9):
    // 9: baml.http.Header (DepSlot(1))
    // 10: baml.http.OpaqueBody (DepSlot(1))
    // 11: acme_lib.User (DepSlot(2))
    let header_tid = TypeDefId::new(9);
    let opaque_body_tid = TypeDefId::new(10);
    let user_tid = TypeDefId::new(11);

    let local_types = vec![
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("Point"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![
                    make_field("x", TyTemplate::Int),
                    make_field("y", TyTemplate::Int),
                    make_field("type", TyTemplate::String),
                ],
                None,
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("ParseError"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![make_field("msg", TyTemplate::String)],
                None,
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("OverflowError"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![make_field("limit", TyTemplate::Int)],
                None,
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("IoError"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![make_field("code", TyTemplate::Int)],
                None,
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![Name::new("math")],
            name: Name::new("Counter"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![],
                Some(RustClassMeta {
                    crate_name: Some(Name::new("fast")),
                }),
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("Status"),
            decl: LocalTypeDecl::Enum(LocalEnumDecl {
                variants: vec![
                    LocalEnumVariant {
                        name: Name::new("Ok"),
                        description: None,
                        alias: None,
                        docstring: None,
                        skip: false,
                        json_rename: None,
                    },
                    LocalEnumVariant {
                        name: Name::new("match"),
                        description: None,
                        alias: None,
                        docstring: None,
                        skip: false,
                        json_rename: None,
                    },
                ],
                description: None,
                alias: None,
                docstring: None,
            }),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("Boxed"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![make_field("inner", TyTemplate::TypeArgRef(0))],
                None,
                false,
                1,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("LocalPanic"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![make_field("detail", TyTemplate::String)],
                None,
                true,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("RuntimeOnlyHandle"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![],
                Some(RustClassMeta {
                    crate_name: Some(Name::new("baml_runtime")),
                }),
                false,
                0,
            )),
        },
    ];
    let _ = local_panic_tid;

    let imported_types = vec![
        TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![Name::new("http")],
            Name::new("Header"),
        )),
        TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![Name::new("http")],
            Name::new("OpaqueBody"),
        )),
        TypeDefRef::new(WireName::qualified(DepSlot(2), vec![], Name::new("User"))),
    ];

    let gc = RustDirectives::NONE.with(RustDirective::Gc);
    let async_only = RustDirectives::NONE.with(RustDirective::Async);
    let gc_async = gc.with(RustDirective::Async);

    let funcs = vec![
        // 1. Mode 1 (bare scalar): root free fn `gcd(a: int, b: int) -> int`
        make_rust_fn(
            FuncKey::Free(WireName::qualified(DepSlot::SELF, vec![], Name::new("gcd"))),
            None,
            RustDirectives::NONE,
            &["a", "b"],
            vec![TyTemplate::Int, TyTemplate::Int],
            TyTemplate::Int,
            TyTemplate::Never,
            &[],
        ),
        // 2. Mode 1 (owned sync + single concrete throws + dep types + keywords + collections)
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("parse"),
            )),
            None,
            RustDirectives::NONE,
            &["text", "raw", "type", "headers", "user", "status"],
            vec![
                TyTemplate::String,
                TyTemplate::Uint8Array,
                TyTemplate::Union(Box::new([TyTemplate::Int, TyTemplate::Null])),
                TyTemplate::List(Box::new(TyTemplate::Class(header_tid, Box::new([])))),
                TyTemplate::Class(user_tid, Box::new([])),
                TyTemplate::Enum(status_tid),
            ],
            TyTemplate::Class(point_tid, Box::new([])),
            TyTemplate::Class(parse_err_tid, Box::new([])),
            &[],
        ),
        // 3. Nested namespace `math` in crate `"default"` with multi-variant throws
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![Name::new("math")],
                Name::new("checked_add"),
            )),
            None,
            RustDirectives::NONE,
            &["a", "b"],
            vec![TyTemplate::Int, TyTemplate::Int],
            TyTemplate::Int,
            TyTemplate::Union(Box::new([
                TyTemplate::Class(parse_err_tid, Box::new([])),
                TyTemplate::Class(overflow_err_tid, Box::new([])),
            ])),
            &[],
        ),
        // 4. SAME namespace `math`, DIFFERENT crate `"fast"` (verifies split-namespace Option 1!)
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![Name::new("math")],
                Name::new("fast_mul"),
            )),
            Some("fast"),
            RustDirectives::NONE,
            &["a", "b"],
            vec![TyTemplate::Int, TyTemplate::Int],
            TyTemplate::Int,
            TyTemplate::Never,
            &[],
        ),
        // 5. Plain class `Point` static + `self` methods (split across `"default"` & `"fast"`!)
        make_rust_fn(
            FuncKey::Method {
                class: point_tid,
                name: Name::new("origin"),
            },
            None,
            RustDirectives::NONE,
            &[],
            vec![],
            TyTemplate::Class(point_tid, Box::new([])),
            TyTemplate::Never,
            &[],
        ),
        make_rust_fn(
            FuncKey::Method {
                class: point_tid,
                name: Name::new("dist_sq"),
            },
            Some("fast"),
            RustDirectives::NONE,
            &["self"],
            vec![TyTemplate::Class(point_tid, Box::new([]))],
            TyTemplate::Int,
            TyTemplate::Never,
            &[],
        ),
        // 6. `rust "fast" class math.Counter`: static `new` (-> Self), sync `inc` (&self), async `load` (&self)
        make_rust_fn(
            FuncKey::Method {
                class: counter_tid,
                name: Name::new("new"),
            },
            Some("fast"),
            RustDirectives::NONE,
            &["start"],
            vec![TyTemplate::Int],
            TyTemplate::Class(counter_tid, Box::new([])),
            TyTemplate::Never,
            &[],
        ),
        make_rust_fn(
            FuncKey::Method {
                class: counter_tid,
                name: Name::new("inc"),
            },
            Some("fast"),
            RustDirectives::NONE,
            &["self", "delta"],
            vec![
                TyTemplate::Class(counter_tid, Box::new([])),
                TyTemplate::Int,
            ],
            TyTemplate::Int,
            TyTemplate::Never,
            &[],
        ),
        make_rust_fn(
            FuncKey::Method {
                class: counter_tid,
                name: Name::new("load"),
            },
            Some("fast"),
            async_only,
            &["self", "tag"],
            vec![
                TyTemplate::Class(counter_tid, Box::new([])),
                TyTemplate::String,
            ],
            TyTemplate::String,
            TyTemplate::Class(io_err_tid, Box::new([])),
            &[],
        ),
        // 7. Mode 2 (`//rust:async`) free fn in crate `"http"`
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![Name::new("net")],
                Name::new("fetch_len"),
            )),
            Some("http"),
            async_only,
            &["url", "tags"],
            vec![
                TyTemplate::String,
                TyTemplate::Map {
                    key: Box::new(TyTemplate::String),
                    value: Box::new(TyTemplate::String),
                },
            ],
            TyTemplate::Int,
            TyTemplate::Class(io_err_tid, Box::new([])),
            &[],
        ),
        // 8. Mode 3 (`//rust:gc` sync) generic method on `Boxed<T>` + imported opaque `rust class`
        make_rust_fn(
            FuncKey::Method {
                class: boxed_tid,
                name: Name::new("replace"),
            },
            None,
            gc,
            &["self", "val", "body"],
            vec![
                TyTemplate::Class(boxed_tid, Box::new([TyTemplate::TypeArgRef(0)])),
                TyTemplate::TypeArgRef(0),
                TyTemplate::Class(opaque_body_tid, Box::new([])),
            ],
            TyTemplate::Null,
            TyTemplate::Never,
            &["T"],
        ),
        // 9. Mode 4 (`//rust:gc` + `//rust:async`) with `throws unknown` + `reflect.Type`
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("call_any"),
            )),
            None,
            gc_async,
            &["target_ty", "args"],
            vec![
                TyTemplate::Type,
                TyTemplate::Map {
                    key: Box::new(TyTemplate::String),
                    value: Box::new(TyTemplate::Unknown),
                },
            ],
            TyTemplate::Unknown,
            TyTemplate::Unknown,
            &[],
        ),
        // 10. `rust "baml_runtime"` function (to test `external_crates`)
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("rt_prim"),
            )),
            Some("baml_runtime"),
            RustDirectives::NONE,
            &["x"],
            vec![TyTemplate::Int],
            TyTemplate::Int,
            TyTemplate::Never,
            &[],
        ),
        // 11. `builtin function` compiler intrinsic (`rust: None`) — MUST be ignored by codegen!
        LocalFunc {
            key: FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("__intrinsic_ignored"),
            )),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Builtin {
                    kind: BuiltinKind::Intrinsic,
                    native_key__vm_only: None,
                    rust: None,
                },
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::default(),
                signature: None,
                origin: FunctionOrigin::default(),
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        },
    ];

    let bcu = BcuModule {
        meta_digest: Digest::default(),
        compiler_version: "0.0.0-test".to_string(),
        dependencies: vec![
            Locator::Prelude(LangPackage::Baml),
            Locator::Direct {
                edge: Name::new("acme_lib"),
                digest: Digest::default(),
            },
        ],
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::from_parts(local_types, imported_types),
        globals: SymbolTable::new(),
        funcs: SymbolTable::from_parts(funcs, Vec::new()),
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    };

    (bcu, baml_meta, acme_meta)
}

#[test]
fn multi_crate_full_matrix_generates_and_cargo_checks() {
    let (bcu, baml_meta, acme_meta) = build_full_matrix_bcu();
    let mut opts = default_test_opts();
    opts.external_crates.insert("baml_runtime".to_string());

    let ws = generate_workspace("my_pkg", &bcu, &[&baml_meta, &acme_meta], &opts)
        .expect("generate_workspace succeeded");

    // Verify expected generated crates (default, fast, http — NOT baml_runtime).
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/common_bindings/src/lib.rs"))
    );
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/bindings_default/src/lib.rs"))
    );
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/bindings_fast/src/lib.rs"))
    );
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/bindings_http/src/lib.rs"))
    );
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/glue_default/src/lib.rs"))
    );
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/glue_fast/src/lib.rs"))
    );
    assert!(
        ws.generated_files
            .contains_key(Path::new("generated/glue_http/src/lib.rs"))
    );
    assert!(
        !ws.generated_files
            .contains_key(Path::new("generated/bindings_baml_runtime/src/lib.rs")),
        "external crate `baml_runtime` must be skipped"
    );
    assert!(
        !ws.scaffold_files
            .contains_key(Path::new("crates/baml_runtime/src/lib.rs")),
        "external crate `baml_runtime` must not get a scaffold"
    );

    // Spot-check key invariants in generated Rust before running rustc:
    let glue_default = &ws.generated_files[Path::new("generated/glue_default/src/lib.rs")];
    assert!(
        glue_default.contains(
            "pub extern \"C\" fn __baml_rust_F_17_h0000000000000000_0_3_gcd(\n    ctx: *mut BamlCtx,\n    arg_0: i64,\n    arg_1: i64,\n) -> i64"
        ) && glue_default.contains("__glue::catch_bare_scalar("),
        "user-crate scalar sync fn must route through catch_bare_scalar (unwind safety):\n{glue_default}"
    );
    assert!(
        !glue_default.contains("__intrinsic_ignored"),
        "builtin function intrinsics must not emit glue shims"
    );

    let bindings_fast = &ws.generated_files[Path::new("generated/bindings_fast/src/lib.rs")];
    assert!(bindings_fast.contains("fn new(start: i64) -> Self;"));
    assert!(bindings_fast.contains("fn inc(&self, delta: i64) -> i64;"));
    assert!(bindings_fast.contains("fn fast_mul(a: i64, b: i64) -> i64;"));
    assert!(bindings_fast.contains("fn dist_sq(this:"));

    let scaffold_fast = &ws.scaffold_files[Path::new("crates/fast/src/lib.rs")];
    assert!(scaffold_fast.contains("pub struct Functions;"));
    assert!(scaffold_fast.contains("pub struct Counter;"));
    assert!(scaffold_fast.contains("todo!(\"implement my_pkg.math.Counter.inc\")"));

    // Sync to a tempdir and run a REAL `cargo check --offline --workspace`!
    let tmp = TempDir::new().expect("tempdir");
    let native_dir = tmp.path().join("baml_native");
    let report = sync_workspace_to_disk(&native_dir, &ws).expect("sync_workspace_to_disk");
    assert!(!report.written.is_empty());
    assert!(!report.scaffolded.is_empty());

    run_cargo_check_offline(&native_dir);
}

#[test]
fn sync_workspace_is_idempotent_preserves_user_edits_and_prunes_stale_crates() {
    let (mut bcu, baml_meta, acme_meta) = build_full_matrix_bcu();
    let mut opts = default_test_opts();
    opts.external_crates.insert("baml_runtime".to_string());

    let ws1 = generate_workspace("my_pkg", &bcu, &[&baml_meta, &acme_meta], &opts).unwrap();
    let tmp = TempDir::new().unwrap();
    let native_dir = tmp.path().join("baml_native");

    // 1. Initial sync writes everything.
    let r1 = sync_workspace_to_disk(&native_dir, &ws1).unwrap();
    assert!(!r1.written.is_empty());
    assert!(!r1.scaffolded.is_empty());
    assert!(r1.removed.is_empty());

    // 2. Simulate user customizing `Cargo.toml` and `crates/fast/src/lib.rs`.
    let custom_manifest = format!(
        "{}\n# author-custom-comment\n",
        fs::read_to_string(native_dir.join("Cargo.toml")).unwrap()
    );
    fs::write(native_dir.join("Cargo.toml"), &custom_manifest).unwrap();
    let custom_fast_lib =
        "// author implementation\npub struct Functions;\npub mod math { pub struct Counter; }\n";
    fs::write(native_dir.join("crates/fast/src/lib.rs"), custom_fast_lib).unwrap();

    // 3. Second identical sync writes 0 files and preserves author edits.
    let r2 = sync_workspace_to_disk(&native_dir, &ws1).unwrap();
    assert!(r2.written.is_empty(), "expected 0 rewritten files: {r2:?}");
    assert!(r2.scaffolded.is_empty());
    assert!(r2.removed.is_empty());
    assert_eq!(
        fs::read_to_string(native_dir.join("Cargo.toml")).unwrap(),
        custom_manifest
    );
    assert_eq!(
        fs::read_to_string(native_dir.join("crates/fast/src/lib.rs")).unwrap(),
        custom_fast_lib
    );

    // 4. Remove all `"http"` functions -> third sync prunes `generated/bindings_http` & `glue_http`.
    let remaining_funcs: Vec<LocalFunc> = bcu
        .funcs
        .locals()
        .iter()
        .filter(|lf| {
            !matches!(
                &lf.body.kind,
                MirFunctionKind::Builtin {
                    rust: Some(RustFnMeta {
                        crate_name: Some(name),
                        ..
                    }),
                    ..
                } if name.as_str() == "http"
            )
        })
        .cloned()
        .collect();
    bcu.funcs = SymbolTable::from_parts(remaining_funcs, Vec::new());

    let ws2 = generate_workspace("my_pkg", &bcu, &[&baml_meta, &acme_meta], &opts).unwrap();
    let r3 = sync_workspace_to_disk(&native_dir, &ws2).unwrap();
    assert!(
        !r3.removed.is_empty(),
        "expected stale http generated files pruned"
    );
    assert!(!native_dir.join("generated/bindings_http").exists());
    assert!(!native_dir.join("generated/glue_http").exists());
    // Author edits still untouched!
    assert_eq!(
        fs::read_to_string(native_dir.join("crates/fast/src/lib.rs")).unwrap(),
        custom_fast_lib
    );
}

#[test]
fn strict_mode_rejects_non_owned_without_gc_directive() {
    let bcu = BcuModule {
        meta_digest: Digest::default(),
        compiler_version: "0.0.0-test".to_string(),
        dependencies: Vec::new(),
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::new(),
        globals: SymbolTable::new(),
        funcs: SymbolTable::from_parts(
            vec![make_rust_fn(
                FuncKey::Free(WireName::qualified(
                    DepSlot::SELF,
                    vec![],
                    Name::new("dyn_fn"),
                )),
                None,
                RustDirectives::NONE,
                &["x"],
                vec![TyTemplate::Unknown],
                TyTemplate::Int,
                TyTemplate::Never,
                &[],
            )],
            Vec::new(),
        ),
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    };

    let err = generate_workspace("pkg", &bcu, &[], &default_test_opts())
        .expect_err("strict mode should require //rust:gc for `unknown` param");
    assert!(matches!(err, CodegenError::RequiresGcDirective { .. }));

    // With `implicit_gc_fallback: true`, the same BCU succeeds and promotes to GC mode.
    let mut fallback_opts = default_test_opts();
    fallback_opts.implicit_gc_fallback = true;
    let ws = generate_workspace("pkg", &bcu, &[], &fallback_opts).expect("fallback succeeds");
    let bindings = &ws.generated_files[Path::new("generated/bindings_default/src/lib.rs")];
    assert!(
        bindings.contains("gc: &mut crate::Gc<'s>"),
        "user-visible traits must not leak `__rt::*`:\n{bindings}"
    );
    assert!(
        !bindings.contains("gc: &mut crate::__rt::"),
        "unexpected `__rt::` in trait signature:\n{bindings}"
    );
}

#[test]
fn wave5_literal_unions_single_literals_and_hardening_cargo_checks() {
    use baml_type::{Freshness, Literal};

    let mut baml_meta = make_baml_prelude_meta();
    // Add a named BAML `type Trim = "none" | "headers" | "fields" | "all"` alias in dep meta.
    let csv_ns = vec![Name::new("csv")];
    let mut csv_items = IndexMap::new();
    csv_items.insert(
        Name::new("Trim"),
        ExportedType::TypeAlias {
            qtn: WireName::qualified(DepSlot::SELF, csv_ns.clone(), Name::new("Trim")),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            resolved: Ty::Union(Box::new([
                Ty::Literal(Literal::String("none".to_string()), Freshness::Fresh),
                Ty::Literal(Literal::String("headers".to_string()), Freshness::Fresh),
                Ty::Literal(Literal::String("fields".to_string()), Freshness::Fresh),
                Ty::Literal(Literal::String("all".to_string()), Freshness::Fresh),
            ])),
        },
    );
    baml_meta.rows.types.insert(csv_ns, csv_items);

    let trim_union = TyTemplate::Union(Box::new([
        TyTemplate::Literal(Literal::String("none".to_string()), Freshness::Fresh),
        TyTemplate::Literal(Literal::String("headers".to_string()), Freshness::Fresh),
        TyTemplate::Literal(Literal::String("fields".to_string()), Freshness::Fresh),
        TyTemplate::Literal(Literal::String("all".to_string()), Freshness::Fresh),
    ]));
    let nullable_mode = TyTemplate::Union(Box::new([
        TyTemplate::Literal(Literal::String("r".to_string()), Freshness::Fresh),
        TyTemplate::Literal(Literal::String("r+".to_string()), Freshness::Fresh),
        TyTemplate::Null,
    ]));
    let single_lit = TyTemplate::Literal(Literal::String("v1".to_string()), Freshness::Fresh);

    let bcu = BcuModule {
        meta_digest: Digest::default(),
        compiler_version: "0.0.0-test".to_string(),
        dependencies: vec![Locator::Prelude(LangPackage::Baml)],
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::new(),
        globals: SymbolTable::new(),
        funcs: SymbolTable::from_parts(
            vec![make_rust_fn(
                FuncKey::Free(WireName::qualified(
                    DepSlot::SELF,
                    vec![],
                    Name::new("configure"),
                )),
                None,
                RustDirectives::NONE,
                &["trim", "mode", "version"],
                vec![trim_union.clone(), nullable_mode, single_lit],
                trim_union,
                TyTemplate::Never,
                &[],
            )],
            Vec::new(),
        ),
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    };

    // NB-77: explicit `CodegenOptions::with_runtime_dep` constructor (no Default fallback).
    let opts = CodegenOptions::with_runtime_dep(RuntimeDepSpec::Path(baml_native_rt_path()));
    let ws = generate_workspace("lit_pkg", &bcu, &[&baml_meta], &opts)
        .expect("generate_workspace succeeds for literal unions and single literals");

    let common = &ws.generated_files[Path::new("generated/common_bindings/src/lib.rs")];
    // NB-88: named literal union enum (from alias), contextual nullable literal union enum (with `RPlus`), and ZST single literal.
    assert!(
        common.contains("pub enum Trim"),
        "missing Trim enum:\n{common}"
    );
    assert!(
        common.contains("pub enum Mode"),
        "missing Mode enum:\n{common}"
    );
    assert!(common.contains("RPlus"), "missing RPlus variant:\n{common}");
    assert!(
        common.contains("pub struct Version;"),
        "missing single-literal ZST:\n{common}"
    );

    let glue = &ws.generated_files[Path::new("generated/glue_default/src/lib.rs")];
    // NB-75 + NB-76 + NB-86 checks in emitted glue.
    assert!(
        glue.contains("__glue::verify_abi_link()"),
        "missing NB-76 ABI hash link:\n{glue}"
    );
    assert!(
        glue.contains("__glue::catch_sync("),
        "missing NB-75 catch_sync:\n{glue}"
    );
    assert!(
        glue.contains("__glue::NativeGuard::enter("),
        "missing NB-86 NativeGuard:\n{glue}"
    );

    let tmp = TempDir::new().unwrap();
    let native_dir = tmp.path().join("baml_native");
    sync_workspace_to_disk(&native_dir, &ws).expect("sync_workspace_to_disk");
    run_cargo_check_offline(&native_dir);
}

#[test]
fn generated_files_are_deterministic_and_snapshot_clean() {
    let (bcu, baml_meta, acme_meta) = build_full_matrix_bcu();
    let mut opts = CodegenOptions {
        runtime_dep: RuntimeDepSpec::Version("0.1".to_string()),
        external_crates: BTreeSet::from(["baml_runtime".to_string()]),
        emit_scaffolds: true,
        implicit_gc_fallback: false,
        lang_package: None,
    };
    let ws1 = generate_workspace("my_pkg", &bcu, &[&baml_meta, &acme_meta], &opts).unwrap();
    let ws2 = generate_workspace("my_pkg", &bcu, &[&baml_meta, &acme_meta], &opts).unwrap();
    assert_eq!(
        ws1, ws2,
        "codegen output must be byte-for-byte deterministic"
    );

    // Verify all emitted paths in a clean deterministic listing.
    let mut all_paths: BTreeMap<String, usize> = BTreeMap::new();
    for (p, content) in &ws1.generated_files {
        all_paths.insert(p.display().to_string(), content.len());
    }
    for (p, content) in &ws1.scaffold_files {
        all_paths.insert(p.display().to_string(), content.len());
    }
    assert!(all_paths.contains_key("generated/DO_NOT_EDIT"));
    assert!(all_paths.contains_key("generated/common_bindings/Cargo.toml"));
    assert!(all_paths.contains_key("crates/default/Cargo.toml"));
    assert!(all_paths.contains_key("crates/fast/Cargo.toml"));
    assert!(all_paths.contains_key("crates/http/Cargo.toml"));

    opts.emit_scaffolds = false;
    let ws_no_scaffolds =
        generate_workspace("my_pkg", &bcu, &[&baml_meta, &acme_meta], &opts).unwrap();
    assert!(ws_no_scaffolds.scaffold_files.is_empty());

    // Snapshot key generated files so PR diffs show exact generated Rust & Cargo.toml shape.
    insta::assert_snapshot!("workspace_cargo_toml", &ws1.workspace_manifest);
    insta::assert_snapshot!(
        "bindings_fast_lib_rs",
        &ws1.generated_files[Path::new("generated/bindings_fast/src/lib.rs")]
    );
    insta::assert_snapshot!(
        "glue_fast_lib_rs",
        &ws1.generated_files[Path::new("generated/glue_fast/src/lib.rs")]
    );
    insta::assert_snapshot!(
        "scaffold_fast_lib_rs",
        &ws1.scaffold_files[Path::new("crates/fast/src/lib.rs")]
    );
    insta::assert_snapshot!(
        "glue_default_lib_rs",
        &ws1.generated_files[Path::new("generated/glue_default/src/lib.rs")]
    );
}

#[test]
fn bep092_ergonomics_pruning_sdk_symlink_and_umbrella_cargo_checks() {
    use baml_rust_workspace::{UmbrellaCrateSpec, UmbrellaDep, generate_umbrella_crate};

    // Build a `baml` prelude meta with:
    // - `baml.panics.DivisionByZero` (is_panic = true -> MUST be kept)
    // - `baml.UnusedStdlibClass` (unreachable -> MUST be pruned!)
    // - `baml.json.json` (baml.json alias -> owned `Json`)
    let mut baml_meta = make_baml_prelude_meta();
    let root_items = baml_meta.rows.types.entry(vec![]).or_default();
    root_items.insert(
        Name::new("UnusedStdlibClass"),
        ExportedType::Class {
            qtn: WireName::qualified(DepSlot::SELF, vec![], Name::new("UnusedStdlibClass")),
            body: ExportedClassBody::Fields(vec![(
                Name::new("unused_field"),
                Ty::Int,
                ExportedFieldAttrs::default(),
            )]),
            methods: Vec::new(),
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            is_panic: false,
        },
    );

    // Local types:
    // 0: Pattern (`rust class`)
    // 1: MatchReport { pattern: Pattern, score: int } -> generic `Owned<Arc<Pattern>>` on BOTH input & output!
    // 2: ParseError { message: string } -> single-message error helpers (`Owned::new`, `from_display`, `Display`, `Error`)
    // 3: Point { x: int, label: string } -> `Fields<'a>` & `SetFields<'s>`
    // 4 (import): `baml.json.json`
    let local_types = vec![
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("Pattern"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![],
                Some(RustClassMeta { crate_name: None }),
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("MatchReport"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![
                    make_field(
                        "pattern",
                        TyTemplate::Class(TypeDefId::new(0), Box::new([])),
                    ),
                    make_field("score", TyTemplate::Int),
                ],
                None,
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("ParseError"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![make_field("message", TyTemplate::String)],
                None,
                false,
                0,
            )),
        },
        LocalTypeDef {
            namespace: vec![],
            name: Name::new("Point"),
            decl: LocalTypeDecl::Class(make_class_decl(
                vec![
                    make_field("x", TyTemplate::Int),
                    make_field("label", TyTemplate::String),
                ],
                None,
                false,
                0,
            )),
        },
    ];
    let imported_types = vec![TypeDefRef::new(WireName::qualified(
        DepSlot(1),
        vec![Name::new("json")],
        Name::new("json"),
    ))];

    let int_or_str_opt = TyTemplate::Union(Box::new([
        TyTemplate::Int,
        TyTemplate::String,
        TyTemplate::Null,
    ]));

    let funcs = vec![
        // Concrete union `int | string | null` -> `Option<ParseTokenReturn>` + single-message error
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("parse_token"),
            )),
            None,
            RustDirectives::NONE,
            &["input"],
            vec![TyTemplate::String],
            int_or_str_opt,
            TyTemplate::Class(TypeDefId::new(2), Box::new([])),
            &[],
        ),
        // Owned `Json` for `baml.json` + zero-copy `SmallStr`/`BytesLease` in `OwnedAsync`
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("process_json"),
            )),
            None,
            RustDirectives::NONE.with(RustDirective::Async),
            &["tag", "payload", "doc"],
            vec![
                TyTemplate::String,
                TyTemplate::Uint8Array,
                TyTemplate::TypeAlias(TypeDefId::new(4)),
            ],
            TyTemplate::TypeAlias(TypeDefId::new(4)),
            TyTemplate::Never,
            &[],
        ),
        // Unified `Arc<Pattern>` on BOTH input & output (`MatchReport::Owned<Arc<Pattern>>`)
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("make_report"),
            )),
            None,
            RustDirectives::NONE,
            &["pat"],
            vec![TyTemplate::Class(TypeDefId::new(0), Box::new([]))],
            TyTemplate::Class(TypeDefId::new(1), Box::new([])),
            TyTemplate::Never,
            &[],
        ),
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("inspect_report"),
            )),
            None,
            RustDirectives::NONE,
            &["report"],
            vec![TyTemplate::Class(TypeDefId::new(1), Box::new([]))],
            TyTemplate::Class(TypeDefId::new(1), Box::new([])),
            TyTemplate::Never,
            &[],
        ),
        // GC function using `Point::fields`, `Point::set_fields`, and `Pattern::{instance, borrow, share}`
        make_rust_fn(
            FuncKey::Free(WireName::qualified(
                DepSlot::SELF,
                vec![],
                Name::new("gc_ops"),
            )),
            None,
            RustDirectives::NONE.with(RustDirective::Gc),
            &["pt", "pat"],
            vec![
                TyTemplate::Class(TypeDefId::new(3), Box::new([])),
                TyTemplate::Class(TypeDefId::new(0), Box::new([])),
            ],
            TyTemplate::Class(TypeDefId::new(3), Box::new([])),
            TyTemplate::Never,
            &[],
        ),
    ];

    let bcu = BcuModule {
        meta_digest: Digest::default(),
        compiler_version: "0.0.0-test".to_string(),
        dependencies: vec![Locator::Prelude(LangPackage::Baml)],
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::from_parts(local_types, imported_types),
        globals: SymbolTable::new(),
        funcs: SymbolTable::from_parts(funcs, Vec::new()),
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    };

    // 1. Verify portable SDK symlink mode (`RuntimeDepSpec::SdkSymlink`) + idempotency + `.gitignore`.
    let sdk_crates_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .to_path_buf();
    let sdk_opts = CodegenOptions::with_sdk_symlink(sdk_crates_dir.clone());
    let sdk_ws = generate_workspace("ergo_pkg", &bcu, &[&baml_meta], &sdk_opts)
        .expect("generate_workspace with SdkSymlink succeeds");
    assert!(
        sdk_ws.generated_files[Path::new("generated/common_bindings/Cargo.toml")]
            .contains("path = \"../.sdk/baml_native_rt\"")
    );
    let sdk_tmp = TempDir::new().unwrap();
    let sdk_native_dir = sdk_tmp.path().join("baml_native");
    let sr1 = sync_workspace_to_disk(&sdk_native_dir, &sdk_ws).expect("sdk sync 1");
    assert!(!sr1.written.is_empty());
    assert_eq!(
        fs::read_to_string(sdk_native_dir.join(".gitignore")).unwrap(),
        "generated/\ntarget/\n"
    );
    assert_eq!(
        fs::read_link(sdk_native_dir.join("generated/.sdk")).unwrap(),
        sdk_crates_dir
    );
    let sr2 = sync_workspace_to_disk(&sdk_native_dir, &sdk_ws).expect("sdk sync 2");
    assert!(
        sr2.written.is_empty(),
        "expected 0 writes on second sdk sync: {sr2:?}"
    );
    assert!(
        sr2.removed.is_empty(),
        "expected 0 removals on second sdk sync: {sr2:?}"
    );

    // 2. Generate with workspace `baml_native_rt` path and run a REAL `cargo check --offline --workspace`!
    let opts = default_test_opts();
    let ws = generate_workspace("ergo_pkg", &bcu, &[&baml_meta], &opts)
        .expect("generate_workspace succeeds");

    // Verify common_bindings pruning: UnusedStdlibClass is pruned, DivisionByZero is kept!
    let common_src = &ws.generated_files[Path::new("generated/common_bindings/src/lib.rs")];
    assert!(
        !common_src.contains("UnusedStdlibClass"),
        "unreachable dep type must be pruned from common_bindings"
    );
    assert!(common_src.contains("DivisionByZero"));
    assert!(common_src.contains("pub enum ParseTokenReturn"));
    assert!(common_src.contains("pub fn from_display"));
    assert!(common_src.contains("pub struct Fields<'a>"));
    assert!(common_src.contains("pub struct SetFields<'s>"));

    // Verify feature forwarding in Cargo.toml
    let common_toml = &ws.generated_files[Path::new("generated/common_bindings/Cargo.toml")];
    assert!(common_toml.contains("tokio = [\"baml_native_rt/tokio\"]"));
    assert!(common_toml.contains("serde = [\"baml_native_rt/serde\"]"));

    let bindings_toml = &ws.generated_files[Path::new("generated/bindings_default/Cargo.toml")];
    assert!(
        bindings_toml.contains(
            "serde = [\"baml_native_rt/serde\", \"baml_common_bindings_ergo_pkg/serde\"]"
        )
    );

    // Verify zero `__rt::*` and zero `RustClassBacking` in scaffold!
    let bindings_default = &ws.generated_files[Path::new("generated/bindings_default/src/lib.rs")];
    assert!(
        bindings_default.contains("type Pattern: crate::Pattern::Methods;"),
        "associated rust class type must be bounded on crate::<Cls>::Methods:\n{bindings_default}"
    );

    let scaffold = &ws.scaffold_files[Path::new("crates/default/src/lib.rs")];
    assert!(
        !scaffold.contains("__rt::"),
        "scaffold leaked __rt:::\n{scaffold}"
    );
    assert!(!scaffold.contains("RustClassBacking"));

    // Sync to disk, write real impl exercising `f(g(x))` with `MatchReport::Owned<Arc<Pattern>>`,
    // `ParseError::Owned::new/from_display`, `Option<ParseTokenReturn>`, `Json`, `StrLease`/`BytesLease`,
    // `Point::fields`/`set_fields`, and `Pattern::{instance, borrow, share}`, then run `cargo check`!
    let tmp = TempDir::new().unwrap();
    let native_dir = tmp.path().join("baml_native");
    sync_workspace_to_disk(&native_dir, &ws).expect("sync");

    // Replace scaffold with real implementation testing EVERY ergonomic API!
    let real_impl = r#"
use std::sync::Arc;
use baml_bindings::{
    BytesLease, Gc, Json, MatchReport, OwnedThrow, Panic, ParseError, ParseTokenReturn,
    Pattern as PatternMod, Point, Root, StrLease,
};

pub struct Functions;
pub struct Pattern(pub String);

impl PatternMod::Methods for Pattern {}

impl baml_bindings::Functions for Functions {
    type Pattern = Pattern;

    fn parse_token(input: &str) -> Result<Option<ParseTokenReturn>, OwnedThrow<ParseError::Owned>> {
        if input.is_empty() {
            return Ok(None);
        }
        if let Ok(n) = input.parse::<i64>() {
            return Ok(Some(ParseTokenReturn::Int(n)));
        }
        if input == "err" {
            return Err(ParseError::Owned::new("bad token").into());
        }
        if input == "disp" {
            let _: &dyn std::error::Error = &ParseError::Owned::from_display(404);
            return Err(ParseError::Owned::from_display("display err").into());
        }
        Ok(Some(ParseTokenReturn::String(input.to_owned())))
    }

    async fn process_json(tag: StrLease, payload: BytesLease, doc: Json) -> Json {
        let _s: &str = &tag;
        let _b: &[u8] = &payload;
        doc
    }

    fn make_report(pat: &Pattern) -> MatchReport::Owned<Arc<Pattern>> {
        MatchReport::Owned {
            pattern: Arc::new(Pattern(pat.0.clone())),
            score: 100,
        }
    }

    fn inspect_report(
        report: MatchReport::Owned<Arc<Pattern>>,
    ) -> MatchReport::Owned<Arc<Pattern>> {
        // Proves `f(g(x))` typechecks seamlessly with unified `Arc<Pattern>`!
        let rebuilt = Self::make_report(&report.pattern);
        rebuilt
    }

    fn gc_ops<'s>(
        gc: &mut Gc<'s>,
        pt: Root<'s, Point::Instance>,
        pat: Root<'s, PatternMod::Instance>,
    ) -> Result<Root<'s, Point::Instance>, Panic<'s>> {
        let f = Point::fields(gc.as_ref(&pt));
        let x: i64 = f.x();
        let _lbl: &str = f.label();
        let new_lbl = gc.alloc_str("updated");
        Point::set_fields(&pt).set_x(gc, x + 1).set_label(gc, new_lbl);
        let p_ref: &Pattern = PatternMod::borrow(gc, &pat);
        let _p_arc: Arc<Pattern> = PatternMod::share(gc, &pat);
        let _inst = PatternMod::instance(gc, Pattern(p_ref.0.clone()));
        Ok(pt)
    }
}
"#;
    fs::write(native_dir.join("crates/default/src/lib.rs"), real_impl).unwrap();
    run_cargo_check_offline(&native_dir);

    // 5. Verify umbrella crate generation + `[patch.*]` forwarding!
    let patches = "[patch.crates-io]\nfoo = { path = \"../foo\" }\n".to_string();

    let umbrella_dir = tmp.path().join("umbrella");
    let spec = UmbrellaCrateSpec {
        crate_name: "baml_native_umbrella".to_string(),
        deps: vec![UmbrellaDep {
            package_name: "baml_glue_ergo_pkg_default".to_string(),
            path: native_dir.join("generated/glue_default"),
        }],
        patch_sections: Some(patches),
    };
    let generated_umbrella = generate_umbrella_crate(&umbrella_dir, &spec).expect("umbrella");
    assert!(
        generated_umbrella
            .cargo_toml
            .contains("crate-type = [\"staticlib\"]")
    );
    assert!(generated_umbrella.cargo_toml.contains("[patch.crates-io]"));
    assert!(
        generated_umbrella
            .lib_rs
            .contains("extern crate glue_0_baml_glue_ergo_pkg_default;")
    );
    assert!(umbrella_dir.join("Cargo.toml").exists());
    assert!(umbrella_dir.join("src/lib.rs").exists());
}

fn class_def(name: &str, fields: Vec<LocalClassField>) -> LocalTypeDef {
    LocalTypeDef {
        namespace: vec![],
        name: Name::new(name),
        decl: LocalTypeDecl::Class(make_class_decl(fields, None, false, 0)),
    }
}

fn class_ty(id: u32) -> TyTemplate {
    TyTemplate::Class(TypeDefId::new(id), Box::new([]))
}

fn optional(ty: TyTemplate) -> TyTemplate {
    TyTemplate::Union(Box::new([ty, TyTemplate::Null]))
}

/// A module with one `rust function` named `pass`, from `ty` to `ty`.
fn pass_through_bcu(local_types: Vec<LocalTypeDef>, ty: TyTemplate) -> BcuModule {
    BcuModule {
        meta_digest: Digest::default(),
        compiler_version: "0.0.0-test".to_string(),
        dependencies: Vec::new(),
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::from_parts(local_types, Vec::new()),
        globals: SymbolTable::new(),
        funcs: SymbolTable::from_parts(
            vec![make_rust_fn(
                FuncKey::Free(WireName::qualified(
                    DepSlot::SELF,
                    vec![],
                    Name::new("pass"),
                )),
                None,
                RustDirectives::NONE,
                &["x"],
                vec![ty.clone()],
                ty,
                TyTemplate::Never,
                &[],
            )],
            Vec::new(),
        ),
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    }
}

#[test]
fn cyclic_classes_are_owned_with_boxed_fields() {
    // Tree { next: Tree?, children: Tree[], branch: Branch | Leaf }
    // Branch { of: Tree }, Leaf { value: int }
    let bcu = pass_through_bcu(
        vec![
            class_def(
                "Tree",
                vec![
                    make_field("next", optional(class_ty(0))),
                    make_field("children", TyTemplate::List(Box::new(class_ty(0)))),
                    make_field(
                        "branch",
                        TyTemplate::Union(Box::new([class_ty(1), class_ty(2)])),
                    ),
                ],
            ),
            class_def("Branch", vec![make_field("of", class_ty(0))]),
            class_def("Leaf", vec![make_field("value", TyTemplate::Int)]),
        ],
        class_ty(0),
    );
    let ws = generate_workspace("cyclic", &bcu, &[], &default_test_opts())
        .expect("a class that holds itself has an owned form");
    let common = &ws.generated_files[Path::new("generated/common_bindings/src/lib.rs")];
    for field in ["next", "branch", "of"] {
        assert!(
            common.contains(&format!("pub {field}: ::std::boxed::Box<")),
            "`{field}` must be boxed:\n{common}"
        );
    }
    for field in ["children", "value"] {
        assert!(
            !common.contains(&format!("pub {field}: ::std::boxed::Box<")),
            "`{field}` must not be boxed:\n{common}"
        );
    }

    let tmp = TempDir::new().unwrap();
    let native_dir = tmp.path().join("baml_native");
    sync_workspace_to_disk(&native_dir, &ws).expect("sync_workspace_to_disk");
    run_cargo_check_offline(&native_dir);
}

#[test]
fn a_cycle_with_a_type_that_has_no_owned_form_is_not_owned() {
    // Good { bad: Bad? }, Bad { good: Good, any: unknown }, End { good: Good }
    for ty in 0..3 {
        let bcu = pass_through_bcu(
            vec![
                class_def("Good", vec![make_field("bad", optional(class_ty(1)))]),
                class_def(
                    "Bad",
                    vec![
                        make_field("good", class_ty(0)),
                        make_field("any", TyTemplate::Unknown),
                    ],
                ),
                class_def("End", vec![make_field("good", class_ty(0))]),
            ],
            class_ty(ty),
        );
        let err = generate_workspace("cyclic", &bcu, &[], &default_test_opts());
        assert!(
            matches!(err, Err(CodegenError::RequiresGcDirective { .. })),
            "type {ty}: {err:?}"
        );
    }
}

#[test]
fn unions_of_classes_that_hold_rust_classes_are_owned() {
    // Forced { of: Encoding }, Off {}, where `Encoding` is a `rust class`
    // Settings { mode: Forced | Off, others: (Forced | Off)[], last: (Forced | Off)? }
    let mode = || TyTemplate::Union(Box::new([class_ty(1), class_ty(2)]));
    let types = || {
        vec![
            LocalTypeDef {
                namespace: vec![],
                name: Name::new("Encoding"),
                decl: LocalTypeDecl::Class(make_class_decl(
                    vec![],
                    Some(RustClassMeta { crate_name: None }),
                    false,
                    0,
                )),
            },
            class_def("Forced", vec![make_field("of", class_ty(0))]),
            class_def("Off", vec![]),
            class_def(
                "Settings",
                vec![
                    make_field("mode", mode()),
                    make_field("others", TyTemplate::List(Box::new(mode()))),
                    make_field("last", optional(mode())),
                ],
            ),
        ]
    };
    for ty in [mode(), class_ty(3), optional(mode())] {
        let bcu = pass_through_bcu(types(), ty.clone());
        let ws = generate_workspace("unions", &bcu, &[], &default_test_opts())
            .unwrap_or_else(|e| panic!("{ty:?} has an owned form: {e}"));
        let common = &ws.generated_files[Path::new("generated/common_bindings/src/lib.rs")];
        assert!(
            common.contains("Forced(crate::Forced::Owned<__R0>)"),
            "{common}"
        );
        let tmp = TempDir::new().unwrap();
        let native_dir = tmp.path().join("baml_native");
        sync_workspace_to_disk(&native_dir, &ws).expect("sync_workspace_to_disk");
        run_cargo_check_offline(&native_dir);
    }

    // A union with a `rust class` itself has none.
    let bare = TyTemplate::Union(Box::new([class_ty(0), class_ty(2)]));
    let bcu = pass_through_bcu(types(), bare);
    let err = generate_workspace("unions", &bcu, &[], &default_test_opts());
    assert!(matches!(
        err,
        Err(CodegenError::RequiresGcDirective { .. })
    ));
}
