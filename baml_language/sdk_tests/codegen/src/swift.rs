use std::{fs, path::Path};

use sdk_test_harness_runner::fixtures;
use sdkgen_swift::NamingConvention;

use crate::{CodegenCtx, Overlay, load_fixture, write_codegen_output};

const PACKAGE_SWIFT_TEMPLATE: &str = include_str!("templates/Package.swift");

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
    let sources_baml = generated.join("Sources").join("Baml");

    fs::create_dir_all(&sources_baml).unwrap();

    let output = sdkgen_swift::to_source_code_with_bytecode(
        &loaded.pool,
        &loaded.baml_bytecode,
        NamingConvention::PreserveCase,
    );
    write_codegen_output(&sources_baml, output, fixture);

    let package_name = format!("sdk-tests-swift-{}", fixture.replace('_', "-"));
    let mut overlay = Overlay::new(&fixture_root);
    overlay.copy_tree(&fixture_root.join("customizable"), "Tests/BamlTests");
    if !overlay.any_path_ends_with(".swift") {
        overlay.file(
            "Tests/BamlTests/Placeholder.swift",
            "import XCTest\n\n\
             final class PlaceholderTests: XCTestCase {\n    \
             /// Keeps the BamlTests target non-empty until this fixture's\n    \
             /// customizable/ overlay lands.\n    \
             func testScaffoldCompiles() {}\n}\n",
        );
    }
    overlay.file(
        "Package.swift",
        PACKAGE_SWIFT_TEMPLATE.replace("__PACKAGE_NAME__", &package_name),
    );
    overlay.install();
}
