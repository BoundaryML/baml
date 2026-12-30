//! A package's `.bmeta` and `.bcu` are a function of the package alone.
//!
//! A shared build cache serves one stored `.bmeta` and `.bcu` to every build
//! with the same key, so anything that reaches those bytes without being in
//! the key makes two honest builds disagree. Each test here varies one thing a
//! key does not hold (where a root lives on disk, the order a loader hands the
//! compiler its files, its dependency edges or its roots) and asserts the
//! bytes of both artifacts stay the same.
//!
//! Rust tests, because the subject is how a `ProjectDatabase` was populated,
//! which BAML source cannot observe.

use std::path::Path;

use baml_base::{Dependency, Name};
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_compiler2_mir::{OptLevel, lower_package};
use baml_db::{ProjectDatabase, SourceRootKind, SourceRootSpec};
use baml_tests::engine::TestDbExt;

/// The package under test: two files in two directories, a `test` block, an
/// impl in each file, and types and calls that cross both of its dependency
/// edges.
const LIB_FILES: [(&str, &str); 2] = [
    (
        "model.baml",
        r#"
class Drawing {
    name: string,
    outline: shapes.Circle | shapes.Rect | labels.Label | int,
}

enum Mode {
    Draft
    Final
}

type Anything = labels.Label | shapes.Rect | shapes.Circle | string

interface Named {
    function title(self) -> string throws never
}

implement Named for Mode {
    function title(self) -> string throws never { "mode" }
}
"#,
    ),
    (
        "_nested/logic.baml",
        r#"
function describe(d: Drawing) -> string throws never {
    labels.shout(d.name)
}

function area(c: shapes.Circle) -> int throws never {
    shapes.square(c.radius) * 3
}

function pick(a: Anything, mode: Mode) -> Anything throws never {
    match (mode) {
        Mode.Draft => a,
        Mode.Final => "final",
    }
}

implement Named for Drawing {
    function title(self) -> string throws never { self.name }
}

// No `throws` clause: the set is inferred, and it names a package of each
// dependency that this package has no edge to.
function measure_and_label(c: shapes.Circle) -> string {
    let size = shapes.measure(c);
    labels.parse("label").text
}

test "area_of_unit_circle" {
    assert.equal(area(shapes.Circle { radius: 1 }), 3)
}
"#,
    ),
];

const SHAPES: &str = r#"
class Circle {
    radius: int,
}

class Rect {
    width: int,
    height: int,
}

function square(n: int) -> int throws never {
    n * n
}

function measure(c: Circle) -> int throws geom.OutOfRange {
    if (c.radius < 0) {
        throw geom.OutOfRange { limit: 0 }
    }
    c.radius
}
"#;

/// A dependency of `shapes` alone.
const GEOM: &str = r#"
class OutOfRange {
    limit: int,
}
"#;

/// A dependency of `labels` alone.
const CODES: &str = r#"
class Invalid {
    reason: string,
}
"#;

const LABELS: &str = r#"
class Label {
    text: string,
}

function shout(s: string) -> string throws never {
    s + "!"
}

function parse(s: string) -> Label throws codes.Invalid {
    if (s == "") {
        throw codes.Invalid { reason: "empty" }
    }
    Label { text: s }
}
"#;

/// How a loader populated the database. None of it is part of the package.
#[derive(Clone, Copy)]
struct Load {
    /// Where the package's root is on disk.
    lib_root: &'static str,
    /// Where its dependencies' roots are.
    deps_at: &'static str,
    /// The package's files are added last file first.
    files_reversed: bool,
    /// The package's dependency edges are declared last edge first.
    edges_reversed: bool,
    /// The dependencies' roots are created after the package's, last first.
    roots_reversed: bool,
}

const BASELINE: Load = Load {
    lib_root: "/home/alice/deps/lib",
    deps_at: "/home/alice/deps",
    files_reversed: false,
    edges_reversed: false,
    roots_reversed: false,
};

/// The package's two artifacts, as the bytes a cache would store.
struct Artifacts {
    bmeta: Vec<u8>,
    bmeta_text: String,
    bcu: Vec<u8>,
    bcu_text: String,
    /// Every field of the two, for a difference the text does not show.
    bmeta_fields: String,
    bcu_fields: String,
}

fn dependency_root(db: &mut ProjectDatabase, path: &str, name: &str) -> baml_base::SourceRoot {
    db.add_source_root(SourceRootSpec::new(path, SourceRootKind::Dependency).named(Name::new(name)))
        .unwrap_or_else(|e| panic!("a dependency root at {path}: {e:?}"))
}

fn artifacts(load: Load, opt: OptLevel) -> Artifacts {
    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(Path::new("/app"));
    let shapes_path = format!("{}/shapes", load.deps_at);
    let labels_path = format!("{}/labels", load.deps_at);
    let geom_path = format!("{}/geom", load.deps_at);
    let codes_path = format!("{}/codes", load.deps_at);

    let (lib, shapes, labels, geom, codes) = if load.roots_reversed {
        let lib = dependency_root(&mut db, load.lib_root, "lib");
        let labels = dependency_root(&mut db, &labels_path, "labels");
        let shapes = dependency_root(&mut db, &shapes_path, "shapes");
        let codes = dependency_root(&mut db, &codes_path, "codes");
        let geom = dependency_root(&mut db, &geom_path, "geom");
        (lib, shapes, labels, geom, codes)
    } else {
        let geom = dependency_root(&mut db, &geom_path, "geom");
        let codes = dependency_root(&mut db, &codes_path, "codes");
        let shapes = dependency_root(&mut db, &shapes_path, "shapes");
        let labels = dependency_root(&mut db, &labels_path, "labels");
        let lib = dependency_root(&mut db, load.lib_root, "lib");
        (lib, shapes, labels, geom, codes)
    };
    for (from, name, root) in [(shapes, "geom", geom), (labels, "codes", codes)] {
        db.add_dependency(
            from,
            Dependency {
                name: Name::new(name),
                root,
            },
        )
        .unwrap_or_else(|e| panic!("a dependency's own edge to {name}: {e:?}"));
    }

    let mut edges = vec![("shapes", shapes), ("labels", labels)];
    if load.edges_reversed {
        edges.reverse();
    }
    for (name, root) in edges {
        db.add_dependency(
            lib,
            Dependency {
                name: Name::new(name),
                root,
            },
        )
        .unwrap_or_else(|e| panic!("lib depends on {name}: {e:?}"));
    }
    db.add_dependency(
        workspace,
        Dependency {
            name: Name::new("lib"),
            root: lib,
        },
    )
    .expect("the workspace depends on lib");

    let mut files = LIB_FILES.to_vec();
    if load.files_reversed {
        files.reverse();
    }
    let add_dependency_sources = |db: &mut ProjectDatabase| {
        db.add_or_update_file_in(shapes, &Path::new(&shapes_path).join("shapes.baml"), SHAPES)
            .unwrap();
        db.add_or_update_file_in(labels, &Path::new(&labels_path).join("labels.baml"), LABELS)
            .unwrap();
        db.add_or_update_file_in(geom, &Path::new(&geom_path).join("geom.baml"), GEOM)
            .unwrap();
        db.add_or_update_file_in(codes, &Path::new(&codes_path).join("codes.baml"), CODES)
            .unwrap();
    };
    // Reversed roots also hand the package its files before its dependencies'.
    if !load.roots_reversed {
        add_dependency_sources(&mut db);
    }
    for (path, text) in files {
        db.add_or_update_file_in(lib, &Path::new(load.lib_root).join(path), text)
            .unwrap();
    }
    if load.roots_reversed {
        add_dependency_sources(&mut db);
    }

    let meta = export_interface(&db, lib);
    let module = lower_package(&db, lib, opt)
        .as_ref()
        .unwrap_or_else(|e| panic!("lib lowers: {e:?}"));
    Artifacts {
        bmeta: meta.encode_artifact().expect("encode the .bmeta"),
        bmeta_text: meta.format_text(),
        bcu: module.encode_artifact().expect("encode the .bcu"),
        bcu_text: baml_bcu::module_text::format_bcu_module(module),
        bmeta_fields: format!("{meta:#?}"),
        bcu_fields: format!("{module:#?}"),
    }
}

/// The first line two artifacts disagree on, for a failure a person can read:
/// in their text when it shows the difference, and in their fields when it
/// does not.
fn first_difference(text: (&str, &str), fields: (&str, &str)) -> String {
    first_differing_line(text.0, text.1)
        .or_else(|| first_differing_line(fields.0, fields.1))
        .unwrap_or_else(|| "the bytes differ and no rendering shows where".to_owned())
}

fn first_differing_line(expected: &str, found: &str) -> Option<String> {
    let mut found_lines = found.lines();
    for (number, expected_line) in expected.lines().enumerate() {
        let found_line = found_lines.next().unwrap_or("<no line>");
        if expected_line != found_line {
            return Some(format!(
                "line {}:\n  baseline: {expected_line}\n  varied:   {found_line}",
                number + 1
            ));
        }
    }
    found_lines
        .next()
        .map(|extra| format!("the varied rendering goes on: {extra}"))
}

/// Asserts that `varied` builds the artifacts the baseline does, unoptimized
/// and with the inlining that reads its dependencies' code.
fn assert_same_artifacts(what: &str, varied: Load) {
    let mut failures = Vec::new();
    for opt in [OptLevel::Zero, OptLevel::Two] {
        let baseline = artifacts(BASELINE, opt);
        let varied = artifacts(varied, opt);
        if baseline.bmeta != varied.bmeta {
            failures.push(format!(
                "at {opt:?} the .bmeta depends on {what}; {}",
                first_difference(
                    (&baseline.bmeta_text, &varied.bmeta_text),
                    (&baseline.bmeta_fields, &varied.bmeta_fields)
                )
            ));
        }
        if baseline.bcu != varied.bcu {
            failures.push(format!(
                "at {opt:?} the .bcu depends on {what}; {}",
                first_difference(
                    (&baseline.bcu_text, &varied.bcu_text),
                    (&baseline.bcu_fields, &varied.bcu_fields)
                )
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Two fresh databases loaded the same way agree. Every other test here
/// compares against this one's load, so it is also their control.
#[test]
fn the_same_load_builds_the_same_artifacts() {
    assert_same_artifacts("nothing: the two loads are the same", BASELINE);
}

/// The stdlib's interfaces too, whose rows use every shape an export has.
#[test]
fn stdlib_interfaces_are_the_same_in_every_database() {
    let interfaces = || {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/app"));
        baml_base::LangPackage::ALL.map(|package| {
            let root = baml_compiler2_hir::package::lang_roots(&db)
                .get(package)
                .unwrap_or_else(|| panic!("{} is installed", package.manifest_name()));
            borsh::to_vec(&export_interface(&db, root)).expect("encode the interface")
        })
    };
    assert!(interfaces() == interfaces());
}

#[test]
fn artifacts_do_not_depend_on_where_the_package_root_is() {
    assert_same_artifacts(
        "where the package's root is on disk",
        Load {
            lib_root: "/opt/build/checkout/lib",
            ..BASELINE
        },
    );
}

#[test]
fn artifacts_do_not_depend_on_where_dependency_roots_are() {
    assert_same_artifacts(
        "where its dependencies' roots are on disk",
        Load {
            deps_at: "/var/cache/registry",
            ..BASELINE
        },
    );
}

#[test]
fn artifacts_do_not_depend_on_the_order_files_are_added() {
    assert_same_artifacts(
        "the order its files are added in",
        Load {
            files_reversed: true,
            ..BASELINE
        },
    );
}

#[test]
fn artifacts_do_not_depend_on_the_order_dependency_edges_are_declared() {
    assert_same_artifacts(
        "the order its dependency edges are declared in",
        Load {
            edges_reversed: true,
            ..BASELINE
        },
    );
}

#[test]
fn artifacts_do_not_depend_on_the_order_roots_are_created() {
    assert_same_artifacts(
        "the order the database's roots are created in",
        Load {
            roots_reversed: true,
            ..BASELINE
        },
    );
}
