//! Differential tests of the WebAssembly backend against the native
//! (Cranelift) backend.
//!
//! Each case is a BAML program in `tests/wasm_diff/<name>.baml` whose entry
//! function is `main`. The program is compiled at every MIR optimization
//! level, linked into a native executable, and run; the stdout, stderr, and
//! exit code must equal the checked-in expectation `tests/wasm_diff/<name>.out`
//! at every level. With `BAML_E2E_BACKEND=wasm` the program is also compiled
//! with `baml_wasm`, linked into the runtime module, and run in Node
//! (`common/wasm_exec.rs`), and must give the same result. The optimization
//! level `One` runs with collector stress (`BAML_GC_STRESS=1`) on both
//! backends.
//!
//! `BAML_DIFF_BLESS=1` writes the expectation from the native `One` run.
//!
//! Two more entry points are for exploration and are no-ops unless their
//! variable is set:
//!
//! - `adhoc`: `BAML_DIFF_FILE=<file.baml>` (entry `BAML_DIFF_ENTRY`, default
//!   `main`) prints every backend's outcome and fails on a difference. With
//!   `BAML_DIFF_OUT=<dir>` the outcomes are written there instead and only
//!   the differing lines are printed. With
//!   `BAML_DIFF_VM=1` the bytecode VM (`baml-cli run`) is run too and printed
//!   (not compared: its output format differs).
//! - `corpus_matrix`: `BAML_DIFF_CORPUS=1` runs every namespace of
//!   `baml_src/` (or those named in `BAML_DIFF_NS`, comma-separated) as a test
//!   suite on both backends under collector stress, compares the per-test
//!   pass/fail lists, and writes a report to `BAML_DIFF_REPORT` (default
//!   `target/wasm-diff-corpus.txt`). `BAML_DIFF_VERBOSE=1` prints every
//!   run's whole outcome.

#![allow(clippy::disallowed_methods)] // The harness reads its options from the environment.

use std::{
    collections::BTreeMap,
    io::Read,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use baml_bcu::mir::OptLevel;
use baml_cranelift::{CompileOptions, CompileRoots, PackMode, TargetTriple};
use baml_mir_linker::LinkedMirProgram;

#[path = "common/aot_link.rs"]
mod aot_link;

#[path = "common/wasm_exec.rs"]
mod wasm_exec;

#[path = "common/native_exec.rs"]
mod native_exec;

use aot_link::{find_root_func, link_baml_src_files_with_driver, link_single_package};

const RUN_TIMEOUT: Duration = Duration::from_secs(300);

/// What a program run produced.
#[derive(Clone, PartialEq, Eq)]
struct Outcome {
    /// Exit code, or a description of how the process ended without one.
    status: String,
    stdout: String,
    stderr: String,
}

impl Outcome {
    fn render(&self) -> String {
        format!(
            "status: {}\n--- stdout\n{}--- stderr\n{}",
            self.status, self.stdout, self.stderr
        )
    }
}

impl std::fmt::Debug for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.render())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backend {
    Native,
    Wasm,
}

/// Runs `cmd` with a timeout, capturing its output.
fn run_command(mut cmd: Command) -> Outcome {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn program");
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break Some(status);
        }
        if start.elapsed() > RUN_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    let status = match status {
        None => "timeout".to_string(),
        Some(s) => match s.code() {
            Some(c) => c.to_string(),
            None => {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    format!("signal {:?}", s.signal())
                }
                #[cfg(not(unix))]
                {
                    "killed".to_string()
                }
            }
        },
    };
    Outcome {
        status,
        stdout,
        stderr,
    }
}

fn pack_for(program: &LinkedMirProgram, roots: &CompileRoots, entry: &str) -> PackMode {
    let target_fid = find_root_func(program, entry);
    let func_index = roots
        .funcs
        .iter()
        .position(|&f| f == target_fid)
        .expect("entry in roots");
    PackMode::Single {
        func_index: u32::try_from(func_index).expect("func_index fits u32"),
        display_name: entry.to_string(),
    }
}

/// Compiles `program` for `backend`, links it into an executable in `dir`,
/// and runs it with `envs`. A compile or link failure becomes an outcome with
/// status `compile-error`.
fn build_and_run(
    backend: Backend,
    program: &LinkedMirProgram,
    entry: &str,
    opt: OptLevel,
    dir: &Path,
    envs: &[(&str, &str)],
) -> Outcome {
    let roots = CompileRoots::root_package(program);
    let pack = pack_for(program, &roots, entry);
    let options = CompileOptions {
        opt_level: opt,
        ..CompileOptions::default()
    };
    let name = format!("{entry}_{backend:?}_{opt:?}").to_lowercase();
    let built = std::panic::catch_unwind(AssertUnwindSafe(|| match backend {
        Backend::Native => {
            let obj = baml_cranelift::compile(
                program,
                &roots,
                Some(&pack),
                &TargetTriple::host(),
                &options,
            )
            .map_err(|e| format!("{e:?}"))?;
            Ok(native_exec::link_native_executable(dir, &name, &obj))
        }
        Backend::Wasm => {
            let module = wasm_exec::compile_and_link(program, &roots, Some(&pack), &options);
            Ok::<_, String>(wasm_exec::write_executable(dir, &name, &module))
        }
    }));
    let bin = match built {
        Ok(Ok(bin)) => bin,
        Ok(Err(e)) => return compile_error(e),
        Err(p) => return compile_error(panic_text(&p)),
    };
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir);
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    run_command(cmd)
}

fn compile_error(msg: String) -> Outcome {
    Outcome {
        status: "compile-error".into(),
        stdout: String::new(),
        stderr: msg,
    }
}

fn panic_text(p: &Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "panic".into())
}

const OPT_LEVELS: [OptLevel; 3] = [OptLevel::Zero, OptLevel::One, OptLevel::Two];

fn stress_env(opt: OptLevel) -> &'static [(&'static str, &'static str)] {
    if opt == OptLevel::One {
        &[("BAML_GC_STRESS", "1")]
    } else {
        &[]
    }
}

/// Runs `source` on every selected backend at every optimization level.
fn run_everywhere(source: &str, entry: &str) -> Vec<(String, Outcome)> {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut results = Vec::new();
    for opt in OPT_LEVELS {
        let program = match std::panic::catch_unwind(|| link_single_package(source, opt)) {
            Ok(p) => p,
            Err(p) => panic!("{opt:?}: front end failed: {}", panic_text(&p)),
        };
        let envs = stress_env(opt);
        results.push((
            format!("native {opt:?}"),
            build_and_run(Backend::Native, &program, entry, opt, tmp.path(), envs),
        ));
        if wasm_exec::enabled() {
            results.push((
                format!("wasm {opt:?}"),
                build_and_run(Backend::Wasm, &program, entry, opt, tmp.path(), envs),
            ));
        }
    }
    results
}

fn case_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wasm_diff")
}

/// Line-level diff summary of two texts (first differing lines).
fn diff_lines(expected: &str, actual: &str) -> String {
    let e: Vec<&str> = expected.lines().collect();
    let a: Vec<&str> = actual.lines().collect();
    let mut out = String::new();
    let mut shown = 0;
    for i in 0..e.len().max(a.len()) {
        let (x, y) = (e.get(i).copied(), a.get(i).copied());
        if x != y {
            out.push_str(&format!(
                "  line {}:\n    expected: {}\n    actual:   {}\n",
                i + 1,
                x.unwrap_or("<none>"),
                y.unwrap_or("<none>")
            ));
            shown += 1;
            if shown == 20 {
                out.push_str("  ...\n");
                break;
            }
        }
    }
    out
}

/// Runs case `name` and compares every outcome with the expectation.
fn check_case(name: &str) {
    let dir = case_dir();
    let source = std::fs::read_to_string(dir.join(format!("{name}.baml"))).expect("read case");
    let expected_path = dir.join(format!("{name}.out"));
    let results = run_everywhere(&source, "main");
    let reference = &results
        .iter()
        .find(|(label, _)| label == "native One")
        .expect("native One run")
        .1;
    if std::env::var("BAML_DIFF_BLESS").is_ok_and(|v| v == "1") {
        std::fs::write(&expected_path, reference.render()).expect("write expectation");
    }
    let expected = std::fs::read_to_string(&expected_path).unwrap_or_else(|e| {
        panic!(
            "{} is missing ({e}); run with BAML_DIFF_BLESS=1 to create it",
            expected_path.display()
        )
    });
    let mut failures = String::new();
    for (label, outcome) in &results {
        let actual = outcome.render();
        if actual != expected {
            failures.push_str(&format!(
                "{label} differs from {}:\n{}",
                expected_path.display(),
                diff_lines(&expected, &actual)
            ));
        }
    }
    assert!(failures.is_empty(), "case `{name}`:\n{failures}");
}

macro_rules! diff_cases {
    ($($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                check_case(stringify!($name));
            }
        )*
    };
}

diff_cases!(
    bigint_operators,
    bigint_size_limit,
    classes_and_matches,
    collections,
    control_flow,
    exceptions_and_closures,
    float_operators,
    generics_and_tuples,
    int_operators,
    runtime_hooks,
    strings,
    tail_call_stack_args,
);

// ---------------------------------------------------------------------------
// Exploration: one file
// ---------------------------------------------------------------------------

fn workspace_target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        PathBuf::from,
    )
}

#[test]
fn adhoc() {
    let Some(file) = std::env::var_os("BAML_DIFF_FILE") else {
        return;
    };
    let entry = std::env::var("BAML_DIFF_ENTRY").unwrap_or_else(|_| "main".into());
    let source = std::fs::read_to_string(&file).expect("read BAML_DIFF_FILE");
    let results = run_everywhere(&source, &entry);
    let out_dir = std::env::var_os("BAML_DIFF_OUT").map(PathBuf::from);
    if let Some(dir) = &out_dir {
        let _ = std::fs::create_dir_all(dir);
    }
    let reference = results[0].1.render();
    for (label, outcome) in &results {
        let text = outcome.render();
        if let Some(dir) = &out_dir {
            let _ = std::fs::write(dir.join(format!("{}.txt", label.replace(' ', "_"))), &text);
        }
        eprintln!(
            "===== {label}: status {} stdout {} bytes stderr {} bytes",
            outcome.status,
            outcome.stdout.len(),
            outcome.stderr.len()
        );
        if out_dir.is_none() {
            eprintln!("{text}");
        } else if text != reference {
            eprintln!("{}", diff_lines(&reference, &text));
        }
    }
    if std::env::var("BAML_DIFF_VM").is_ok_and(|v| v == "1") {
        let cli = workspace_target_dir().join("debug/baml-cli");
        let mut cmd = Command::new(cli);
        cmd.args(["run", "--file"])
            .arg(&file)
            .args(["-f", &entry, "--", &entry])
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1");
        let vm = run_command(cmd).render();
        match &out_dir {
            Some(dir) => {
                let _ = std::fs::write(dir.join("vm.txt"), &vm);
                eprintln!("===== vm: written");
            }
            None => eprintln!("===== vm\n{vm}"),
        }
    }
    let first = &results[0].1;
    let differing: Vec<&str> = results
        .iter()
        .filter(|(_, o)| o != first)
        .map(|(l, _)| l.as_str())
        .collect();
    assert!(
        differing.is_empty(),
        "outcomes differ from {}: {differing:?}",
        results[0].0
    );
}

// ---------------------------------------------------------------------------
// Corpus matrix
// ---------------------------------------------------------------------------

const CORPUS_DRIVER: &str = r#"
function __diff_run_tests() -> string {
    let report = testing.registry().run_filtered([], ["::live::", "root.fixtures."], [], [], 1, 60000, [], [], "off", 1.0);
    let lines: string[] = [];
    for (let n in report.passed_names) { lines.push("PASS " + n); }
    for (let n in report.failed_names) { lines.push("FAIL " + n); }
    for (let n in report.tolerated_names) { lines.push("TOLERATED " + n); }
    for (let n in report.skipped_names) { lines.push("SKIPPED " + n); }
    let out = "total=" + report.total.to_string() + " passed=" + report.passed.to_string()
        + " failed=" + report.failed.to_string();
    for (let l in lines.sort()) { out = out + "\n" + l; }
    for (let m in report.messages) { out = out + "\nMESSAGE " + m; }
    out
}
"#;

/// Per-test verdicts parsed from a corpus run.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct SuiteResult {
    summary: String,
    verdicts: BTreeMap<String, String>,
    messages: Vec<String>,
}

fn parse_suite(o: &Outcome) -> Option<SuiteResult> {
    if o.status != "0" {
        return None;
    }
    let mut r = SuiteResult::default();
    for (i, line) in o.stdout.lines().enumerate() {
        if i == 0 {
            r.summary = line.to_string();
        } else if let Some(m) = line.strip_prefix("MESSAGE ") {
            r.messages.push(m.to_string());
        } else if let Some((v, n)) = line.split_once(' ')
            && matches!(v, "PASS" | "FAIL" | "TOLERATED" | "SKIPPED")
        {
            r.verdicts.insert(n.to_string(), v.to_string());
        } else if let Some(last) = r.messages.last_mut() {
            last.push('\n');
            last.push_str(line);
        }
    }
    Some(r)
}

fn corpus_namespaces() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    if let Ok(list) = std::env::var("BAML_DIFF_NS") {
        return list.split(',').map(|s| s.trim().to_string()).collect();
    }
    let mut out: Vec<String> = std::fs::read_dir(&root)
        .expect("read baml_src")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("ns_") && n != "ns_fixtures")
        .collect();
    out.sort();
    out
}

fn namespace_files(ns: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    let mut files: Vec<String> = walkdir::WalkDir::new(root.join(ns))
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "baml"))
        .map(|e| {
            e.path()
                .strip_prefix(&root)
                .expect("under baml_src")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    files.sort();
    files
}

/// The `.baml` files directly in the corpus directory that defines namespace
/// `root.<name>` (`ns_<name>` anywhere under `baml_src/`), for a namespace
/// that another one refers to.
fn dependency_files(name: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    let dir_name = format!("ns_{name}");
    let Some(dir) = walkdir::WalkDir::new(&root)
        .into_iter()
        .filter_map(|e| e.ok())
        .find(|e| e.file_type().is_dir() && e.file_name().to_string_lossy() == dir_name)
    else {
        return Vec::new();
    };
    let mut files: Vec<String> = std::fs::read_dir(dir.path())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "baml"))
        .map(|p| {
            p.strip_prefix(&root)
                .expect("under baml_src")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    files.sort();
    files
}

/// The namespaces `root.<name>.` that a front-end failure message names as
/// unresolved.
fn unresolved_namespaces(msg: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in msg.lines().filter(|l| l.contains("unresolved")) {
        if let Some(i) = line.find("root.") {
            let rest = &line[i + 5..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if rest[name.len()..].starts_with('.') && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// One namespace's row of the matrix.
fn corpus_row(ns: &str) -> String {
    let mut files = namespace_files(ns);
    let opt = OptLevel::One;
    let mut deps: Vec<String> = Vec::new();
    let program = loop {
        let rel: Vec<&str> = files.iter().map(String::as_str).collect();
        match std::panic::catch_unwind(|| {
            link_baml_src_files_with_driver(ns, &rel, CORPUS_DRIVER, opt)
        }) {
            Ok(p) => break p,
            Err(p) => {
                let msg = panic_text(&p);
                let mut added = false;
                for name in unresolved_namespaces(&msg) {
                    if deps.contains(&name) {
                        continue;
                    }
                    deps.push(name.clone());
                    for f in dependency_files(&name) {
                        if !files.contains(&f) {
                            files.push(f);
                            added = true;
                        }
                    }
                }
                if !added {
                    let first = msg.lines().take(6).collect::<Vec<_>>().join(" | ");
                    return format!("{ns}\tFRONTEND\t{first}\n");
                }
            }
        }
    };
    let ns_label = if deps.is_empty() {
        ns.to_string()
    } else {
        format!("{ns} (+{})", deps.join(","))
    };
    let ns = ns_label.as_str();
    let tmp = tempfile::tempdir().expect("tempdir");
    let stress = [("BAML_GC_STRESS", "1")];
    let native = build_and_run(
        Backend::Native,
        &program,
        "__diff_run_tests",
        opt,
        tmp.path(),
        &stress,
    );
    let wasm = build_and_run(
        Backend::Wasm,
        &program,
        "__diff_run_tests",
        opt,
        tmp.path(),
        &stress,
    );
    if std::env::var("BAML_DIFF_VERBOSE").is_ok_and(|v| v == "1") {
        eprintln!(
            "===== {ns} native\n{}\n===== {ns} wasm\n{}",
            native.render(),
            wasm.render()
        );
    }
    let short = |o: &Outcome| {
        let text = if o.stderr.is_empty() {
            &o.stdout
        } else {
            &o.stderr
        };
        let t: String = text.lines().take(4).collect::<Vec<_>>().join(" | ");
        format!(
            "status {}: {}",
            o.status,
            t.chars().take(400).collect::<String>()
        )
    };
    match (parse_suite(&native), parse_suite(&wasm)) {
        (None, None) => {
            let same = native.status == wasm.status && native.stderr == wasm.stderr;
            format!(
                "{ns}\tBOTH-ERROR{}\tnative {}\n\twasm {}\n",
                if same { "-SAME" } else { "" },
                short(&native),
                short(&wasm)
            )
        }
        (None, Some(w)) => format!(
            "{ns}\tNATIVE-ONLY-ERROR\tnative {}\twasm {}\n",
            short(&native),
            w.summary
        ),
        (Some(n), None) => format!(
            "{ns}\tWASM-ONLY-ERROR\tnative {}\n\twasm {}\n",
            n.summary,
            short(&wasm)
        ),
        (Some(n), Some(w)) => {
            let mut row = String::new();
            let diffs: Vec<String> = n
                .verdicts
                .keys()
                .chain(w.verdicts.keys())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter(|k| n.verdicts.get(*k) != w.verdicts.get(*k))
                .map(|k| {
                    format!(
                        "\t  {k}: native {} wasm {}",
                        n.verdicts.get(k).map_or("-", String::as_str),
                        w.verdicts.get(k).map_or("-", String::as_str)
                    )
                })
                .collect();
            let n_failed = n.verdicts.values().filter(|v| *v != "PASS").count();
            let kind = if !diffs.is_empty() {
                "DIFFERENT"
            } else if n_failed == 0 {
                "BOTH-PASS"
            } else if n.messages == w.messages {
                "SAME-FAILURES"
            } else {
                "SAME-VERDICTS-DIFFERENT-MESSAGES"
            };
            row.push_str(&format!(
                "{ns}\t{kind}\tnative {}\twasm {}\n",
                n.summary, w.summary
            ));
            for d in diffs {
                row.push_str(&d);
                row.push('\n');
            }
            if kind != "BOTH-PASS" {
                for m in n.messages.iter().take(8) {
                    row.push_str(&format!(
                        "\t  native msg: {}\n",
                        m.chars().take(300).collect::<String>()
                    ));
                }
                if n.messages != w.messages {
                    for m in w.messages.iter().take(8) {
                        row.push_str(&format!(
                            "\t  wasm msg: {}\n",
                            m.chars().take(300).collect::<String>()
                        ));
                    }
                }
            }
            row
        }
    }
}

#[test]
fn corpus_matrix() {
    if !std::env::var("BAML_DIFF_CORPUS").is_ok_and(|v| v == "1") {
        return;
    }
    let namespaces = corpus_namespaces();
    let threads: usize = std::env::var("BAML_DIFF_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    let report_path = std::env::var_os("BAML_DIFF_REPORT").map_or_else(
        || workspace_target_dir().join("wasm-diff-corpus.txt"),
        PathBuf::from,
    );
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool");
    let rows = std::sync::Mutex::new(BTreeMap::new());
    pool.scope(|s| {
        for ns in &namespaces {
            let rows = &rows;
            let report_path = &report_path;
            s.spawn(move |_| {
                let row = std::panic::catch_unwind(AssertUnwindSafe(|| corpus_row(ns)))
                    .unwrap_or_else(|p| format!("{ns}\tHARNESS-PANIC\t{}\n", panic_text(&p)));
                eprint!("{row}");
                let mut rows = rows.lock().expect("rows");
                rows.insert(ns.clone(), row);
                let text: String = rows.values().cloned().collect();
                let _ = std::fs::write(report_path, text);
            });
        }
    });
    let rows = rows.into_inner().expect("rows");
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for row in rows.values() {
        let kind = row.split('\t').nth(1).unwrap_or("?").to_string();
        *counts.entry(kind).or_default() += 1;
    }
    let mut text: String = rows.values().cloned().collect();
    text.push_str(&format!("\nSUMMARY {counts:?}\n"));
    std::fs::write(&report_path, &text).expect("write report");
    eprintln!("SUMMARY {counts:?}\nreport: {}", report_path.display());
}
