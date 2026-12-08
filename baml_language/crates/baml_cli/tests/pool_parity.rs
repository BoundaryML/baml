//! The symbol pool built from the BCU files (`baml_cli::sdk_pool`) equals the
//! one built from the compiler database (`baml_ide::build_symbol_pool`, kept
//! as the oracle): for every `sdk_tests` fixture and every C# fixture, each
//! with its tests and without them (as `baml generate` builds it); for the
//! standard library alone; for shapes that once made the two differ, and
//! shapes a review tried without finding a difference; and for dependency
//! programs (named, unnamed, transitive, empty, a diamond).

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use baml_db::{
    Dependency, Name, ProjectDatabase, SourceRoot, SourceRootKind, SourceRootSpec,
    baml_compiler_diagnostics::Severity,
};
use baml_sdkgen_types::{Symbol, SymbolPool};

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk_tests/fixtures")
}

/// The fixtures SDK codegen skips (`sdk_test_harness_runner::fixtures::SKIPPED`):
/// `host_reflect` does not compile until the host-reflection slices land.
const SKIPPED: &[&str] = &["host_reflect"];

fn fixture_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_root())
        .expect("sdk_tests/fixtures exists")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("baml_src").is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !SKIPPED.contains(&name.as_str()))
        .collect();
    names.sort();
    names
}

/// A database holding the standard library and one workspace package with
/// the `.baml` files under `baml_src`, checked to compile without errors.
fn load_workspace(baml_src: &Path) -> (ProjectDatabase, SourceRoot) {
    let canonical = std::fs::canonicalize(baml_src).expect("baml_src exists");
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(
            canonical.clone(),
            SourceRootKind::Workspace,
        ))
        .expect("a workspace root");
    for path in baml_db::discover_baml_files(&canonical) {
        let text = std::fs::read_to_string(&path).expect("a readable .baml file");
        db.add_or_update_file_in(root, &path, &text);
    }
    assert_no_errors(&db, &baml_src.display().to_string());
    (db, root)
}

fn assert_no_errors(db: &ProjectDatabase, label: &str) {
    let errors: Vec<String> = baml_db::collect_diagnostics(db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect();
    assert!(
        errors.is_empty(),
        "{label} has compile errors:\n{}",
        errors.join("\n")
    );
}

/// Every difference between the two pools of `root`, rendered for reading;
/// empty when they are equal.
fn pool_differences(label: &str, db: &ProjectDatabase, root: SourceRoot) -> String {
    let oracle = baml_ide::build_symbol_pool(db, root);
    let from_bcu = baml_cli::sdk_pool::symbol_pool(db, root)
        .unwrap_or_else(|error| panic!("{label}: pool_from_bcu failed: {error:#}"));
    assert!(!oracle.is_empty(), "{label}: the oracle pool is empty");
    describe_differences(label, &oracle, &from_bcu)
}

fn describe_differences(label: &str, oracle: &SymbolPool, from_bcu: &SymbolPool) -> String {
    fn render(pool: &SymbolPool) -> BTreeMap<String, &Symbol> {
        pool.iter()
            .map(|(key, symbol)| (format!("{key:?}"), symbol))
            .collect()
    }
    let (oracle, from_bcu) = (render(oracle), render(from_bcu));
    let mut out = String::new();
    for key in oracle
        .keys()
        .chain(from_bcu.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        match (oracle.get(key), from_bcu.get(key)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                let _ = writeln!(out, "{label}: {key} differs (- HIR oracle, + BCU):");
                out.push_str(&line_diff(&format!("{a:#?}"), &format!("{b:#?}")));
            }
            (Some(_), None) => {
                let _ = writeln!(out, "{label}: {key} only in the HIR oracle");
            }
            (None, Some(_)) => {
                let _ = writeln!(out, "{label}: {key} only in the BCU pool");
            }
            (None, None) => unreachable!(),
        }
    }
    out
}

/// A line diff of two texts (longest common subsequence), with two lines of
/// context around each change.
fn line_diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut lines: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            lines.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
            lines.push(('+', b[j]));
            j += 1;
        } else {
            lines.push(('-', a[i]));
            i += 1;
        }
    }
    let changed: Vec<bool> = lines.iter().map(|(tag, _)| *tag != ' ').collect();
    let mut out = String::new();
    let mut skipped = false;
    for (index, (tag, line)) in lines.iter().enumerate() {
        let near = (index.saturating_sub(2)..=(index + 2).min(lines.len() - 1))
            .any(|other| changed[other]);
        if near {
            let _ = writeln!(out, "  {tag} {line}");
            skipped = false;
        } else if !skipped {
            out.push_str("    ...\n");
            skipped = true;
        }
    }
    out
}

fn fail_on(differences: &str) {
    assert!(
        differences.is_empty(),
        "the BCU pool differs from the HIR oracle:\n{differences}"
    );
}

/// One project, compared with its tests and again without them (as `baml
/// generate` builds it).
fn compare_with_and_without_tests(label: &str, mut db: ProjectDatabase, root: SourceRoot) {
    let mut differences = pool_differences(label, &db, root);
    db.exclude_tests(root);
    differences.push_str(&pool_differences(&format!("{label} (no tests)"), &db, root));
    fail_on(&differences);
}

fn fixture(name: &str) {
    let (db, root) = load_workspace(&fixtures_root().join(name).join("baml_src"));
    compare_with_and_without_tests(name, db, root);
}

fn csharp_fixture(name: &str) {
    let baml_src = csharp_root().join(name).join("baml_src");
    let (db, root) = load_workspace(&baml_src);
    compare_with_and_without_tests(&format!("csharp/{name}"), db, root);
}

fn csharp_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk_tests/crates/csharp")
}

/// One test per fixture, so the runner spreads them across threads.
macro_rules! fixture_tests {
    ($run:ident, $list:ident: $($name:ident),* $(,)?) => {
        const $list: &[&str] = &[$(stringify!($name)),*];
        $(
            #[test]
            fn $name() {
                $run(stringify!($name));
            }
        )*
    };
}

mod shared_fixture {
    use super::fixture;
    fixture_tests!(fixture, NAMES:
        docstrings_etc,
        function_calls,
        llm_functions,
        type_shapes,
        unsupported_only,
    );
    pub(super) const LISTED: &[&str] = NAMES;
}

mod csharp {
    use super::csharp_fixture;
    fixture_tests!(csharp_fixture, NAMES:
        basic_calls,
        dynamic_values,
        failures_and_cancellation,
        generics,
        host_callables,
        media,
        primitive_edges,
        stdlib_resources,
        stdlib_structurals,
        streaming,
        tuples,
        type_roundtrips,
    );
    pub(super) const LISTED: &[&str] = NAMES;
}

/// The two lists above name exactly the fixtures on disk.
#[test]
fn fixture_lists_match_the_directories() {
    assert_eq!(fixture_names(), shared_fixture::LISTED);
    let mut on_disk: Vec<String> = std::fs::read_dir(csharp_root())
        .expect("sdk_tests/crates/csharp exists")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("baml_src").is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    assert_eq!(on_disk, csharp::LISTED);
}

/// An empty project: the pool is the standard library's alone.
#[test]
fn standard_library_alone() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (db, root) = load_workspace(dir.path());
    fail_on(&pool_differences("stdlib", &db, root));
}

/// A package of a program built in memory: its directory, kind, declared
/// name, edges (to packages listed before it) and files.
struct Package<'a> {
    dir: &'a str,
    kind: SourceRootKind,
    name: Option<&'a str>,
    edges: &'a [(&'a str, &'a str)],
    files: &'a [(&'a str, &'a str)],
}

/// A database holding the standard library and `packages`, checked to
/// compile; the root is the last package.
fn program(
    label: &str,
    packages: &[Package<'_>],
) -> (tempfile::TempDir, ProjectDatabase, SourceRoot) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let mut roots: Vec<(&str, SourceRoot)> = Vec::new();
    for package in packages {
        let path = dir.path().join(package.dir);
        std::fs::create_dir_all(&path).expect("a package directory");
        let path = std::fs::canonicalize(path).expect("a canonical path");
        let mut spec = SourceRootSpec::new(path.clone(), package.kind).depending_on(
            package
                .edges
                .iter()
                .map(|(edge, target)| Dependency {
                    name: Name::new(edge),
                    root: roots
                        .iter()
                        .find(|(dir, _)| dir == target)
                        .map(|(_, root)| *root)
                        .expect("an edge names an earlier package"),
                })
                .collect(),
        );
        if let Some(name) = package.name {
            spec = spec.named(Name::new(name));
        }
        let root = db.add_source_root(spec).expect("a source root");
        for (file, text) in package.files {
            db.add_or_update_file_in(root, &path.join(file), text);
        }
        roots.push((package.dir, root));
    }
    assert_no_errors(&db, label);
    let root = roots.last().expect("a root package").1;
    (dir, db, root)
}

/// A one-file workspace project.
fn shape(label: &str, source: &str) {
    let (_dir, db, root) = program(
        label,
        &[Package {
            dir: "app",
            kind: SourceRootKind::Workspace,
            name: None,
            edges: &[],
            files: &[("main.baml", source)],
        }],
    );
    compare_with_and_without_tests(label, db, root);
}

// ── Shapes that made the two pools differ ───────────────────────────────────

/// `@@json.omit_nulls` on a class whose optional field is spelled through an
/// alias of `null`, or as a nested union: the class keeps its own flag.
#[test]
fn omit_nulls_through_an_alias_or_a_nested_union() {
    shape(
        "omit_nulls_alias_and_nested",
        r#"
type Nothing = null

class OmitViaAliasArm {
  a int | Nothing
  b string
  @@json.omit_nulls
}

class OmitViaNestedUnion {
  a (int | null) | string
  @@json.omit_nulls
}

class OmitWithoutOptional {
  a int
  @@json.omit_nulls
}

class OmitGeneric<T> {
  a T
  b int?
  @@json.omit_nulls
}

function round_trip(value: OmitViaAliasArm, other: OmitViaNestedUnion, plain: OmitWithoutOptional, generic: OmitGeneric<string>) -> OmitViaAliasArm {
  value
}
"#,
    );
}

/// A projection through a pinned bound (`T.Item` with `T extends
/// Src<Item = string>`) is `string` in both pools: in a free function, a
/// static and an instance method, and a method of a generic class.
#[test]
fn projection_through_a_pinned_bound() {
    shape(
        "pinned_projection",
        r#"
interface Src {
  type Item
  function get(self) -> Self.Item throws never
}

class Text {
  text string

  implements Src {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

function take<T extends Src<Item = string>>(source: T) -> T.Item {
  source.get()
}

function take_all<T extends Src<Item = string>>(sources: T[], first: T.Item) -> T.Item[] {
  [first]
}

class Holder {
  label string

  function sm<T extends Src<Item = string>>(source: T) -> T.Item {
    source.get()
  }

  function m<T extends Src<Item = string>>(self, source: T) -> T.Item {
    source.get()
  }
}

class Wrapped<T extends Src<Item = string>> {
  inner T

  function get(self) -> T.Item {
    self.inner.get()
  }
}
"#,
    );
}

// ── Shapes a review tried without finding a difference ──────────────────────

/// Aliases that denote the unit type, and unions that collapse to it.
#[test]
fn aliases_to_null() {
    shape(
        "aliases_to_null",
        r#"
type Unit1 = null
type Unit2 = Unit1
type NullOrNull = null | null
type NeverOrNull = never | null
type Void = void
type MaybeInt = int | Unit2

class Units {
  a Unit1
  b NullOrNull
  c NeverOrNull
  d MaybeInt
  e int | Void
}

function units(a: Unit2, b: MaybeInt = null) -> Void {
  null
}
"#,
    );
}

/// Unions nested in unions, optionals of unions, unions in containers.
#[test]
fn nested_unions() {
    shape(
        "nested_unions",
        r#"
type Inner = int | string
type Outer = Inner | bool | null

class Nested {
  a (int | null) | string
  b (Inner | float)?
  c map<string, (int | string)[]>
  d Outer
  e int | Nothing | string
}

type Nothing = null

function pick(value: (int | (string | bool))?, fallback: Outer = 1) -> Inner | Outer {
  1
}
"#,
    );
}

/// Interfaces with associated types: in-body and out-of-body `implements`,
/// default methods, an unpinned bound (still unknown to both pools) and an
/// existential interface type.
#[test]
fn associated_types() {
    shape(
        "associated_types",
        r#"
interface Shape {
  type Unit
  function area(self) -> Self.Unit throws never
  function describe(self) -> string throws never {
    "shape"
  }
}

class Square {
  side int

  implements Shape {
    type Unit = int

    function area(self) -> Self.Unit {
      self.side * self.side
    }
  }
}

class Circle {
  radius float
}

implements Shape for Circle {
  type Unit = float

  function area(self) -> Self.Unit {
    self.radius * self.radius * 3.0
  }
}

function area_of<T extends Shape>(shape: T) -> T.Unit {
  shape.area()
}

function int_area(shape: Shape<Unit = int>) -> int {
  shape.area()
}
"#,
    );
}

/// Parameter defaults of every form, on free functions and methods.
#[test]
fn parameter_defaults() {
    shape(
        "parameter_defaults",
        r#"
enum Mode {
  Fast
  Slow
}

const LIMIT: int = 10

class Config {
  name string

  function make(name: string = "a \"quoted\"\nname", retries: int = -3) -> Config {
    Config { name: name }
  }

  function with(self, mode: Mode = Mode.Fast, tags: string[] = ["x"], extra: map<string, int> = {}) -> Config {
    self
  }
}

function defaults(a: int = 1, b: float = -0.5, c: string? = null, d: int[] = [], e: map<string, int> = {}, f: int = LIMIT + 2, g: bool = !false, h: bigint = 10n, i: Mode = Mode.Slow) -> int {
  a
}
"#,
    );
}

// ── Dependency programs ─────────────────────────────────────────────────────

/// Dependencies are keyed under their labels: a named package under its own
/// name (not the edge name it is reached by), an unnamed one under the edge
/// name, and a transitive one through its dependent.
#[test]
fn dependency_packages() {
    let (_dir, db, root) = program(
        "dependency program",
        &[
            Package {
                dir: "core",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[],
                files: &[(
                    "core.baml",
                    "/// A tag.\nclass Tag {\n  label string @json.rename(\"Label\")\n}\n\nenum Level {\n  Low\n  High\n}\n\ntype Tags = Tag[]\n",
                )],
            },
            Package {
                dir: "lib",
                kind: SourceRootKind::Dependency,
                name: Some("library"),
                edges: &[("core", "core")],
                files: &[(
                    "ns_shapes/lib.baml",
                    "class Holder {\n  tags core.Tags\n  level core.Level?\n  function make(label: string = \"x\") -> Holder {\n    Holder { tags: [core.Tag { label: label }], level: null }\n  }\n}\n\nfunction wrap(tag: core.Tag, level: core.Level = core.Level.Low) -> Holder {\n  Holder { tags: [tag], level: level }\n}\n",
                )],
            },
            Package {
                dir: "app",
                kind: SourceRootKind::Workspace,
                name: None,
                edges: &[("mylib", "lib")],
                files: &[(
                    "main.baml",
                    "function run(holder: mylib.shapes.Holder) -> mylib.shapes.Holder {\n  holder\n}\n",
                )],
            },
        ],
    );
    fail_on(&pool_differences("dependencies", &db, root));
}

/// An edge to a package with no files: its `.bmeta` slot binds to nothing,
/// which is fine because nothing names it, directly or through it.
#[test]
fn empty_dependency_packages() {
    let (_dir, db, root) = program(
        "empty dependencies",
        &[
            Package {
                dir: "core",
                kind: SourceRootKind::Dependency,
                name: Some("core"),
                edges: &[],
                files: &[("core.baml", "class Tag {\n  label string\n}\n")],
            },
            Package {
                dir: "through",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[("inner", "core")],
                files: &[],
            },
            Package {
                dir: "empty",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[],
                files: &[],
            },
            Package {
                dir: "app",
                kind: SourceRootKind::Workspace,
                name: None,
                edges: &[("meta", "empty"), ("via", "through"), ("core", "core")],
                files: &[(
                    "main.baml",
                    "function run(tag: core.Tag) -> core.Tag {\n  tag\n}\n",
                )],
            },
        ],
    );
    fail_on(&pool_differences("empty dependencies", &db, root));
}

/// A diamond: two dependencies reach one package under different edge names.
#[test]
fn dependency_diamond() {
    let (_dir, db, root) = program(
        "dependency diamond",
        &[
            Package {
                dir: "core",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[],
                files: &[(
                    "core.baml",
                    "class Point {\n  x int\n  y int\n}\n\ntype Points = Point[]\n",
                )],
            },
            Package {
                dir: "left",
                kind: SourceRootKind::Dependency,
                name: Some("left"),
                edges: &[("geometry", "core")],
                files: &[(
                    "left.baml",
                    "function origin() -> geometry.Point {\n  geometry.Point { x: 0, y: 0 }\n}\n",
                )],
            },
            Package {
                dir: "right",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[("shapes", "core")],
                files: &[("right.baml", "class Path {\n  points shapes.Points\n}\n")],
            },
            Package {
                dir: "app",
                kind: SourceRootKind::Workspace,
                name: None,
                edges: &[("left", "left"), ("right", "right")],
                files: &[(
                    "main.baml",
                    "function walk(path: right.Path) -> right.Path {\n  path\n}\n",
                )],
            },
        ],
    );
    fail_on(&pool_differences("dependency diamond", &db, root));
}

/// A package reached only through a package with no files, with no declared
/// name of its own: it is labelled by the edge that reaches it (`inner`), not
/// by the stand-in `user`, which would key its `VxDeep` as the root's own.
#[test]
fn package_reached_only_through_an_empty_package() {
    let (_dir, db, root) = program(
        "reached through empty",
        &[
            Package {
                dir: "core",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[],
                files: &[("core.baml", "class VxDeep {\n  v int\n}\n")],
            },
            Package {
                dir: "empty",
                kind: SourceRootKind::Dependency,
                name: None,
                edges: &[("inner", "core")],
                files: &[],
            },
            Package {
                dir: "app",
                kind: SourceRootKind::Workspace,
                name: None,
                edges: &[("meta", "empty")],
                files: &[(
                    "main.baml",
                    "class VxDeep {\n  root_v int\n}\n\nfunction vx_root(d: VxDeep) -> VxDeep {\n  d\n}\n",
                )],
            },
        ],
    );
    let pool = baml_cli::sdk_pool::symbol_pool(&db, root).expect("a pool");
    let deep: Vec<String> = pool
        .keys()
        .filter(|key| key.name().as_str() == "VxDeep")
        .map(|key| format!("{key:?}"))
        .collect();
    assert_eq!(deep.len(), 2, "both classes are in the pool: {deep:?}");
    assert!(
        deep.iter().any(|key| key.contains("Dep(\"inner\")")),
        "the dependency's class is keyed under `inner`: {deep:?}"
    );
    fail_on(&pool_differences("reached through empty", &db, root));
}

// ── Test projects of other crates ───────────────────────────────────────────

/// A project directory: its `baml_src` when it has one, else the directory.
fn project_src(dir: &Path) -> PathBuf {
    let baml_src = dir.join("baml_src");
    if baml_src.is_dir() {
        baml_src
    } else {
        dir.to_path_buf()
    }
}

fn cli_fixture(name: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let (db, root) = load_workspace(&project_src(&dir));
    compare_with_and_without_tests(&format!("baml_cli/{name}"), db, root);
}

mod cli_fixture {
    use super::cli_fixture;
    fixture_tests!(cli_fixture, NAMES:
        catalog_types,
        hotswap_watch,
        launch_context,
        trace_disabled,
    );
    pub(super) const LISTED: &[&str] = NAMES;
}

/// The list above names exactly the projects under `baml_cli/tests/fixtures`.
#[test]
fn cli_fixture_list_matches_the_directories() {
    let mut on_disk: Vec<String> =
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
            .expect("baml_cli/tests/fixtures exists")
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
    on_disk.sort();
    assert_eq!(on_disk, cli_fixture::LISTED);
}

/// `baml_tests`' project: one program of a few hundred namespaces that
/// exercises most of the language.
#[test]
fn baml_tests_project() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_tests/baml_src");
    let (db, root) = load_workspace(&dir);
    compare_with_and_without_tests("baml_tests", db, root);
}

// ── Shapes the language gained since the first comparison ───────────────────

/// A generic class's static and instance methods with type parameters of
/// their own, callbacks inside generic functions and methods, and generic
/// functions and methods with bounds.
#[test]
fn generic_methods_callbacks_and_bounds() {
    shape(
        "generics_since",
        r#"
interface GsNamed {
  function name(self) -> string throws never
}

class GsTag {
  label string
  implements GsNamed {
    function name(self) -> string throws never { self.label }
  }
}

class GsStack<T> {
  items T[]

  function of<V>(first: T, extra: V) -> GsStack<T> {
    GsStack<T> { items: [first] }
  }

  function map_items<U>(self, f: (T) -> U) -> U[] {
    let out: U[] = [];
    for (let item in self.items) {
      out.push(f(item));
    }
    out
  }

  function named<N extends GsNamed>(self, n: N) -> string {
    n.name()
  }
}

function gs_map<T, U>(xs: T[], f: (T) -> U) -> U[] {
  let out: U[] = [];
  for (let x in xs) {
    out.push(f(x));
  }
  out
}

function gs_fold<T, A>(xs: T[], init: A, step: (A, T) -> A) -> A {
  let acc = init;
  for (let x in xs) {
    acc = step(acc, x);
  }
  acc
}

function gs_name<N extends GsNamed>(n: N) -> string {
  n.name()
}

function gs_names<N extends GsNamed>(ns: N[], f: (N) -> string) -> string[] {
  gs_map(ns, f)
}
"#,
    );
}

/// A workspace function whose body is MIR text (`//baml:trust_me_bro`).
/// Rust-bound declarations (`rust class`, `rust function`) are stdlib-only
/// syntax; `rust_classes_of_the_standard_library` covers them.
#[test]
fn trusted_bodies() {
    shape(
        "trusted",
        r#"
/// Its body is MIR text.
//baml:trust_me_bro
function us_trusted(value: int) -> int throws never {
    `
        bb0: {
            _0 = copy _1;
            return;
        }
    `
}

function us_call() -> int {
  us_trusted(1)
}
"#,
    );
}

/// The standard library's `rust class`es (`baml.spawn.CancelToken`, with
/// trusted method bodies) and `rust function`s are in both pools, equal
/// (`standard_library_alone` compares every symbol).
#[test]
fn rust_classes_of_the_standard_library() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (db, root) = load_workspace(dir.path());
    let oracle = baml_ide::build_symbol_pool(&db, root);
    let from_bcu = baml_cli::sdk_pool::symbol_pool(&db, root).expect("a pool");
    for pool in [&oracle, &from_bcu] {
        let token = pool
            .iter()
            .find(|(key, _)| format!("{key:?}").contains("CancelToken"))
            .map(|(_, symbol)| symbol)
            .expect("baml.spawn.CancelToken is in the pool");
        let Symbol::Class(class) = token else {
            panic!("CancelToken is a class")
        };
        assert!(class.properties.is_empty(), "a rust class has no fields");
        assert!(!class.static_methods.is_empty() && !class.instance_methods.is_empty());
    }
    fail_on(&describe_differences(
        "stdlib rust classes",
        &oracle,
        &from_bcu,
    ));
}
