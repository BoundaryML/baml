use std::{path::Path, sync::Arc};

use baml_db::{CheckedWorld, OptLevel, ProjectDatabase};
use baml_tests::engine::TestDbExt;
use bex_engine::{BexEngine, BexExternalValue, EngineError, FunctionCallContextBuilder};
use bex_vm_types::Program;
use sys_native::SysOpsExt;

fn engine(program: Program) -> Result<Arc<BexEngine>, EngineError> {
    BexEngine::new_with_runtime_compiler(
        program,
        Arc::new(sys_native::SysOps::native()),
        Vec::new(),
        bex_project::runtime_compiler(),
    )
    .map(Arc::new)
}

async fn call(engine: &Arc<BexEngine>, name: &str) -> BexExternalValue {
    engine
        .call_function(
            name,
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .unwrap_or_else(|error| panic!("`{name}` fails: {error}"))
}

fn init_failure(program: Program) -> String {
    match engine(program) {
        Ok(_) => panic!("the engine was created, but `$init` should have failed"),
        Err(EngineError::InitFailed(message)) => message,
        Err(other) => panic!("expected an `$init` failure, got {other:?}"),
    }
}

#[test]
fn an_uncaught_initializer_throw_names_the_global_and_the_value() {
    let program = baml_tests::engine::compile_source_with_opt(
        r#"
function load() -> int throws string {
    throw "config is missing"
}

const CONFIG = load();

function main() -> int {
    CONFIG
}
"#,
        OptLevel::One,
    );
    let message = init_failure(program);
    assert!(
        message.contains("while initializing global `user.CONFIG`"),
        "{message}"
    );
    assert!(
        message.contains(r#"uncaught throw: "config is missing""#),
        "{message}"
    );
    assert!(message.contains("in user.load"), "{message}");
}

#[test]
fn an_uncaught_initializer_throw_names_a_namespaced_global_in_full() {
    let mut db = ProjectDatabase::new();
    let root = db.workspace(Path::new("/globals/namespaced"));
    db.file(
        "/globals/namespaced/config/config.baml",
        r#"function load() -> int throws string {
    throw "config is missing"
}

const CONFIG = load();
"#,
    );
    db.file(
        "/globals/namespaced/main.baml",
        "function main() -> int {\n    root.config.CONFIG\n}\n",
    );
    let program = CheckedWorld::collect(&db, root)
        .expect("the world checks")
        .compile(OptLevel::One)
        .expect("the package compiles");
    let message = init_failure(program);
    assert!(
        message.contains("while initializing global `user.config.CONFIG`"),
        "{message}"
    );
}

#[test]
fn a_read_before_initialization_through_a_virtual_call_is_reported() {
    let program = baml_tests::engine::compile_source_with_opt(
        r#"
interface Source {
    function value(self) -> int throws never
}

class ReadsLate {
    implements Source {
        function value(self) -> int throws never {
            LATE
        }
    }
}

function read(source: Source) -> int {
    source.value()
}

const EARLY: int = read(ReadsLate {});
const LATE = 41;

function main() -> int {
    EARLY
}
"#,
        OptLevel::One,
    );
    let message = init_failure(program);
    assert!(
        message.contains("global `user.LATE` was read before its initializer ran"),
        "{message}"
    );
    assert!(
        message.contains("while initializing global `user.EARLY`"),
        "{message}"
    );
}

#[test]
fn reading_a_global_through_reflection_before_its_initializer_ran_is_reported() {
    let program = baml_tests::engine::compile_source_with_opt(
        r#"
const EARLY: int = reflect.Package.current().get_global<int>("LATE");
const LATE = 41;

function main() -> int {
    EARLY
}
"#,
        OptLevel::One,
    );
    let message = init_failure(program);
    assert!(
        message.contains("global `user.LATE` was read before its initializer ran"),
        "{message}"
    );
    assert!(
        message.contains("while initializing global `user.EARLY`"),
        "{message}"
    );
}

#[tokio::test]
async fn globals_during_init_leave_out_uninitialized_globals() {
    let program = baml_tests::engine::compile_source_with_opt(
        r#"
const SEEN_EARLY = reflect.Package.current().globals().has("root.LATE");
const LATE = 41;

function main() -> bool {
    SEEN_EARLY
}
"#,
        OptLevel::One,
    );
    let engine = engine(program).expect("`$init` runs");
    assert_eq!(
        call(&engine, "user.main").await,
        BexExternalValue::Bool(false)
    );
}

#[tokio::test]
async fn an_initializer_survives_allocation_pressure() {
    let program = baml_tests::engine::compile_source_with_opt(
        r#"
function build(count: int) -> float[] {
    let values: float[] = [];
    for (let i = 0; i < count; i += 1) {
        values.push(i * 1.5);
    }
    values
}

const BIG = build(700000);

function main() -> int {
    BIG.length()
}
"#,
        OptLevel::One,
    );
    let engine = engine(program).expect("`$init` survives an early yield");
    assert_eq!(
        call(&engine, "user.main").await,
        BexExternalValue::Int(700000)
    );
}

#[tokio::test]
async fn independent_globals_initialize_in_source_order_regardless_of_load_order() {
    let mut db = ProjectDatabase::new();
    let root = db.workspace(Path::new("/globals/order"));
    db.file(
        "/globals/order/b.baml",
        "const B1 = record(\"b1\");\nconst B2 = record(\"b2\");\n",
    );
    db.file(
        "/globals/order/a.baml",
        r#"const LOG: string[] = [];

function record(name: string) -> string {
    LOG.push(name);
    name
}

const A1 = record("a1");

function main() -> string {
    LOG.join(",")
}
"#,
    );
    let program = CheckedWorld::collect(&db, root)
        .expect("the world checks")
        .compile(OptLevel::One)
        .expect("the package compiles");
    let engine = engine(program).expect("`$init` runs");
    assert_eq!(
        call(&engine, "user.main").await,
        BexExternalValue::String("a1,b1,b2".into())
    );
}

#[tokio::test]
async fn a_dependency_packages_globals_are_read_through_its_name() {
    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(Path::new("/globals/deps"));
    db.dependency("lib");
    db.file(
        "<builtin>/lib/main.baml",
        r#"const BASE = 40;

function base() -> int {
    BASE
}
"#,
    );
    db.file(
        "/globals/deps/main.baml",
        r#"const DERIVED = lib.BASE + 2;

function main() -> int {
    DERIVED + lib.base() - lib.BASE
}
"#,
    );
    let program = CheckedWorld::collect(&db, workspace)
        .expect("the world checks")
        .compile(OptLevel::One)
        .expect("the world compiles");
    let engine = engine(program).expect("both packages' `$init`s run");
    assert_eq!(call(&engine, "user.main").await, BexExternalValue::Int(42));
}
