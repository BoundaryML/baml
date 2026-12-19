use std::path::{Path, PathBuf};

use baml_base::{Dependency, Name};
use baml_compiler2_emit::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase, SourceRootKind, SourceRootSpec, discover_baml_files};
use baml_tests::engine::TestDbExt;
use bex_vm_types::RuntimeCompileRequest;

fn read_project(root: &Path) -> Vec<(PathBuf, String)> {
    discover_baml_files(root)
        .into_iter()
        .map(|path| {
            let content = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            (path, content)
        })
        .collect()
}

fn compile_to_bytes(root: &Path, sources: &[(PathBuf, String)]) -> Vec<u8> {
    let mut db = ProjectDatabase::new();
    let package = db.workspace(root);
    for (path, content) in sources {
        db.file(path, content);
    }
    let program = CheckedWorld::collect(&db, package)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .unwrap_or_else(|e| panic!("compilation of {} failed: {e:?}", root.display()));
    borsh::to_vec(&program).expect("borsh serialization failed")
}

fn assert_deterministic(root: &Path) {
    let sources = read_project(root);
    assert!(
        !sources.is_empty(),
        "no .baml files found under {}",
        root.display()
    );
    let first = compile_to_bytes(root, &sources);
    let second = compile_to_bytes(root, &sources);

    if first != second {
        let diff_at = first
            .iter()
            .zip(second.iter())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| first.len().min(second.len()));
        panic!(
            "emit is nondeterministic for {}: lengths {} vs {}, first difference at byte {} \
             (context: {:02x?} vs {:02x?})",
            root.display(),
            first.len(),
            second.len(),
            diff_at,
            &first[diff_at.saturating_sub(8)..(diff_at + 8).min(first.len())],
            &second[diff_at.saturating_sub(8)..(diff_at + 8).min(second.len())],
        );
    }
}

#[test]
fn empty_project_emit_is_deterministic() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/empty");
    assert_deterministic(&root);
}

fn normalize_package_unit(
    mut unit: baml_linker_types::CompilationUnit,
) -> baml_linker_types::CompilationUnit {
    for object in &mut unit.code {
        let bex_vm_types::Object::Function(function) = object else {
            continue;
        };
        let normalized = baml_base::FileId::new(0);
        function.span.file_id = normalized;
        for entry in &mut function.bytecode.line_table {
            entry.span.file_id = normalized;
        }
        for local in &mut function.debug_locals {
            local.scope_span.file_id = normalized;
        }
    }
    unit
}

#[test]
fn package_compile_prefix_artifact_is_byte_identical_to_full_compile() {
    let source = r#"
class RuntimeValue {
  values string[]
}

function count(value: RuntimeValue) -> int throws never {
  baml.Array.length(value.values)
}
"#;
    let prefix_artifact = bex_project::runtime_compiler()
        .compile(RuntimeCompileRequest {
            files: [("main.baml".to_string(), source.to_string())]
                .into_iter()
                .collect(),
            ..RuntimeCompileRequest::default()
        })
        .expect("compile Package artifact from the embedded stdlib prefix");

    let root = Path::new("<runtime>");
    let mut full_db = ProjectDatabase::new();
    let full_package = full_db.workspace(root);
    full_db.file(root.join("main.baml"), source);
    let full = baml_compiler2_emit::emit_package(&full_db, full_package, OptLevel::One)
        .expect("compile Package artifact from full stdlib sources");

    assert_eq!(
        borsh::to_vec(&normalize_package_unit(prefix_artifact.emitted.unit))
            .expect("serialize normalized prefix unit"),
        borsh::to_vec(&normalize_package_unit(full.unit))
            .expect("serialize normalized full-compile unit"),
        "Package.compile artifact differs from the full-source compile",
    );
}

#[test]
fn a_dependency_emits_identically_wherever_its_root_lives() {
    fn dependency_unit(dependency_root: &str) -> baml_linker_types::CompilationUnit {
        let mut db = ProjectDatabase::new();
        let workspace = db.workspace(Path::new("/app"));
        let dependency = db
            .add_source_root(
                SourceRootSpec::new(dependency_root, SourceRootKind::Dependency)
                    .named(Name::new("lib")),
            )
            .expect("a dependency root at an absolute path");
        db.add_dependency(
            workspace,
            Dependency {
                name: Name::new("lib"),
                root: dependency,
            },
        )
        .expect("the workspace depends on the dependency");
        db.add_or_update_file_in(
            dependency,
            &Path::new(dependency_root).join("lib.baml"),
            "function shout(s: string) -> string throws never { s }\n\
             test \"shout_is_identity\" { assert.equal(shout(\"a\"), \"a\") }\n",
        )
        .unwrap();
        baml_compiler2_emit::emit_package(&db, dependency, OptLevel::Two)
            .expect("the dependency emits on its own")
            .unit
    }
    let here = dependency_unit("/home/alice/deps/lib");
    let there = dependency_unit("/opt/build/checkout/lib");
    let mut names = Vec::new();
    for object in &here.code {
        if let bex_vm_types::Object::Function(function) = object
            && matches!(function.kind, bex_vm_types::FunctionKind::Bytecode)
        {
            assert_eq!(
                function.source_file,
                "lib.baml",
                "`{}` carries its root's location",
                function.name()
            );
            names.push(function.name());
        }
    }
    assert!(
        names.iter().any(|name| name == "$init_test_lib"),
        "the test initializer is named from the root-relative path, found {names:?}"
    );
    assert_eq!(
        borsh::to_vec(&normalize_package_unit(here)).expect("serialize the first unit"),
        borsh::to_vec(&normalize_package_unit(there)).expect("serialize the second unit"),
        "the dependency's unit depends on where its root lives",
    );
}
