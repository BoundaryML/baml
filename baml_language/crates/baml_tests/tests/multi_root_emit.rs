use std::sync::Arc;

use baml_base::SourceRoot;
use baml_compiler_diagnostics::Severity;
use baml_compiler2_hir::package::world_roots;
use baml_compiler2_hir_ty::render::Viewpoint;
use baml_db::{
    CheckedWorld, CompileProgramError, OptLevel, ProjectDatabase, SourceRootKind, SourceRootSpec,
};
use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use bex_vm_types::Program;
use sys_native::SysOpsExt;

fn two_workspaces(first: &str, second: &str) -> (ProjectDatabase, SourceRoot, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let mut add = |path: &str, source: &str| {
        let root = db
            .add_source_root(SourceRootSpec::new(path, SourceRootKind::Workspace))
            .expect("a second workspace root is a valid root");
        db.add_or_update_file_in(
            root,
            std::path::Path::new(&format!("{path}/main.baml")),
            source,
        )
        .unwrap();
        root
    };
    let a = add("/multi-root/a", first);
    let b = add("/multi-root/b", second);
    (db, a, b)
}

fn object_bytes(program: &Program) -> Vec<Vec<u8>> {
    program
        .objects
        .iter()
        .map(|object| borsh::to_vec(object).expect("objects serialize"))
        .collect()
}

fn function_names(program: &Program) -> Vec<String> {
    (0..program.objects.len())
        .filter_map(|index| program.function_name(bex_vm_types::ObjectIndex::from_raw(index)))
        .filter(|name| name.starts_with("user."))
        .collect()
}

async fn run_main(program: Program) -> BexExternalValue {
    let engine = Arc::new(
        BexEngine::new_with_runtime_compiler(
            program,
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
            bex_project::runtime_compiler(),
        )
        .expect("engine constructs"),
    );
    engine
        .call_function(
            "user.main",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("main runs")
}

#[test]
fn each_workspace_root_is_its_own_world() {
    let (db, a, b) = two_workspaces("class Point { x int }\n", "class Point { y string }\n");
    let viewpoint = Viewpoint::canonical(&db);
    assert_eq!(viewpoint.display_package(a), viewpoint.display_package(b));
    assert!(world_roots(&db, a).contains(&a) && !world_roots(&db, a).contains(&b));
    assert!(world_roots(&db, b).contains(&b) && !world_roots(&db, b).contains(&a));
    let stdlib: Vec<SourceRoot> = db
        .source_roots()
        .into_iter()
        .filter(|root| root.kind(&db) == SourceRootKind::Stdlib)
        .collect();
    assert_eq!(world_roots(&db, a)[..stdlib.len()], stdlib[..]);
    assert_eq!(world_roots(&db, a).last(), Some(&a));
}

#[test]
fn same_named_declarations_in_two_roots_emit_as_two_programs() {
    let (db, a, b) = two_workspaces("class Point { x int }\n", "class Point { y string }\n");
    let program_a = CheckedWorld::collect(&db, a)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("root a emits alone");
    let program_b = CheckedWorld::collect(&db, b)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("root b emits alone");
    let points_a = baml_tests::engine::classes_named(&program_a, "Point");
    let points_b = baml_tests::engine::classes_named(&program_b, "Point");
    let [(name_a, tag_a)] = points_a.as_slice() else {
        panic!("program a holds one Point: {points_a:?}");
    };
    let [(name_b, tag_b)] = points_b.as_slice() else {
        panic!("program b holds one Point: {points_b:?}");
    };
    assert_eq!(name_a, name_b, "each is its program's workspace package");
    assert_eq!(tag_a, tag_b);
}

#[tokio::test]
async fn each_program_runs_its_own_root() {
    let (db, a, b) = two_workspaces(
        "function main() -> int throws never { 1 }\nfunction only_a() -> int throws never { 10 }\n",
        "function main() -> int throws never { 2 }\nfunction only_b() -> int throws never { 20 }\n",
    );
    let program_a = CheckedWorld::collect(&db, a)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("root a emits");
    let program_b = CheckedWorld::collect(&db, b)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("root b emits");
    assert_eq!(
        function_names(&program_a),
        vec!["user.main".to_string(), "user.only_a".to_string()]
    );
    assert_eq!(
        function_names(&program_b),
        vec!["user.main".to_string(), "user.only_b".to_string()]
    );
    assert_eq!(run_main(program_a).await, BexExternalValue::Int(1));
    assert_eq!(run_main(program_b).await, BexExternalValue::Int(2));
}

#[test]
fn one_roots_errors_do_not_block_another() {
    let (db, a, b) = two_workspaces(
        "function main() -> int throws never { 1 }\n",
        "function main() -> int throws never { \"not an int\" }\n",
    );
    assert!(db.get_bytecode(a).is_ok(), "root a is clean and builds");
    let Err(CompileProgramError::WorldHasErrors(refused)) = db.get_bytecode(b) else {
        panic!("root b has a type error and must not build");
    };
    assert_eq!(refused.errors().len(), 1);
    let errors: Vec<_> = baml_db::collect_compiler2_diagnostics(&db)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1);
    let file = errors[0]
        .primary_span()
        .expect("the error has a span")
        .file_id;
    assert!(
        b.files(&db).iter().any(|f| f.file_id(&db) == file),
        "the error belongs to root b"
    );
}

#[test]
fn every_world_shares_the_stdlib_prefix() {
    let (db, a, b) = two_workspaces(
        "function main() -> int throws never { 1 }\n",
        "class Other { z bool }\n",
    );
    let stdlib_prefix_len = |program: &Program| -> usize {
        program
            .packages
            .iter()
            .filter(|p| matches!(p.kind, bex_vm_types::types::PackageKind::Language(_)))
            .map(|p| p.objects.end as usize)
            .max()
            .unwrap_or(0)
    };
    let program_a = CheckedWorld::collect(&db, a)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("root a emits");
    let program_b = CheckedWorld::collect(&db, b)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("root b emits");
    let stdlib_objects = stdlib_prefix_len(&program_a);
    assert!(stdlib_objects > 0);
    assert_eq!(stdlib_objects, stdlib_prefix_len(&program_b));
    assert_eq!(
        object_bytes(&program_a)[..stdlib_objects],
        object_bytes(&program_b)[..stdlib_objects],
        "the stdlib is a user-independent prefix of every program"
    );
}
