//! The Rust generator's native back end (`backend = "native"`) on a stress
//! project: `baml generate` through the real CLI, then `cargo check` of the
//! generated crate against `sdks/rust/bridge_native`, with warnings denied,
//! with every feature and with none.
//!
//! The project holds what broke or could break generated code: parameter
//! names like the generator's own (`w`, `r`, `__w`, `__baml_call_options`),
//! Rust keywords, root functions named like the native crate root's own
//! items (`library_path`, `init_with_path`, ...), deep and recursive classes,
//! a boxed alias field, every kind of union (literals, classes, lists,
//! optional, nested, behind an alias, in fields), defaults, throws,
//! callbacks, function values, handle classes, methods, host values, and the
//! things the native back end skips (a union with a `json` arm), and
//! `json` and generics in every position.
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

[bridge.rust]
language = "rust"
naming_convention = "preserve-case"
client_mode = "async"
backend = "native"
destination = "sdk"
"#;

const SOURCES: &[(&str, &str)] = &[
    (
        "names.baml",
        r#"
function f(w: int) -> int { w }
function g(r: string, w: Boom) -> string { r }
function prefix(__baml_arg_0: int, w: int, r: int, __w: int, __r: int, __baml_call_options: int, __error: int, __w_: int) -> int { w }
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
  value: int
  next: SelfRef?
  kids: SelfRef[]
  by_name: map<string, SelfRef>
}
class Keywords {
  type: string
  move: bool
  loop: float
  ref: string
  crate: int
  async: string
  dyn: int
}
class Boom {
  code: int
  msg: string
}
class Oops {
  why: string
}
enum One {
  Only
}
enum Color {
  Red
  Green
}
class L1 { a: int  next: L2 }
class L2 { a: int  next: L3 }
class L3 { a: int  next: L4 }
class L4 { a: int  next: L5 }
class L5 { a: int  next: L6 }
class L6 { a: int  next: L7 }
class L7 { a: int  lit: "seven" }
class Link {
  value: int
  next: MaybeLink
}
type MaybeLink = Link?
class Circle {
  kind: "circle"
  r: float
}
class Square {
  kind: "square"
  side: float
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
class A { a: int }
class B { b: string }
class C { c: bool }
class Holder {
  x: AB | int
  ou: (A | B)?
  lu: (int | string)[]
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
  u: unknown
  ou: unknown?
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
  v: int
  function get(self) -> int { self.v }
  function make(v: int) -> WithMethod { WithMethod { v: v } }
}
class Generic<T> {
  v: T
}
function generic_id<T>(x: T) -> T { x }
function generic_arg(g: Generic<int>) -> int { 1 }
function takes_json(j: json) -> json { j }
type JsonAlias = json
class JsonHolder {
  payload: json
  list: json[]
  mapping: map<string, json>
  nullable: json?
  aliased: JsonAlias
}
function json_positions(h: JsonHolder, o: json?, l: json[], m: map<string, json>) -> JsonHolder { h }
function json_callback(f: (json) -> json, j: json) -> json { f(j) }
function json_or_int(x: json | int) -> int { 1 }
function takes_fn(f: (x: int) -> int) -> int { f(1) }
"#,
    ),
    (
        // Every Rust keyword, prelude and builtin name, and every name the
        // generated bodies use (closure parameters, locals, helpers, crate
        // root items), that BAML accepts, as a parameter name and as a field
        // name, over every kind of codec.
        "sweep.baml",
        r#"
enum SweepE {
  Some
  None
  Ok
  Err
  Self
}
class Sweep {
  as: int
  async: string
  const: Boom
  crate: int | string
  dyn: int?
  extern: int[]
  false: map<string, int>
  fn: (int | string)?
  gen: SweepE
  impl: int
  loop: string
  mod: Boom
  move: int | string
  mut: int?
  pub: int[]
  ref: map<string, int>
  self: (int | string)?
  Self: SweepE
  static: int
  struct: string
  super: Boom
  trait: int | string
  true: int?
  type: int[]
  unsafe: map<string, int>
  use: (int | string)?
  where: SweepE
  abstract: int
  become: string
  box: Boom
  do: int | string
  final: int?
  macro: int[]
  override: map<string, int>
  priv: (int | string)?
  try: SweepE
  typeof: int
  unsized: string
  virtual: Boom
  yield: int | string
  union: int?
  raw: int[]
  Some: map<string, int>
  None: (int | string)?
  Ok: SweepE
  Err: int
  Option: string
  Result: Boom
  Vec: int | string
  String: int?
  Box: int[]
  Default: map<string, int>
  Clone: (int | string)?
  Copy: SweepE
  Send: int
  Sync: string
  Drop: Boom
  Fn: int | string
  FnMut: int?
  FnOnce: int[]
  Iterator: map<string, int>
  IntoIterator: (int | string)?
  ToString: SweepE
  Into: int
  From: string
  AsRef: Boom
  str: int | string
  u8: int?
  u32: int[]
  u64: map<string, int>
  i64: (int | string)?
  f64: SweepE
  bool: int
  usize: string
  char: Boom
  core: int | string
  std: int?
  alloc: int[]
  w: map<string, int>
  r: (int | string)?
  _w: SweepE
  _r: int
  __item: string
  __value: Boom
  __key: int | string
  __some: int?
  __set: int[]
  __n: map<string, int>
  __items: (int | string)?
  __map: SweepE
  __index: int
  __start: string
  __read: Boom
  __v: int | string
  __id: int?
  __all: int[]
  __inner: map<string, int>
  __lit: (int | string)?
  __baml_arg_0: SweepE
  __baml_arg: int
  __baml_arg__0: string
  baml: Boom
  error: int | string
  index: int?
  value: int[]
  item: map<string, int>
  some: (int | string)?
  set: SweepE
  options: int
  control: string
  __timeout: Boom
  __BamlThrownUnion: int | string
  __BamlUnion: int?
  encode: int[]
  decode: map<string, int>
  library: (int | string)?
  init: SweepE
  init_with_path: int
  library_path: string
  library_handle: Boom
  _native: int | string
  lib: int?
  main: int[]
  x: map<string, int>
}
function sweep_params(
  as: int,
  async: string,
  const: Boom,
  crate: int | string,
  dyn: int?,
  extern: int[],
  false: map<string, int>,
  fn: (int | string)?,
  gen: SweepE,
  impl: int,
  loop: string,
  mod: Boom,
  move: int | string,
  mut: int?,
  pub: int[],
  ref: map<string, int>,
  Self: (int | string)?,
  static: SweepE,
  struct: int,
  super: string,
  trait: Boom,
  true: int | string,
  type: int?,
  unsafe: int[],
  use: map<string, int>,
  where: (int | string)?,
  abstract: SweepE,
  become: int,
  box: string,
  do: Boom,
  final: int | string,
  macro: int?,
  override: int[],
  priv: map<string, int>,
  try: (int | string)?,
  typeof: SweepE,
  unsized: int,
  virtual: string,
  yield: Boom,
  union: int | string,
  raw: int?,
  Some: int[],
  None: map<string, int>,
  Ok: (int | string)?,
  Err: SweepE,
  Option: int,
  Result: string,
  Vec: Boom,
  String: int | string,
  Box: int?,
  Default: int[],
  Clone: map<string, int>,
  Copy: (int | string)?,
  Send: SweepE,
  Sync: int,
  Drop: string,
  Fn: Boom,
  FnMut: int | string,
  FnOnce: int?,
  Iterator: int[],
  IntoIterator: map<string, int>,
  ToString: (int | string)?,
  Into: SweepE,
  From: int,
  AsRef: string,
  str: Boom,
  u8: int | string,
  u32: int?,
  u64: int[],
  i64: map<string, int>,
  f64: (int | string)?,
  bool: SweepE,
  usize: int,
  char: string,
  core: Boom,
  std: int | string,
  alloc: int?,
  w: int[],
  r: map<string, int>,
  _w: (int | string)?,
  _r: SweepE,
  __item: int,
  __value: string,
  __key: Boom,
  __some: int | string,
  __set: int?,
  __n: int[],
  __items: map<string, int>,
  __map: (int | string)?,
  __index: SweepE,
  __start: int,
  __read: string,
  __v: Boom,
  __id: int | string,
  __all: int?,
  __inner: int[],
  __lit: map<string, int>,
  __baml_arg_0: (int | string)?,
  __baml_arg: SweepE,
  __baml_arg__0: int,
  baml: string,
  error: Boom,
  index: int | string,
  value: int?,
  item: int[],
  some: map<string, int>,
  set: (int | string)?,
  options: SweepE,
  control: int,
  __timeout: string,
  __BamlThrownUnion: Boom,
  __BamlUnion: int | string,
  encode: int?,
  decode: int[],
  library: map<string, int>,
  init: (int | string)?,
  init_with_path: SweepE,
  library_path: int,
  library_handle: string,
  _native: Boom,
  lib: int | string,
  main: int?,
  x: int[]
) -> int { 1 }
function sweep_class(x: Sweep) -> Sweep { x }
"#,
    ),
    (
        // Unions whose value alone does not say the member (two lists, two
        // maps, two tuples of one length): the SDK names the member.
        "union_skip.baml",
        r#"
class HoldsLists {
  v: int[] | string[]
}
function us_list(x: int[] | string[]) -> int { 1 }
function us_map(x: map<string, int> | map<string, string>) -> int { 1 }
function us_tuple(x: (int, int) | (string, string)) -> int { 1 }
function us_field(x: HoldsLists) -> int { 1 }
function us_opt(x: (int[] | string[])?) -> int { 1 }
function us_wider(x: int[] | string[] | bool) -> int { 1 }
function us_in_list(x: (int[] | string[])[]) -> int { 1 }
function us_in_map(x: map<string, int[] | string[]>) -> int { 1 }
function keep_tuples(x: (int, int) | (string, string, string)) -> (int, int) | (string, string, string) { x }
function keep_ret() -> int[] | string[] { [1] }
function keep_ret_class() -> HoldsLists { HoldsLists { v: [1] } }
"#,
    ),
    (
        // A recursive class with an optional union field (the union is
        // boxed), in every position, also through two classes; and a
        // nullable alias inside an alias union used as a union member.
        "boxed_and_nested_null.baml",
        r#"
class Node3 { v: (int | Node3)? }
class Node3b { v: Node3b | int | null }
class T3 { o: (T3 | string)? }
class R3 { v: R3? | string }
class P3 {
  q: (int | Q3)?
  l: (int | P3)[]
  m: map<string, (P3 | string)?>
  t: ((P3 | bool)?, int)
}
class Q3 { p: (P3 | bool)? }
function nc3_node(x: Node3) -> Node3 { x }
function nc3_node_b(x: Node3b) -> Node3b { x }
function nc3_t(x: T3) -> T3 { x }
function nc3_r(x: R3) -> R3 { x }
function nc3_p(x: P3) -> P3 { x }
function nc3_q(x: Q3) -> Q3 throws Q3 { x }

class C4 { a: int }
enum E4 { X  Y }
type N4 = int?
type M4 = N4 | C4
type S4 = string?
type MS4 = S4 | E4
class F4 { v: M4 | string  w: MS4 | bool }
function nc4_ret(k: int) -> M4 | bool { true }
function nc4_arg(x: M4 | bool) -> M4 | bool { x }
function nc4_opt(x: M4? | bool) -> M4? | bool { x }
function nc4_list(x: (M4 | bool)[]) -> (M4 | bool)[] { x }
function nc4_map(x: map<string, M4 | bool>) -> map<string, M4 | bool> { x }
function nc4_tuple(x: (M4 | bool, int)) -> (M4 | bool, int) { x }
function nc4_field(x: F4) -> F4 { x }
function nc4_alone(x: M4) -> M4 { x }
function nc4_throw(k: int) -> int throws M4 | bool { throw true }
"#,
    ),
    (
        "nesting.baml",
        r#"
type IS = int | string
type OIS = (int | string)?
type ISN = int | string | null
class OptU {
  v: OIS | bool
}
class NestedFields {
  a: IS? | bool
  b: (int | string)? | bool
  c: OIS | AB
  d: (OIS | bool)[]
  e: map<string, ISN | bool>
}
function n01(x: IS | bool) -> IS | bool { x }
function n02(x: IS? | bool) -> IS? | bool { x }
function n03(x: (int | string)? | bool) -> (int | string)? | bool { x }
function n04(x: OIS | bool) -> OIS | bool { x }
function n05(x: ISN | bool) -> ISN | bool { x }
function n06(x: (IS | bool)?) -> (IS | bool)? { x }
function n08(x: OIS) -> OIS { x }
function n10(x: AB? | int) -> AB? | int { x }
function n12(x: OIS[]) -> OIS[] { x }
function n15(x: OIS | AB) -> OIS | AB { x }
function n20(x: "a" | IS?) -> "a" | IS? { x }
function opt_u(x: OptU) -> OptU { x }
function nested_fields(x: NestedFields) -> NestedFields { x }
function big5(x: 5n) -> 5n { x }
function nap_for(d: baml.time.Duration) -> int { 1 }
"#,
    ),
    (
        // Callbacks of every family, function values, handle classes with
        // methods, host values, host errors.
        "calls.baml",
        r#"
class Tally {
  n: int
  function zero() -> Tally { Tally { n: 0 } }
  function add(self, k: int) -> Tally { Tally { n: self.n + k } }
  function each(self, f: (int) -> int) -> int { f(self.n) }
}
class Opaque3 {
  _secret: int
  function peek(self) -> int { self._secret }
}
function cb_int(f: (int) -> int, x: int) -> int { f(x) }
function cb_never(f: (int, string) -> string throws never, x: int) -> string { f(x, "s") }
function cb_typed(f: (int) -> int throws Boom, x: int) -> int throws Boom { f(x) }
function cb_host(f: () -> int throws baml.errors.HostCallable) -> int throws baml.errors.HostCallable { f() }
function cb_void(f: (int) -> void) -> int { f(1); 1 }
function cb_union(f: (int | string) -> (int | string)?) -> int { 1 }
function cb_class(f: (Tally, Opaque3) -> Tally[]) -> int { 1 }
function cb_two(f: (int) -> int, g: (int) -> string) -> string { g(f(1)) }
function make_fn(k: int) -> (int) -> int throws never { (x: int) -> int { x + k } }
function make_fn2() -> (a: Tally, b: map<string, int>) -> Tally? throws never { (a: Tally, b: map<string, int>) -> Tally? { null } }
function make_opaque(k: int) -> Opaque3 { Opaque3 { _secret: k } }
function echo_hv(v: baml.host.Value) -> baml.host.Value[] { [v] }
function w(r: (int) -> int, w: int) -> int { r(w) }
"#,
    ),
    (
        "alpha/items.baml",
        r#"
class Item {
  id: int
}
function make_item(id: int) -> Item { Item { id: id } }
"#,
    ),
    (
        "beta/items.baml",
        r#"
class Item {
  name: string
  alpha: root.alpha.Item
}
function either(x: root.alpha.Item | Item) -> root.alpha.Item | Item { x }
"#,
    ),
];

fn write_project(dir: &Path, sources: &[(&str, &str)]) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir.join("baml_src")).unwrap();
    fs::write(dir.join("baml.toml"), BAML_TOML).unwrap();
    for (path, source) in sources {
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

/// Classes named like Rust primitives. Checked without features: with the
/// `serde` feature, serde's derive itself breaks on a type named `str` (on
/// both back ends).
const PRIMITIVE_NAMES: &[(&str, &str)] = &[(
    "main.baml",
    r#"
class u32 { x: int }
class str { s: string }
class u64 { y: int }
function lit(x: "a" | "b", c: u32, s: str) -> "a" | "b" { x }
function pick(x: int | string) -> int | string { x }
"#,
)];

/// Writes a project, generates its native SDK, points the SDK at the
/// checkout's runtime, and returns the crate directory and the generate log.
fn generate_native(name: &str, sources: &[(&str, &str)]) -> (PathBuf, String) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_sdk_codegen")
        .join(format!("{name}-{}", std::process::id()));
    write_project(&dir, sources);

    let out = Command::new(common::baml_cli())
        .args([
            "bridge",
            "build",
            "--sdk-only",
            "--project-dir",
            dir.to_str().unwrap(),
        ])
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run baml bridge build");
    let log = format!(
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "baml bridge build failed:\n{log}");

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
    (krate, log)
}

fn cargo_check(krate: &Path, features: &[&[&str]]) {
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("native_sdk_codegen/target");
    for features in features {
        let mut args = vec!["check", "--message-format", "short"];
        args.extend_from_slice(features);
        let out = cargo(krate, &target, &args);
        assert!(
            out.status.success(),
            "cargo {args:?} of the generated native SDK failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn native_sdk_of_a_stress_project_compiles_without_warnings() {
    let (krate, log) = generate_native("stress", SOURCES);
    // The native back end says why it leaves things out.
    let skipped = "a union with a `json` member";
    assert!(log.contains(skipped), "no `{skipped}` skip warning:\n{log}");
    // ...and which names it spelled differently than the bridge back end.
    assert!(
        log.contains("`library_path` → `library_path_`"),
        "no rename note:\n{log}"
    );
    let lib = fs::read_to_string(krate.join("src/lib.rs")).unwrap();
    // `json` crosses in every position.
    for f in [
        "takes_json",
        "json_positions",
        "json_callback",
        "generic_id",
        "generic_arg",
    ] {
        assert!(
            lib.contains(&format!("pub async fn {f}")),
            "`{f}` was not generated:\n{log}"
        );
        assert!(
            !lib.contains(&format!("pub fn {f}_sync")),
            "`{f}_sync` must not be generated:\n{log}"
        );
    }
    // The root names the native crate root declares itself are taken by
    // its own items, so the BAML functions are renamed around them.
    for root in ["library_path", "library_handle", "init_with_path", "init"] {
        assert!(
            !lib.contains(&format!("pub async fn {root}(")),
            "`{root}` collides with the crate root's own item"
        );
    }

    // Every nesting of alias, optional and union is generated (none skipped).
    for f in [
        "n01",
        "n02",
        "n03",
        "n04",
        "n05",
        "n06",
        "n08",
        "n10",
        "n12",
        "n15",
        "n20",
        "opt_u",
        "nested_fields",
        "big5",
        "nc3_node",
        "nc3_node_b",
        "nc3_t",
        "nc3_r",
        "nc3_p",
        "nc3_q",
        "nc4_ret",
        "nc4_arg",
        "nc4_opt",
        "nc4_list",
        "nc4_map",
        "nc4_tuple",
        "nc4_field",
        "nc4_alone",
        "nc4_throw",
        "us_list",
        "us_map",
        "us_tuple",
        "us_field",
        "us_opt",
        "us_wider",
        "us_in_list",
        "us_in_map",
        "nap_for",
        "cb_int",
        "cb_never",
        "cb_typed",
        "cb_host",
        "cb_void",
        "cb_union",
        "cb_class",
        "cb_two",
        "make_fn",
        "make_fn2",
        "make_opaque",
        "echo_hv",
    ] {
        // A function with a callback is generic over the closure.
        assert!(
            lib.contains(&format!("pub async fn {f}("))
                || lib.contains(&format!("pub async fn {f}<")),
            "`{f}` was not generated:\n{log}"
        );
        assert!(
            !lib.contains(&format!("pub fn {f}_sync")),
            "`{f}_sync` must not be generated:\n{log}"
        );
    }
    cargo_check(&krate, &[&["--all-features"], &[]]);
}

#[test]
fn native_sdk_with_classes_named_like_primitives_compiles() {
    let (krate, _) = generate_native("primitives", PRIMITIVE_NAMES);
    cargo_check(&krate, &[&[]]);
}
