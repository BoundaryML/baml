//! Adversarial end-to-end programs for the WebAssembly backend's runtime:
//! suspension and resumption at many depths and inside runtime callbacks,
//! collection while tasks are suspended, concurrency, resource limits, and
//! host I/O.
//!
//! Every program runs on the native Cranelift backend. With
//! `BAML_E2E_BACKEND=wasm` it also runs on the wasm backend (see
//! `common/wasm_exec.rs`), and the wasm output must equal the native output
//! where the native backend supports the behavior. Behavior that only exists
//! on wasm (heap and stack limits, the loader) is checked against the
//! expectations in `WASM_BACKEND.md`.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use baml_bcu::mir::OptLevel;
use baml_cranelift::{CompileOptions, CompileRoots, PackMode, TargetTriple};

#[path = "common/aot_link.rs"]
mod aot_link;
#[path = "common/wasm_exec.rs"]
mod wasm_exec;

use aot_link::{find_root_func, link_single_package};

/// The two executables of one program: native always, wasm when enabled.
struct Built {
    _dir: tempfile::TempDir,
    native: PathBuf,
    wasm: Option<PathBuf>,
}

fn runtime_lib(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("current exe");
    let profile_dir = exe
        .parent()
        .and_then(Path::parent)
        .expect("profile dir")
        .to_path_buf();
    let p = profile_dir.join(name);
    assert!(
        p.exists(),
        "{} is missing; build it with crates/baml_cli/tests/build-runtime-lib.sh's cargo command",
        p.display()
    );
    p
}

fn link_native(dir: &Path, name: &str, obj: &baml_cranelift::NativeObject) -> PathBuf {
    let obj_path = dir.join(format!("{name}.o"));
    let bin = dir.join(format!("{name}.native"));
    std::fs::write(&obj_path, &obj.object).expect("write object");
    let mut cmd = Command::new("cc");
    cmd.arg(&obj_path);
    let std_libs: Vec<PathBuf> = obj
        .needed_rust_crates
        .iter()
        .map(|c| runtime_lib(&format!("lib{c}.a")))
        .collect();
    let rt = runtime_lib("libbex2_runtime.a");
    #[cfg(target_os = "linux")]
    {
        cmd.arg("-Wl,--start-group").args(&std_libs).arg(&rt);
        cmd.arg("-Wl,--end-group");
        cmd.args(["-rdynamic", "-lpthread", "-ldl", "-lm"]);
    }
    #[cfg(not(target_os = "linux"))]
    {
        cmd.args(&std_libs).arg(&rt);
    }
    #[cfg(target_os = "macos")]
    if obj.needs_io_runtime {
        cmd.args([
            "-framework",
            "Security",
            "-framework",
            "CoreFoundation",
            "-framework",
            "SystemConfiguration",
        ]);
    }
    cmd.arg("-o").arg(&bin);
    let out = cmd.output().expect("run cc");
    assert!(
        out.status.success(),
        "cc failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    bin
}

/// Compiles `source` with `entry` as the packed entry point, for both
/// backends.
fn build(source: &str, entry: &str) -> Built {
    let program = link_single_package(source, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let fid = find_root_func(&program, entry);
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == fid)
        .expect("entry in roots");
    let pack = PackMode::Single {
        func_index: u32::try_from(func_index).expect("fits"),
        display_name: entry.to_string(),
    };
    let options = CompileOptions::default();
    let native = baml_cranelift::compile(
        &program,
        &roots,
        Some(&pack),
        &TargetTriple::host(),
        &options,
    )
    .expect("native compile");
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().to_path_buf();
    let native_bin = link_native(&dir, entry, &native);
    let wasm = wasm_exec::enabled().then(|| {
        let module = wasm_exec::compile_and_link(&program, &roots, Some(&pack), &options);
        wasm_exec::write_executable(&dir, entry, &module)
    });
    Built {
        _dir: tmp,
        native: native_bin,
        wasm,
    }
}

fn run(bin: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("run program")
}

/// The observable result of a run: exit status, stdout, stderr.
#[derive(Debug, PartialEq, Eq)]
struct Observed {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn observe(out: &Output) -> Observed {
    Observed {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Runs `built` natively and (when enabled) on wasm with `args` and `envs`,
/// asserts both exit successfully with the same output, and returns the
/// trimmed native stdout.
fn run_both(built: &Built, args: &[&str], envs: &[(&str, &str)]) -> String {
    let native = observe(&run(&built.native, args, envs));
    assert_eq!(native.code, Some(0), "native run failed: {native:#?}");
    if let Some(wasm_bin) = &built.wasm {
        let wasm = observe(&run(wasm_bin, args, envs));
        assert_eq!(
            wasm.code,
            Some(0),
            "wasm run failed (native stdout {:?}): {wasm:#?}",
            native.stdout
        );
        assert_eq!(
            wasm.stdout, native.stdout,
            "wasm stdout differs from native"
        );
    }
    native.stdout.trim().to_string()
}

/// Builds `source` and checks that both backends print `expected`, with and
/// without collector stress.
fn check(source: &str, entry: &str, args: &[&str], expected: &str) {
    let built = build(source, entry);
    for envs in [&[][..], &[("BAML_GC_STRESS", "1")][..]] {
        let out = run_both(&built, args, envs);
        assert_eq!(out, expected, "envs={envs:?}");
    }
}

/// Builds `source` and checks that both backends print the same output, with
/// and without collector stress; returns it.
fn check_same(source: &str, entry: &str, args: &[&str]) -> String {
    let built = build(source, entry);
    let plain = run_both(&built, args, &[]);
    let stressed = run_both(&built, args, &[("BAML_GC_STRESS", "1")]);
    assert_eq!(plain, stressed, "output changes under BAML_GC_STRESS");
    plain
}

/// Runs `built` natively (which must exit 0) and, when enabled, on wasm, and
/// returns the trimmed wasm stdout (or `None` when wasm is disabled). For
/// behavior whose limits differ between the backends.
fn run_wasm_only(built: &Built, args: &[&str]) -> Option<Observed> {
    let native = observe(&run(&built.native, args, &[]));
    assert_eq!(native.code, Some(0), "native run failed: {native:#?}");
    built
        .wasm
        .as_ref()
        .map(|wasm| observe(&run(wasm, args, &[])))
}

// ── Concurrency ─────────────────────────────────────────────────────────────

/// `race` and `any` over futures that have all settled report the one that
/// settled first, not the first in array order. Regression: both backends
/// returned `third|third`.
#[test]
fn race_and_any_report_the_first_settled_future() {
    check(RACE_SETTLED, "main", &[], "first|first");
}

const RACE_SETTLED: &str = RACE_SRC;

/// A task spinning in a `while` loop yields to a sleeper.
#[test]
fn loop_spinner_is_preempted() {
    check(PREEMPT_LOOP, "main", &[], "woke|true");
}

/// A task spinning by tail recursion (no loop back edge) yields to a sleeper.
/// Regression: on wasm the spinner never yielded and the program hung.
#[test]
fn tail_recursive_spinner_is_preempted() {
    check(PREEMPT_TAIL, "main", &[], "woke|true");
}

/// Spawned tasks, nested spawns, awaiting completed, failed, and cancelled
/// futures twice, and timers with equal deadlines.
#[test]
fn many_tasks_with_nested_spawns_failures_and_cancellation() {
    let out = check_same(CONC, "main", &["--count", "3000"]);
    assert!(out.ends_with("|-1|-2|-3|-3|0,1,2,3,4"), "{out}");
}

/// 10000 tasks sleeping at once. Regression: on wasm this took time
/// quadratic in the task count (4.4 s for 10000, 15 s for 15000), and once
/// the task stacks had used up linear memory the next allocation trapped.
/// About 14000 tasks can be suspended at once with the default 256 KiB task
/// stack in a 4 GiB memory.
#[test]
fn ten_thousand_sleeping_tasks() {
    let built = build(MANY_TASKS, "main");
    assert_eq!(run_both(&built, &["--n", "10000"], &[]), "49995000");
}

/// Running out of task stacks on wasm is a clean uncaught error, not a trap.
#[test]
fn exhausting_task_stacks_is_a_clean_error_on_wasm() {
    let built = build(MANY_TASKS, "main");
    let Some(wasm) = &built.wasm else { return };
    let out = observe(&run(wasm, &["--n", "50000"], &[]));
    assert_ne!(out.code, Some(0), "{out:#?}");
    assert!(
        out.stderr.contains("failed to allocate task stack") && !out.stderr.contains("trapped"),
        "{out:#?}"
    );
}

// ── Suspension ──────────────────────────────────────────────────────────────

/// Class hooks (`to_string`, `equals`, `hash`, `compare`, `to_json`) that
/// suspend, called from interpolation, printing, sorting, structural
/// equality, and JSON encoding, with many kinds of live values.
#[test]
fn hooks_that_suspend() {
    check_same(HOOKS_AWAIT, "main", &[]);
}

/// Suspension at the bottom of recursion with live values in every frame,
/// and an exception thrown after resuming and caught many frames up.
#[test]
fn deep_suspension_and_throw_after_resume() {
    check(
        DEEP_SUSPEND,
        "main",
        &["--depth", "150"],
        "1|5050|11325|kept:-1|kept:-1",
    );
}

/// 200 tasks suspended at depth 28 with ints, floats, strings, maps,
/// closures, and bigints live in every frame while other tasks allocate,
/// and old objects mutated to point at young ones after resuming.
#[test]
fn collection_while_tasks_are_suspended() {
    check(
        GC_SUSPENDED,
        "main",
        &["--tasks", "200", "--depth", "28"],
        "163416|120000|200|200",
    );
}

// ── Limits ──────────────────────────────────────────────────────────────────

/// Unbounded recursion raises a catchable `StackOverflow` for every frame
/// shape, before the wasm engine's own stack overflows (which would trap the
/// module). Native has deeper limits, so only the wasm output is checked;
/// native must still exit cleanly.
#[test]
fn stack_overflow_is_catchable_for_every_frame_shape() {
    let shapes = build(REC_SHAPES, "main");
    for kind in ["closure", "method", "tostr"] {
        if let Some(out) = run_wasm_only(&shapes, &["--n", "100000", "--kind", kind]) {
            assert_eq!(
                (out.code, out.stdout.trim()),
                (Some(0), "-1"),
                "{kind}: {out:#?}"
            );
        }
    }
    for (name, source) in [
        ("small", DOWN.to_string()),
        (
            "100 int locals",
            wide_recursion(100, "n * {i} + {i}", "v{i}"),
        ),
        (
            "100 string locals",
            wide_recursion(100, "`s{i}_${{n}}`", "v{i}.length()"),
        ),
    ] {
        let built = build(&source, "main");
        if let Some(out) = run_wasm_only(&built, &["--n", "1000000"]) {
            assert_eq!(
                (out.code, out.stdout.trim()),
                (Some(0), "-1"),
                "{name}: {out:#?}"
            );
        }
    }
}

/// The task-stack limit is not far below what a small frame needs: 1000
/// levels of a one-argument function fit in the default task stack.
#[test]
fn moderate_recursion_fits_the_default_task_stack() {
    check(DOWN, "main", &["--n", "1000"], "1000");
}

/// A recursive function with `count` locals live across the call.
fn wide_recursion(count: usize, init: &str, use_expr: &str) -> String {
    use std::fmt::Write as _;
    let mut s =
        String::from("function f(n: int) -> int {\n    if (n == 0) {\n        return 0;\n    }\n");
    let mut uses = Vec::new();
    for i in 0..count {
        let init = init
            .replace("{i}", &i.to_string())
            .replace("{{", "{")
            .replace("}}", "}");
        writeln!(s, "    let v{i} = {init};").unwrap();
        uses.push(use_expr.replace("{i}", &i.to_string()));
    }
    let sum = uses.join(" + ");
    writeln!(
        s,
        "    let r = f(n - 1);\n    r + 1 + ({sum}) - ({sum})\n}}"
    )
    .unwrap();
    s.push_str(
        "function main(n: int) -> string {\n    let r = f(n) catch_all_panics (e) {\n        let s: baml.panics.StackOverflow => -1,\n        _ => -2,\n    };\n    `${r}`\n}\n",
    );
    s
}

/// Exhausting the collected heap on wasm traps the module (a Rust panic
/// aborts), but the host error names the cause instead of only
/// `unreachable`. Native does not bound its heap.
#[test]
fn heap_exhaustion_trap_reports_its_cause_on_wasm() {
    let built = build(HEAP_FILL, "main");
    let Some(wasm) = &built.wasm else { return };
    let out = observe(&run(wasm, &["--n", "10000000"], &[]));
    assert_ne!(out.code, Some(0), "{out:#?}");
    assert!(
        out.stderr.contains("the wasm runtime trapped") && out.stderr.contains("exhausted"),
        "{out:#?}"
    );
}

/// Open: a recursive function with 300 string values live across the call
/// compiles natively but exceeds the engine's function-body size limit on
/// wasm (`function body size count exceeds limit`), because every live value
/// is spilled and reloaded at every allocation site.
#[test]
#[ignore = "open: wasm function body exceeds the engine limit (see WASM_BACKEND.md, Open issues)"]
fn open_repro_function_with_300_live_values_exceeds_body_size_limit() {
    let source = wide_recursion(300, "`s{i}_${{n}}`", "v{i}.length()");
    let built = build(&source, "main");
    assert_eq!(run_both(&built, &["--n", "3"], &[]), "3");
}

// ── Host I/O ────────────────────────────────────────────────────────────────

/// File system operations and their errors match between the native file
/// system and the wasm virtual file system.
#[test]
fn file_system_operations_match_native() {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().to_str().expect("utf-8 path");
    let built = build(FS_OPS, "main");
    let out = run_both(&built, &["--base", base], &[]);
    assert!(out.ends_with("big=1600000|1600000\nrmall=false"), "{out}");
}

/// Output from many tasks, a large write, and non-ASCII text reaches stdout
/// and stderr in full on both backends.
#[test]
fn printing_from_many_tasks() {
    let built = build(PRINTS, "main");
    let native = observe(&run(&built.native, &["--n", "30"], &[]));
    assert_eq!(native.code, Some(0), "{native:#?}");
    let sorted = |s: &str| {
        let mut v: Vec<String> = s.lines().map(str::to_string).collect();
        v.sort();
        v
    };
    if let Some(wasm) = &built.wasm {
        let wasm = observe(&run(wasm, &["--n", "30"], &[]));
        assert_eq!(wasm.code, Some(0), "{wasm:#?}");
        assert_eq!(sorted(&wasm.stdout), sorted(&native.stdout));
        assert_eq!(sorted(&wasm.stderr), sorted(&native.stderr));
    }
    assert!(native.stdout.ends_with("sum 435\ndone\n"), "{native:#?}");
}

// ── Programs ────────────────────────────────────────────────────────────────

const RACE_SRC: &str = r##"
function main() -> string {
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
    baml.sys.sleep(baml.time.Duration.from_milliseconds(80));
    let winner = await baml.future.race([f1, f2, f3]);
    let any_winner = await baml.future.any([f1, f3, f2]);
    `${winner}|${any_winner}`
}
"##;

const PREEMPT_LOOP: &str = r##"
class Flag {
    done: bool,
    spins: int,
}

function spin(flag: Flag) -> int {
    let n = 0;
    while (!flag.done) {
        n += 1;
    }
    flag.spins = n;
    n
}

function main() -> string {
    let flag = Flag { done: false, spins: 0 };
    let spinner = spawn { spin(flag) };
    let sleeper = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
        flag.done = true;
        "woke"
    };
    let w = await sleeper;
    let n = await spinner;
    `${w}|${n > 0}`
}
"##;

const PREEMPT_TAIL: &str = r##"
class Flag {
    done: bool,
}

function spin(flag: Flag, n: int) -> int {
    if (flag.done) {
        return n;
    }
    spin(flag, n + 1)
}

function spin_nontail(flag: Flag, n: int) -> int {
    if (flag.done || n > 100000) {
        return n;
    }
    1 + spin_nontail(flag, n + 1) - 1
}

function main() -> string {
    let flag = Flag { done: false };
    let spinner = spawn { spin(flag, 0) };
    let sleeper = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
        flag.done = true;
        "woke"
    };
    let w = await sleeper;
    let n = await spinner;
    `${w}|${n > 0}`
}
"##;

const CONC: &str = r##"
class Box {
    v: int,
    s: string,
}

function worker(n: int) -> Box {
    let b = Box { v: n, s: `w${n}` };
    if (n % 3 == 0) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(n % 7));
    }
    let sub = spawn {
        let inner = Box { v: n * 2, s: "in" };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
        inner.v
    };
    b.v = b.v + (await sub);
    b
}

function failing(n: int) -> int throws string {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    if (n % 2 == 0) {
        throw `fail${n}`;
    }
    n
}

function main(count: int) -> string {
    let futs: baml.future.Future<Box, never>[] = [];
    let i = 0;
    while (i < count) {
        let n = i;
        futs.push(spawn { worker(n) });
        i += 1;
    }
    let total = 0;
    for (let f in futs) {
        let b = await f;
        total += b.v;
    }
    // Await already-completed futures again.
    let again = (await futs[0]).v + (await futs[count - 1]).v;

    // Failed futures, awaited twice.
    let ff = spawn { failing(2) };
    let r1 = (await ff) catch (e) { _ => -1 };
    let r2 = (await ff) catch (e) { _ => -2 };

    // Cancelled future awaited after completion of cancellation.
    let cf = spawn {
        baml.sys.sleep(baml.time.Duration.from_seconds(10));
        1
    };
    let _ = cf.cancel();
    let r3 = (await cf) catch_all_panics (e) {
        let c: baml.panics.Cancelled => -3,
        _ => -4,
    };
    let r4 = (await cf) catch_all_panics (e) {
        let c: baml.panics.Cancelled => -3,
        _ => -4,
    };

    // Timers with equal deadlines complete in spawn order? (race picks first)
    let order: string[] = [];
    let ts: baml.future.Future<int, never>[] = [];
    let k = 0;
    while (k < 5) {
        let kk = k;
        ts.push(spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
            order.push(`${kk}`);
            kk
        });
        k += 1;
    }
    let _ = await baml.future.all(ts);

    order.sort();
    `${total}|${again}|${r1}|${r2}|${r3}|${r4}|${order.join(",")}`
}
"##;

const MANY_TASKS: &str = r##"
function main(n: int) -> string {
    let futs: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < n) {
        let k = i;
        futs.push(spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
            k
        });
        i += 1;
    }
    let s = 0;
    for (let f in futs) {
        s += await f;
    }
    `${s}`
}
"##;

const HOOKS_AWAIT: &str = r##"
class Slow {
    id: int,
    tag: string,
    implements baml.ToString {
        function to_string(self) -> string {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            let parts: string[] = [];
            let k = 0;
            while (k < 4) {
                parts.push(`${self.tag}${self.id + k}`);
                k += 1;
            }
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
            `S(${parts.join(",")})`
        }
    }
}

class Key {
    id: int,
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
            self.id.hash(state);
        }
    }
    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
            self.id.cmp(other.id)
        }
    }
}

class J {
    v: int,
    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
            let base = baml._to_json_default(self);
            base
        }
    }
}

function hd<T extends baml.ops.Equals>(v: T) -> int {
    let h = baml.hash.DefaultHasher.new();
    v.hash(h);
    h.finish()
}

function main() -> string {
    let i = 41;
    let fl = 2.5;
    let bo = true;
    let st = "pre" + "fix";
    let arr = [1, 2, 3];
    let m: map<string, int> = { "k": 9 };
    let big = 12345678901234567890123n;
    let clo = (x: int) -> int { x + i };
    let h = Slow { id: 3, tag: "t" };
    let r1 = `${h}`;
    let r2 = h.to_string();
    baml.io.println(`print:${h}`);
    let keys = [Key { id: 5 }, Key { id: 1 }, Key { id: 3 }, Key { id: 2 }].sort();
    let eq = baml._equals_structural_default(Key { id: 7 }, Key { id: 7 });
    let hh = hd(Key { id: 7 }) == hd(Key { id: 7 });
    let js = baml.json.stringify([J { v: 1 }, J { v: 2 }]);
    let shows = [Slow { id: 1, tag: "a" }, Slow { id: 2, tag: "b" }];
    let joined = `${shows[0]}+${shows[1]}`;
    `${i}|${fl}|${bo}|${st}|${arr.length()}|${m.get("k") ?? 0}|${big}|${clo(1)}|${r1}|${r2}|${keys[0].id}${keys[1].id}${keys[2].id}${keys[3].id}|${eq}|${hh}|${js}|${joined}`
}
"##;

const DEEP_SUSPEND: &str = r##"
class Node {
    v: int,
    next: Node?,
}

function rec(n: int, acc: Node?, s: string, f: float) -> int {
    if (n == 0) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        let total = 0;
        let cur = acc;
        while (cur != null) {
            total += cur.v;
            cur = cur.next;
        }
        return total;
    }
    let local_arr = [n, n * 2];
    let local_s = s + ".";
    let node = Node { v: n, next: acc };
    if (n % 17 == 0) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
    }
    let r = rec(n - 1, node, local_s, f + 0.5);
    r + local_arr[1] - local_arr[0] - n + local_s.length() - s.length() - 1
}

function thrower(n: int) -> int throws string {
    let keep = [n, n + 1];
    if (n == 0) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        throw "bottom";
    }
    let r = thrower(n - 1);
    r + keep[0]
}

function catcher(depth: int) -> string {
    let a = "kept";
    let r = thrower(depth) catch (e) {
        _ => -1,
    };
    `${a}:${r}`
}

function main(depth: int) -> string {
    let a = rec(1, null, "", 0.0);
    let b = rec(100, null, "", 0.0);
    let c = rec(depth, null, "", 0.0);
    let d = catcher(1);
    let e = catcher(depth);
    `${a}|${b}|${c}|${d}|${e}`
}
"##;

const GC_SUSPENDED: &str = r##"
class Rec {
    id: int,
    name: string,
    data: int[],
    child: Rec?,
}

class Holder {
    items: Rec[],
}

function deep(n: int, id: int, g: Holder) -> int {
    let mine = Rec { id: id * 1000 + n, name: `r${id}_${n}`, data: [n, id, n + id], child: null };
    let f = 1.5 * n;
    let m: map<string, int> = { "a": n, "b": id };
    let clo = (x: int) -> int { x + n + id };
    let big = 1000000000000000000000n * n;
    if (n == 0) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(id % 5 + 1));
        // Old object pointing at a young one, created after resume.
        g.items.push(Rec { id: id, name: "young", data: [1, 2, 3], child: mine });
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        return mine.data[2] + clo(0) - n - id;
    }
    let below = deep(n - 1, id, g);
    let check = (mine.id == id * 1000 + n) && (mine.name == `r${id}_${n}`) && (m.get("a") ?? -1) == n
        && (m.get("b") ?? -1) == id && f == 1.5 * n && clo(1) == 1 + n + id && big == 1000000000000000000000n * n;
    if (!check) {
        baml.sys.panic(`corrupt at ${id}/${n}`);
    }
    below + mine.data[0]
}

function churn(rounds: int) -> int {
    let total = 0;
    let r = 0;
    while (r < rounds) {
        let junk: string[] = [];
        let k = 0;
        while (k < 200) {
            junk.push(`junk_${r}_${k}`);
            k += 1;
        }
        total += junk.length();
        if (r % 10 == 0) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(0));
        }
        r += 1;
    }
    total
}

function main(tasks: int, depth: int) -> string {
    let g = Holder { items: [] };
    // Promote g by surviving some collections.
    baml.sys.collect_garbage();
    let futs: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < tasks) {
        let id = i;
        let d = depth + (i % 7) * 3;
        futs.push(spawn { deep(d, id, g) });
        i += 1;
    }
    let c1 = spawn { churn(300) };
    let c2 = spawn { churn(300) };
    let sum = 0;
    for (let f in futs) {
        sum += await f;
    }
    let ch = (await c1) + (await c2);
    let young_ok = 0;
    for (let it in g.items) {
        match (it.child) {
            let c: Rec => {
                if (c.data[1] == it.id) {
                    young_ok += 1;
                }
            },
            null => {},
        }
    }
    `${sum}|${ch}|${g.items.length()}|${young_ok}`
}
"##;

const REC_SHAPES: &str = r##"
class Tree {
    v: int,
    kids: Tree[],
    implements baml.ToString {
        function to_string(self) -> string {
            if (self.kids.length() == 0) {
                return `${self.v}`;
            }
            `(${self.v} ${self.kids[0]})`
        }
    }
}

function chain(n: int) -> Tree {
    let t = Tree { v: 0, kids: [] };
    let i = 1;
    while (i <= n) {
        t = Tree { v: i, kids: [t] };
        i += 1;
    }
    t
}

function via_closure(n: int, f: (int) -> int) -> int {
    if (n == 0) {
        return 0;
    }
    1 + f(n - 1)
}

function clo(n: int) -> int {
    let g = (k: int) -> int { clo(k) };
    via_closure(n, g)
}

class Ctr {
    v: int,
    function down(self, n: int) -> int {
        if (n == 0) {
            return self.v;
        }
        1 + self.down(n - 1)
    }
}

function main(n: int, kind: string) -> string {
    let r = {
        if (kind == "tostr") {
            `${chain(n)}`.length()
        } else if (kind == "json") {
            baml.json.stringify(chain(n)).length()
        } else if (kind == "closure") {
            clo(n)
        } else if (kind == "method") {
            Ctr { v: 0 }.down(n)
        } else {
            -3
        }
    } catch_all_panics (e) {
        let s: baml.panics.StackOverflow => -1,
        _ => -2,
    };
    `${r}`
}
"##;

const DOWN: &str = r##"
function down(n: int) -> int {
    if (n == 0) {
        0
    } else {
        1 + down(n - 1)
    }
}

function main(n: int) -> string {
    let r = down(n) catch_all_panics (e) {
        let s: baml.panics.StackOverflow => -1,
        _ => -2,
    };
    `${r}`
}
"##;

const HEAP_FILL: &str = r##"
class Cell {
    a: int,
    b: int,
    next: Cell?,
}

function main(n: int) -> string {
    let head: Cell? = null;
    let i = 0;
    let r = {
        while (i < n) {
            head = Cell { a: i, b: i, next: head };
            i += 1;
        }
        "done"
    } catch_all_panics (e) {
        _ => `panic at ${i}: ${e}`,
    };
    `${r}`
}
"##;

const FS_OPS: &str = r##"
function r(label: string, f: () -> string throws baml.errors.Io | baml.errors.ParseError | baml.errors.InvalidArgument) -> string {
    let v = f() catch (e) {
        let io: baml.errors.Io => "Io",
        let p: baml.errors.ParseError => "ParseError",
        let a: baml.errors.InvalidArgument => "InvalidArgument",
    };
    `${label}=${v}`
}

function main(base: string) -> string {
    let d = `${base}/t`;
    let out: string[] = [];
    out.push(r("mkdir", () -> string { baml.fs.mkdir(`${d}/a/b`, baml.fs.MkdirOptions { recursive: true }); "ok" }));
    out.push(r("mkdir_again", () -> string { baml.fs.mkdir(`${d}/a/b`, baml.fs.MkdirOptions { recursive: false }); "ok" }));
    out.push(r("mkdir_noparent", () -> string { baml.fs.mkdir(`${d}/x/y`, baml.fs.MkdirOptions { recursive: false }); "ok" }));
    out.push(r("write", () -> string { `${baml.fs.write(`${d}/a/f.txt`, "hello")}` }));
    out.push(r("read", () -> string { baml.fs.read(`${d}/a/f.txt`) }));
    out.push(r("size", () -> string { `${baml.fs.size(`${d}/a/f.txt`)}` }));
    out.push(r("exists", () -> string { `${baml.fs.exists(`${d}/a/f.txt`)}|${baml.fs.exists(`${d}/nope`)}` }));
    out.push(r("read_missing", () -> string { baml.fs.read(`${d}/nope`) }));
    out.push(r("read_dir_as_file", () -> string { baml.fs.read(`${d}/a`) }));
    out.push(r("bad_utf8", () -> string {
        let _ = baml.fs.write_bytes(`${d}/bin`, uint8array.from_array([255, 254, 0, 65]));
        baml.fs.read(`${d}/bin`)
    }));
    out.push(r("append", () -> string {
        let f = baml.fs.open(`${d}/a/f.txt`, "a");
        let _ = f.write(" world");
        f.close();
        baml.fs.read(`${d}/a/f.txt`)
    }));
    out.push(r("seek", () -> string {
        let f = baml.fs.open(`${d}/a/f.txt`, "r+");
        let p = f.seek_from("start", 6);
        let _ = f.write("W");
        let e = f.seek_from("end", 0);
        f.close();
        `${p}|${e}|${baml.fs.read(`${d}/a/f.txt`)}`
    }));
    out.push(r("read_dir", () -> string {
        let es = baml.fs.read_dir(`${d}/a`);
        let names = es.map((e: baml.fs.DirEntry) -> string { `${e.name}:${e.is_dir}:${e.is_file}` });
        names.sort();
        names.join(",")
    }));
    out.push(r("metadata", () -> string { let m = baml.fs.metadata(`${d}/a`); `${m.is_file}|${m.is_dir}` }));
    out.push(r("rename", () -> string { baml.fs.rename(`${d}/a/f.txt`, `${d}/g.txt`); `${baml.fs.exists(`${d}/a/f.txt`)}|${baml.fs.read(`${d}/g.txt`)}` }));
    out.push(r("rename_missing", () -> string { baml.fs.rename(`${d}/zz`, `${d}/g2.txt`); "ok" }));
    out.push(r("remove_dir_nonempty", () -> string { baml.fs.remove_dir(`${d}/a`); "ok" }));
    out.push(r("remove_file_as_dir", () -> string { baml.fs.remove_dir(`${d}/g.txt`); "ok" }));
    out.push(r("remove_dir_as_file", () -> string { baml.fs.remove(`${d}/a`); "ok" }));
    out.push(r("write_atomic", () -> string { baml.fs.write_atomic(`${d}/at`, "zz".to_utf8()); baml.fs.read(`${d}/at`) }));
    out.push(r("write_into_missing_dir", () -> string { `${baml.fs.write(`${d}/q/r.txt`, "x")}` }));
    out.push(r("dotdot", () -> string { baml.fs.read(`${d}/a/b/../../g.txt`) }));
    out.push(r("open_missing_r", () -> string { let f = baml.fs.open(`${d}/none`, "r"); "opened" }));
    out.push(r("big", () -> string {
        let s = "abcdefgh".repeat(200000);
        let _ = baml.fs.write(`${d}/big`, s);
        let f = baml.fs.open(`${d}/big`, "r");
        let total = 0;
        let chunk = f.read(65536);
        while (chunk != null) {
            total += chunk.length();
            chunk = f.read(65536);
        }
        `${total}|${baml.fs.size(`${d}/big`)}`
    }));
    out.push(r("rmall", () -> string { baml.fs.remove_dir_all(d); `${baml.fs.exists(d)}` }));
    out.join("\n")
}
"##;

const PRINTS: &str = r##"
function main(n: int) -> string {
    let fs: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < n) {
        let k = i;
        fs.push(spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(k % 3));
            baml.io.println(`task ${k}`); baml.io.eprintln(`err ${k}`);
            k
        });
        i += 1;
    }
    // One call per line: on the native backend another worker thread can
    // print between two separate calls, which would split the line.
    baml.io.println("x".repeat(200000));
    baml.io.println("ü€😀 unicode");
    let s = 0;
    for (let f in fs) {
        s += await f;
    }
    baml.io.println(`sum ${s}`);
    "done"
}
"##;
