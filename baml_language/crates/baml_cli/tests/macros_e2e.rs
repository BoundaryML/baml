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
    path::Path,
    process::{Output, Stdio},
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
        r#"macro function same(f: ast.Function) -> ast.Item[] {
    [f, f.with_name(`${f.name}_again`)]
}
macro function wrong(f: ast.Function) -> ast.Item[] {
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
        r#"macro function a(f: ast.Function) -> ast.Item[] throws string { throw "no" }
macro function b(f: ast.Function) -> ast.Item[] { baml.sys.panic("never") }
macro function c(f: ast.Function) -> ast.Item[] { [f] }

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
        r#"macro function on_class(c: ast.Class) -> ast.Item[] { [c] }
macro function on_function(f: ast.Function, text: string) -> ast.Item[] { [f] }
function ordinary() -> int { 1 }
macro function on_nothing(n: int) -> ast.Item[] { [] }
"#,
        &[
            "4: the first parameter of a macro is what the macro goes on: `ast.Function`, \
             `ast.Class`, another declaration of `ast`, or `ast.Item` for any of them",
        ],
    );
    check_reports(
        r#"macro function on_class(c: ast.Class) -> ast.Item[] { [c] }
macro function on_function(f: ast.Function, text: string) -> ast.Item[] { [f] }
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
            "5: `on_class` takes `ast.Class`, and this is `ast.Function`",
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
fn a_macro_cannot_use_what_a_macro_changes() {
    check_reports(
        r#"macro function logged(f: ast.Function) -> ast.Item[] {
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
fn a_macro_only_sees_the_code() {
    check_reports(
        r#"function config() -> string { baml.fs.read("config.json") }
macro function reads(f: ast.Function) -> ast.Item[] { log.info(config()); [f] }
macro function fine(f: ast.Function) -> ast.Item[] { [f] }

#[reads]
function a() -> int { 1 }
#[fine]
function b() -> int { 1 }
"#,
        &["5: `reads` failed: a macro cannot use files: it can only look at the code it is given"],
    );
}

#[test]
fn a_quote_does_not_see_the_variables_around_it() {
    check_reports(
        r#"macro function a(f: ast.Function) -> ast.Item[] {
    [f.with_body(quote { n + 1 })]
}

#[a]
function f(n: int) -> int { n }
"#,
        &[
            "5: the code this macro makes uses `n`, which the macro does not declare. A quote \
             cannot use a variable of the code around it by name: splice an `ast.Name` or an \
             `ast.Expr`",
        ],
    );
}

#[test]
fn a_macro_that_never_ends_is_stopped() {
    check_reports(
        r#"macro function forever(f: ast.Function) -> ast.Item[] {
    while (true) {}
    [f]
}

#[forever]
function f() -> int { 1 }
"#,
        &["6: `forever` failed: it did not finish in 10 seconds"],
    );
}
