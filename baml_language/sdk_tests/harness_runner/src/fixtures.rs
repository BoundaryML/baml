use std::{fs, path::Path};

pub const SKIPPED: &[&str] = &["host_reflect"];

pub const SHARED: &[&str] = &[
    "docstrings_etc",
    "function_calls",
    "llm_functions",
    "type_shapes",
    "unsupported_only",
];

pub fn discover_shared(fixtures_root: &Path) -> Vec<String> {
    let entries = fs::read_dir(fixtures_root).unwrap_or_else(|error| {
        panic!(
            "failed to read the fixture corpus at {}: {error}",
            fixtures_root.display()
        )
    });
    let mut found: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().join("baml_src").is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !SKIPPED.contains(&name.as_str()))
        .collect();
    found.sort();
    found
}

pub fn checked_shared(fixtures_root: &Path) -> &'static [&'static str] {
    assert_eq!(
        discover_shared(fixtures_root),
        SHARED,
        "the fixture corpus at {} has drifted from `fixtures::SHARED`",
        fixtures_root.display()
    );
    SHARED
}

pub fn assert_shared_manifest(manifest_dir: &str, declared: &[&str]) {
    let crate_dir = Path::new(manifest_dir);
    let fixtures_root = crate_dir
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| unreachable!("a generator crate is not at sdk_tests/crates/<generator>"))
        .join("fixtures");

    assert_eq!(
        declared,
        SHARED,
        "\n\nthis crate's `test_suite!` fixtures have drifted from the shared corpus table.\n\
         Update the `fixture <name>;` rows in {}/src/lib.rs to match \
         `sdk_test_harness_runner::fixtures::SHARED`.\n",
        crate_dir.display()
    );

    let discovered = discover_shared(&fixtures_root);
    assert_eq!(
        discovered,
        SHARED,
        "\n\nthe fixture corpus on disk has drifted from `fixtures::SHARED`.\n\
         Update SHARED in sdk_tests/harness_runner/src/fixtures.rs, then add or \
         remove the matching `fixture <name>;` row in every \
         sdk_tests/crates/*/src/lib.rs.\n\
         Corpus: {}\n",
        fixtures_root.display()
    );
}
