#![allow(clippy::disallowed_methods)]

use std::{path::Path, sync::Arc};

use baml_compiler2_emit::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase};
use baml_tests::engine::TestDbExt;
use bex_engine::{BexEngine, FunctionCallContextBuilder};
use divan::{Bencher, black_box};
use sys_native::{CallId, SysOpsExt};

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("Skipping runtime_benchmark in debug/test profile.");
        return;
    }
    if std::env::var_os("DIVAN_MAX_TIME").is_none() {
        unsafe { std::env::set_var("DIVAN_MAX_TIME", "2") };
    }

    divan::main();
}

fn compile_source(source: &str) -> (ProjectDatabase, BexEngine) {
    let mut db = ProjectDatabase::new();
    let package = db.workspace(Path::new("."));
    db.file("bench.baml", source);
    let bytecode = CheckedWorld::collect(&db, package)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("benchmark compilation failed");
    let engine = BexEngine::new(bytecode, Arc::new(sys_native::SysOps::native()), vec![])
        .expect("benchmark engine creation failed");
    (db, engine)
}

fn bench_vm_main(bencher: Bencher, source: &str) {
    let (_db, engine) = compile_source(source);
    let engine = Arc::new(engine);
    let rt = tokio::runtime::Runtime::new().expect("failed to build tokio runtime");
    bencher.bench(|| {
        black_box(
            rt.block_on(engine.call_function(
                "main",
                vec![],
                FunctionCallContextBuilder::new(CallId::next()).build(),
                true,
            ))
            .expect("benchmark execution failed"),
        )
    });
}

include!(concat!(env!("OUT_DIR"), "/speedtest_benches.rs"));
