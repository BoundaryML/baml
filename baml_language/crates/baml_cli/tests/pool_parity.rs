//! The symbol pool built from the BCU files (`baml_cli::sdk_pool`) equals the
//! one built from the compiler database (`baml_ide::build_symbol_pool`, kept
//! as the oracle): for every `sdk_tests` fixture, with its tests and without
//! them (as `baml generate` builds it), for the C# generator's own fixtures,
//! for the standard library alone, and for a program with dependency
//! packages.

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

/// Each fixture as `sdk_tests` builds it: tests included.
#[test]
fn every_fixture_with_tests() {
    let mut differences = String::new();
    for fixture in fixture_names() {
        let (db, root) = load_workspace(&fixtures_root().join(&fixture).join("baml_src"));
        differences.push_str(&pool_differences(&fixture, &db, root));
    }
    fail_on(&differences);
}

/// Each fixture as `baml generate` builds it: tests excluded.
#[test]
fn every_fixture_without_tests() {
    let mut differences = String::new();
    for fixture in fixture_names() {
        let (mut db, root) = load_workspace(&fixtures_root().join(&fixture).join("baml_src"));
        db.exclude_tests(root);
        differences.push_str(&pool_differences(
            &format!("{fixture} (no tests)"),
            &db,
            root,
        ));
    }
    fail_on(&differences);
}

/// The C# generator's own fixtures (`sdk_tests/crates/csharp/<fixture>/`),
/// which the `sdk_tests` driver generates from too.
#[test]
fn every_csharp_fixture() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk_tests/crates/csharp");
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(&crate_dir)
        .expect("sdk_tests/crates/csharp exists")
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("baml_src"))
        .filter(|baml_src| baml_src.is_dir())
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty(), "no C# fixtures found");
    let mut differences = String::new();
    for baml_src in fixtures {
        let label = format!("csharp/{}", baml_src.parent().unwrap().display());
        let (db, root) = load_workspace(&baml_src);
        differences.push_str(&pool_differences(&label, &db, root));
    }
    fail_on(&differences);
}

/// An empty project: the pool is the standard library's alone.
#[test]
fn standard_library_alone() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let (db, root) = load_workspace(dir.path());
    fail_on(&pool_differences("stdlib", &db, root));
}

/// Dependencies are keyed under their labels: a named package under its own
/// name (not the edge name it is reached by), an unnamed one under the edge
/// name, and a transitive one through its dependent.
#[test]
fn dependency_packages() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(&path).expect("a package directory");
        std::fs::canonicalize(path).expect("a canonical path")
    };
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();

    let core_dir = path("core");
    let core = db
        .add_source_root(SourceRootSpec::new(
            core_dir.clone(),
            SourceRootKind::Dependency,
        ))
        .expect("the core root");
    db.add_or_update_file_in(
        core,
        &core_dir.join("core.baml"),
        "/// A tag.\nclass Tag {\n  label string @json.rename(\"Label\")\n}\n\nenum Level {\n  Low\n  High\n}\n\ntype Tags = Tag[]\n",
    );

    let lib_dir = path("lib");
    let lib = db
        .add_source_root(
            SourceRootSpec::new(lib_dir.clone(), SourceRootKind::Dependency)
                .named(Name::new("library"))
                .depending_on(vec![Dependency {
                    name: Name::new("core"),
                    root: core,
                }]),
        )
        .expect("the lib root");
    db.add_or_update_file_in(
        lib,
        &lib_dir.join("ns_shapes/lib.baml"),
        "class Holder {\n  tags core.Tags\n  level core.Level?\n  function make(label: string = \"x\") -> Holder {\n    Holder { tags: [core.Tag { label: label }], level: null }\n  }\n}\n\nfunction wrap(tag: core.Tag, level: core.Level = core.Level.Low) -> Holder {\n  Holder { tags: [tag], level: level }\n}\n",
    );

    let app_dir = path("app");
    let app = db
        .add_source_root(
            SourceRootSpec::new(app_dir.clone(), SourceRootKind::Workspace).depending_on(vec![
                Dependency {
                    name: Name::new("mylib"),
                    root: lib,
                },
            ]),
        )
        .expect("the app root");
    db.add_or_update_file_in(
        app,
        &app_dir.join("main.baml"),
        "function run(holder: mylib.shapes.Holder) -> mylib.shapes.Holder {\n  holder\n}\n",
    );
    assert_no_errors(&db, "dependency program");
    fail_on(&pool_differences("dependencies", &db, app));
}
