//! Native/wasm parity: one table of calls, run on three builds of the same
//! BAML program, which must all give the outcome the table states.
//!
//! | build        | command             | JSON codec at the program's boundary   |
//! |--------------|---------------------|----------------------------------------|
//! | `Native`     | `baml build`        | the full one                           |
//! | `WasmSmall`  | `baml build --wasm` | the small one                          |
//! | `WasmFull`   | `baml build --wasm` | the full one, forced by a custom hook  |
//!
//! A wasm program links the full codec as soon as anything in it has a custom
//! JSON hook (`needs_full_embed_codec`), which hides bugs in the small one. The
//! suite therefore builds programs both ways and checks which codec it got.
//!
//! # Adding a row
//!
//! Each file in `tests/parity/` holds one [`Program`]: BAML source plus rows.
//! Add the function to the source and a row to `rows`:
//!
//! ```ignore
//! json!("pick", r#"{"v":{"x":1,"y":2}}"#, prints("B")),
//! ```
//!
//! If wasm still gets it wrong, state what it does today and why:
//!
//! ```ignore
//! json!("pick", r#"{"v":{"x":1,"y":2}}"#, prints("B"))
//!     .known(WASM_SMALL, prints("A"), "takes the first member that fits"),
//! ```
//!
//! Such a row fails as soon as the build stops behaving that way, so whoever
//! fixes the difference deletes the `.known(..)`.
//!
//! The expected outcome is the right one, which is nearly always native's. Mark
//! `NATIVE` only for a clear native bug.
//!
//! For a new program, add a file and list it in a batch of `batches!` below.
//! The programs of a batch are built together, because builds take most of the
//! time, so their function names must differ: each is a subcommand.
//!
//! # Running
//!
//! ```sh
//! python3 scripts/baml-native-toolchain build-libs --target wasm32-unknown-unknown --out /tmp/wasm
//! cd baml_language && BAML_WASM_E2E_REQUIRED=1 cargo test -p baml_cli --test parity_e2e
//! ```
//!
//! The first command leaves the wasm archives where the tests look for them;
//! run it again after every change to the wasm runtime.
//! Each batch is one test.
//! `BAML_PARITY_ONLY=<function>` runs one function's rows, and
//! `BAML_PARITY_PRINT=1` prints what every build did.

#![allow(clippy::print_stderr)]

mod common;

#[allow(dead_code)] // Shared helpers; this suite needs a subset.
#[path = "common/native.rs"]
mod native;

#[path = "../../baml_tests/tests/common/net_peer.rs"]
mod net_peer;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use native::{baml_cli_cmd, ensure_native_built};

/// Defines one test per batch. Every program is a file in `tests/parity/`; the
/// programs of a batch share their builds, each in a namespace of its own.
macro_rules! batches {
    ($($(#[$doc:meta])* $batch:ident: $wasm:ident { $($program:ident),* $(,)? })*) => {
        mod parity {
            $($(pub(crate) mod $program;)*)*
        }
        const PROGRAMS: &[Program] = &[$($(parity::$program::PROGRAM),*),*];
        $(
            $(#[$doc])*
            #[test]
            fn $batch() {
                check(
                    stringify!($batch),
                    $wasm,
                    &[$((stringify!($program), parity::$program::PROGRAM)),*],
                );
            }
        )*
    };
}

batches! {
    /// Nothing here may make wasm link the full codec.
    codecs: WASM { arguments, enum_names, json_args, json_results, limits, printed_results }

    /// How uncaught values are shown, one of them a type.
    display: WASM { display }

    /// Alone, so that wasm has to link the type comparison for equality, not for
    /// `is` checks or `baml.reflect` elsewhere in the build.
    types: WASM { type_equality }

    /// Programs that link the full codec by themselves: they have custom JSON
    /// hooks, or use library types that do, such as those of `baml.fs`.
    host: WASM_FULL {
        archives, deadlocks, enum_keys, files, hooks_everywhere, json_hooks, network, process_io, type_values,
        unix_paths, zones_and_clocks,
    }

    /// Programs that wait before every call.
    startup: WASM { startup }
    startup_with_hooks: WASM_FULL { startup_hooks }
}

/// Batches of the programs in `tests/parity/saved_output/`. Each has one
/// function, named like its file, that prints a lot, so what it must print is in
/// a file too.
macro_rules! saved_output {
    ($($(#[$doc:meta])* $batch:ident: $wasm:ident { $($program:ident),* $(,)? })*) => {
        const SAVED_OUTPUT: &[&str] = &[$($(stringify!($program)),*),*];
        $(
            $(#[$doc])*
            #[test]
            fn $batch() {
                check(
                    stringify!($batch),
                    $wasm,
                    &[$((
                        stringify!($program),
                        Program {
                            source: include_str!(
                                concat!("parity/saved_output/", stringify!($program), ".baml")
                            ),
                            rows: const {
                                &[argv(
                                    stringify!($program),
                                    &[],
                                    Outcome::PrintsFile(include_str!(
                                        concat!("parity/saved_output/", stringify!($program), ".out")
                                    )),
                                )]
                            },
                        },
                    )),*],
                );
            }
        )*
    };
}

saved_output! {
    /// Nothing here may make wasm link the full codec.
    saved_output_small: WASM_SMALL {
        control_flow,
        exceptions_and_closures,
        float_operators,
        int_operators,
        strings,
        tail_call_stack_args,
        type_equality,
    }

    /// Programs that link the full codec by themselves.
    saved_output_full: WASM_FULL {
        bigint_operators,
        bigint_size_limit,
        classes_and_matches,
        collections,
        generics_and_tuples,
        runtime_hooks,
    }
}

// ============================================================================
// The table
// ============================================================================

/// One BAML program and the calls to make on every build of it.
#[derive(Clone, Copy)]
pub(crate) struct Program {
    pub(crate) source: &'static str,
    pub(crate) rows: &'static [Row],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Build {
    Native,
    WasmSmall,
    WasmFull,
}

#[allow(dead_code)] // No row has a known native bug at the moment.
pub(crate) const NATIVE: &[Build] = &[Build::Native];
pub(crate) const WASM_SMALL: &[Build] = &[Build::WasmSmall];
pub(crate) const WASM_FULL: &[Build] = &[Build::WasmFull];
pub(crate) const WASM: &[Build] = &[Build::WasmSmall, Build::WasmFull];

#[derive(Clone, Copy, Debug)]
pub(crate) enum Outcome {
    /// Exit 0 and exactly this on stdout, followed by one newline.
    /// `""` means no output at all, which is how `null` prints.
    Prints(&'static str),
    /// Exit 0 and this many bytes on stdout, less one final newline.
    PrintsBytes(usize),
    /// Exit 0 and the text of this saved file on stdout. Newlines at the end
    /// are ignored: `trailing_newline` in `json_results.rs` covers them.
    PrintsFile(&'static str),
    /// This exit code, nothing on stdout, and this text within stderr.
    Fails(i32, &'static str),
}

pub(crate) const fn prints(stdout: &'static str) -> Outcome {
    Outcome::Prints(stdout)
}

/// The program refused an argument: exit 2.
pub(crate) const fn refuses(stderr: &'static str) -> Outcome {
    Outcome::Fails(2, stderr)
}

/// The program ran and failed: exit 1.
pub(crate) const fn throws(stderr: &'static str) -> Outcome {
    Outcome::Fails(1, stderr)
}

#[derive(Clone, Copy)]
pub(crate) struct Known {
    builds: &'static [Build],
    outcome: Outcome,
    why: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) struct Row {
    function: &'static str,
    args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    stdin: &'static str,
    unix_only: bool,
    deep: bool,
    expected: Outcome,
    known: [Option<Known>; 2],
}

/// Calls `function` with command-line arguments.
pub(crate) const fn argv(
    function: &'static str,
    args: &'static [&'static str],
    expected: Outcome,
) -> Row {
    Row {
        function,
        args,
        env: &[],
        stdin: "",
        unix_only: false,
        deep: false,
        expected,
        known: [None; 2],
    }
}

/// Calls `function` with `--json-args`.
macro_rules! json {
    ($function:literal, $args:literal, $expected:expr $(,)?) => {
        crate::argv($function, &["--json-args", $args], $expected)
    };
}
pub(crate) use json;

impl Row {
    pub(crate) const fn env(mut self, env: &'static [(&'static str, &'static str)]) -> Self {
        self.env = env;
        self
    }

    pub(crate) const fn stdin(mut self, stdin: &'static str) -> Self {
        self.stdin = stdin;
        self
    }

    /// Skips this row on Windows.
    pub(crate) const fn on_unix(mut self) -> Self {
        self.unix_only = true;
        self
    }

    /// Skips this row on native x64 Windows, where tasks run on the OS thread's
    /// stack without a limit, so deep recursion ends the process.
    pub(crate) const fn deep(mut self) -> Self {
        self.deep = true;
        self
    }

    /// Records that `builds` get this row wrong today: what they do instead,
    /// and why.
    pub(crate) const fn known(
        mut self,
        builds: &'static [Build],
        outcome: Outcome,
        why: &'static str,
    ) -> Self {
        let slot = if self.known[0].is_none() { 0 } else { 1 };
        assert!(self.known[slot].is_none(), "at most two `.known(..)`");
        self.known[slot] = Some(Known {
            builds,
            outcome,
            why,
        });
        self
    }

    fn known_on(&self, build: Build) -> Option<Known> {
        self.known
            .into_iter()
            .flatten()
            .find(|known| known.builds.contains(&build))
    }
}

// ============================================================================
// The runner
// ============================================================================

/// Added to every program, so that each has at least two exported functions and
/// takes a subcommand. The full build's marker is the custom hook that makes
/// wasm link the full codec.
const MARKER: &str = "parity_codec_marker";
const SMALL_MARKER: &str = "\nfunction parity_codec_marker(v: int) -> int { v }\n";
const FULL_MARKER: &str = r#"
class ParityHook {
    x: int
    implements baml.ToJson {
        function to_json(self) -> baml.json.json { self.x }
    }
}
function parity_codec_marker(v: int) -> ParityHook { ParityHook { x: v } }
"#;

struct Ran {
    exit: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn is(&self, outcome: Outcome) -> bool {
        match outcome {
            Outcome::Prints(text) => {
                let line = if text.is_empty() {
                    String::new()
                } else {
                    format!("{text}\n")
                };
                self.exit == Some(0) && self.stdout == line
            }
            Outcome::PrintsBytes(count) => {
                self.exit == Some(0)
                    && self.stdout.strip_suffix('\n').unwrap_or(&self.stdout).len() == count
            }
            Outcome::PrintsFile(text) => {
                let text = text.replace("\r\n", "\n");
                self.exit == Some(0)
                    && self.stdout.trim_end_matches('\n') == text.trim_end_matches('\n')
            }
            Outcome::Fails(exit, text) => {
                self.exit == Some(exit) && self.stdout.is_empty() && self.stderr.contains(text)
            }
        }
    }
}

impl std::fmt::Display for Ran {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = |text: &str| match text.char_indices().nth(2000) {
            Some((end, _)) => format!("{:?}... ({} bytes)", &text[..end], text.len()),
            None => format!("{text:?}"),
        };
        write!(
            f,
            "exit {:?}, stdout {}, stderr {}",
            self.exit,
            shown(&self.stdout),
            shown(&self.stderr)
        )
    }
}

fn wasm_ready(name: &str) -> bool {
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        PathBuf::from,
    );
    let archive = target.join("wasm32-unknown-unknown/wasm-runtime/libbex2_wasm_runtime.a");
    let archives = archive.is_file();
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    if archives && node {
        return true;
    }
    assert!(
        std::env::var("BAML_WASM_E2E_REQUIRED").as_deref() != Ok("1"),
        "BAML_WASM_E2E_REQUIRED=1 but {name} cannot run (wasm archives: {archives}, node: {node})"
    );
    eprintln!("skipping {name}: prebuilt wasm archives or node not available");
    false
}

/// Panics unless `command` runs a program with the JSON codec that `build`
/// names. Without this, a custom hook in a program's source, or a change to
/// `needs_full_embed_codec`, would silently stop covering the small codec.
///
/// Only the full decoder raises a `DecodeError`. Whoever makes the two codecs
/// word their refusals alike must tell them apart here in another way.
fn check_codec(build: Build, command: &[PathBuf]) {
    let row = json!(
        "parity_codec_marker",
        r#"{"v":"x"}"#,
        refuses("invalid value for parameter `v`")
    );
    let ran = run(command, &row);
    if unsupported(build, &ran) {
        return;
    }
    let full = ran.stderr.contains("DecodeError");
    assert!(
        ran.is(row.expected) && full == (build != Build::WasmSmall),
        "{build:?} has the wrong JSON codec (full: {full}). A program that links the \
         full codec by itself belongs in a `WASM_FULL` batch.\n{ran}"
    );
}

/// Builds `programs` and returns the command that runs them.
fn build(dir: &Path, build: Build, programs: &[(&str, Program)]) -> Vec<PathBuf> {
    let dir = dir.join(format!("{build:?}"));
    let source = dir.join("baml_src");
    std::fs::create_dir_all(&source).expect("create project");
    std::fs::write(dir.join("baml.toml"), "[package]\nname = \"parity\"\n")
        .expect("write baml.toml");
    let marker = match build {
        Build::Native | Build::WasmSmall => SMALL_MARKER,
        Build::WasmFull => FULL_MARKER,
    };
    std::fs::write(source.join("marker.baml"), marker).expect("write marker");
    let mut functions = BTreeSet::from([MARKER.to_owned()]);
    for (name, program) in programs {
        let namespace = source.join(name);
        std::fs::create_dir(&namespace).expect("create namespace");
        std::fs::write(namespace.join(format!("{name}.baml")), program.source)
            .expect("write program");
        for row in program.rows {
            functions.insert(format!("{name}.{}", row.function));
        }
    }
    // For wasm this names no file: the CLI adds an extension for each output.
    let out = dir.join(match build {
        Build::Native => format!("app{}", std::env::consts::EXE_SUFFIX),
        Build::WasmSmall | Build::WasmFull => "app".to_owned(),
    });

    let mut command = baml_cli_cmd(&common::baml_cli(), &["build"]);
    command.env("CI", "true");
    if build != Build::Native {
        command.arg("--wasm");
    }
    command.arg("--project-dir").arg(&dir);
    for function in &functions {
        command.args(["-f", function]);
    }
    let built = command
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run baml build");
    assert!(
        built.status.success(),
        "{build:?} build failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let command = if build == Build::Native {
        vec![out]
    } else {
        vec!["node".into(), dir.join("app.mjs")]
    };
    check_codec(build, &command);
    command
}

/// Runs one call in an empty directory of its own.
fn run(program: &[PathBuf], row: &Row) -> Ran {
    use std::io::Write as _;

    let cwd = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(&program[0])
        .args(&program[1..])
        .arg(row.function)
        .args(row.args)
        .env_remove("TZ")
        .env_remove("BAML_CLI_OUTPUT_FORMAT")
        .envs(row.env.iter().copied())
        .envs(parity::network::servers())
        .env("BAML_TELEMETRY", "off")
        .current_dir(cwd.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run program");
    // A program that does not read stdin may have closed it already.
    let _ = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(row.stdin.as_bytes());
    // A program that hangs must fail its row, not the whole suite.
    let (mut stdout, mut stderr) = (child.stdout.take(), child.stderr.take());
    let read = |pipe: &mut dyn std::io::Read| {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).expect("read output");
        bytes
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let (status, stdout, stderr) = std::thread::scope(|scope| {
        let out = scope.spawn(|| read(stdout.as_mut().expect("piped stdout")));
        let err = scope.spawn(|| read(stderr.as_mut().expect("piped stderr")));
        let status = loop {
            if let Some(status) = child.try_wait().expect("wait for program") {
                break status;
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        (
            status,
            out.join().expect("stdout"),
            err.join().expect("stderr"),
        )
    });
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    Ran {
        exit: status.code(),
        stdout: text(&stdout),
        stderr: text(&stderr),
    }
}

/// Describes how `ran` breaks what the table says about `row` on `build`.
fn problem(row: &Row, build: Build, ran: &Ran) -> Option<String> {
    let what = match row.known_on(build) {
        None if ran.is(row.expected) => return None,
        None => format!("expected {:?}", row.expected),
        Some(known) if ran.is(row.expected) => format!(
            "now gives the right answer: delete its `.known(..)` ({})",
            known.why
        ),
        Some(known) if ran.is(known.outcome) => return None,
        Some(known) => format!(
            "expected {:?}, or the known failure {:?} ({})",
            row.expected, known.outcome, known.why
        ),
    };
    Some(format!(
        "{} {:?} on {build:?}: {what}\n    got {ran}",
        row.function, row.args
    ))
}

/// Whether a native program stopped at a part of the scheduler that is a stub on
/// this target: on Windows, nothing can wait yet (`bex2_scheduler::switch`), so
/// calls that read files or the environment cannot run there.
fn unsupported(build: Build, ran: &Ran) -> bool {
    NO_TASK_STACKS
        && build == Build::Native
        && [
            "not yet implemented on this target",
            "not supported on Windows x86-64",
        ]
        .iter()
        .any(|text| ran.stderr.contains(text))
}

/// Whether native tasks have no stacks of their own on this target, so that they
/// cannot wait or notice that their stack is full.
const NO_TASK_STACKS: bool = cfg!(all(windows, target_arch = "x86_64"));

fn check(name: &str, wasm: &[Build], programs: &[(&str, Program)]) {
    if !wasm_ready(name) {
        return;
    }
    let only = std::env::var("BAML_PARITY_ONLY").ok();
    if let Some(only) = &only {
        let has = |program: &Program| program.rows.iter().any(|row| row.function == only);
        assert!(
            PROGRAMS.iter().any(has) || SAVED_OUTPUT.contains(&only.as_str()),
            "BAML_PARITY_ONLY={only} names no function that has rows"
        );
        if !programs.iter().any(|(_, program)| has(program)) {
            eprintln!("skipping {name}: {only} is in another batch");
            return;
        }
    }
    ensure_native_built();
    let print = std::env::var_os("BAML_PARITY_PRINT").is_some();
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path();

    let builds = [&[Build::Native], wasm].concat();
    let commands = std::thread::scope(|scope| {
        let threads: Vec<_> = builds
            .iter()
            .map(|&which| scope.spawn(move || build(dir, which, programs)))
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("build program"))
            .collect::<Vec<_>>()
    });

    let calls: Vec<_> = programs
        .iter()
        .flat_map(|(_, program)| program.rows)
        .filter(|row| cfg!(unix) || !row.unix_only)
        .filter(|row| only.as_deref().is_none_or(|only| only == row.function))
        .flat_map(|row| builds.iter().zip(&commands).map(move |(b, c)| (row, *b, c)))
        .filter(|(row, build, _)| !(row.deep && NO_TASK_STACKS && *build == Build::Native))
        .collect();
    let next = AtomicUsize::new(0);
    let problems = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((row, build, command)) = calls.get(index) else {
                        break;
                    };
                    let ran = run(command, row);
                    if print {
                        eprintln!("{} {:?} on {build:?}: {ran}", row.function, row.args);
                    }
                    if unsupported(*build, &ran) {
                        eprintln!(
                            "not checked: {} {:?} on {build:?} needs what this target lacks",
                            row.function, row.args
                        );
                        continue;
                    }
                    if let Some(problem) = problem(row, *build, &ran) {
                        problems.lock().unwrap().push((index, problem));
                    }
                }
            });
        }
    });
    let mut problems = problems.into_inner().unwrap();
    problems.sort();
    assert!(
        problems.is_empty(),
        "{} of {} calls went wrong:\n{}",
        problems.len(),
        calls.len(),
        problems
            .into_iter()
            .map(|(_, problem)| problem)
            .collect::<Vec<_>>()
            .join("\n")
    );
}
