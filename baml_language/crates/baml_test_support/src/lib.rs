use std::sync::LazyLock;

use baml_db::{ProjectDatabase, stdlib_prefix::decode_artifact, testing};
pub use baml_db::{
    stdlib_prefix::{OptLevel, StdlibPrefix},
    testing::{assert_no_diagnostic_errors, check_user_files},
};

#[path = "../build_stdlib_prefix_config.rs"]
mod config;

static PREFIX: LazyLock<StdlibPrefix> = LazyLock::new(|| {
    decode_artifact(
        &config::artifact_key(),
        include_bytes!(concat!(env!("OUT_DIR"), "/stdlib_prefix.borsh")),
    )
});

pub fn prefix() -> &'static StdlibPrefix {
    &PREFIX
}

pub fn setup_test_db(source: &str) -> ProjectDatabase {
    testing::setup_test_db_with_prefix(prefix(), source)
}

pub fn setup_multi_file_db(files: &[(&str, &str)]) -> ProjectDatabase {
    testing::setup_multi_file_db_with_prefix(prefix(), files)
}
