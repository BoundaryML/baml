//! End-to-end native executable tests for the clean-room Cranelift AOT stack:
//! BAML source -> `ProjectDatabase` -> `.bmeta` + `.bcu` bytes -> **`drop(db)`**
//! -> `baml_mir_linker::link` + `optimize(Two)` -> `baml_cranelift::compile`
//! -> link `.o` + `libbex2_runtime.a` via `cc` -> execute native binary.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_bcu::{FuncId, FuncKey, mir::OptLevel};
use baml_cli::native_link;
use baml_compiler_diagnostics::Severity;
use baml_cranelift::{
    CompileOptions, CompileRoots, NativeObject, PackMode, PackTargetSpec, RuntimeProfile,
    TargetTriple,
};
use baml_db::{
    CheckedWorld, ProjectDatabase, ProjectDiagnostics, SerializedProgram, SourceRootSpec,
};
use baml_mir_linker::LinkedMirProgram;
use baml_tests::engine::TestDbExt;

#[path = "common/corpus_suites.rs"]
mod corpus_suites;

/// Compiles a single-package BAML source string through the full drop-Salsa
/// `.bmeta` + `.bcu` -> `baml_mir_linker::link` + `optimize` pipeline.
fn link_single_package(source: &str, opt: OptLevel) -> LinkedMirProgram {
    let mut db = ProjectDatabase::new();
    let app = db.workspace(Path::new("/cranelift-e2e-app"));
    db.file("main.baml", source);
    decode_and_link(&serialize_world_and_drop_db(db, app), opt)
}

/// Asserts `db` has no error diagnostics, serializes `app`'s world to raw
/// `.bmeta` + `.bcu` artifact bytes and drops `db` before returning.
fn serialize_world_and_drop_db(db: ProjectDatabase, app: SourceRoot) -> SerializedProgram {
    let serialized = {
        let diagnostics = ProjectDiagnostics::collect(&db);
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML fixture should have zero diagnostics:\n{errors:#?}"
        );
        CheckedWorld::check(&diagnostics, app)
            .expect("world checks clean")
            .serialize()
            .expect("serialize the world")
    };
    drop(db);
    serialized
}

/// 100% Salsa-free decoding, MIR linking, and post-link optimization.
fn decode_and_link(serialized: &SerializedProgram, opt: OptLevel) -> LinkedMirProgram {
    serialized
        .decode_and_link(opt, false)
        .expect("MIR link succeeds")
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

/// Locates archive `filename` (`libbex2_runtime.a`, `libstd_<crate>.a`, `libbaml_native_compiler.a`) built by
/// `cargo build --profile fasttest -p bex2_runtime -p baml_native_compiler -p std_* --features bex2_runtime/entry,bex2_runtime/checks`.
fn archive_path(filename: &str) -> PathBuf {
    // Cargo puts test binaries in a folder somewhere below the one for the profile.
    if let Ok(exe) = std::env::current_exe()
        && let Some(archive) = exe
            .ancestors()
            .map(|dir| dir.join(filename))
            .find(|archive| archive.exists())
    {
        return archive;
    }
    let fallback =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/fasttest/{filename}"));
    assert!(
        fallback.exists(),
        "{filename} not found at {} — run unified `cargo build --profile fasttest -p bex2_runtime -p baml_native_compiler -p std_* --features bex2_runtime/entry,bex2_runtime/checks` first",
        fallback.display()
    );
    fallback
}

/// Links `native_obj` against its required `libstd_*.a` archives and
/// `libbex2_runtime.a` in `dir` with the `baml pack --native` linker driver,
/// keeping its symbols, and returns the executable path.
fn link_executable(dir: &Path, name: &str, native_obj: &NativeObject) -> PathBuf {
    let bin_path = dir.join(name);
    let mut std_libs: Vec<PathBuf> = native_obj
        .needed_rust_crates
        .iter()
        .map(|crate_name| archive_path(&format!("lib{crate_name}.a")))
        .collect();
    if native_obj.reaches_runtime_compile {
        std_libs.push(archive_path("libbaml_native_compiler.a"));
    }
    native_link::link_native_artifact(
        native_obj,
        &archive_path("libbex2_runtime.a"),
        &std_libs,
        &native_link::ExtraLinkInputs::default(),
        &bin_path,
        &native_link::host_target_triple(),
        native_link::NativeOutputKind::Executable,
        false,
        native_link::LinkSymbols::Export,
    )
    .unwrap_or_else(|e| panic!("native link failed for `{name}`: {e:#}"));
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

/// `O0` with the checked (slow-path allocation) runtime profile.
const O0_CHECKED: CompileOptions = options(OptLevel::Zero, RuntimeProfile::Checked, false);
/// `O2` with the release runtime profile.
const O2: CompileOptions = options(OptLevel::Two, RuntimeProfile::Release, false);
/// `O2` with the checked (slow-path allocation) runtime profile.
const O2_CHECKED: CompileOptions = options(OptLevel::Two, RuntimeProfile::Checked, false);
/// [`O2`] plus CLIF text.
const O2_CLIF: CompileOptions = options(OptLevel::Two, RuntimeProfile::Release, true);
/// [`O2_CHECKED`] plus CLIF text.
const O2_CHECKED_CLIF: CompileOptions = options(OptLevel::Two, RuntimeProfile::Checked, true);

const fn options(opt_level: OptLevel, profile: RuntimeProfile, emit_clif: bool) -> CompileOptions {
    CompileOptions {
        opt_level,
        profile,
        emit_clif,
        emit_disassembly: false,
    }
}

/// Packs root function `entry_fn` alone, as `display_name`.
fn single(program: &LinkedMirProgram, entry_fn: &str, display_name: &str) -> PackMode {
    PackMode::Single {
        func: find_root_func(program, entry_fn),
        display_name: display_name.to_string(),
    }
}

/// Packs root functions `(entry_fn, name)` as subcommands `name`.
fn subcommands(program: &LinkedMirProgram, commands: &[(&str, &str)]) -> PackMode {
    PackMode::Subcommands(
        commands
            .iter()
            .map(|&(entry_fn, name)| PackTargetSpec {
                func: find_root_func(program, entry_fn),
                display_name: name.to_string(),
                subcommand_name: name.to_string(),
            })
            .collect(),
    )
}

/// Compiles the root package of `program` for the host, packed as `pack`.
fn compile_root(
    program: &LinkedMirProgram,
    pack: Option<&PackMode>,
    options: &CompileOptions,
) -> NativeObject {
    let roots = CompileRoots::root_package(program);
    baml_cranelift::compile(program, &roots, pack, &TargetTriple::host(), options)
        .unwrap_or_else(|e| panic!("baml_cranelift::compile failed: {e:?}"))
}

/// A native executable linked in its own temporary directory.
struct Exe {
    dir: tempfile::TempDir,
    bin: PathBuf,
}

impl Exe {
    /// Links `obj` as executable `name`.
    fn link(name: &str, obj: &NativeObject) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = link_executable(dir.path(), name, obj);
        Self { dir, bin }
    }

    /// The temporary directory holding the executable.
    fn dir(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        run_binary(&self.bin, args, envs)
    }

    /// Runs the executable, asserts it exits 0 and returns its trimmed stdout.
    fn run_ok(&self, args: &[&str], envs: &[(&str, &str)]) -> String {
        let out = self.run(args, envs);
        assert!(
            out.status.success(),
            "binary `{}` failed with status {:?}\nstdout: {}\nstderr: {}",
            self.bin.display(),
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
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
    let obj = compile_root(
        &program,
        Some(&single(&program, entry_fn, entry_fn)),
        &options,
    );
    Exe::link(entry_fn, &obj).run_ok(args, envs)
}

/// Emits one `#[test]` per entry from [`corpus_suites::for_each_corpus_suite`].
macro_rules! emit_cranelift_corpus_suites {
    ($(
        $test:ident:
            root = $root:literal,
            suite = $suite:literal,
            files = [$($file:literal),* $(,)?],
            excludes = [$($exclude:literal),* $(,)?],
            cranelift_excludes = [$($cl_exclude:literal),* $(,)?],
            wasm_excludes = [$($wasm_exclude:literal),* $(,)?],
            cranelift_envs = [$($env:expr),* $(,)?];
    )*) => {
        $(
            #[test]
            fn $test() {
                let summary = run_baml_test_suite_from_root(
                    $root,
                    $suite,
                    &[$($file),*],
                    &[$($exclude,)* $($cl_exclude),*],
                    &[$($env),*],
                );
                eprintln!("{}: {summary}", $suite);
            }
        )*
    };
}

// ============================================================================
// 1. Multi-package globals + $init order (drop-Salsa .bmeta + .bcu)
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

    let serialized = {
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

        serialize_world_and_drop_db(db, app)
    };

    // 100% Salsa-free from here!
    let program = decode_and_link(&serialized, OptLevel::Two);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "multipkg")),
        &O2,
    );

    let exe = Exe::link("multipkg", &obj);
    let out = exe.run(&[], &[]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // BASE=10, LIB_VAL=35, APP_TOTAL=52, b.x=40 => 10000 + 3500 + 52 + 40 = 13592
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "13592");
}

// ============================================================================
// 2. CLI arg parsing (--flag, --json-args, defaults, Subcommands, custom FromJson)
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
    let pack = subcommands(&program, &[("greet", "greet"), ("measure", "measure")]);
    let obj = compile_root(&program, Some(&pack), &O2);

    let exe = Exe::link("cli_app", &obj);

    // (a) Default parameters omitted + --flag value.
    let out1 = exe.run(&["greet", "--name", "Ada"], &[]);
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out1.stdout).trim(), "Adax2.");

    // (b) Explicit flags including bare bool flag `--excited`.
    let out2 = exe.run(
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
    let out3 = exe.run(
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
    let out4 = exe.run(&["measure", "--t", r#"{"c": 25.0}"#, "--scale", "2"], &[]);
    assert!(
        out4.status.success(),
        "custom FromJson failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out4.stdout),
        String::from_utf8_lossy(&out4.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out4.stdout).trim(), "250.0");
}

// ============================================================================
// 3. BAML_GC_STRESS=1 on allocating class/array/string/closure loop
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
        O2_CHECKED,
    );

    // Also verify Release profile under `BAML_GC_STRESS=1`.
    let out_release = compile_and_run_single(src, "main_test", &[], &[("BAML_GC_STRESS", "1")], O2);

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
    prefix: string,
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
        O2_CHECKED,
    );
    assert_eq!(
        out,
        "Hello, a1?|Hey b1!|Hello, c1!|T!other.|T!|\
         Hello, a2?|Hey b2!|Hello, c2!|T!other.|T!|\
         Hello, a3?|Hey b3!|Hello, c3!|T!other.|T!"
    );
}

// ============================================================================
// 4. Byte-for-byte determinism across two parallel compile runs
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
        func: roots.funcs[0],
        display_name: "det".to_string(),
    };
    let target = TargetTriple::host();
    let opts = O2;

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
// 5. Re-entrant BAML -> Rust -> BAML callback GC stress (AnchorSegment chain)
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
            CompileOptions { profile, ..O2 },
        );
        assert_eq!(
            out, "outer_survivor|outer_survivor|22|2|Heavy(0:cb0:cb0_24)|Heavy(9:cb9:cb9_33)",
            "re-entrant GC stress failed for profile {profile:?}"
        );
    }
}

// ============================================================================
// 6. Generic `baml.json.decode<T>`, `@baml.json.OmitNulls`, & custom JSON hooks
// ============================================================================

#[test]
fn e2e_json_decode_generic_omit_nulls_and_structural_hooks() {
    let src = r#"
@baml.json.OmitNulls
class Inner {
    n: int,
    note: string?,

}

class Wrapper {
    inner: Inner,
    extra: int,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            // Exercises `baml._to_json_default` without infinite recursion while
            // still honoring nested fields (and `Inner`'s `@baml.json.OmitNulls`).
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
        O2_CHECKED,
    );
    assert_eq!(out, r#"41|10|{"inner":{"n":41},"extra":10}"#);
}

// ============================================================================
// 7. An uncaught panic ends the process and names the panic on stderr
// ============================================================================

#[test]
fn e2e_uncaught_panics_fail_the_process_and_name_the_panic() {
    let src = r#"
function trigger_div_by_zero(n: int, d: int) -> int throws never {
    n / d
}

function trigger_neg_shift(x: int, s: int) -> int throws never {
    x << s
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let pack = subcommands(
        &program,
        &[("trigger_div_by_zero", "div"), ("trigger_neg_shift", "sh")],
    );
    let exe = Exe::link("uncaught_panics", &compile_root(&program, Some(&pack), &O2));

    for (args, panic) in [
        (&["div", "--n", "10", "--d", "0"][..], "DivisionByZero"),
        (&["sh", "--x", "1", "--s", "-1"][..], "NegativeBitShift"),
    ] {
        let out = exe.run(args, &[]);
        assert!(!out.status.success(), "{panic} must fail the process");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(panic),
            "expected {panic} in stderr, got: {stderr}"
        );
    }
}

// ============================================================================
// 8. Tail-call optimization (`return_call`) + GC stress soundness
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_deep", "main_deep")),
        &O2_CLIF,
    );

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    assert!(
        clif.contains("return_call "),
        "expected Cranelift `return_call` in CLIF for tail-recursive functions"
    );

    let exe = Exe::link("tail_deep", &obj);
    let out = exe.run(&[], &[]);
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
        O2_CHECKED,
    );
    assert_eq!(gc_out, "1425");
}

// ============================================================================
// 9. Unboxed direct calls, defaulted/union params, re-entrant pinned reg, & can_throw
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
        O0_CHECKED,
    );
    assert_eq!(out_o0_stress, expected);

    // Run under O2 + Checked profile + GC stress (exercises pinned reg + re-entrant GC + unboxed ABI).
    let out_stress = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_GC_STRESS", "1")],
        O2_CHECKED,
    );
    assert_eq!(out_stress, expected);

    // Also run under Release profile + inspect CLIF to confirm `tail` call conv and unboxed scalar signatures.
    let program = link_single_package(src, OptLevel::Two);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CLIF,
    );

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

    let exe = Exe::link("unboxed_release", &obj);
    let out = exe.run(&[], &[]);
    assert!(
        out.status.success(),
        "unboxed_release failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

// ============================================================================
// 10. Stack-arg `CallConv::Tail` (>6 int slots) + self-recursive stack-arg `return_call`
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
        O0_CHECKED,
    );
    assert_eq!(out_o0, expected);

    // Run at O2 + Checked profile + GC stress AND verify CLIF emits `return_call`
    // for the >6-slot self-recursive function.
    let program = link_single_package(src, OptLevel::Two);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED_CLIF,
    );

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    assert!(
        clif.contains("return_call "),
        "expected self-recursive `return_call` in CLIF for stack-arg function"
    );

    let exe = Exe::link("stack_arg_tail", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stack_arg_tail failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

// ============================================================================
// 11. `Equals` class hook with unboxed `ret_abi == Bool` + exception path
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED_CLIF,
    );

    let clif = obj.clif.as_deref().expect("CLIF emitted");
    // `CustomKey.eq` keeps boxed class params (4 x i64) and unboxes `bool` return (`-> i8 tail`).
    assert!(
        clif.contains("(i64, i64, i64, i64) -> i8 tail"),
        "expected `(i64, i64, i64, i64) -> i8 tail` signature for `CustomKey.eq` in CLIF"
    );

    let exe = Exe::link("equals_hook", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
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
// 12. Transitive `can_throw` propagation through panic-only leaves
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

/// A blanket impl runs for tuple and function receivers with and without the
/// optimizer: called directly, through the interface and through a bound, and
/// as the bound that selects another impl.
#[test]
fn e2e_blanket_impl_on_tuple_and_function_receivers_o0_and_o2() {
    let src = r#"
interface Label { function label(self) -> string throws never; }
implements<T> Label for T {
    function label(self) -> string throws never { reflect.Type.of<Self>().to_string() }
}

class Box<T> { item: T }
interface Pick { function pick(self) -> string throws never; }
default implements<T> Pick for T { function pick(self) -> string throws never { "default" } }
implements<T extends Label> Pick for Box<T> {
    function pick(self) -> string throws never { "box" }
}

function double(x: int) -> int throws never { x * 2 }
function via(value: Label) -> string throws never { value.label() }
function bound<T extends Label>(value: T) -> string throws never { value.label() }
function pick_via(value: Pick) -> string throws never { value.pick() }

function main_test() -> string throws never {
    let pair = (1, "a");
    let f = double;
    let boxed = Box<(int, string)> { item: pair };
    `${pair.label()};${via(pair)};${bound(pair)}|${f.label()};${via(f)};${bound(f)}|${boxed.pick()};${pick_via(boxed)}`
}
"#;
    let tuple = "(int, string)";
    let function = "(int) -> int throws never";
    let expected = format!("{tuple};{tuple};{tuple}|{function};{function};{function}|box;box");
    for options in [O0_CHECKED, O2_CHECKED] {
        let out = compile_and_run_single(src, "main_test", &[], &[], options);
        assert_eq!(out, expected, "failed at opt={:?}", options.opt_level);
    }
}

// ============================================================================
// 13. Concurrency: `baml.sync.atomic` mutual exclusion, reentrancy, and opposite-order locking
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

    let options = CompileOptions::default();
    let program = link_single_package(src, options.opt_level);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &options,
    );
    let exe = Exe::link("sync_atomic", &obj);
    for envs in [
        &[("BAML_WORKERS", "4")][..],
        &[("BAML_WORKERS", "4"), ("BAML_GC_STRESS", "1")][..],
        &[("BAML_WORKERS", "4"), ("BAML_MIGRATE_STRESS", "1")][..],
    ] {
        let out = exe.run_ok(&[], envs);
        assert_eq!(out, "1000|1000|2000", "failed with envs={envs:?}");
    }
}

// ============================================================================
// 14. Concurrency: 10,000+ spawn/await GC stress & migration stress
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &CompileOptions::default(),
    );

    let exe = Exe::link("stress_10k", &obj);

    // 1. Full 10,000 spawn/await tasks across 8 workers (20 waves x 500 = 10,000 tasks).
    let expected_10k = (20i64 * (500 * 499 / 2)).to_string();
    let out_norm = exe.run(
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
    let out_mig = exe.run(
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
    let out_gc = exe.run(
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
// 15. Concurrency: a call-free loop on a single worker still yields
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn e2e_concurrency_single_worker_cooperative_preemption() {
    let src = r#"
class StopFlag {
    done: bool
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "single_worker_preempt")),
        &CompileOptions::default(),
    );
    let exe = Exe::link("single_worker_preempt", &obj);

    let t0 = std::time::Instant::now();
    let mut child = std::process::Command::new(&exe.bin)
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
// 16. Async I/O (`std_fs` / `std_process`): `needs_io_runtime` gating, `baml.fs`, `baml.sys.shell`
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
    let pure_obj = compile_root(&pure_prog, None, &CompileOptions::default());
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
    let io_obj = compile_root(
        &io_prog,
        Some(&single(&io_prog, "main_test", "main_test")),
        &CompileOptions::default(),
    );
    assert!(
        io_obj.needs_io_runtime,
        "program calling baml.fs/baml.sys.shell must set needs_io_runtime == true"
    );

    let exe = Exe::link("io_test", &io_obj);
    let scratch_file = exe.dir().join("sample.txt");

    let out = exe.run(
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
    let obj = compile_root(
        &prog,
        Some(&single(&prog, "main_test", "main_test")),
        &CompileOptions::default(),
    );

    let exe = Exe::link("correctness_fixes_test", &obj);

    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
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

// ============================================================================
// 17. Native stdlib parity: String, Float, Int, conversions, path, time, regex,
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
        let v = sap.parse<int>("42");
        `${v}`
    } catch (_) {
        baml.errors.ParseError => "sap_parse_err",
    };
    let sap_coerce = {
        let v = sap.coerce<int>(42);
        `${v}`
    } catch (_) {
        baml.errors.ParseError => "sap_coerce_err",
    };
    let sap_parse_err = {
        let _ = sap.parse<int>("not_a_number");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "sap_parse_err",
    };

    `${digest}|${x_det},${c_det},${sys_len}|${a256_ok},${a128_ok},${cc_ok},${xcc_ok},${tamper}|${sap_parse},${sap_coerce},${sap_parse_err}`
}

function main_test() -> string throws never {
    `${test_string()}\n${test_math()}\n${test_path_and_time()}\n${test_regex()}\n${test_crypto_random_sap()}`
}
"#;

    let program = link_single_package(src, OptLevel::Two);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

    assert!(
        !obj.needs_io_runtime,
        "non-I/O stdlib namespaces must NOT require Tokio / async I/O stdlib crates"
    );

    let exe = Exe::link("stdlib_core_parity", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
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
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824|true,true,16|true,true,true,true,dec_fail|42,42,sap_parse_err"
    );
}

// ============================================================================
// 18. Native stdlib parity: toml, yaml, csv, glob, archive (zero Tokio, GC stress)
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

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

#[test]
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn e2e_stdlib_toml_yaml_typed_containers() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let src = r##"
function test_toml_typed_containers() -> string throws never {
    let tbl = baml.toml.Table.parse("nums = [1, 2]\nnested = [[3]]\n[sub]\nflag = true\n") catch (_) {
        baml.toml.ParseError => baml.toml.Table.new(),
    };
    let arr_u: unknown = tbl.get("nums");
    let arr_is = arr_u is baml.toml.Item[];
    let arr_ty = reflect.Type.of_value(arr_u) == reflect.Type.of<baml.toml.Item[]>();

    let items_u: unknown = tbl.items;
    let map_is = items_u is map<string, baml.toml.Item>;
    let map_ty = reflect.Type.of_value(items_u) == reflect.Type.of<map<string, baml.toml.Item>>();

    let nested_len = match (tbl.get("nested")) {
        let outer: baml.toml.Item[] => match (outer[0]) {
            let inner: baml.toml.Item[] => inner.length(),
            _ => -2,
        },
        _ => -1,
    };

    let sub_map_is = match (tbl.get("sub")) {
        let sub: baml.toml.Table => {
            let m: unknown = sub.items;
            m is map<string, baml.toml.Item>
        },
        _ => false,
    };

    `${arr_is}|${arr_ty}|${map_is}|${map_ty}|${nested_len}|${sub_map_is}`
}

function test_yaml_typed_containers() -> string throws never {
    let seq_val = baml.yaml.parse("[1, [2, 3]]") catch (_) {
        baml.yaml.ParseError => null,
    };
    let seq_u: unknown = seq_val;
    let seq_is = seq_u is baml.json.json[];
    let seq_ty = reflect.Type.of_value(seq_u) == reflect.Type.of<baml.json.json[]>();
    let nested_seq_is = match (seq_val) {
        let outer: baml.json.json[] => {
            let inner: unknown = outer[1];
            inner is baml.json.json[]
        },
        _ => false,
    };

    let map_val = baml.yaml.parse("a: [1, 2]\nb:\n  c: 3\n") catch (_) {
        baml.yaml.ParseError => null,
    };
    let map_u: unknown = map_val;
    let map_is = map_u is map<string, baml.json.json>;
    let map_ty = reflect.Type.of_value(map_u) == reflect.Type.of<map<string, baml.json.json>>();
    let nested_ok = match (map_val) {
        let m: map<string, baml.json.json> => {
            let a_u: unknown = m["a"];
            let b_u: unknown = m["b"];
            (a_u is baml.json.json[]) && (b_u is map<string, baml.json.json>)
        },
        _ => false,
    };

    `${seq_is}|${seq_ty}|${nested_seq_is}|${map_is}|${map_ty}|${nested_ok}`
}

function test_sys_and_csv_typed_containers() -> string throws never {
    let args_u: unknown = baml.sys.argv();
    let argv_is = args_u is string[];
    let argv_ty = reflect.Type.of_value(args_u) == reflect.Type.of<string[]>();

    let reader = baml.csv.reader("a,b\n1,2\n") catch (_) {
        baml.csv.Error => baml.sys.panic("csv reader init"),
    };
    let skipped_u: unknown = reader.skipped();
    let skipped_is = skipped_u is baml.csv.Error[];
    let skipped_ty = reflect.Type.of_value(skipped_u) == reflect.Type.of<baml.csv.Error[]>();

    let row_map_ok = match (reader.next() catch (_) { _ => baml.iter.Done {} }) {
        let rec: baml.csv.Record => {
            let m_u: unknown = rec.to_map() catch (_) { baml.csv.Error => map {} };
            (m_u is map<string, string>)
                && (reflect.Type.of_value(m_u) == reflect.Type.of<map<string, string>>())
        },
        _ => false,
    };

    `${argv_is}|${argv_ty}|${skipped_is}|${skipped_ty}|${row_map_ok}`
}

function main_test() -> string throws never {
    `${test_toml_typed_containers()}\n${test_yaml_typed_containers()}\n${test_sys_and_csv_typed_containers()}`
}
"##;

    let program = link_single_package(src, OptLevel::Two);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );
    let bin = link_executable(tmp.path(), "stdlib_toml_yaml_typed_containers", &obj);
    let out = run_binary(&bin, &[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stdlib_toml_yaml_typed_containers failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "expected 3 lines, got:\n{stdout}");
    assert_eq!(lines[0], "true|true|true|true|1|true");
    assert_eq!(lines[1], "true|true|true|true|true|true");
    assert_eq!(lines[2], "true|true|true|true|true");
}

// ============================================================================
// 19. Native stdlib parity: baml.ws (Tokio-backed std_ws WebSocket echo + close)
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

    assert!(
        obj.needs_io_runtime,
        "baml.ws must set needs_io_runtime = true"
    );

    let exe = Exe::link("stdlib_ws_echo", &obj);
    let out = exe.run(&["--url", &url], &[("BAML_GC_STRESS", "1")]);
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

    let exe = Exe::link("trust_me_bro", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "trust_me_bro failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "10");
}

/// The optimizer picks the impl that the run time picks when the two write a
/// union or a recursive alias differently, and still calls the impl directly
/// when no such type is in the way.
#[test]
fn e2e_devirtualize_agrees_with_runtime_on_unions_and_recursive_aliases() {
    use baml_bcu::mir::{Constant, MirFunctionKind, Operand, Terminator};

    let src = r#"
interface Describe {
    function describe(self) -> string throws never;
}

default implements<T> Describe for T {
    function describe(self) -> string throws never { "default" }
}

type A = int | A[];
type B = int | B[];

class Box<T> { value: T }
class Lists<T> { value: T }
class Pair<T, U> { left: T, right: U }
class Rec<T> { value: T }
class Plain<T> { value: T }

implements<T> Describe for Box<T | null> {
    function describe(self) -> string throws never { "nullable" }
}
implements<T> Describe for Lists<(T | null)[]> {
    function describe(self) -> string throws never { "nullables" }
}
implements<T> Describe for Pair<T | null, T> {
    function describe(self) -> string throws never { "pair" }
}
implements Describe for Rec<A> {
    function describe(self) -> string throws never { "recursive" }
}
implements Describe for Plain<int> {
    function describe(self) -> string throws never { "plain" }
}

function show(x: Describe) -> string throws never { x.describe() }

function nullable() -> string throws never { show(Box<int?> { value: 1 }) }
function nullables() -> string throws never { show(Lists<int?[]> { value: [1] }) }
function pair() -> string throws never { show(Pair<int?, int> { left: 1, right: 1 }) }
function recursive() -> string throws never { show(Rec<B> { value: 1 }) }

function plain() -> string throws never { show(Plain<int> { value: 1 }) }
function other_plain() -> string throws never { show(Plain<string> { value: "" }) }
function not_a_union() -> string throws never { show(Box<int> { value: 1 }) }

function main_test() -> string throws never {
    `${nullable()} ${nullables()} ${pair()} ${recursive()} ${plain()} ${other_plain()} ${not_a_union()}`
}
"#;

    for options in [O0_CHECKED, O2_CHECKED] {
        let opt_level = options.opt_level;
        assert_eq!(
            compile_and_run_single(src, "main_test", &[], &[], options),
            "nullable nullables pair recursive plain default default",
            "at {opt_level:?}"
        );
    }

    let program = link_single_package(src, OptLevel::Two);
    let show = find_root_func(&program, "show");
    for name in ["plain", "other_plain", "not_a_union"] {
        let (_, func) = program.func(find_root_func(&program, name));
        let MirFunctionKind::Bytecode(body) = &func.body.kind else {
            panic!("`{name}` should be a bytecode MIR function");
        };
        assert!(
            !body.blocks.iter().any(|block| match &block.terminator {
                Some(Terminator::VirtualCall { .. }) => true,
                // `show` makes the call through the interface: one left
                // here would hide it.
                Some(Terminator::Call {
                    callee: Operand::Constant(Constant::Function(callee)),
                    ..
                }) => *callee == show,
                _ => false,
            }),
            "`{name}` should call its impl directly:\n{body:?}"
        );
    }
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

    let exe = Exe::link("stdlib_heap_op_inline", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
    assert!(
        out.status.success(),
        "stdlib_heap_op_inline failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    // "héllo": 5 chars + 6 UTF-8 bytes + xs.at(1) (20) = 31
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "31");
}

/// A literal type or an enum variant satisfies a bound that its primitive or
/// enum satisfies, to the optimizer as to the run time.
#[test]
fn e2e_devirtualize_agrees_with_runtime_on_literal_and_variant_bounds() {
    use baml_bcu::mir::{Constant, MirFunctionKind, Operand, Terminator};

    let src = r#"
interface Describe {
    function describe(self) -> string throws never;
}

default implements<T> Describe for T {
    function describe(self) -> string throws never { "default" }
}

interface Tag {
    function tag(self) -> string throws never;
}

enum Color { Red, Green }

implements Tag for int {
    function tag(self) -> string throws never { "int" }
}
implements Tag for Color {
    function tag(self) -> string throws never { "color" }
}

class Box<T> { value: T }

implements<T extends Tag> Describe for Box<T> {
    function describe(self) -> string throws never { "tagged" }
}

function show(x: Describe) -> string throws never { x.describe() }

function literal() -> string throws never { show(Box<1> { value: 1 }) }
function variant() -> string throws never { show(Box<Color.Red> { value: Color.Red }) }
function untagged() -> string throws never { show(Box<"a"> { value: "a" }) }

function main_test() -> string throws never {
    `${literal()} ${variant()} ${untagged()}`
}
"#;

    for options in [O0_CHECKED, O2_CHECKED] {
        let opt_level = options.opt_level;
        assert_eq!(
            compile_and_run_single(src, "main_test", &[], &[], options),
            "tagged tagged default",
            "at {opt_level:?}"
        );
    }

    let program = link_single_package(src, OptLevel::Two);
    let show = find_root_func(&program, "show");
    for name in ["literal", "variant", "untagged"] {
        let (_, func) = program.func(find_root_func(&program, name));
        let MirFunctionKind::Bytecode(body) = &func.body.kind else {
            panic!("`{name}` should be a bytecode MIR function");
        };
        assert!(
            !body.blocks.iter().any(|block| match &block.terminator {
                Some(Terminator::VirtualCall { .. }) => true,
                // `show` makes the call through the interface: one left here
                // would hide it.
                Some(Terminator::Call {
                    callee: Operand::Constant(Constant::Function(callee)),
                    ..
                }) => *callee == show,
                _ => false,
            }),
            "`{name}` should call its impl directly:\n{body:?}"
        );
    }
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

    assert!(
        !obj.needs_io_runtime,
        "scalar UnaryOps, union/user operators, baml.sys.argv, baml.json.parse, and Bigint.to_int must stay Tokio-free"
    );

    let exe = Exe::link("scalar_unary_union_ops", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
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
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &O2_CHECKED,
    );

    assert!(
        !obj.needs_io_runtime,
        "all 5 remaining non-host HeapOps and DefaultHasher must stay 100% Tokio-free"
    );

    let exe = Exe::link("remaining_five_heap_ops", &obj);
    let out = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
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
    use std::ffi::c_void;

    use baml_type::{HeadDisplay, TyTemplate};
    use bex2_abi::{StaticProgramMetadata, StaticRuntimeTables};
    use bex2_heap_types::{Object, TypeHead, Value};

    let src = r#"
/// A generic box container.
class Box<T> {
    /// The boxed item.
    value: T

    function describe_with<U>(self) -> string {
        reflect.Type.of<U>().to_string()
    }
}

type Tree = int | Tree[]

class SigOnlyParam {
    x: int
}

class SigOnlyRet {
    y: string
}

interface Container {
    type Item;
    function first(self) -> Self.Item throws never
}

class IntBag {
    items: int[]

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

    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-e2e-app"));
        db.file("main.baml", src);
        db.file("sub/sub.baml", "function sub_helper() -> int { 7 }\n");
        serialize_world_and_drop_db(db, app)
    };
    let linked = decode_and_link(&serialized, OptLevel::Two);
    // Deliberately make ONLY `entry_point`, `phantom`, `sig_only_generic`,
    // `body_reads_first`, `body_reads_second`, `sub_helper`, and `Box.describe_with`
    // compile roots — leaving `non_root_sig_user`, the lambda, `SigOnlyParam`,
    // and `SigOnlyRet` as non-root reachables discovered through MIR!
    let root_pkg = linked.package(linked.root_package);
    let root_names = [
        "entry_point",
        "phantom",
        "sig_only_generic",
        "body_reads_first",
        "body_reads_second",
        "sub_helper",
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
        classes_ptr: bex2_heap_types::AbiMutPtr::null(),
        class_count: 0,
        enums_ptr: bex2_heap_types::AbiMutPtr::null(),
        enum_count: 0,
        variants_ptr: bex2_heap_types::AbiMutPtr::null(),
        variant_count: 0,
        interfaces_ptr: bex2_heap_types::AbiMutPtr::null(),
        interface_count: 0,
        types_ptr: bex2_heap_types::AbiMutPtr::null(),
        type_count: 0,
        funcs_ptr: bex2_heap_types::AbiMutPtr::null(),
        func_count: 0,
        strings_ptr: bex2_heap_types::AbiMutPtr::null(),
        string_count: 0,
        export_type_patches_ptr: bex2_heap_types::AbiPtr::null(),
        export_type_patch_count: 0,
        class_symbol_slots_ptr: bex2_heap_types::AbiPtr::null(),
        enum_symbol_slots_ptr: bex2_heap_types::AbiPtr::null(),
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
    assert_eq!(*eq_iface.has_default_impl(), 1);
    assert_eq!(*eq_iface.is_tuple_compare(), 0);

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
        free_fns.iter().any(
            |bex2_heap_types::MapEntry { key: n, .. }| &*n.name == "phantom"
                && n.namespace.is_empty()
        ),
        "root free_functions should contain bare LocalName(\"\", \"phantom\")"
    );
    assert!(
        free_fns.iter().any(
            |bex2_heap_types::MapEntry { key: n, .. }| &*n.name == "sub_helper"
                && &*n.namespace == "sub"
        ),
        "root free_functions should contain LocalName(\"sub\", \"sub_helper\") without double namespace"
    );
    assert!(
        !free_fns
            .iter()
            .any(|bex2_heap_types::MapEntry { key: n, .. }| n.name.contains("$init")),
        "root free_functions must exclude internal/$init functions"
    );
    let global_slots = unsafe { root_pkg_obj.global_slots.as_slice_unchecked() };
    assert!(
        global_slots
            .iter()
            .any(|bex2_heap_types::MapEntry { key: n, .. }| &*n.name == "GLOBAL_NUM"),
        "root global_slots should contain GLOBAL_NUM"
    );

    unsafe { program.release() };
}

// ============================================================================
// Native runs of `baml_src` test files (via `testing.registry()`)
// ============================================================================

/// Runs a corpus suite from `crates/baml_tests/<root_dir>` under
/// `BAML_GC_STRESS=1` plus `envs` (which override the inherited environment).
fn run_baml_test_suite_from_root(
    root_dir: &str,
    suite_name: &str,
    rel_files: &[&str],
    excludes: &[&str],
    envs: &[(&str, &str)],
) -> String {
    let baml_src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join(root_dir);
    let excludes_literal: String = excludes
        .iter()
        .map(|pat| format!("{pat:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let driver = format!(
        r#"
function __cranelift_run_tests() -> string {{
    let excludes: string[] = [{excludes_literal}];
    let report = testing.registry().run_filtered([], [], [], excludes, 1, 30000, "off");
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

    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-baml-suite"));
        for &rel in rel_files {
            let full = baml_src_root.join(rel);
            let content = std::fs::read_to_string(&full)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
            db.file(rel, &content);
        }
        db.file("__cranelift_test_driver.baml", &driver);
        serialize_world_and_drop_db(db, app)
    };

    let options = CompileOptions::default();
    let program = decode_and_link(&serialized, options.opt_level);
    let obj = compile_root(
        &program,
        Some(&single(
            &program,
            "__cranelift_run_tests",
            "__cranelift_run_tests",
        )),
        &options,
    );

    let exe = Exe::link(suite_name, &obj);
    let envs: Vec<(&str, &str)> = std::iter::once(("BAML_GC_STRESS", "1"))
        .chain(envs.iter().copied())
        .collect();
    let output = exe.run(&[], &envs);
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

corpus_suites::for_each_corpus_suite!(emit_cranelift_corpus_suites);

// Suites that start their own `baml.http.Server`. `wasm_e2e.rs` runs the client
// and SSE ones against an external server instead.
emit_cranelift_corpus_suites! {
    e2e_baml_suite_http_server:
        root = "baml_src",
        suite = "http_server",
        files = ["http_server/http_server.baml", "http_server/http_client.baml"],
        excludes = [],
        cranelift_excludes = [],
        wasm_excludes = [],
        cranelift_envs = [];

    e2e_baml_suite_streaming_sse_primitives:
        root = "baml_src",
        suite = "streaming_sse_primitives",
        files = ["streaming_sse_primitives/streaming_sse_primitives.baml"],
        excludes = [],
        cranelift_excludes = [],
        wasm_excludes = [],
        cranelift_envs = [];
}

/// Runs `baml_src/cleanup/cleanup.baml` at both `-O0` and `-O2` (with
/// `BAML_GC_STRESS=1`) to verify lexical `baml.Cleanup` keep-alive behavior
/// across optimization and inlining tiers.
#[test]
fn e2e_cleanup_keep_alive_o0_and_o2() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    let src = std::fs::read_to_string(root.join("cleanup/cleanup.baml"))
        .expect("read cleanup/cleanup.baml");
    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-cleanup-o0-o2"));
        db.file("cleanup/cleanup.baml", &src);
        let driver = r#"
function __cleanup_o0_o2_driver() -> string {
    let excludes: string[] = [];
    let report = testing.registry().run_filtered([], [], [], excludes, 8, 30000, "off");
    let summary = "passed=" + report.passed.to_string()
        + " failed=" + report.failed.to_string()
        + " total=" + report.total.to_string();
    if (report.total == 0) {
        throw ("NO TESTS DISCOVERED: " + summary);
    }
    if (report.failed > 0) {
        let details = "";
        for (let name in report.failed_names) {
            details = details + "\nFAILED: " + name;
        }
        for (let msg in report.messages) {
            details = details + "\n" + msg;
        }
        throw (summary + details);
    }
    summary
}
"#;
        db.file("__cleanup_o0_o2_driver.baml", driver);
        serialize_world_and_drop_db(db, app)
    };

    for (label, opts) in [("o0", O0_CHECKED), ("o2", O2)] {
        let program = decode_and_link(&serialized, opts.opt_level);
        let obj = compile_root(
            &program,
            Some(&single(
                &program,
                "__cleanup_o0_o2_driver",
                "__cleanup_o0_o2_driver",
            )),
            &opts,
        );
        let exe = Exe::link(&format!("cleanup_keep_alive_{label}"), &obj);
        let output = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
        assert!(
            output.status.success(),
            "cleanup suite failed at {label}:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

// ============================================================================
// Multi-package `reflect.Package.current()` vs `root()`
// ============================================================================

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
    let serialized = {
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
        serialize_world_and_drop_db(db, app)
    };

    let options = CompileOptions::default();
    let program = decode_and_link(&serialized, options.opt_level);
    let obj = compile_root(
        &program,
        Some(&single(&program, "main_test", "main_test")),
        &options,
    );
    let exe = Exe::link("reflect_multipkg", &obj);
    let output = exe.run(&[], &[("BAML_GC_STRESS", "1")]);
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
// Concurrent push/pop on one array from several workers
// ============================================================================

/// Two workers push and pop one array while two others read its last slot. A reader must
/// never see a torn or out-of-range value. Needs several workers, so it stays out of the corpus.
#[test]
fn e2e_concurrent_array_push_pop_and_at_stay_consistent() {
    let src = r#"
function popper(a: int[], n: int) -> int {
    let i = 0;
    while (i < n) {
        let _ = a.push(i);
        let _ = a.pop();
        i += 1;
    }
    0
}

function reader(a: int[], n: int) -> int {
    let bad = 0;
    let i = 0;
    while (i < n) {
        let v = a.at(a.length() - 1 + (i % 2));
        // `null` is fine: the array may shrink between `length()` and `at()`.
        if (v != null && (v < 0 || v >= 40000)) {
            bad += 1;
        }
        i += 1;
    }
    bad
}

function main_test() -> int {
    let shared: int[] = [0];
    let f1 = spawn { popper(shared, 40000) };
    let f2 = spawn { reader(shared, 40000) };
    let f3 = spawn { popper(shared, 40000) };
    let f4 = spawn { reader(shared, 40000) };
    (await f1) + (await f2) + (await f3) + (await f4)
}
"#;
    let out = compile_and_run_single(
        src,
        "main_test",
        &[],
        &[("BAML_WORKERS", "4")],
        CompileOptions::default(),
    );
    assert_eq!(out, "0", "readers saw torn values");
}

#[test]
fn e2e_std_url_tree_shaken_for_plain_string_http_ws() {
    let src = r#"
function make_req() -> string throws never {
    let req = baml.http.Request.from_url("https://example.com/a");
    req.url
}
function do_fetch() -> int throws baml.errors.Io | baml.errors.Timeout {
    let resp = baml.http.fetch("https://example.com/b");
    resp.status_code
}
function do_ws() -> bool throws baml.errors.Io | baml.errors.Timeout {
    let _ws = baml.ws.connect("wss://example.com/ws", {});
    true
}
"#;
    let options = CompileOptions::default();
    let program = link_single_package(src, options.opt_level);
    let roots = CompileRoots::root_package(&program);
    let obj = baml_cranelift::compile(&program, &roots, None, &TargetTriple::host(), &options)
        .expect("baml_cranelift::compile succeeds");
    assert!(
        !obj.needed_rust_crates.contains("std_url"),
        "plain-string callers of baml.http / baml.ws must NOT pull in std_url; got needed_rust_crates = {:?}",
        obj.needed_rust_crates
    );
    assert!(
        !obj.reaches_runtime_compile,
        "programs that do not reach reflect.Package.compile must not link libbaml_native_compiler.a"
    );
}

#[test]
fn e2e_native_compiler_archive_tree_shaken_when_unused() {
    let plain_src = r#"
function add(a: int, b: int) -> int throws never { a + b }
"#;
    let dyn_src = r#"
function build_dyn() -> int {
    let pkg = reflect.Package.compile({ "m.baml": "function f() -> int { 7 }" });
    let f = pkg.get_function<() -> int>("root.f");
    f()
}
"#;
    let options = CompileOptions::default();
    let plain_prog = link_single_package(plain_src, options.opt_level);
    let plain_obj = compile_root(
        &plain_prog,
        Some(&single(&plain_prog, "add", "add")),
        &options,
    );
    assert!(
        !plain_obj.reaches_runtime_compile,
        "plain binary must not require libbaml_native_compiler.a"
    );

    let dyn_prog = link_single_package(dyn_src, options.opt_level);
    let dyn_obj = compile_root(
        &dyn_prog,
        Some(&single(&dyn_prog, "build_dyn", "build_dyn")),
        &options,
    );
    assert!(
        dyn_obj.reaches_runtime_compile,
        "binary calling reflect.Package.compile must set reaches_runtime_compile = true"
    );
    let out =
        Exe::link("dyn_zero_overhead_check", &dyn_obj).run_ok(&[], &[("BAML_GC_STRESS", "1")]);
    assert_eq!(out, "7");
}

#[test]
fn e2e_baml_http_fetch_accepts_a_url_value() {
    use std::io::{Read as _, Write as _};

    // A loopback HTTP/1.1 server in Rust, independent of `baml.http.Server`.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local_addr");
    let server_thread = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_bytes = Vec::with_capacity(1024);
            let mut chunk = [0u8; 512];
            while req_bytes.len() < 8192 {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        req_bytes.extend_from_slice(&chunk[..n]);
                        if req_bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
            let req_line = String::from_utf8_lossy(&req_bytes)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            let body = format!("req={req_line}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let src = format!(
        r#"
function main_test() -> string throws never {{
    let srv_url = baml.url.parse("HTTP://{addr}/hello?q=1") catch (_) {{ _ => baml.sys.panic("srv_url") }};
    let resp = baml.http.fetch(srv_url) catch (_) {{ _ => baml.sys.panic("fetch") }};
    let body = resp.text() catch (_) {{ _ => baml.sys.panic("text") }};
    `${{resp.status_code}}|${{body}}`
}}
"#
    );
    let out = compile_and_run_single(&src, "main_test", &[], &[], CompileOptions::default());
    server_thread.join().expect("server thread");
    assert!(
        out.starts_with("200|req=GET /hello?q=1 HTTP/"),
        "unexpected fetch result: {out}"
    );
}

#[test]
fn e2e_generic_arg_union_match_jump_table() {
    let src = r#"
class Id<T> { raw: int }
class Pair<A, B> { first: int }
class N0 {}
class N1 {}
class N2 {}
class N3 {}
class N4 {}
class N5 {}

type DenseId = Id<N0> | Id<N1> | Id<N2> | Id<N3> | Id<N4> | Id<N5> | Id<int[]> | string
type AnyId = Id<N0> | Id<N1> | Id<N2> | Id<N3> | Id<N4> | Id<N5> | Id<int> | Id<int[]> | string
type AnyPair = Pair<N0, N1> | Pair<N0, N2> | Pair<N0, N3> | Pair<N0, int> | Pair<N1, N1>

function dispatch_dense(x: DenseId) -> int {
    match (x) {
        let i: Id<N0> => i.raw + 10,
        let i: Id<N1> => i.raw + 20,
        let i: Id<N2> => i.raw + 30,
        let i: Id<N3> => i.raw + 40,
        let i: Id<N4> => i.raw + 50,
        let i: Id<N5> => i.raw + 60,
        let i: Id<int[]> => i.raw + 80,
        let s: string => 900,
    }
}

function dispatch_id(x: AnyId) -> int {
    match (x) {
        let i: Id<N0> => i.raw + 10,
        let i: Id<N1> => i.raw + 20,
        let i: Id<N2> => i.raw + 30,
        let i: Id<N3> => i.raw + 40,
        let i: Id<N4> => i.raw + 50,
        let i: Id<N5> => i.raw + 60,
        let i: Id<int> => i.raw + 70,
        let i: Id<int[]> => i.raw + 80,
        let s: string => 900,
    }
}

function dispatch_pair(p: AnyPair) -> int {
    match (p) {
        let x: Pair<N0, N1> => x.first + 1,
        let x: Pair<N0, N2> => x.first + 2,
        let x: Pair<N0, N3> => x.first + 3,
        let x: Pair<N0, int> => x.first + 4,
        let x: Pair<N1, N1> => x.first + 5,
    }
}

class Box<T> { val: int }
type AnyBox = Box<int> | Box<string> | Box<bool> | Box<int | 1> | Box<true | false> | string

function dispatch_box_chain(b: AnyBox) -> int {
    match (b) {
        let x: Box<int> => x.val + 100,
        let x: Box<string> => x.val + 200,
        let x: Box<bool> => x.val + 300,
        _ => 999,
    }
}

function is_int_box_inline(b: AnyBox) -> int {
    match (b) {
        let x: Box<int> => 1,
        _ => 0,
    }
}

function main_test() -> int {
    let dense: DenseId[] = [
        Id<N0> { raw: 1 },
        Id<N1> { raw: 2 },
        Id<N2> { raw: 3 },
        Id<N3> { raw: 4 },
        Id<N4> { raw: 5 },
        Id<N5> { raw: 6 },
        Id<int[]> { raw: 8 },
        "fallback",
    ];
    let total = 0;
    for (let item in dense) {
        total += dispatch_dense(item);
    }
    let ids: AnyId[] = [
        Id<N0> { raw: 1 },
        Id<N1> { raw: 2 },
        Id<N2> { raw: 3 },
        Id<N3> { raw: 4 },
        Id<N4> { raw: 5 },
        Id<N5> { raw: 6 },
        Id<int> { raw: 7 },
        Id<int[]> { raw: 8 },
        "fallback",
    ];
    for (let item in ids) {
        total += dispatch_id(item);
    }
    let pairs: AnyPair[] = [
        Pair<N0, N1> { first: 10 },
        Pair<N0, N2> { first: 20 },
        Pair<N0, N3> { first: 30 },
        Pair<N0, int> { first: 40 },
        Pair<N1, N1> { first: 50 },
    ];
    for (let p in pairs) {
        total += dispatch_pair(p);
    }
    let b_int_union: AnyBox = Box<int | 1> { val: 7 };
    let b_bool_union: AnyBox = Box<true | false> { val: 9 };
    // Equivalent unnormalized unions (`int | 1` == `int`, `true | false` == `bool`)
    // have `canonical_id == 0` and must fall back to `baml_rt_is_type`:
    // dispatch_box_chain: 107 + 309 = 416; inline instanceof: 1 + 0 = 1.
    total += dispatch_box_chain(b_int_union) + dispatch_box_chain(b_bool_union);
    total += is_int_box_inline(b_int_union) + is_int_box_inline(b_bool_union);
    total
}
"#;
    let options = CompileOptions {
        emit_clif: true,
        ..CompileOptions::default()
    };
    let prog = link_single_package(src, options.opt_level);
    let obj = compile_root(
        &prog,
        Some(&single(&prog, "main_test", "main_test")),
        &options,
    );
    let clif = obj.clif.as_deref().expect("emit_clif populates obj.clif");
    assert!(
        clif.contains("br_table"),
        "expected dense generic-arg union match to emit Cranelift br_table:\n{clif}"
    );
    let out = Exe::link("generic_arg_union_match_jump_table", &obj).run_ok(&[], &[]);
    // dense: (11+22+33+44+55+66+88+900) = 1219
    // ids:   (11+22+33+44+55+66+77+88+900) = 1296
    // pairs: (11+22+33+44+55) = 165
    // boxes: (107+309+1+0) = 417
    assert_eq!(out, "3097");
}

#[test]
fn e2e_terminator_unreachable_unwinds_and_runs_defers() {
    use baml_bcu::mir::{MirFunctionKind, Terminator};

    let src = r#"
//baml:trust_me_bro
function unreachable_leaf() -> int throws never {
    `
    bb0: {
        unreachable;
    }
    `
}

enum Color {
    Red
    Green
    Blue
}

function color_code(c: Color) -> int throws never {
    match (c) {
        Color.Red => 1,
        Color.Green => 2,
        Color.Blue => 3,
    }
}

function inner_with_defer(log: string[], hit: bool) -> int throws never {
    defer {
        log.push("inner_defer");
    }
    if (hit) {
        let _ = unreachable_leaf();
    }
    10
}

function run_case(hit: bool) -> string throws never {
    let log: string[] = [];
    let outcome = {
        defer {
            log.push("outer_defer");
        }
        let v = inner_with_defer(log, hit);
        `ok:${v}`
    } catch_all_panics (e) {
        baml.panics.Unreachable => `caught:${e.message}`,
        _ => "caught_other",
    };
    `${outcome}|${log.join(",")}`
}

function main_test() -> string throws never {
    let hit_res = run_case(true);
    let ok_res = run_case(false);
    let colors: Color[] = [Color.Red, Color.Green, Color.Blue];
    let total = 0;
    for (let c in colors) {
        total += color_code(c);
    }
    `${hit_res}||${ok_res}||${total}`
}

function uncaught_unreachable() -> int throws never {
    unreachable_leaf()
}
"#;

    let expected = "caught:unreachable code executed|inner_defer,outer_defer||ok:10|inner_defer,outer_defer||6";

    // Test at O0 (non-inlined leaf: exercises `can_throw` propagation across the
    // call boundary from a `block_unwind = None` leaf) and O2 (inlined directly
    // into `inner_with_defer`: exercises `block_unwind = Some(defer_pad)`).
    for opt in [OptLevel::Zero, OptLevel::Two] {
        let program = link_single_package(src, opt);

        let f_leaf = find_root_func(&program, "unreachable_leaf");
        let (_, leaf_lf) = program.func(f_leaf);
        let MirFunctionKind::Bytecode(leaf_body) = &leaf_lf.body.kind else {
            panic!("unreachable_leaf should be a Bytecode MIR function");
        };
        assert!(
            leaf_body
                .blocks
                .iter()
                .any(|bb| matches!(bb.terminator, Some(Terminator::Unreachable))),
            "expected Terminator::Unreachable in unreachable_leaf at opt={opt:?}"
        );

        let pack = subcommands(
            &program,
            &[("main_test", "main"), ("uncaught_unreachable", "uncaught")],
        );
        let opts = CompileOptions {
            opt_level: opt,
            profile: RuntimeProfile::Release,
            ..CompileOptions::default()
        };
        let obj = compile_root(&program, Some(&pack), &opts);
        let exe = Exe::link(&format!("unreachable_unwind_{opt:?}"), &obj);

        let out = exe.run_ok(&["main"], &[]);
        assert_eq!(out, expected, "unexpected output at opt={opt:?}");

        let uncaught = exe.run(&["uncaught"], &[]);
        assert!(
            !uncaught.status.success(),
            "uncaught Terminator::Unreachable must exit non-zero at opt={opt:?}"
        );
        assert!(
            uncaught.status.code().is_some(),
            "uncaught Terminator::Unreachable must exit cleanly via panic, not crash with signal ({:?}) at opt={opt:?}\nstderr: {}",
            uncaught.status,
            String::from_utf8_lossy(&uncaught.stderr)
        );
        let stderr = String::from_utf8_lossy(&uncaught.stderr);
        assert!(
            stderr.contains("Unreachable") && stderr.contains("unreachable code executed"),
            "expected baml.panics.Unreachable message in stderr at opt={opt:?}, got: {stderr}"
        );
    }
}

/// The array of a `for` loop is released where the loop ends, through the
/// iterator that held it last, unless something else still holds it.
#[test]
fn e2e_dead_array_is_released_where_its_loop_ends() {
    use baml_bcu::mir::MirFunctionKind;
    use baml_mir_linker::escape::{ProgramEscape, Release};

    let releases = |keep: &str, expected: &str| {
        let src = format!(
            r#"
class Kept {{ items: int[] }}
const Sink: Kept = Kept {{ items: [] }};
function main_test() -> int {{
    let xs: int[] = [];
    for (let i = 0; i < 100000; i += 1) {{ xs.push(i); }}
    {keep}
    let sum = 0;
    for (let x in xs) {{ sum += x; }}
    sum + Sink.items.length()
}}
"#
        );
        let program = link_single_package(&src, OptLevel::Two);
        let function = &program.func(find_root_func(&program, "main_test")).1.body;
        let MirFunctionKind::Bytecode(body) = &function.kind else {
            panic!("main_test has a body");
        };
        let releases: Vec<Release> = ProgramEscape::analyze(&program)
            .facts(&program.type_defs, body, function.arity)
            .releases(body)
            .concat();
        let pack = single(&program, "main_test", "main_test");
        let exe = Exe::link("main_test", &compile_root(&program, Some(&pack), &O2));
        assert_eq!(exe.run_ok(&[], &[("BAML_GC_STRESS", "1")]), expected);
        releases
    };
    let released = releases("", "4999950000");
    assert!(
        released
            .iter()
            .any(|release| matches!(release, Release::FieldsOf(_))),
        "{released:?}"
    );
    assert_eq!(releases("Sink.items = xs;", "5000050000"), []);
}

#[test]
fn e2e_typed_wildcard_match_patterns() {
    let src = r#"
interface Named {
    name: string,
}

class Dog {
    name: string,
    bark: int,
    implements Named {}
}

class Cat {
    name: string,
    lives: int,
    implements Named {}
}

class Box {
    value: int | string,
}

function classify_prim(v: int | string) -> int {
    match (v) {
        let _: int => v + 10,
        let _: string => v.length(),
    }
}

function classify_pet(p: Dog | Cat) -> int {
    match (p) {
        let _: Dog => p.bark,
        let _: Cat => p.lives,
    }
}

function classify_iface(x: Named | int) -> int {
    match (x) {
        let _: Named => x.name.length(),
        let _: int => x,
    }
}

function classify_nested(xs: (int | string)[], b: Box) -> int {
    let a = match (xs) {
        [let _: int, ..] => 100,
        _ => 0,
    };
    let c = match (b) {
        Box { value: let _: string } => 200,
        _ => 0,
    };
    a + c
}

function main_test() -> string {
    let _: int = 999;
    let p1 = classify_prim(5);
    let p2 = classify_prim("abc");
    let pet1 = classify_pet(Dog { name: "Rex", bark: 7 });
    let pet2 = classify_pet(Cat { name: "Milo", lives: 9 });
    let if1 = classify_iface(Dog { name: "Spot", bark: 1 });
    let if2 = classify_iface(2);
    let n1 = classify_nested([1, "x"], Box { value: "hi" });
    let n2 = classify_nested(["x", 1], Box { value: 42 });
    `${p1}|${p2}|${pet1}|${pet2}|${if1}|${if2}|${n1}|${n2}`
}
"#;
    let program = link_single_package(src, OptLevel::Two);
    let pack = single(&program, "main_test", "typed_wildcard");
    let obj = compile_root(&program, Some(&pack), &O2);
    let exe = Exe::link("typed_wildcard", &obj);
    assert_eq!(exe.run_ok(&[], &[]), "15|3|7|9|4|2|300|0");
}

/// Built-in pure-BAML `set<T>` (`baml.Set<T>`) and `Array.is_empty()` work
/// end-to-end through the Cranelift AOT compiler without breaking `map.set` or
/// `let set = ...`.
#[test]
fn e2e_builtin_set_and_array_is_empty() {
    let src = r#"
function main_test() -> string {
    let empty_arr: int[] = [];
    let full_arr: int[] = [1, 2];
    let arr_ok = empty_arr.is_empty() && !full_arr.is_empty();

    let a: set<int> = set.new();
    let init_empty = a.is_empty();
    let add1 = a.add(1);
    let add2 = a.add(2);
    let add1_dup = a.add(1);
    let add3 = a.add(3);
    let b = set.from([3, 2, 1]);
    let eq_ok = a == b;

    let c = set.from([2, 3, 4]);
    let u = a.union(c);
    let inter = a.intersection(c);
    let diff = a.difference(c);

    let sum = 0;
    for (let x in u) {
        sum += x;
    }

    let ts: set<reflect.Type> = set.new();
    ts.add(reflect.Type.of<int>());
    ts.add(reflect.Type.of<string>());
    ts.add(reflect.Type.of<int>());

    let m: map<string, int> = {};
    m.set("ok", 7);
    let set = 5;

    `${arr_ok}|${init_empty}|${add1}|${add2}|${add1_dup}|${add3}|${eq_ok}|${sum}|${inter.length()}|${diff.values().join(",")}|${ts.length()}|${m.get("ok") ?? 0}|${set}|${string.from(diff)}`
}
"#;
    let program = link_single_package(src, OptLevel::Two);
    let pack = single(&program, "main_test", "main_test");
    let exe = Exe::link(
        "builtin_set_and_array_is_empty",
        &compile_root(&program, Some(&pack), &O2),
    );
    assert_eq!(
        exe.run_ok(&[], &[]),
        "true|true|true|true|false|true|true|10|2|1|2|7|5|set {1}"
    );
}

/// BEP-104 multi-package runtime E2E on Native: exercises `validate`, `lint`,
/// `audit`, `orders`, `billing`, and `app` with default impls, explicit
/// overrides, UFCS upstream inherent vs `.upcast<I>()`, unrelated explicit vs
/// default `.upcast<I>()`, two default impls `.upcast<I>()`, unconstrained
/// cross-package `<T>`, and erased `unknown`.
#[test]
fn e2e_default_impls_multipackage() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();

    let add_pkg = |db: &mut ProjectDatabase,
                   name: &str,
                   kind: SourceRootKind,
                   deps: Vec<(&str, SourceRoot)>,
                   src: &str|
     -> SourceRoot {
        let dir = PathBuf::from(format!("/bep104-native-e2e/{name}"));
        let root = db
            .add_source_root(
                SourceRootSpec::new(&dir, kind)
                    .named(Name::new(name))
                    .depending_on(
                        deps.into_iter()
                            .map(|(n, r)| Dependency {
                                name: Name::new(n),
                                root: r,
                            })
                            .collect(),
                    ),
            )
            .expect("add_source_root");
        db.add_or_update_file_in(root, &dir.join("main.baml"), src)
            .expect("add_or_update_file_in");
        root
    };

    let validate = add_pkg(
        &mut db,
        "validate",
        SourceRootKind::Dependency,
        vec![],
        r#"
class ValidationError { message: string }
interface Check {
    function check(self) -> ValidationError[] throws never;
}
default implements<T> Check for T {
    function check(self) -> ValidationError[] throws never {
        [ValidationError { message: "validate-default" }]
    }
}
function check_all<T>(v: T) -> ValidationError[] throws never {
    v.upcast<Check>().check()
}
"#,
    );

    let lint = add_pkg(
        &mut db,
        "lint",
        SourceRootKind::Dependency,
        vec![],
        r#"
class Warning { text: string }
interface Check {
    function check(self) -> Warning[] throws never;
}
default implements<T> Check for T {
    function check(self) -> Warning[] throws never {
        [Warning { text: "lint-default" }]
    }
}
"#,
    );

    let audit = add_pkg(
        &mut db,
        "audit",
        SourceRootKind::Dependency,
        vec![],
        r#"
interface MyCheck {
    function check(self) -> bool throws never;
}
"#,
    );

    let orders = add_pkg(
        &mut db,
        "orders",
        SourceRootKind::Dependency,
        vec![("audit", audit)],
        r#"
class Order { id: string }
class CustomOrder {
    id: string,
    function check(self) -> bool throws never { self.id == "ok" }
}
class Invoice {
    id: string,
    implements audit.MyCheck {
        function check(self) -> bool throws never { self.id == "inv" }
    }
}
"#,
    );

    let billing = add_pkg(
        &mut db,
        "billing",
        SourceRootKind::Dependency,
        vec![("validate", validate)],
        r#"
class Money {
    cents: int,
    implements validate.Check {
        function check(self) -> validate.ValidationError[] throws never {
            [validate.ValidationError { message: `money-explicit:${self.cents}` }]
        }
    }
}
"#,
    );

    let app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![
            ("orders", orders),
            ("billing", billing),
            ("validate", validate),
            ("lint", lint),
            ("audit", audit),
        ],
        r#"
function erased_validate(u: unknown) -> string throws never {
    u.upcast<validate.Check>().check()[0].message
}
function erased_lint(u: unknown) -> string throws never {
    u.upcast<lint.Check>().check()[0].text
}
function main_test() -> string throws never {
    let order = orders.Order { id: "o1" };
    let money = billing.Money { cents: 42 };
    let custom = orders.CustomOrder { id: "ok" };
    let inv = orders.Invoice { id: "inv" };

    let r1 = order.upcast<validate.Check>().check()[0].message;
    let r2 = order.upcast<lint.Check>().check()[0].text;
    let r3 = money.upcast<validate.Check>().check()[0].message;
    let r4 = validate.check_all(order)[0].message;
    let r5 = validate.check_all(money)[0].message;
    let r6 = orders.CustomOrder.check(custom);
    let r7 = custom.upcast<validate.Check>().check()[0].message;
    let r8 = inv.upcast<audit.MyCheck>().check();
    let r9 = inv.upcast<validate.Check>().check()[0].message;
    let r10 = erased_validate(order);
    let r11 = erased_validate(money);
    let r12 = erased_lint(money);
    `${r1}|${r2}|${r3}|${r4}|${r5}|${r6}|${r7}|${r8}|${r9}|${r10}|${r11}|${r12}`
}
"#,
    );

    let serialized = serialize_world_and_drop_db(db, app);
    let program = decode_and_link(&serialized, OptLevel::Two);
    let pack = single(&program, "main_test", "default_impls_multipackage");
    let exe = Exe::link(
        "default_impls_multipackage",
        &compile_root(&program, Some(&pack), &O2),
    );
    assert_eq!(
        exe.run_ok(&[], &[]),
        "validate-default|lint-default|money-explicit:42|validate-default|money-explicit:42|true|validate-default|true|validate-default|validate-default|money-explicit:42|lint-default"
    );
}

#[test]
fn e2e_default_impl_generic_bound_on_unknown_and_int() {
    let source = r#"
interface Marker {
    function mark(self) -> string throws never;
}

default implements<T> Marker for T {
    function mark(self) -> string throws never {
        "marked"
    }
}

interface Check {
    function check(self) -> string throws never;
}

class Box<T> {
    value: T,
}

implements<T extends Marker> Check for Box<T> {
    function check(self) -> string throws never {
        `box:${self.value.upcast<Marker>().mark()}`
    }
}

function run_check(c: Check) -> string throws never {
    c.check()
}

function main_test() -> string throws never {
    let u: unknown = 42;
    let b_unknown = Box<unknown> { value: u };
    let b_int = Box<int> { value: 7 };
    let r1 = run_check(b_unknown);
    let r2 = run_check(b_int);
    let impl_u = reflect.Type.of<Box<unknown>>().implements(reflect.Type.of<Check>());
    let impl_i = reflect.Type.of<Box<int>>().implements(reflect.Type.of<Check>());
    `${r1}|${r2}|${impl_u}|${impl_i}`
}
"#;

    let mut db = ProjectDatabase::new();
    let root = db.workspace(Path::new("/default-impl-generic-bound"));
    db.file("main.baml", source);
    let serialized = serialize_world_and_drop_db(db, root);

    // Run at O0 (forces runtime `RuntimeTypeContext::rule_applies` virtual dispatch)
    // and O2 (exercises devirtualize + inlining).
    for (label, opt, cc_opts) in [
        ("default_impl_bound_o0", OptLevel::Zero, &O0_CHECKED),
        ("default_impl_bound_o2", OptLevel::Two, &O2),
    ] {
        let program = decode_and_link(&serialized, opt);
        let pack = single(&program, "main_test", label);
        let exe = Exe::link(label, &compile_root(&program, Some(&pack), cc_opts));
        assert_eq!(
            exe.run_ok(&[], &[]),
            "box:marked|box:marked|true|true",
            "mismatch at {label}"
        );
    }
}

#[test]
fn e2e_inline_functions_multipackage_o0_vs_o2() {
    use std::path::Path;

    use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
    use baml_db::{ProjectDatabase, SourceRootSpec};

    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let add_pkg = |db: &mut ProjectDatabase,
                   name: &str,
                   kind: SourceRootKind,
                   deps: Vec<(&str, SourceRoot)>,
                   src: &str|
     -> SourceRoot {
        let dir = Path::new("/bep105-pkgs").join(name);
        let root = db
            .add_source_root(
                SourceRootSpec::new(&dir, kind)
                    .named(Name::new(name))
                    .depending_on(
                        deps.into_iter()
                            .map(|(n, r)| Dependency {
                                name: Name::new(n),
                                root: r,
                            })
                            .collect(),
                    ),
            )
            .expect("add_source_root");
        db.add_or_update_file_in(root, &dir.join(format!("{name}.baml")), src)
            .expect("add_or_update_file_in");
        root
    };

    let lib_a = add_pkg(
        &mut db,
        "lib_a",
        SourceRootKind::Dependency,
        vec![],
        r#"
// Regular helper containing site tokens: MUST stay pinned to `lib_a` at BOTH -O0 and -O2!
function regular_origin() -> (string, string, reflect.Package) throws never {
    (`${__FILE__}:${__LINE__}:${__FUNCTION__}`, __PACKAGE_NAME__, reflect.Package.current())
}

function lib_a_pkg() -> reflect.Package throws never {
    reflect.Package.current()
}

// Private helper called by an exported `inline function`: works across packages.
function _format_site(tag: string, file: string, line: int, func: string, pkg_name: string, pkg: reflect.Package) -> (string, string, reflect.Package) throws never {
    (`${tag}|${file}:${line}|${func}`, pkg_name, pkg)
}

inline function leaf_site(tag: string) -> (string, string, reflect.Package) throws never {
    _format_site(tag, __FILE__, __LINE__, __FUNCTION__, __PACKAGE_NAME__, reflect.Package.current())
}
"#,
    );

    let lib_b = add_pkg(
        &mut db,
        "lib_b",
        SourceRootKind::Dependency,
        vec![("lib_a", lib_a)],
        r#"
// Cross-package `inline -> inline` wrapper: pre-flattened into `lib_b`'s `.bmeta`
// while keeping site tokens deferred until `app`'s call site!
inline function mid_site(tag: string) -> (string, string, reflect.Package) throws never {
    lib_a.leaf_site(tag)
}
"#,
    );

    let app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![("lib_a", lib_a), ("lib_b", lib_b)],
        r#"
function main_test() -> string throws never {
    let reg = lib_a.regular_origin();
    let expected_inline_line = __LINE__ + 1;
    let inl = lib_b.mid_site("HOP");
    let expected_inl = `HOP|app.baml:${expected_inline_line}|main_test`;
    assert.equal(inl.0, expected_inl);
    assert.equal(inl.1, "app");
    assert.equal(inl.1, __PACKAGE_NAME__);
    assert.equal(inl.2, reflect.Package.current());
    assert.equal(reg.0, "lib_a.baml:4:regular_origin");
    assert.equal(reg.1, "lib_a");
    assert.equal(reg.2, lib_a.lib_a_pkg());
    assert.is_true(reg.2 != reflect.Package.current());
    `${reg.0}@${reg.1}::${inl.0}@${inl.1}`
}
"#,
    );

    let serialized = serialize_world_and_drop_db(db, app);
    let mut outputs = Vec::new();
    let o0_opts = options(OptLevel::Zero, RuntimeProfile::Release, false);
    for (opt, cl_opt, suffix) in [(OptLevel::Zero, &o0_opts, "o0"), (OptLevel::Two, &O2, "o2")] {
        let program = decode_and_link(&serialized, opt);
        let name = format!("inline_multipackage_{suffix}");
        let pack = single(&program, "main_test", &name);
        let exe = Exe::link(&name, &compile_root(&program, Some(&pack), cl_opt));
        outputs.push(exe.run_ok(&[], &[]));
    }
    assert_eq!(
        outputs[0], outputs[1],
        "-O0 and -O2 must produce identical output"
    );
    assert_eq!(
        outputs[0],
        "lib_a.baml:4:regular_origin@lib_a::HOP|app.baml:5|main_test@app"
    );
}

/// True 3-hop transitive inline chain (`app -> lib_b -> lib_a`) where `app`
/// does NOT directly depend on `lib_a`, verifying single-hop pre-flattening in
/// `lib_b`'s `.bmeta` and private helper calls into `lib_a` at `-O0` and `-O2`.
#[test]
fn e2e_inline_functions_three_hop_transitive_no_direct_dep() {
    use std::path::Path;

    use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
    use baml_db::{ProjectDatabase, SourceRootSpec};

    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let add_pkg = |db: &mut ProjectDatabase,
                   name: &str,
                   kind: SourceRootKind,
                   deps: Vec<(&str, SourceRoot)>,
                   src: &str|
     -> SourceRoot {
        let dir = Path::new("/bep105-3hop").join(name);
        let root = db
            .add_source_root(
                SourceRootSpec::new(&dir, kind)
                    .named(Name::new(name))
                    .depending_on(
                        deps.into_iter()
                            .map(|(n, r)| Dependency {
                                name: Name::new(n),
                                root: r,
                            })
                            .collect(),
                    ),
            )
            .expect("add_source_root");
        db.add_or_update_file_in(root, &dir.join(format!("{name}.baml")), src)
            .expect("add_or_update_file_in");
        root
    };

    let lib_a = add_pkg(
        &mut db,
        "lib_a",
        SourceRootKind::Dependency,
        vec![],
        r#"
function _priv_tag(tag: string, file: string, line: int, func: string) -> string throws never {
    `${tag}@${file}:${line}#${func}`
}

inline function leaf_tag(tag: string) -> (string, string, reflect.Package) throws never {
    (_priv_tag(tag, __FILE__, __LINE__, __FUNCTION__), __PACKAGE_NAME__, reflect.Package.current())
}
"#,
    );

    let lib_b = add_pkg(
        &mut db,
        "lib_b",
        SourceRootKind::Dependency,
        vec![("lib_a", lib_a)],
        r#"
inline function mid_tag(tag: string) -> (string, string, reflect.Package) throws never {
    lib_a.leaf_tag(tag)
}
"#,
    );

    // `app` depends ONLY on `lib_b` — NOT `lib_a`!
    let app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![("lib_b", lib_b)],
        r#"
function main_test() -> string throws never {
    let expected_line = __LINE__ + 1;
    let res = lib_b.mid_tag("TRANSITIVE");
    assert.equal(res.0, `TRANSITIVE@app.baml:${expected_line}#main_test`);
    assert.equal(res.1, "app");
    assert.equal(res.2, reflect.Package.current());
    res.0
}
"#,
    );

    let serialized = serialize_world_and_drop_db(db, app);
    let mut outputs = Vec::new();
    let o0_opts = options(OptLevel::Zero, RuntimeProfile::Release, false);
    for (opt, cl_opt, suffix) in [(OptLevel::Zero, &o0_opts, "o0"), (OptLevel::Two, &O2, "o2")] {
        let program = decode_and_link(&serialized, opt);
        let name = format!("inline_3hop_{suffix}");
        let pack = single(&program, "main_test", &name);
        let exe = Exe::link(&name, &compile_root(&program, Some(&pack), cl_opt));
        outputs.push(exe.run_ok(&[], &[]));
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[0], "TRANSITIVE@app.baml:4#main_test");
}
