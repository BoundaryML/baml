use std::{fs, path::Path};

use sdk_test_harness_runner::fixtures;
use sdkgen_typescript_shared::sdkgen_typescript::{self, NamingConvention};

use crate::{CodegenCtx, Overlay, load_fixture, write_codegen_output};

const PACKAGE_JSON_TEMPLATE: &str = include_str!("templates/package_node.json");
const TSCONFIG_JSON: &str = include_str!("templates/tsconfig.json");
const VITEST_NODE_CONFIG: &str = include_str!("templates/vitest_node.config.ts");
pub(crate) const TEST_RUNTIME: &str = include_str!("templates/test_runtime.ts");

pub fn run_all(ctx: &CodegenCtx) {
    let fixtures = fixtures::checked_shared(&ctx.fixtures_root);
    for fixture in fixtures {
        let custom = ctx.crate_dir.join(fixture).join("customizable");
        codegen_fixture(&ctx.fixtures_root, fixture, &ctx.crate_dir, &custom);
    }
}

fn codegen_fixture(fixtures_root: &Path, fixture: &str, crate_dir: &Path, custom: &Path) {
    let loaded = load_fixture(fixtures_root, fixture);
    let fixture_root = crate_dir.join(fixture);
    let node = fixture_root.join("generated").join("node");
    fs::create_dir_all(node.join("baml_sdk")).unwrap();

    let output = sdkgen_typescript::to_source_code_with_bytecode(
        &loaded.pool,
        &loaded.baml_bytecode,
        NamingConvention::PreserveCase,
    );
    write_codegen_output(&node.join("baml_sdk"), output, fixture);

    let package_name = format!("sdk-tests-typescript-{}", fixture.replace('_', "-"));
    let mut overlay = Overlay::new(&fixture_root);
    overlay.copy_tree(custom, "node");
    overlay.file("node/test_runtime.ts", TEST_RUNTIME);
    overlay.file(
        "package.json",
        PACKAGE_JSON_TEMPLATE.replace("__PACKAGE_NAME__", &package_name),
    );
    overlay.file("tsconfig.node.json", TSCONFIG_JSON);
    overlay.file("vitest.node.config.ts", VITEST_NODE_CONFIG);
    overlay.install();
}
