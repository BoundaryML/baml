//! Python + pydantic2 native sdk-test codegen.

use std::{fs, path::Path};

use sdk_test_harness_runner::fixtures;
use sdkgen_python_pydantic2::{ClientMode, NamingConvention};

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

    let output = sdkgen_python_pydantic2::generate_native(
        &loaded.pool,
        &loaded.user_baml_files,
        NamingConvention::PreserveCase,
        ClientMode::Async,
    );
    write_codegen_output(&baml_sdk, output.files, fixture);

    let lib_dst = baml_sdk.join(sdk_test_harness_runner::native_program_filename());
    fs::copy(&loaded.shared_lib, &lib_dst).unwrap_or_else(|e| {
        panic!(
            "fixture `{fixture}`: failed to copy {} to {}: {e}",
            loaded.shared_lib.display(),
            lib_dst.display()
        )
    });

    let pyproject_name = format!("sdk-tests-python-pydantic2-{}", fixture.replace('_', "-"));
    let mut overlay = Overlay::new(&fixture_root);
    overlay.link_tree(&fixture_root.join("customizable"), "");
    overlay.file(
        "pyproject.toml",
        PYPROJECT_TEMPLATE.replace("__PYPROJECT_NAME__", &pyproject_name),
    );
    overlay.install();
}
