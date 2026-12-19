use std::{fs, path::Path};

use sdk_test_harness_runner::fixtures;

use crate::{CodegenCtx, Overlay, load_fixture, write_codegen_output};

const TEST_SH_TEMPLATE: &str = include_str!("templates/cpp_test.sh");

pub fn run_all(ctx: &CodegenCtx) {
    let fixtures = fixtures::checked_shared(&ctx.fixtures_root);
    for fixture in fixtures {
        codegen_fixture(&ctx.fixtures_root, fixture, &ctx.crate_dir);
    }
}

fn codegen_fixture(fixtures_root: &Path, fixture: &str, crate_dir: &Path) {
    let loaded = load_fixture(fixtures_root, fixture);
    let fixture_root = crate_dir.join(fixture);
    let generated = fixture_root.join("generated");
    let baml_sdk = generated.join("baml_sdk");
    fs::create_dir_all(&baml_sdk).unwrap();

    let pool = loaded.pool;
    let user_baml_paths: Vec<sdkgen_cpp::UserBamlFile> = loaded
        .user_baml_files
        .into_iter()
        .map(|(rel, _)| rel)
        .collect();
    let baml_bytecode = loaded.baml_bytecode;
    let output = sdkgen_cpp::to_source_code_with_bytecode(&pool, &user_baml_paths, &baml_bytecode);
    write_codegen_output(&baml_sdk, output, fixture);

    let mut overlay = Overlay::new(&fixture_root);
    overlay.link_tree(&fixture_root.join("customizable"), "");
    overlay.file("test.sh", TEST_SH_TEMPLATE);
    overlay.install();
}
