//! The Rust generator's native back end (`backend = "native"`) on a stress
//! project: `baml generate` through the real CLI, then `cargo check` of the
//! generated crate against `sdks/rust/bridge_native`, with warnings denied,
//! with every feature and with none.
//!
//! The project holds what broke or could break generated code: parameter
//! names the generator also uses (`w`, `r`, its own `__baml_arg` prefix),
//! Rust keywords, root functions named like the native crate root's own
//! items (`library_path`, `init_with_path`, ...), deep and recursive classes,
//! a boxed alias field, every kind of union (literals, classes, lists,
//! optional, nested, behind an alias, in fields), defaults, throws, and the
//! things the native back end skips (generics, methods, `json`, callbacks).
#![cfg(unix)]
#![allow(clippy::missing_panics_doc)]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const BAML_TOML: &str = r#"[package]
name = "native_stress"

[generator.rust]
output_type = "rust"
naming_convention = "preserve-case"
backend = "native"
output_dir = "sdk"
"#;

const SOURCES: &[(&str, &str)] = &[
    (
        "names.baml",
        r#"
function f(w: int) -> int { w }
function g(r: string, w: Boom) -> string { r }
function prefix(__baml_arg_0: int, w: int, r: int) -> int { w }
function named_w(ww: int, r: string, error: bool, item: int, value: int, some: int, set: int) -> int { ww }
function named_options(options: int, control: int, baml: int) -> int { options }
function move_param(move: int, loop: int, ref: int) -> int { move }
function library_path(x: int) -> int { x }
function library_handle(x: int) -> int { x }
function init_with_path(x: int) -> int { x }
function init(x: int) -> int { x }
function fooBar(x: int) -> int { x }
function foo_bar(x: int) -> int { x }
/// Doc with */ inside, `backticks`, "quotes", 'single', é 中文 and a backslash \
function doc_fn(x: int) -> int { x }
"#,
    ),
    (
        "classes.baml",
        r#"
class Empty {}
class SelfRef {
  value int
  next SelfRef?
  kids SelfRef[]
  by_name map<string, SelfRef>
}
class Keywords {
  type string
  move bool
  loop float
  ref string
  crate int
  async string
  dyn int
}
class Boom {
  code int
  msg string
}
class Oops {
  why string
}
enum One {
  Only
}
enum Color {
  Red
  Green
}
class L1 { a int  next L2 }
class L2 { a int  next L3 }
class L3 { a int  next L4 }
class L4 { a int  next L5 }
class L5 { a int  next L6 }
class L6 { a int  next L7 }
class L7 { a int  lit "seven" }
class Link {
  value int
  next MaybeLink
}
type MaybeLink = Link?
class Circle {
  kind "circle"
  r float
}
class Square {
  kind "square"
  side float
}
function echo_empty(e: Empty) -> Empty { e }
function echo_self_ref(s: SelfRef) -> SelfRef { s }
function echo_keywords(k: Keywords) -> Keywords { k }
function echo_one(o: One) -> One { o }
function deep(x: L1) -> L1 { x }
function echo_link(l: Link) -> Link { l }
function shape(s: Circle | Square) -> Circle | Square { s }
function variant_param(c: Color.Red) -> Color.Red { c }
"#,
    ),
    (
        "unions.baml",
        r#"
type AB = A | B
type Num = int
class A { a int }
class B { b string }
class C { c bool }
class Holder {
  x AB | int
  ou (A | B)?
  lu (int | string)[]
}
function u_lit(x: "a" | "b" | "c") -> "a" | "b" | "c" { x }
function u_cls(x: A | B) -> A | B { x }
function u_list(x: int[] | string) -> int[] | string { x }
function u_opt(x: int | string | null) -> int | string | null { x }
function u_nested(x: (int | string) | bool) -> (int | string) | bool { x }
function u_alias(x: AB | C) -> AB | C { x }
function u_map(x: map<string, int> | int) -> map<string, int> | int { x }
function u_enum(x: Color | int) -> Color | int { x }
function u_list_of(x: (int | string)[]) -> (int | string)[] { x }
function u_tuple_arm(x: (int, string) | bool) -> (int, string) | bool { x }
function u_bool_lit(x: bool | "yes") -> bool | "yes" { x }
function u_alias_scalar(x: Num | string) -> Num | string { x }
function echo_holder(h: Holder) -> Holder { h }
function map_union(m: map<string, A | B>) -> map<string, A | B> { m }
function list_opt_cls(xs: (A?)[]) -> (A?)[] { xs }
function lit_opt(x: "a" | "b" | null) -> "a" | "b" | null { x }
"#,
    ),
    (
        "values.baml",
        r#"
function no_args() -> int { 42 }
function only_optional(a: int? = null, b: string = "x", c: float = 1.5) -> string { b }
function def_union(x: int | string = 1) -> int | string { x }
function def_enum(c: Color = Color.Green) -> Color { c }
function lit_ret() -> "hello" { "hello" }
function lit_int_ret() -> 5 { 5 }
function bool_lit() -> true { true }
function null_ret() -> null { null }
function void_ret(x: int) -> void { }
function big(x: bigint) -> bigint { x }
function bytes_echo(b: uint8array) -> uint8array { b }
function tuple_nested(t: ((int, string), bool?)) -> ((int, string), bool?) { t }
function map_nested(m: map<string, map<string, int[]>>) -> map<string, map<string, int[]>> { m }
function echo_unknown(x: unknown) -> unknown { x }
function unknown_list(x: unknown[]) -> map<string, unknown> { {} }
class WithUnknown {
  u unknown
  ou unknown?
}
function echo_with_unknown(x: WithUnknown) -> WithUnknown { x }
function throws_boom(code: int) -> int throws Boom { throw Boom { code: code, msg: "kaboom" } }
function throws_two(code: int) -> int throws Boom | Oops {
  if (code > 0) { throw Boom { code: code, msg: "b" } }
  throw Oops { why: "o" }
}
function throws_str(x: int) -> int throws string { throw "bad" }
function throws_list(x: int) -> int throws int[] { throw [1, 2] }
"#,
    ),
    (
        "skipped.baml",
        r#"
class WithMethod {
  v int
  function get(self) -> int { self.v }
  function make(v: int) -> WithMethod { WithMethod { v: v } }
}
class Generic<T> {
  v T
}
function generic_id<T>(x: T) -> T { x }
function generic_arg(g: Generic<int>) -> int { 1 }
function takes_json(j: json) -> json { j }
function takes_fn(f: (x: int) -> int) -> int { f(1) }
"#,
    ),
    (
        "ns_alpha/items.baml",
        r#"
class Item {
  id int
}
function make_item(id: int) -> Item { Item { id: id } }
"#,
    ),
    (
        "ns_beta/items.baml",
        r#"
class Item {
  name string
  alpha root.alpha.Item
}
function either(x: root.alpha.Item | Item) -> root.alpha.Item | Item { x }
"#,
    ),
];

fn write_project(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir.join("baml_src")).unwrap();
    fs::write(dir.join("baml.toml"), BAML_TOML).unwrap();
    for (path, source) in SOURCES {
        let path = dir.join("baml_src").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Runs `cargo <args>` in the generated crate; offline first (the
/// workspace lockfile is copied in, so every dependency is already
/// cached), online if the cache misses something.
fn cargo(krate: &Path, target: &Path, args: &[&str]) -> std::process::Output {
    let run = |offline: bool| {
        let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string()));
        cmd.args(args)
            .current_dir(krate)
            .env("CARGO_TARGET_DIR", target)
            .env("RUSTFLAGS", "-D warnings")
            .env_remove("RUSTC_WORKSPACE_WRAPPER");
        if offline {
            cmd.arg("--offline");
        }
        cmd.output().expect("run cargo")
    };
    let out = run(true);
    if out.status.success() || !String::from_utf8_lossy(&out.stderr).contains("offline") {
        return out;
    }
    run(false)
}

#[test]
fn native_sdk_of_a_stress_project_compiles_without_warnings() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_sdk_codegen")
        .join(format!("stress-{}", std::process::id()));
    write_project(&dir);

    let out = Command::new(common::baml_cli())
        .args(["generate", "--project-dir", dir.to_str().unwrap()])
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run baml generate");
    let log = format!(
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "baml generate failed:\n{log}");
    // The native back end says why it leaves things out.
    for skipped in ["generic", "class methods", "json"] {
        assert!(log.contains(skipped), "no `{skipped}` skip warning:\n{log}");
    }

    let krate = dir.join("sdk").join("baml_sdk");
    let manifest = krate.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let runtime = workspace_root().join("sdks/rust/bridge_native");
    let patched = text
        .lines()
        .map(|line| {
            if line.starts_with("baml_bridge = { package = \"baml_native\"") {
                format!(
                    "baml_bridge = {{ package = \"baml_native\", path = \"{}\" }}",
                    runtime.display()
                )
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_ne!(text, patched, "no baml_native dependency in:\n{text}");
    fs::write(&manifest, patched).unwrap();
    fs::copy(
        workspace_root().join("Cargo.lock"),
        krate.join("Cargo.lock"),
    )
    .unwrap();

    let lib = fs::read_to_string(krate.join("src/lib.rs")).unwrap();
    // The root names the native crate root declares itself are taken by
    // its own items, so the BAML functions are renamed around them.
    for root in ["library_path", "library_handle", "init_with_path", "init"] {
        assert!(
            !lib.contains(&format!("pub async fn {root}(")),
            "`{root}` collides with the crate root's own item"
        );
    }

    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("native_sdk_codegen/target");
    for features in [&["--all-features"][..], &[][..]] {
        let mut args = vec!["check", "--message-format", "short"];
        args.extend_from_slice(features);
        let out = cargo(&krate, &target, &args);
        assert!(
            out.status.success(),
            "cargo {args:?} of the generated native SDK failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
