use std::{fs, path::Path};

use sdk_test_harness_runner::fixtures;
use sdkgen_java::NamingConvention;

use crate::{CodegenCtx, Overlay, load_fixture, write_codegen_output};

const BUILD_GRADLE_KTS: &str = include_str!("templates/build.gradle.kts");

const SETTINGS_GRADLE_KTS_TEMPLATE: &str = include_str!("templates/settings.gradle.kts");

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
    let baml_bytecode = loaded.baml_bytecode;
    let output = sdkgen_java::to_source_code_with_bytecode(
        &pool,
        &baml_bytecode,
        NamingConvention::PreserveCase,
    );
    write_codegen_output(&baml_sdk, output, fixture);

    let project_name = format!("sdk-tests-java-{}", fixture.replace('_', "-"));
    let mut overlay = Overlay::new(&fixture_root);
    overlay.copy_tree(&fixture_root.join("customizable"), "tests");
    overlay.file(
        "settings.gradle.kts",
        SETTINGS_GRADLE_KTS_TEMPLATE.replace("__PROJECT_NAME__", &project_name),
    );
    overlay.file("build.gradle.kts", BUILD_GRADLE_KTS);
    overlay.install();
}
