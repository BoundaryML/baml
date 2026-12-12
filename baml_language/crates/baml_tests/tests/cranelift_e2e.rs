//! End-to-end native executable tests for the clean-room Cranelift AOT stack:
//! BAML source -> `ProjectDatabase` -> `.bmeta` + `.bcu` bytes -> **`drop(db)`**
//! -> `baml_mir_linker::link` + `optimize(Two)` -> `baml_cranelift::compile`
//! -> link `.o` + `libbex2_runtime.a` via `cc` -> execute native binary.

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

/// Locates `libbex2_runtime.a` built by `cargo build --profile fasttest -p bex2_runtime --features entry,checks`.
fn runtime_archive_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(Path::parent)
    {
        let candidate = profile_dir.join("libbex2_runtime.a");
        if candidate.exists() {
            return candidate;
        }
    }
    let fallback =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fasttest/libbex2_runtime.a");
    assert!(
        fallback.exists(),
        "libbex2_runtime.a not found at {} — run `cargo build --profile fasttest -p bex2_runtime --features entry,checks` first",
        fallback.display()
    );
    fallback
}

/// Locates `lib<crate_name>.a` built alongside `libbex2_runtime.a`.
fn std_archive_path(crate_name: &str) -> PathBuf {
    let filename = format!("lib{crate_name}.a");
    if let Ok(exe) = std::env::current_exe()
        && let Some(profile_dir) = exe.parent().and_then(Path::parent)
    {
        let candidate = profile_dir.join(&filename);
        if candidate.exists() {
            return candidate;
        }
    }
    let fallback =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/fasttest/{filename}"));
    assert!(
        fallback.exists(),
        "{filename} not found at {} — run unified `cargo build --profile fasttest -p bex2_runtime -p std_* --features bex2_runtime/entry,bex2_runtime/checks` first",
        fallback.display()
    );
    fallback
}

/// Links `native_obj` against its required `libstd_*.a` archives and
/// `libbex2_runtime.a` in `dir` and returns the executable path.
fn link_executable(dir: &Path, name: &str, native_obj: &NativeObject) -> PathBuf {
    let obj_path = dir.join(format!("{name}.o"));
    let bin_path = dir.join(name);
    std::fs::write(&obj_path, &native_obj.object).expect("write .o file");

    let rt_lib = runtime_archive_path();
    let std_libs: Vec<PathBuf> = native_obj
        .needed_rust_crates
        .iter()
        .map(|crate_name| std_archive_path(crate_name))
        .collect();

    let mut cmd = Command::new("cc");
    cmd.arg(&obj_path);
    #[cfg(target_os = "linux")]
    {
        if !std_libs.is_empty() {
            cmd.arg("-Wl,--start-group");
            for lib in &std_libs {
                cmd.arg(lib);
            }
            cmd.arg(&rt_lib).arg("-Wl,--end-group");
        } else {
            cmd.arg(&rt_lib);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        for lib in &std_libs {
            cmd.arg(lib);
        }
        cmd.arg(&rt_lib);
    }
    cmd.arg("-o").arg(&bin_path);
    #[cfg(target_os = "macos")]
    if native_obj.needs_io_runtime {
        cmd.args([
            "-framework",
            "Security",
            "-framework",
            "CoreFoundation",
            "-framework",
            "SystemConfiguration",
        ]);
    }
    #[cfg(target_os = "linux")]
    cmd.args(["-rdynamic", "-lpthread", "-ldl", "-lm"]);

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
    assert_eq!(String::from_utf8_lossy(&out4.stdout).trim(), "250.0");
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

/// Indirect calls that skip an optional argument or carry bound type arguments,
/// with a collection on every allocation.
#[test]
fn e2e_gc_stress_indirect_calls_with_omitted_and_type_args() {
    let src = r#"
class Tools {
    prefix string,
    function greet(self, name: string, punct: string = "!") -> string throws never {
        `${self.prefix} ${name}${punct}`
    }
}

function greet(name: string, greeting: string = "Hello", punct: string = "!") -> string throws never {
    `${greeting}, ${name}${punct}`
}

function tag<T>(x: T | string, punct: string = "!") -> string throws never {
    let kind = match (x) {
        let t: T => "T",
        _ => "other",
    };
    `${kind}${punct}`
}

function main_test() -> string {
    let acc: string[] = [];
    let tools = Tools { prefix: "Hey" };
    let named: (name: string, punct?: string) -> string throws never = greet;
    let typed: (x: int | string, punct?: string) -> string throws never = tag<int>;
    for (let i in [1, 2, 3]) {
        acc.push(reflect.call_any<string, never>(greet, { "name": `a${i}`, "punct": "?" }));
        acc.push(reflect.call_any<string, never>(tools.greet, { "name": `b${i}` }));
        acc.push(named(`c${i}`));
        acc.push(typed(i) + typed("s", punct = "."));
        acc.push(reflect.call_any<string, never>(typed, { "x": i }));
    }
    acc.join("|")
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
    assert_eq!(
        out,
        "Hello, a1?|Hey b1!|Hello, c1!|T!other.|T!|\
         Hello, a2?|Hey b2!|Hello, c2!|T!other.|T!|\
         Hello, a3?|Hey b3!|Hello, c3!|T!other.|T!"
    );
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
        // Triggers resumable BAML -> baml_rt_value_to_string_start -> TrampolineFn -> HeavyShow.to_string (zero Rust frames)!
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
    assert_eq!(out, r#"41|10|{"inner":{"n":41},"extra":10}"#);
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

    // (c) Negative shift count raises a non-empty NegativeBitShift panic.
    let out_sh = run_binary(&bin, &["sh", "--x", "1", "--s", "-1"], &[]);
    assert!(!out_sh.status.success(), "negative shift must fail");
    let sh_err = String::from_utf8_lossy(&out_sh.stderr);
    assert!(
        sh_err.contains("NegativeBitShift"),
        "expected NegativeBitShift in stderr, got: {sh_err}"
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

    let expected = "10.0|-4.5|true|false|15|25|-15|42|5|PC(3.0,16,3)|PC(-10.0,15,2)|105|neg_input";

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
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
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

// ============================================================================
// 19. Concurrency: `spawn` + `await` (values, errors, catch, Future methods)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_spawn_await_values_errors_and_catch() {
    let src = r#"
class Boom {
    code: int,
    msg: string,
}

function might_fail(fail: bool) -> int throws Boom {
    if (fail) {
        throw Boom { code: 42, msg: "kaboom" };
    }
    123
}

function main_test() -> string throws never {
    let f_ok = spawn { might_fail(false) };
    let v_ok = (await f_ok) catch (e) {
        let b: Boom => -b.code,
    };
    let ok_settled = f_ok.is_settled();
    let ok_result = f_ok.is_result();
    let ok_err = f_ok.is_error();
    let ok_cancel = f_ok.is_cancelled();
    let ok_state = match (f_ok.state()) {
        baml.future.State.Ready => "Ready",
        baml.future.State.Error => "Error",
        baml.future.State.Cancelled => "Cancelled",
        baml.future.State.Pending => "Pending",
    };

    let f_err = spawn { might_fail(true) };
    let v_err = (await f_err) catch (e) {
        let b: Boom => `err:${b.code}:${b.msg}`,
    };
    let err_is_err = f_err.is_error();
    let err_state = match (f_err.state()) {
        baml.future.State.Error => "Error",
        _ => "Other",
    };

    `${v_ok}|${ok_settled},${ok_result},${ok_err},${ok_cancel},${ok_state}|${v_err}|${err_is_err},${err_state}`
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "123|true,true,false,false,Ready|err:42:kaboom|true,Error"
    );
}

// ============================================================================
// 20. Concurrency: Future combinators (`all`, `all_settled`, `race`, `any`, `with_timeout`)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_future_combinators() {
    let src = r#"
class MyErr {
    label: string,
}

function main_test() -> string throws never {
    // 1. Future.all
    let all_vals = await baml.future.all([
        spawn { 10 },
        spawn { 20 },
        spawn { 30 },
    ]);
    let all_sum = all_vals[0] + all_vals[1] + all_vals[2];

    // 2. Future.all_settled (mix of success, typed error, and cancellation)
    let tok = baml.spawn.CancelToken.new();
    let f_s: baml.future.Future<int, MyErr> = spawn { 7 };
    let f_e: baml.future.Future<int, MyErr> = spawn {
        throw MyErr { label: "bad" };
        0
    };
    let f_c: baml.future.Future<int, MyErr> = spawn with tok {
        baml.sys.sleep(baml.time.Duration.from_seconds(5));
        99
    };
    let _ = tok.cancel();
    let settled = await baml.future.all_settled([f_s, f_e, f_c]);
    let settled_tags: string[] = [];
    for (let item in settled) {
        let tag = match (item) {
            let s: baml.future.Success<int> => `S:${s.value}`,
            let f: baml.future.Failure<MyErr> => `F:${f.error.label}`,
            let p: baml.future.Panicked => "P",
        };
        settled_tags.push(tag);
    }

    // 3. Future.race (fast winner beats slow sleeper)
    let r = await baml.future.race([
        spawn {
            baml.sys.sleep(baml.time.Duration.from_seconds(5));
            "slow"
        },
        spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
            "fast"
        },
    ]);

    // 4. Future.any (skips fast error and returns first success)
    let any_ok = (await baml.future.any([
        spawn {
            throw MyErr { label: "e1" };
            0
        },
        spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
            55
        },
    ])) catch (e) {
        let af: baml.future.AllFailed<MyErr> => -1,
    };

    // 5. Future.any when ALL fail -> AllFailed in input order
    let any_all_err = (await baml.future.any([
        spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
            throw MyErr { label: "first" };
            0
        },
        spawn {
            throw MyErr { label: "second" };
            0
        },
    ])) catch (e) {
        let af: baml.future.AllFailed<MyErr> => {
            `${af.errors[0].label},${af.errors[1].label}`
        },
    };

    // 6. Future.with_timeout (fast completes, slow times out with baml.errors.Timeout)
    let wt_ok = baml.future.with_timeout(baml.time.Duration.from_seconds(2), () -> {
        "in_time"
    }) catch (e) {
        let t: baml.errors.Timeout => "timed_out",
    };

    let wt_to = baml.future.with_timeout(baml.time.Duration.from_milliseconds(15), () -> {
        baml.sys.sleep(baml.time.Duration.from_seconds(5));
        "never"
    }) catch (e) {
        let t: baml.errors.Timeout => `timeout:${t.timeout_type}`,
    };

    `${all_sum}|${settled_tags.join(",")}|${r}|${any_ok}|${any_all_err}|${wt_ok}|${wt_to}`
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "60|S:7,F:bad,P|fast|55|first,second|in_time|timeout:limit"
    );
}

// ============================================================================
// 21. Concurrency: CancelToken hierarchy, `Root`, cancel-before-start, shielded `defer`
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_cancel_token_hierarchy_root_and_shielded_defer() {
    let src = r#"
class LogBox {
    entries: string[],
}

function main_test() -> string throws never {
    let log = LogBox { entries: [] };

    // 1. CancelToken.new + CancelToken.any + idempotent cancel() return count
    let t1 = baml.spawn.CancelToken.new();
    let t2 = baml.spawn.CancelToken.new();
    let any_tok = baml.spawn.CancelToken.any([t1, t2]);
    let c1 = t2.cancel();
    let c2 = t2.cancel();
    let any_fired = any_tok.is_cancelled();
    let t1_still_alive = !t1.is_cancelled();

    // 2. Task spawned with already-cancelled token never starts its body!
    let pre_ran = false;
    let f_pre = spawn with any_tok {
        pre_ran = true;
        99
    };
    let pre_caught = (await f_pre) catch_all_panics (e) {
        let c: baml.panics.Cancelled => "pre_cancelled",
        _ => "other",
    };

    // 3. Parent->child propagation, Root detachment, and shielded `defer` cleanup!
    let parent_tok = baml.spawn.CancelToken.new();
    let root_done: baml.future.Future<string, never>[] = [];
    let child_done: baml.future.Future<string, never>[] = [];

    let parent = spawn with parent_tok {
        defer {
            // Inside `defer` (BasicBlock::shielded == true): sleep MUST complete
            // despite `parent_tok` already being cancelled!
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
            log.entries.push("defer_ok");
        }
        let child = spawn {
            baml.sys.sleep(baml.time.Duration.from_seconds(5));
            "child_survived"
        };
        child_done.push(child);

        let detached = spawn with baml.spawn.Root.new() {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(25));
            "root_survived"
        };
        root_done.push(detached);

        baml.sys.sleep(baml.time.Duration.from_seconds(5));
        "parent_survived"
    };

    baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
    let _ = parent_tok.cancel();

    let parent_res = (await parent) catch_all_panics (e) {
        let c: baml.panics.Cancelled => "parent_cancelled",
        _ => "parent_other",
    };
    let child_res = (await child_done[0]) catch_all_panics (e) {
        let c: baml.panics.Cancelled => "child_cancelled",
        _ => "child_other",
    };
    let root_res = await root_done[0];

    `${c1},${c2},${any_fired},${t1_still_alive}|${pre_ran},${pre_caught}|${parent_res}|${child_res}|${root_res}|${log.entries.join(",")}`
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "1,0,true,true|false,pre_cancelled|parent_cancelled|child_cancelled|root_survived|defer_ok"
    );
}

// ============================================================================
// 22. Concurrency: `baml.sys.sleep` timers & cancellation during sleep
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_sleep_timers_and_cancel_during_sleep() {
    let src = r#"
function main_test() -> string throws never {
    // Three concurrent sleepers finish in timer order (5ms < 20ms < 40ms).
    let f1 = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(35));
        "third"
    };
    let f2 = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
        "first"
    };
    let f3 = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(18));
        "second"
    };
    let winner = await baml.future.race([f1, f2, f3]);

    // Cancelling a long sleeper returns promptly with Cancelled.
    let sleeper = spawn {
        baml.sys.sleep(baml.time.Duration.from_seconds(30));
        "woke"
    };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
    let cancelled = sleeper.cancel();
    let res = (await sleeper) catch_all_panics (e) {
        let c: baml.panics.Cancelled => "cancelled_ok",
        _ => "wrong_err",
    };

    `${winner}|${cancelled}|${res}`
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, "main_test");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main_test in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "main_test".to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile sleep timers");
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "sleep_timers", &obj);

    let t0 = std::time::Instant::now();
    let out = run_binary(
        &bin,
        &[],
        &[("BAML_WORKERS", "4"), ("BAML_TELEMETRY", "off")],
    );
    let elapsed = t0.elapsed();
    assert!(
        out.status.success(),
        "sleep_timers failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "first|true|cancelled_ok"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "cancelling 30s sleeper took too long: {elapsed:?}"
    );
}

// ============================================================================
// 23. Concurrency: `Semaphore` capacity limiting & multi-semaphore atomic admission
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_semaphore_and_multi_semaphore_admission() {
    let src = r#"
class Stats {
    current: int,
    peak: int,
    completed: int,
}

function main_test() -> string throws never {
    // 1. Non-positive capacity throws InvalidArgument.
    let bad_cap = {
        let _ = baml.sync.Semaphore.new(0);
        "missed"
    } catch (e) {
        let err: baml.errors.InvalidArgument => "invalid_ok",
    };

    // 2. Capacity-2 semaphore limits concurrent `spawn with sem` tasks to <= 2.
    let sem = baml.sync.Semaphore.new(2) catch (e) {
        _ => baml.sys.panic("unexpected")
    };
    let stats = Stats { current: 0, peak: 0, completed: 0 };
    let tasks: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < 12) {
        tasks.push(spawn with sem {
            baml.sync.atomic(stats, () -> {
                stats.current += 1;
                if (stats.current > stats.peak) {
                    stats.peak = stats.current;
                }
            });
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
            baml.sync.atomic(stats, () -> {
                stats.current -= 1;
                stats.completed += 1;
            });
            1
        });
        i += 1;
    }
    let _ = await baml.future.all(tasks);

    // 3. Multi-semaphore atomic admission: opposite orders [s1, s2] vs [s2, s1] never deadlock!
    let s1 = baml.sync.Semaphore.new(1) catch (e) {
        _ => baml.sys.panic("unexpected")
    };
    let s2 = baml.sync.Semaphore.new(1) catch (e) {
        _ => baml.sys.panic("unexpected")
    };
    let multi: baml.future.Future<int, never>[] = [];
    let j = 0;
    while (j < 8) {
        if (j % 2 == 0) {
            multi.push(spawn with s1, s2 {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(2));
                10
            });
        } else {
            multi.push(spawn with s2, s1 {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(2));
                20
            });
        }
        j += 1;
    }
    let multi_vals = await baml.future.all(multi);
    let multi_sum = 0;
    for (let v in multi_vals) {
        multi_sum += v;
    }

    // 4. Explicit acquire / Permit.release & `with`
    let p = sem.acquire();
    let active_while_held = sem.active_count();
    p.release();
    let active_after = sem.active_count();
    let with_val = sem.with(() -> { 77 });

    `${bad_cap}|${sem.capacity()}|${stats.peak <= 2}|${stats.completed}|${multi_sum}|${active_while_held},${active_after},${with_val}`
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(out, "invalid_ok|2|true|12|120|1,0,77");
}

// ============================================================================
// 24. Concurrency: `baml.sync.atomic` mutual exclusion, reentrancy, and opposite-order locking
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_sync_atomic_mutex_and_reentrancy() {
    let src = r#"
class Account {
    balance: int,

    function deposit(self, amount: int) -> void throws never {
        baml.sync.atomic(self, () -> void {
            self.balance += amount;
        })
    }
}

function transfer(from: Account, to: Account, amount: int) -> bool throws never {
    baml.sync.atomic([from, to], () -> bool {
        if (from.balance < amount) {
            return false;
        }
        // Reentrant nested atomic calls on `from` and `to`!
        from.deposit(-amount);
        to.deposit(amount);
        true
    })
}

function main_test() -> string throws never {
    let alice = Account { balance: 1000 };
    let bob = Account { balance: 1000 };

    // 40 concurrent opposite-direction transfers (20 A->B and 20 B->A) with GC pressure!
    let futs: baml.future.Future<bool, never>[] = [];
    let i = 0;
    while (i < 20) {
        futs.push(spawn { transfer(alice, bob, 10) });
        futs.push(spawn { transfer(bob, alice, 10) });
        i += 1;
    }
    let _ = await baml.future.all(futs);

    // Total conservation invariant: alice + bob == 2000, and both balanced at 1000!
    `${alice.balance}|${bob.balance}|${alice.balance + bob.balance}`
}
"#;

    for envs in [
        &[("BAML_WORKERS", "4")][..],
        &[("BAML_WORKERS", "4"), ("BAML_GC_STRESS", "1")][..],
        &[("BAML_WORKERS", "4"), ("BAML_MIGRATE_STRESS", "1")][..],
    ] {
        let out = compile_and_run_single(src, "main_test", &[], envs, CompileOptions::default());
        assert_eq!(out, "1000|1000|2000", "failed with envs={envs:?}");
    }
}

// ============================================================================
// 25. Concurrency: Multi-worker work-stealing `par_sum` (8 OSWorkers)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_multi_worker_work_stealing_par_sum() {
    let src = r#"
function par_sum(lo: int, hi: int) -> int throws never {
    let len = hi - lo;
    if (len <= 64) {
        let acc = 0;
        let i = lo;
        while (i < hi) {
            acc += i;
            i += 1;
        }
        return acc;
    }
    let mid = lo + len / 2;
    let left = spawn { par_sum(lo, mid) };
    let right_sum = par_sum(mid, hi);
    (await left) + right_sum
}

function main_test() -> int throws never {
    par_sum(1, 10001)
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "8")],
        CompileOptions::default(),
    );
    // sum(1..=10000) = 10000 * 10001 / 2 = 50005000
    assert_eq!(out, "50005000");
}

// ============================================================================
// 26. Concurrency: 10,000+ spawn/await GC stress & migration stress
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_10k_spawn_await_gc_and_migrate_stress() {
    let src = r#"
class Boxed {
    tag: string,
    val: int,
}

function run_wave(count: int) -> int throws never {
    let futs: baml.future.Future<Boxed, never>[] = [];
    let i = 0;
    while (i < count) {
        let n = i;
        futs.push(spawn {
            Boxed { tag: `item_${n}`, val: n }
        });
        i += 1;
    }
    let total = 0;
    let j = 0;
    while (j < count) {
        let b = await futs[j];
        total += b.val;
        j += 1;
    }
    total
}

function main_test(waves: int, per_wave: int) -> int throws never {
    let acc = 0;
    let w = 0;
    while (w < waves) {
        acc += run_wave(per_wave);
        w += 1;
    }
    acc
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, "main_test");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main_test in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "main_test".to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile 10k stress");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "stress_10k", &obj);

    // 1. Full 10,000 spawn/await tasks across 8 workers (20 waves x 500 = 10,000 tasks).
    let expected_10k = (20i64 * (500 * 499 / 2)).to_string();
    let out_norm = run_binary(
        &bin,
        &["--waves", "20", "--per_wave", "500"],
        &[("BAML_WORKERS", "8"), ("BAML_TELEMETRY", "off")],
    );
    assert!(
        out_norm.status.success(),
        "10k normal failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_norm.stdout),
        String::from_utf8_lossy(&out_norm.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out_norm.stdout).trim(),
        expected_10k
    );

    // 2. Same 10,000 tasks under `BAML_MIGRATE_STRESS=1` across 4 workers!
    let out_mig = run_binary(
        &bin,
        &["--waves", "20", "--per_wave", "500"],
        &[
            ("BAML_WORKERS", "4"),
            ("BAML_MIGRATE_STRESS", "1"),
            ("BAML_TELEMETRY", "off"),
        ],
    );
    assert!(
        out_mig.status.success(),
        "10k migrate stress failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_mig.stdout),
        String::from_utf8_lossy(&out_mig.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out_mig.stdout).trim(),
        expected_10k
    );

    // 3. Aggressive `BAML_GC_STRESS=1` + `BAML_MIGRATE_STRESS=1` combined (GC on every alloc!).
    let expected_gc = (4i64 * (40 * 39 / 2)).to_string();
    let out_gc = run_binary(
        &bin,
        &["--waves", "4", "--per_wave", "40"],
        &[
            ("BAML_WORKERS", "4"),
            ("BAML_GC_STRESS", "1"),
            ("BAML_MIGRATE_STRESS", "1"),
            ("BAML_TELEMETRY", "off"),
        ],
    );
    assert!(
        out_gc.status.success(),
        "GC+migrate stress failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_gc.stdout),
        String::from_utf8_lossy(&out_gc.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_gc.stdout).trim(), expected_gc);
}

// ============================================================================
// 27. Concurrency: STW Safepoint responsiveness (`hog` tight call-free loop + GC)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_stw_safepoint_hog_tight_loop() {
    let src = r#"
function tight_hog(iters: int) -> int throws never {
    let acc = 0;
    let i = 0;
    // Call-free tight loop: MUST still hit backedge safepoint poll for concurrent STW GC!
    while (i < iters) {
        acc = (acc * 31 + i) & 1073741823;
        i += 1;
    }
    acc
}

function alloc_gc_storm(rounds: int) -> int throws never {
    let last = 0;
    let r = 0;
    while (r < rounds) {
        let s = `round_${r}_payload_data`;
        last += s.length();
        if (r % 5 == 0) {
            baml.sys.collect_garbage();
        }
        r += 1;
    }
    last
}

function main_test() -> string throws never {
    let hog1 = spawn { tight_hog(5000000) };
    let hog2 = spawn { tight_hog(5000000) };
    let gc1 = spawn { alloc_gc_storm(200) };
    let gc2 = spawn { alloc_gc_storm(200) };
    let r1 = await hog1;
    let r2 = await hog2;
    let g1 = await gc1;
    let g2 = await gc2;
    `${r1 == r2}|${g1 == g2}|${g1 > 0}`
}
"#;

    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(out, "true|true|true");
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_single_worker_cooperative_preemption() {
    let src = r#"
class StopFlag {
    done bool
}

function busy_spin(flag: StopFlag) -> int throws never {
    let iters = 0;
    // Pure compiled CPU loop with NO sleep, I/O, or heap allocation:
    // on `BAML_WORKERS=1`, ONLY cooperative backedge preemption
    // (`baml_rt_safepoint_poll` -> `take_preempt_request_from_anchor` -> `baml_rt_yield`)
    // can yield the single OS worker so `sleeper` runs and flips `flag.done`.
    while (!flag.done) {
        iters += 1;
    }
    iters
}

function main_test() -> string throws never {
    let flag = StopFlag { done: false };
    let hog = spawn { busy_spin(flag) };
    let sleeper = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
        flag.done = true;
        42
    };
    let s = await sleeper;
    let iters = await hog;
    `${s}|${flag.done}|${iters > 0}`
}
"#;

    let program = link_single_package(src, OptLevel::default());
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, "main_test");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main_test in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).expect("func_index fits u32"),
        display_name: "single_worker_preempt".to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile single_worker_preempt");
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "single_worker_preempt", &obj);

    let t0 = std::time::Instant::now();
    let mut child = std::process::Command::new(&bin)
        .env("BAML_WORKERS", "1")
        .env("BAML_TELEMETRY", "off")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn single_worker_preempt binary");

    let hard_timeout = std::time::Duration::from_secs(10);
    loop {
        if child.try_wait().expect("poll child").is_some() {
            break;
        }
        if t0.elapsed() >= hard_timeout {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "single_worker_preempt timed out after {hard_timeout:?} — cooperative preemption failed to yield busy compiled loop on BAML_WORKERS=1"
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let out = child
        .wait_with_output()
        .expect("collect single_worker_preempt output");
    let elapsed = t0.elapsed();
    assert!(
        out.status.success(),
        "single_worker_preempt failed with status {:?}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42|true|true");
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "single-worker cooperative preemption took too long: {elapsed:?}"
    );
}

// ============================================================================
// 28. Async I/O (`std_fs` / `std_process`): `needs_io_runtime` gating, `baml.fs`, `baml.sys.shell`
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_async_io_gating_fs_and_shell() {
    // 1. Pure compute + spawn + sleep MUST NOT require async I/O runtime crates.
    let pure_src = r#"
function main_test() -> int throws never {
    let f = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
        42
    };
    await f
}
"#;
    let pure_prog = link_single_package(pure_src, OptLevel::Two);
    let pure_roots = CompileRoots::root_package(&pure_prog);
    let pure_obj = baml_cranelift::compile(
        &pure_prog,
        &pure_roots,
        None,
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile pure spawn+sleep");
    assert!(
        !pure_obj.needs_io_runtime,
        "pure compute + spawn + sleep must set needs_io_runtime == false"
    );

    // 2. Program calling `baml.fs` + `baml.sys.shell` + `baml.sys.pid` MUST set
    //    `needs_io_runtime == true` and execute cleanly (including under GC stress).
    let io_src = r#"
function main_test(path: string) -> string throws baml.errors.Io | baml.errors.ParseError | baml.errors.Timeout | baml.errors.InvalidArgument {
    let pid = baml.sys.pid();
    let n = baml.fs.write(path, "hello-from-bex2-io");
    let content = baml.fs.read(path);
    baml.fs.remove(path);
    let sh = baml.sys.shell("echo shell-ok", capture_output = true);
    let sh_out = string.from_utf8(sh.stdout);
    `${pid > 0}|${n}|${content}|${sh.ok()}|${sh_out}`
}
"#;
    let io_prog = link_single_package(io_src, OptLevel::Two);
    let io_roots = CompileRoots::root_package(&io_prog);
    let target_fid = find_root_func(&io_prog, "main_test");
    let func_index = io_roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main_test in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "main_test".to_string(),
    };
    let io_obj = baml_cranelift::compile(
        &io_prog,
        &io_roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile async I/O program");
    assert!(
        io_obj.needs_io_runtime,
        "program calling baml.fs/baml.sys.shell must set needs_io_runtime == true"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "io_test", &io_obj);
    let scratch_file = tmp.path().join("sample.txt");

    let out = run_binary(
        &bin,
        &["--path", scratch_file.to_str().unwrap()],
        &[("BAML_WORKERS", "4"), ("BAML_GC_STRESS", "1")],
    );
    assert!(
        out.status.success(),
        "io_test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "true|18|hello-from-bex2-io|true|shell-ok"
    );
}

#[test]
fn cranelift_e2e_uint8array_index_to_string_and_typed_json_errors() {
    let src = r#"
class User {
    name: string,
    age: int,
}

function test_uint8array_ops() -> string throws baml.errors.InvalidArgument {
    let b = "hello".to_utf8();
    let first = b[0];
    let last = b[-1];
    b[0] = 72; // 'H'
    b[1] = 256 + 105; // masked to 105 ('i')
    let mutated = b.to_string();
    let empty_str = uint8array.zeroes(0).to_string();

    let bad = uint8array.zeroes(3);
    bad[0] = 97; // 'a'
    bad[1] = 0x80; // invalid UTF-8 lead byte -> U+FFFD
    bad[2] = 98; // 'b'
    let lossy = bad.to_string();

    let oob_caught = {
        let _ = b[99];
        "no"
    } catch_all_panics (e) {
        _ => "oob",
    };

    `${first}|${last}|${mutated}|${empty_str.length()}|${lossy}|${oob_caught}`
}

function test_json_typed_errors() -> string throws never {
    let parse_res = {
        let _ = baml.json.decode<User>("{not valid json");
        "ok"
    } catch (e) {
        let err: baml.json.ParseError => `parse:${err.message.length() > 0}`,
        let err: baml.json.DecodeError => `wrong_decode:${err.path}`,
    };

    let decode_root_res = {
        let _ = baml.json.decode<User>("[1, 2, 3]");
        "ok"
    } catch (e) {
        let p: baml.json.ParseError => `wrong_parse:${p.message}`,
        let err: baml.json.DecodeError => `decode_root:${err.path == ""}:${err.message.length() > 0}`,
    };

    let decode_field_res = {
        let _ = baml.json.decode<User>("{\"name\":\"ada\",\"age\":\"bad\"}");
        "ok"
    } catch (e) {
        let p: baml.json.ParseError => `wrong_parse:${p.message}`,
        let err: baml.json.DecodeError => `decode_field:${err.path}:${err.message.length() > 0}`,
    };

    let parse_only_res = {
        let _ = baml.json.parse("[1,");
        "ok"
    } catch (e) {
        let err: baml.json.ParseError => `parse_only:${err.message.length() > 0}`,
    };

    let to_res = {
        let j = baml.json.parse("{\"name\":\"ada\",\"age\":\"bad\"}");
        let _ = baml.json.to<User>(j);
        "ok"
    } catch (e) {
        let p: baml.json.ParseError => `wrong_parse:${p.message}`,
        let err: baml.json.DecodeError => `to_err:${err.path}`,
    };

    let ser_res = {
        let _ = baml.json.stringify("hi".to_utf8());
        "ok"
    } catch (e) {
        let err: baml.json.SerializationError => `ser:${err.reason}:${err.path == ""}`,
    };

    `${parse_res}|${decode_root_res}|${decode_field_res}|${parse_only_res}|${to_res}|${ser_res}`
}

function main_test() -> string throws baml.errors.InvalidArgument {
    `${test_uint8array_ops()}##${test_json_typed_errors()}`
}
"#;
    let prog = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&prog);
    let target_fid = find_root_func(&prog, "main_test");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main_test in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "main_test".to_string(),
    };
    let obj = baml_cranelift::compile(
        &prog,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile correctness regression fixture");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "correctness_fixes_test", &obj);

    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "correctness_fixes_test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "104|111|Hillo|0|a\u{FFFD}b|oob##parse:true|decode_root:true:true|decode_field:.age:true|parse_only:true|to_err:.age|ser:uint8array:true"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_user_panic_interface_parity() {
    // Mirrors `panic_interface.rs::PARITY_MATRIX_SOURCE` on the Cranelift/bex2 native backend.
    let src = r#"
class MyPanic {
    code: int,
    msg: string,
    implements baml.panics.Panic {}
}

class BoxPanic<T> {
    value: T,
    implements baml.panics.Panic {}
}

class MyError {
    msg: string,
}

function throw_my_panic(code: int) -> int throws never {
    throw MyPanic { code: code, msg: "boom" };
}

function throw_box_panic(v: int) -> int throws never {
    throw BoxPanic<int> { value: v };
}

function throw_my_error() -> int throws MyError {
    throw MyError { msg: "ordinary" };
}

function divide(a: int, b: int) -> int throws never {
    a / b
}

function oob() -> int throws never {
    let arr = [1, 2, 3];
    arr[10]
}

function main() -> string throws never {
    // 1. User panic NOT caught by `catch (_)`, NOT caught by `catch_all (_)`.
    let c1_catch = {
        {
            throw_my_panic(11)
        } catch (e) {
            _ => -1
        }
    } catch (e) {
        let p: MyPanic => p.code
    };
    let c1_catch_all = {
        {
            throw_my_panic(12)
        } catch_all (e) {
            _ => -1
        }
    } catch (e) {
        let p: MyPanic => p.code
    };

    // 2. User panic CAUGHT by `catch (e) { MyPanic => ... }`.
    let c2 = throw_my_panic(22) catch (e) {
        let p: MyPanic => p.code
    };

    // 3. User panic CAUGHT by `catch (e) { baml.panics.Panic => ... }` and `catch_all_panics (_)`.
    let c3_iface = throw_my_panic(31) catch (e) {
        baml.panics.Panic => 31
    };
    let c3_cap = throw_my_panic(32) catch_all_panics (e) {
        _ => 32
    };

    // 4. Regular error NOT caught by `baml.panics.Panic`, CAUGHT by `catch (_)`.
    let c4 = {
        {
            throw_my_error()
        } catch (e) {
            baml.panics.Panic => -1
        }
    } catch (e) {
        _ => 44
    };

    // 5. Generic user panic `BoxPanic<int>` behaves identically.
    let c5_skip = {
        {
            throw_box_panic(51)
        } catch (e) {
            _ => -1
        }
    } catch (e) {
        let bp: BoxPanic<int> => bp.value
    };
    let c5_iface = throw_box_panic(52) catch (e) {
        baml.panics.Panic => 52
    };

    // 6. Builtin runtime panics (div0, OOB, baml.sys.panic, Cancelled) caught by `baml.panics.Panic`.
    let c6_div0 = divide(1, 0) catch (e) {
        baml.panics.Panic => 61
    };
    let c6_oob = oob() catch (e) {
        baml.panics.Panic => 62
    };
    let c6_sys = {
        baml.sys.panic("sys_boom");
        0
    } catch (e) {
        baml.panics.Panic => 63
    };
    let cancel_fut = spawn {
        baml.sys.sleep(baml.time.Duration.from_seconds(10));
        0
    };
    cancel_fut.cancel();
    let c6_cancel = (await cancel_fut) catch (e) {
        baml.panics.Panic => 64
    };

    // 7. `spawn { throw MyPanic }` + `await` propagates as panic, and `all_settled` captures Panicked.
    let f_spawn = spawn {
        throw_my_panic(71)
    };
    let c7_await = {
        {
            await f_spawn
        } catch (e) {
            _ => -1
        }
    } catch (e) {
        let p: MyPanic => p.code
    };
    let f_settled = spawn {
        throw_my_panic(72)
    };
    let outcomes = await baml.future.all_settled([f_settled]);
    let c7_settled = match (outcomes[0]) {
        baml.future.Panicked => 72,
        _ => -1,
    };

    `${c1_catch}:${c1_catch_all}:${c2}:${c3_iface}:${c3_cap}:${c4}:${c5_skip}:${c5_iface}:${c6_div0}:${c6_oob}:${c6_sys}:${c6_cancel}:${c7_await}:${c7_settled}`
}
"#;
    let prog = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&prog);
    let target_fid = find_root_func(&prog, "main");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "main".to_string(),
    };
    let obj = baml_cranelift::compile(
        &prog,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile user panic parity fixture");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "user_panic_parity_test", &obj);

    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "user_panic_parity_test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "11:12:22:31:32:44:51:52:61:62:63:64:71:72"
    );
}

#[test]
fn e2e_cleanup_interface_and_pure_baml_array_callbacks() {
    // Verifies BEP-093 `implements baml.Cleanup` hook registration & execution on
    // GC, alongside #5859's pure-BAML `Array` callbacks (`map`, `filter`, `reduce`,
    // `sort_by`, `flat_map`, `find`, `some`, `every`) compiled directly by Cranelift.
    let src = r#"
class Counter {
    value: int,
}

class Tracked {
    id: int,
    counter: Counter,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.counter.value += self.id;
        }
    }
}

function drop_tracked(counter: Counter) -> void throws never {
    let a = Tracked { id: 10, counter: counter };
    let b = Tracked { id: 32, counter: counter };
    let _ = a.id + b.id;
}

function main() -> string throws never {
    let counter = Counter { value: 0 };
    drop_tracked(counter);
    baml.sys.collect_garbage();
    // Allocate a few strings to force a second GC cycle under BAML_GC_STRESS too.
    let i = 0;
    while (i < 50) {
        let _ = `pad_${i}`;
        i += 1;
    }
    baml.sys.collect_garbage();

    let nums = [5, 1, 4, 2, 3];
    let doubled = nums.map((x: int) -> int { x * 2 });
    let evens = doubled.filter((x: int) -> bool { x >= 6 });
    let sum = evens.reduce((acc: int, x: int) -> int { acc + x }, 0);
    let sorted = [4, 1, 3, 2].sort_by((a: int, b: int) -> baml.ops.Ordering {
        if (a < b) { baml.ops.Ordering.Less } else if (a > b) { baml.ops.Ordering.Greater } else { baml.ops.Ordering.Equal }
    });
    let flat = [1, 2].flat_map((x: int) -> int[] { [x, x * 10] });
    let found = match (nums.find((x: int) -> bool { x > 3 })) {
        let v: int => v,
        null => -1,
    };
    let has_big = nums.some((x: int) -> bool { x == 5 });
    let all_pos = nums.every((x: int) -> bool { x > 0 });

    `${counter.value}|${sum}|${sorted[0]},${sorted[1]},${sorted[2]},${sorted[3]}|${flat.length()}:${flat[3]}|${found}|${has_big}|${all_pos}`
}
"#;
    let prog = link_single_package(src, OptLevel::Two);
    let roots = CompileRoots::root_package(&prog);
    let target_fid = find_root_func(&prog, "main");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "main".to_string(),
    };
    let obj = baml_cranelift::compile(
        &prog,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("compile cleanup + pure-BAML array callbacks fixture");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "cleanup_and_array_cb_test", &obj);

    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "cleanup_and_array_cb_test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "42|24|1,2,3,4|4:20|5|true|true"
    );
}

// ============================================================================
// 32. BEP-092: Real C-ABI execution through `baml_rust_workspace` +
//     `baml_native_rt` + `bex2_runtime` + `baml_cranelift`
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_bep092_rust_workspace_real_abi() {
    use baml_rust_workspace::{
        CodegenOptions, RuntimeDepSpec, generate_workspace, sync_workspace_to_disk,
    };

    let src = r#"
enum Mode {
    Fast
    Safe
}

class Point {
    x: int,
    y: int,
}

class ParseError {
    msg: string,
}

// Mode 1 (bare scalar C ABI — zero BamlCtx, zero argv/out, zero exception check)
rust function gcd(a: int, b: int) -> int throws never

// Mode 1 (marshaled owned sync — zero-copy &str input, owned String return)
rust function greet(name: string) -> string throws never

// Mode 1 (owned struct + enum + map + throws ParseError caught in BAML!)
rust function parse_point(input: string, mode: Mode) -> Point throws ParseError
rust function sum_map(scores: map<string, int>) -> int throws never

// Mode 1 multi-crate (`rust "fast" class`) with static constructor & `&self` method
rust "fast" class Counter {
    rust function new(initial: int) -> Counter throws never
    rust function inc(self, delta: int) -> int throws never
}

// Mode 3 (`//rust:gc` sync with Gc<'s>)
//rust:gc
rust function gc_triple(x: int) -> int throws never
//rust:gc
rust function gc_str_info(s: string) -> int throws never
//rust:gc
rust function gc_detach_and_build(n: int) -> int throws never

// Mode 2 (`//rust:async` suspending across a real background OS thread + Waker wakeup!)
//baml:effects none
//rust:async
rust function async_double(x: int) -> int throws never

// Mode 4 (`//rust:gc` + `//rust:async`: AsyncRoot surviving `.await` under BAML_GC_STRESS!)
//baml:dispatches none
//rust:gc
//rust:async
rust function gc_async_echo(tag: string) -> string throws never

// NB-75: panicking native sync & async Rust fns convert to catchable BAML UserPanic!
rust function panic_sync(msg: string) -> int throws never
//baml:effects none
//rust:async
rust function panic_async(msg: string) -> int throws never
// NB-75 + NB-92: panic after pushing roots must restore worker root mark via RootMarkGuard!
//rust:gc
rust function gc_root_depth() -> int throws never
//rust:gc
rust function panic_gc_mid_marshal() -> int throws never

function try_parse(s: string, m: Mode) -> string throws never {
    {
        let p = parse_point(s, m);
        `${p.x},${p.y}`
    } catch (e) {
        let err: ParseError => `ERR:${err.msg}`,
        _ => "ERR:other",
    }
}

function try_panic_sync() -> string throws never {
    {
        let _ = panic_sync("boom-sync");
        "no-panic"
    } catch_all_panics (e) {
        let p: baml.panics.UserPanic => `PANIC:${p.message}`,
        _ => "PANIC:other",
    }
}

function try_panic_async() -> string throws never {
    {
        let _ = panic_async("boom-async");
        "no-panic"
    } catch_all_panics (e) {
        let p: baml.panics.UserPanic => `PANIC:${p.message}`,
        _ => "PANIC:other",
    }
}

function try_panic_mid_marshal() -> string throws never {
    let before = gc_root_depth();
    let msg = {
        let _ = panic_gc_mid_marshal();
        "no-panic"
    } catch_all_panics (e) {
        let p: baml.panics.UserPanic => `PANIC:${p.message}`,
        _ => "PANIC:other",
    };
    let after = gc_root_depth();
    `${msg}:${before}->${after}`
}

function main() -> string throws never {
    let g = gcd(48, 18);
    let hi = greet("baml");
    let ok_pt = try_parse("10,20", Mode.Fast);
    let bad_pt = try_parse("nope", Mode.Safe);
    let msum = sum_map({ "a": 10, "b": 32 });

    let c = Counter.new(100);
    let c1 = c.inc(5);
    let c2 = c.inc(7);

    let g3 = gc_triple(14);
    let gstr = gc_str_info("hé🌍!");
    let gbuild = gc_detach_and_build(120);

    // Run real `//rust:async` and `//rust:gc`+`//rust:async` calls concurrently via `spawn`!
    let f1 = spawn { async_double(21) };
    let f2 = spawn { async_double(100) };
    let f3 = spawn { gc_async_echo("survives-await-and-gc-stress-1234567890") };
    let a1 = await f1;
    let a2 = await f2;
    let a3 = await f3;

    let ps = try_panic_sync();
    let pa = try_panic_async();
    let pm = try_panic_mid_marshal();

    `${g}|${hi}|${ok_pt}|${bad_pt}|${msum}|${c1},${c2}|${g3}|${gstr}|${gbuild}|${a1},${a2}|${a3}|${ps}|${pa}|${pm}`
}
"#;

    // 1. Compile BAML source (`bep092_pkg` native package + `workspace` caller) -> `.bmeta` + `.bcu`.
    let (pkg_name, root_bcu, dep_metas, serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let workspace = db.workspace(Path::new("/cranelift-bep092-ws"));
        let native_pkg = db
            .add_source_root(
                SourceRootSpec::new("<builtin>/bep092_pkg", SourceRootKind::Stdlib)
                    .named(Name::new("bep092_pkg")),
            )
            .expect("add stdlib-kind root for rust items");
        db.add_dependency(
            workspace,
            Dependency {
                name: Name::new("bep092_pkg"),
                root: native_pkg,
            },
        )
        .expect("add bep092_pkg dependency");
        db.file("<builtin>/bep092_pkg/main.baml", src);
        db.file(
            "entry.baml",
            r#"
function run_entry() -> string throws never {
    bep092_pkg.main()
}
"#,
        );

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BEP-092 BAML fixture should have zero diagnostics:\n{errors:#?}"
        );

        let root_bcu = lower_package_local(&db, native_pkg, OptLevel::Zero)
            .as_ref()
            .expect("lower native_pkg BCU")
            .clone();
        let resolver =
            baml_compiler2_mir::BcuResolver::new(&db, native_pkg, &root_bcu).expect("BcuResolver");
        let dep_metas: Vec<BcuMeta> = (0..root_bcu.dependencies.len())
            .map(|idx| {
                let slot = baml_type::wire::DepSlot::of_dependency_index(idx);
                let dep_root = resolver.resolve_slot(slot).expect("resolved dep slot");
                export_interface(&db, dep_root)
            })
            .collect();

        let pkg_name = Viewpoint::user_facing(&db, workspace)
            .display_label(native_pkg)
            .as_str()
            .to_string();
        let (serialized, root_idx) = serialize_world_and_drop_db(db, workspace);
        (pkg_name, root_bcu, dep_metas, serialized, root_idx)
    };

    // 2. Generate the multi-crate `baml_native/` workspace via `baml_rust_workspace`.
    let tmp = tempfile::tempdir().expect("tempdir");
    let native_dir = tmp.path().join("baml_native");
    let rt_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .join("baml_native_rt");
    let dep_refs: Vec<&BcuMeta> = dep_metas.iter().collect();
    let opts = CodegenOptions::with_runtime_dep(RuntimeDepSpec::Path(rt_path));
    let generated = generate_workspace(&pkg_name, &root_bcu, &dep_refs, &opts)
        .expect("generate_workspace succeeds");
    sync_workspace_to_disk(&native_dir, &generated).expect("sync_workspace_to_disk succeeds");

    // 3. Write real Rust implementations into `crates/default/src/lib.rs` and `crates/fast/src/lib.rs`.
    let default_impl = r#"
use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::task::{Context, Poll};

pub struct Natives;

struct ThreadedDouble {
    x: i64,
    started: bool,
    ready: Arc<AtomicBool>,
}

impl Future for ThreadedDouble {
    type Output = i64;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<i64> {
        if self.ready.load(Ordering::Acquire) {
            return Poll::Ready(self.x * 2);
        }
        if !self.started {
            self.started = true;
            let ready = Arc::clone(&self.ready);
            let waker = cx.waker().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(5));
                ready.store(true, Ordering::Release);
                waker.wake();
            });
        }
        Poll::Pending
    }
}

impl baml_bindings::Rust for Natives {
    fn gcd(mut a: i64, mut b: i64) -> i64 {
        while b != 0 {
            let t = b;
            b = a % b;
            a = t;
        }
        a
    }

    fn greet(name: &str) -> String {
        format!("hello,{name}!")
    }

    fn parse_point(
        input: &str,
        mode: baml_bindings::Mode,
    ) -> Result<baml_bindings::Point::Owned, baml_bindings::OwnedThrow<baml_bindings::ParseError::Owned>>
    {
        let parts: Vec<&str> = input.split(',').collect();
        if parts.len() != 2 {
            let tag = match mode {
                baml_bindings::Mode::Fast => "fast",
                baml_bindings::Mode::Safe => "safe",
            };
            return Err(baml_bindings::ParseError::Owned {
                msg: format!("bad({tag}):{input}"),
            }
            .into());
        }
        let x: i64 = parts[0].parse().unwrap_or(0);
        let y: i64 = parts[1].parse().unwrap_or(0);
        let boost = match mode {
            baml_bindings::Mode::Fast => 1,
            baml_bindings::Mode::Safe => 0,
        };
        Ok(baml_bindings::Point::Owned {
            x: x + boost,
            y: y + boost,
        })
    }

    fn sum_map(scores: Vec<(String, i64)>) -> i64 {
        scores.into_iter().map(|(_, v)| v).sum()
    }

    fn gc_triple<'s>(
        _gc: &mut baml_bindings::__rt::Gc<'s>,
        x: i64,
    ) -> Result<i64, baml_bindings::Panic<'s>> {
        Ok(x * 3)
    }

    fn gc_str_info<'s>(
        gc: &mut baml_bindings::Gc<'s>,
        s: baml_bindings::Root<'s, baml_bindings::Str>,
    ) -> Result<i64, baml_bindings::Panic<'s>> {
        let orig_chars = gc.str_len(&s);
        let orig_bytes = gc.str_byte_len(&s);
        let formatted = format!("[{}]-123456789012345678901234567890", gc.str(&s));
        let allocated = gc.alloc_str(&formatted);
        assert_eq!(gc.str(&allocated), formatted);
        assert_eq!(gc.str(&s), "hé🌍!");
        let alloc_chars = gc.str_len(&allocated);
        Ok((orig_chars * 1000 + orig_bytes * 100 + alloc_chars) as i64)
    }

    fn gc_detach_and_build<'s>(
        gc: &mut baml_bindings::Gc<'s>,
        n: i64,
    ) -> Result<i64, baml_bindings::Panic<'s>> {
        let count = usize::try_from(n).unwrap_or(0);
        let computed: usize = gc.detach(|| (0..count).count());
        let base_roots = gc.root_count();
        let mut builder = gc.array_builder::<baml_bindings::Str>(computed);
        for i in 0..computed {
            let _ = gc.try_scoped_unit::<std::convert::Infallible>(|sub| {
                let s = sub.alloc_str(&format!("item-{i:04}-012345678901234567890123456789"));
                builder.push(sub, s);
                Ok(())
            });
            assert!(
                gc.root_count() <= base_roots + 2,
                "NB-92 root stack grew unexpectedly: {} vs base {}",
                gc.root_count(),
                base_roots
            );
        }
        let arr = builder.finish();
        Ok(gc.array_len(&arr) as i64)
    }

    fn async_double(x: i64) -> impl Future<Output = i64> + Send {
        ThreadedDouble {
            x,
            started: false,
            ready: Arc::new(AtomicBool::new(false)),
        }
    }

    async fn gc_async_echo<'s>(
        cx: &mut baml_bindings::AsyncCx<'s>,
        tag: baml_bindings::AsyncRoot<'s, baml_bindings::Str>,
    ) -> Result<baml_bindings::AsyncRoot<'s, baml_bindings::Str>, baml_bindings::AsyncPanic<'s>> {
        // Suspend across a real background OS thread while holding `AsyncRoot<'s, Str>`!
        let _ = ThreadedDouble {
            x: 1,
            started: false,
            ready: Arc::new(AtomicBool::new(false)),
        }
        .await;
        Ok(cx.with_gc(|gc| {
            let text = format!("echo:{}", gc.str(&tag));
            gc.alloc_async_str(&text)
        }))
    }

    fn panic_sync(msg: &str) -> i64 {
        panic!("{msg}");
    }

    async fn panic_async(msg: String) -> i64 {
        let _ = ThreadedDouble {
            x: 1,
            started: false,
            ready: Arc::new(AtomicBool::new(false)),
        }
        .await;
        panic!("{msg}");
    }

    fn gc_root_depth<'s>(
        gc: &mut baml_bindings::Gc<'s>,
    ) -> Result<i64, baml_bindings::Panic<'s>> {
        let ctx = unsafe { baml_bindings::__rt::__glue::gc_ctx_ptr(gc) };
        Ok(unsafe { baml_bindings::__rt::__glue::root_mark(ctx) } as i64)
    }

    fn panic_gc_mid_marshal<'s>(
        gc: &mut baml_bindings::Gc<'s>,
    ) -> Result<i64, baml_bindings::Panic<'s>> {
        let ctx = unsafe { baml_bindings::__rt::__glue::gc_ctx_ptr(gc) };
        let _ = unsafe {
            baml_bindings::__rt::__glue::alloc_list_with(ctx, vec![0usize, 1, 2, 3, 4], |c, i| {
                let s = format!("marshal-elem-{i}-123456789012345678901234567890");
                let raw = baml_bindings::__rt::__glue::__ToRawVal::to_raw(s, c);
                if i == 3 {
                    panic!("mid-marshal");
                }
                raw
            })
        };
        Ok(0)
    }
}
"#;
    std::fs::write(native_dir.join("crates/default/src/lib.rs"), default_impl)
        .expect("write default impl");

    let fast_impl = r#"
use std::sync::atomic::{AtomicI64, Ordering};

pub struct Counter {
    val: AtomicI64,
}

impl baml_bindings::Counter::Rust for Counter {
    fn new(initial: i64) -> Self {
        Self {
            val: AtomicI64::new(initial),
        }
    }

    fn inc(&self, delta: i64) -> i64 {
        self.val.fetch_add(delta, Ordering::SeqCst) + delta
    }
}
"#;
    std::fs::write(native_dir.join("crates/fast/src/lib.rs"), fast_impl).expect("write fast impl");

    // 4. Build an umbrella staticlib combining `glue_default` + `glue_fast` into `libbep092_glue.a`.
    let pkg_slug: String = pkg_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let glue_default_pkg = format!("baml_glue_{pkg_slug}_default");
    let glue_fast_pkg = format!("baml_glue_{pkg_slug}_fast");
    let bundle_dir = native_dir.join("bundle");
    std::fs::create_dir_all(bundle_dir.join("src")).expect("create bundle dir");
    std::fs::write(
        bundle_dir.join("Cargo.toml"),
        format!(
            "[package]\n\
             name = \"bep092_glue_bundle\"\n\
             version = \"0.0.0\"\n\
             edition = \"2024\"\n\
             \n\
             [lib]\n\
             crate-type = [\"staticlib\"]\n\
             \n\
             [dependencies]\n\
             {glue_default_pkg} = {{ path = \"../generated/glue_default\" }}\n\
             {glue_fast_pkg} = {{ path = \"../generated/glue_fast\" }}\n"
        ),
    )
    .expect("write bundle Cargo.toml");
    std::fs::write(
        bundle_dir.join("src/lib.rs"),
        format!("pub use {glue_default_pkg} as _;\npub use {glue_fast_pkg} as _;\n"),
    )
    .expect("write bundle lib.rs");

    // Register `bundle` in the workspace Cargo.toml.
    let ws_toml_path = native_dir.join("Cargo.toml");
    let ws_toml = std::fs::read_to_string(&ws_toml_path).expect("read workspace Cargo.toml");
    let ws_toml = ws_toml.replace("members = [", "members = [\n    \"bundle\",");
    assert!(
        ws_toml.contains("\"bundle\""),
        "failed to add bundle to workspace Cargo.toml:\n{ws_toml}"
    );
    std::fs::write(&ws_toml_path, ws_toml).expect("update workspace Cargo.toml");

    // Seed the generated workspace with the repo's Cargo.lock so `--offline`
    // resolves exact cached crate versions instead of failing when crates.io
    // publishes newer semver-compatible patches not present in the offline cache.
    let workspace_lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    std::fs::copy(&workspace_lock, native_dir.join("Cargo.lock")).unwrap_or_else(|e| {
        panic!(
            "failed to copy {} into {}: {e}",
            workspace_lock.display(),
            native_dir.display()
        )
    });

    let target_dir = native_dir.join("target");
    let cargo_out = Command::new("cargo")
        .args(["build", "--offline", "-p", "bep092_glue_bundle"])
        .current_dir(&native_dir)
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("cargo build bep092_glue_bundle");
    assert!(
        cargo_out.status.success(),
        "cargo build bep092_glue_bundle failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cargo_out.stdout),
        String::from_utf8_lossy(&cargo_out.stderr),
    );
    let glue_archive = target_dir.join("debug/libbep092_glue_bundle.a");
    assert!(
        glue_archive.exists(),
        "expected glue staticlib at {}",
        glue_archive.display()
    );

    // 5. Link MIR + compile BAML -> `program.o` via `baml_cranelift`.
    let prog = decode_and_link(serialized, root_idx, OptLevel::Two);
    let roots = CompileRoots::root_package(&prog);
    let target_fid = find_root_func(&prog, "run_entry");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("run_entry in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).unwrap(),
        display_name: "run_entry".to_string(),
    };
    let obj = baml_cranelift::compile(
        &prog,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("baml_cranelift::compile succeeds for BEP-092 program");

    // 6. Link `program.o` + `libbep092_glue_bundle.a` + `libbex2_runtime.a` with `cc` and execute!
    let obj_path = tmp.path().join("bep092_prog.o");
    let bin_path = tmp.path().join("bep092_prog");
    std::fs::write(&obj_path, &obj.object).expect("write program.o");

    let rt_lib = runtime_archive_path();
    let mut cc = Command::new("cc");
    cc.arg(&obj_path)
        .arg(&glue_archive)
        .arg(&rt_lib)
        .arg("-o")
        .arg(&bin_path);
    #[cfg(target_os = "linux")]
    cc.args(["-lpthread", "-ldl", "-lm"]);

    let cc_out = cc.output().expect("invoke cc");
    assert!(
        cc_out.status.success(),
        "cc link failed for bep092_prog:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr),
    );

    let run = run_binary(&bin_path, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        run.status.success(),
        "bep092_prog execution failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "6|hello,baml!|11,21|ERR:bad(safe):nope|42|105,112|42|4837|120|42,200|echo:survives-await-and-gc-stress-1234567890|PANIC:boom-sync|PANIC:boom-async|PANIC:mid-marshal:0->0"
    );
}

// ============================================================================
// 26. Native stdlib parity: String, Float, Int, conversions, path, time, regex,
//     crypto, random, sap (zero Tokio, GC stress)
// ============================================================================

#[test]
fn e2e_stdlib_string_math_path_time_regex_crypto_random_sap() {
    let src = r#"
function test_string() -> string throws never {
    let s = "  Héllo, 🌍!  ";
    let t = s.trim();
    let lower = "ABCß".to_lower_case();
    let upper = "abc".to_upper_case();
    let inc = t.includes("🌍");
    let sw = t.starts_with("Hé");
    let ew = t.ends_with("!");
    let parts = "a,b,c".split(",");
    let chars = "hi🌍".split("");
    let lns = "one\r\ntwo\nthree\n".lines();
    let idx = "αβγβ".index_of("β") ?? -1;
    let lidx = "αβγβ".last_index_of("β") ?? -1;
    let neg_at = "αβ🌍".at(-1) ?? "?";
    let cp = "α🌍".code_point_at(1) ?? -1;
    let rep = "ha".repeat(3);
    let r1 = "foo bar foo".replace("foo", "baz");
    let r2 = "foo bar foo".replace_all("foo", "baz");
    let preds = `${"123".is_numeric()},${"abc".is_alphabetic()},${"a1".is_alphanumeric()},${"ABC".is_uppercase()},${"abc".is_lowercase()},${" \t".is_whitespace()},${"deadBEEF".is_ascii_hex()}`;
    let cps = "A🌍".to_code_points();
    let rt = string.from_code_points(cps) catch (_) {
        baml.errors.InvalidArgument => "bad",
    };
    let bad_cp = {
        let _ = string.from_code_points([0xD800]);
        "missed"
    } catch (_) {
        baml.errors.InvalidArgument => "invalid_cp",
    };
    `${t}|${lower}|${upper}|${inc},${sw},${ew}|${parts.length()},${chars.length()},${lns.length()}|${idx},${lidx},${neg_at},${cp}|${rep}|${r1}|${r2}|${preds}|${rt}|${bad_cp}`
}

function test_math() -> string throws never {
    let a = (-3.5).abs();
    let sg_nan = float.nan().signum() == 1.0 && float.nan().is_nan();
    let fl = (2.7).floor();
    let ce = (2.1).ceil();
    let ro = (2.5).round();
    let tr = (-2.9).trunc();
    let sq = (9.0).sqrt();
    let pw = (2.0).pow(3.0);
    let lg = (8.0).log(2.0);
    let l10 = (1000.0).log10();
    let cb = (27.0).cbrt();
    let hy = (3.0).hypot(4.0);
    let trig = (0.0).sin() == 0.0 && (0.0).cos() == 1.0 && (0.0).tan() == 0.0;
    let at2 = (0.0).atan2(1.0) == 0.0;
    let fp = float.parse("3.25") catch (_) {
        baml.errors.ParseError => -1.0,
    };
    let fp_bad = {
        let _ = float.parse("nope");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "bad_f",
    };
    let itr = (-9.9).itrunc() catch (_) {
        baml.errors.InvalidArgument => 0,
    };
    let lz = (1).leading_zeros();
    let tz = (8).trailing_zeros();
    let co = (0b101101).count_ones();
    let ip = int.parse("-42") catch (_) {
        baml.errors.ParseError => 0,
    };
    let ip_bad = {
        let _ = int.parse("12x");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "bad_i",
    };
    let cmp_ok = (1.5) < (2.5) && (1.5) < float.nan();
    `${a},${sg_nan},${fl},${ce},${ro},${tr},${sq},${pw},${lg},${l10},${cb},${hy},${trig},${at2}|${fp},${fp_bad},${itr}|${lz},${tz},${co},${ip},${ip_bad},${cmp_ok}`
}

function test_path_and_time() -> string throws never {
    let joined = baml.path.join(["/tmp", "sub", "file.txt"]);
    let par = baml.path.parent("/tmp/sub/file.txt") ?? "none";
    let is_abs = baml.path.is_absolute("/tmp/a");
    let is_rel = baml.path.is_absolute("rel/a");
    let abs_p = baml.path.absolute("child.txt", base = "/tmp/base") catch (_) {
        baml.errors.Io => "io_err",
    };

    let now_ok = baml.time.Instant.now().to_timestamp_seconds() > 1700000000n;
    let inst = baml.time.Instant.parse("2026-05-27T12:00:00Z") catch (_) {
        baml.errors.ParseError => baml.time.Instant.epoch(),
    };
    let bad_inst = {
        let _ = baml.time.Instant.parse("not-a-date");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "bad_inst",
    };
    let zdt = baml.time.ZonedDateTime.parse("2026-05-27T08:00:00-04:00[America/New_York]") catch (_) {
        baml.errors.ParseError => baml.time.ZonedDateTime.from_instant(baml.time.Instant.epoch(), "UTC"),
    };
    let sys_tz_ok = (baml.time.system_timezone() catch (_) {
        baml.errors.Io => "",
    }).length() > 0;
    let ny_off = baml.time.TimeZoneOffset.from_timezone("America/New_York", inst) catch (_) {
        baml.time.UnknownTimezoneError => baml.time.TimeZoneOffset.utc(),
    };
    let ny_hrs = ny_off.hours();
    `${joined}|${par}|${is_abs},${is_rel}|${abs_p}|${now_ok}|${inst.to_string()}|${bad_inst}|${zdt.to_instant().to_string()}|${sys_tz_ok}|${ny_hrs}`
}

function test_regex() -> string throws never {
    let re = baml.regex.new("(?P<word>\\w+)-(\\d+)") catch (_) {
        baml.regex.Error => baml.sys.panic("regex compile failed"),
    };
    let hm = re.has_match("🌍 foo-42 bar-99");
    let m1 = re.match_once("🌍 foo-42 bar-99");
    let m1_info = match (m1) {
        null => "none",
        let m: baml.regex.Match => {
            let w = match (m.named.get("word")) {
                let g: baml.regex.Group => `${g.text}@${g.start}..${g.end}`,
                _ => "?",
            };
            `${m.text}@${m.start}..${m.end}:${w}`
        },
    };
    let all_cnt = re.match_all("🌍 foo-42 bar-99").length();
    let full_ok = re.match_full("foo-42") != null && re.match_full("foo-42!") == null;
    let sp = (baml.regex.new("(,)") catch (_) {
        baml.regex.Error => baml.sys.panic("split regex"),
    }).split("a,b");
    let rep1 = "foo-42 bar-99".replace(re, "$word=$2");
    let rep_all = "foo-42 bar-99".replace_all(re, "$word=$2");
    let bt = baml.regex.new("(\\w+)=\\1", backtracking = true) catch (_) {
        baml.regex.Error => baml.sys.panic("bt regex"),
    };
    let bt_ok = bt.has_match("ab=ab") && !bt.has_match("ab=cd");
    let bad_pat = "(" + "unclosed";
    let bad_re = {
        let _ = baml.regex.new(bad_pat);
        "missed"
    } catch (e) {
        baml.regex.Error => `${e.kind}`,
    };
    let esc = baml.regex.escape("a+b?");
    `${hm}|${m1_info}|${all_cnt}|${full_ok}|${sp.join("/")}|${rep1}|${rep_all}|${bt_ok}|${bad_re}|${esc}`
}

function test_crypto_random_sap() -> string throws never {
    let h = baml.crypto.Sha256.new();
    h.update("hel".to_utf8());
    h.update("lo".to_utf8());
    let digest = h.finish().to_hex();

    let seed = "0123456789abcdef0123456789abcdef".to_utf8();
    let x1 = baml.random.Xoshiro256PlusPlus.new(seed = seed);
    let x2 = baml.random.Xoshiro256PlusPlus.new(seed = seed);
    let x_det = x1.random_int() == x2.random_int() && x1.random(8).to_hex() == x2.random(8).to_hex();

    let c1 = baml.random.ChaCha20.new(seed = seed);
    let c2 = baml.random.ChaCha20.new(seed = seed);
    let c_det = c1.random_int() == c2.random_int();

    let sys_len = baml.random.SystemRandom.get().random(16).length();

    let key32 = seed;
    let key16 = "0123456789abcdef".to_utf8();
    let nonce12 = "123456789012".to_utf8();
    let nonce24 = "123456789012123456789012".to_utf8();
    let pt = "secret payload".to_utf8();
    let aad = "header".to_utf8();

    let a256_ok = {
        let c = baml.crypto.Aes256GcmSiv.new(key32);
        let ct = c.encrypt(nonce12, pt, aad);
        string.from_utf8(c.decrypt(nonce12, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let a128_ok = {
        let c = baml.crypto.Aes128GcmSiv.new(key16);
        let ct = c.encrypt(nonce12, pt, aad);
        string.from_utf8(c.decrypt(nonce12, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let cc_ok = {
        let c = baml.crypto.ChaCha20Poly1305.new(key32);
        let ct = c.encrypt(nonce12, pt, aad);
        string.from_utf8(c.decrypt(nonce12, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let xcc_ok = {
        let c = baml.crypto.XChaCha20Poly1305.new(key32);
        let ct = c.encrypt(nonce24, pt, aad);
        string.from_utf8(c.decrypt(nonce24, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let tamper = {
        let c = baml.crypto.Aes256GcmSiv.new(key32);
        let ct = c.encrypt(nonce12, pt, aad);
        let _ = c.decrypt(nonce12, ct, "wrong-aad".to_utf8());
        "missed"
    } catch (_) {
        baml.crypto.DecryptionFailure => "dec_fail",
        _ => "other",
    };

    let sap_parse = {
        let _ = baml.sap.parse<int>("42");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "sap_parse_err",
    };
    let sap_coerce = {
        let _ = baml.sap.coerce<int>(42);
        "missed"
    } catch (_) {
        baml.errors.ParseError => "sap_coerce_err",
    };

    `${digest}|${x_det},${c_det},${sys_len}|${a256_ok},${a128_ok},${cc_ok},${xcc_ok},${tamper}|${sap_parse},${sap_coerce}`
}

function main_test() -> string throws never {
    `${test_string()}\n${test_math()}\n${test_path_and_time()}\n${test_regex()}\n${test_crypto_random_sap()}`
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
            ..CompileOptions::default()
        },
    )
    .expect("compile stdlib core parity test");

    assert!(
        !obj.needs_io_runtime,
        "non-I/O stdlib namespaces must NOT require Tokio / async I/O stdlib crates"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "stdlib_core_parity", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stdlib_core_parity failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 5, "expected 5 lines, got:\n{stdout}");

    assert_eq!(
        lines[0],
        "Héllo, 🌍!|abcß|ABC|true,true,true|3,3,3|1,3,🌍,127757|hahaha|baz bar foo|baz bar baz|true,true,true,true,true,true,true|A🌍|invalid_cp"
    );
    assert_eq!(
        lines[1],
        "3.5,true,2.0,3.0,3.0,-2.0,3.0,8.0,3.0,3.0,3.0,5.0,true,true|3.25,bad_f,-9|63,3,4,-42,bad_i,true"
    );
    assert_eq!(
        lines[2],
        "/tmp/sub/file.txt|/tmp/sub|true,false|/tmp/base/child.txt|true|2026-05-27T12:00:00Z|bad_inst|2026-05-27T12:00:00Z|true|-4"
    );
    assert_eq!(
        lines[3],
        "true|foo-42@2..8:foo@2..5|2|true|a/,/b|foo=42 bar-99|foo=42 bar=99|true|Syntax|a\\+b\\?"
    );
    assert_eq!(
        lines[4],
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824|true,true,16|true,true,true,true,dec_fail|sap_parse_err,sap_coerce_err"
    );
}

// ============================================================================
// 27. Native stdlib parity: toml, yaml, csv, glob, archive (zero Tokio, GC stress)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Builds a minimal valid uncompressed (STORE) ZIP archive in memory.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn build_test_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in files {
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let offset = u32::try_from(out.len()).unwrap();
        let size = u32::try_from(data.len()).unwrap();
        let nlen = u16::try_from(name_bytes.len()).unwrap();

        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method = STORE
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&nlen.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = u32::try_from(out.len()).unwrap();
    let cd_size = u32::try_from(central.len()).unwrap();
    let count = u16::try_from(files.len()).unwrap();
    out.extend_from_slice(&central);

    // End of central directory record
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Builds a minimal valid `.tar.gz` (USTAR tar wrapped in a gzip stream with
/// uncompressed stored DEFLATE blocks).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn build_test_tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for &(name, data) in files {
        let mut hdr = [0u8; 512];
        hdr[..name.len()].copy_from_slice(name.as_bytes());
        hdr[100..108].copy_from_slice(b"0000644\0");
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let size_oct = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_oct.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].fill(b' ');
        hdr[156] = b'0'; // regular file
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        let cksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let ck_oct = format!("{cksum:06o}\0 ");
        hdr[148..156].copy_from_slice(ck_oct.as_bytes());
        tar.extend_from_slice(&hdr);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    // Two 512-byte zero blocks terminate tar.
    tar.resize(tar.len() + 1024, 0);

    // GZIP header + stored DEFLATE block(s) + CRC32 + ISIZE
    let mut gz = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03];
    let mut pos = 0;
    while pos < tar.len() {
        let chunk_len = (tar.len() - pos).min(65535);
        let is_last = pos + chunk_len == tar.len();
        gz.push(u8::from(is_last)); // BFINAL | BTYPE=00 (stored)
        let len16 = u16::try_from(chunk_len).unwrap();
        gz.extend_from_slice(&len16.to_le_bytes());
        gz.extend_from_slice(&(!len16).to_le_bytes());
        gz.extend_from_slice(&tar[pos..pos + chunk_len]);
        pos += chunk_len;
    }
    let crc = crc32_ieee(&tar);
    let isize_le = u32::try_from(tar.len()).unwrap();
    gz.extend_from_slice(&crc.to_le_bytes());
    gz.extend_from_slice(&isize_le.to_le_bytes());
    gz
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_stdlib_toml_yaml_csv_glob_archive() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let glob_root = tmp.path().join("glob_tree");
    std::fs::create_dir_all(glob_root.join("sub")).unwrap();
    std::fs::write(glob_root.join("a.txt"), "alpha").unwrap();
    std::fs::write(glob_root.join("sub/b.txt"), "beta").unwrap();
    std::fs::write(glob_root.join("sub/c.md"), "gamma").unwrap();

    let zip_path = tmp.path().join("sample.zip");
    let tgz_path = tmp.path().join("sample.tar.gz");
    std::fs::write(
        &zip_path,
        build_test_zip(&[("dir/hello.txt", b"hello zip"), ("meta.txt", b"zip meta")]),
    )
    .unwrap();
    std::fs::write(
        &tgz_path,
        build_test_tar_gz(&[("nested/hi.txt", b"hello tgz")]),
    )
    .unwrap();

    let extract_dir = tmp.path().join("extracted");
    std::fs::create_dir_all(&extract_dir).unwrap();

    let src = r##"
enum Role {
    Admin,
    User,
}

class CsvRow {
    name: string,
    age: int,
    score: float,
    active: bool,
    note: string?,
    role: Role,
}

class YamlCfg {
    host: string,
    port: int,
}

function test_toml() -> string throws never {
    let raw = "# server comment\n[server]\nport = 8080\ndate = 2026-05-27\n";
    let tbl = baml.toml.Table.parse(raw) catch (_) {
        baml.toml.ParseError => baml.toml.Table.new(),
    };
    let srv = tbl.table("server") catch (_) {
        baml.errors.InvalidArgument => baml.toml.Table.new(),
    };
    let old_port = match (srv.get("port")) {
        let p: int => p,
        _ => -1,
    };
    let date_s = match (srv.get("date")) {
        let d: baml.time.PlainDate => d.to_string(),
        _ => "no_date",
    };
    srv.set("port", 9090);
    let rendered = tbl.to_string();
    let kept_comment = rendered.includes("# server comment") && rendered.includes("port = 9090");
    let bad_toml = {
        let _ = baml.toml.Table.parse("[unclosed");
        "missed"
    } catch (_) {
        baml.toml.ParseError => "toml_err",
    };
    `${old_port}|${date_s}|${kept_comment}|${bad_toml}`
}

function test_yaml() -> string throws never {
    let cfg = baml.yaml.decode<YamlCfg>("host: localhost\nport: 5432\n") catch (_) {
        _ => YamlCfg { host: "err", port: 0 },
    };
    let multi_err = {
        let _ = baml.yaml.parse("a: 1\n---\nb: 2\n");
        "missed"
    } catch (_) {
        baml.yaml.ParseError => "yaml_multi_err",
    };
    `${cfg.host}:${cfg.port}|${multi_err}`
}

function test_csv() -> string throws never {
    let csv_text = "name,age,score,active,note,role\n\"Alice, A\",30,9.5,true,,Admin\nBob,25,8.0,false,hi,User\n";
    let empty_raw: string[][] = [];
    let raw_rows: string[][] = baml.csv.parse(csv_text) catch (_) {
        baml.csv.Error => empty_raw,
    };
    let rows: CsvRow[] = baml.csv.decode<CsvRow>(csv_text) catch (e) {
        baml.csv.Error => baml.sys.panic(`csv decode err: ${e.kind}: ${e.message}`),
    };
    let r0 = rows[0];
    let r1 = rows[1];
    let rdr = baml.csv.reader(csv_text) catch (_) {
        baml.csv.Error => baml.sys.panic("csv reader"),
    };
    let empty_map: map<string, string> = map {};
    let first_map_name = match (rdr.next() catch (_) { _ => baml.iter.Done {} }) {
        let rec: baml.csv.Record => {
            let m: map<string, string> = rec.to_map() catch (_) { _ => empty_map };
            m.get("name") ?? "?"
        },
        _ => "done",
    };
    let serialized = baml.csv.stringify<CsvRow>(rows) catch (_) {
        baml.csv.Error => "ser_err",
    };
    let md = baml.csv.to_markdown<CsvRow>(rows, max_rows = 1);
    let md_ok = md.includes("| name | age | score | active | note | role |") && md.includes("1 more rows");
    `${raw_rows.length()}|${rows.length()}|${r0.name}:${r0.age}:${r0.note == null}:${r0.role}|${r1.name}:${r1.note ?? ""}:${r1.role}|${first_map_name}|${serialized.includes("\"Alice, A\"")}|${md_ok}`
}

function test_glob_archive(glob_dir: string, zip_file: string, tgz_file: string, out_dir: string) -> string throws never {
    let g = baml.glob.new("**/*.txt") catch (_) {
        baml.errors.ParseError => baml.sys.panic("glob new"),
    };
    let m_ok = g.matches("sub/b.txt") && !g.matches("sub/c.md");
    let empty_strs: string[] = [];
    let scanned: string[] = g.scan(glob_dir) catch (_) {
        baml.errors.Io => empty_strs,
    };
    let zip_bytes = {
        let f = baml.fs.open(zip_file, "r");
        let b = f.bytes();
        f.close();
        b
    } catch (_) {
        _ => baml.sys.panic("read zip"),
    };
    let tgz_bytes = {
        let f = baml.fs.open(tgz_file, "r");
        let b = f.bytes();
        f.close();
        b
    } catch (_) {
        _ => baml.sys.panic("read tgz"),
    };
    let zip_ents: string[] = baml.archive.entries(zip_bytes, "zip") catch (_) {
        baml.errors.Io => empty_strs,
    };
    let zip_content = {
        string.from_utf8(baml.archive.read_file(zip_bytes, "zip", "dir/hello.txt"))
    } catch (_) {
        _ => baml.sys.panic("read_file zip"),
    };
    let tgz_ents: string[] = baml.archive.entries(tgz_bytes, "tar.gz") catch (_) {
        baml.errors.Io => empty_strs,
    };
    let extract_ok = {
        baml.archive.extract(tgz_bytes, "tar.gz", out_dir);
        baml.fs.read(baml.path.join([out_dir, "nested", "hi.txt"])) == "hello tgz"
    } catch (_) {
        _ => false,
    };
    `${m_ok}|${scanned.length()}|${zip_ents.join(",")}|${zip_content}|${tgz_ents.join(",")}|${extract_ok}`
}

function main_test(glob_dir: string, zip_file: string, tgz_file: string, out_dir: string) -> string throws never {
    `${test_toml()}\n${test_yaml()}\n${test_csv()}\n${test_glob_archive(glob_dir, zip_file, tgz_file, out_dir)}`
}
"##;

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
            ..CompileOptions::default()
        },
    )
    .expect("compile stdlib data/glob/archive parity test");

    // `test_glob_archive` reads the sample archive files via `baml.fs.open`,
    // which links `std_fs`.
    assert!(
        obj.needs_io_runtime,
        "test_glob_archive uses baml.fs.open which requires async I/O (`std_fs`)"
    );

    let bin = link_executable(tmp.path(), "stdlib_data_parity", &obj);
    let out = run_binary(
        &bin,
        &[
            "--glob_dir",
            glob_root.to_str().unwrap(),
            "--zip_file",
            zip_path.to_str().unwrap(),
            "--tgz_file",
            tgz_path.to_str().unwrap(),
            "--out_dir",
            extract_dir.to_str().unwrap(),
        ],
        &[("BAML_GC_STRESS", "1")],
    );
    assert!(
        out.status.success(),
        "stdlib_data_parity failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "expected 4 lines, got:\n{stdout}");

    assert_eq!(lines[0], "8080|2026-05-27|true|toml_err");
    assert_eq!(lines[1], "localhost:5432|yaml_multi_err");
    assert_eq!(
        lines[2],
        "2|2|Alice, A:30:true:Admin|Bob:hi:User|Alice, A|true|true"
    );
    assert_eq!(
        lines[3],
        "true|2|dir/hello.txt,meta.txt|hello zip|nested/hi.txt|true"
    );
}

// ============================================================================
// 28. Native stdlib parity: baml.ws (Tokio-backed std_ws WebSocket echo + close)
// ============================================================================

/// Minimal RFC 6455 SHA-1 + Base64 for the local WebSocket echo test server.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC_u32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, &word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn spawn_local_ws_echo_server() -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ws test listener");
    let addr = listener.local_addr().unwrap();
    let url = format!("ws://{addr}/echo");
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept ws client");
        let mut req_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).is_err() {
                return;
            }
            req_buf.push(byte[0]);
        }
        let req_str = String::from_utf8_lossy(&req_buf);
        let key = req_str
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("Sec-WebSocket-Key")
                    .then(|| v.trim().to_string())
            })
            .expect("Sec-WebSocket-Key header");
        let accept = base64_encode(&sha1_digest(
            format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
        ));
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).unwrap();

        loop {
            let mut hdr = [0u8; 2];
            if stream.read_exact(&mut hdr).is_err() {
                break;
            }
            let opcode = hdr[0] & 0x0F;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = u64::from(hdr[1] & 0x7F);
            if len == 126 {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).unwrap();
                len = u64::from(u16::from_be_bytes(ext));
            } else if len == 127 {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).unwrap();
                len = u64::from_be_bytes(ext);
            }
            let mut mask = [0u8; 4];
            if masked {
                stream.read_exact(&mut mask).unwrap();
            }
            let mut payload = vec![0u8; usize::try_from(len).unwrap()];
            stream.read_exact(&mut payload).unwrap();
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i % 4];
                }
            }
            // Echo frame unmasked back to client (server -> client).
            let mut frame = vec![0x80 | opcode];
            if payload.len() < 126 {
                frame.push(u8::try_from(payload.len()).unwrap());
            } else {
                frame.push(126);
                frame.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_be_bytes());
            }
            frame.extend_from_slice(&payload);
            let _ = stream.write_all(&frame);
            if opcode == 0x8 {
                break;
            }
        }
    });
    (url, handle)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_stdlib_ws_echo_and_close() {
    let (url, server) = spawn_local_ws_echo_server();

    let src = r#"
function main_test(url: string) -> string throws never {
    let ws = baml.ws.connect(url, map { "X-Test": "1" }) catch (_) {
        _ => baml.sys.panic("ws connect failed"),
    };

    ws.send("hello ws") catch (_) {
        baml.errors.Io => baml.sys.panic("ws send text failed"),
    };
    let r1 = match (ws.next() catch (_) { _ => baml.sys.panic("ws next 1 failed") }) {
        let s: string => s,
        _ => "not_text",
    };

    ws.send("bin".to_utf8()) catch (_) {
        baml.errors.Io => baml.sys.panic("ws send bin failed"),
    };
    let r2 = match (ws.next() catch (_) { _ => baml.sys.panic("ws next 2 failed") }) {
        let b: uint8array => string.from_utf8(b) catch (_) { _ => "utf8_err" },
        _ => "not_bin",
    };

    let bad_close = {
        ws.close(1005, "nope");
        "missed"
    } catch (_) {
        baml.errors.InvalidArgument => "bad_code",
    };

    ws.close(1000, "bye") catch (_) {
        baml.errors.InvalidArgument => baml.sys.panic("ws close failed"),
    };
    let c1 = match (ws.next() catch (_) { _ => baml.sys.panic("ws next close failed") }) {
        let ev: baml.ws.CloseEvent => `${ev.code}:${ev.reason}`,
        _ => "not_close",
    };
    // Subsequent `next()` returns the cached CloseEvent immediately.
    let c2 = match (ws.next() catch (_) { _ => baml.sys.panic("ws next close2 failed") }) {
        let ev: baml.ws.CloseEvent => `${ev.code}:${ev.reason}`,
        _ => "not_close",
    };

    `${r1}|${r2}|${bad_close}|${c1}|${c2}`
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
            ..CompileOptions::default()
        },
    )
    .expect("compile ws e2e test");

    assert!(
        obj.needs_io_runtime,
        "baml.ws must set needs_io_runtime = true"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "stdlib_ws_echo", &obj);
    let out = run_binary(&bin, &["--url", &url], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stdlib_ws_echo failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    server.join().expect("ws server thread cleanly finished");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "hello ws|bin|bad_code|1000:bye|1000:bye"
    );
}

#[test]
fn e2e_trust_me_bro() {
    use baml_bcu::mir::{
        Constant, InlineHeapOp, MirFunctionKind, Operand, PureHeapOp, Rvalue, StatementKind,
        Terminator,
    };

    let src = r#"
//baml:trust_me_bro
function my_str_len(s: string) -> int throws never {
    `
    bb0: {
        _0 = heap.string_len(copy _1);
        return;
    }
    `
}

//baml:trust_me_bro
function my_str_slice(s: string, start: int, end: int) -> string throws never {
    `
    bb0: {
        _0 = heap.string_slice(copy _1, copy _2, copy _3);
        return;
    }
    `
}

function main_test() -> int throws never {
    let a = my_str_len("héllo 😀");
    let sub = my_str_slice("abcdef", 1, 4);
    let b = my_str_len(sub);
    a + b
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let f_my_str_len = find_root_func(&program, "my_str_len");
    let f_main = find_root_func(&program, "main_test");

    // Verify `my_str_len` was inlined directly into `main_test` at O2:
    // no `Terminator::Call` to `my_str_len` remains, and
    // `Rvalue::Heap(InlineHeapOp::Pure(PureHeapOp::StringLen))`
    // now lives directly inside `main_test`.
    let (_, main_lf) = program.func(f_main);
    let MirFunctionKind::Bytecode(main_body) = &main_lf.body.kind else {
        panic!("main_test should be a Bytecode MIR function");
    };
    let still_calls_my_str_len = main_body.blocks.iter().any(|bb| {
        matches!(
            &bb.terminator,
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(fid)),
                ..
            }) if *fid == f_my_str_len
        )
    });
    assert!(
        !still_calls_my_str_len,
        "expected `my_str_len` to be inlined into `main_test` at OptLevel::Two"
    );
    let has_inlined_string_len = main_body.blocks.iter().any(|bb| {
        bb.statements.iter().any(|stmt| {
            matches!(
                &stmt.kind,
                StatementKind::Assign {
                    value: Rvalue::Heap {
                        op: InlineHeapOp::Pure(PureHeapOp::StringLen),
                        ..
                    },
                    ..
                }
            )
        })
    });
    assert!(
        has_inlined_string_len,
        "expected inlined `Rvalue::Heap(InlineHeapOp::Pure(PureHeapOp::StringLen))` in `main_test` at OptLevel::Two"
    );

    let roots = CompileRoots::root_package(&program);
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
            ..CompileOptions::default()
        },
    )
    .expect("compile e2e_trust_me_bro");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "trust_me_bro", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "trust_me_bro failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "10");
}

#[test]
fn e2e_stdlib_heap_op_inlines_at_o2() {
    use baml_bcu::mir::{
        InlineHeapOp, MirFunctionKind, PureHeapOp, Rvalue, StatementKind, Terminator,
    };

    let src = r#"
function measure(s: string, xs: int[]) -> int throws never {
    let second = match (xs.at(1)) {
        let v: int => v,
        null => 0,
    };
    s.length() + s.byte_length() + second
}

function main_test() -> int throws never {
    measure("héllo", [10, 20, 30])
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let f_measure = find_root_func(&program, "measure");
    let f_main = find_root_func(&program, "main_test");

    // Verify stdlib `baml.String.length`, `baml.String.byte_length`, and
    // `baml.Array.at` (`PureHeapOp::ArrayAt`) all inline straight into
    // `measure` with ZERO remaining `Terminator::Call`!
    let (_, measure_lf) = program.func(f_measure);
    let MirFunctionKind::Bytecode(measure_body) = &measure_lf.body.kind else {
        panic!("measure should be a Bytecode MIR function");
    };
    let has_any_call = measure_body
        .blocks
        .iter()
        .any(|bb| matches!(bb.terminator, Some(Terminator::Call { .. })));
    assert!(
        !has_any_call,
        "expected stdlib `InlineHeapOp` methods to inline completely into `measure` at OptLevel::Two"
    );
    let has_op = |expected: InlineHeapOp| {
        measure_body.blocks.iter().any(|bb| {
            bb.statements.iter().any(|stmt| {
                matches!(
                    &stmt.kind,
                    StatementKind::Assign {
                        value: Rvalue::Heap { op, .. },
                        ..
                    } if *op == expected
                )
            })
        })
    };
    assert!(
        has_op(InlineHeapOp::Pure(PureHeapOp::StringLen))
            && has_op(InlineHeapOp::Pure(PureHeapOp::StringByteLen))
            && has_op(InlineHeapOp::Pure(PureHeapOp::ArrayAt)),
        "expected inlined `PureHeapOp::StringLen`, `PureHeapOp::StringByteLen`, and `PureHeapOp::ArrayAt` in `measure`"
    );

    let roots = CompileRoots::root_package(&program);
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
            ..CompileOptions::default()
        },
    )
    .expect("compile e2e_stdlib_heap_op_inlines_at_o2");

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "stdlib_heap_op_inline", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stdlib_heap_op_inline failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    // "héllo": 5 chars + 6 UTF-8 bytes + xs.at(1) (20) = 31
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "31");
}

#[test]
fn e2e_scalar_unary_ops_and_union_operators() {
    let src = r#"
class Vec2 {
    x: int,
    y: int,
}

implement baml.ops.Add<Vec2> for Vec2 {
    type Output = Vec2;
    function add(self, rhs: Vec2) -> Vec2 throws never {
        Vec2 {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

function add_union(a: int | float, b: int | float) -> int | float {
    a + b
}

function neg_union(x: int | float) -> int | float {
    -x
}

function main_test() -> string {
    // 9 single-instruction scalar UnaryOps
    let f_abs = (-3.5).abs();
    let f_sqrt = (9.0).sqrt();
    let f_floor = (3.7).floor();
    let f_ceil = (3.2).ceil();
    let f_trunc = (-3.7).trunc();
    let f_itrunc = (3.7).itrunc();
    let i_clz = (1).leading_zeros();
    let i_ctz = (8).trailing_zeros();
    let i_pop = (7).count_ones();

    // Union binary & unary operators
    let u_ii = add_union(2, 3);
    let u_ff = add_union(1.5, 2.5);
    let u_if = add_union(2, 0.5);
    let u_neg_i = neg_union(4);
    let u_neg_f = neg_union(2.5);

    // Custom user `baml.ops.Add<Vec2>`
    let v1 = Vec2 { x: 10, y: 20 };
    let v2 = Vec2 { x: 5, y: 7 };
    let v3 = v1 + v2;

    // Moved BEP-092 `rust function`s (Tokio-free!)
    let args = baml.sys.argv();
    let parsed = baml.json.parse("{\"ok\":true}");
    let bi = (42n).to_int();

    let parsed_str = match (parsed) {
        let m: map<string, baml.json.json> => match (m.get("ok")) {
            let b: bool => if (b) { "true" } else { "false" },
            _ => "other",
        },
        _ => "not_map",
    };

    `${f_abs}|${f_sqrt}|${f_floor}|${f_ceil}|${f_trunc}|${f_itrunc}|${i_clz}|${i_ctz}|${i_pop}|${u_ii}|${u_ff}|${u_if}|${u_neg_i}|${u_neg_f}|${v3.x},${v3.y}|${args.length()}|${parsed_str}|${bi}`
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let f_main = find_root_func(&program, "main_test");
    let roots = CompileRoots::root_package(&program);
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
            ..CompileOptions::default()
        },
    )
    .expect("compile e2e_scalar_unary_ops_and_union_operators");

    assert!(
        !obj.needs_io_runtime,
        "scalar UnaryOps, union/user operators, baml.sys.argv, baml.json.parse, and Bigint.to_int must stay Tokio-free"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "scalar_unary_union_ops", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "scalar_unary_union_ops failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "3.5|3.0|3.0|4.0|-3.0|3|63|3|3|5|4.0|2.5|-4|-2.5|15,27|1|true|42"
    );
}

/// Native E2E test covering all 5 remaining non-host `HeapOp`s:
/// - `ArrayPrimitiveSort` (`int`, `float` with `NaN`/`-inf`, `string`, `bool`, `bigint`)
/// - `CompareStructuralDefault` (tuples, nested custom `Compare`, `.sort()`, direct structural compare)
/// - `HashStructuralDefault` + `baml.hash.DefaultHasher` (implicit structural `Hash`, nested custom `Hash`,
///   custom `Hasher`, order-independent maps)
/// - `PreserveErrorContext` (`UnknownError.from<T>` and `UnknownError.with_message<T>`)
/// - `DispatchBinaryOp` (primitives + multi-impl `Vec2` implementing `Add<Vec2>` and `Add<int>`)
///
/// Runs under `BAML_GC_STRESS=1` and asserts `!obj.needs_io_runtime` (100% Tokio-free).
#[test]
fn e2e_remaining_five_heap_ops() {
    let src = r#"
class Score {
    v: int,
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.v == other.v
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.v.hash(state);
        }
    }
    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering throws never {
            self.v.cmp(other.v)
        }
    }
}

class HashPoint {
    x: int,
    label: string,
    tags: int[],
}

class CustomHashKey {
    id: int,
    ignored: string,
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

class HashHolder {
    key: CustomHashKey,
    count: int,
}

class ByteCounterHasher {
    count: int,
    implements baml.hash.Hasher {
        function write(self, bytes: uint8array) -> void throws never {
            self.count += bytes.length();
        }
        function finish(self) -> int throws never {
            self.count
        }
    }
}

class Vec2 {
    x: int,
    y: int,
}

implement baml.ops.Add<Vec2> for Vec2 {
    type Output = Vec2;
    function add(self, rhs: Vec2) -> Vec2 throws never {
        Vec2 {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

implement baml.ops.Add<int> for Vec2 {
    type Output = Vec2;
    function add(self, rhs: int) -> Vec2 throws never {
        Vec2 {
            x: self.x + rhs,
            y: self.y + rhs,
        }
    }
}

function hash_default<T extends baml.ops.Equals>(v: T) -> int throws never {
    let h = baml.hash.DefaultHasher.new();
    v.hash(h);
    h.finish()
}

function main_test() -> string {
    // 1. ArrayPrimitiveSort (`int`, `float` total order, `string`, `bool`, `bigint`)
    let ints = [3, 1, 2].sort();
    let floats = [float.nan(), 2.0, -1.0, 0.0, -float.inf()].sort();
    let strs = ["b", "a", "c"].sort();
    let bools = [true, false, true].sort();
    let bigs = [30n, -5n, 2n].sort();
    let sort_ok = ints[0] == 1 && ints[1] == 2 && ints[2] == 3
        && floats[0] == -float.inf() && floats[1] == -1.0 && floats[2] == 0.0
        && floats[3] == 2.0 && floats[4].is_nan()
        && strs[0] == "a" && strs[1] == "b" && strs[2] == "c"
        && !bools[0] && bools[1] && bools[2]
        && bigs[0] == -5n && bigs[1] == 2n && bigs[2] == 30n;

    // 2. CompareStructuralDefault (tuples, nested custom `Compare`, `.sort()`)
    let t_lt = (1, "a") < (1, "b");
    let t_eq = (1, "a") == (1, "a");
    let t_gt = (2, "a") > (1, "z");
    let t_cmp = (1, "b").cmp((1, "a")) == baml.ops.Ordering.Greater;
    let tuples = [(2, "a"), (1, "c"), (1, "a")].sort();
    let nested_tuples = [(1, Score { v: 20 }), (1, Score { v: 5 }), (0, Score { v: 99 })].sort();
    let scores = [Score { v: 3 }, Score { v: 1 }, Score { v: 2 }].sort();
    let cmp_ok = t_lt && t_eq && t_gt && t_cmp
        && tuples[0].0 == 1 && tuples[0].1 == "a"
        && tuples[1].0 == 1 && tuples[1].1 == "c"
        && tuples[2].0 == 2 && tuples[2].1 == "a"
        && nested_tuples[0].0 == 0 && nested_tuples[0].1.v == 99
        && nested_tuples[1].1.v == 5 && nested_tuples[2].1.v == 20
        && scores[0].v == 1 && scores[1].v == 2 && scores[2].v == 3;

    // 3. HashStructuralDefault + DefaultHasher + custom Hasher + maps
    let p1 = HashPoint { x: 7, label: "ok", tags: [1, 2] };
    let p2 = HashPoint { x: 7, label: "ok", tags: [1, 2] };
    let p3 = HashPoint { x: 8, label: "ok", tags: [1, 2] };
    let h1 = hash_default(p1);
    let h2 = hash_default(p2);
    let h3 = hash_default(p3);
    let holder_a = HashHolder { key: CustomHashKey { id: 9, ignored: "left" }, count: 3 };
    let holder_b = HashHolder { key: CustomHashKey { id: 9, ignored: "right" }, count: 3 };
    let hh_eq = hash_default(holder_a) == hash_default(holder_b);
    let m1: map<string, int> = { "z": 2, "a": 1 };
    let m2: map<string, int> = { "a": 1, "z": 2 };
    let hm_eq = hash_default(m1) == hash_default(m2);
    let counter = ByteCounterHasher { count: 0 };
    p1.hash(counter);
    let hash_ok = h1 == h2 && h1 != h3 && hh_eq && hm_eq && counter.finish() > 0;

    // 4. PreserveErrorContext (`UnknownError.from<T>` and `UnknownError.with_message<T>`)
    let ue1 = baml.errors.UnknownError.from<int>("boom");
    let ue2 = baml.errors.UnknownError.with_message<int>("boom", "step 1");
    let ue3 = baml.errors.UnknownError.from<int>(42);
    let ue1_str = ue1.to_string();
    let ue2_str = ue2.to_string();
    let ue3_ok = match (ue3) {
        let n: int => n == 42,
        _ => false,
    };

    // 5. DispatchBinaryOp (primitives + custom `Vec2` Add<Vec2> and Add<int>)
    let d_int = baml.ops.__dispatch_binary(0, 10, 32);
    let d_sub = baml.ops.__dispatch_binary(1, 50, 8);
    let d_flt = baml.ops.__dispatch_binary(0, 1.5, 2);
    let d_big = baml.ops.__dispatch_binary(0, 10n, 32);
    let d_str = baml.ops.__dispatch_binary(0, "a", "b");
    let d_shl = baml.ops.__dispatch_binary(8, 1, 5);
    let v1 = Vec2 { x: 10, y: 20 };
    let v2 = Vec2 { x: 5, y: 7 };
    let d_vec = baml.ops.__dispatch_binary(0, v1, v2);
    let d_vec_int = baml.ops.__dispatch_binary(0, v1, 10);
    let dv_str = match (d_vec) {
        let v: Vec2 => `${v.x},${v.y}`,
        _ => "bad_vec",
    };
    let dvi_str = match (d_vec_int) {
        let v: Vec2 => `${v.x},${v.y}`,
        _ => "bad_vec_int",
    };

    `${sort_ok}|${cmp_ok}|${hash_ok}|${ue1_str}|${ue2_str}|${ue3_ok}|${d_int}|${d_sub}|${d_flt}|${d_big}|${d_str}|${d_shl}|${dv_str}|${dvi_str}`
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let f_main = find_root_func(&program, "main_test");
    let roots = CompileRoots::root_package(&program);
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
            ..CompileOptions::default()
        },
    )
    .expect("compile e2e_remaining_five_heap_ops");

    assert!(
        !obj.needs_io_runtime,
        "all 5 remaining non-host HeapOps and DefaultHasher must stay 100% Tokio-free"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "remaining_five_heap_ops", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "remaining_five_heap_ops failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "true|true|true|UnknownError: boom|UnknownError: step 1: boom|true|42|42|3.5|42|ab|32|15,27|20,30"
    );
}

#[test]
fn e2e_virtual_call_with_type_args() {
    let src = r#"
interface BoxOp {
    function id<T>(self, x: T) -> T throws never
    function is_match<T>(self, x: unknown) -> bool throws never
    function default_is_match<T>(self, x: unknown) -> bool throws never {
        x is T
    }
    function is_self(self, x: unknown) -> bool throws never {
        x is Self
    }
}

class PlainOp {
    tag: string,

    implements BoxOp {
        function id<T>(self, x: T) -> T throws never {
            x
        }

        function is_match<T>(self, x: unknown) -> bool throws never {
            x is T
        }
    }
}

class GenOp<A> {
    item: A,

    implements BoxOp {
        function id<T>(self, x: T) -> T throws never {
            x
        }

        function is_match<T>(self, x: unknown) -> bool throws never {
            (self.item is A) && (x is T)
        }
    }
}

interface ElemCheck {
    function check_elem_and_arg<T>(self, elem: unknown, arg: unknown) -> bool throws never
    function is_same_container(self, other: unknown) -> bool throws never {
        other is Self
    }
}

implement<A> ElemCheck for A[] {
    function check_elem_and_arg<T>(self, elem: unknown, arg: unknown) -> bool throws never {
        (elem is A) && (arg is T)
    }
}

function call_concrete(op: BoxOp, same: unknown, diff: unknown) -> string throws never {
    let s = op.id<string>("hello");
    let n = op.id<int>(42);
    let m1 = op.is_match<string>("ok");
    let m2 = op.is_match<int>("ok");
    let d1 = op.default_is_match<int>(99);
    let d2 = op.default_is_match<string>(99);
    let self1 = op.is_self(same);
    let self2 = op.is_self(diff);
    `${s},${n},${m1},${m2},${d1},${d2},${self1},${self2}`
}

function forward_id<U>(op: BoxOp, x: U) -> U throws never {
    op.id<U>(x)
}

function forward_check<U>(op: BoxOp, x: unknown) -> bool throws never {
    op.is_match<U>(x)
}

function forward_default_check<U>(op: BoxOp, x: unknown) -> bool throws never {
    op.default_is_match<U>(x)
}

function check_container<U>(c: ElemCheck, elem: unknown, arg: unknown, same: unknown, diff: unknown) -> string throws never {
    let a = c.check_elem_and_arg<U>(elem, arg);
    let b = c.check_elem_and_arg<bool>(elem, arg);
    let s1 = c.is_same_container(same);
    let s2 = c.is_same_container(diff);
    `${a},${b},${s1},${s2}`
}

function main_test() -> string throws never {
    // 1. Map iterators (`baml.iter.Iterator` default methods emit VirtualCall with ntypeargs > 0)
    let m: map<string, int> = { "a": 10, "b": 20, "c": 30 };
    let ks = m.keys().collect();
    let vs = m.values().collect();
    let ex = m.keys().map((k) -> { k + "!" }).collect();
    let map_res = `${ks.join(",")}|${vs[0]},${vs[1]},${vs[2]}|${ex.join(",")}`;

    // 2. Custom generic interface methods (concrete + caller-forwarded generic `T`,
    //    exercising non-generic class impl, generic class impl, interface default, and `Self`)
    let plain = PlainOp { tag: "p" };
    let plain2 = PlainOp { tag: "p2" };
    let gen = GenOp<int> { item: 7 };
    let gen2 = GenOp<int> { item: 8 };

    let c_plain = call_concrete(plain, plain2, gen);
    let c_gen = call_concrete(gen, gen2, plain);

    let f_s = forward_id<string>(plain, "fwd");
    let f_n = forward_id<int>(gen, 123);
    let fc1 = forward_check<string>(plain, "abc");
    let fc2 = forward_check<int>(plain, "abc");
    let fc3 = forward_check<string>(gen, "xyz");
    let fc4 = forward_check<int>(gen, "xyz");
    let fd1 = forward_default_check<int>(plain, 5);
    let fd2 = forward_default_check<string>(gen, 5);

    // 3. Non-class generic impl (`implement<A> ElemCheck for A[]`) unifying `A`
    //    against array element type + `Self` on `A[]`
    let ints: int[] = [1, 2];
    let strs: string[] = ["a", "b"];
    let arr_int = check_container<string>(ints, 42, "ok", [3, 4], ["z"]);
    let arr_str = check_container<int>(strs, "hi", 99, ["c"], [5]);
    let arr_bad_elem = check_container<string>(ints, "not_int", "ok", [3], ["z"]);

    `${map_res}|${c_plain}|${c_gen}|${f_s},${f_n},${fc1},${fc2},${fc3},${fc4},${fd1},${fd2}|${arr_int}|${arr_str}|${arr_bad_elem}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "a,b,c|10,20,30|a!,b!,c!|hello,42,true,false,true,false,true,false|hello,42,true,false,true,false,true,false|fwd,123,true,false,true,false,true,false|true,false,true,false|true,false,true,false|false,false,true,false"
    );
}

#[test]
fn e2e_enum_variant_match_and_is_type() {
    let src = r#"
enum Tok {
    A
    B
    C
    RParen
    Comma
}

function classify(t: Tok?, flag: bool) -> string throws never {
    match (t) {
        Tok.A | Tok.B | Tok.C if !flag => "MATCHED_ABC"
        Tok.RParen => "RPAREN"
        _ => "OTHER"
    }
}

function check_variant(x: unknown) -> string throws never {
    let is_a = x is Tok.A;
    let is_rp = x is Tok.RParen;
    let is_tok = x is Tok;
    `${is_a},${is_rp},${is_tok}`
}

function main_test() -> string throws never {
    let r1 = classify(Tok.A, false);
    let r2 = classify(Tok.RParen, false);
    let r3 = classify(Tok.Comma, false);
    let r4 = classify(null, false);
    let r5 = classify(Tok.B, true);
    let c1 = check_variant(Tok.A);
    let c2 = check_variant(Tok.RParen);
    let c3 = check_variant(Tok.Comma);
    `${r1},${r2},${r3},${r4},${r5}|${c1}|${c2}|${c3}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "MATCHED_ABC,RPAREN,OTHER,OTHER,OTHER|true,false,true|false,true,true|false,false,true"
    );
}

#[test]
fn e2e_class_keyed_maps_structural_and_custom_hash() {
    let src = r#"
class Key {
    id: int,
    name: string,
}

class OuterKey {
    inner: Key,
    tag: int,
}

class QName {
    ns: string[],
    name: string,
}

class CustomKey {
    id: int,
    label: string,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            // Allocate strings/arrays inside Equals to stress GC rooting during map ops.
            let junk = [`eq:${self.label}`, `other:${other.label}`];
            let _ = junk.join("-");
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            // Allocate strings/arrays inside Hash to stress GC rooting across hash_value.
            let junk = [`h:${self.label}`, "alloc-padding-for-gc-stress-long-string"];
            let _ = junk.join(":");
            self.id.hash(state);
        }
    }
}

function main_test() -> string throws never {
    // 1. Structural class-keyed map (small linear scan + growth into indexed table > 8 entries).
    let m: map<Key, int> = {};
    m[Key { id: 1, name: "a" }] = 10;
    m[Key { id: 2, name: "b" }] = 20;
    m[Key { id: 1, name: "a" }] = 100;
    let i = 10;
    while (i < 22) {
        m[Key { id: i, name: `k${i}` }] = i;
        i += 1;
    }
    let v1 = m[Key { id: 1, name: "a" }];
    let v2 = m[Key { id: 2, name: "b" }];
    let v15 = m[Key { id: 15, name: "k15" }];
    let h_yes = m.has(Key { id: 2, name: "b" });
    let h_no = m.has(Key { id: 3, name: "c" });

    // Nested structural class key
    let nm: map<OuterKey, int> = {};
    nm[OuterKey { inner: Key { id: 7, name: "x" }, tag: 9 }] = 21;
    let nv = nm[OuterKey { inner: Key { id: 7, name: "x" }, tag: 9 }];
    let structural_sum = v1 + v2 + nv + (if (h_yes && !h_no && v15 == 15) { 0 } else { -999 });

    // 2. Custom baml.Hash + baml.ops.Equals class-keyed map (ignores `label`, allocates under GC stress).
    let cm: map<CustomKey, int> = {};
    cm[CustomKey { id: 42, label: "first" }] = 111;
    cm[CustomKey { id: 42, label: "second-different-label" }] = 222;
    let j = 0;
    while (j < 12) {
        cm[CustomKey { id: 100 + j, label: `item-${j}` }] = j * 10;
        j += 1;
    }
    let c_val = cm[CustomKey { id: 42, label: "third-lookup" }];
    let c_has = cm.has(CustomKey { id: 105, label: "different" });
    let c_val5 = cm[CustomKey { id: 105, label: "other" }];
    let c_del = cm.delete(CustomKey { id: 105, label: "removed" }) ?? -1;
    let c_has_after = cm.has(CustomKey { id: 105, label: "gone" });
    let c_goi_existing = cm.get_or_insert(CustomKey { id: 42, label: "goi-hit" }, 999);
    let c_goi_new = cm.get_or_insert(CustomKey { id: 105, label: "goi-miss" }, 777);

    // 3. Array, class-with-array-field, and map keys (including different insertion orders).
    let am: map<int[], int> = {};
    am[[1, 2, 3]] = 31;
    am[[4, 5]] = 45;
    let av = am[[1, 2, 3]] + am[[4, 5]];

    let qm: map<QName, int> = {};
    qm[QName { ns: ["baml", "http"], name: "Request" }] = 88;
    let qv = qm[QName { ns: ["baml", "http"], name: "Request" }];
    let q_miss = qm.has(QName { ns: ["baml", "net"], name: "Request" });

    let mm: map<map<string, int>, int> = {};
    mm[{ "a": 1, "b": 2 }] = 55;
    let mv = mm[{ "b": 2, "a": 1 }];
    let m_miss = mm.has({ "a": 1, "b": 3 });

    `${structural_sum}|${c_val},${c_has},${c_val5},${c_del},${c_has_after},${c_goi_existing},${c_goi_new}|${av},${qv},${q_miss},${mv},${m_miss}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "141|222,true,50,50,false,222,777|76,88,false,55,false");
}

#[test]
fn e2e_truthy_and_not_vm_parity() {
    let src = r#"
class Thing {
    x: int,
}

function check(label: string, v: unknown, expected_truthy: bool) -> string throws never {
    let t = if (v) { true } else { false };
    let n = !v;
    if (t == expected_truthy && n == !expected_truthy) {
        ""
    } else {
        `${label}:t=${t},n=${n}`
    }
}

function main_test() -> string {
    let empty_arr: int[] = [];
    let non_empty_arr: int[] = [1];
    let empty_map: map<string, int> = {};
    let non_empty_map: map<string, int> = { "a": 1 };
    let empty_bytes = baml.Uint8Array.zeroes(0);
    let non_empty_bytes = baml.Uint8Array.zeroes(2);
    let nan = 0.0 / 0.0;
    let neg_zero = -0.0;

    let errs: string[] = [
        check("false", false, false),
        check("true", true, true),
        check("null", null, false),
        check("0", 0, false),
        check("1", 1, true),
        check("0n", 0n, false),
        check("1n", 1n, true),
        check("0.0", 0.0, false),
        check("-0.0", neg_zero, false),
        check("1.5", 1.5, true),
        check("NaN", nan, true),
        check("empty_str", "", false),
        check("str", "a", true),
        check("empty_arr", empty_arr, false),
        check("arr", non_empty_arr, true),
        check("empty_map", empty_map, false),
        check("map", non_empty_map, true),
        check("empty_bytes", empty_bytes, false),
        check("bytes", non_empty_bytes, true),
        check("inst", Thing { x: 0 }, true),
    ];

    // Also test direct typed `!` and `if` on non-unknown typed collections/strings/numbers.
    let direct_ok =
        !empty_arr && !empty_map && !"" && !0n && !neg_zero && !empty_bytes
        && (if (non_empty_arr) { true } else { false })
        && (if (non_empty_map) { true } else { false })
        && (if (nan) { true } else { false })
        && !(if (empty_arr) { true } else { false })
        && !(if (empty_map) { true } else { false })
        && !(if (0n) { true } else { false });

    let bad = errs.filter((s) -> { s != "" });
    `${direct_ok}|${bad.join(";")}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "true|");
}

#[test]
fn e2e_reflect_generic_type_args_closures_and_function_values() {
    // Native Cranelift E2E coverage for runtime type-arg propagation across:
    // - bare `reflect.Type.of<T>()` + forwarding chains + `x is T`
    // - generic class methods + closures capturing class/fn `T` (MakeClosure)
    // - generic function values called indirectly (`lower_indirect_call`)
    // - repeated alternating generic interface calls + `let type X = extra`
    // - NB-47: interface virtual dispatch where `self` is NOT parameter 0
    let src = r#"
class Tag {
    name: string,
}

function ty_label<T>() -> string throws never {
    let t = reflect.Type.of<T>();
    if (t == reflect.Type.of<int>() && (1 is T) && !("a" is T)) {
        "int"
    } else if (t == reflect.Type.of<string>() && ("a" is T) && !(1 is T)) {
        "string"
    } else if (t == reflect.Type.of<bool>() && (true is T) && !(1 is T)) {
        "bool"
    } else if (t == reflect.Type.of<Tag>() && (Tag { name: "x" } is T) && !(1 is T)) {
        "Tag"
    } else {
        "WRONG"
    }
}

function fwd_label<T>() -> string throws never {
    ty_label<T>()
}

function make_fn_describer<T>() -> () -> string throws never {
    return () -> string throws never { ty_label<T>() }
}

function reflect_elem<T>(x: T) -> reflect.Type throws never {
    let _ = x;
    reflect.Type.of<T>()
}

class Box2<T> {
    value: T,

    function describe(self) -> string throws never {
        ty_label<T>()
    }

    function make_describer(self) -> () -> string throws never {
        return () -> string throws never { ty_label<T>() }
    }
}

interface DescribesWith {
    function describe_with(self, extra: reflect.Type) -> string throws never
}

interface Pairable {
    function later(n: int, x: Self) -> string throws never
}

class Tagged<T> {
    value: T,

    implements DescribesWith {
        function describe_with(self, extra: reflect.Type) -> string throws never {
            let before = ty_label<T>();
            let type X = extra;
            let _tmp = [before, before];
            let mid = ty_label<X>();
            let after = ty_label<T>();
            `${before}/${mid}/${after}`
        }
    }

    implements Pairable {
        function later(n: int, x: Self) -> string throws never {
            let _ = x;
            `${n}:${ty_label<T>()}`
        }
    }
}

function call_later(p: Pairable, n: int) -> string throws never {
    Pairable.later(n, p)
}

function main_test() -> string throws never {
    // 1. Direct + forwarded generic reflection
    let r1 = `${ty_label<int>()},${fwd_label<string>()},${fwd_label<Tag>()}`;

    // 2. Class method + closures capturing fn/class T across GC pressure
    let b_int: Box2<int> = Box2 { value: 42 };
    let b_str: Box2<string> = Box2 { value: "hi" };
    let c_fn = make_fn_describer<Tag>();
    let c_cls = b_int.make_describer();
    let i = 0;
    while (i < 100) {
        let _pad = [i, i + 1, i + 2];
        i += 1;
    }
    let r2 = `${b_int.describe()},${b_str.describe()},${c_fn()},${c_cls()}`;

    // 3. Generic function value called indirectly
    let f_str: (string) -> reflect.Type throws never = reflect_elem;
    let f_int: (int) -> reflect.Type throws never = reflect_elem;
    let r3 = `${f_str("a") == reflect.Type.of<string>()},${f_int(7) == reflect.Type.of<int>()},${f_str("a") != reflect.Type.of<int>()}`;

    // 4. Repeated alternating generic interface calls + `let type`
    let items: DescribesWith[] = [Tagged<int> { value: 1 }, Tagged<string> { value: "a" }];
    let r4 = "";
    let k = 0;
    while (k < 4) {
        r4 = `${r4}${items[k % 2].describe_with(bool.type())};`;
        k += 1;
    }

    // 5. NB-47: interface dispatch with `self` NOT at param 0
    let p1: Pairable = Tagged<int> { value: 10 };
    let p2: Pairable = Tagged<Tag> { value: Tag { name: "ok" } };
    let r5 = `${call_later(p1, 7)},${call_later(p2, 9)}`;

    `${r1}|${r2}|${r3}|${r4}|${r5}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "int,string,Tag|int,string,Tag,int|true,true,true|int/bool/int;string/bool/string;int/bool/int;string/bool/string;|7:int,9:Tag"
    );
}

#[test]
fn e2e_reflect_generic_hooks_cleanup_panic_and_nested_json() {
    // Native Cranelift E2E coverage for Wave 1-C invariants:
    // - NB-25: `reflect.Type.of<T>()` + `x is T` inside ALL 5 runtime hooks on
    //   a generic class (`ToString`, `ToJson`, `Equals`, `Hash`, `Cleanup`)
    // - NB-43: `Cleanup` hook on a `baml.panics.Panic` class preserves panic tag
    // - NB-46: nested generic `Envelope<Tag>` structural `baml.json.to` +
    //   generic `parse<T>` wrapper (`JsonDecode` / `JsonTo` type-arg plumbing)
    let src = r#"
class Log {
    entries: string[],
}

class Tag {
    id: int,
    note: string,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            Tag { id: baml.json.to<int>(j), note: "decoded" }
        }
    }
}

class Envelope<T> {
    item: T,
}

function ty_tag<T>() -> string throws never {
    let t = reflect.Type.of<T>();
    if (t == reflect.Type.of<int>() && (1 is T) && !("a" is T)) {
        "int"
    } else if (t == reflect.Type.of<string>() && ("a" is T) && !(1 is T)) {
        "string"
    } else {
        "WRONG"
    }
}

class HookBox<T> {
    id: int,
    value: T,
    log: Log,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            `Box<${ty_tag<T>()}>(${self.id})`
        }
    }

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws never {
            { "ty": ty_tag<T>(), "id": self.id }
        }
    }

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.log.entries.push(`eq:${ty_tag<T>()}`);
            self.id == other.id && (self.value is T) && (other.value is T)
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.log.entries.push(`hash:${ty_tag<T>()}`);
            self.id.hash(state);
        }
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.entries.push(`clean:${ty_tag<T>()}:${self.id}`);
        }
    }
}

class PanicResource<T> {
    code: int,
    log: Log,

    implements baml.panics.Panic {}

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            let is_p = self is baml.panics.Panic;
            self.log.entries.push(`panic_clean:${is_p}:${ty_tag<T>()}:${self.code}`);
        }
    }
}

function drop_hooked(log: Log) -> void throws never {
    let a: HookBox<int> = HookBox { id: 1, value: 10, log: log };
    let b: PanicResource<string> = PanicResource { code: 99, log: log };
    let _ = a.id + b.code;
}

function parse_json<T>(raw: string) -> T {
    baml.json.to<T>(baml.json.parse(raw))
}

function main_test() -> string {
    let log = Log { entries: [] };

    // 1. ToString & ToJson hooks on HookBox<int> and HookBox<string>
    let bi: HookBox<int> = HookBox { id: 7, value: 42, log: log };
    let bs: HookBox<string> = HookBox { id: 8, value: "hi", log: log };
    let s_str = `${bi},${bs}`;
    let j_str = `${baml.json.stringify(bi)},${baml.json.stringify(bs)}`;

    // 2. Equals & Hash hooks via map lookup on HookBox<int>
    let m: map<HookBox<int>, int> = {};
    let k1: HookBox<int> = HookBox { id: 5, value: 100, log: log };
    let k2: HookBox<int> = HookBox { id: 5, value: 200, log: log };
    m[k1] = 555;
    let m_hit = m[k2];
    let eq_ok = k1 == k2;

    // 3. Cleanup hooks on generic normal class (NB-25) & generic panic class (NB-43)
    let clean_log = Log { entries: [] };
    drop_hooked(clean_log);
    baml.sys.collect_garbage();
    let p = 0;
    while (p < 40) {
        let _pad = `gc_pad_${p}`;
        p += 1;
    }
    baml.sys.collect_garbage();
    let has_box_clean = clean_log.entries.some((e: string) -> bool { e == "clean:int:1" });
    let has_panic_clean = clean_log.entries.some((e: string) -> bool { e == "panic_clean:true:string:99" });
    let has_eq_int = log.entries.some((e: string) -> bool { e == "eq:int" });
    let has_hash_int = log.entries.some((e: string) -> bool { e == "hash:int" });
    let no_wrong = !log.entries.some((e: string) -> bool { e.includes("WRONG") })
        && !clean_log.entries.some((e: string) -> bool { e.includes("WRONG") });

    // 4. NB-46: nested generic Envelope<Tag> (with Tag's custom FromJson) direct + via generic parse_json<T>
    let e1 = baml.json.to<Envelope<Tag>>(baml.json.parse("{\"item\":1}"));
    let e2 = parse_json<Envelope<Tag>>("{\"item\":2}");

    `${s_str}|${j_str}|${m_hit},${eq_ok},${has_eq_int},${has_hash_int}|${has_box_clean},${has_panic_clean},${no_wrong}|${e1.item.id}:${e1.item.note},${e2.item.id}:${e2.item.note}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "Box<int>(7),Box<string>(8)|{\"ty\":\"int\",\"id\":7},{\"ty\":\"string\",\"id\":8}|555,true,true,true|true,true,true|1:decoded,2:decoded"
    );
}

#[test]
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn e2e_design_gate_c_zero_rust_frame_hooks_nb02_nb34_nb52_nb56() {
    let src = r#"
class Counter {
    hashes: int,
    eqs: int,
}

class SuspendingKey {
    id: int,
    ctr: Counter,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool {
            self.ctr.eqs += 1;
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            self.id == other.id
        }

        function hash(self, state: baml.hash.Hasher) -> void {
            self.ctr.hashes += 1;
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            self.id.hash(state);
        }
    }

    implements baml.ToString {
        function to_string(self) -> string {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            `SK(${self.id})`
        }
    }
}

class CycNode {
    label: string,
    next: CycNode?,
}

class CliResult {
    summary: string,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            self.summary
        }
    }
}

function main_test() -> CliResult {
    // 1. NB-02 + NB-34: suspending Hash & Equals hooks inside Map.set under migration stress;
    //    overwriting an existing key hashes once and compares once (not twice!).
    let ctr = Counter { hashes: 0, eqs: 0 };
    let m: map<SuspendingKey, int> = {};
    let k1 = SuspendingKey { id: 7, ctr: ctr };
    let k2 = SuspendingKey { id: 7, ctr: ctr };
    m[k1] = 10;
    ctr.hashes = 0;
    ctr.eqs = 0;
    m[k2] = 20;
    let nb34_counts = `${ctr.hashes},${ctr.eqs},${m[k1]}`;

    // 2. NB-02: suspending ToString hook across worker migration.
    let s_hook = `${k1}`;

    // 3. NB-56: self-referencing container formats cleanly with `<...>`.
    let cyc = CycNode { label: "loop", next: null };
    cyc.next = cyc;
    let cyc_str = `${cyc}`;

    // 4. NB-52: return a CliResult whose ToJson hook sleeps (runs on a BexTask in cli_entry!).
    CliResult { summary: `${nb34_counts}|${s_hook}|${cyc_str.includes("<...>")}` }
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4"), ("BAML_MIGRATE_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "\"1,1,20|SK(7)|true\"");
}

#[test]
fn e2e_static_metadata_fidelity_from_real_baml() {
    use std::{ffi::c_void, ptr};

    use baml_type::{HeadDisplay, StructuralInterface, TyTemplate};
    use bex2_abi::{StaticProgramMetadata, StaticRuntimeTables};
    use bex2_heap_types::{Object, TypeHead, Value};

    let src = r#"
/// A generic box container.
class Box<T> {
    /// The boxed item.
    value T

    function describe_with<U>(self) -> string {
        reflect.Type.of<U>().to_string()
    }
}

type Tree = int | Tree[]

class SigOnlyParam {
    x int
}

class SigOnlyRet {
    y string
}

interface Container {
    type Item;
    function first(self) -> Self.Item throws never
}

class IntBag {
    items int[]

    implements Container {
        type Item = int;
        function first(self) -> int throws never {
            self.items[0]
        }
    }
}

const GLOBAL_NUM = 42

function phantom<T>(x: int) -> int {
    x
}

function sig_only_generic<T>(x: T) -> T {
    x
}

function body_reads_first<T>() -> string {
    reflect.Type.of<T>().to_string()
}

function body_reads_second<T, U>() -> string {
    reflect.Type.of<U>().to_string()
}

function non_root_sig_user(p: SigOnlyParam) -> SigOnlyRet {
    SigOnlyRet { y: "ok" }
}

function entry_point(b: Box<int>, t: Tree, bag: IntBag, h: baml.ops.Equals, c: Container<Item = int>, flag: bool) -> unknown {
    let f_ref = non_root_sig_user;
    let desc = b.describe_with<string>();
    let lam = (p: SigOnlyParam) -> SigOnlyRet {
        f_ref(p)
    };
    let _ = t;
    let _ = h;
    let _ = desc;
    let _ = c.first();
    let _ = bag.first();
    let _ = GLOBAL_NUM;
    if (flag) {
        f_ref
    } else {
        lam
    }
}
"#;

    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-e2e-app"));
        db.file("main.baml", src);
        db.file("ns_sub/sub.baml", "function ns_helper() -> int { 7 }\n");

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
    let linked = decode_and_link(serialized, root_idx, OptLevel::Two);
    // Deliberately make ONLY `entry_point`, `phantom`, `sig_only_generic`,
    // `body_reads_first`, `body_reads_second`, `ns_helper`, and `Box.describe_with`
    // compile roots — leaving `non_root_sig_user`, the lambda, `SigOnlyParam`,
    // and `SigOnlyRet` as non-root reachables discovered through MIR!
    let root_pkg = linked.package(linked.root_package);
    let root_names = [
        "entry_point",
        "phantom",
        "sig_only_generic",
        "body_reads_first",
        "body_reads_second",
        "ns_helper",
    ];
    let funcs: Vec<FuncId> = root_pkg
        .func_range
        .clone()
        .map(FuncId::new)
        .filter(|&fid| {
            let (_, lf) = linked.func(fid);
            match &lf.key {
                FuncKey::Free(wn) => root_names.contains(&wn.name().as_str()),
                FuncKey::Method { name, .. } => name.as_str() == "describe_with",
                _ => false,
            }
        })
        .collect();
    assert_eq!(
        funcs.len(),
        root_names.len() + 1,
        "expected all 7 root funcs"
    );

    let globals: Vec<_> = root_pkg
        .global_range
        .clone()
        .map(baml_bcu::GlobalId::new)
        .collect();
    let roots = CompileRoots {
        funcs,
        types: Vec::new(),
        globals,
    };

    let obj = baml_cranelift::compile(
        &linked,
        &roots,
        None,
        &TargetTriple::host(),
        &CompileOptions::default(),
    )
    .expect("baml_cranelift::compile failed");

    let decoded: StaticProgramMetadata =
        borsh::from_slice(&obj.static_meta_bytes).expect("decode static_meta_bytes");
    let fn_ptr_count = decoded
        .functions
        .iter()
        .map(|f| f.entry_fn_ptr_idx as usize + 1)
        .max()
        .unwrap_or(1);

    unsafe extern "C" fn dummy_fn(
        _worker: *mut c_void,
        _args: *const Value,
        _nargs: usize,
        out: *mut Value,
        _ta: *const Value,
        _nta: usize,
    ) {
        unsafe { *out = Value::int(0) };
    }
    let fn_ptrs = vec![dummy_fn as *const u8; fn_ptr_count];
    let tables = StaticRuntimeTables {
        classes_ptr: ptr::null_mut(),
        class_count: 0,
        enums_ptr: ptr::null_mut(),
        enum_count: 0,
        variants_ptr: ptr::null_mut(),
        variant_count: 0,
        interfaces_ptr: ptr::null_mut(),
        interface_count: 0,
        types_ptr: ptr::null_mut(),
        type_count: 0,
        funcs_ptr: ptr::null_mut(),
        func_count: 0,
        strings_ptr: ptr::null_mut(),
        string_count: 0,
        export_type_patches_ptr: ptr::null(),
        export_type_patch_count: 0,
        class_symbol_slots_ptr: ptr::null(),
        enum_symbol_slots_ptr: ptr::null(),
    };

    let program = unsafe {
        bex2_runtime::materialize_static_metadata(&obj.static_meta_bytes, &fn_ptrs, &tables)
    };

    // 1. Generic class `Box<T>`: docstring, field docstring, and `ClassField.ty == TypeArgRef(0)`.
    let box_ptr = program
        .classes()
        .iter()
        .copied()
        .find(|c| unsafe { &**c.as_ref().name() } == "Box")
        .expect("Box class materialized");
    let box_cls = unsafe { box_ptr.as_ref() };
    assert_eq!(
        box_cls.docstring().as_deref(),
        Some("A generic box container.")
    );
    assert_eq!(box_cls.fields().len(), 1);
    assert_eq!(
        box_cls.fields()[0].docstring.as_deref(),
        Some("The boxed item.")
    );
    assert_eq!(box_cls.fields()[0].ty, TyTemplate::TypeArgRef(0));

    // 2. `TypeHead::head_display_name` elides `user.` and keeps non-`user` package prefixes.
    let box_head = unsafe { TypeHead::new(*box_cls.type_tag(), box_ptr.cast::<Object>()) };
    assert_eq!(box_head.head_display_name(), "Box");
    let eq_ptr = program
        .interfaces()
        .iter()
        .copied()
        .find(|i| unsafe { &**i.as_ref().name() } == "Equals")
        .expect("baml.ops.Equals interface materialized");
    let eq_iface = unsafe { eq_ptr.as_ref() };
    let eq_head = unsafe { TypeHead::new(*eq_iface.type_tag(), eq_ptr.cast::<Object>()) };
    assert_eq!(eq_head.head_display_name(), "baml.ops.Equals");
    assert_eq!(
        *eq_iface.structural_default(),
        Some(StructuralInterface::Equals)
    );

    // 3. Recursive type alias `Tree` materialized as `TypeAliasObject`.
    let tree_ptr = program
        .type_aliases()
        .iter()
        .copied()
        .find(|a| unsafe { &*a.as_ref().name == "Tree" })
        .expect("Tree TypeAliasObject materialized");
    let tree_alias = unsafe { tree_ptr.as_ref() };
    let tree_head = unsafe { TypeHead::new(tree_alias.type_tag, tree_ptr.cast::<Object>()) };
    assert_eq!(tree_head.head_display_name(), "Tree");

    // 4. Exact `body_required_type_args` across phantom, sig-only, body-reading, and method generics.
    let find_fn = |suffix: &str| {
        program
            .functions()
            .iter()
            .copied()
            .find(|f| {
                let func = unsafe { f.as_ref() };
                match &func.identity {
                    bex2_heap_types::FunctionIdentity::Free(local) => {
                        &*local.name == suffix || local.name.ends_with(suffix)
                    }
                    _ => false,
                }
            })
            .unwrap_or_else(|| panic!("function `{suffix}` not materialized"))
    };

    let phantom_fn = unsafe { find_fn("phantom").as_ref() };
    assert_eq!(phantom_fn.body_required_type_args, 0);

    let sig_only_fn = unsafe { find_fn("sig_only_generic").as_ref() };
    assert_eq!(sig_only_fn.body_required_type_args, 0);
    let sig_only_params = unsafe { sig_only_fn.value_args.as_slice_unchecked() };
    assert_eq!(sig_only_params.len(), 1);
    assert_eq!(sig_only_params[0].ty, TyTemplate::TypeArgRef(0));
    let sig_only_meta = unsafe {
        sig_only_fn
            .signature
            .expect("sig_only_generic signature")
            .as_ref()
    };
    assert_eq!(sig_only_meta.ret_ty, TyTemplate::TypeArgRef(0));

    let body_first_fn = unsafe { find_fn("body_reads_first").as_ref() };
    assert_eq!(body_first_fn.body_required_type_args, 1);

    let body_second_fn = unsafe { find_fn("body_reads_second").as_ref() };
    assert_eq!(body_second_fn.body_required_type_args, 2);

    let describe_fn = unsafe { find_fn("describe_with").as_ref() };
    assert_eq!(describe_fn.body_required_type_args, 2);

    // 5. Non-root function AND lambda signatures seeded in `reach.rs` & populated in `rodata.rs`
    //    (must resolve `SigOnlyParam` / `SigOnlyRet`, NOT fall back to `TyTemplate::Unknown`).
    let assert_sig_only_types = |label: &str, f: &bex2_heap_types::RawFunctionObject| {
        let params = unsafe { f.value_args.as_slice_unchecked() };
        assert_eq!(params.len(), 1, "{label}: expected 1 param");
        match &params[0].ty {
            TyTemplate::Class(head, args) => {
                assert!(args.is_empty(), "{label}: SigOnlyParam has no type args");
                assert_eq!(head.head_display_name(), "SigOnlyParam", "{label}");
            }
            other => panic!("{label}: expected SigOnlyParam class param, got {other:?}"),
        }
        let sig = unsafe {
            f.signature
                .unwrap_or_else(|| panic!("{label}: missing FunctionSignatureMeta"))
                .as_ref()
        };
        match &sig.ret_ty {
            TyTemplate::Class(head, args) => {
                assert!(args.is_empty(), "{label}: SigOnlyRet has no type args");
                assert_eq!(head.head_display_name(), "SigOnlyRet", "{label}");
            }
            other => panic!("{label}: expected SigOnlyRet class return, got {other:?}"),
        }
    };

    let non_root_fn = unsafe { find_fn("non_root_sig_user").as_ref() };
    assert_sig_only_types("non_root_sig_user", &non_root_fn);

    let lam_fn = unsafe { find_fn("entry_point#lambda_0").as_ref() };
    assert_sig_only_types("entry_point#lambda_0", &lam_fn);

    // 6. Interface associated type binding on `Container` impl rule AND on `entry_point`'s `Container<Item = int>` param.
    let entry_fn = unsafe { find_fn("entry_point").as_ref() };
    let entry_params = unsafe { entry_fn.value_args.as_slice_unchecked() };
    match &entry_params[4].ty {
        TyTemplate::Interface(head, args, assoc) => {
            assert_eq!(head.head_display_name(), "Container");
            assert!(args.is_empty());
            assert_eq!(assoc.len(), 1);
            assert_eq!(assoc[0].0.as_str(), "Item");
            assert_eq!(assoc[0].1, TyTemplate::Int);
        }
        other => panic!("expected Container<Item = int> param, got {other:?}"),
    }
    let container_ptr = program
        .interfaces()
        .iter()
        .copied()
        .find(|i| unsafe { &**i.as_ref().name() } == "Container")
        .expect("Container interface materialized");
    let container_iface = unsafe { container_ptr.as_ref() };
    let container_rules = unsafe { container_iface.static_rules().as_slice_unchecked() };
    assert_eq!(container_rules.len(), 1);
    let assoc = unsafe { container_rules[0].interface_assoc.as_slice_unchecked() };
    assert_eq!(assoc.len(), 1);
    assert_eq!(assoc[0].ty, TyTemplate::Int);

    // 7. Root `PackageObject`: exact bare `LocalName`s (no double-namespace bug),
    //    excluding `$init`/internal functions, plus `global_slots`.
    let root_pkg_obj = unsafe { program.packages()[decoded.root_package_idx as usize].as_ref() };
    let free_fns = unsafe { root_pkg_obj.free_functions.as_slice_unchecked() };
    assert!(
        free_fns
            .iter()
            .any(|(n, _)| &*n.name == "phantom" && n.namespace.is_empty()),
        "root free_functions should contain bare LocalName(\"\", \"phantom\")"
    );
    assert!(
        free_fns
            .iter()
            .any(|(n, _)| &*n.name == "ns_helper" && &*n.namespace == "sub"),
        "root free_functions should contain LocalName(\"sub\", \"ns_helper\") without double namespace"
    );
    assert!(
        !free_fns.iter().any(|(n, _)| n.name.contains("$init")),
        "root free_functions must exclude internal/$init functions"
    );
    let global_slots = unsafe { root_pkg_obj.global_slots.as_slice_unchecked() };
    assert!(
        global_slots.iter().any(|(n, _)| &*n.name == "GLOBAL_NUM"),
        "root global_slots should contain GLOBAL_NUM"
    );

    unsafe { program.release() };
}

#[test]
fn e2e_recursive_type_alias_is_type_and_json_parse() {
    let src = r#"
type Tree = int | Tree[]

function sum_tree(t: Tree) -> int {
    match (t) {
        let n: int => n,
        let arr: Tree[] => {
            let total = 0;
            for (let child in arr) {
                total += sum_tree(child);
            }
            total
        },
    }
}

function main_test() -> string throws baml.json.DecodeError | baml.json.ParseError {
    let a: unknown = 42;
    let t: Tree = [1, [2, 3]];
    let b: unknown = t;
    let b_unannotated: unknown = [1, [2, 3]];
    let c: unknown = "nope";
    let d: unknown = [1, ["nope"]];

    let parsed = baml.json.decode<Tree>("[10, [20, [30, 40]]]");
    let total = sum_tree(parsed);
    `${a is Tree}|${b is Tree}|${b_unannotated is Tree}|${c is Tree}|${d is Tree}|${total}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "true|true|false|false|false|100");
}

// ============================================================================
// Step 2: Static `reflect.Type` + `kinds.baml` native Cranelift E2E tests
// ============================================================================

#[test]
fn e2e_reflect_type_of_equality_and_of_value() {
    let src = r#"
enum Color {
    Red,
    Green,
    Blue,
}

class User {
    name: string,
    age: int,
}

class Box<T> {
    item: T,
}

type TreeA = int | TreeA[]
type TreeB = int | TreeB[]
type AddFn = (a: int, b: int) -> int throws never

function wrap_box<T>() -> reflect.Type throws never {
    reflect.Type.of<Box<T>>()
}

function wrap_arr<T>() -> reflect.Type throws never {
    reflect.Type.of<T[]>()
}

function add(a: int, b: int) -> int throws never {
    a + b
}

function spawn_val<T>(x: T) -> baml.future.Future<T, never> throws never {
    spawn { x }
}

function main_test() -> string throws never {
    // 1. Parametric compound `Rvalue::LoadType` via `baml_rt_eval_type_template`.
    let p_box_int = wrap_box<int>() == reflect.Type.of<Box<int>>();
    let p_box_neq = wrap_box<int>() != reflect.Type.of<Box<string>>();
    let p_arr_user = wrap_arr<User>() == reflect.Type.of<User[]>();

    // 2. Canonical type equivalence via `baml_type::normalize`.
    let eq_union_order = reflect.Type.of<int | string>() == reflect.Type.of<string | int>();
    let eq_bool_collapse = reflect.Type.of<true | false>() == reflect.Type.of<bool>();
    let eq_opt = reflect.Type.of<string?>() == reflect.Type.of<string | null>();
    let eq_enum_complete =
        reflect.Type.of<Color.Red | Color.Green | Color.Blue>() == reflect.Type.of<Color>();
    let eq_equirec = reflect.Type.of<TreeA>() == reflect.Type.of<TreeB>();
    let eq_builder_arr = int.type().array().as_type() == reflect.Type.of<int[]>();
    let eq_builder_opt = int.type().optional().as_type() == reflect.Type.of<int?>();

    // 3. `reflect.Type.of_value` concrete runtime types (never literal types).
    let ov_int = reflect.Type.of_value(42) == reflect.Type.of<int>();
    let ov_str = reflect.Type.of_value("hi") == reflect.Type.of<string>();
    let ov_bool = reflect.Type.of_value(true) == reflect.Type.of<bool>();
    let ov_null = reflect.Type.of_value(null) == reflect.Type.of<null>();
    let ov_float = reflect.Type.of_value(3.5) == reflect.Type.of<float>();
    let ov_enum = reflect.Type.of_value(Color.Red) == reflect.Type.of<Color>();
    let ov_enum_not_lit = reflect.Type.of_value(Color.Red) != reflect.Type.of<Color.Red>();
    let ov_user = reflect.Type.of_value(User { name: "Ada", age: 36 }) == reflect.Type.of<User>();
    let ov_generic = reflect.Type.of_value(Box { item: "hello" }) == reflect.Type.of<Box<string>>();
    let arr: int[] = [1, 2];
    let ov_arr = reflect.Type.of_value(arr) == reflect.Type.of<int[]>();
    let mp: map<string, int> = { "a": 1 };
    let ov_map = reflect.Type.of_value(mp) == reflect.Type.of<map<string, int>>();
    let tup: (int, string) = (1, "x");
    let ov_tup = reflect.Type.of_value(tup) == reflect.Type.of<(int, string)>();
    let ov_fn = reflect.Type.of_value(add) == reflect.Type.of<AddFn>();
    let ov_ty = reflect.Type.of_value(reflect.Type.of<User>()) == reflect.Type.of<reflect.Type>();
    // 3b. `Future<T, E>` runtime type (plain spawn, generic spawn, and Plan-bearing spawn).
    let fut_plain = spawn { 42 };
    let fut_generic = spawn_val<string>("hi");
    let fut_root = spawn with baml.spawn.Root.new() { true };
    let ov_fut_plain =
        reflect.Type.of_value(fut_plain) == reflect.Type.of<baml.future.Future<int, never>>();
    let ov_fut_generic =
        reflect.Type.of_value(fut_generic) == reflect.Type.of<baml.future.Future<string, never>>();
    let ov_fut_root =
        reflect.Type.of_value(fut_root) == reflect.Type.of<baml.future.Future<bool, never>>();
    let ov_fut_neq =
        reflect.Type.of_value(fut_plain) != reflect.Type.of<baml.future.Future<string, never>>();
    let fut_opaque: unknown = fut_plain;
    let is_fut_ok = (fut_opaque is baml.future.Future<int, never>)
        && !(fut_opaque is baml.future.Future<string, never>);
    let _ = await fut_plain;
    let _ = await fut_generic;
    let _ = await fut_root;

    // 4. `baml.ToString` rendering on `reflect.Type`.
    let rendered = reflect.Type.of<Box<User>>().to_string();

    `${p_box_int}:${p_box_neq}:${p_arr_user}|${eq_union_order}:${eq_bool_collapse}:${eq_opt}:${eq_enum_complete}:${eq_equirec}:${eq_builder_arr}:${eq_builder_opt}|${ov_int}:${ov_str}:${ov_bool}:${ov_null}:${ov_float}:${ov_enum}:${ov_enum_not_lit}:${ov_user}:${ov_generic}:${ov_arr}:${ov_map}:${ov_tup}:${ov_fn}:${ov_ty}|${ov_fut_plain}:${ov_fut_generic}:${ov_fut_root}:${ov_fut_neq}:${is_fut_ok}|${rendered}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true|true:true:true:true:true:true:true|true:true:true:true:true:true:true:true:true:true:true:true:true:true|true:true:true:true:true|Box<User>"
    );
}

#[test]
fn e2e_reflect_kinds_views_instantiate_and_anyclass() {
    let src = r#"
/// Primary color enum.
enum Color {
    /// Crimson shade.
    Red @alias("r") @description("red color"),
    Green @skip,
    Blue,
}

/// A person record.
class Person {
    /// Full legal name.
    name: string @alias("full_name") @description("person name"),
    note: string?,
    tags: string[],
    secret: int @skip,
}

class Box<T> {
    value: T,
}

interface Named {
    function label(self) -> string throws never;
}

type IntToStr = (x: int) -> string throws never

function greet(who: string, times: int = 1) -> string throws never {
    who
}

function main_test() -> string throws never {
    // 1. All 10 kind views + `as_*` + `as_type()` roundtrips.
    let k_cls = match (reflect.Type.of<Person>().as_class()) {
        let v: reflect.Class => v.as_type() == reflect.Type.of<Person>() && v.name() == "Person",
        null => false,
    };
    let k_en = match (reflect.Type.of<Color>().as_enum()) {
        let v: reflect.Enum => v.as_type() == reflect.Type.of<Color>() && v.name() == "Color",
        null => false,
    };
    let k_uni = match (reflect.Type.of<int | string>().as_union()) {
        let v: reflect.Union => v.as_type() == reflect.Type.of<int | string>() && v.member_types().length() == 2,
        null => false,
    };
    let k_lit = match (reflect.Type.of<"ok">().as_literal()) {
        let v: reflect.Literal => v.as_type() == reflect.Type.of<"ok">() && v.value() == "ok",
        null => false,
    };
    let k_arr = match (reflect.Type.of<int[]>().as_array()) {
        let v: reflect.Array => v.element_type() == reflect.Type.of<int>(),
        null => false,
    };
    let k_map = match (reflect.Type.of<map<string, int>>().as_map()) {
        let v: reflect.Map => v.key_type() == reflect.Type.of<string>() && v.value_type() == reflect.Type.of<int>(),
        null => false,
    };
    let k_if = match (reflect.Type.of<Named>().as_interface()) {
        let v: reflect.Interface => v.as_type() == reflect.Type.of<Named>(),
        null => false,
    };
    let k_prim = match (reflect.Type.of<int>().as_primitive()) {
        let v: reflect.Primitive => v.as_type() == reflect.Type.of<int>(),
        null => false,
    };
    let k_fn = match (reflect.Type.of<IntToStr>().as_function()) {
        let v: reflect.Function => v.params().length() == 1 && v.params()[0].type == reflect.Type.of<int>() && v.return_type() == reflect.Type.of<string>(),
        null => false,
    };
    let k_tup = match (reflect.Type.of<(int, bool)>().as_tuple()) {
        let v: reflect.Tuple => v.element_types().length() == 2 && v.element_types()[0] == reflect.Type.of<int>() && v.element_types()[1] == reflect.Type.of<bool>(),
        null => false,
    };

    // 2. Class fields (generic substitution + metadata) & class metadata.
    let p_cls = match (reflect.Type.of<Person>().as_class()) {
        let c: reflect.Class => c,
        null => { return "fail:person_class"; },
    };
    let p_fields = p_cls.fields();
    let f0_ok = p_fields.length() == 4
        && p_fields[0].name == "name"
        && p_fields[0].type == reflect.Type.of<string>()
        && p_fields[0].meta.alias == "full_name"
        && p_fields[0].meta.description == "person name"
        && p_fields[0].meta.docstring == "Full legal name."
        && !p_fields[0].meta.skip
        && p_fields[3].meta.skip;
    let p_meta_ok = p_cls.metadata().docstring == "A person record.";
    let box_field_ok = match (reflect.Type.of<Box<int>>().as_class()) {
        let c: reflect.Class => c.fields()[0].type == reflect.Type.of<int>(),
        null => false,
    };

    // 3. `Class.instantiate<T>` (ordinary, nullable omission, generic, error paths).
    let typed_tags: string[] = ["a", "b"];
    let inst_ok = {
        let p = reflect.Class.instantiate<Person>({
            "name": "Grace",
            "tags": typed_tags,
            "secret": 7,
        });
        p.name == "Grace" && p.note == null && p.tags.length() == 2 && p.secret == 7
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let inst_generic_ok = {
        let b = reflect.Class.instantiate<Box<int>>({ "value": 99 });
        b.value == 99
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    // Container invariance: `unknown[]` (`[]`) rejected for `string[]` field.
    let inst_inv_err = {
        let _ = reflect.Class.instantiate<Person>({
            "name": "Grace",
            "tags": [],
            "secret": 7,
        });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    // Missing required field rejected.
    let inst_missing_err = {
        let _ = reflect.Class.instantiate<Person>({ "name": "Grace", "tags": typed_tags });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    // Extra unknown field rejected.
    let inst_extra_err = {
        let _ = reflect.Class.instantiate<Box<int>>({ "value": 1, "extra": 2 });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    // Non-class & reflection-kind targets rejected.
    let inst_non_cls_err = {
        let _ = reflect.Class.instantiate<int>({});
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    let inst_kind_err = {
        let _ = reflect.Class.instantiate<reflect.Class>({ "_ty": reflect.Type.of<Person>() });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    // 4. `Class.get_field<T>` + `reflect.AnyClass` pure-BAML surface.
    let sample = Person { name: "Linus", note: null, tags: typed_tags, secret: 42 };
    let gf_ok = {
        reflect.Class.get_field<string>(sample, "name") == "Linus"
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    let gf_bad_ty = {
        let _ = reflect.Class.get_field<int>(sample, "name");
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let opaque_int: unknown = 42;
    let not_any_cls = !(opaque_int is reflect.AnyClass);
    let opaque_person: unknown = sample;
    let any_cls_ok = match (opaque_person) {
        let ac: reflect.AnyClass => {
            let got_name = ac.get<string>("name") catch (e) { _ => "" };
            let missing_ok = {
                let _ = ac.get<string>("nope");
                false
            } catch (e) {
                reflect.errors.NotFound => true,
                _ => false,
            };
            let mismatch_ok = {
                let _ = ac.get<int>("name");
                false
            } catch (e) {
                reflect.errors.TypeMismatch => true,
                _ => false,
            };
            let find_missing_ok = (ac.find<string>("nope") catch (e) {
                reflect.errors.TypeMismatch => "err",
            }) == null;
            ac.has_field("secret")
                && !ac.has_field("nope")
                && got_name == "Linus"
                && find_missing_ok
                && missing_ok
                && mismatch_ok
        },
        _ => false,
    };

    // 5. `Enum.values`, `Enum.metadata`, `Enum.get_value`, `Enum.value_of<T>`.
    let en_view = match (reflect.Type.of<Color>().as_enum()) {
        let e: reflect.Enum => e,
        null => { return "fail:color_enum"; },
    };
    let en_vals = en_view.values();
    let en_meta_ok = en_view.metadata().docstring == "Primary color enum."
        && en_vals.length() == 3
        && en_vals[0].name == "Red"
        && en_vals[0].meta.alias == "r"
        && en_vals[0].meta.description == "red color"
        && en_vals[0].meta.docstring == "Crimson shade."
        && en_vals[1].meta.skip;
    let en_get_ok = {
        reflect.Enum.get_value(Color.Blue) == "Blue"
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let en_get_err = {
        let _ = reflect.Enum.get_value("Blue");
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    let en_valof_ok = {
        reflect.Enum.value_of<Color>("Red") == Color.Red
            && reflect.Enum.value_of<Color>("Green") == Color.Green
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let en_valof_alias_err = {
        let _ = reflect.Enum.value_of<Color>("r");
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    // 6. `Union.new`, `Literal.new`/`value` (incl. enum variant), `Map.new`, `Tuple.new`/`instantiate`/`get_element`, `Function`.
    let uni_new_ok = {
        let u = reflect.Union.new([reflect.Type.of<int>(), reflect.Type.of<string>()]);
        u.as_type() == reflect.Type.of<int | string>()
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    let uni_empty_err = {
        let _ = reflect.Union.new([]);
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let lit_ok = reflect.Literal.new("hi").value() == "hi"
        && reflect.Literal.new(7).value() == 7
        && reflect.Literal.new(true).value() == true
        && match (reflect.Type.of<Color.Red>().as_literal()) {
            let l: reflect.Literal => l.value() == Color.Red,
            null => false,
        };
    let map_new_ok = reflect.Map.new(reflect.Type.of<string>(), reflect.Type.of<int>()).as_type()
        == reflect.Type.of<map<string, int>>();
    let fn_of_val_ok = match (reflect.Type.of_value(greet).as_function()) {
        let f: reflect.Function => f.params().length() == 2 && f.params()[1].optional && f.return_type() == reflect.Type.of<string>(),
        null => false,
    };
    let tup_new_ok = reflect.Tuple.new([reflect.Type.of<int>(), reflect.Type.of<string>()]).as_type()
        == reflect.Type.of<(int, string)>();
    let tup_inst_ok = {
        let t = reflect.Tuple.instantiate<(int, string)>([10, "ten"]);
        let e0 = reflect.Tuple.get_element(t, 0);
        let e1 = reflect.Tuple.get_element(t, 1);
        t.0 == 10 && t.1 == "ten" && e0 == 10 && e1 == "ten"
    } catch (e) {
        reflect.errors.InvalidArgument => false,
    };
    let tup_oob_err = {
        let _ = reflect.Tuple.get_element((1, "a"), 5);
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    `${k_cls}:${k_en}:${k_uni}:${k_lit}:${k_arr}:${k_map}:${k_if}:${k_prim}:${k_fn}:${k_tup}|${f0_ok}:${p_meta_ok}:${box_field_ok}|${inst_ok}:${inst_generic_ok}:${inst_inv_err}:${inst_missing_err}:${inst_extra_err}:${inst_non_cls_err}:${inst_kind_err}|${gf_ok}:${gf_bad_ty}:${not_any_cls}:${any_cls_ok}|${en_meta_ok}:${en_get_ok}:${en_get_err}:${en_valof_ok}:${en_valof_alias_err}|${uni_new_ok}:${uni_empty_err}:${lit_ok}:${map_new_ok}:${fn_of_val_ok}:${tup_new_ok}:${tup_inst_ok}:${tup_oob_err}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true:true:true:true:true:true:true:true|true:true:true|true:true:true:true:true:true:true|true:true:true:true|true:true:true:true:true|true:true:true:true:true:true:true:true"
    );
}

#[test]
fn e2e_reflect_implements_to_baml_validate_renderable_and_forged_view() {
    let src = r#"
interface Named {
    function label(self) -> string throws never;
}

interface Labeled {
    function tag(self) -> string throws never;
}

interface Container {
    type Item;
    type Meta;
    function first(self) -> Self.Item throws never;
}

class User {
    name: string,
    implements Named {
        function label(self) -> string throws never {
            self.name
        }
    }
}

class Box<T> {
    value: T,
}

implement<T extends Named> Labeled for Box<T> {
    function tag(self) -> string throws never {
        self.value.label()
    }
}

class IntBag {
    head: int,
    implements Container {
        type Item = int;
        type Meta = string;
        function first(self) -> int throws never {
            self.head
        }
    }
}

class CustomEq {
    id: int,
    implements baml.ops.Equals {
        function eq(self, other: CustomEq) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

enum Color {
    Red,
    Blue,
}

type Tree = int | Tree[]
type IntFn = (a: int) -> int throws never

function add(a: int, b: int) -> int throws never {
    a + b
}

function greet(s: string) -> string throws never {
    s
}

function main_test() -> string throws never {
    // 1. `implements` / `implemented_by`: explicit, assoc-pinned, bounded blanket, structural Hash, AnyClass, AnyFunction, interface non-self.
    let imp_explicit = reflect.Type.of<User>().implements(reflect.Type.of<Named>())
        && reflect.Type.of<Named>().implemented_by(reflect.Type.of<User>())
        && !reflect.Type.of<int>().implements(reflect.Type.of<Named>());
    let imp_assoc = reflect.Type.of<IntBag>().implements(reflect.Type.of<Container<Item = int, Meta = string>>())
        && !reflect.Type.of<IntBag>().implements(reflect.Type.of<Container<Item = string, Meta = string>>())
        && !reflect.Type.of<IntBag>().implements(reflect.Type.of<Container<Item = int, Meta = int>>());
    let imp_blanket = reflect.Type.of<Box<User>>().implements(reflect.Type.of<Labeled>())
        && !reflect.Type.of<Box<int>>().implements(reflect.Type.of<Labeled>());
    let imp_hash = reflect.Type.of<int>().implements(reflect.Type.of<baml.ops.Equals>())
        && reflect.Type.of<User>().implements(reflect.Type.of<baml.ops.Equals>())
        && reflect.Type.of<CustomEq>().implements(reflect.Type.of<baml.ops.Equals>())
        && reflect.Type.of<IntFn>().implements(reflect.Type.of<baml.ops.Equals>());
    let imp_any = reflect.Type.of<User>().implements(reflect.Type.of<reflect.AnyClass>())
        && !reflect.Type.of<int>().implements(reflect.Type.of<reflect.AnyClass>())
        && reflect.Type.of_value(add).implements(reflect.Type.of<reflect.AnyFunction<Returns = int>>())
        && !reflect.Type.of_value(greet).implements(reflect.Type.of<reflect.AnyFunction<Returns = int>>());
    let imp_iface_self = !reflect.Type.of<Named>().implements(reflect.Type.of<Named>());

    // 2. `to_baml()` & `_validate_renderable()`.
    let baml_user = reflect.Type.of<User>().to_baml() catch (e) {
        reflect.errors.CompilationError => "ERR",
    };
    let baml_ok = baml_user.includes("class User") && baml_user.includes("name string");
    let valid_tree = {
        reflect.Type.of<Tree>()._validate_renderable();
        true
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    let reject_unknown = {
        reflect.Type.of<unknown>()._validate_renderable();
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let reject_iface = {
        reflect.Type.of<Named>()._validate_renderable();
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let reject_null = {
        reflect.Type.of<null>()._validate_renderable();
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };
    let reject_bytes = {
        reflect.Type.of<uint8array>()._validate_renderable();
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };

    // 3. Forged kind-view receiver panics cleanly (catchable as `baml.panics.Panic`).
    let forged_panicked = {
        let cls = match (reflect.Type.of<User>().as_class()) {
            let c: reflect.Class => c,
            null => { return "fail:user_class"; },
        };
        cls._ty = reflect.Type.of<int>();
        let _ = cls.fields();
        false
    } catch (e) {
        baml.panics.Panic => true,
    };

    `${imp_explicit}:${imp_assoc}:${imp_blanket}:${imp_hash}:${imp_any}:${imp_iface_self}|${baml_ok}:${valid_tree}:${reject_unknown}:${reject_iface}:${reject_null}:${reject_bytes}|${forged_panicked}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true:true:true:true|true:true:true:true:true:true|true"
    );
}

/// Loads real BAML test files from `crates/baml_tests/baml_src/<rel>` with
/// their exact relative paths (preserving `ns_*` namespaces), compiles them
/// together with a tiny driver that invokes the standard pure-BAML
/// `testing.registry().run_filtered(...)` runner, links a native executable,
/// and runs it under `BAML_GC_STRESS=1`.
fn run_baml_src_test_suite(suite_name: &str, rel_files: &[&str], excludes: &[&str]) -> String {
    let baml_src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    let excludes_literal: String = excludes
        .iter()
        .map(|pat| format!("{pat:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let driver = format!(
        r#"
function __cranelift_run_tests() -> string {{
    let excludes: string[] = [{excludes_literal}];
    let report = testing.registry().run_filtered([], [], [], excludes, 1, 30000, [], [], "off", 1.0);
    let summary = "passed=" + report.passed.to_string()
        + " failed=" + report.failed.to_string()
        + " total=" + report.total.to_string();
    if (report.total == 0) {{
        throw ("NO TESTS DISCOVERED: " + summary);
    }}
    if (report.failed > 0) {{
        let details = "";
        for (let name in report.failed_names) {{
            details = details + "\nFAILED: " + name;
        }}
        for (let msg in report.messages) {{
            details = details + "\n" + msg;
        }}
        throw (summary + details);
    }}
    summary
}}
"#
    );

    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-baml-suite"));
        for &rel in rel_files {
            let full = baml_src_root.join(rel);
            let content = std::fs::read_to_string(&full)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
            db.file(rel, &content);
        }
        db.file("__cranelift_test_driver.baml", &driver);

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML suite `{suite_name}` should have zero compile diagnostics:\n{errors:#?}"
        );
        serialize_world_and_drop_db(db, app)
    };

    let options = CompileOptions::default();
    let program = decode_and_link(serialized, root_idx, options.opt_level);
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, "__cranelift_run_tests");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("__cranelift_run_tests in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).expect("func_index fits u32"),
        display_name: "__cranelift_run_tests".to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &options,
    )
    .unwrap_or_else(|e| panic!("baml_cranelift::compile failed for `{suite_name}`: {e:?}"));

    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), suite_name, &obj);
    let output = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    #[cfg(unix)]
    let sig_info = {
        use std::os::unix::process::ExitStatusExt;
        output.status.signal()
    };
    #[cfg(not(unix))]
    let sig_info: Option<i32> = None;
    assert!(
        output.status.success(),
        "BAML suite `{suite_name}` failed (exit {:?}, signal {:?}):\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        sig_info,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn e2e_baml_suite_reflect_type_of() {
    let summary = run_baml_src_test_suite(
        "ns_reflect_type_of",
        &["ns_reflect_type_of/reflect_type_of.baml"],
        &[],
    );
    eprintln!("ns_reflect_type_of: {summary}");
}

#[test]
fn e2e_baml_suite_reflect_type_of_generic() {
    let summary = run_baml_src_test_suite(
        "ns_reflect_type_of_generic",
        &["ns_reflect_type_of_generic/reflect_type_of_generic.baml"],
        &[],
    );
    eprintln!("ns_reflect_type_of_generic: {summary}");
}

#[test]
fn e2e_baml_suite_type_kinds() {
    let summary = run_baml_src_test_suite(
        "ns_type_kinds",
        &["ns_type_kinds/type_kinds.baml"],
        // Dynamic reflection tests (`Enum.new`, `Class.new`, `Package.compile`) are deferred.
        &[
            "*runtime_package_*",
            "*enum_rebuilt_from_reflected_rows_keeps_skip*",
            "*nested_views_of_a_runtime_type_keep_its_definitions*",
            "*map_key_type_view_keeps_runtime_definitions*",
        ],
    );
    eprintln!("ns_type_kinds: {summary}");
}

#[test]
fn e2e_baml_suite_reflect_type_method() {
    let summary = run_baml_src_test_suite(
        "ns_reflect_type_method",
        &[
            "ns_reflect_type_method/reflect_type_method.baml",
            "ns_reflect_type_method/ns_models/models.baml",
        ],
        // Dynamic `Class.builder` test is deferred.
        &["*class.Builder.type()*"],
    );
    eprintln!("ns_reflect_type_method: {summary}");
}

#[test]
fn e2e_baml_suite_reflect_instantiate() {
    let summary = run_baml_src_test_suite(
        "ns_reflect_instantiate",
        &["ns_reflect_instantiate/reflect_instantiate.baml"],
        // Dynamic `Class.new` / `Enum.new` tests are deferred.
        &[
            "*instantiate builds a class created at runtime*",
            "*value_of works on an enum created at runtime*",
        ],
    );
    eprintln!("ns_reflect_instantiate: {summary}");
}

#[test]
fn e2e_baml_suite_reflect_shadowing() {
    let summary = run_baml_src_test_suite(
        "ns_reflect_shadowing",
        &["ns_reflect_shadowing/main.baml"],
        &[],
    );
    eprintln!("ns_reflect_shadowing: {summary}");
}

#[test]
fn e2e_baml_suite_tuples_reflection() {
    let summary = run_baml_src_test_suite(
        "ns_tuples_reflection",
        &["ns_tuples/reflection.baml"],
        // Dynamic `Class.new` / `Interface.implementation` tests are deferred.
        &[
            "*tuple_to_baml_spells_nested_runtime_classes*",
            "*witness_*",
            "*non_equivalent_same_name_classes_in_tuple_slots_fail_before_render*",
            "*equivalent_same_name_classes_behind_tuple_fields_still_render*",
            "*open_interface_in_a_tuple_slot_is_rejected*",
        ],
    );
    eprintln!("ns_tuples_reflection: {summary}");
}

#[test]
fn e2e_baml_suite_tuples() {
    let summary = run_baml_src_test_suite(
        "ns_tuples",
        &[
            "ns_tuples/tuples.baml",
            "ns_tuples/patterns.baml",
            "ns_tuples/recursive_aliases.baml",
            "ns_tuples/element_tests.baml",
        ],
        // `baml.sap` is not supported in native builds yet.
        &["*tuple_sap_parse*"],
    );
    eprintln!("ns_tuples: {summary}");
}

#[test]
fn e2e_baml_suite_list_map_spread() {
    let summary = run_baml_src_test_suite(
        "ns_list_map_spread",
        &["ns_list_map_spread/list_map_spread.baml"],
        &[],
    );
    eprintln!("ns_list_map_spread: {summary}");
}

#[test]
fn e2e_baml_suite_optional_chain_once() {
    let summary = run_baml_src_test_suite(
        "ns_optional_chain_once",
        &["ns_optional_chain_once/once.baml"],
        &[],
    );
    eprintln!("ns_optional_chain_once: {summary}");
}

#[test]
fn e2e_baml_suite_match_guard_writes() {
    let summary = run_baml_src_test_suite(
        "ns_match_guard_writes",
        &["ns_match_guard_writes/guard_writes.baml"],
        &[],
    );
    eprintln!("ns_match_guard_writes: {summary}");
}

#[test]
fn e2e_baml_suite_type_reflection() {
    let summary = run_baml_src_test_suite(
        "ns_type_reflection",
        &["ns_type_reflection/type_reflection.baml"],
        // These 4 tests call `ai.internal.get_return_type` (LLM package, not `reflect.*`).
        &["*eq_type_values_*", "*neq_type_values_*"],
    );
    eprintln!("ns_type_reflection: {summary}");
}

#[test]
fn e2e_baml_suite_reflect_call_any_and_signature() {
    let summary = run_baml_src_test_suite(
        "ns_reflect_call_any_phase1",
        &[
            "ns_reflect_call_any_phase1/ns_call_any_absent_optional_fires_callee_default/call_any_absent_optional_fires_callee_default.baml",
            "ns_reflect_call_any_phase1/ns_call_any_accepts_a_value_of_a_literal_type/call_any_accepts_a_value_of_a_literal_type.baml",
            "ns_reflect_call_any_phase1/ns_call_any_accepts_a_variant_of_its_variant_type/call_any_accepts_a_variant_of_its_variant_type.baml",
            "ns_reflect_call_any_phase1/ns_call_any_bound_method_callee/call_any_bound_method_callee.baml",
            "ns_reflect_call_any_phase1/ns_call_any_dispatches_named_args/call_any_dispatches_named_args.baml",
            "ns_reflect_call_any_phase1/ns_call_any_heterogeneous_tool_map_dispatch/call_any_heterogeneous_tool_map_dispatch.baml",
            "ns_reflect_call_any_phase1/ns_call_any_inferred_and_explicit_class_returns_match/call_any_inferred_and_explicit_class_returns_match.baml",
            "ns_reflect_call_any_phase1/ns_call_any_inferred_and_explicit_list_returns_match/call_any_inferred_and_explicit_list_returns_match.baml",
            "ns_reflect_call_any_phase1/ns_call_any_inferred_and_explicit_map_returns_match/call_any_inferred_and_explicit_map_returns_match.baml",
            "ns_reflect_call_any_phase1/ns_call_any_inferred_and_explicit_throws_match/call_any_inferred_and_explicit_throws_match.baml",
            "ns_reflect_call_any_phase1/ns_call_any_infers_pins_from_function_value/call_any_infers_pins_from_function_value.baml",
            "ns_reflect_call_any_phase1/ns_call_any_invalid_argument_error_carries_types/call_any_invalid_argument_error_carries_types.baml",
            "ns_reflect_call_any_phase1/ns_call_any_lambda_callee/call_any_lambda_callee.baml",
            "ns_reflect_call_any_phase1/ns_call_any_propagates_callee_typed_throw/call_any_propagates_callee_typed_throw.baml",
            "ns_reflect_call_any_phase1/ns_call_any_rejects_missing_key_and_type_mismatches/call_any_rejects_missing_key_and_type_mismatches.baml",
            "ns_reflect_call_any_phase1/ns_call_any_still_invokes_a_non_generic_companion/call_any_still_invokes_a_non_generic_companion.baml",
            "ns_reflect_call_any_phase1/ns_call_any_widens_int_for_float_param/call_any_widens_int_for_float_param.baml",
            "ns_reflect_call_any_phase1/ns_get_function_refuses_an_unspecialized_generic_companion/get_function_refuses_an_unspecialized_generic_companion.baml",
            "ns_reflect_call_any_phase1/ns_get_function_refuses_an_unspecialized_generic_through_any_function/get_function_refuses_an_unspecialized_generic_through_any_function.baml",
            "ns_reflect_call_any_phase1/ns_get_function_still_extracts_a_non_generic_companion/get_function_still_extracts_a_non_generic_companion.baml",
            "ns_reflect_call_any_phase1/ns_instantiated_generic_function_reflects_precisely_and_dispatches/instantiated_generic_function_reflects_precisely_and_dispatches.baml",
            "ns_reflect_call_any_phase1/ns_json_rejects_unknown_uint8array_call_any_results/json_rejects_unknown_uint8array_call_any_results.baml",
            "ns_reflect_call_any_phase1/ns_json_serializes_unknown_call_any_results_by_runtime_value/json_serializes_unknown_call_any_results_by_runtime_value.baml",
            "ns_reflect_call_any_phase1/ns_pinned_any_function_specializes_a_generic_value/pinned_any_function_specializes_a_generic_value.baml",
            "ns_reflect_call_any_phase1/ns_pinned_call_any_runs_the_inferred_instantiation/pinned_call_any_runs_the_inferred_instantiation.baml",
            "ns_reflect_call_any_phase1/ns_signature_bound_method_drops_receiver/signature_bound_method_drops_receiver.baml",
            "ns_reflect_call_any_phase1/ns_signature_object_literal_construction/signature_object_literal_construction.baml",
            "ns_reflect_call_any_phase1/ns_signature_reports_types_and_param_split/signature_reports_types_and_param_split.baml",
        ],
        // These 2 tests invoke `@render_prompt` (LLM `ai` package prompt renderer, not `reflect.*`).
        &[
            "*call_any_still_invokes_a_non_generic_companion*",
            "*get_function_still_extracts_a_non_generic_companion*",
        ],
    );
    eprintln!("ns_reflect_call_any_phase1: {summary}");
}

#[test]
fn e2e_reflect_package_and_async_call_any() {
    let src = r#"
class Item {
    label: string,
    count: int,
}

enum Priority {
    Low,
    High,
}

interface Named {
    function name(self) -> string throws never;
}

const APP_VERSION: string = "1.2.3";
const APP_COUNT: int = 42;

function async_compute(base: int, bonus: int = 5) -> int throws never {
    let a = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        base * 2
    };
    let b = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        bonus + 1
    };
    await a + await b
}

class AsyncErr {
    code: int,
}

function async_fail(code: int) -> int throws AsyncErr {
    let f = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        code + 10
    };
    let c = await f;
    throw AsyncErr { code: c }
}

type AnyIntNever = reflect.AnyFunction<Returns = int, Throws = never>;

function main_test() -> string {
    let cur = reflect.Package.current();
    let rt = reflect.Package.root();

    // 1. Package lookups & enumerations.
    let cls_ok = cur.find_class("Item") != null
        && rt.find_class("root.Item") != null
        && cur.find_class("NoSuchClass") == null
        && cur.classes().has("root.Item");
    let enum_ok = cur.find_enum("Priority") != null
        && cur.find_enum("NoSuchEnum") == null
        && cur.enums().has("root.Priority");
    let iface_ok = cur.find_interface("Named") != null
        && cur.find_interface("NoSuchInterface") == null
        && cur.interfaces().has("root.Named");
    let diag_ok = cur.diagnostics().length() == 0;

    // 2. Globals: globals(), get_global<T>, find_global<T>, NotFound & TypeMismatch.
    let globals_map = cur.globals();
    let glob_ok = globals_map.has("root.APP_VERSION")
        && cur.find_global<string>("APP_VERSION") == "1.2.3"
        && cur.find_global<int>("root.APP_COUNT") == 42
        && cur.find_global<int>("MISSING_GLOBAL") == null;
    let glob_not_found = {
        let _ = cur.get_global<int>("MISSING_GLOBAL");
        false
    } catch (e) {
        reflect.errors.NotFound => true,
        reflect.errors.TypeMismatch => false,
    };
    let glob_mismatch = {
        let _ = cur.get_global<int>("APP_VERSION");
        false
    } catch (e) {
        reflect.errors.TypeMismatch => true,
        reflect.errors.NotFound => false,
    };

    // 3. Package.find_function<F> & scheduler-safe async reflect.call_any (spawn + sleep + await + GC).
    let fn_val = cur.find_function<AnyIntNever>("async_compute") catch (e) {
        reflect.errors.CompilationError => null,
    };
    let async_val = match (fn_val) {
        null => -1,
        let f => reflect.call_any<int, never>(f, { "base": 10 }) catch (e) {
            reflect.InvalidArgumentError => -2,
            reflect.errors.CompilationError => -3,
        },
    };
    // 10*2 + (5+1) = 26 (also exercises default optional `bonus = 5`!)
    let async_override = match (fn_val) {
        null => -1,
        let f => reflect.call_any<int, never>(f, { "base": 10, "bonus": 10 }) catch (e) {
            reflect.InvalidArgumentError => -2,
            reflect.errors.CompilationError => -3,
        },
    };
    // 10*2 + (10+1) = 31

    // 4. Async typed throw unwinding through reflect.call_any (ZERO Rust frames on BexTaskStack).
    let fail_code = reflect.call_any<int, AsyncErr>(async_fail, { "code": 7 }) catch (e) {
        AsyncErr { code } => code,
        reflect.InvalidArgumentError => -1,
        reflect.errors.CompilationError => -2,
    };
    // 7 + 10 = 17

    `${cls_ok}:${enum_ok}:${iface_ok}:${diag_ok}|${glob_ok}:${glob_not_found}:${glob_mismatch}|${async_val}:${async_override}:${fail_code}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "true:true:true:true|true:true:true|26:31:17");
}

// ============================================================================
// Broad Type-System & Reflection Native AOT Suites (via `testing.registry()`)
// ============================================================================

#[test]
fn e2e_baml_typesys_class_type_args_at_runtime() {
    let summary = run_baml_src_test_suite(
        "ns_class_type_args_at_runtime",
        &["ns_class_type_args_at_runtime/class_type_args_at_runtime.baml"],
        &[],
    );
    eprintln!("ns_class_type_args_at_runtime: {summary}");
}

#[test]
fn e2e_baml_typesys_generic_match_rigid() {
    let summary = run_baml_src_test_suite(
        "ns_generic_match_rigid",
        &["ns_generic_match_rigid/generic_match_rigid.baml"],
        &[],
    );
    eprintln!("ns_generic_match_rigid: {summary}");
}

#[test]
fn e2e_baml_typesys_generic_match_subtype() {
    let summary = run_baml_src_test_suite(
        "ns_generic_match_subtype",
        &["ns_generic_match_subtype/generic_match_subtype.baml"],
        &[],
    );
    eprintln!("ns_generic_match_subtype: {summary}");
}

#[test]
fn e2e_baml_typesys_generic_match_typevar() {
    let summary = run_baml_src_test_suite(
        "ns_generic_match_typevar",
        &["ns_generic_match_typevar/generic_match_typevar.baml"],
        &[],
    );
    eprintln!("ns_generic_match_typevar: {summary}");
}

#[test]
fn e2e_baml_typesys_literal_pattern_membership() {
    let summary = run_baml_src_test_suite(
        "ns_literal_pattern_membership",
        &["ns_literal_pattern_membership/literal_pattern_membership.baml"],
        &[],
    );
    eprintln!("ns_literal_pattern_membership: {summary}");
}

#[test]
fn e2e_baml_typesys_match_container_types() {
    let summary = run_baml_src_test_suite(
        "ns_match_container_types",
        &["ns_match_container_types/match_container_types.baml"],
        &[],
    );
    eprintln!("ns_match_container_types: {summary}");
}

#[test]
fn e2e_baml_typesys_match_enum_types() {
    let summary = run_baml_src_test_suite(
        "ns_match_enum_types",
        &["ns_match_enum_types/match_enum_types.baml"],
        &[],
    );
    eprintln!("ns_match_enum_types: {summary}");
}

#[test]
fn e2e_baml_typesys_match_types() {
    let summary =
        run_baml_src_test_suite("ns_match_types", &["ns_match_types/match_types.baml"], &[]);
    eprintln!("ns_match_types: {summary}");
}

#[test]
fn e2e_baml_typesys_match_union_typevar() {
    let summary = run_baml_src_test_suite(
        "ns_match_union_typevar",
        &["ns_match_union_typevar/match_union_typevar.baml"],
        &[],
    );
    eprintln!("ns_match_union_typevar: {summary}");
}

#[test]
fn e2e_baml_typesys_recursive_alias_membership() {
    let summary = run_baml_src_test_suite(
        "ns_recursive_alias_membership",
        &["ns_recursive_alias_membership/recursive_alias_membership.baml"],
        &[],
    );
    eprintln!("ns_recursive_alias_membership: {summary}");
}

#[test]
fn e2e_baml_typesys_scoped_type_bindings() {
    let summary = run_baml_src_test_suite(
        "ns_scoped_type_bindings",
        &[
            "ns_scoped_type_bindings/ns_unreflect_call/unreflect_call.baml",
            "ns_scoped_type_bindings/ns_unreflect_word/unreflect_word.baml",
            "ns_scoped_type_bindings/scoped_type_bindings.baml",
        ],
        // Dynamic `reflect.Class._new` test is deferred.
        &["*an agent spec takes a scoped runtime type*"],
    );
    eprintln!("ns_scoped_type_bindings: {summary}");
}

#[test]
fn e2e_baml_typesys_type_value_narrowing() {
    let summary = run_baml_src_test_suite(
        "ns_type_value_narrowing",
        &["ns_type_value_narrowing/type_value_narrowing.baml"],
        &[],
    );
    eprintln!("ns_type_value_narrowing: {summary}");
}

#[test]
fn e2e_baml_typesys_unit_type() {
    let summary = run_baml_src_test_suite(
        "ns_unit_type",
        &["ns_unit_type/unit_type.baml"],
        // 1 dynamic `Package.compile` test (deferred) + 2 explicit `r.cleanup(); r.cleanup()`
        // tests tracking pre-existing AOT `baml.Cleanup` idempotency bug (runs 3x under GC stress).
        &[
            "*a compiled package's tests are members of their declared type*",
            "*cleanup declared with a null return is the finalizer and runs once*",
            "*cleanup declared with an alias of the unit type is the finalizer too*",
        ],
    );
    eprintln!("ns_unit_type: {summary}");
}

#[test]
fn e2e_baml_typesys_function_union_members() {
    let summary = run_baml_src_test_suite(
        "ns_function_union_members",
        &["ns_function_union_members/function_union_members.baml"],
        &[],
    );
    eprintln!("ns_function_union_members: {summary}");
}

#[test]
fn e2e_baml_typesys_future_types() {
    let summary = run_baml_src_test_suite(
        "ns_future_types",
        &["ns_future_types/future_types.baml"],
        &[],
    );
    eprintln!("ns_future_types: {summary}");
}

#[test]
fn e2e_baml_typesys_interfaces_associated_types() {
    let summary = run_baml_src_test_suite(
        "ns_interfaces_associated_types",
        &["ns_interfaces_associated_types/interfaces_associated_types.baml"],
        &[],
    );
    eprintln!("ns_interfaces_associated_types: {summary}");
}

#[test]
fn e2e_baml_typesys_interfaces_class_generics() {
    let summary = run_baml_src_test_suite(
        "ns_interfaces_class_generics",
        &["ns_interfaces_class_generics/interfaces_class_generics.baml"],
        &[],
    );
    eprintln!("ns_interfaces_class_generics: {summary}");
}

#[test]
fn e2e_baml_typesys_bound_method_assignment() {
    let summary = run_baml_src_test_suite(
        "ns_bound_method_assignment",
        &["ns_bound_method_assignment/main.baml"],
        &[],
    );
    eprintln!("ns_bound_method_assignment: {summary}");
}

#[test]
fn e2e_baml_typesys_generic_function_values() {
    let summary = run_baml_src_test_suite(
        "ns_generic_function_values",
        &["ns_generic_function_values/generic_function_values.baml"],
        &[],
    );
    eprintln!("ns_generic_function_values: {summary}");
}

#[test]
fn e2e_baml_typesys_let_type_bounds() {
    let summary = run_baml_src_test_suite(
        "ns_let_type_bounds",
        &["ns_let_type_bounds/let_type_bounds.baml"],
        &[
            // Dynamic `reflect.Class.new` (deferred Step 4)
            "a runtime class extracts through a bounded generic function",
        ],
    );
    eprintln!("ns_let_type_bounds: {summary}");
}

#[test]
fn e2e_baml_typesys_kind_views_as_types() {
    let summary = run_baml_src_test_suite(
        "ns_kind_views_as_types",
        &[
            "ns_kind_views_as_types/implements_any_type.baml",
            "ns_kind_views_as_types/kind_views_as_types.baml",
            "ns_kind_views_as_types/user_type_views.baml",
        ],
        &[
            // Dynamic `reflect.Class.new` / `reflect.Enum.new` / `reflect.Class.builder` / `reflect.Package.compile` (deferred Step 4)
            "a class kind and an array of it are field types",
            "a builder field and a pending union take kinds",
            "class and enum kinds are named like their type",
            "a class field takes a user view",
            "extends takes a user view for a field",
            "a builder field and a pending union take user views",
            "with_types mounts a user view",
            "a user view of int behaves like reflect.Type.of<int>()",
        ],
    );
    eprintln!("ns_kind_views_as_types: {summary}");
}

// ============================================================================
// Newly Implemented MIR Rvalues: Bound Methods, Virtual Bound Methods,
// Generic Function Specialization, and Runtime `let type T extends I` Bounds
// ============================================================================

#[test]
fn e2e_mir_make_bound_method_and_specialize_callable() {
    let src = r#"
class Box<T> {
    v: T,
    function get(self) -> T throws never { self.v }
    function pair<U>(self, u: U) -> string throws never {
        `${reflect.Type.of<T>().to_string()}:${self.v.to_string()}:${reflect.Type.of<U>().to_string()}:${u.to_string()}`
    }
}

class Echo {
    function id<T>(self, x: T) -> T throws never { x }
}

interface Area {
    function area(self) -> int throws never;
    function scale<T>(self, factor: int, tag: T) -> string throws never {
        `${self.area() * factor}:${reflect.Type.of<T>().to_string()}:${tag.to_string()}`
    }
}

class Sq {
    s: int,
    implements Area {
        function area(self) -> int throws never { self.s * self.s }
    }
}

interface Marker {
    function tag(self) -> string throws never;
}

class Marked {
    label: string,
    implements Marker {
        function tag(self) -> string throws never { self.label }
    }
}

function check_bound(t: reflect.Type) -> bool throws never {
    let type T extends Marker = t else {
        return false;
    };
    let _ = reflect.Type.of<T>();
    true
}

type IntGetter = () -> int throws never;
type IntId = (x: int) -> int throws never;
type StrPair = (u: string) -> string throws never;

function main_test() -> string {
    // 1. Generic receiver bound method (`BoundFrame::Receiver`).
    let b = Box<int> { v: 7 };
    let m_get = b.get;
    let r1 = m_get();
    let r1_ty = reflect.Type.of_value(m_get) == reflect.Type.of<IntGetter>();
    let r1_call = reflect.call_any<int, never>(m_get, {});

    // 2. Generic method on non-generic receiver (`MakeBoundMethod` + `MakeGenericFunctionFromValue`).
    let e = Echo {};
    let m_id: IntId = e.id<int>;
    let r2 = m_id(9);
    let r2_ty = reflect.Type.of_value(m_id) == reflect.Type.of<IntId>();
    let r2_call = reflect.call_any<int, never>(m_id, { "x": 11 });

    // 3. Generic method on generic receiver (receiver `T=int` + method `U=string`).
    let m_pair: StrPair = b.pair<string>;
    let r3 = m_pair("hi");
    let r3_sig = reflect.signature(m_pair).returns == reflect.Type.of<string>();

    // 4. Virtual bound method on interface existential (regular + generic default method).
    let a: Area = Sq { s: 4 };
    let m_area = a.area;
    let r4 = m_area();
    let m_scale: (factor: int, tag: bool) -> string throws never = a.scale<bool>;
    let r4_scale = m_scale(3, true);

    // 5. `Rvalue::SatisfiesBound`.
    let r5_miss = check_bound(int.type());
    let r5_hit = check_bound(Marked.type());

    `${r1}:${r1_ty}:${r1_call}|${r2}:${r2_ty}:${r2_call}|${r3}:${r3_sig}|${r4}:${r4_scale}|${r5_miss}:${r5_hit}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "7:true:7|9:true:11|int:7:string:hi:true|16:48:bool:true|false:true"
    );
}

// ============================================================================
// Adversarial Reflection Edge Cases & Multi-Package `current()` vs `root()`
// ============================================================================

#[test]
fn e2e_reflect_adversarial_edge_cases() {
    let src = r#"
class Box<T> {
    value: T,
}

interface Labeled {
    function label(self) -> string throws never;
}

class User {
    name: string,
    secret: string @skip,
    implements Labeled {
        function label(self) -> string throws never { self.name }
    }
}

implement<T extends Labeled> Labeled for Box<T> {
    function label(self) -> string throws never { "box:" + self.value.label() }
}

enum Status {
    Active,
    Hidden @skip,
}

type MutA = int | MutB[]
type MutB = string | MutA[]
type MutA2 = int | MutB2[]
type MutB2 = string | MutA2[]

class CycleNode {
    id: int,
    next: CycleNode?,
}

// 1. Closure capturing outer generic type parameter `T`.
function make_boxer<T>(x: T) -> () -> Box<T> throws never {
    () -> { Box<T> { value: x } }
}

// 2. Optional/default + nullable + float widening in `reflect.call_any`.
function opt_nullable(a: int, b: int? = 5) -> int throws never {
    match (b) {
        null => -100,
        let n: int => a + n,
    }
}

function takes_float(x: float) -> float throws never {
    x + 0.5
}

// 3. Function contravariance/covariance for `Package.find_function<F>`.
function accepts_int_or_str(x: int | string) -> int throws never {
    match (x) {
        let n: int => n,
        let s: string => s.length(),
    }
}

type NarrowArgWideRet = (x: int) -> int | string throws never;
type IncompatibleArg = (x: bool) -> int throws never;
type IntBoxerFn = () -> Box<int> throws never;
type StrBoxerFn = () -> Box<string> throws never;

function main_test() -> string {
    // --- A. Closures capturing outer generic `T` ---
    let boxer = make_boxer<int>(42);
    let clo_ty_ok = reflect.Type.of_value(boxer) == reflect.Type.of<IntBoxerFn>()
        && reflect.Type.of_value(boxer) != reflect.Type.of<StrBoxerFn>();
    let clo_sig = reflect.signature(boxer);
    let clo_sig_ok = clo_sig.name == null
        && clo_sig.args.length() == 0
        && clo_sig.returns == reflect.Type.of<Box<int>>()
        && clo_sig.errors == reflect.Type.of<never>();
    let clo_called = reflect.call_any<Box<int>, never>(boxer, {}) catch (e) {
        reflect.InvalidArgumentError => Box<int> { value: -1 },
        reflect.errors.CompilationError => Box<int> { value: -2 },
    };
    let clo_call_ok = clo_called.value == 42;

    // --- B. Mutually recursive type aliases ---
    let mutrec_eq = reflect.Type.of<MutA>() == reflect.Type.of<MutA2>()
        && reflect.Type.of<MutB>() == reflect.Type.of<MutB2>()
        && reflect.Type.of<MutA>() != reflect.Type.of<MutB>();
    let mutrec_baml_ok = {
        let _ = reflect.Type.of<MutA>().to_baml();
        true
    } catch (e) {
        reflect.errors.CompilationError => false,
    };

    // --- C. Cyclic runtime object graph ---
    let n1 = CycleNode { id: 1, next: null };
    n1.next = n1;
    let cyc_ty_ok = reflect.Type.of_value(n1) == reflect.Type.of<CycleNode>();
    let cyc_any: reflect.AnyClass = n1;
    let cyc_fields_ok = cyc_any.list_fields().length() == 2;

    // --- D. `call_any` edge cases: lossless vs lossy int->float, explicit null vs omitted default ---
    let opt_default_ok = reflect.call_any<int, never>(opt_nullable, { "a": 10 }) == 15;
    let opt_explicit_null_ok = reflect.call_any<int, never>(opt_nullable, { "a": 10, "b": null }) == -100;
    let opt_override_ok = reflect.call_any<int, never>(opt_nullable, { "a": 10, "b": 7 }) == 17;
    // 2^53 = 9007199254740992 is lossless in f64; 2^53 + 1 = 9007199254740993 is NOT lossless!
    let float_lossless_ok = reflect.call_any<float, never>(takes_float, { "x": 9007199254740992 }) == 9007199254740992.0;
    let float_lossy_rejected = {
        let _ = reflect.call_any<float, never>(takes_float, { "x": 9007199254740993 });
        false
    } catch (e) {
        reflect.InvalidArgumentError => true,
        reflect.errors.CompilationError => false,
    };

    // --- E. `@skip` fields/variants: visible in reflection with `meta.skip == true`, omitted from `to_baml()` ---
    let user_cls = reflect.Type.of<User>().as_class() ?? throw "user";
    let user_fields = user_cls.fields();
    let skip_field_ok = user_fields.length() == 2
        && !user_fields[0].meta.skip
        && user_fields[1].name == "secret"
        && user_fields[1].meta.skip;
    let user_baml = reflect.Type.of<User>().to_baml();
    let skip_baml_ok = user_baml.includes("name string") && !user_baml.includes("secret");

    let status_en = reflect.Type.of<Status>().as_enum() ?? throw "status";
    let status_vals = status_en.values();
    let skip_enum_ok = status_vals.length() == 2
        && !status_vals[0].meta.skip
        && status_vals[1].name == "Hidden"
        && status_vals[1].meta.skip;
    let status_baml = reflect.Type.of<Status>().to_baml();
    let skip_enum_baml_ok = status_baml.includes("Active") && !status_baml.includes("Hidden");

    // --- F. Special types (`never`, `unknown`, `null`, `uint8array`, `bigint`, `reflect.Type`, `Duration`) ---
    let special_kinds_ok = reflect.Type.of<never>().as_primitive() != null
        && reflect.Type.of<unknown>().as_primitive() != null
        && reflect.Type.of<null>().as_primitive() != null
        && reflect.Type.of<uint8array>().as_primitive() != null
        && reflect.Type.of<bigint>().as_primitive() != null
        && reflect.Type.of<reflect.Type>().as_primitive() != null
        && reflect.Type.of<baml.time.Duration>().as_class() != null;
    let rust_cls_instantiate_rejected = {
        let _ = reflect.Class.instantiate<baml.time.Duration>({});
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    // --- G. Transitive blanket `implements` + non-concrete union/never/unknown/null ---
    let trans_blanket_ok = reflect.Type.of<Box<Box<User>>>().implements(reflect.Type.of<Labeled>())
        && !reflect.Type.of<Box<Box<int>>>().implements(reflect.Type.of<Labeled>())
        && !reflect.Type.of<unknown>().implements(reflect.Type.of<Labeled>())
        && !reflect.Type.of<int | string>().implements(reflect.Type.of<Labeled>());

    // --- H. Function contravariance/covariance in `Package.find_function<F>` ---
    let pkg = reflect.Package.current();
    let fn_contra_ok = (pkg.find_function<NarrowArgWideRet>("accepts_int_or_str") catch (e) {
        reflect.errors.CompilationError => null,
    }) != null;
    let fn_incompat_rejected = {
        let _ = pkg.find_function<IncompatibleArg>("accepts_int_or_str");
        false
    } catch (e) {
        reflect.errors.CompilationError => true,
    };

    // --- I. Container constructors & empty/1-tuple edge cases ---
    let tup0 = reflect.Tuple.new([]);
    let tup1 = reflect.Tuple.new([int.type()]);
    let dup_union = reflect.Union.new([int.type(), int.type(), string.type()]);
    let ctors_ok = tup0.element_types().length() == 0
        && tup1.element_types().length() == 1
        && dup_union.as_type() == reflect.Type.of<int | string>();

    `${clo_ty_ok}:${clo_sig_ok}:${clo_call_ok}|${mutrec_eq}:${mutrec_baml_ok}|${cyc_ty_ok}:${cyc_fields_ok}|${opt_default_ok}:${opt_explicit_null_ok}:${opt_override_ok}:${float_lossless_ok}:${float_lossy_rejected}|${skip_field_ok}:${skip_baml_ok}:${skip_enum_ok}:${skip_enum_baml_ok}|${special_kinds_ok}:${rust_cls_instantiate_rejected}|${trans_blanket_ok}|${fn_contra_ok}:${fn_incompat_rejected}|${ctors_ok}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true|true:true|true:true|true:true:true:true:true|true:true:true:true|true:true|true|true:true|true"
    );
}

#[test]
fn e2e_reflect_multi_package_current_vs_root() {
    let dep_src = r#"
class DepItem {
    tag: string,
}

const DEP_CONST: int = 99;

function dep_current_pkg() -> reflect.Package throws never {
    reflect.Package.current()
}

function dep_root_pkg() -> reflect.Package throws never {
    reflect.Package.root()
}
"#;
    let app_src = r#"
class AppItem {
    id: int,
}

const APP_CONST: int = 7;

function main_test() -> string {
    let app_cur = reflect.Package.current();
    let app_root = reflect.Package.root();
    let dep_cur = dep.dep_current_pkg();
    let dep_root = dep.dep_root_pkg();

    let app_sees_app = app_cur.find_class("AppItem") != null
        && app_cur.find_class("DepItem") == null
        && app_root.find_class("AppItem") != null;
    let dep_sees_dep = dep_cur.find_class("DepItem") != null
        && dep_cur.find_class("AppItem") == null
        && dep_cur.find_global<int>("DEP_CONST") == 99;
    let dep_root_sees_app = dep_root.find_class("AppItem") != null
        && dep_root.find_class("DepItem") == null
        && dep_root.find_global<int>("APP_CONST") == 7;
    let cross_ty_ok = reflect.Type.of<dep.DepItem>() == (dep_cur.find_class("DepItem") ?? throw "dep").as_type();

    `${app_sees_app}:${dep_sees_dep}:${dep_root_sees_app}:${cross_ty_ok}`
}
"#;
    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-reflect-multipkg-app"));
        let dep = db
            .add_source_root(
                SourceRootSpec::new("<builtin>/cl_reflect_dep", SourceRootKind::Dependency)
                    .named(Name::new("dep")),
            )
            .expect("add dep");
        db.add_dependency(
            app,
            Dependency {
                name: Name::new("dep"),
                root: dep,
            },
        )
        .expect("app -> dep");
        db.file("<builtin>/cl_reflect_dep/dep.baml", dep_src);
        db.file("main.baml", app_src);

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "multi-package reflect fixture should have zero diagnostics:\n{errors:#?}"
        );
        serialize_world_and_drop_db(db, app)
    };

    let options = CompileOptions::default();
    let program = decode_and_link(serialized, root_idx, options.opt_level);
    let roots = CompileRoots::root_package(&program);
    let target_fid = find_root_func(&program, "main_test");
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("main_test in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).expect("func_index fits u32"),
        display_name: "main_test".to_string(),
    };
    let obj = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &options,
    )
    .expect("compile multi-package reflect test");
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = link_executable(tmp.path(), "reflect_multipkg", &obj);
    let output = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        output.status.success(),
        "reflect_multipkg failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "true:true:true:true"
    );
}

// ============================================================================
// Additional Static Type-System Suites (Aliases, Intersections, Inferred Generics)
// ============================================================================

#[test]
fn e2e_baml_typesys_alias_bounds() {
    let summary = run_baml_src_test_suite(
        "ns_alias_bounds",
        &["ns_alias_bounds/alias_bounds.baml"],
        &[],
    );
    eprintln!("ns_alias_bounds: {summary}");
}

#[test]
fn e2e_baml_typesys_intersection_bounds() {
    let summary = run_baml_src_test_suite(
        "ns_intersection_bounds",
        &["ns_intersection_bounds/intersection_bounds.baml"],
        &[],
    );
    eprintln!("ns_intersection_bounds: {summary}");
}

#[test]
fn e2e_baml_typesys_inferred_generic_type_args() {
    let summary = run_baml_src_test_suite(
        "ns_inferred_generic_type_args",
        &["ns_inferred_generic_type_args/inferred_generic_type_args.baml"],
        &[],
    );
    eprintln!("ns_inferred_generic_type_args: {summary}");
}

#[test]
fn e2e_baml_typesys_optional_chain_type_args() {
    let summary = run_baml_src_test_suite(
        "ns_optional_chain_type_args",
        &["ns_optional_chain_type_args/optional_chain_type_args.baml"],
        &[],
    );
    eprintln!("ns_optional_chain_type_args: {summary}");
}

// ============================================================================
// Deep Second-Wave Reflection Edge-Case E2E Suites
// ============================================================================

#[test]
fn e2e_reflect_forged_receivers_all_kinds() {
    let src = r#"
class C { x: int }
enum E { A }
interface I { function f(self) -> int throws never; }
type FnT = (x: int) -> int throws never;

function main_test() -> string {
    let bad_ty = int.type();
    let bad_cls_ty = C.type();

    let c = C.type().as_class() ?? throw "c";
    c._ty = bad_ty;
    let c_panics = { let _ = c.fields(); false } catch (e) { baml.panics.Panic => true };
    let c_name_panics = { let _ = c.name(); false } catch (e) { baml.panics.Panic => true };

    let en = E.type().as_enum() ?? throw "e";
    en._ty = bad_ty;
    let e_panics = { let _ = en.values(); false } catch (e) { baml.panics.Panic => true };

    let u = reflect.Type.of<int | string>().as_union() ?? throw "u";
    u._ty = bad_ty;
    let u_panics = { let _ = u.member_types(); false } catch (e) { baml.panics.Panic => true };

    let l = reflect.Type.of<"hi">().as_literal() ?? throw "l";
    l._ty = bad_ty;
    let l_panics = { let _ = l.value(); false } catch (e) { baml.panics.Panic => true };

    let a = reflect.Type.of<int[]>().as_array() ?? throw "a";
    a._ty = bad_ty;
    let a_panics = { let _ = a.element_type(); false } catch (e) { baml.panics.Panic => true };

    let m = reflect.Type.of<map<string, int>>().as_map() ?? throw "m";
    m._ty = bad_ty;
    let m_panics = { let _ = m.key_type(); false } catch (e) { baml.panics.Panic => true };

    let i = reflect.Type.of<I>().as_interface() ?? throw "i";
    i._ty = bad_ty;
    let i_panics = { let _ = i.as_type(); false } catch (e) { baml.panics.Panic => true };

    let p = int.type().as_primitive() ?? throw "p";
    p._ty = bad_cls_ty;
    let p_panics = { let _ = p.as_type(); false } catch (e) { baml.panics.Panic => true };

    let f = reflect.Type.of<FnT>().as_function() ?? throw "f";
    f._ty = bad_ty;
    let f_panics = { let _ = f.return_type(); false } catch (e) { baml.panics.Panic => true };

    let t = reflect.Type.of<(int, string)>().as_tuple() ?? throw "t";
    t._ty = bad_ty;
    let t_panics = { let _ = t.element_types(); false } catch (e) { baml.panics.Panic => true };

    let pkg_panics = { let _ = reflect.Package { _inner: 123 }.find_class("C"); false } catch (e) { baml.panics.Panic => true };
    let pkg_list_panics = { let _ = reflect.Package { _inner: "bogus" }.classes(); false } catch (e) { baml.panics.Panic => true };

    `${c_panics}:${c_name_panics}:${e_panics}:${u_panics}:${l_panics}:${a_panics}:${m_panics}:${i_panics}:${p_panics}:${f_panics}:${t_panics}:${pkg_panics}:${pkg_list_panics}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true:true:true:true:true:true:true:true:true:true:true"
    );
}

#[test]
fn e2e_reflect_anyclass_field_and_metadata_deep() {
    let src = r#"
/// Point docs
class Point {
    /// X coord
    x: int @alias("x_coord") @description("horizontal"),
    y: string?,

    @@alias("point_alias")
    @@description("2D point")
}

/// Color docs
enum Color {
    /// Red doc
    Red @alias("r") @description("crimson"),
    Blue,

    @@alias("color_alias")
    @@description("palette")
}

class Box<T> {
    value: T,
}

interface Tagged requires reflect.AnyClass {
    function tag(self) -> string throws never;
}

implements Tagged for Point {
    function tag(self) -> string throws never { `pt:${self.x}` }
}

interface Wrapped {
    function wrapped(self) -> string throws never;
}

implements<T extends reflect.AnyClass> Wrapped for Box<T> {
    function wrapped(self) -> string throws never { `wrapped:${self.value.name()}` }
}

class ShadowFields {
    name: string,
    type: int,
    attributes: string,
}

type Callback = (value: int) -> string throws never;

function narrows_anyclass(v: unknown) -> bool throws never {
    let c: reflect.AnyClass = v else { return false; };
    c.type() == reflect.Type.of_value(v)
}

function main_test() -> string {
    // 1. AnyClass narrowing: classes + all 10 kind views narrow; primitives/enums/containers do not.
    let pt = Point { x: 7, y: "ok" };
    let narrow_ok = narrows_anyclass(pt)
        && narrows_anyclass(Point.type().as_class() ?? throw "c")
        && narrows_anyclass(Color.type().as_enum() ?? throw "e")
        && narrows_anyclass(reflect.Type.of<int | string>().as_union() ?? throw "u")
        && narrows_anyclass(reflect.Type.of<"lit">().as_literal() ?? throw "l")
        && narrows_anyclass(reflect.Type.of<int[]>().as_array() ?? throw "a")
        && narrows_anyclass(reflect.Type.of<map<string, int>>().as_map() ?? throw "m")
        && narrows_anyclass(reflect.Type.of<Tagged>().as_interface() ?? throw "i")
        && narrows_anyclass(int.type().as_primitive() ?? throw "p")
        && narrows_anyclass(reflect.Type.of<Callback>().as_function() ?? throw "f")
        && narrows_anyclass(reflect.Type.of<(int, string)>().as_tuple() ?? throw "t")
        && !narrows_anyclass(1)
        && !narrows_anyclass("s")
        && !narrows_anyclass(Color.Red)
        && !narrows_anyclass([1, 2])
        && !narrows_anyclass({ "a": 1 });

    // 2. `requires reflect.AnyClass` and blanket `implements<T extends reflect.AnyClass>`.
    let boxed = Box<Point> { value: pt };
    let req_blanket_ok = pt.tag() == "pt:7"
        && boxed.wrapped() == "wrapped:Point"
        && Point.type().implements(reflect.Type.of<Tagged>())
        && Box<Point>.type().implements(reflect.Type.of<Wrapped>())
        && !reflect.Type.of<Box<int>>().implements(reflect.Type.of<Wrapped>());

    // 3. Concrete member precedence over AnyClass methods until explicitly narrowed.
    let sf = ShadowFields { name: "fn", type: 42, attributes: "fa" };
    let sf_any: reflect.AnyClass = sf else { throw "sf"; };
    let shadow_ok = sf.name == "fn"
        && sf.type == 42
        && sf.attributes == "fa"
        && sf_any.name() == "ShadowFields"
        && sf_any.get<string>("name") == "fn"
        && sf_any.get<int>("type") == 42;

    // 4. `AnyClass` field inspection: `get`, `find`, `get_field`, `find_field`, `has_field`, `Field.value<T>()`.
    let pt_any: reflect.AnyClass = pt else { throw "pt"; };
    let f_x = pt_any.find_field("x") ?? throw "x";
    let type_side_f = (Point.type().as_class() ?? throw "pt_cls").fields()[0];
    let get_miss_ok = { let _ = pt_any.get<int>("nope"); false } catch (e) {
        reflect.errors.NotFound => true,
        reflect.errors.TypeMismatch => false,
    };
    let get_mismatch_ok = { let _ = pt_any.get<string>("x"); false } catch (e) {
        reflect.errors.TypeMismatch => true,
        reflect.errors.NotFound => false,
    };
    let field_val_mismatch = { let _ = f_x.value<string>(); false } catch (e) {
        reflect.errors.TypeMismatch => true,
    };
    let fields_ok = pt_any.has_field("x")
        && !pt_any.has_field("missing")
        && pt_any.find<int>("x") == 7
        && pt_any.find<int>("missing") == null
        && f_x.value<int>() == 7
        && type_side_f.value<int>() == null
        && get_miss_ok
        && get_mismatch_ok
        && field_val_mismatch;

    // 5. Generic class instance through `AnyClass`.
    let box_i: reflect.AnyClass = Box<int> { value: 9 } else { throw "bi"; };
    let box_s: reflect.AnyClass = Box<string> { value: "hi" } else { throw "bs"; };
    let gen_any_ok = box_i.name() == "Box<int>"
        && box_s.name() == "Box<string>"
        && box_i.get_field("value").type == int.type()
        && box_s.get_field("value").type == string.type()
        && box_i.get<int>("value") == 9
        && box_s.get<string>("value") == "hi";

    // 6. Full `@alias`, `@description`, and docstring metadata on class, field, enum, variant.
    let pt_meta = pt_any.attributes();
    let en_cls = Color.type().as_enum() ?? throw "en";
    let en_meta = en_cls.metadata();
    let red_meta = en_cls.values()[0].meta;
    let meta_ok = pt_meta.alias == "point_alias"
        && pt_meta.description == "2D point"
        && pt_meta.docstring == "Point docs"
        && f_x.meta.alias == "x_coord"
        && f_x.meta.description == "horizontal"
        && f_x.meta.docstring == "X coord"
        && en_meta.alias == "color_alias"
        && en_meta.description == "palette"
        && en_meta.docstring == "Color docs"
        && red_meta.alias == "r"
        && red_meta.description == "crimson"
        && red_meta.docstring == "Red doc";

    `${narrow_ok}:${req_blanket_ok}:${shadow_ok}:${fields_ok}:${gen_any_ok}:${meta_ok}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "true:true:true:true:true:true");
}

#[test]
fn e2e_reflect_function_kinds_and_call_any_deep() {
    let src = r#"
/// Adds two numbers with an optional step.
function add_step(a: int, step: int = 1) -> int throws string {
    if (a < 0) { throw "neg"; }
    a + step
}

function id_generic<T>(x: T) -> T throws never { x }

type AddFn = (a: int, step: int?) -> int throws string;

function main_test() -> string {
    // 1. `reflect.Function` kind view: `params()` & `return_type()`.
    let fn_ty = reflect.Type.of_value(add_step);
    let fn_kind = fn_ty.as_function() ?? throw "fn_kind";
    let ps = fn_kind.params();
    let kind_ok = ps.length() == 2
        && ps[0].name == "a"
        && ps[0].type == int.type()
        && !ps[0].optional
        && ps[1].name == "step"
        && ps[1].type == int.type()
        && ps[1].optional
        && fn_kind.return_type() == int.type();

    // 2. `reflect.signature`: name, args, opts, returns, errors, docstring.
    let sig = reflect.signature(add_step);
    let sig_ok = sig.name == "add_step"
        && sig.args.length() == 1
        && sig.args[0].name == "a"
        && sig.opts.length() == 1
        && sig.returns == int.type()
        && sig.errors == string.type()
        && sig.docstring == "Adds two numbers with an optional step.";

    // 3. `call_any`: missing required arg -> `InvalidArgumentError(argument="a", expected=int, got=never)`.
    let missing_ok = {
        let _ = reflect.call_any<int, string>(add_step, {});
        false
    } catch (e) {
        let err: reflect.InvalidArgumentError =>
            err.argument == "a" && err.expected == int.type() && err.got == reflect.Type.of<never>(),
        _ => false,
    };

    // 4. `call_any`: extra unknown arg -> `InvalidArgumentError(argument="bogus")`.
    let extra_ok = {
        let _ = reflect.call_any<int, string>(add_step, { "a": 1, "bogus": true });
        false
    } catch (e) {
        let err: reflect.InvalidArgumentError =>
            err.argument == "bogus" && err.got == bool.type(),
        _ => false,
    };

    // 5. `call_any`: wrong argument type -> `InvalidArgumentError(argument="a", expected=int, got=string)`.
    let wrong_arg_ok = {
        let _ = reflect.call_any<int, string>(add_step, { "a": "oops" });
        false
    } catch (e) {
        let err: reflect.InvalidArgumentError =>
            err.argument == "a" && err.expected == int.type() && err.got == string.type(),
        _ => false,
    };

    // 6. `call_any` through bare `reflect.AnyFunction` + async suspension across `spawn`/`await`!
    let bare_any: reflect.AnyFunction = add_step;
    let bare_ok = (reflect.call_any(bare_any, { "a": 5 }) catch (e) { _ => -1 }) == 6;
    let async_fn = (x: int) -> int throws never {
        let fut = spawn { x * 3 };
        await fut
    };
    let async_ok = reflect.call_any<int, never>(async_fn, { "x": 14 }) == 42;

    // 7. `call_any`: callee throws declared error `string` -> propagates natively!
    let throws_ok = {
        let _ = reflect.call_any<int, string>(add_step, { "a": -1 });
        false
    } catch (e) {
        let s: string => s == "neg",
        _ => false,
    };

    // 8. `Package.get_function<reflect.AnyFunction>` refuses an unspecialized generic with CompilationError (E0165),
    //    while pinned `AnyFunction<Returns = int, Throws = never>` specializes `id_generic<int>`!
    let unspec_ok = {
        let _ = reflect.Package.current().get_function<reflect.AnyFunction>("id_generic");
        false
    } catch (e) {
        let ce: reflect.errors.CompilationError => ce.diagnostics.length() > 0 && ce.diagnostics[0].code == "E0165",
        _ => false,
    };
    let pinned_gen: reflect.AnyFunction<Returns = int, Throws = never> = id_generic;
    let pinned_gen_ok = reflect.call_any<int, never>(pinned_gen, { "x": 33 }) == 33;

    // 9. `call_any`: explicitly realized generic function succeeds!
    let realized: (x: int) -> int throws never = id_generic<int>;
    let realized_ok = reflect.call_any<int, never>(realized, { "x": 77 }) == 77;

    `${kind_ok}:${sig_ok}:${missing_ok}:${extra_ok}:${wrong_arg_ok}:${bare_ok}:${async_ok}:${throws_ok}:${unspec_ok}:${pinned_gen_ok}:${realized_ok}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true:true:true:true:true:true:true:true:true"
    );
}

#[test]
fn e2e_reflect_instantiate_enum_tuple_and_to_baml_deep() {
    let src = r#"
class Profile {
    name: string,
    bio: string?,
}

class Holder<T> {
    items: T[],
}

enum Status {
    Active @alias("on"),
    Inactive,
}

interface OpenIface {
    function ping(self) -> int throws never;
}

type Node = int | Node[];
type MyFn = (x: int) -> int throws never;
type MyFut = baml.future.Future<int, never>;

function main_test() -> string {
    // 1. `Class.instantiate`: omitted nullable defaults to `null`; missing required / extra / wrong type / non-class / kind-class rejected.
    let p = reflect.Class.instantiate<Profile>({ "name": "Ada" });
    let omit_null_ok = p.name == "Ada" && p.bio == null;
    let miss_req = { let _ = reflect.Class.instantiate<Profile>({}); false } catch (e) { reflect.errors.InvalidArgument => true };
    let extra_fld = { let _ = reflect.Class.instantiate<Profile>({ "name": "A", "z": 1 }); false } catch (e) { reflect.errors.InvalidArgument => true };
    let non_cls = { let _ = reflect.Class.instantiate<int>({}); false } catch (e) { reflect.errors.InvalidArgument => true };
    let kind_cls = { let _ = reflect.Class.instantiate<reflect.Class>({ "_ty": int.type() }); false } catch (e) { reflect.errors.InvalidArgument => true };
    let invar_list_err = {
        let xs: unknown[] = [1];
        let _ = reflect.Class.instantiate<Holder<int>>({ "items": xs });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };

    // 2. `Enum.value_of`: valid declared name, missing variant, alias is NOT accepted as variant name, non-enum rejected.
    let e_ok = reflect.Enum.value_of<Status>("Active") == Status.Active;
    let e_miss = { let _ = reflect.Enum.value_of<Status>("Nope"); false } catch (e) { reflect.errors.InvalidArgument => true };
    let e_alias_rej = { let _ = reflect.Enum.value_of<Status>("on"); false } catch (e) { reflect.errors.InvalidArgument => true };
    let e_non_enum = { let _ = reflect.Enum.value_of<int>("Active"); false } catch (e) { reflect.errors.InvalidArgument => true };

    // 3. `Tuple.instantiate` & `Tuple.get_element`: valid, negative/OOB index, non-tuple rejected.
    let tup = reflect.Tuple.instantiate<(int, string)>([42, "hi"]);
    let tup_ok = reflect.Tuple.get_element(tup, 0) == 42 && reflect.Tuple.get_element(tup, 1) == "hi";
    let tup_neg = { let _ = reflect.Tuple.get_element(tup, -1); false } catch (e) { reflect.errors.InvalidArgument => true };
    let tup_oob = { let _ = reflect.Tuple.get_element(tup, 2); false } catch (e) { reflect.errors.InvalidArgument => true };
    let tup_non = { let _ = reflect.Tuple.get_element(123, 0); false } catch (e) { reflect.errors.InvalidArgument => true };

    // 4. `to_baml()` rendering + `_validate_renderable()` JSON-inhabitance checks.
    let baml_ok = reflect.Type.of<Profile>().to_baml().includes("bio string?")
        && reflect.Type.of<Holder<int>>().to_baml().includes("items int[]")
        && reflect.Type.of<Node>().to_baml().includes("Node")
        && reflect.Type.of<map<string, int>>().to_baml().includes("map<string, int>")
        && reflect.Type.of<(int, string)>().to_baml().includes("(int, string)");
    let valid_ok = {
        reflect.Type.of<Profile>()._validate_renderable();
        reflect.Type.of<Holder<int>>()._validate_renderable();
        reflect.Type.of<Status>()._validate_renderable();
        true
    } catch (e) {
        reflect.errors.CompilationError => false,
    };
    let rej_unknown = { reflect.Type.of<unknown>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };
    let rej_never = { reflect.Type.of<never>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };
    let rej_null = { reflect.Type.of<null>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };
    let rej_bytes = { reflect.Type.of<uint8array>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };
    let rej_iface = { reflect.Type.of<OpenIface>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };
    let rej_fn = { reflect.Type.of<MyFn>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };
    let rej_fut = { reflect.Type.of<MyFut>()._validate_renderable(); false } catch (e) { reflect.errors.CompilationError => true };

    `${omit_null_ok}:${miss_req}:${extra_fld}:${non_cls}:${kind_cls}:${invar_list_err}|${e_ok}:${e_miss}:${e_alias_rej}:${e_non_enum}|${tup_ok}:${tup_neg}:${tup_oob}:${tup_non}|${baml_ok}:${valid_ok}:${rej_unknown}:${rej_never}:${rej_null}:${rej_bytes}:${rej_iface}:${rej_fn}:${rej_fut}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true:true:true:true|true:true:true:true|true:true:true:true|true:true:true:true:true:true:true:true:true"
    );
}

// ============================================================================
// Universal `baml.ops.Equals` (with `hash`) & Unbounded `map<K, V>` Suites
// ============================================================================

#[test]
fn e2e_baml_hash_runtime() {
    let summary =
        run_baml_src_test_suite("ns_hash_runtime", &["ns_hash_runtime/hashing.baml"], &[]);
    eprintln!("ns_hash_runtime: {summary}");
}

#[test]
fn e2e_baml_map_hash() {
    let summary = run_baml_src_test_suite("ns_map_hash", &["ns_map_hash/map_hash.baml"], &[]);
    eprintln!("ns_map_hash: {summary}");
}

#[test]
fn e2e_universal_equals_and_hash_all_types_gc_stress() {
    let src = r#"
type IntOrStr = int | string;
type StrOrInt = string | int;

class Pair {
    x: int,
    y: string,

    function get_x(self) -> int throws never { self.x }
}

class CustomEqHash {
    id: int,
    note: string,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

class CycleNode {
    v: int,
    next: CycleNode?,
}

function put_and_get<K, V>(m: map<K, V>, k: K, v: V) -> V throws never {
    m[k] = v;
    m[k]
}

function id_fn<T>(x: T) -> T throws never { x }

function hash_any(v: unknown) -> int throws never {
    let h = baml.hash.DefaultHasher.new();
    baml._hash_structural_default(v, h);
    h.finish()
}

function main_test() -> string {
    // 1. Unbounded generic map<K, V> with tuples, types, closures, rust instances, and unknown.
    let tm: map<(int, string), int> = {};
    let tup_ok = put_and_get(tm, (1, "a"), 10) == 10
        && tm[(1, "a")] == 10
        && !tm.has((1, "b"));

    // 2. reflect.Type keys with semantic equivalence (union order & type aliases).
    let tym: map<reflect.Type, string> = {};
    tym[reflect.Type.of<IntOrStr>()] = "union";
    tym[reflect.Type.of<int>()] = "int";
    let ty_ok = tym[reflect.Type.of<StrOrInt>()] == "union"
        && tym[reflect.Type.of<string | int>()] == "union"
        && tym[reflect.Type.of<int>()] == "int"
        && hash_any(reflect.Type.of<IntOrStr>()) == hash_any(reflect.Type.of<StrOrInt>());

    // 3. Closures survive GC as map keys (same closure hits, distinct closure misses).
    let base = 7;
    let c1 = (x: int) -> int throws never { x + base };
    let c2 = (x: int) -> int throws never { x + base };
    let cm: map<(int) -> int throws never, string> = {};
    cm[c1] = "c1";
    let h_c1_before = hash_any(c1);
    baml.sys.collect_garbage();
    let closure_ok = cm[c1] == "c1" && !cm.has(c2) && hash_any(c1) == h_c1_before;

    // 4. Rust instances survive GC as map keys (DefaultHasher identity hash).
    let r1 = baml.hash.DefaultHasher.new();
    let r2 = baml.hash.DefaultHasher.new();
    let rm: map<baml.hash.DefaultHasher, int> = {};
    rm[r1] = 101;
    let h_r1_before = hash_any(r1);
    baml.sys.collect_garbage();
    let rust_ok = rm[r1] == 101 && !rm.has(r2) && hash_any(r1) == h_r1_before;

    // 5. Realized generic functions & bound methods as map keys.
    let fm: map<unknown, string> = {};
    fm[id_fn<IntOrStr>] = "gen_union";
    fm[id_fn<int>] = "gen_int";
    let p1 = Pair { x: 1, y: "a" };
    let p2 = Pair { x: 1, y: "a" };
    let bm1 = p1.get_x;
    let bm2 = p1.get_x;
    let bm3 = p2.get_x;
    fm[bm1] = "bm_p1";
    baml.sys.collect_garbage();
    let fn_ok = fm[id_fn<StrOrInt>] == "gen_union"
        && fm[id_fn<int>] == "gen_int"
        && fm[bm2] == "bm_p1"
        && !fm.has(bm3);

    // 6. Float NaN & -0.0/0.0 normalization in map<unknown, int>.
    let um: map<unknown, int> = {};
    um[-0.0] = 11;
    um[float.nan()] = 22;
    um[CustomEqHash { id: 5, note: "first" }] = 33;
    let special_ok = um[0.0] == 11
        && um[float.parse("NaN")] == 22
        && um[CustomEqHash { id: 5, note: "second" }] == 33;

    // 7. Futures as map keys (identity-based across GC).
    let fut1 = spawn { 1 };
    let fut2 = spawn { 1 };
    let fut_map: map<baml.future.Future<int, never>, string> = {};
    fut_map[fut1] = "f1";
    baml.sys.collect_garbage();
    let fut_ok = fut_map[fut1] == "f1" && !fut_map.has(fut2);
    let _ = await fut1;
    let _ = await fut2;

    // 8. Cyclic values still panic cleanly when hashed.
    let cyc = CycleNode { v: 1, next: null };
    cyc.next = cyc;
    let cyc_panic = {
        let _ = hash_any(cyc);
        false
    } catch_all_panics (e) {
        _ => true,
    };

    `${tup_ok}:${ty_ok}:${closure_ok}:${rust_ok}:${fn_ok}:${special_ok}:${fut_ok}:${cyc_panic}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions::default(),
    );
    assert_eq!(out, "true:true:true:true:true:true:true:true");
}

#[test]
fn e2e_wave4b_structural_container_ops_and_perf() {
    let src = r#"
class Empty {}

class Boxed<T> {
    value: T?
}

class Label {
    text: string
}

class SrTag {
    id: int
    note: string

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state)
        }
    }
}

class SrNode {
    next: SrNode?
    tag: SrTag
}

class SrNeverEqual {
    value: int

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { false }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.value.hash(state)
        }
    }
}

class DeepNode {
    v: int
    next: DeepNode?
}

function make_deep(n: int, leaf: int) -> DeepNode {
    let cur = DeepNode { v: leaf, next: null };
    let i = 0;
    while (i < n) {
        cur = DeepNode { v: i, next: cur };
        i += 1;
    }
    cur
}

function nb127_popper(a: int[], n: int) -> int {
    let i = 0;
    while (i < n) {
        let _ = a.push(i);
        let _ = a.pop();
        i += 1;
    }
    0
}

function nb127_reader(a: int[], n: int) -> int {
    let bad = 0;
    let i = 0;
    while (i < n) {
        let v = a.at(a.length() - 1 + (i % 2));
        if (v != null && v < 0) {
            bad += 1;
        }
        i += 1;
    }
    bad
}

function main_test() -> string {
    // 1. NB-22: float formatting, nested string quoting, bytes formatting, 1-tuple, empty class.
    let n = -7;
    let floats = `${(1.0).to_string()} ${(-0.0).to_string()} ${(100.0).to_string()} 1e16->${(1e16).to_string()} ${(n * 1.0).to_string()} ${(0.5).to_string()}`;
    let nb22_floats = floats == "1.0 -0.0 100.0 1e16->10000000000000000.0 -7.0 0.5";
    let arr_str = ["a", "b"].to_string();
    let map_str = { "k": "v" }.to_string();
    let lbl_str = (Label { text: "hi" }).to_string();
    let tup1_str = (42,).to_string();
    let empty_str = (Empty {}).to_string();
    let bytes = baml.Uint8Array.zeroes(3);
    bytes[0] = 1;
    bytes[1] = 2;
    bytes[2] = 255;
    let bytes_str = baml._to_string_default(bytes);
    let nb22_fmt = arr_str == "[\"a\", \"b\"]"
        && map_str == "{\"k\": \"v\"}"
        && lbl_str == "Label { text: \"hi\" }"
        && tup1_str == "(42,)"
        && empty_str == "Empty"
        && bytes_str == "[1, 2, 255]";

    // 2. NB-26: same-ref > override, generic type_args, cycles, >200-deep acyclic, map-as-key.
    let never_a = SrNeverEqual { value: 1 };
    let ref_ok = (never_a == never_a) && !(never_a == SrNeverEqual { value: 1 });

    let bi: unknown = Boxed<int> { value: null };
    let bs: unknown = Boxed<string> { value: null };
    let bi2: unknown = Boxed<int> { value: null };
    let type_args_ok = (bi == bi2) && !(bi == bs);

    let ca = SrNode { next: null, tag: SrTag { id: 1, note: "left" } };
    ca.next = ca;
    let cb = SrNode { next: null, tag: SrTag { id: 1, note: "right" } };
    cb.next = cb;
    let cc = SrNode { next: null, tag: SrTag { id: 2, note: "left" } };
    cc.next = cc;
    let cycle_ok = (ca == cb) && !(ca == cc) && (ca == ca);

    let d1 = make_deep(250, 99);
    let d2 = make_deep(250, 99);
    let d3 = make_deep(250, 100);
    let deep_ok = (d1 == d2) && !(d1 == d3);

    let mk1: map<string, int> = { "a": 1, "b": 2 };
    let mk2: map<string, int> = { "b": 2, "a": 1 };
    let mk3: map<string, int> = { "a": 1, "b": 3 };
    let mm: map<map<string, int>, string> = {};
    mm[mk1] = "first";
    mm[mk3] = "third";
    let map_key_ok = mm[mk2] == "first" && mm[mk3] == "third" && mm.length() == 2;

    // 3. NB-33: deep_copy of maps isolates nested values and preserves entries.
    let orig: map<string, int[]> = { "x": [1, 2], "y": [3] };
    let copy = baml.deep_copy(orig);
    copy["x"].push(99);
    copy["z"] = [4];
    let deepcopy_ok = orig.length() == 2 && orig["x"].length() == 2 && copy["x"].length() == 3 && copy.length() == 3;

    // 4. NB-36: BigInt 1-limb + multi-limb + huge Shr overflow guard.
    let big_shift = 1n << 100n;
    let big_ok = (1n >> big_shift) == 0n
        && ((-5n) >> big_shift) == -1n
        && (123456789012345678901234567890n > 100000000000000000000000000000n)
        && (-123456789012345678901234567890n < -1n)
        && (7n * 6n == 42n);

    // 5. NB-127 / NB-126 / NB-41: atomic Array.push / Array.at + concurrent stress + O(1) MapIterator.
    let arr: int[] = [10, 20];
    let p_len = arr.push(30);
    let at_ok = p_len == 3 && arr.at(0) == 10 && arr.at(-1) == 30 && arr.at(99) == null && arr.at(-99) == null;

    let shared: int[] = [0];
    let f1 = spawn { nb127_popper(shared, 40000) };
    let f2 = spawn { nb127_reader(shared, 40000) };
    let f3 = spawn { nb127_popper(shared, 40000) };
    let f4 = spawn { nb127_reader(shared, 40000) };
    let race_bad = (await f1) + (await f2) + (await f3) + (await f4);
    let race_ok = race_bad == 0;

    let big_map: map<string, int> = {};
    let mi = 0;
    while (mi < 200) {
        big_map[`k${mi}`] = mi;
        mi += 1;
    }
    let sum_fast = 0;
    for (let entry in big_map) {
        sum_fast += entry.1;
    }
    // Exercise tombstone slow path as well.
    let _ = big_map.delete("k50");
    let _ = big_map.delete("k100");
    let sum_tomb = 0;
    for (let entry in big_map) {
        sum_tomb += entry.1;
    }
    // Verify NB-41: map_entry_at returns a typed (K, V) tuple.
    let typed_entry: unknown = big_map._entry_at(0);
    let map_iter_ok = sum_fast == 19900 && sum_tomb == 19750 && (typed_entry is (string, int));

    // 6. NB-35: _task_report / _task_stack throw HostUnavailable instead of silent ""/null.
    let f_dummy = spawn { 1 };
    let id_dummy = f_dummy._id();
    let _ = await f_dummy;
    let task_report_panics = {
        let _ = baml.future._task_report(id_dummy);
        false
    } catch_all_panics (e) {
        baml.panics.HostUnavailable => true,
        _ => false,
    };
    let task_stack_panics = {
        let _ = baml.future._task_stack(id_dummy);
        false
    } catch_all_panics (e) {
        baml.panics.HostUnavailable => true,
        _ => false,
    };
    let nb35_ok = task_report_panics && task_stack_panics;

    `${nb22_floats}:${nb22_fmt}:${ref_ok}:${type_args_ok}:${cycle_ok}:${deep_ok}:${map_key_ok}:${deepcopy_ok}:${big_ok}:${at_ok}:${race_ok}:${map_iter_ok}:${nb35_ok}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(
        out,
        "true:true:true:true:true:true:true:true:true:true:true:true:true"
    );
}

#[test]
fn e2e_native_array_return_preserves_element_type() {
    let src = r#"
function main_test() -> string throws never {
    let cps = "hi".to_code_points();
    let parts = "a,b,c".split(",");
    let lines = "x\ny".lines();
    `${cps is int[]}|${reflect.Type.of_value(cps).to_string()}|${parts is string[]}|${reflect.Type.of_value(parts).to_string()}|${lines is string[]}|${reflect.Type.of_value(lines).to_string()}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "true|int[]|true|string[]|true|string[]");
}

#[test]
fn e2e_reflect_assoc_type_projection_preserves_generic_iface_args() {
    let src = r#"
interface Convert<Target> {
    type Out
    function convert(self, x: Target) -> Self.Out throws never
}
class Token {
    implements Convert<int> {
        type Out = string
        function convert(self, x: int) -> string throws never { x.to_string() }
    }
    implements Convert<string> {
        type Out = int
        function convert(self, x: string) -> int throws never { x.length() }
    }
}
function out_for_int<T extends Convert<int>>() -> string throws never { reflect.Type.of<T.Out>().to_string() }
function out_for_string<T extends Convert<string>>() -> string throws never { reflect.Type.of<T.Out>().to_string() }
function main_test() -> string throws never { `${out_for_int<Token>()}|${out_for_string<Token>()}` }
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "string|int");
}

#[test]
fn e2e_reflect_interface_requires_transitive() {
    let src = r#"
interface Base { function id(self) -> int throws never }
interface Mid requires Base {}
interface Leaf requires Mid {}
interface GenBase<T> { function get(self) -> T throws never }
interface GenChild<T> requires GenBase<T> {}
interface SelfChild requires GenBase<Self> {}
class ImplLeaf {
    implements Base { function id(self) -> int throws never { 1 } }
    implements Mid {}
    implements Leaf {}
}
class ImplGenInt {
    implements GenBase<int> { function get(self) -> int throws never { 7 } }
    implements GenChild<int> {}
}
function make_leaf() -> Leaf throws never { ImplLeaf {} }
function make_base() -> Base throws never { ImplLeaf {} }
function keep_self_child(x: SelfChild) -> SelfChild throws never { x }
function make_gen_child() -> GenChild<int> throws never { ImplGenInt {} }
function main_test() -> string throws never {
    let f_leaf: unknown = make_leaf;
    let f_base: unknown = make_base;
    let f_gen: unknown = make_gen_child;
    let f_self: unknown = keep_self_child;
    let u1 = reflect.Type.of<Leaf | Base>() == reflect.Type.of<Base>();
    let u2 = reflect.Type.of<Mid | Base>() == reflect.Type.of<Base>();
    let u3 = reflect.Type.of<Leaf | Mid>() == reflect.Type.of<Mid>();
    let u4 = reflect.Type.of<Leaf | Base>() != reflect.Type.of<Leaf>();
    let u5 = reflect.Type.of<GenChild<int> | GenBase<int>>() == reflect.Type.of<GenBase<int>>();
    let u6 = reflect.Type.of<GenChild<int> | GenBase<string>>() != reflect.Type.of<GenBase<string>>();
    `${u1}|${u2}|${u3}|${u4}|${u5}|${u6}|${f_leaf is (() -> Base throws never)}|${f_base is (() -> Leaf throws never)}|${f_gen is (() -> GenBase<int> throws never)}|${f_gen is (() -> GenBase<string> throws never)}|${f_self is ((x: SelfChild) -> GenBase<SelfChild> throws never)}|${f_self is ((x: SelfChild) -> GenBase<int> throws never)}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(
        out,
        "true|true|true|true|true|true|true|false|true|false|true|false"
    );
}

/// Forty layers of two interfaces that each require both of the layer below:
/// 2^40 paths lead to the bottom, through 80 interfaces.
#[test]
fn e2e_reflect_interface_requires_visits_each_interface_once() {
    use std::fmt::Write as _;
    let mut src = "interface Other {}\ninterface A0 {}\ninterface B0 {}\n".to_owned();
    for i in 1..=40 {
        let below = i - 1;
        let _ = writeln!(src, "interface A{i} requires A{below}, B{below} {{}}");
        let _ = writeln!(src, "interface B{i} requires A{below}, B{below} {{}}");
    }
    src.push_str(
        r#"
function keep(x: A40) -> A40 throws never { x }
function main_test() -> string throws never {
    let f: unknown = keep;
    `${f is ((x: A40) -> B0 throws never)}|${f is ((x: A40) -> Other throws never)}`
}
"#,
    );
    let out = compile_and_run_single(&src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "true|false");
}

/// A required parameter is matched by position, an optional one by name.
#[test]
fn e2e_impl_for_function_type_ignores_parameter_spelling() {
    let src = r#"
interface Marker {}
class Holder<F> {}
implements Marker for Holder<(x: int, a?: int, b?: string) -> int throws never> {}
implements<T> Marker for Holder<(x: T, a?: T) -> T[] throws never> {}
implements Marker for Holder<() -> unknown throws never> {}
type Swapped = Holder<(y: int, b?: string, a?: int) -> int throws never>
type Generic = Holder<(y: string, a?: string) -> string[] throws never>
type Wrong = Holder<(y: int, c?: string, a?: int) -> int throws never>
type Known = Holder<() -> int throws never>
type Unknown = Holder<() -> unknown throws never>
function main_test() -> string throws never {
    let marker = reflect.Type.of<Marker>();
    let swapped = reflect.Type.of<Swapped>().implements(marker);
    let generic = reflect.Type.of<Generic>().implements(marker);
    let wrong = reflect.Type.of<Wrong>().implements(marker);
    let known = reflect.Type.of<Known>().implements(marker);
    let unknown_ = reflect.Type.of<Unknown>().implements(marker);
    `${swapped}|${generic}|${wrong}|${known}|${unknown_}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "true|true|false|false|true");
}

#[test]
fn e2e_reflect_generic_impl_union_optional_template() {
    let src = r#"
interface Marker { function tag(self) -> string throws never }
class Box<T> { item: T }
implement<T> Marker for Box<T?> {
    function tag(self) -> string throws never { reflect.Type.of<T>().to_string() }
}
function call_marker(m: Marker) -> string throws never { m.tag() }
function main_test() -> string throws never {
    let b: unknown = Box<int?> { item: 42 };
    let t_opt = reflect.Type.of<Box<int?>>().implements(reflect.Type.of<Marker>());
    let t_union = reflect.Type.of<Box<int | null>>().implements(reflect.Type.of<Marker>());
    let t_non = reflect.Type.of<Box<int>>().implements(reflect.Type.of<Marker>());
    `${b is Marker}|${t_opt}|${t_union}|${t_non}|${call_marker(Box<int?> { item: 42 })}|${call_marker(Box<string?> { item: null })}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "true|true|true|false|int|string");
}

/// The last members cannot be paired up, which must be noticed without trying
/// all 12! ways to pair up the arrays.
#[test]
fn e2e_impl_for_large_union_without_a_match_ends() {
    let src = r#"
interface Fixed {}
interface Generic {}
interface TwoMaps {}
interface BoundBefore {}
interface BoundInside {}
interface SameTwice {}
class Holder<T> {}
class Pair<A, B> {}
class C0 {}
class C1 {}
class C2 {}
class C3 {}
class C4 {}
class C5 {}
class C6 {}
class C7 {}
class C8 {}
class C9 {}
class C10 {}
class C11 {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> Fixed for Holder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, int>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, U> Generic for Holder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, U[]>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, U, V> TwoMaps for Holder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, U[]> | map<string, V[]>> {}
implements<U, T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> BoundBefore for Pair<U, T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, U>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> BoundInside for Holder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | map<string, T0>> {}
implements<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, U> SameTwice for Holder<T0[] | T1[] | T2[] | T3[] | T4[] | T5[] | T6[] | T7[] | T8[] | T9[] | T10[] | T11[] | (U, U)> {}
type PairWrong = Pair<int, C0[] | C1[] | C2[] | C3[] | C4[] | C5[] | C6[] | C7[] | C8[] | C9[] | C10[] | C11[] | map<string, bool>>
type PairRight = Pair<bool, C0[] | C1[] | C2[] | C3[] | C4[] | C5[] | C6[] | C7[] | C8[] | C9[] | C10[] | C11[] | map<string, bool>>
type TwoTypes = Holder<C0[] | C1[] | C2[] | C3[] | C4[] | C5[] | C6[] | C7[] | C8[] | C9[] | C10[] | C11[] | (int, string)>
type OneMap = Holder<C0[] | C1[] | C2[] | C3[] | C4[] | C5[] | C6[] | C7[] | C8[] | C9[] | C10[] | C11[] | map<string, bool>>
type ListMap = Holder<C0[] | C1[] | C2[] | C3[] | C4[] | C5[] | C6[] | C7[] | C8[] | C9[] | C10[] | C11[] | map<string, bool[]>>
type ListMapAndInt = Holder<C0[] | C1[] | C2[] | C3[] | C4[] | C5[] | C6[] | C7[] | C8[] | C9[] | C10[] | C11[] | map<string, bool[]> | int>
function main_test() -> string throws never {
    let fixed = reflect.Type.of<OneMap>().implements(reflect.Type.of<Fixed>());
    let generic = reflect.Type.of<OneMap>().implements(reflect.Type.of<Generic>());
    let two_maps = reflect.Type.of<ListMapAndInt>().implements(reflect.Type.of<TwoMaps>());
    let matches = reflect.Type.of<ListMap>().implements(reflect.Type.of<Generic>());
    let before_wrong = reflect.Type.of<PairWrong>().implements(reflect.Type.of<BoundBefore>());
    let before_right = reflect.Type.of<PairRight>().implements(reflect.Type.of<BoundBefore>());
    let inside = reflect.Type.of<OneMap>().implements(reflect.Type.of<BoundInside>());
    let twice = reflect.Type.of<TwoTypes>().implements(reflect.Type.of<SameTwice>());
    `${fixed}|${generic}|${two_maps}|${matches}|${before_wrong}|${before_right}|${inside}|${twice}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "false|false|false|true|false|true|false|false");
}

#[test]
fn e2e_impl_for_nested_unions() {
    let src = r#"
interface Ordered {}
interface Deep {}
class Holder<T> {}
// The list decides that `T` is `string`. Looking at the tuple alone, `T` could
// just as well be `int`, which must not rule the tuple out.
implements<T, U> Ordered for Holder<T[] | (T | U, T)> {}
implements<T> Deep for Holder<((((((((((((((((((((((((T)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool> {}
function main_test() -> string throws never {
    let ordered = reflect.Type.of<Holder<string[] | (int | string, string)>>().implements(reflect.Type.of<Ordered>());
    let deep = reflect.Type.of<Holder<((((((((((((((((((((((((int)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool)[] | bool>>().implements(reflect.Type.of<Deep>());
    `${ordered}|${deep}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "true|true");
}

#[test]
fn e2e_impl_for_recursive_alias_matches_an_equal_alias() {
    let src = r#"
interface Marker {}
class Holder<T> {}
type Tree = int | Tree[]
type SameTree = int | SameTree[]
type OtherTree = string | OtherTree[]
implements Marker for Holder<Tree> {}
function main_test() -> string throws never {
    let marker = reflect.Type.of<Marker>();
    let same = reflect.Type.of<Holder<SameTree>>().implements(marker);
    let other = reflect.Type.of<Holder<OtherTree>>().implements(marker);
    `${same}|${other}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "true|false");
}

#[test]
fn e2e_reflect_bound_method_specialized_with_scoped_let_type() {
    let src = r#"
class Box<T> {
    value: T,
    function describe<U>(self, extra: reflect.Type) -> string throws never {
        let type Local = extra;
        `${reflect.Type.of<T>().to_string()}|${reflect.Type.of<U>().to_string()}|${reflect.Type.of<Local>().to_string()}`
    }
}
class Plain {
    function tag<U>(self, extra: reflect.Type) -> string throws never {
        let type Local = extra;
        `${reflect.Type.of<U>().to_string()}|${reflect.Type.of<Local>().to_string()}`
    }
}
function main_test() -> string throws never {
    let b = Box<int> { value: 1 };
    let spec = b.describe<string>;
    let p = Plain {};
    let p_spec = p.tag<float>;
    `${spec(reflect.Type.of<bool>())}::${p_spec(reflect.Type.of<int[]>())}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "int|string|bool::float|int[]");
}

#[test]
fn e2e_indirect_call_value_optional_and_kwargs() {
    let src = r#"
function add_opt(x: int, y: int = 10) -> int throws never { x + y }
function add_extra_opt(x: int, z: int = 100, y: int = 10) -> int throws never { x + y + z }
function reordered_opt(x: int, b: int = 2, a: int = 3) -> int throws never { x * 100 + a * 10 + b }
class Acc {
    base: int,
    function add(self, x: int, y: int = 5) -> int throws never { self.base + x + y }
}
function call_default(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(1) }
function call_named(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(1, y = 2) }
function call_swapped(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(y = 2, x = 1) }
function call_two_opt(cb: (x: int, a?: int, b?: int) -> int throws never) -> int throws never { cb(1, b = 7, a = 4) }
function call_narrow(cb: (x: int) -> int throws never) -> int throws never { cb(1) }
function main_test() -> string throws never {
    let offset = 50;
    let clo = (x: int) -> int throws never { offset + x };
    let bm = (Acc { base: 20 }).add;
    `${call_default(add_opt)}|${call_named(add_opt)}|${call_swapped(add_opt)}|${call_narrow(add_opt)}|${call_default(add_extra_opt)}|${call_named(add_extra_opt)}|${call_two_opt(reordered_opt)}|${call_narrow(clo)}|${call_default(bm)}|${call_named(bm)}|${call_swapped(bm)}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "11|3|3|11|111|103|147|51|26|23|23");
}

#[test]
fn e2e_indirect_call_more_than_16_bound_type_args() {
    let src = r#"
function pick18<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>() -> string throws never {
    `${reflect.Type.of<T0>().to_string()}|${reflect.Type.of<T16>().to_string()}|${reflect.Type.of<T17>().to_string()}`
}
class Holder {
    function pick18<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(self) -> string throws never {
        `${reflect.Type.of<T16>().to_string()}|${reflect.Type.of<T17>().to_string()}`
    }
}
function invoke(cb: () -> string throws never) -> string throws never { cb() }
function main_test() -> string throws never {
    let f = pick18<int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, float, string>;
    let h = Holder {};
    let bm = h.pick18<int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, bool, string>;
    `${invoke(f)}::${invoke(bm)}`
}
"#;
    let out = compile_and_run_single(src, "main_test", &[], &[], CompileOptions::default());
    assert_eq!(out, "int|float|string::bool|string");
}

// ============================================================================
// Array element writes take no lock: they may be lost to a concurrent `push`,
// `insert`, `remove_at`, `pop` or `sort`, but a reader never sees a torn value
// or a partly built object. Every `Node` is made with `w == v + 1`.
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_array_element_writes_race_with_reshaping() {
    let src = r#"
class Node { v: int, w: int, pad: string }

function write(a: Node[], seed: int, rounds: int) -> int {
    for (let i = 0; i < rounds; i += 1) {
        let n = a.length();
        if (n > 4) { a[(seed + i) % 4] = Node { v: i, w: i + 1, pad: `${seed}` }; }
    }
    rounds
}
function check(a: Node[], rounds: int) -> int {
    let bad = 0;
    for (let i = 0; i < rounds; i += 1) {
        let n = a[i % 4];
        if (n.w != n.v + 1) { bad += 1; }
        if (n.pad.length() != 1) { bad += 1; }
    }
    bad
}
function reshape(a: Node[], rounds: int) -> int {
    for (let i = 0; i < rounds; i += 1) {
        a.push(Node { v: i, w: i + 1, pad: "p" });
        if (i % 7 == 0) { a.insert(Node { v: i, w: i + 1, pad: "q" }, 1); }
        if (i % 5 == 0) { a.remove_at(2); }
        if (a.length() > 600) { while (a.length() > 8) { a.pop(); } }
    }
    rounds
}
function ints(a: int[], rounds: int) -> int { for (let i = 0; i < rounds; i += 1) { a[i % 8] = i; } rounds }
function grow_ints(a: int[], rounds: int) -> int {
    for (let i = 0; i < rounds; i += 1) { a.push(i); if (a.length() > 300) { while (a.length() > 16) { a.pop(); } a.sort(); } }
    rounds
}
function bad_ints(a: int[], top: int) -> int { let bad = 0; for (let i = 0; i < a.length(); i += 1) { if (a[i] < 0 || a[i] > top) { bad += 1; } } bad }

function main_test(rounds: int) -> int {
    let a: Node[] = [];
    for (let i = 0; i < 8; i += 1) { a.push(Node { v: i, w: i + 1, pad: "0" }); }
    let b: int[] = baml.Array.filled(16, 0);
    let w1 = spawn { write(a, 1, rounds) }; let w2 = spawn { write(a, 2, rounds) }; let w3 = spawn { write(a, 3, rounds) };
    let r1 = spawn { check(a, rounds) }; let r2 = spawn { check(a, rounds) };
    let s1 = spawn { reshape(a, rounds) };
    let i1 = spawn { ints(b, rounds) }; let i2 = spawn { ints(b, rounds) }; let g1 = spawn { grow_ints(b, rounds) };
    await w1; await w2; await w3; await s1; await i1; await i2; await g1;
    (await r1) + (await r2) + check(a, 8) + bad_ints(b, rounds)
}
"#;
    for (rounds, gc_stress) in [("200000", "0"), ("300", "1")] {
        let out = compile_and_run_single(
            src,
            "main_test",
            &["--rounds", rounds],
            &[("BAML_WORKERS", "8"), ("BAML_GC_STRESS", gc_stress)],
            CompileOptions::default(),
        );
        assert_eq!(out, "0", "rounds={rounds} gc_stress={gc_stress}");
    }
}

// ============================================================================
// Pushes and pops from several tasks on one array each happen exactly once, and
// `uint8array` element writes racing with a native that borrows the bytes
// (`to_hex`) leave only bytes that some task wrote.
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_container_writes_race_on_one_object() {
    let src = r#"
function pushes(a: int[], base: int, n: int) -> int {
    for (let i = 0; i < n; i += 1) { a.push(base + i); }
    n
}
function pops(a: int[], n: int) -> int[] {
    let got: int[] = [];
    for (let i = 0; i < n; i += 1) {
        let x = a.pop();
        if (x != null) { got.push(x); }
    }
    got
}
function writes(b: uint8array, v: int, n: int) -> int {
    let len = b.length();
    for (let i = 0; i < n; i += 1) { b[(i * 7) % len] = v; }
    n
}
function bad_bytes(b: uint8array, n: int) -> int {
    let bad = 0;
    for (let i = 0; i < n; i += 1) {
        let h = b.to_hex();
        for (let j = 0; j < b.length(); j += 1) {
            let p = h.slice(2 * j, 2 * j + 2);
            if (p != "00" && p != "55" && p != "aa") { bad += 1; }
        }
    }
    bad
}

function main_test(n: int) -> int {
    let a: int[] = [];
    let b = uint8array.zeroes(64);
    let p1 = spawn { pushes(a, 0, n) }; let p2 = spawn { pushes(a, n, n) };
    let p3 = spawn { pushes(a, 2 * n, n) }; let p4 = spawn { pushes(a, 3 * n, n) };
    let q1 = spawn { pops(a, n) }; let q2 = spawn { pops(a, n) };
    let w1 = spawn { writes(b, 85, n) }; let w2 = spawn { writes(b, 170, n) };
    let r1 = spawn { bad_bytes(b, n / 100) };
    await p1; await p2; await p3; await p4; await w1; await w2;
    let got1 = await q1;
    let got2 = await q2;
    let all: int[] = [];
    for (let x in a) { all.push(x); }
    for (let x in got1) { all.push(x); }
    for (let x in got2) { all.push(x); }
    let bad = (await r1) + bad_bytes(b, 1);
    if (all.length() != 4 * n) { bad += 1000000; }
    let sorted = all.sort();
    for (let i = 0; i < sorted.length(); i += 1) { if (sorted[i] != i) { bad += 1; } }
    bad
}
"#;
    for (n, gc_stress) in [("50000", "0"), ("400", "1")] {
        let out = compile_and_run_single(
            src,
            "main_test",
            &["--n", n],
            &[("BAML_WORKERS", "8"), ("BAML_GC_STRESS", gc_stress)],
            CompileOptions::default(),
        );
        assert_eq!(out, "0", "n={n} gc_stress={gc_stress}");
    }
}

// ============================================================================
// The object allocator's slow path is a cold block, and under stress every
// allocation takes it and moves every live object. Values that stay in registers
// on the fast path must come back from there with their new addresses: through
// nested loops, branches that skip the allocation, values that swap names, and
// a throw.
// ============================================================================

/// `l.push` cannot throw, so nothing reaches the landing block for this `defer`.
/// The GC safepoint verifier used to check that block anyway and reject the
/// function.
#[test]
fn e2e_defer_that_awaits_after_code_that_cannot_throw() {
    let src = r#"
function deferred(l: string[]) -> int {
    defer { let x = await (spawn { 5 }); l.push(`deferred ${x}`); }
    l.push("body");
    1
}
function main_test() -> string {
    let l: string[] = [];
    let r = deferred(l);
    `${r} ${l.join(",")}`
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        CompileOptions {
            profile: RuntimeProfile::Release,
            ..CompileOptions::default()
        },
    );
    assert!(out.contains("1 body,deferred 5"), "{out:?}");
}

#[test]
fn e2e_objects_moved_on_cold_paths_are_reloaded() {
    let src = r#"
class Node { v: int, next: Node? }

function only_some_paths(a: Node, b: Node, xs: int[], n: int) -> int {
    let sum = 0;
    let last = a;
    for (let i = 0; i < n; i += 1) {
        if (i % 3 == 0) { last = Node { v: i, next: last.next }; }
        xs[i % 4] = last.v;
        sum += a.v + b.v + xs[i % 4];
    }
    sum + last.v
}
function nested(outer: Node, xs: int[], n: int) -> int {
    let sum = 0;
    for (let i = 0; i < n; i += 1) {
        let mid = Node { v: i, next: outer };
        for (let j = 0; j < n; j += 1) {
            if (j % 2 == 1) { mid = Node { v: mid.v + 1, next: mid.next }; }
            xs[j % 4] = mid.v;
            sum += outer.v + xs[j % 4];
        }
        sum += mid.v;
    }
    sum
}
function swapped(x: Node, y: Node, n: int) -> int {
    let a = x;
    let b = y;
    let sum = 0;
    for (let i = 0; i < n; i += 1) {
        let t = a;
        a = b;
        b = t;
        let fresh = Node { v: i, next: a };
        sum = sum * 3 % 1000003 + a.v * 2 + b.v + fresh.v;
        let next = fresh.next;
        if (next != null) { sum += next.v; }
    }
    sum
}
function list(n: int) -> int {
    let head: Node? = null;
    for (let i = 0; i < n; i += 1) { head = Node { v: i, next: head }; }
    let sum = 0;
    while (head != null) { sum += head.v; head = head.next; }
    sum
}
function thrown(a: Node, xs: int[], n: int) -> int {
    let sum = 0;
    for (let i = 0; i < n; i += 1) {
        let made = Node { v: i, next: a };
        sum += { xs[i % 6] } catch (e) { baml.panics.IndexOutOfBounds => made.v + a.v };
    }
    sum
}
function main_test(n: int) -> string {
    let a = Node { v: 5, next: null };
    let b = Node { v: 11, next: a };
    `${only_some_paths(a, b, [0, 0, 0, 0], n)}|${nested(a, [0, 0, 0, 0], n)}|${swapped(a, b, n)}|${list(n)}|${thrown(b, [1, 2, 3, 4], n)}`
}
"#;
    let run = |gc_stress, opt_level| {
        compile_and_run_single(
            src,
            "main_test",
            &["--n", "90"],
            &[("BAML_GC_STRESS", gc_stress)],
            CompileOptions {
                opt_level,
                profile: RuntimeProfile::Release,
                ..CompileOptions::default()
            },
        )
    };
    for opt_level in [OptLevel::Zero, OptLevel::Two] {
        assert_eq!(run("1", opt_level), run("0", opt_level));
    }
}

/// A generic interface method called in a loop. `baml_rt_virtual_resolve` writes
/// the first type arguments into a stack buffer and the caller stores the rest;
/// what the buffer held from the previous iteration is never read. The GC
/// safepoint verifier used to treat the call as reading the buffer and rejected
/// the function.
#[test]
fn e2e_generic_interface_method_called_in_a_loop() {
    let src = r#"
interface Tagger {
    function tag<T>(self, x: T) -> string throws never {
        `${reflect.Type.of<T>().to_string()}:${x.to_string()}`
    }
}
class Plain { implements Tagger {} }
function main_test(n: int) -> string {
    let taggers: Tagger[] = [Plain {}];
    let last = "";
    let total = 0;
    for (let i = 0; i < n; i += 1) {
        last = taggers[0].tag(i);
        total += last.length();
    }
    `${total}|${last}`
}
"#;
    for gc_stress in ["0", "1"] {
        let out = compile_and_run_single(
            src,
            "main_test",
            &["--n", "12"],
            &[("BAML_GC_STRESS", gc_stress)],
            CompileOptions {
                profile: RuntimeProfile::Release,
                ..CompileOptions::default()
            },
        );
        assert_eq!(out, "62|int:11", "gc_stress={gc_stress}");
    }
}
