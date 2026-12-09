//! End-to-end tests for the Salsa-free `.bmeta` + `.bcu` -> `baml_mir_linker`
//! -> `baml_compiler2_emit::emit_linked_program` -> `BexEngine` pipeline.
//!
//! 1. **Drop-Salsa round-trip**: compiles a 3-package workspace (`core` <- `lib`
//!    <- `app`, plus the full embedded stdlib) to O0 `(BcuMeta, BcuModule)` per
//!    package, encodes every package to raw artifact bytes, **drops the entire
//!    Salsa `ProjectDatabase`**, decodes from raw bytes, links, optimizes at O2,
//!    emits VM bytecode, and executes every language feature in `BexEngine`.
//! 2. **Legacy parity**: compiles the exact same multi-package program through
//!    both `CheckedWorld::compile` (the `.bcu` pipeline) and
//!    `CheckedWorld::compile_with(..., &NoCache)` (the legacy `emit_package` +
//!    `baml_linker` pipeline) at both `OptLevel::Zero` and `OptLevel::Two`, and
//!    asserts identical runtime results across every scenario.

use std::sync::Arc;

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_bcu::{BcuMeta, BcuModule};
use baml_compiler_diagnostics::Severity;
use baml_compiler2_emit::{OptLevel, emit_linked_program};
use baml_compiler2_hir::package::{edge_table, lang_roots, program_order, world_roots};
use baml_compiler2_hir_ty::{package_interface::export_interface, render::Viewpoint};
use baml_compiler2_mir::lower_package_local;
use baml_db::{
    CheckedWorld, NoCache, ProjectDatabase, SourceRootSpec, collect_compiler2_diagnostics,
};
use baml_mir_linker::{MirPackageInput, PackageEdge, PackageIdx, PackageKind};
use baml_tests::engine::TestDbExt;
use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use bex_vm_types::{Instruction, Object, Program};
use sys_native::SysOpsExt;

const CORE_BAML: &str = r#"
const BASE_OFFSET: int = 10

enum Priority {
    Low
    Medium
    High
}

interface Describable {
    function label(self) -> string throws never
    function summary(self) -> string throws never {
        "[" + self.label() + "]"
    }
}

class Tag {
    key: string @json.rename("tag_key"),
    weight: int @json.rename("tag_weight"),

    function weighted(self, factor: int) -> int throws never {
        self.weight * factor
    }
}

class Box<T> {
    value: T,

    function unwrap(self) -> T throws never {
        self.value
    }
}

class Circle {
    radius: int,
}

class Rect {
    width: int,
    height: int,
}

class TrackedResource {
    log: string[],

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("cleaned");
        }
    }
}

function identity<T>(x: T) -> T throws never {
    x
}

function priority_score(p: Priority) -> int throws never {
    match (p) {
        Priority.Low => 1,
        Priority.Medium => 5,
        Priority.High => 10,
    }
}
"#;

// NOTE: Line numbers in `LIB_BAML` are checked by the stack-trace test!
// Keep `throw "boom_from_lib"` at its exact 1-based line number below.
const LIB_BAML: &str = r#"const LIB_OFFSET: int = core.BASE_OFFSET + 20

class Item {
    name: string,
    tag: core.Tag,
    priority: core.Priority,
}

implements core.Describable for Item {
    function label(self) -> string throws never {
        self.name + ":" + self.tag.key
    }
}

function wrap_and_map<T, U>(value: T, f: (T) -> U throws never) -> core.Box<U> throws never {
    let boxed = core.Box<T> { value: value };
    core.Box<U> { value: f(boxed.unwrap()) }
}

function describe_via_interface(d: core.Describable) -> string throws never {
    d.summary()
}

function fail_with_defer(log: string[]) -> int throws string {
    defer {
        log.push("lib_defer");
    }
    log.push("lib_before_throw");
    throw "boom_from_lib"
}
"#;

/// 1-based line number of `throw "boom_from_lib"` inside `LIB_BAML`.
fn lib_throw_line() -> i64 {
    let idx = LIB_BAML
        .lines()
        .position(|line| line.contains("throw \"boom_from_lib\""))
        .expect("throw line exists in LIB_BAML");
    i64::try_from(idx + 1).expect("line fits i64")
}

const APP_BAML: &str = r#"
const APP_TOTAL: int = lib.LIB_OFFSET + core.BASE_OFFSET + 5

class AppMarker {
    code: int,
}

function test_cross_package_class_and_json() -> string {
    let tag = core.Tag { key: "alpha", weight: 7 };
    let score = tag.weighted(3);
    let rendered = baml.json.stringify(tag);
    `${score}|${rendered}`
}

function test_enum_and_match() -> int throws never {
    core.priority_score(core.Priority.Low)
        + core.priority_score(core.Priority.Medium)
        + core.priority_score(core.Priority.High)
}

function test_generics() -> int throws never {
    let mapped = lib.wrap_and_map<int, int>(19, (x: int) -> int throws never { x * 2 + 4 });
    mapped.unwrap()
}

function test_interfaces_and_defaults() -> string throws never {
    let item = lib.Item {
        name: "widget",
        tag: core.Tag { key: "k1", weight: 2 },
        priority: core.Priority.High,
    };
    let via_default = item.summary();
    let via_iface = lib.describe_via_interface(item);
    `${via_default}|${via_iface}`
}

function test_array_map_and_for_iterator() -> int throws never {
    let nums = [1, 2, 3, 4, 5];
    let doubled = nums.map((x: int) -> int throws never { x * 2 + 1 });
    let sum = 0;
    for (let v in doubled) {
        sum += v;
    }
    sum
}

function test_globals_and_init_order() -> int throws never {
    core.BASE_OFFSET * 100 + lib.LIB_OFFSET * 10 + APP_TOTAL
}

function test_throw_catch_defer_and_stack_line() -> string throws never {
    let log: string[] = [];
    let caught = {
        defer {
            log.push("app_defer");
        }
        lib.fail_with_defer(log)
    } catch (e, ctx) {
        string => {
            let line = -1;
            let file_matched = false;
            for (let frame in ctx.stack_trace.frames) {
                if (frame.function_name.includes("fail_with_defer")) {
                    line = frame.line;
                    file_matched = frame.file.includes("lib.baml");
                }
            }
            `${e}|${line}|${file_matched}`
        },
    };
    `${caught}|${log.join(",")}`
}

function reflected_helper(n: int) -> string throws never {
    `${n}`
}

function test_reflection() -> string {
    let pkg = reflect.Package.current();
    let has_marker = pkg.find_class("root.AppMarker") != null;
    let total = pkg.get_global<int>("APP_TOTAL");
    let fn_ref: reflect.AnyFunction = reflected_helper;
    let sig = reflect.signature(fn_ref);
    let sig_name = sig.name ?? "<unnamed>";
    let ret_ok = sig.returns == reflect.Type.of<string>();
    let err_ok = sig.errors == reflect.Type.of<never>();
    `${has_marker}|${total}|${sig_name}|${ret_ok}|${err_ok}`
}

function drop_resource(log: string[]) -> null {
    let r = core.TrackedResource { log: log };
    r.log.push("created");
    null
}

function test_cleanup_finalizer() -> string throws never {
    let log: string[] = [];
    drop_resource(log);
    baml.sys.collect_garbage();
    log.join(",")
}

function shape_score(s: core.Circle | core.Rect) -> int throws never {
    match (s) {
        let c: core.Circle => c.radius * 2,
        let r: core.Rect => r.width * r.height,
    }
}

function test_class_union_match_switch_table() -> int throws never {
    shape_score(core.Circle { radius: 7 }) + shape_score(core.Rect { width: 3, height: 5 })
}

function get_tag_identity_a() -> (core.Tag) -> core.Tag throws never {
    core.identity<core.Tag>
}

function get_tag_identity_b() -> (core.Tag) -> core.Tag throws never {
    core.identity<core.Tag>
}

function test_generic_function_identity() -> int throws never {
    let f1 = get_tag_identity_a();
    let f2 = get_tag_identity_b();
    let tag = core.Tag { key: "g", weight: 9 };
    let out = f1(f2(tag));
    out.weight
}

function test_thread_local_escape_opt() -> int throws never {
    let t = core.Tag { key: "local", weight: 11 };
    let arr = [t.weight, t.weight + 1];
    arr.length() * 10 + t.weight
}

function test_o2_constant_folding() -> string throws never {
    let n = 6 * 7 + (10 - 2);
    let label = "bcu" + "_" + "o2";
    `${label}:${n}`
}

function test_o2_loop_hoist_and_rotate() -> int throws never {
    let xs = [10, 20, 30, 40];
    let i = 0;
    let sum = 0;
    while (i < xs.length()) {
        sum += xs[i];
        i += 1;
    }
    sum
}

function make_temp_tag(w: int) -> core.Tag throws never {
    core.Tag { key: "tmp", weight: w }
}

function test_o2_post_inline_scalar_replace(x: int) -> int throws never {
    let t = make_temp_tag(x);
    t.weighted(3) + t.weight
}
"#;

/// Build a 3-package (`core` <- `lib` <- `app` + full stdlib) database and check it clean.
fn build_multi_package_db() -> (ProjectDatabase, SourceRoot) {
    let mut db = ProjectDatabase::new();
    let app = db.workspace(std::path::Path::new("/bcu-e2e-app"));

    let core = db
        .add_source_root(
            SourceRootSpec::new("<builtin>/bcu_core", SourceRootKind::Dependency)
                .named(Name::new("core")),
        )
        .expect("add core root");
    let lib = db
        .add_source_root(
            SourceRootSpec::new("<builtin>/bcu_lib", SourceRootKind::Dependency)
                .named(Name::new("lib")),
        )
        .expect("add lib root");

    db.add_dependency(
        lib,
        Dependency {
            name: Name::new("core"),
            root: core,
        },
    )
    .expect("lib -> core edge");
    db.add_dependency(
        app,
        Dependency {
            name: Name::new("core"),
            root: core,
        },
    )
    .expect("app -> core edge");
    db.add_dependency(
        app,
        Dependency {
            name: Name::new("lib"),
            root: lib,
        },
    )
    .expect("app -> lib edge");

    db.file("<builtin>/bcu_core/core.baml", CORE_BAML);
    db.file("<builtin>/bcu_lib/lib.baml", LIB_BAML);
    db.file("app.baml", APP_BAML);

    let errors: Vec<_> = collect_compiler2_diagnostics(&db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "multi-package E2E fixture should have zero errors: {errors:#?}"
    );
    (db, app)
}

/// Pure POD record holding raw serialized `.bmeta` / `.bcu` bytes for one
/// package after dropping Salsa.
struct SerializedPackage {
    kind: PackageKind,
    name: Name,
    edges: Vec<PackageEdge>,
    meta_bytes: Vec<u8>,
    bcu_bytes: Vec<u8>,
}

async fn call_fn_args(
    engine: &Arc<BexEngine>,
    name: &str,
    args: Vec<BexExternalValue>,
) -> BexExternalValue {
    engine
        .call_function(
            name,
            args,
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap_or_else(|err| panic!("VM execution of `{name}` failed: {err:?}"))
}

async fn call_fn(engine: &Arc<BexEngine>, name: &str) -> BexExternalValue {
    call_fn_args(engine, name, Vec::new()).await
}

async fn run_all_scenarios(program: Program) -> Vec<(&'static str, BexExternalValue)> {
    let engine = Arc::new(
        BexEngine::new(program, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("BexEngine::new succeeds"),
    );
    let names = [
        "user.test_cross_package_class_and_json",
        "user.test_enum_and_match",
        "user.test_generics",
        "user.test_interfaces_and_defaults",
        "user.test_array_map_and_for_iterator",
        "user.test_globals_and_init_order",
        "user.test_throw_catch_defer_and_stack_line",
        "user.test_reflection",
        "user.test_cleanup_finalizer",
        "user.test_class_union_match_switch_table",
        "user.test_generic_function_identity",
        "user.test_thread_local_escape_opt",
        "user.test_o2_constant_folding",
        "user.test_o2_loop_hoist_and_rotate",
    ];
    let mut results = Vec::with_capacity(names.len() + 1);
    for name in names {
        results.push((name, call_fn(&engine, name).await));
    }
    results.push((
        "user.test_o2_post_inline_scalar_replace",
        call_fn_args(
            &engine,
            "user.test_o2_post_inline_scalar_replace",
            vec![BexExternalValue::Int(7)],
        )
        .await,
    ));
    results
}

fn assert_expected_results(results: &[(&'static str, BexExternalValue)]) {
    let expected_line = lib_throw_line();
    let expected: Vec<(&str, BexExternalValue)> = vec![
        (
            "user.test_cross_package_class_and_json",
            BexExternalValue::String("21|{\"tag_key\":\"alpha\",\"tag_weight\":7}".into()),
        ),
        ("user.test_enum_and_match", BexExternalValue::Int(16)),
        ("user.test_generics", BexExternalValue::Int(42)),
        (
            "user.test_interfaces_and_defaults",
            BexExternalValue::String("[widget:k1]|[widget:k1]".into()),
        ),
        (
            "user.test_array_map_and_for_iterator",
            BexExternalValue::Int(35),
        ),
        (
            "user.test_globals_and_init_order",
            // BASE_OFFSET = 10, LIB_OFFSET = 30, APP_TOTAL = 45 -> 1000 + 300 + 45 = 1345
            BexExternalValue::Int(1345),
        ),
        (
            "user.test_throw_catch_defer_and_stack_line",
            BexExternalValue::String(
                format!("boom_from_lib|{expected_line}|true|lib_before_throw,lib_defer,app_defer")
                    .into(),
            ),
        ),
        (
            "user.test_reflection",
            BexExternalValue::String("true|45|reflected_helper|true|true".into()),
        ),
        (
            "user.test_cleanup_finalizer",
            BexExternalValue::String("created,cleaned".into()),
        ),
        (
            "user.test_class_union_match_switch_table",
            BexExternalValue::Int(29),
        ),
        (
            "user.test_generic_function_identity",
            BexExternalValue::Int(9),
        ),
        (
            "user.test_thread_local_escape_opt",
            BexExternalValue::Int(31),
        ),
        (
            "user.test_o2_constant_folding",
            BexExternalValue::String("bcu_o2:50".into()),
        ),
        (
            "user.test_o2_loop_hoist_and_rotate",
            BexExternalValue::Int(100),
        ),
        (
            "user.test_o2_post_inline_scalar_replace",
            BexExternalValue::Int(28),
        ),
    ];

    assert_eq!(results.len(), expected.len());
    for ((name, actual), (exp_name, exp_val)) in results.iter().zip(expected.iter()) {
        assert_eq!(name, exp_name);
        assert_eq!(
            actual, exp_val,
            "scenario `{name}` produced unexpected output"
        );
    }
}

/// Full drop-Salsa E2E round-trip:
/// per-package O0 `(BcuMeta, BcuModule)` -> raw `Vec<u8>` bytes -> **`drop(db)`**
/// -> decode bytes -> `baml_mir_linker::link` -> `baml_mir_linker::optimize(Two)`
/// -> `baml_compiler2_emit::emit_linked_program(Two)` -> `BexEngine` execution!
#[tokio::test]
async fn drop_salsa_multi_package_bcu_e2e_vm_execution() {
    let (serialized, root_idx) = {
        let (db, app) = build_multi_package_db();

        // Collect all source-backed roots in the same deterministic order as `CheckedWorld`.
        let mut raw_roots: Vec<SourceRoot> = Vec::new();
        for &pkg in world_roots(&db, app) {
            if pkg != app && pkg.files(&db).is_empty() && pkg.interface(&db).is_none() {
                continue;
            }
            raw_roots.push(pkg);
        }
        let ordered_roots = program_order(&db, app, &raw_roots);
        let root_to_idx: std::collections::HashMap<SourceRoot, PackageIdx> = ordered_roots
            .iter()
            .enumerate()
            .map(|(i, &r)| (r, PackageIdx::new(u32::try_from(i).expect("idx fits u32"))))
            .collect();
        let root_idx = root_to_idx[&app];

        let lang = lang_roots(&db);
        let viewpoint = Viewpoint::user_facing(&db, app);

        let mut serialized = Vec::with_capacity(ordered_roots.len());
        for &pkg in &ordered_roots {
            let meta = export_interface(&db, pkg);
            let module = lower_package_local(&db, pkg, OptLevel::Zero)
                .as_ref()
                .unwrap_or_else(|e| panic!("O0 lowering failed: {e:?}"));

            let meta_bytes = meta
                .encode_artifact()
                .expect("BcuMeta::encode_artifact succeeds");
            let bcu_bytes = module
                .encode_artifact()
                .expect("BcuModule::encode_artifact succeeds");
            assert!(!meta_bytes.is_empty());
            assert!(!bcu_bytes.is_empty());

            let kind = match lang.package_of(pkg) {
                Some(language) => PackageKind::Language(language),
                None => PackageKind::Ordinary,
            };
            let name = viewpoint.display_label(pkg);
            let mut edges = Vec::new();
            for (edge_name, target_root) in edge_table(&db, pkg) {
                if let Some(&target) = root_to_idx.get(target_root) {
                    edges.push(PackageEdge {
                        name: edge_name.clone(),
                        target,
                    });
                }
            }

            serialized.push(SerializedPackage {
                kind,
                name,
                edges,
                meta_bytes,
                bcu_bytes,
            });
        }

        // Explicitly destroy the Salsa database before linking, optimizing, or emitting!
        drop(db);
        (serialized, root_idx)
    };

    // Everything from here on is 100% Salsa-free: raw bytes -> link -> O2 -> emit -> VM.
    let decoded: Vec<(PackageKind, Name, Vec<PackageEdge>, BcuMeta, BcuModule)> = serialized
        .into_iter()
        .map(|pkg| {
            let meta = BcuMeta::decode_artifact(&pkg.meta_bytes)
                .expect("BcuMeta::decode_artifact succeeds");
            let module = BcuModule::decode_artifact(&pkg.bcu_bytes)
                .expect("BcuModule::decode_artifact succeeds");
            (pkg.kind, pkg.name, pkg.edges, meta, module)
        })
        .collect();

    let inputs: Vec<MirPackageInput<'_>> = decoded
        .iter()
        .map(
            |(kind, display_name, edges, meta, module)| MirPackageInput {
                display_name: display_name.clone(),
                kind: *kind,
                edges: edges.clone(),
                meta,
                module,
            },
        )
        .collect();

    let mut linked = baml_mir_linker::link(&inputs, root_idx).expect("MIR link succeeds");
    let mut linked2 = linked.clone();
    baml_mir_linker::optimize(&mut linked, OptLevel::Two);
    baml_mir_linker::optimize(&mut linked2, OptLevel::Two);
    assert_eq!(
        linked, linked2,
        "baml_mir_linker::optimize(Two) must be deterministic across parallel runs"
    );

    // Inspect optimized linked MIR to verify O2 passes actually fired:
    let find_root_body = |fn_name: &str| -> &baml_bcu::mir::MirFunctionBody {
        let root_pkg = linked.package(root_idx);
        for fid_raw in root_pkg.func_range.clone() {
            let (_, lf) = &linked.funcs[fid_raw as usize];
            if let baml_bcu::FuncKey::Free(wire) = &lf.key
                && wire.namespace().is_empty()
                && wire.name().as_str() == fn_name
                && let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &lf.body.kind
            {
                return body;
            }
        }
        panic!("root function `{fn_name}` not found in linked MIR");
    };

    // (a) Constant folding: `6 * 7 + (10 - 2)` -> `50` (zero int BinaryOps left!) and
    // `"bcu" + "_" + "o2"` + `":"` -> `"bcu_o2:"` (materialized into bb0 before to_string call)!
    let cf_body = find_root_body("test_o2_constant_folding");
    assert!(
        !cf_body.blocks.iter().flat_map(|b| &b.statements).any(|s| {
            matches!(
                s.kind,
                baml_bcu::mir::StatementKind::Assign {
                    value: baml_bcu::mir::Rvalue::BinaryOp {
                        kind: baml_bcu::mir::OperandKind::Int,
                        ..
                    },
                    ..
                }
            )
        }),
        "O2 constant folding should eliminate all integer BinaryOp statements in test_o2_constant_folding: {cf_body:#?}"
    );
    assert!(
        cf_body.blocks.iter().flat_map(|b| &b.statements).any(|s| {
            matches!(
                &s.kind,
                baml_bcu::mir::StatementKind::Assign {
                    value: baml_bcu::mir::Rvalue::Use(baml_bcu::mir::Operand::Constant(
                        baml_bcu::mir::Constant::String(prefix)
                    )),
                    ..
                } if prefix == "bcu_o2:"
            )
        }),
        "O2 constant folding + fold_concat_parts should fold `\"bcu\" + \"_\" + \"o2\"` and `\":\"` into `\"bcu_o2:\"`"
    );

    // (b) Loop hoisting + rotation: thread-local `xs.length()` hoisted once, loop rotated (2 branches).
    let loop_body = find_root_body("test_o2_loop_hoist_and_rotate");
    let loop_lens = loop_body
        .blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter(|s| {
            matches!(
                s.kind,
                baml_bcu::mir::StatementKind::Assign {
                    value: baml_bcu::mir::Rvalue::Len(_),
                    ..
                }
            )
        })
        .count();
    let loop_branches = loop_body
        .blocks
        .iter()
        .filter(|b| matches!(b.terminator, Some(baml_bcu::mir::Terminator::Branch { .. })))
        .count();
    assert_eq!(
        loop_lens, 1,
        "O2 loop hoisting should keep exactly one Rvalue::Len outside the rotated loop"
    );
    assert_eq!(
        loop_branches, 2,
        "O2 loop rotation should duplicate the loop header branch to the bottom latch"
    );

    // (c) Post-inline scalar replacement: `make_temp_tag` + `weighted` inline into
    // `test_o2_post_inline_scalar_replace`, and `core.Tag` is completely scalar-replaced!
    let sr_body = find_root_body("test_o2_post_inline_scalar_replace");
    assert!(
        !sr_body.blocks.iter().flat_map(|b| &b.statements).any(|s| {
            matches!(
                s.kind,
                baml_bcu::mir::StatementKind::Assign {
                    value: baml_bcu::mir::Rvalue::Aggregate {
                        kind: baml_bcu::mir::AggregateKind::Class { .. },
                        ..
                    },
                    ..
                }
            )
        }),
        "O2 post-inline scalar replacement should eliminate core.Tag allocation in test_o2_post_inline_scalar_replace: {sr_body:#?}"
    );

    // (d) Cleanup finalizer guard: `core.TrackedResource` in `drop_resource` MUST NOT be scalar-replaced!
    let drop_res_body = find_root_body("drop_resource");
    assert!(
        drop_res_body
            .blocks
            .iter()
            .flat_map(|b| &b.statements)
            .any(|s| {
                matches!(
                    s.kind,
                    baml_bcu::mir::StatementKind::Assign {
                        value: baml_bcu::mir::Rvalue::Aggregate {
                            kind: baml_bcu::mir::AggregateKind::Class { .. },
                            ..
                        },
                        ..
                    }
                )
            }),
        "class with cleanup finalizer (TrackedResource) must NOT be scalar-replaced in drop_resource"
    );

    let program =
        emit_linked_program(&linked, OptLevel::Two).expect("emit_linked_program succeeds");

    // Verify determinism: two parallel `emit_linked_program` runs produce byte-identical output.
    let program2 =
        emit_linked_program(&linked, OptLevel::Two).expect("second emit_linked_program succeeds");
    assert_eq!(
        borsh::to_vec(&program).expect("serialize program 1"),
        borsh::to_vec(&program2).expect("serialize program 2"),
        "emit_linked_program must be byte-deterministic across runs"
    );

    // Verify GenericFunction deduplication (`core.identity<core.Tag>` from
    // `get_tag_identity_a` and `get_tag_identity_b` intern to ONE pooled object).
    let identity_tag_fn_obj = baml_tests::engine::function_index(&program, "core.identity")
        .expect("core.identity exists");
    let identity_slot = program
        .globals
        .iter()
        .position(
            |v| matches!(v, bex_vm_types::ConstValue::Object(o) if o.raw() == identity_tag_fn_obj),
        )
        .expect("core.identity global slot");
    let tag_tag =
        baml_tests::engine::declared_type_tag(&program, "core.Tag").expect("core.Tag type tag");
    let pooled_identity_tag_count = program
        .objects
        .iter()
        .filter(|obj| match obj {
            Object::GenericFunction(gf) => {
                gf.function.raw() == identity_slot
                    && matches!(
                        gf.type_args.as_ref(),
                        [bex_vm_types::RealizedTy::Class(head, args)]
                            if head.tag() == tag_tag && args.is_empty()
                    )
            }
            _ => false,
        })
        .count();
    assert_eq!(
        pooled_identity_tag_count, 1,
        "core.identity<core.Tag> referenced across two functions must intern to a single Object::GenericFunction"
    );

    // Verify O2 Salsa-free escape analysis emitted thread-local instructions.
    let escape_fn_idx =
        baml_tests::engine::function_index(&program, "user.test_thread_local_escape_opt")
            .expect("test_thread_local_escape_opt exists");
    let Object::Function(escape_fn) =
        &program.objects[bex_vm_types::ObjectIndex::from_raw(escape_fn_idx)]
    else {
        panic!("expected Function object");
    };
    let has_local_instruction = escape_fn.bytecode.instructions.iter().any(|inst| {
        matches!(
            inst,
            Instruction::LoadFieldLocal(_)
                | Instruction::StoreFieldLocal(_)
                | Instruction::ContainerLenLocal
                | Instruction::LoadArrayElementLocal
                | Instruction::StoreArrayElementLocal
                | Instruction::CallLocal { .. }
        )
    });
    assert!(
        has_local_instruction,
        "O2 emit_linked_program should emit thread-local specialized instructions in test_thread_local_escape_opt, got: {:?}",
        escape_fn.bytecode.instructions
    );

    let results = run_all_scenarios(program).await;
    assert_expected_results(&results);
}

/// Parity test: the new `.bcu` pipeline (`CheckedWorld::compile`) and the
/// legacy `emit_package` + `baml_linker` pipeline (`CheckedWorld::compile_with(..., &NoCache)`)
/// must produce identical runtime results at BOTH `OptLevel::Zero` and `OptLevel::Two`.
#[tokio::test]
async fn bcu_pipeline_matches_legacy_linker_at_o0_and_o2() {
    let (db, app) = build_multi_package_db();
    let world = CheckedWorld::collect(&db, app).expect("world checks clean");

    for opt in [OptLevel::Zero, OptLevel::Two] {
        let bcu_program = world
            .compile(opt)
            .unwrap_or_else(|e| panic!("CheckedWorld::compile({opt:?}) failed: {e:?}"));
        let legacy_program = world.compile_with(opt, &NoCache).unwrap_or_else(|e| {
            panic!("CheckedWorld::compile_with({opt:?}, &NoCache) failed: {e:?}")
        });

        let bcu_results = run_all_scenarios(bcu_program).await;
        let legacy_results = run_all_scenarios(legacy_program).await;

        assert_expected_results(&bcu_results);
        assert_eq!(
            bcu_results, legacy_results,
            "BCU pipeline and legacy linker pipeline diverged at {opt:?}"
        );
    }
}

/// Verifies `BcuModule` lowering populates `RustFnMeta` (`crate_name` with class->method
/// inheritance + `RustDirectives`) and `RustClassMeta` (`crate_name`) on `rust` items,
/// leaves `rust: None` on `builtin function` compiler intrinsics and plain classes,
/// and round-trips identically through Borsh `.bcu` encoding and `baml_mir_linker`.
#[test]
fn bcu_lowering_populates_rust_fn_and_class_meta_and_round_trips() {
    use baml_base::{RustDirective, RustDirectives};
    use baml_bcu::{
        FuncKey, LocalTypeDecl, RustClassMeta, RustFnMeta, TypeDefId,
        mir::{BuiltinKind, MirFunctionKind},
    };
    use baml_type::WireName;

    let mut db = ProjectDatabase::new();
    let stdlib_root = db
        .add_source_root(
            SourceRootSpec::new("<builtin>/std_test", SourceRootKind::Stdlib)
                .named(Name::new("std_test")),
        )
        .expect("add stdlib root");
    db.file(
        "<builtin>/std_test/rust_meta.baml",
        r#"
//baml:effects none
//rust:async
rust "http" function fetch(url: string) -> string

//baml:dispatches none
//rust:gc
//rust:async
rust function gc_and_async() -> int

builtin function intrinsic_only() -> int

rust "http" class HttpHandle {
    rust function status(self) -> int
    //baml:effects none
    //rust:async
    rust function connect() -> HttpHandle
    rust "net" function socket_helper() -> int
}

rust class BareHandle {
    rust function ping(self) -> int
}

class PlainData {
    x: int,
}
"#,
    );

    let diags = collect_compiler2_diagnostics(&db);
    let errors: Vec<_> = diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "expected zero errors, got: {errors:#?}");

    let bcu_meta = export_interface(&db, stdlib_root);
    let module = lower_package_local(&db, stdlib_root, OptLevel::Zero)
        .as_ref()
        .expect("lower_package_local succeeds");

    // Round-trip through Borsh `.bcu` artifact encoding.
    let bytes = module.encode_artifact().expect("encode BcuModule");
    let decoded = BcuModule::decode_artifact(&bytes).expect("decode BcuModule");
    assert_eq!(module.as_ref(), &decoded);

    // Helper to look up local class decls by name.
    fn find_class<'a>(m: &'a BcuModule, name: &str) -> &'a baml_bcu::LocalClassDecl {
        m.type_defs
            .locals()
            .iter()
            .find_map(|def| match &def.decl {
                LocalTypeDecl::Class(c) if def.name.as_str() == name => Some(c),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing class {name}"))
    }

    assert_eq!(
        find_class(&decoded, "HttpHandle").rust,
        Some(RustClassMeta {
            crate_name: Some(Name::new("http")),
        })
    );
    assert_eq!(
        find_class(&decoded, "BareHandle").rust,
        Some(RustClassMeta { crate_name: None })
    );
    assert_eq!(find_class(&decoded, "PlainData").rust, None);

    // Helper to look up local functions by FuncKey.
    fn find_fn<'a>(m: &'a BcuModule, target: &FuncKey) -> &'a baml_bcu::LocalFunc {
        m.funcs
            .locals()
            .iter()
            .find(|lf| &lf.key == target)
            .unwrap_or_else(|| panic!("missing func {target:?}"))
    }

    let assert_builtin_rust = |lf: &baml_bcu::LocalFunc,
                               expected_kind: BuiltinKind,
                               expected_rust: Option<RustFnMeta>| {
        match &lf.body.kind {
            MirFunctionKind::Builtin { kind, rust, .. } => {
                assert_eq!(*kind, expected_kind);
                assert_eq!(*rust, expected_rust);
            }
            other => panic!("expected Builtin for {:?}, got {other:?}", lf.key),
        }
    };

    assert_builtin_rust(
        find_fn(
            &decoded,
            &FuncKey::Free(WireName::own(Vec::new(), Name::new("fetch"))),
        ),
        BuiltinKind::Io,
        Some(RustFnMeta {
            crate_name: Some(Name::new("http")),
            directives: RustDirectives::NONE.with(RustDirective::Async),
        }),
    );
    assert_builtin_rust(
        find_fn(
            &decoded,
            &FuncKey::Free(WireName::own(Vec::new(), Name::new("gc_and_async"))),
        ),
        BuiltinKind::Vm,
        Some(RustFnMeta {
            crate_name: None,
            directives: RustDirectives::NONE
                .with(RustDirective::Async)
                .with(RustDirective::Gc),
        }),
    );
    // `builtin function` compiler intrinsics own no callable `LocalFunc` slot
    // (lowered inline at call sites), and any `Intrinsic`/`Spawn` builtin MIR
    // function never carries `RustFnMeta`.
    assert!(
        !decoded.funcs.locals().iter().any(|lf| {
            lf.key == FuncKey::Free(WireName::own(Vec::new(), Name::new("intrinsic_only")))
        }),
        "builtin function compiler intrinsic should not emit a callable LocalFunc"
    );
    assert!(
        decoded.funcs.locals().iter().all(|lf| match &lf.body.kind {
            MirFunctionKind::Builtin {
                kind: BuiltinKind::Intrinsic | BuiltinKind::Spawn,
                rust,
                ..
            } => rust.is_none(),
            MirFunctionKind::Builtin {
                kind: BuiltinKind::Vm | BuiltinKind::Io,
                rust,
                ..
            } => rust.is_some(),
            MirFunctionKind::Bytecode(_) => true,
        }),
        "every Vm/Io builtin must have RustFnMeta and every Intrinsic/Spawn must have None"
    );

    let find_type_id = |m: &BcuModule, name: &str| {
        m.type_defs
            .locals()
            .iter()
            .enumerate()
            .find_map(|(idx, def)| {
                (def.name.as_str() == name)
                    .then(|| TypeDefId::new(u32::try_from(idx).expect("idx fits u32")))
            })
            .unwrap_or_else(|| panic!("missing TypeDefId for {name}"))
    };

    let http_handle_tid = find_type_id(&decoded, "HttpHandle");
    assert_builtin_rust(
        find_fn(
            &decoded,
            &FuncKey::Method {
                class: http_handle_tid,
                name: Name::new("status"),
            },
        ),
        BuiltinKind::Vm,
        Some(RustFnMeta {
            crate_name: Some(Name::new("http")),
            directives: RustDirectives::NONE,
        }),
    );
    assert_builtin_rust(
        find_fn(
            &decoded,
            &FuncKey::Method {
                class: http_handle_tid,
                name: Name::new("connect"),
            },
        ),
        BuiltinKind::Io,
        Some(RustFnMeta {
            crate_name: Some(Name::new("http")),
            directives: RustDirectives::NONE.with(RustDirective::Async),
        }),
    );
    assert_builtin_rust(
        find_fn(
            &decoded,
            &FuncKey::Method {
                class: http_handle_tid,
                name: Name::new("socket_helper"),
            },
        ),
        BuiltinKind::Vm,
        Some(RustFnMeta {
            crate_name: Some(Name::new("net")),
            directives: RustDirectives::NONE,
        }),
    );

    let bare_handle_tid = find_type_id(&decoded, "BareHandle");
    assert_builtin_rust(
        find_fn(
            &decoded,
            &FuncKey::Method {
                class: bare_handle_tid,
                name: Name::new("ping"),
            },
        ),
        BuiltinKind::Vm,
        Some(RustFnMeta {
            crate_name: None,
            directives: RustDirectives::NONE,
        }),
    );

    // Also verify `baml_mir_linker` relocation preserves `RustFnMeta` and `RustClassMeta`.
    let linked = baml_mir_linker::link(
        &[MirPackageInput {
            display_name: Name::new("std_test"),
            kind: PackageKind::Ordinary,
            edges: Vec::new(),
            meta: &bcu_meta,
            module: &decoded,
        }],
        PackageIdx::new(0),
    )
    .expect("baml_mir_linker::link succeeds");

    let linked_http_class = linked
        .type_defs
        .iter()
        .find_map(|(_, def)| match &def.decl {
            LocalTypeDecl::Class(c) if def.name.as_str() == "HttpHandle" => Some(c),
            _ => None,
        })
        .expect("linked HttpHandle");
    assert_eq!(
        linked_http_class.rust,
        Some(RustClassMeta {
            crate_name: Some(Name::new("http")),
        })
    );
    let linked_fetch = linked
        .funcs
        .iter()
        .find_map(|(_, lf)| match &lf.key {
            FuncKey::Free(wn) if wn.name().as_str() == "fetch" => Some(lf),
            _ => None,
        })
        .expect("linked fetch");
    assert_builtin_rust(
        linked_fetch,
        BuiltinKind::Io,
        Some(RustFnMeta {
            crate_name: Some(Name::new("http")),
            directives: RustDirectives::NONE.with(RustDirective::Async),
        }),
    );
}
