use std::{fs, path::Path};

use sdk_test_harness_runner::fixtures;
use sdkgen_python_pydantic2::NamingConvention;

use crate::{CodegenCtx, Overlay, load_fixture, write_codegen_output};

const PYPROJECT_TEMPLATE: &str = include_str!("templates/pyproject.toml");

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

    let output = sdkgen_python_pydantic2::to_source_code_with_bytecode(
        &loaded.pool,
        &loaded.baml_bytecode,
        NamingConvention::PreserveCase,
    );
    write_codegen_output(&baml_sdk, output, fixture);

    let pyproject_name = format!("sdk-tests-python-pydantic2-{}", fixture.replace('_', "-"));
    let mut overlay = Overlay::new(&fixture_root);
    overlay.link_tree(&fixture_root.join("customizable"), "");
    overlay.file(
        "pyproject.toml",
        PYPROJECT_TEMPLATE.replace("__PYPROJECT_NAME__", &pyproject_name),
    );
    overlay.install();
}
