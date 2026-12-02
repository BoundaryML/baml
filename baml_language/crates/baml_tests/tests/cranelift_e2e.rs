//! End-to-end native executable tests for the clean-room Cranelift AOT stack:
//! BAML source -> `ProjectDatabase` -> `.bmeta` + `.bcu` bytes -> **`drop(db)`**
//! -> `baml_mir_linker::link` + `optimize(Two)` -> `baml_cranelift::compile`
//! -> link `.o` + `libbaml_runtime.a` via `cc` -> execute native binary.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_bcu::{BcuMeta, BcuModule, FuncId, FuncKey, mir::OptLevel};
use baml_compiler_diagnostics::Severity;
use baml_compiler2_hir::package::{edge_table, lang_roots, program_order, world_roots};
use baml_compiler2_hir_ty::{package_interface::export_interface, render::Viewpoint};
use baml_compiler2_mir::lower_package_local;
use baml_cranelift::{
    CompileOptions, CompileRoots, NativeObject, PackMode, PackTargetSpec, RuntimeProfile,
    TargetTriple,
};
use baml_db::{ProjectDatabase, SourceRootSpec, collect_compiler2_diagnostics};
use baml_mir_linker::{LinkedMirProgram, MirPackageInput, PackageEdge, PackageIdx, PackageKind};
use baml_tests::engine::TestDbExt;

/// Pure POD serialized package carried across `drop(db)`.
struct SerializedPackage {
    kind: PackageKind,
    name: Name,
    edges: Vec<PackageEdge>,
    meta_bytes: Vec<u8>,
    bcu_bytes: Vec<u8>,
}

/// Compiles a single-package BAML source string through the full drop-Salsa
/// `.bmeta` + `.bcu` -> `baml_mir_linker::link` + `optimize` pipeline.
fn link_single_package(source: &str, opt: OptLevel) -> LinkedMirProgram {
    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-e2e-app"));
        db.file("main.baml", source);

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML fixture should have zero diagnostics:\n{errors:#?}"
        );

        serialize_world_and_drop_db(db, app)
    };
    decode_and_link(serialized, root_idx, opt)
}

/// Serializes all packages in `db` to raw `.bmeta` + `.bcu` artifact bytes and
/// drops `db` before returning.
fn serialize_world_and_drop_db(
    db: ProjectDatabase,
    app: SourceRoot,
) -> (Vec<SerializedPackage>, PackageIdx) {
    let mut raw_roots: Vec<SourceRoot> = Vec::new();
    for &pkg in world_roots(&db, app) {
        if pkg != app && pkg.files(&db).is_empty() && pkg.interface(&db).is_none() {
            continue;
        }
        raw_roots.push(pkg);
    }
    let ordered_roots = program_order(&db, app, &raw_roots);
    let root_to_idx: HashMap<SourceRoot, PackageIdx> = ordered_roots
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
            .unwrap_or_else(|e| panic!("O0 MIR lowering failed: {e:?}"));

        let meta_bytes = meta.encode_artifact().expect("encode BcuMeta");
        let bcu_bytes = module.encode_artifact().expect("encode BcuModule");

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

    drop(db);
    (serialized, root_idx)
}

/// 100% Salsa-free decoding, MIR linking, and post-link optimization.
fn decode_and_link(
    serialized: Vec<SerializedPackage>,
    root_idx: PackageIdx,
    opt: OptLevel,
) -> LinkedMirProgram {
    let decoded: Vec<(PackageKind, Name, Vec<PackageEdge>, BcuMeta, BcuModule)> = serialized
        .into_iter()
        .map(|pkg| {
            let meta = BcuMeta::decode_artifact(&pkg.meta_bytes).expect("decode BcuMeta");
            let module = BcuModule::decode_artifact(&pkg.bcu_bytes).expect("decode BcuModule");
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
    if opt != OptLevel::Zero {
        baml_mir_linker::optimize(&mut linked, opt);
    }
    linked
}

/// Finds the `FuncId` of a root-package free function by short name.
fn find_root_func(program: &LinkedMirProgram, name: &str) -> FuncId {
    let pkg = program.package(program.root_package);
    for raw in pkg.func_range.clone() {
        let fid = FuncId::new(raw);
        let (_, lf) = program.func(fid);
        if let FuncKey::Free(wire) = &lf.key
            && wire.namespace().is_empty()
            && wire.name().as_str() == name
        {
            return fid;
        }
    }
    panic!("root function `{name}` not found");
}

/// Locates `libbaml_runtime.a` built by `cargo build --profile fasttest -p baml_runtime --features entry,checks`.
fn runtime_archive_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(Path::parent)
    {
        let candidate = profile_dir.join("libbaml_runtime.a");
        if candidate.exists() {
            return candidate;
        }
    }
    let fallback =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fasttest/libbaml_runtime.a");
    assert!(
        fallback.exists(),
        "libbaml_runtime.a not found at {} — run `cargo build --profile fasttest -p baml_runtime --features entry,checks` first",
        fallback.display()
    );
    fallback
}

/// Links `native_obj` against `libbaml_runtime.a` in `dir` and returns the executable path.
fn link_executable(dir: &Path, name: &str, native_obj: &NativeObject) -> PathBuf {
    let obj_path = dir.join(format!("{name}.o"));
    let bin_path = dir.join(name);
    std::fs::write(&obj_path, &native_obj.object).expect("write .o file");

    let rt_lib = runtime_archive_path();
    let mut cmd = Command::new("cc");
    cmd.arg(&obj_path).arg(&rt_lib).arg("-o").arg(&bin_path);
    #[cfg(target_os = "linux")]
    cmd.args(["-lpthread", "-ldl", "-lm"]);

    let output = cmd.output().expect("invoke cc linker");
    assert!(
        output.status.success(),
        "cc link failed for `{name}`:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    bin_path
}

fn run_binary(bin: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("execute compiled binary")
}

/// Compiles `source` with `entry_fn` as a single packed executable, runs it,
/// and returns trimmed stdout (asserting exit status 0).
fn compile_and_run_single(
    source: &str,
    entry_fn: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    options: CompileOptions,
) -> String {
    let program = link_single_package(source, options.opt_level);
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, entry_fn);
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("entry_fn in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).expect("func_index fits u32"),
        display_name: entry_fn.to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &options,
    )
    .expect("baml_cranelift::compile succeeds");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), entry_fn, &obj);
    let out = run_binary(&bin, args, envs);
    assert!(
        out.status.success(),
        "binary `{entry_fn}` failed with status {:?}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

// ============================================================================
// 1. Arithmetic, loops, recursion (fib(20)), floats, strings, switch
// ============================================================================

#[test]
fn e2e_arithmetic_loops_recursion_floats_strings_switch() {
    let src = r#"
function fib(n: int) -> int throws never {
    if (n <= 1) {
        n
    } else {
        fib(n - 1) + fib(n - 2)
    }
}

function classify(x: int) -> string throws never {
    match (x) {
        0 => "zero",
        1 => "one",
        2 => "two",
        _ => "many",
    }
}

function main_test() -> string throws never {
    let f20 = fib(20);
    let sum = 0;
    let i = 1;
    while (i <= 10) {
        sum += i;
        i += 1;
    }
    let math = ((100 - 37) * 2) / 3 + (17 % 5) + ((6 & 3) | (1 << 3));
    let fl = (1.5 + 2.25) * 2.0;
    let sw = classify(0) + "," + classify(2) + "," + classify(99);
    `${f20}|${sum}|${math}|${fl}|${sw}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    // fib(20) = 6765
    // sum(1..=10) = 55
    // math = (63*2)/3 + 2 + (2 | 8) = 42 + 2 + 10 = 54
    // fl = 7.5
    assert_eq!(out, "6765|55|54|7.5|zero,two,many");
}

// ============================================================================
// 2. Classes, nested mutation, arrays, maps, tuples, enums
// ============================================================================

#[test]
fn e2e_classes_arrays_maps_tuples_enums() {
    let src = r#"
enum Color {
    Red
    Green
    Blue
}

class Counter {
    value: int,
}

class Holder {
    label: string,
    counter: Counter,
}

function color_code(c: Color) -> int throws never {
    match (c) {
        Color.Red => 10,
        Color.Green => 20,
        Color.Blue => 30,
    }
}

function main_test() -> string throws never {
    let h = Holder { label: "box", counter: Counter { value: 5 } };
    h.counter.value = h.counter.value + 7;

    let arr: int[] = [1, 2, 3];
    arr.push(4);
    arr.push(5);
    arr[0] = 10;
    let arr_sum = 0;
    for (let v in arr) {
        arr_sum += v;
    }

    let m: map<string, int> = { "a": 100 };
    m.set("b", 200);
    let has_a = m.has("a");
    let got_b = m.get("b") ?? -1;
    let m_len = m.length();

    let pair = (h.label, h.counter.value);
    let enum_sum = color_code(Color.Red) + color_code(Color.Blue);

    `${pair.0}:${pair.1}|${arr.length()}:${arr_sum}|${has_a}:${got_b}:${m_len}|${enum_sum}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    // arr = [10, 2, 3, 4, 5], len = 5, sum = 24
    assert_eq!(out, "box:12|5:24|true:200:2|40");
}

// ============================================================================
// 3. Optionals, unions, `is` / NarrowBind, match
// ============================================================================

#[test]
fn e2e_optionals_unions_narrow_bind_match() {
    let src = r#"
class Circle {
    radius: int,
}

class Rect {
    w: int,
    h: int,
}

function describe_val(v: int | string | null) -> string throws never {
    match (v) {
        let n: int => `int:${n * 2}`,
        let s: string => `str:${s}`,
        null => "none",
    }
}

function area(shape: Circle | Rect) -> int throws never {
    match (shape) {
        let c: Circle => c.radius * c.radius * 3,
        let r: Rect => r.w * r.h,
    }
}

function main_test() -> string throws never {
    let a = describe_val(21);
    let b = describe_val("hi");
    let c = describe_val(null);
    let s1 = area(Circle { radius: 4 });
    let s2 = area(Rect { w: 5, h: 6 });
    let opt: int? = 9;
    let is_int = opt is int;
    `${a}|${b}|${c}|${s1 + s2}|${is_int}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "int:42|str:hi|none|78|true");
}

// ============================================================================
// 4. Closures over mutable cells, Array.map (inlined loop_form), bound methods
// ============================================================================

#[test]
fn e2e_closures_cells_array_map_bound_methods() {
    let src = r#"
class Multiplier {
    factor: int,

    function apply(self, x: int) -> int throws never {
        self.factor * x
    }
}

function make_accumulator(start: int) -> (int) -> int throws never {
    let total = start;
    (delta: int) -> int throws never {
        total += delta;
        total
    }
}

function main_test() -> string throws never {
    let acc = make_accumulator(10);
    let a1 = acc(5);
    let a2 = acc(7);

    let nums = [1, 2, 3, 4, 5];
    let mapped = nums.map((x: int) -> int throws never { x * 2 + 1 });
    let msum = 0;
    for (let v in mapped) {
        msum += v;
    }

    let mult = Multiplier { factor: 6 };
    let bound = mult.apply;
    let bres = bound(7);

    `${a1}|${a2}|${msum}|${bres}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[],
        CompileOptions {
            opt_level: OptLevel::Two,
            ..CompileOptions::default()
        },
    );
    // a1=15, a2=22, mapped=[3,5,7,9,11] sum=35, bound(7)=42
    assert_eq!(out, "15|22|35|42");
}

// ============================================================================
// 5. Interfaces (implements + VirtualCall + VirtualFieldAccess + defaults)
// ============================================================================

#[test]
fn e2e_interfaces_virtual_call_and_field() {
    let src = r#"
interface Named {
    name: string,
    function greet(self) -> string throws never
    function shout(self) -> string throws never {
        self.greet() + "!"
    }
}

class Dog {
    age: int,
    name: string,

    implements Named {
        function greet(self) -> string throws never {
            "woof:" + self.name
        }
    }
}

class Cat {
    name: string,
    lives: int,

    implements Named {
        function greet(self) -> string throws never {
            "meow:" + self.name
        }
    }
}

function call_poly(n: Named) -> string throws never {
    n.name + "=" + n.shout()
}

function main_test() -> string throws never {
    let d = Dog { age: 3, name: "Rex" };
    let c = Cat { name: "Milo", lives: 9 };
    call_poly(d) + "|" + call_poly(c)
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "Rex=woof:Rex!|Milo=meow:Milo!");
}

// ============================================================================
// 6. Multi-frame throw / catch exception unwinding
// ============================================================================

#[test]
fn e2e_multi_frame_throw_catch_unwinding() {
    let src = r#"
function leaf(log: string[], should_throw: bool) -> int throws string {
    log.push("leaf");
    if (should_throw) {
        throw "boom"
    }
    42
}

function middle(log: string[], should_throw: bool) -> int throws string {
    defer {
        log.push("mid_defer");
    }
    log.push("mid");
    leaf(log, should_throw) + 1
}

function main_test() -> string throws never {
    let log: string[] = [];
    let caught = {
        defer {
            log.push("outer_defer");
        }
        middle(log, true)
    } catch (e) {
        let msg: string => `caught:${msg}`,
    };
    let ok_val = middle(log, false) catch (_) {
        _ => -1,
    };
    `${caught}|${ok_val}|${log.join(",")}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(
        out,
        "caught:boom|43|mid,leaf,mid_defer,outer_defer,mid,leaf,mid_defer"
    );
}

// ============================================================================
// 7. Multi-package globals + $init order (drop-Salsa .bmeta + .bcu)
// ============================================================================

#[test]
fn e2e_multi_package_globals_and_init_order() {
    let core_src = r#"
const BASE: int = 10

class CoreBox {
    x: int,
}
"#;
    let lib_src = r#"
const LIB_VAL: int = core.BASE + 25

function make_box(extra: int) -> core.CoreBox throws never {
    core.CoreBox { x: LIB_VAL + extra }
}
"#;
    let app_src = r#"
const APP_TOTAL: int = lib.LIB_VAL + core.BASE + 7

function main_test() -> int throws never {
    let b = lib.make_box(5);
    core.BASE * 1000 + lib.LIB_VAL * 100 + APP_TOTAL + b.x
}
"#;

    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-multipkg-app"));

        let core = db
            .add_source_root(
                SourceRootSpec::new("<builtin>/cl_core", SourceRootKind::Dependency)
                    .named(Name::new("core")),
            )
            .expect("add core");
        let lib = db
            .add_source_root(
                SourceRootSpec::new("<builtin>/cl_lib", SourceRootKind::Dependency)
                    .named(Name::new("lib")),
            )
            .expect("add lib");

        db.add_dependency(
            lib,
            Dependency {
                name: Name::new("core"),
                root: core,
            },
        )
        .expect("lib -> core");
        db.add_dependency(
            app,
            Dependency {
                name: Name::new("core"),
                root: core,
            },
        )
        .expect("app -> core");
        db.add_dependency(
            app,
            Dependency {
                name: Name::new("lib"),
                root: lib,
            },
        )
        .expect("app -> lib");

        db.file("<builtin>/cl_core/core.baml", core_src);
        db.file("<builtin>/cl_lib/lib.baml", lib_src);
        db.file("app.baml", app_src);

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "diagnostics: {errors:#?}");

        serialize_world_and_drop_db(db, app)
    };

    // 100% Salsa-free from here!
    let program = decode_and_link(serialized, root_idx, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, "main_test");
    let func_index = roots.funcs.iter().position(|&f| f == target_fid).unwrap();
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "multipkg".to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            ..CompileOptions::default()
        },
    )
    .expect("compile multipkg");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "multipkg", &obj);
    let out = run_binary(&bin, &[], &[]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // BASE=10, LIB_VAL=35, APP_TOTAL=52, b.x=40 => 10000 + 3500 + 52 + 40 = 13592
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "13592");
}

// ============================================================================
// 8. CLI arg parsing (--flag, --json-args, defaults, Subcommands, custom FromJson)
// ============================================================================

#[test]
fn e2e_cli_arg_parsing_subcommands_and_from_json() {
    let src = r#"
class Temp {
    celsius: float,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            let raw = baml.json.field(j, "c");
            let c = baml.json.to<float>(raw);
            Temp { celsius: c + 100.0 }
        }
    }
}

function greet(name: string, times: int = 2, excited: bool = false) -> string throws never {
    let suffix = if (excited) { "!" } else { "." };
    `${name}x${times}${suffix}`
}

function measure(t: Temp, scale: int = 1) -> float throws never {
    t.celsius * scale
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let greet_fid = find_root_func(&program, "greet");
    let measure_fid = find_root_func(&program, "measure");
    let greet_idx =
        u32::try_from(roots.funcs.iter().position(|&f| f == greet_fid).unwrap()).unwrap();
    let measure_idx =
        u32::try_from(roots.funcs.iter().position(|&f| f == measure_fid).unwrap()).unwrap();

    let pack = PackMode::Subcommands(vec![
        PackTargetSpec {
            func_index: greet_idx,
            display_name: "greet".to_string(),
            subcommand_name: "greet".to_string(),
        },
        PackTargetSpec {
            func_index: measure_idx,
            display_name: "measure".to_string(),
            subcommand_name: "measure".to_string(),
        },
    ]);

    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            ..CompileOptions::default()
        },
    )
    .expect("compile subcommands");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "cli_app", &obj);

    // (a) Default parameters omitted + --flag value.
    let out1 = run_binary(&bin, &["greet", "--name", "Ada"], &[]);
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out1.stdout).trim(), "Adax2.");

    // (b) Explicit flags including bare bool flag `--excited`.
    let out2 = run_binary(
        &bin,
        &["greet", "--name", "Bob", "--times", "5", "--excited"],
        &[],
    );
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out2.stdout).trim(), "Bobx5!");

    // (c) `--json-args` JSON object payload.
    let out3 = run_binary(
        &bin,
        &[
            "greet",
            "--json-args",
            r#"{"name":"Lin","times":3,"excited":true}"#,
        ],
        &[],
    );
    assert!(
        out3.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out3.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out3.stdout).trim(), "Linx3!");

    // (d) Custom `implements baml.FromJson` hook invoked during CLI arg parsing!
    // Input `{"c": 25.0}` -> FromJson adds +100.0 -> celsius = 125.0 -> * 2 = 250.0.
    let out4 = run_binary(
        &bin,
        &["measure", "--t", r#"{"c": 25.0}"#, "--scale", "2"],
        &[],
    );
    assert!(
        out4.status.success(),
        "custom FromJson failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out4.stdout),
        String::from_utf8_lossy(&out4.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out4.stdout).trim(), "250");
}

// ============================================================================
// 9. BAML_GC_STRESS=1 on allocating class/array/string/closure loop
// ============================================================================

#[test]
fn e2e_gc_stress_moving_cheney_preserves_live_locals() {
    let src = r#"
class Node {
    tag: string,
    id: int,
    items: int[],
}

function make_churn(prefix: string, k: int) -> Node throws never {
    // Allocate strings, arrays, and instances to force many GC cycles.
    let s1 = prefix + "_" + `${k}`;
    let arr: int[] = [k, k + 1, k + 2];
    arr.push(k + 3);
    Node { tag: s1, id: k, items: arr }
}

function main_test() -> string throws never {
    // Keep multiple heap objects live in locals across hundreds of allocations!
    let anchor_str = "root_" + "alive";
    let anchor_node = Node { tag: anchor_str, id: 777, items: [10, 20, 30] };
    let kept: Node[] = [];

    let acc = 0;
    let bump = (n: int) -> int throws never {
        // Closure capturing mutable cell + triggering allocation inside closure!
        let tmp = "iter_" + `${n}`;
        acc += n + tmp.length() - tmp.length();
        acc
    };

    let i = 0;
    while (i < 150) {
        let n = make_churn("node", i);
        if (i % 30 == 0) {
            kept.push(n);
        }
        bump(i);
        i += 1;
    }

    let kept_sum = 0;
    for (let kn in kept) {
        kept_sum += kn.id + kn.items[0] + kn.items[3];
    }

    `${anchor_str}|${anchor_node.tag}|${anchor_node.id}|${anchor_node.items[2]}|${kept.length()}|${kept_sum}|${acc}`
}
"#;

    // Checked profile routes EVERY allocation through the runtime slow path,
    // so `BAML_GC_STRESS=1` runs a full Cheney copying GC on EVERY allocation!
    let out_checked = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Checked,
            ..CompileOptions::default()
        },
    );

    // Also verify Release profile under `BAML_GC_STRESS=1`.
    let out_release = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            ..CompileOptions::default()
        },
    );

    // kept i = 0, 30, 60, 90, 120 (count = 5)
    // for each i: kn.id + kn.items[0] + kn.items[3] = i + i + (i + 3) = 3*i + 3
    // sum = 3*(0+30+60+90+120) + 15 = 3*300 + 15 = 915
    // acc = sum(0..150) = 149*150/2 = 11175
    let expected = "root_alive|root_alive|777|30|5|915|11175";
    assert_eq!(out_checked, expected);
    assert_eq!(out_release, expected);
}

// ============================================================================
// 10. Byte-for-byte determinism across two parallel compile runs
// ============================================================================

#[test]
fn e2e_byte_for_byte_determinism() {
    let src = r#"
enum Mode {
    Fast
    Slow
}

interface Scorer {
    function score(self, n: int) -> int throws never
}

class Entry {
    name: string,
    weight: int,

    implements Scorer {
        function score(self, n: int) -> int throws never {
            self.weight * n
        }
    }
}

function f1(a: int, b: int) -> int throws never { a + b }
function f2(e: Entry) -> string throws never { `${e.name}:${e.score(3)}` }
function f3(m: Mode) -> int throws never {
    match (m) {
        Mode.Fast => 1,
        Mode.Slow => 2,
    }
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let pack = PackMode::Single {
        func_index: 0,
        display_name: "det".to_string(),
    };
    let target = TargetTriple::host();
    let opts = CompileOptions {
        opt_level: OptLevel::Two,
        profile: RuntimeProfile::Release,
        emit_clif: false,
        emit_disassembly: false,
    };

    let obj1 =
        baml_cranelift::compile(&program, &roots, Some(&pack), &target, &opts).expect("compile 1");
    let obj2 =
        baml_cranelift::compile(&program, &roots, Some(&pack), &target, &opts).expect("compile 2");

    assert!(!obj1.object.is_empty());
    assert_eq!(
        obj1.object, obj2.object,
        "parallel baml_cranelift::compile must produce bit-for-bit identical .o bytes"
    );
}

// ============================================================================
// 11. Re-entrant BAML -> Rust -> BAML callback GC stress (AnchorSegment chain)
// ============================================================================

#[test]
fn e2e_reentrant_callback_gc_stress_anchor_segments() {
    let src = r#"
class Payload {
    label: string,
    values: int[],
}

class HeavyShow {
    id: int,
    tag: string,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            // Allocate heavily INSIDE a Rust->BAML ToString callback so Cheney GC
            // runs while BOTH this inner BAML frame AND the outer BAML caller's
            // live locals (strings, instances, arrays) are active across two
            // separate AnchorSegments!
            let parts: string[] = [];
            let k = 0;
            while (k < 25) {
                parts.push(self.tag + "_" + `${self.id + k}`);
                k += 1;
            }
            let tail = parts[parts.length() - 1];
            `Heavy(${self.id}:${self.tag}:${tail})`
        }
    }
}

function outer_caller(rounds: int) -> string throws never {
    // Keep multiple heap objects live in outer locals across every re-entrant callback!
    let outer_str = "outer_" + "survivor";
    let outer_payload = Payload { label: outer_str, values: [11, 22, 33] };
    let collected: string[] = [];

    let i = 0;
    while (i < rounds) {
        let h = HeavyShow { id: i, tag: "cb" + `${i}` };
        // Triggers BAML -> baml_rt_value_to_string (Rust) -> ToStringFn stub -> HeavyShow.to_string (BAML)!
        let rendered = `${h}`;
        if (i == 0 || i == rounds - 1) {
            collected.push(rendered);
        }
        i += 1;
    }

    `${outer_str}|${outer_payload.label}|${outer_payload.values[1]}|${collected.length()}|${collected[0]}|${collected[1]}`
}
"#;

    for profile in [RuntimeProfile::Checked, RuntimeProfile::Release] {
        let out = compile_and_run_single(
            src,
            "outer_caller",
            &["--rounds", "10"],
            &[("BAML_GC_STRESS", "1")],
            CompileOptions {
                opt_level: OptLevel::Two,
                profile,
                ..CompileOptions::default()
            },
        );
        assert_eq!(
            out, "outer_survivor|outer_survivor|22|2|Heavy(0:cb0:cb0_24)|Heavy(9:cb9:cb9_33)",
            "re-entrant GC stress failed for profile {profile:?}"
        );
    }
}

// ============================================================================
// 12. Generic `baml.json.decode<T>`, `@@json.omit_nulls`, & custom JSON hooks
// ============================================================================

#[test]
fn e2e_json_decode_generic_omit_nulls_and_structural_hooks() {
    let src = r#"
class Inner {
    n: int,
    note: string?,

    @@json.omit_nulls
}

class Wrapper {
    inner: Inner,
    extra: int,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            // Exercises `baml._to_json_default` without infinite recursion while
            // still honoring nested fields (and `Inner`'s `@@json.omit_nulls`).
            let base = baml._to_json_default(self);
            base
        }
    }

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            // Exercises `baml._from_json_structural_default<Wrapper>` without infinite recursion!
            let decoded: Wrapper = baml._from_json_structural_default<Wrapper>(j);
            Wrapper { inner: decoded.inner, extra: decoded.extra + 1 }
        }
    }
}

function main_test() -> string throws baml.json.DecodeError | baml.json.ParseError | baml.json.SerializationError {
    // 1. Generic `baml.json.decode<Wrapper>` materializing Constant::GenericFunction type_args.
    let w: Wrapper = baml.json.decode<Wrapper>(`{"inner":{"n":41,"note":null},"extra":9}`);
    // 2. Serialize back via custom `ToJson` -> `baml._to_json_default` -> `Inner` omits null `note`!
    let json_text = baml.json.stringify(w);
    `${w.inner.n}|${w.extra}|${json_text}`
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Checked,
            ..CompileOptions::default()
        },
    );
    assert_eq!(out, r#"41|10|{"extra":10,"inner":{"n":41}}"#);
}

// ============================================================================
// 13. Shifts (`<<`/`>>`), `baml_rt_fmod`, division-by-zero panic, & edge cases
// ============================================================================

#[test]
fn e2e_shifts_fmod_and_panic_messages() {
    let src = r#"
function is_truthy(v: float | string | null) -> int throws never {
    if (v) { 1 } else { 0 }
}

function shift_and_fmod_test(neg_one: int, pos_val: int, zero_f: float) -> string throws never {
    // Shift counts >= 64 saturate cleanly per `baml_type::int::{shl, shr}`.
    let s1 = pos_val << 64;
    let s2 = neg_one << 100;
    let s3 = pos_val >> 64;
    let s4 = neg_one >> 64;
    let s5 = (-8) >> 2;
    let s6 = 1 << 63;

    // Float modulo via `baml_rt_fmod`: `finite % +Inf == finite`, exact remainder.
    let inf = 1.0 / zero_f;
    let m1 = 1.5 % inf;
    let m2 = 10.5 % 3.0;

    // UnaryOp::Truthy on 0.0, -0.0, non-zero float, "", non-empty string, string slice, null.
    let empty_slice = "abc".slice(1, 1);
    let non_empty_slice = "abc".slice(1, 2);
    let t0 = is_truthy(zero_f);
    let t1 = is_truthy(-zero_f);
    let t2 = is_truthy(1.5);
    let t3 = is_truthy("");
    let t4 = is_truthy("hi");
    let t5 = is_truthy(empty_slice);
    let t6 = is_truthy(non_empty_slice);
    let t7 = is_truthy(null);

    `${s1}|${s2}|${s3}|${s4}|${s5}|${s6}|${m1}|${m2}|${t0}${t1}${t2}${t3}${t4}${t5}${t6}${t7}`
}

function trigger_div_by_zero(n: int, d: int) -> int throws never {
    n / d
}

function trigger_neg_shift(x: int, s: int) -> int throws never {
    x << s
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let f_ok = find_root_func(&program, "shift_and_fmod_test");
    let f_div = find_root_func(&program, "trigger_div_by_zero");
    let f_sh = find_root_func(&program, "trigger_neg_shift");

    let idx_of = |fid| u32::try_from(roots.funcs.iter().position(|&f| f == fid).unwrap()).unwrap();
    let pack = PackMode::Subcommands(vec![
        PackTargetSpec {
            func_index: idx_of(f_ok),
            display_name: "ok".to_string(),
            subcommand_name: "ok".to_string(),
        },
        PackTargetSpec {
            func_index: idx_of(f_div),
            display_name: "div".to_string(),
            subcommand_name: "div".to_string(),
        },
        PackTargetSpec {
            func_index: idx_of(f_sh),
            display_name: "sh".to_string(),
            subcommand_name: "sh".to_string(),
        },
    ]);

    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            ..CompileOptions::default()
        },
    )
    .expect("compile edge cases");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "edge_cases", &obj);

    // (a) Shifts >= 64 + float `% Inf`.
    let out_ok = run_binary(
        &bin,
        &[
            "ok",
            "--neg_one",
            "-1",
            "--pos_val",
            "42",
            "--zero_f",
            "0.0",
        ],
        &[],
    );
    assert!(
        out_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out_ok.stdout).trim(),
        format!("0|0|0|-1|-2|{}|1.5|1.5|00101010", i64::MIN)
    );

    // (b) Division-by-zero panic carries a non-empty descriptive message.
    let out_div = run_binary(&bin, &["div", "--n", "10", "--d", "0"], &[]);
    assert!(!out_div.status.success(), "div by zero must fail");
    let div_err = String::from_utf8_lossy(&out_div.stderr);
    assert!(
        div_err.contains("DivisionByZero"),
        "expected DivisionByZero in stderr, got: {div_err}"
    );

    // (c) Negative shift count raises a non-empty InvalidShift panic.
    let out_sh = run_binary(&bin, &["sh", "--x", "1", "--s", "-1"], &[]);
    assert!(!out_sh.status.success(), "negative shift must fail");
    let sh_err = String::from_utf8_lossy(&out_sh.stderr);
    assert!(
        sh_err.contains("InvalidShift"),
        "expected InvalidShift in stderr, got: {sh_err}"
    );
}

// ============================================================================
// 14. Tail-call optimization (`return_call`) + GC stress soundness
// ============================================================================

#[test]
fn e2e_tail_call_optimization_deep_recursion() {
    let src = r#"
class ChainNode {
    val: int,
    label: string,
    next: ChainNode?,
}

function tail_sum(n: int, acc: int) -> int throws never {
    if (n == 0) {
        return acc;
    }
    return tail_sum(n - 1, acc + n);
}

function mutual_a(n: int, acc: int) -> int throws never {
    if (n == 0) {
        return acc;
    }
    return mutual_b(n - 1, acc + 1);
}

function mutual_b(n: int, acc: int) -> int throws never {
    if (n == 0) {
        return acc;
    }
    return mutual_a(n - 1, acc + 2);
}

function tail_alloc(n: int, acc: ChainNode?, prefix: string) -> ChainNode? throws never {
    if (n == 0) {
        return acc;
    }
    let node = ChainNode { val: n, label: prefix + "!", next: acc };
    return tail_alloc(n - 1, node, prefix);
}

function sum_chain(node: ChainNode?, acc: int) -> int throws never {
    if (node is ChainNode) {
        return sum_chain(node.next, acc + node.val + node.label.length());
    }
    return acc;
}

function main_deep() -> string throws never {
    let s = tail_sum(200000, 0);
    let m = mutual_a(200000, 0);
    `${s}|${m}`
}

function main_alloc_gc() -> int throws never {
    let head = tail_alloc(50, null, "ab");
    sum_chain(head, 0)
}
"#;

    // 1. Deep tail recursion (200,000 frames) at O2 + verify CLIF emits `return_call`.
    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let f_deep = find_root_func(&program, "main_deep");
    let deep_idx = u32::try_from(roots.funcs.iter().position(|&f| f == f_deep).unwrap()).unwrap();
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&PackMode::Single {
            func_index: deep_idx,
            display_name: "main_deep".to_string(),
        }),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: true,
            emit_disassembly: false,
        },
    )
    .expect("compile tail-call deep recursion");

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    assert!(
        clif.contains("return_call "),
        "expected Cranelift `return_call` in CLIF for tail-recursive functions"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "tail_deep", &obj);
    let out = run_binary(&bin, &[], &[]);
    assert!(
        out.status.success(),
        "tail_deep failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // sum(1..=200000) = 200000 * 200001 / 2 = 20000100000
    // mutual_a(200000, 0): 100000 steps of +1 and 100000 steps of +2 = 300000
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "20000100000|300000"
    );

    // 2. Tail-recursive heap allocation under `BAML_GC_STRESS=1` + `RuntimeProfile::Checked`
    //    proving `return_call` + `AnchorSegment` + moving Cheney GC are 100% sound.
    //    sum(1..=50) = 1275, plus 50 * len("ab!") = 150 => 1425.
    let gc_out = compile_and_run_single(
        src,
        "main_alloc_gc",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Checked,
            ..CompileOptions::default()
        },
    );
    assert_eq!(gc_out, "1425");
}

// ============================================================================
// 15. Unboxed direct calls, defaulted/union params, re-entrant pinned reg, & can_throw
// ============================================================================

#[test]
fn e2e_unboxed_direct_calls_defaults_and_reentrant_pinned_reg() {
    let src = r#"
function pure_scale(n: int, factor: float, negate: bool) -> float throws never {
    let base = n * factor;
    if (negate) { -base } else { base }
}

function pure_is_even(n: int) -> bool throws never {
    // Bitwise check avoids `Mod` so `can_throw` stays strictly `false`.
    (n & 1) == 0
}

function with_default(a: int, b: int = 10, c: bool = true) -> int throws never {
    if (c) { a + b } else { a - b }
}

function with_union(v: int | string) -> int throws never {
    if (v is int) { v * 2 } else { v.length() }
}

function may_throw(x: int) -> int throws string {
    if (x < 0) {
        throw "neg_input";
    }
    x + 1
}

function forward_throw(x: int) -> int throws string {
    // Mixes non-throwing unboxed calls (`pure_is_even`) with throwing call (`may_throw`).
    let bonus = if (pure_is_even(x)) { 100 } else { 0 };
    may_throw(x) + bonus
}

class PinnedCheck {
    n: int,
    factor: float,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            // Re-entrant BAML -> Rust (`baml_rt_value_to_string`) -> BAML callback
            // invoking unboxed direct calls, defaulted params, and allocating strings.
            let scaled = pure_scale(self.n, self.factor, !pure_is_even(self.n));
            let d1 = with_default(self.n);
            let d2 = with_default(self.n, b = 3, c = false);
            `PC(${scaled},${d1},${d2})`
        }
    }
}

function main_test() -> string throws never {
    // 1. Direct unboxed calls (int, float, bool).
    let f1 = pure_scale(4, 2.5, false);
    let f2 = pure_scale(3, 1.5, true);
    let b1 = pure_is_even(8);
    let b2 = pure_is_even(9);

    // 2. Defaulted parameters (omitted and explicit) + union parameters.
    let def1 = with_default(5);
    let def2 = with_default(5, b = 20);
    let def3 = with_default(5, b = 20, c = false);
    let u1 = with_union(21);
    let u2 = with_union("hello");

    // 3. Re-entrant BAML -> `baml_rt_value_to_string` -> BAML callback verifying
    //    the pinned `mutator` register is preserved across Rust/C boundaries.
    let box_even = PinnedCheck { n: 6, factor: 0.5 };
    let box_odd = PinnedCheck { n: 5, factor: 2.0 };
    let s_even = `${box_even}`;
    let s_odd = `${box_odd}`;

    // 4. Throwing & catching through a mix of `can_throw = true` and `can_throw = false` callers.
    let ok_val = forward_throw(4) catch (_) {
        _ => -1,
    };
    let caught = {
        let _ = forward_throw(-3);
        "missed"
    } catch (e) {
        let msg: string => msg,
        _ => "other",
    };

    `${f1}|${f2}|${b1}|${b2}|${def1}|${def2}|${def3}|${u1}|${u2}|${s_even}|${s_odd}|${ok_val}|${caught}`
}
"#;

    let expected = "10|-4.5|true|false|15|25|-15|42|5|PC(3,16,3)|PC(-10,15,2)|105|neg_input";

    // Run under O0 + Checked profile + GC stress so MIR inlining never hides
    // real cross-function unboxed/boxed direct call boundaries.
    let out_o0_stress = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Zero,
            profile: RuntimeProfile::Checked,
            ..CompileOptions::default()
        },
    );
    assert_eq!(out_o0_stress, expected);

    // Run under O2 + Checked profile + GC stress (exercises pinned reg + re-entrant GC + unboxed ABI).
    let out_stress = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Checked,
            ..CompileOptions::default()
        },
    );
    assert_eq!(out_stress, expected);

    // Also run under Release profile + inspect CLIF to confirm `tail` call conv and unboxed scalar signatures.
    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let f_main = find_root_func(&program, "main_test");
    let main_idx = u32::try_from(roots.funcs.iter().position(|&f| f == f_main).unwrap()).unwrap();
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&PackMode::Single {
            func_index: main_idx,
            display_name: "main_test".to_string(),
        }),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: true,
            emit_disassembly: false,
        },
    )
    .expect("compile unboxed direct calls");

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    // Confirm `tail` calling convention and unboxed scalar signatures vs boxed defaulted/union params.
    assert!(
        clif.contains("(i64, f64, i8) -> f64 tail"),
        "expected unboxed `(i64, f64, i8) -> f64 tail` signature for `pure_scale` in CLIF"
    );
    assert!(
        clif.contains("(i64) -> i8 tail"),
        "expected unboxed `(i64) -> i8 tail` signature for `pure_is_even` in CLIF"
    );
    assert!(
        clif.contains("(i64, i64, i64, i64, i64) -> i64 tail"),
        "expected `(i64, i64, i64, i64, i64) -> i64 tail` (boxed defaulted params) for `with_default` in CLIF"
    );
    assert!(
        clif.contains("(i64, i64) -> i64 tail"),
        "expected `(i64, i64) -> i64 tail` (boxed union param) for `with_union` in CLIF"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "unboxed_release", &obj);
    let out = run_binary(&bin, &[], &[]);
    assert!(
        out.status.success(),
        "unboxed_release failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

// ============================================================================
// 16. Stack-arg `CallConv::Tail` (>6 int slots) + self-recursive stack-arg `return_call`
// ============================================================================

#[test]
fn e2e_tail_conv_stack_args_and_self_tail_call_gc_stress() {
    let src = r#"
class TagNode {
    label: string,
    count: int,
    next: TagNode?,
}

// 5 boxed params => 10 i64 slots (>6 int arg registers on AArch64 and x86_64,
// forcing stack arguments + `callee_pop_size > 0` in `CallConv::Tail`).
function combine_five_boxed(
    a: string,
    b: string,
    c: string,
    d: TagNode,
    e: string,
) -> string throws never {
    let fresh = TagNode { label: a + ":" + b, count: d.count + 1, next: d };
    `${fresh.label}|${c}|${fresh.count}|${e}`
}

// Self-recursive function with 1 unboxed int + 4 boxed params => 9 i64 slots (>6 int
// arg registers), eligible for self-recursive `return_call` (`incoming_args_diff == 0`)
// while allocating heap nodes and strings on every iteration.
function self_tail_stack_args(
    n: int,
    p1: string,
    p2: string,
    p3: string,
    acc: TagNode?,
) -> TagNode? throws never {
    if (n == 0) {
        return acc;
    }
    let next_node = TagNode {
        label: p1 + p2 + p3,
        count: n,
        next: acc,
    };
    return self_tail_stack_args(n - 1, p1, p2, p3, next_node);
}

function sum_tag_nodes(node: TagNode?, acc: int) -> int throws never {
    if (node is TagNode) {
        return sum_tag_nodes(node.next, acc + node.count + node.label.length());
    }
    return acc;
}

function main_test() -> string throws never {
    // Keep live heap strings and instances across calls to >6-arg `CallConv::Tail` callees.
    let live_s1 = "keep_" + "one";
    let live_s2 = "keep_" + "two";
    let live_node = TagNode { label: "root", count: 7, next: null };

    let combined = combine_five_boxed("alpha", "beta", "gamma", live_node, "omega");
    let head = self_tail_stack_args(25, "x", "y", "z", null);
    let total = sum_tag_nodes(head, 0);

    // sum(1..=25) = 325, plus 25 * len("xyz") = 75 => 400.
    `${combined}|${live_s1}|${live_s2}|${live_node.label}|${total}`
}
"#;

    let expected = "alpha:beta|gamma|8|omega|keep_one|keep_two|root|400";

    // Run at O0 (no inlining!) + Checked profile + GC stress.
    let out_o0 = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            opt_level: OptLevel::Zero,
            profile: RuntimeProfile::Checked,
            ..CompileOptions::default()
        },
    );
    assert_eq!(out_o0, expected);

    // Run at O2 + Checked profile + GC stress AND verify CLIF emits `return_call`
    // for the >6-slot self-recursive function.
    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let f_main = find_root_func(&program, "main_test");
    let main_idx = u32::try_from(roots.funcs.iter().position(|&f| f == f_main).unwrap()).unwrap();
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&PackMode::Single {
            func_index: main_idx,
            display_name: "main_test".to_string(),
        }),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Checked,
            emit_clif: true,
            emit_disassembly: false,
        },
    )
    .expect("compile stack-arg tail call test");

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    assert!(
        clif.contains("return_call "),
        "expected self-recursive `return_call` in CLIF for stack-arg function"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "stack_arg_tail", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stack_arg_tail failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

// ============================================================================
// 17. `Equals` class hook with unboxed `ret_abi == Bool` + exception path
// ============================================================================

#[test]
fn e2e_equals_hook_unboxed_bool_and_exception() {
    let src = r#"
class CustomKey {
    id: int,
    denom: int,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            // Triggers DivisionByZero panic when `self.denom == 0`, exercising
            // `build_eq_hook_adapter`'s unboxed `Bool` exception -> `*out = Value::NULL` path.
            let _ = 10 / self.denom;
            self.id == other.id
        }
    }
}

function main_test() -> string throws never {
    let a = CustomKey { id: 42, denom: 1 };
    let b = CustomKey { id: 42, denom: 2 };
    let c = CustomKey { id: 99, denom: 1 };
    let boom = CustomKey { id: 42, denom: 0 };

    // `baml._equals_structural_default` invokes `baml_rt_value_eq` -> `ClassObject::eq_fn`
    // (`build_eq_hook_adapter`) -> `CustomKey.eq` (`ret_abi == CallValAbi::Bool`).
    let eq_true = baml._equals_structural_default(a, b);
    let eq_false = baml._equals_structural_default(a, c);

    let caught_panic = {
        let _ = baml._equals_structural_default(boom, a);
        "missed"
    } catch_all_panics (e) {
        _ => "caught_eq_panic",
    };

    `${eq_true}|${eq_false}|${caught_panic}`
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let f_main = find_root_func(&program, "main_test");
    let main_idx = u32::try_from(roots.funcs.iter().position(|&f| f == f_main).unwrap()).unwrap();
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&PackMode::Single {
            func_index: main_idx,
            display_name: "main_test".to_string(),
        }),
        &TargetTriple::host(),
        &CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Checked,
            emit_clif: true,
            emit_disassembly: false,
        },
    )
    .expect("compile Equals hook test");

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    // `CustomKey.eq` keeps boxed class params (4 x i64) and unboxes `bool` return (`-> i8 tail`).
    assert!(
        clif.contains("(i64, i64, i64, i64) -> i8 tail"),
        "expected `(i64, i64, i64, i64) -> i8 tail` signature for `CustomKey.eq` in CLIF"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "equals_hook", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "equals_hook failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "true|false|caught_eq_panic"
    );
}

// ============================================================================
// 18. Transitive `can_throw` propagation through panic-only leaves
// ============================================================================

#[test]
fn e2e_transitive_can_throw_panic_leaves() {
    let src = r#"
function leaf_div(a: int, b: int) -> int throws never {
    a / b
}

function mid_div(a: int, b: int) -> int throws never {
    // Non-tail call ensures `mid_div` must emit an exception check after `leaf_div`.
    let q = leaf_div(a, b);
    q + 1
}

function leaf_index(xs: int[], i: int) -> int throws never {
    xs[i]
}

function mid_index(xs: int[], i: int) -> int throws never {
    // Non-tail call ensures `mid_index` must emit an exception check after `leaf_index`.
    let v = leaf_index(xs, i);
    v + 10
}

function main_test() -> string throws never {
    let ok_div = mid_div(20, 4);
    let ok_idx = mid_index([10, 20, 30], 1);

    let div_caught = {
        let _ = mid_div(10, 0);
        "missed_div"
    } catch_all_panics (e) {
        _ => "caught_div",
    };

    let idx_caught = {
        let _ = mid_index([10, 20], 99);
        "missed_idx"
    } catch_all_panics (e) {
        _ => "caught_idx",
    };

    `${ok_div}|${ok_idx}|${div_caught}|${idx_caught}`
}
"#;

    let expected = "6|30|caught_div|caught_idx";

    // Test at O0 (no inlining — proves transitive `can_throw` across `main -> mid -> leaf`)
    // and at O2.
    for opt in [OptLevel::Zero, OptLevel::Two] {
        let out = compile_and_run_single(
            src,
            "main_test",
            &[],
            &[],
            CompileOptions {
                opt_level: opt,
                profile: RuntimeProfile::Release,
                ..CompileOptions::default()
            },
        );
        assert_eq!(out, expected, "failed at opt={opt:?}");
    }
}
