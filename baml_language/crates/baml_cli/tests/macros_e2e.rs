//! Macros (BEP-10010).
//!
//! What they do is tested in BAML, in `macros/`. This file runs those tests, and
//! checks what baml says when a macro is wrong.

mod common;
#[path = "common/native.rs"]
#[expect(dead_code, reason = "pack_native_e2e needs more of it")]
mod native;

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use native::{baml_cli_cmd, ensure_native_built};

fn run(project: &Path, args: &[&str]) -> Output {
    baml_cli_cmd(&ensure_native_built().baml_cli, args)
        .current_dir(project)
        .stdin(Stdio::null())
        .output()
        .expect("run baml")
}

fn text(output: &Output) -> String {
    let [stdout, stderr] = [&output.stdout, &output.stderr].map(|out| String::from_utf8_lossy(out));
    format!("{stdout}{stderr}")
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().map(Result::unwrap) {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A project with one file.
fn project(source: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::write(
        folder.path().join("baml.toml"),
        "[package]\nname = \"macros\"\n",
    )
    .unwrap();
    fs::create_dir(folder.path().join("baml_src")).unwrap();
    fs::write(folder.path().join("baml_src/main.baml"), source).unwrap();
    common::install_matching_skill(folder.path());
    folder
}

/// Checks that `baml check` reports exactly `expected` for `source`, each as
/// `line: message`.
#[track_caller]
fn check_reports(source: &str, expected: &[&str]) {
    let folder = project(source);
    let output = run(folder.path(), &["check", "--output-preset", "agent"]);
    let printed = text(&output);
    let found: Vec<String> = printed
        .lines()
        .filter_map(|line| {
            let (place, message) = line.split_once(" error[")?;
            let (_, place) = place.split_once(".baml:")?;
            let (line, _) = place.split_once(':')?;
            let (_, message) = message.split_once("]: ")?;
            Some(format!("{line}: {message}"))
        })
        .collect();
    assert_eq!(found, expected, "{printed}");
}

#[test]
fn macros_of_two_packages() {
    let folder = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/macros");
    copy(&source, folder.path());
    common::install_matching_skill(folder.path());
    for args in [&["check"][..], &["test"], &["fmt", "--check"]] {
        // Compiled BAML cannot switch between tasks on Windows yet.
        if cfg!(windows) && args == ["test"] {
            continue;
        }
        let output = run(folder.path(), args);
        assert!(output.status.success(), "{args:?}\n{}", text(&output));
    }
}

#[test]
fn errors_are_at_the_code_the_user_wrote() {
    check_reports(
        r#"macro function same(f: baml.ast.Function) -> baml.ast.Item[] {
    [f, f.with_name(`${f.name}_again`)]
}
macro function wrong(f: baml.ast.Function) -> baml.ast.Item[] {
    [f.with_body(quote { "text" })]
}

#[same]
function a() -> int {
    "text"
}

#[wrong]
function b() -> int { 1 }

function after() -> int {
    "text"
}
"#,
        &[
            "9: mismatched types",
            "13: mismatched types in the code that this macro made",
            "16: mismatched types",
        ],
    );
}

#[test]
fn a_macro_can_refuse_what_it_is_given() {
    check_reports(
        r#"macro function a(f: baml.ast.Function) -> baml.ast.Item[] throws string { throw "no" }
macro function b(f: baml.ast.Function) -> baml.ast.Item[] { baml.sys.panic("never") }
macro function c(f: baml.ast.Function) -> baml.ast.Item[] { [f] }

#[a]
function f1() -> int { 1 }
#[b]
function f2() -> int { 1 }
#[c]
function f3() -> int { 1 }
"#,
        &["5: `a` failed: no", "7: `b` failed: never"],
    );
}

#[test]
fn a_macro_goes_where_its_parameter_says() {
    check_reports(
        r#"macro function on_class(c: baml.ast.Class) -> baml.ast.Item[] { [c] }
macro function on_function(f: baml.ast.Function, text: string) -> baml.ast.Item[] { [f] }
function ordinary() -> int { 1 }

#[on_class]
function a() -> int { 1 }
#[ordinary]
function b() -> int { 1 }
#[missing]
function c() -> int { 1 }
#[on_function(ordinary())]
function d() -> int { 1 }
#[on_function(1)]
function e() -> int { 1 }
class C {
    #[on_class]
    x: int,
}
"#,
        &[
            "5: `on_class` failed: mismatched types: expected `baml.ast.Class`, found `baml.ast.Function`",
            "7: `ordinary` is not a macro: declare it as `macro function`",
            "9: there is no macro `missing`",
            "11: the arguments of `on_function` must be constants: strings, numbers, booleans, \
             null, or lists and maps of them",
            "13: `on_function` failed: mismatched types: expected `string`, found `1`",
            "16: a macro cannot go here",
        ],
    );
}

#[test]
fn a_macro_says_what_it_takes_and_returns() {
    check_reports(
        r#"macro function none() -> baml.ast.Item[] { [] }
macro function text(f: string) -> baml.ast.Item[] { [] }
macro function one(f: baml.ast.Function) -> baml.ast.Function { f }
macro function sized(f: baml.ast.Function | baml.ast.Class, n: int) -> baml.ast.Item[] { [f] }

#[sized]
function a() -> int { 1 }
#[sized 2]
function b() -> int { 1 }
"#,
        &[
            "1: a macro needs a parameter for the declaration that it is on, like \
             `f: baml.ast.Function`",
            "2: the first parameter of a macro is the declaration that it is on, like \
             `baml.ast.Function`",
            "3: a macro returns a list of declarations, like `baml.ast.Item[]`",
            "6: `sized` failed: its package has an error in `baml_src/main.baml`, line 1: a macro \
             needs a parameter for the declaration that it is on, like `f: baml.ast.Function`",
            "8: this macro has a syntax error: expected ']', found integer",
        ],
    );
    check_reports(
        r#"macro function sized(f: baml.ast.Function, n: int) -> baml.ast.Item[] { [f] }

#[sized]
function a() -> int { 1 }
"#,
        &["3: `sized` failed: expected 1 argument(s), got 0"],
    );
}

#[test]
fn a_macro_cannot_use_what_a_macro_changes() {
    check_reports(
        r#"macro function logged(f: baml.ast.Function) -> baml.ast.Item[] {
    let text = prefix();
    let body = f.body;
    [f.with_body(quote { log.info($text); $body })]
}

#[logged]
function prefix() -> string { "call" }
"#,
        &["2: `logged` uses `prefix`, which is changed by `#[logged]`"],
    );
}

#[test]
fn a_macro_can_use_files_and_the_environment() {
    let folder = project(
        r#"macro function reads(f: baml.ast.Function) -> baml.ast.Item[] {
    let read = baml.fs.read("answer.txt") + (baml.env.get("MACRO_ANSWER") ?? "none");
    let text = baml.ast.Expr.new(baml.json.stringify(read));
    [f.with_body(quote { $text })]
}

#[reads]
function main() -> string { "" }
"#,
    );
    let run_main = |answer: &str| {
        fs::write(folder.path().join("answer.txt"), answer).unwrap();
        // The path starts at the package, not where the command runs.
        let output = baml_cli_cmd(&ensure_native_built().baml_cli, &["run", "main"])
            .current_dir(folder.path().join("baml_src"))
            .env("MACRO_ANSWER", " set")
            .stdin(Stdio::null())
            .output()
            .expect("run baml");
        text(&output)
    };
    let printed = run_main("one");
    assert!(printed.contains("one set"), "{printed}");
    // The program is kept, but not what it answered.
    let printed = run_main("two");
    assert!(printed.contains("two set"), "{printed}");
}

#[test]
fn a_macro_can_use_the_rust_of_its_own_package() {
    let folder = project(
        r#"rust function secret(order: Order) -> int
rust function named(patch: ItemPatch) -> string

class Order { id: int }

macro function patch(c: baml.ast.Class) -> baml.ast.Item[] {
    [c, c.with_name(`${c.name}Patch`)]
}

macro function calls(f: baml.ast.Function) -> baml.ast.Item[] {
    let n = secret(Order { id: 40 });
    [f.with_body(quote { $n })]
}

#[patch]
class Item { id: int }

#[calls]
function answer() -> int { 1 }

function main() -> string {
    `${answer()} ${named(ItemPatch { id: 7 })}`
}
"#,
    );
    // Creates the files for the Rust, which has no code yet.
    let printed = text(&run(folder.path(), &["check", "--rust"]));
    assert!(
        printed.contains("`root.secret` isn't written yet"),
        "{printed}"
    );
    let lib = folder.path().join("baml_src/lib.rs");
    let source = fs::read_to_string(&lib).unwrap();
    let written = source
        .replace("baml_todo!(\"root.secret\")", "order.id() + 2")
        .replace(
            "baml_todo!(\"root.named\")",
            "format!(\"item {}\", patch.id()).into()",
        );
    fs::write(&lib, &written).unwrap();
    // `ItemPatch` is not there yet when the macros are compiled.
    let printed = text(&run(folder.path(), &["run", "main"]));
    assert!(printed.contains("42 item 7"), "{printed}\n{written}");
    fs::write(&lib, written.replace("+ 2", "+ 3")).unwrap();
    let printed = text(&run(folder.path(), &["run", "main"]));
    assert!(printed.contains("43 item 7"), "{printed}");
}

#[test]
fn packages_can_have_the_same_quote_at_the_same_place() {
    let source = "function local() -> int { 1 }
macro function calls(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    [f.with_body(quote { local() + $body })]
}
";
    // The two files are the same up to here, but for what `local` returns.
    let folder = project(&format!(
        "{source}
#[calls]
#[lib.calls]
function main() -> int {{ 10 }}
"
    ));
    fs::write(
        folder.path().join("baml.toml"),
        "[package]\nname = \"macros\"\n[dependencies]\nlib = { path = \"lib\" }\n",
    )
    .unwrap();
    let lib = folder.path().join("lib");
    fs::create_dir_all(lib.join("baml_src")).unwrap();
    fs::write(lib.join("baml.toml"), "[package]\nname = \"lib\"\n").unwrap();
    let source = source.replace("{ 1 }", "{ 5 }");
    fs::write(lib.join("baml_src/main.baml"), source).unwrap();
    let printed = text(&run(folder.path(), &["run", "main"]));
    assert!(printed.lines().any(|line| line == "16"), "{printed}");
}

#[test]
fn a_quote_does_not_see_the_variables_around_it() {
    check_reports(
        r#"macro function a(f: baml.ast.Function) -> baml.ast.Item[] {
    [f.with_body(quote { n + 1 })]
}

#[a]
function f(n: int) -> int { n }
"#,
        &[
            "5: the code this macro makes uses `n`, which the macro does not declare. A quote \
             cannot use a variable of the code around it by name: splice a `baml.ast.Name` or a \
             `baml.ast.Expr`",
        ],
    );
}

#[test]
fn a_quote_does_not_see_the_functions_around_it() {
    let folder = project(
        r#"function helper() -> int { 1 }

#[inner.calls]
function f() -> int { 1 }
"#,
    );
    let inner = folder.path().join("baml_src/inner");
    fs::create_dir(&inner).unwrap();
    fs::write(
        inner.join("inner.baml"),
        "macro function calls(f: baml.ast.Function) -> baml.ast.Item[] {\n    \
         [f.with_body(quote { helper() })]\n}\n",
    )
    .unwrap();
    // The path of a macro in another namespace starts at the package.
    let main = folder.path().join("baml_src/main.baml");
    let source = fs::read_to_string(&main).unwrap();
    fs::write(&main, source.replace("inner.calls", "root.inner.calls")).unwrap();
    let printed = text(&run(folder.path(), &["check", "--output-preset", "agent"]));
    assert!(
        printed.contains("unresolved name: `root.inner.helper` in the code that this macro made"),
        "{printed}"
    );
}

#[test]
fn a_quote_does_not_see_the_types_around_it() {
    let folder = project(
        r#"type T = int

macro function counts(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    [f.with_body(quote {
        if (false) { let type T = string.type(); }
        let n: T = 1;
        n + $body
    })]
}

#[counts]
function f<T>(x: T) -> int { 1 }

function main() -> int { f("a") }
"#,
    );
    let printed = text(&run(folder.path(), &["run", "main"]));
    assert!(printed.lines().any(|line| line == "2"), "{printed}");
}

#[test]
fn an_argument_with_an_error_stops_only_its_macro() {
    check_reports(
        r#"macro function on(f: baml.ast.Function, n: int) -> baml.ast.Item[] { [f] }

#[on(1 // one
)]
function a() -> int { 1 }
#[on("a" // A comment that ends the arguments.
)]
function b() -> int { 1 }
"#,
        &["6: `on` failed: mismatched types: expected `int`, found `\"a\"`"],
    );
}

#[test]
fn a_macro_is_not_a_method() {
    let message = "a macro";
    let folder = project(
        r#"interface I {
    macro function a(f: baml.ast.Function) -> baml.ast.Item[] { [f] }
}
class C {
    implements I {
        macro function a(f: baml.ast.Function) -> baml.ast.Item[] { [f] }
    }
}
"#,
    );
    let printed = text(&run(folder.path(), &["check", "--output-preset", "agent"]));
    for line in [2, 6] {
        assert!(
            printed
                .lines()
                .any(|text| text.contains(&format!(".baml:{line}:")) && text.contains(message)),
            "{printed}"
        );
    }
}

const TICKS: &str = r#"macro function ticks(f: baml.ast.Function) -> baml.ast.Item[] {
    for (let i = 0; ; i += 1) {
        baml.fs.write("ticks.txt", `${i}`);
        baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
    }
    [f]
}

#[ticks]
function a() -> int { 1 }
"#;

/// Waits until the macro of [`TICKS`] runs.
#[track_caller]
fn ticks_start(ticks: &Path) {
    let start = Instant::now();
    while !ticks.exists() {
        assert!(start.elapsed() < Duration::from_mins(1), "it never starts");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Checks that the macro of [`TICKS`] does not run any more.
#[track_caller]
fn ticks_end(ticks: &Path) {
    // Longer than it takes to stop the program.
    thread::sleep(Duration::from_secs(1));
    fs::remove_file(ticks).unwrap();
    thread::sleep(Duration::from_millis(500));
    assert!(!ticks.exists(), "it still runs");
}

#[test]
fn a_macro_ends_when_the_command_is_killed() {
    let folder = project(TICKS);
    let ticks = folder.path().join("ticks.txt");
    let mut command = baml_cli_cmd(&ensure_native_built().baml_cli, &["check"])
        .current_dir(folder.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("run baml");
    ticks_start(&ticks);
    command.kill().unwrap();
    command.wait().unwrap();
    ticks_end(&ticks);
}

#[cfg(unix)]
#[test]
fn what_a_macro_starts_can_live_on() {
    let folder = project(
        r#"macro function starts(f: baml.ast.Function) -> baml.ast.Item[] {
    baml.sys.subprocess("sleep", args = ["120"]);
    [f]
}

#[starts]
function a() -> int { 1 }
"#,
    );
    let start = Instant::now();
    let output = run(folder.path(), &["check"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(start.elapsed() < Duration::from_secs(110), "it waited");
}

/// The programs that a macro starts read and print something else than what it sends
/// to the command.
#[cfg(unix)]
#[test]
fn what_a_macro_starts_cannot_disturb_it() {
    let folder = project(
        r#"macro function starts(f: baml.ast.Function) -> baml.ast.Item[] {
    baml.sys.subprocess("sh", args = ["-c", "for i in $(seq 3000); do echo .; done"]);
    baml.sys.shell("cat; echo from the shell");
    baml.io.println("from the macro");
    let read = baml.io.input(null);
    let text = "x".repeat(200000);
    [f.with_body(quote { $text.length() + $read.length() })]
}

#[starts]
function main() -> int { 1 }
"#,
    );
    let output = run(folder.path(), &["run", "main"]);
    let printed = String::from_utf8_lossy(&output.stdout);
    let shown = String::from_utf8_lossy(&output.stderr);
    assert_eq!(printed.trim(), "200000", "{shown}");
    assert!(shown.contains("from the macro\n"), "{shown}");
}

#[cfg(unix)]
#[test]
fn a_macro_that_stops_the_program_stops_only_itself() {
    let folder = project(
        r#"macro function logs(f: baml.ast.Function) -> baml.ast.Item[] {
    baml.sys.shell(`echo ${f.name} >> log.txt`);
    [f]
}
macro function kills(f: baml.ast.Function) -> baml.ast.Item[] {
    baml.sys.shell("kill -9 $PPID");
    [f]
}

#[logs]
function a() -> int { 1 }
#[kills]
function b() -> int { 1 }
#[logs]
function c() -> int { 1 }
"#,
    );
    let printed = text(&run(folder.path(), &["check", "--output-preset", "agent"]));
    assert!(
        printed.contains("`kills` failed: it stopped (signal: 9"),
        "{printed}"
    );
    assert!(!printed.contains("`logs` failed"), "{printed}");
    // None ran twice.
    let log = fs::read_to_string(folder.path().join("log.txt")).unwrap();
    assert_eq!(log, "a\nc\n");
}

#[test]
fn a_broken_program_is_made_again() {
    let folder = project(
        r#"macro function same(f: baml.ast.Function) -> baml.ast.Item[] { [f] }

#[same]
function a() -> int { 1 }
"#,
    );
    let home = tempfile::tempdir().unwrap();
    let check = || {
        let output = baml_cli_cmd(&ensure_native_built().baml_cli, &["check"])
            .current_dir(folder.path())
            .env("BAML_HOME", home.path())
            .stdin(Stdio::null())
            .output()
            .expect("run baml");
        assert!(output.status.success(), "{}", text(&output));
    };
    check();
    let programs = fs::read_dir(home.path().join("cache/macros")).unwrap();
    let program = programs
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_file())
        .unwrap();
    let whole = fs::metadata(&program).unwrap().len();
    for length in [0, whole / 2] {
        let file = fs::OpenOptions::new().write(true).open(&program).unwrap();
        file.set_len(length).unwrap();
        drop(file);
        check();
        assert_eq!(fs::metadata(&program).unwrap().len(), whole);
    }
}

#[test]
fn describe_and_codequality_show_what_was_written() {
    let folder = project(
        r#"macro function twice(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    [f.with_name("made"), f.with_body(quote {
        let first = $body;
        let second = $body;
        first + second
    })]
}

/// Doc.
#[twice]
function a() -> int {
    // One.
    1
}
"#,
    );
    let printed = text(&run(folder.path(), &["describe", "a"]));
    assert!(printed.contains("main.baml:12-15"), "{printed}");
    assert!(
        printed.contains("/// Doc.\n#[twice]\nfunction a() -> int {\n    1\n}\n"),
        "{printed}"
    );
    let printed = text(&run(folder.path(), &["describe", "made"]));
    assert!(printed.contains("main.baml:11-11"), "{printed}");

    let output = run(folder.path(), &["codequality", "--output-format", "json"]);
    let found: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let lines = |list: &str, name: &str| {
        let list = found[list].as_array().unwrap();
        let mut names = list
            .iter()
            .map(|one| one["name"].as_str().or(one["file"].as_str()));
        let index = names.position(|one| one.unwrap().ends_with(name)).unwrap();
        list[index]["lines"].clone()
    };
    assert_eq!(lines("functions", "a"), 3);
    assert_eq!(lines("functions", "made"), 1);
    assert_eq!(lines("files", "main.baml"), 12);
}

/// `baml lsp`, which is stopped when this is dropped.
struct Editor {
    server: std::process::Child,
    /// The file that is open in it.
    file: String,
    version: i32,
    messages: mpsc::Receiver<serde_json::Value>,
}

impl Editor {
    fn open(project: &Path) -> Self {
        let root = project.canonicalize().unwrap();
        let mut server = baml_cli_cmd(&ensure_native_built().baml_cli, &["lsp"])
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("run baml lsp");
        let mut output = BufReader::new(server.stdout.take().unwrap());
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if output.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    if let Some(value) = line.strip_prefix("Content-Length: ") {
                        length = value.trim().parse().unwrap();
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; length];
                if output.read_exact(&mut body).is_err() {
                    return;
                }
                let message = serde_json::from_slice(&body).unwrap();
                if sender.send(message).is_err() {
                    return;
                }
            }
        });
        let uri = |path: &Path| url::Url::from_file_path(path).unwrap().to_string();
        let mut editor = Self {
            server,
            file: uri(&root.join("baml_src/main.baml")),
            version: 0,
            messages,
        };
        editor.send(serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "processId": null,
                "capabilities": {},
                "workspaceFolders": [{ "uri": uri(&root), "name": "macros" }],
            },
        }));
        let reply = editor.messages.recv_timeout(Duration::from_mins(1));
        assert_eq!(reply.unwrap()["id"], 1);
        editor.send(serde_json::json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        editor
    }

    /// Opens the file with `text`, or changes it to `text`.
    fn set_text(&mut self, text: &str) {
        self.version += 1;
        let (uri, version) = (&self.file, self.version);
        let message = if version == 1 {
            serde_json::json!({
                "jsonrpc": "2.0", "method": "textDocument/didOpen",
                "params": { "textDocument": {
                    "uri": uri, "languageId": "baml", "version": version, "text": text,
                } },
            })
        } else {
            serde_json::json!({
                "jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri, "version": version },
                    "contentChanges": [{ "text": text }],
                },
            })
        };
        self.send(message);
    }

    #[expect(clippy::needless_pass_by_value, reason = "it is called with json!")]
    fn send(&mut self, message: serde_json::Value) {
        let body = message.to_string();
        let input = self.server.stdin.as_mut().unwrap();
        write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        input.flush().unwrap();
    }

    /// Waits until the errors shown are `expected`, each as `line: message`.
    #[track_caller]
    fn shows(&self, expected: &[&str]) {
        let mut last = Vec::new();
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_mins(1))
                .unwrap_or_else(|_| panic!("expected {expected:?}, and it shows {last:?}"));
            if message["method"] != "textDocument/publishDiagnostics" {
                continue;
            }
            last = message["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|diagnostic| diagnostic["severity"] == 1)
                .map(|diagnostic| {
                    let line = diagnostic["range"]["start"]["line"].as_u64().unwrap() + 1;
                    let message = diagnostic["message"].as_str().unwrap();
                    format!("{line}: {}", message.lines().next().unwrap_or_default())
                })
                .collect();
            last.sort();
            if last == expected {
                return;
            }
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

#[test]
fn the_editor_checks_what_macros_make() {
    let wrong = r#"macro function patch(c: baml.ast.Class) -> baml.ast.Item[] {
    let fields = c.fields.map((f) -> { f.with_type(baml.ast.optional(f.type)) });
    [c, baml.ast.Class.new(`${c.name}Patch`, fields)]
}

#[patch]
class Order {
    id: int,
}

function empty() -> OrderPatch {
    OrderPatch { id: "none" }
}
"#;
    let folder = project(wrong);
    let mut editor = Editor::open(folder.path());
    editor.set_text(wrong);
    editor.shows(&["12: mismatched types: expected `int | null`, found `\"none\"`"]);
    editor.set_text(&wrong.replace("\"none\"", "null"));
    editor.shows(&[]);
    editor.set_text(&wrong.replace("#[patch]", "#[match_all]"));
    // It is the reason that `OrderPatch` is missing.
    editor.shows(&["6: there is no macro `match_all`"]);
}

#[test]
fn the_editor_stops_macros_that_never_end() {
    let source = TICKS;
    let folder = project(source);
    let ticks = folder.path().join("ticks.txt");
    let mut editor = Editor::open(folder.path());
    editor.set_text(source);
    ticks_start(&ticks);
    editor.set_text(&source.replace(
        "#[ticks]\nfunction a() -> int { 1 }",
        "function a() -> int { x }",
    ));
    editor.shows(&["9: unresolved name: `x`"]);
    ticks_end(&ticks);
    editor.set_text(source);
    ticks_start(&ticks);
    drop(editor.server.stdin.take());
    editor.server.wait().unwrap();
    ticks_end(&ticks);
}
