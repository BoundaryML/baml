use std::sync::LazyLock;

use baml_db::{CheckedWorld, ProjectDatabase, stdlib_prefix::decode_artifact, testing};
pub use baml_db::{
    stdlib_prefix::{OptLevel, StdlibPrefix},
    testing::{assert_no_diagnostic_errors, assert_no_user_diagnostic_errors, check_user_files},
};
use bex_vm_types::Program;

#[path = "../build_stdlib_prefix_config.rs"]
mod config;

static PREFIX_ZERO: LazyLock<StdlibPrefix> = LazyLock::new(|| {
    decode_prefix(
        OptLevel::Zero,
        0,
        include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_prefix_0.borsh")),
    )
});
static PREFIX_ONE: LazyLock<StdlibPrefix> = LazyLock::new(|| {
    decode_prefix(
        OptLevel::One,
        1,
        include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_prefix_1.borsh")),
    )
});
static PREFIX_TWO: LazyLock<StdlibPrefix> = LazyLock::new(|| {
    decode_prefix(
        OptLevel::Two,
        2,
        include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_prefix_2.borsh")),
    )
});

fn decode_prefix(opt: OptLevel, raw: u8, artifact: &[u8]) -> StdlibPrefix {
    let mut prefixes = decode_artifact(&config::artifact_key(raw), artifact);
    assert_eq!(prefixes.len(), 1, "expected one stdlib prefix per artifact");
    prefixes
        .remove(&opt)
        .unwrap_or_else(|| panic!("the embedded stdlib prefix carries no slice for {opt:?}"))
}

pub fn prefix(opt: OptLevel) -> &'static StdlibPrefix {
    match opt {
        OptLevel::Zero => &PREFIX_ZERO,
        OptLevel::One => &PREFIX_ONE,
        OptLevel::Two => &PREFIX_TWO,
    }
}

pub fn setup_test_db(source: &str) -> ProjectDatabase {
    testing::setup_test_db_with_prefix(prefix(OptLevel::One), source)
}

pub fn setup_multi_file_db(files: &[(&str, &str)]) -> ProjectDatabase {
    testing::setup_multi_file_db_with_prefix(prefix(OptLevel::One), files)
}

pub fn compile_source(source: &str) -> Program {
    compile_source_with_opt(source, OptLevel::One)
}

pub fn compile_source_with_opt(source: &str, opt: OptLevel) -> Program {
    testing::compile_source_with_prefix(prefix(opt), source, opt)
}

pub fn compile_linked(source: &str, opt: OptLevel) -> Program {
    let db = setup_test_db(source);
    let root = db.workspace_root().expect("the test source has a package");
    CheckedWorld::collect(&db, root)
        .expect("test source should type-check")
        .compile(opt)
        .expect("test source should compile")
}

pub fn compile_multi_file(files: &[(&str, &str)]) -> Program {
    testing::compile_multi_file_with_prefix(prefix(OptLevel::One), files, OptLevel::One)
}
