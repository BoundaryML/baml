//! A package means the same thing whether it is checked from its source or
//! served from its compiled interface.
//!
//! Every case is a library (the package `app`) and a consumer of it. The
//! consumer is checked against the library's source, against its interface,
//! and against its interface with the standard library served from interfaces
//! too, which is what a compile inside a running program sees. The
//! diagnostics and the inferred type of every consumer function must agree
//! across the three, and an accepted consumer must also compile.

mod impls;
mod interfaces;
mod methods;
mod patterns;
mod tags;

use std::{collections::BTreeMap, path::Path, sync::LazyLock};

use baml_base::{Name, SourceRootKind};
use baml_bcu::mir::OptLevel;
use baml_compiler_diagnostics::Severity;
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody},
    contributions::Definition,
};
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_db::{
    ProjectDatabase, SourceRootSpec, collect_diagnostics,
    dynamic::{DynamicCompileRequest, MountedPackageNode, compile_dynamic_package, language_nodes},
    testing::TestDbExt,
};

static STDLIB: LazyLock<BTreeMap<String, Vec<u8>>> = LazyLock::new(|| {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    baml_db::stdlib_prefix::stdlib_interfaces(&db)
});

static LANGUAGE: LazyLock<Vec<MountedPackageNode>> = LazyLock::new(|| language_nodes(1));

const ROOT: &str = "/mounted-parity";

/// What the checker says about one consumer in one shape: its diagnostics,
/// then the inferred type of each of its functions' bodies.
#[derive(Debug, PartialEq, Eq)]
struct Report {
    diagnostics: Vec<String>,
    errors: Vec<String>,
    bodies: Vec<String>,
}

struct Shapes {
    source: Report,
    mounted: Report,
    runtime: Report,
}

fn report(mut db: ProjectDatabase, consumer: &str) -> Report {
    db.file("main.baml", consumer);
    let mut diagnostics = Vec::new();
    let mut errors = Vec::new();
    for diagnostic in collect_diagnostics(&db) {
        let span = diagnostic.annotations.first().map(|a| a.span.range);
        diagnostics.push(format!(
            "{:?} [{}] {} @ {span:?}",
            diagnostic.severity,
            diagnostic.code(),
            diagnostic.message
        ));
        if diagnostic.severity == Severity::Error {
            errors.push(diagnostic.code().to_string());
        }
    }
    let workspace = db.workspace_root().expect("a workspace root");
    let items = baml_compiler2_hir::package::package_items(&db, workspace);
    let names = consumer
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("function "))
        .filter_map(|line| line.split(['(', '<']).next());
    let mut bodies = Vec::new();
    for name in names {
        if let Some(Definition::Function(function)) = items.lookup_value(&[], &Name::new(name))
            && let FunctionBody::Expr(body) =
                baml_compiler2_hir::body::function_body(&db, function).as_ref()
            && let Some(root) = body.root_expr
        {
            let inference =
                baml_compiler2_hir_ty::infer::infer_body(&db, BodyOwnerId::Function(function));
            bodies.push(format!("{name}: {:?}", inference.type_of_expr.get(&root)));
        }
    }
    Report {
        diagnostics,
        errors,
        bodies,
    }
}

fn shapes(library: &str, consumer: &str) -> Shapes {
    let mut source = ProjectDatabase::new();
    source.workspace(Path::new(ROOT));
    let app = source.dependency("app");
    source.file("<builtin>/app/lib.baml", library);
    let library_errors: Vec<_> = collect_diagnostics(&source)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.message)
        .collect();
    assert!(
        library_errors.is_empty(),
        "the library itself does not compile: {library_errors:#?}\n{library}"
    );
    let interface = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&source, app),
    )
    .expect("an interface serializes");

    let mut mounted = ProjectDatabase::new();
    mounted.workspace(Path::new(ROOT));
    mounted.mount("app", interface.clone());

    let mut runtime = ProjectDatabase::new();
    runtime.ensure_precompiled_stdlib(&STDLIB);
    runtime
        .add_source_root(SourceRootSpec::new(ROOT, SourceRootKind::Workspace))
        .expect("a workspace root");
    runtime.mount("app", interface);

    Shapes {
        source: report(source, consumer),
        mounted: report(mounted, consumer),
        runtime: report(runtime, consumer),
    }
}

/// Compiles the library and then the consumer the way a running program does,
/// down to linked MIR.
fn compile(library: &str, consumer: &str) -> Result<(), String> {
    let package = |name: &str, text: &str, nodes: Vec<MountedPackageNode>, mounts| {
        compile_dynamic_package(
            &DynamicCompileRequest {
                package_name: name.to_owned(),
                files: vec![("main.baml".to_owned(), text.to_owned())],
                nodes,
                direct_mounts: mounts,
            },
            OptLevel::One,
        )
        .map_err(|errors| format!("`{name}` does not compile: {errors:#?}"))
    };
    let mut nodes = LANGUAGE.clone();
    let app = package("app", library, nodes.clone(), Vec::new())?;
    let id = 1 + nodes.len() as u64;
    nodes.push(MountedPackageNode {
        id,
        name: "app".to_owned(),
        lang_name: None,
        interface_bytes: app.surface_bytes,
        edges: Vec::new(),
    });
    package("consumer", consumer, nodes, vec![("app".to_owned(), id)]).map(|_| ())
}

fn assert_same(library: &str, consumer: &str) -> Shapes {
    let shapes = shapes(library, consumer);
    let context = format!("library:\n{library}\nconsumer:\n{consumer}");
    assert_eq!(
        shapes.source, shapes.mounted,
        "source (left) and mounted (right) differ\n{context}"
    );
    assert_eq!(
        shapes.source, shapes.runtime,
        "source (left) and runtime compile (right) differ\n{context}"
    );
    shapes
}

/// `consumer` is accepted in every shape, and compiles.
#[track_caller]
fn accepts(library: &str, consumer: &str) {
    let shapes = assert_same(library, consumer);
    assert!(
        shapes.source.errors.is_empty(),
        "{:#?}\n{consumer}",
        shapes.source.diagnostics
    );
    if let Err(error) = compile(library, consumer) {
        panic!("{error}\nlibrary:\n{library}\nconsumer:\n{consumer}");
    }
}

/// `consumer` is rejected with exactly the error codes `codes`, in order and
/// with the same words and spans in every shape.
#[track_caller]
fn rejects(library: &str, consumer: &str, codes: &[&str]) {
    let shapes = assert_same(library, consumer);
    assert_eq!(
        shapes.source.errors, codes,
        "{:#?}\n{consumer}",
        shapes.source.diagnostics
    );
}

#[test]
fn an_impl_decides_an_inferred_type() {
    let library = r#"
interface Source<T> { function next(self) -> T throws never }
class Counter {
    start: int
    implements Source<int> { function next(self) -> int throws never { self.start + 1 } }
}
function first<T, S extends Source<T>>(source: S) -> T throws never { source.next() }
"#;
    accepts(
        library,
        "function main() -> int throws never { let n = app.first(app.Counter { start: 41 }); n + 1 }",
    );
    accepts(
        library,
        "function main() -> int throws never { let xs = []; let n = xs.iter().count(); xs.push(1); n }",
    );
    rejects(
        library,
        "function main() -> int throws never { let n = app.first(3); 1 }",
        &["E0001"],
    );
}

/// Reads `lib.baml` and `main.baml` from `$PARITY_DIR` and prints every shape:
/// `PARITY_DIR=dir cargo test -p baml_db --test mounted_parity -- --ignored --nocapture probe`.
#[test]
#[ignore = "a tool: it reads its case from $PARITY_DIR"]
#[expect(clippy::print_stdout)]
fn probe() {
    let dir = std::env::var_os("PARITY_DIR").expect("PARITY_DIR names a directory");
    let read = |name: &str| {
        std::fs::read_to_string(Path::new(&dir).join(name)).expect("the case has both files")
    };
    let (library, consumer) = (read("lib.baml"), read("main.baml"));
    let shapes = shapes(&library, &consumer);
    println!("source: {:#?}", shapes.source);
    println!("mounted same: {}", shapes.source == shapes.mounted);
    if shapes.source != shapes.mounted {
        println!("mounted: {:#?}", shapes.mounted);
    }
    println!("runtime same: {}", shapes.source == shapes.runtime);
    if shapes.source != shapes.runtime && shapes.mounted != shapes.runtime {
        println!("runtime: {:#?}", shapes.runtime);
    }
    match compile(&library, &consumer) {
        Ok(()) => println!("compiles"),
        Err(error) => println!("compile: {error}"),
    }
}
