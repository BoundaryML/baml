use std::path::{Path, PathBuf};

use baml_compiler2_emit::OptLevel;
use baml_db::{CheckedWorld, ProjectDatabase, discover_baml_files};
use baml_tests::engine::TestDbExt;
use divan::{Bencher, black_box};

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("Skipping compiler_benchmark in debug/test profile.");
        return;
    }

    divan::main();
}

type ProjectSources = Vec<(PathBuf, String)>;

fn read_project(root: &Path) -> ProjectSources {
    discover_baml_files(root)
        .into_iter()
        .map(|path| {
            let content = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            (path, content)
        })
        .collect()
}

fn build_db(root: &Path, sources: &ProjectSources) -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    for (path, content) in sources {
        db.file(path, content);
    }
    db
}

fn compile(db: &ProjectDatabase) {
    let package = db
        .workspace_root()
        .unwrap_or_else(|| unreachable!("`build_db` adds one workspace root"));
    let program = CheckedWorld::collect(db, package)
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("benchmark compilation failed");
    black_box(program);
}

fn bench_compile_project(bencher: Bencher, root: &Path) {
    let sources = read_project(root);
    bencher
        .with_inputs(|| build_db(root, &sources))
        .bench_values(|db| compile(&db));
}

#[divan::bench]
fn compile_empty_project(bencher: Bencher) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/empty");
    bench_compile_project(bencher, &root);
}

#[divan::bench(sample_count = 5, sample_size = 1)]
fn compile_baml_tests_project(bencher: Bencher) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    bench_compile_project(bencher, &root);
}
