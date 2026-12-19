#![allow(clippy::disallowed_methods)]

use std::{env, fs, path::Path};

use sdk_test_harness_runner::{fixtures, rust::GENERATED_EDITION};
use sdkgen_rust::{NamingConvention, RustGenOptions};

use crate::{
    CodegenCtx, load_fixture, symlink_customizable, write_codegen_output, write_if_changed,
};

const BAML_BRIDGE_DEP: &str = r#"{ path = "../../../../../sdks/rust/bridge_rust" }"#;

const MANIFEST_EXTRA: &str = r#"[dev-dependencies]
tokio = { version = "1", features = ["rt", "macros", "time", "sync", "rt-multi-thread"] }
"#;

enum Gate {
    Now,
    Later(&'static str),
}

const TEST_MODS: &[(&str, &str, Gate)] = &[
    ("docstrings_etc", "test_main.rs", Gate::Now),
    (
        "function_calls",
        "optional_args_static.rs",
        Gate::Later("compile-fail probes need a trybuild-style harness"),
    ),
    ("function_calls", "test_main.rs", Gate::Now),
    ("function_calls", "test_invocation.rs", Gate::Now),
    ("function_calls", "test_cancellation.rs", Gate::Now),
    (
        "function_calls",
        "test_errors.rs",
        Gate::Later("needs rich error decoding"),
    ),
    ("function_calls", "test_generic_calls.rs", Gate::Now),
    ("function_calls", "test_generic_inference.rs", Gate::Now),
    ("function_calls", "test_generic_references.rs", Gate::Now),
    ("function_calls", "test_host_callables.rs", Gate::Now),
    ("function_calls", "test_host_values.rs", Gate::Now),
    ("function_calls", "test_callback_throws.rs", Gate::Now),
    ("function_calls", "test_same_named_throws.rs", Gate::Now),
    ("function_calls", "test_methods_on_classes.rs", Gate::Now),
    (
        "function_calls",
        "test_optional_args.rs",
        Gate::Later("needs the optional-arg matrix and methods on classes"),
    ),
    ("function_calls", "test_json.rs", Gate::Now),
    ("function_calls", "test_raises.rs", Gate::Now),
    ("function_calls", "test_references.rs", Gate::Now),
    (
        "function_calls",
        "test_stdlib_entrypoints.rs",
        Gate::Later("needs stdlib entry points"),
    ),
    ("llm_functions", "replay_harness.rs", Gate::Now),
    ("llm_functions", "test_main.rs", Gate::Now),
    ("llm_functions", "test_streaming_e2e.rs", Gate::Now),
    ("llm_functions", "test_tuple_streams.rs", Gate::Now),
    ("type_shapes", "test_main.rs", Gate::Now),
    ("type_shapes", "test_complex_models.rs", Gate::Now),
    ("type_shapes", "test_generic.rs", Gate::Now),
    ("type_shapes", "roundtrip_tests/test_aliases.rs", Gate::Now),
    (
        "type_shapes",
        "roundtrip_tests/test_class_refs.rs",
        Gate::Now,
    ),
    ("type_shapes", "roundtrip_tests/test_enums.rs", Gate::Now),
    (
        "type_shapes",
        "roundtrip_tests/test_forward_refs.rs",
        Gate::Now,
    ),
    ("type_shapes", "roundtrip_tests/test_generics.rs", Gate::Now),
    (
        "type_shapes",
        "roundtrip_tests/test_json_interchange.rs",
        Gate::Now,
    ),
    (
        "type_shapes",
        "roundtrip_tests/test_handles.rs",
        Gate::Later("needs handle-backed stdlib types"),
    ),
    ("type_shapes", "roundtrip_tests/test_lists.rs", Gate::Now),
    ("type_shapes", "roundtrip_tests/test_literals.rs", Gate::Now),
    ("type_shapes", "roundtrip_tests/test_maps.rs", Gate::Now),
    (
        "type_shapes",
        "roundtrip_tests/test_media.rs",
        Gate::Later("needs media types"),
    ),
    ("type_shapes", "roundtrip_tests/test_optional.rs", Gate::Now),
    (
        "type_shapes",
        "roundtrip_tests/test_primitives.rs",
        Gate::Now,
    ),
    (
        "type_shapes",
        "roundtrip_tests/test_recursion.rs",
        Gate::Now,
    ),
    ("type_shapes", "roundtrip_tests/test_routing.rs", Gate::Now),
    (
        "type_shapes",
        "roundtrip_tests/test_symbol_collisions.rs",
        Gate::Now,
    ),
    ("type_shapes", "roundtrip_tests/test_tuples.rs", Gate::Now),
    ("type_shapes", "roundtrip_tests/test_unions.rs", Gate::Now),
    ("type_shapes", "roundtrip_tests/test_void.rs", Gate::Now),
];

fn lib_name(fixture: &str) -> &'static str {
    match fixture {
        "docstrings_etc" => "docstrings_sdk",
        _ => sdkgen_rust::DEFAULT_LIB_NAME,
    }
}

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

    let customizable_link_root = generated.join("customizable");
    if customizable_link_root.exists() {
        fs::remove_dir_all(&customizable_link_root).unwrap();
    }
    let options = RustGenOptions {
        naming_convention: NamingConvention::PreserveCase,
        package_name: format!("sdk-tests-rust-{}", fixture.replace('_', "-")),
        lib_name: lib_name(fixture).to_string(),
        runtime_dep: BAML_BRIDGE_DEP.to_string(),
        manifest_extra: Some(MANIFEST_EXTRA.to_string()),
        edition: GENERATED_EDITION.to_string(),
    };
    let pool = loaded.pool;
    let baml_bytecode = loaded.baml_bytecode;
    let output = sdkgen_rust::to_source_code_with_bytecode(&pool, &baml_bytecode, &options);
    if !output.warnings.is_empty() {
        eprintln!(
            "warning: sdkgen_rust skipped {} unsupported symbol(s) in fixture `{fixture}`",
            output.warnings.len()
        );
        if env::var_os("SDKGEN_SKIP_REASONS").is_some() {
            for warning in &output.warnings {
                eprintln!("  skip {}: {}", warning.fqn, warning.reason);
            }
        }
    }
    write_codegen_output(
        &generated,
        output
            .files
            .into_iter()
            .map(|(path, content)| (path, content.into_bytes())),
        fixture,
    );

    let custom = fixture_root.join("customizable");
    if custom.exists() {
        fs::create_dir_all(&customizable_link_root).unwrap();
        symlink_customizable(&custom, &customizable_link_root);
    }

    let tests = generated.join("tests");
    fs::create_dir_all(&tests)
        .unwrap_or_else(|error| panic!("failed to create {}: {error}", tests.display()));
    write_if_changed(
        &tests.join("main.rs"),
        render_tests_main(fixture).as_bytes(),
    );
}

fn render_tests_main(fixture: &str) -> String {
    let mut header = String::new();
    header.push_str("// Generated by sdk_test_codegen::rust::run_all — do not edit.\n");
    header.push_str("// To enable a gated-off port, flip its row in the TEST_MODS table in\n");
    header.push_str("// sdk_tests/codegen/src/rust.rs.\n");
    let lib = proc_macro2::Ident::new(lib_name(fixture), proc_macro2::Span::call_site());
    let mut items = quote::quote! {
        use #lib as _;
    };
    let mut enabled: Vec<(String, &str)> = Vec::new();
    for (fx, rel, gate) in TEST_MODS {
        if *fx != fixture {
            continue;
        }
        let mod_name = rel.trim_end_matches(".rs").replace('/', "_");
        match gate {
            Gate::Now => enabled.push((mod_name, rel)),
            Gate::Later(reason) => {
                header.push_str(&format!("// LATER({reason}): mod {mod_name};\n"));
            }
        }
    }
    enabled.sort();
    for (mod_name, rel) in enabled {
        let mod_ident = proc_macro2::Ident::new(&mod_name, proc_macro2::Span::call_site());
        let path = format!("../customizable/{rel}");
        items.extend(quote::quote! {
            #[path = #path]
            mod #mod_ident;
        });
    }
    header.push('\n');
    sdkgen_rust::render_rust_file(&header, items)
}
