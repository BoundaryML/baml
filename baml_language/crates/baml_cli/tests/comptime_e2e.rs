//! `comptime`: code that runs after the types are known and before the program is
//! compiled.
//!
//! What it does is tested in BAML, in `comptime/`. This file runs those tests, and
//! checks what baml says when such code is wrong.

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
        "[package]\nname = \"comptime\"\n",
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
fn comptime_in_two_packages() {
    let folder = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/comptime");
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
fn a_type_that_is_not_known_or_has_no_fields_is_an_error() {
    check_reports(
        r#"class Order { id: string }
function to_map<T>(x: T) -> int {
    comptime for (let f in reflect.fields<T>()) { ignore(reflect.field(x, f)); }
    1
}
function ignore(x: string) -> void {}
function a(order: Order) -> int { let x: unknown = order; to_map(x) }
function b() -> int { to_map(5) }
function c() -> int { let k = to_map<Order>; 1 }
function grow<T>(x: T) -> int { comptime let a = 1; grow([x]) }
function d() -> int { grow(1) }
"#,
        &[
            "3: this code failed while compiling: `int` is not a class, so it has no fields (in `to_map<int>`)",
            "7: `T` is `unknown` here, and `to_map` has to know it at compile time",
            "9: `to_map` can only be called: it has `comptime` code, so it is another function for every type",
            "10: `grow` needs a copy of itself for ever more types: it is still not done after 16 of them",
        ],
    );
}

#[test]
fn a_copy_is_checked_like_any_function() {
    check_reports(
        r#"class Order { id: string, total: int }
function reset<T>(x: T) -> void {
    comptime for (let f in reflect.fields<T>()) {
        reflect.field(x, f) = 5;
    }
}
function a(order: Order) -> void { reset(order) }
function b(order: Order) -> void { order.id.trim() = "a"; }
function c(order: Order) -> int {
    comptime let f = reflect.fields<Order>()[0];
    reflect.field(order, f)
}
"#,
        &[
            "4: mismatched types",
            "8: invalid assignment target; only a variable, a field, or an index can be assigned to",
            "9: mismatched types",
        ],
    );
}

#[test]
fn run_time_values_are_not_there_at_compile_time() {
    check_reports(
        r#"class Order { id: string }
function a(order: Order) -> string { comptime { order.id } }
function b() -> int { comptime { baml.sys.panic("never"); 1 } }
function c() -> int { comptime { c() } }
"#,
        &[
            "2: `order` has no value at compile time",
            "3: this code failed while compiling: never",
            "4: this function needs its own result at compile time",
        ],
    );
}

/// The clause is for all types, and one type can need less.
#[test]
fn a_copy_can_throw_less_than_its_function_says() {
    check_reports(
        r#"interface Named {
    function names(self) -> string throws string {
        comptime for (let f in reflect.fields<Self>()) {
            comptime if (f.name == "bad") { throw "bad field"; }
        }
        "names"
    }
}
class Good { x: int, implements Named {} }
class Bad { bad: int, implements Named {} }
function first<T>(x: T) -> string throws string {
    comptime if (reflect.fields<T>()[0].name == "bad") { throw "bad" } else { "good" }
}
function never_throws<T>(x: T) -> string throws never { first(x) }
function in_place() -> int throws string { comptime if (1 == 2) { throw "no" } else { 1 } }
function a(good: Good, bad: Bad) -> string { first(good) + first(bad) }
function b(good: Good) -> string { never_throws(good) }
function c(bad: Bad) -> string { never_throws(bad) }
"#,
        &["14: declared throws is `never`, but this function may also throw `string`"],
    );
}

/// It is an ordinary program, which runs in the folder of the package.
#[test]
fn comptime_code_can_do_io() {
    let folder = project(
        r#"interface Source { function load(self) -> string throws unknown }
class FromFile {
    path: string,
    implements Source {
        function load(self) -> string { baml.fs.read(self.path) }
    }
}
function get(source: Source) -> string { source.load() }
const direct = comptime { baml.fs.read("note.txt") };
const indirect = comptime { get(FromFile { path: "note.txt" }) };
function main() -> string { `${direct}, ${indirect}` }
"#,
    );
    let main = |expected: &str| {
        let printed = text(&run(folder.path(), &["run", "main"]));
        assert!(printed.contains(expected), "{printed}");
    };
    let note = folder.path().join("note.txt");
    fs::write(&note, "one").unwrap();
    main("one, one");
    fs::write(&note, "two").unwrap();
    main("two, two");
    fs::remove_file(&note).unwrap();
    let printed = text(&run(folder.path(), &["check", "--output-preset", "agent"]));
    for line in [9, 10] {
        assert!(
            printed.lines().any(|text| {
                text.contains(&format!("main.baml:{line}:"))
                    && text.contains("this code failed while compiling: ")
            }),
            "{printed}"
        );
    }
}

#[test]
fn a_type_of_the_running_program_is_not_known_at_compile_time() {
    check_reports(
        r#"class Order { id: string }
function a(ty: reflect.Type) -> unknown {
    let type T = ty;
    reflect.build<T>((f) -> { "a" })
}
function b(ty: reflect.Type) -> void {
    let type T = ty;
    comptime for (let f in reflect.fields<T>()) { }
}
function c() -> int {
    comptime {
        let type T = reflect.Type.of<Order>();
        reflect.fields<T>().length()
    }
}
function d() -> int { reflect.build<int>((f) -> { 1 }) }
"#,
        &[
            "4: `T` is only known when the program runs, and `reflect.build` has to know it at compile time: use `reflect.Class.instantiate<T>(…)`, which checks the fields when it is called",
            "8: `T` is only known when the program runs",
            "16: this code failed while compiling: `int` is not a class, so it has no fields",
        ],
    );
}

#[test]
fn comptime_code_can_refuse_with_a_message() {
    check_reports(
        r#"class Min {
    value: int,
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(value: int = 0) -> Self throws never { Min { value } }
    }
}
class Order {
    @Min(value = 1)
    id: string,
}
function check<T>(x: T) -> void {
    comptime for (let f in reflect.fields<T>()) {
        comptime if let min: Min = f.tag<Min>() {
            comptime if (f.type != reflect.Type.of<int>()) {
                comptime_error(`@Min only works on int, but ${f.name} is ${f.type}`);
            }
        }
    }
}
function a(order: Order) -> void { check(order) }
"#,
        &["16: @Min only works on int, but id is string (in `check<Order>`)"],
    );
}

#[test]
fn what_repeats_or_goes_away_cannot_be_left() {
    check_reports(
        r#"function a() -> int {
    comptime for (let n in [1, 2]) { break; }
    1
}
function b() -> string { let x = comptime if (1 == 2) { "a" }; x }
class Order { id: string }
function c() -> Order { reflect.build<Order>((f) -> { return "a"; }) }
"#,
        &[
            "2: `break` cannot leave a `comptime for`: its body is repeated, and there is no loop when the program runs",
            "5: a `comptime if` that is used as a value needs an `else`",
            "7: the lambda of `reflect.build` cannot use `return`: its code becomes the value of a field",
        ],
    );
}

#[test]
fn a_syntax_error_is_the_only_error_of_a_correct_program() {
    check_reports(
        r#"class Order { id: string, total: int }
function reset<T>(x: T) -> void {
    comptime for (let f in reflect.fields<T>()) { reflect.field(x, f) = 0; }
}
const count = comptime { reflect.fields<Order>().length() };
function a(order: Order) -> void { reset(order) }
function b() -> int { 1 + }
"#,
        &["7: unexpected token"],
    );
}

#[test]
fn copies_are_shown_as_the_function_the_user_wrote() {
    let folder = project(
        r#"class Order {
    id: string,
}

function fail<T>(x: T) -> int {
    comptime for (let f in reflect.fields<T>()) {
        baml.sys.panic(f.name);
    }
    comptime if (reflect.fields<T>().length() == 1) { return 1; }
    2
}

function main() -> int {
    fail(Order { id: "a" })
}
"#,
    );
    let shown = |args: &[&str]| {
        let output = text(&run(folder.path(), args));
        assert!(
            !output.contains('$') && !output.contains("_pending"),
            "{output}"
        );
        output
    };
    let checked = shown(&["check"]);
    assert!(!checked.contains("warning"), "{checked}");
    // Compiled BAML cannot switch between tasks on Windows yet.
    if !cfg!(windows) {
        let output = shown(&["run", "main"]);
        assert!(output.contains("line 7, in user.fail"), "{output}");
    }
    let listing = shown(&["describe"]);
    assert_eq!(listing.matches(" fail ").count(), 1, "{listing}");
    let targets = shown(&["run", "--list"]);
    assert_eq!(targets.matches(" fail").count(), 1, "{targets}");
    let body = shown(&["describe", "fail"]);
    assert!(body.contains("comptime for (let f in"), "{body}");
}
