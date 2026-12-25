//! Ports each `tests/fixtures/*.rs` and runs its tests, ported to BAML, with
//! `baml-cli test`. Needs `CHARON` (a `charon` binary built from the revision
//! in Cargo.toml with the patches in `charon/` applied) and `BAML_CLI` (a
//! `baml-cli` binary).

use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn tool(var: &str) -> PathBuf {
    PathBuf::from(
        std::env::var_os(var).unwrap_or_else(|| panic!("set {var} to run the fixture tests")),
    )
}

fn port_and_test(name: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&out);
    let port = Command::new(env!("CARGO_BIN_EXE_baml_port_llbc"))
        .env("CHARON", tool("CHARON"))
        .arg("--out")
        .arg(&out)
        .arg("rustc")
        .arg(root.join("tests/fixtures").join(format!("{name}.rs")))
        .output()
        .unwrap();
    assert!(
        port.status.success(),
        "port failed:\n{}",
        String::from_utf8_lossy(&port.stderr)
    );
    let holes = std::fs::read_to_string(out.join("holes.txt")).unwrap();
    assert!(holes.trim().is_empty(), "holes:\n{holes}");
    // `baml-cli test` can't run a `rust function`.
    let boundary = std::fs::read_to_string(out.join("boundary.txt")).unwrap();
    assert!(
        boundary.contains("# bound functions: rust function (0)"),
        "kept in Rust:\n{boundary}"
    );
    let test = Command::new(tool("BAML_CLI"))
        .arg("test")
        .current_dir(&out)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&test.stdout),
        String::from_utf8_lossy(&test.stderr)
    );
    let main = std::fs::read_to_string(out.join("baml_src/main.baml")).unwrap_or_default();
    assert!(
        test.status.success(),
        "baml-cli test failed:\n{text}\n--- main.baml\n{main}"
    );
}

macro_rules! fixtures {
    ($($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                port_and_test(stringify!($name));
            }
        )*
    };
}

fixtures!(
    tiny,
    escape,
    result_try,
    options,
    tokens,
    formatting,
    callables,
    patterns,
    let_else,
    traits,
    std_more,
    lowering,
    lazy_iterators,
    library_code,
    stand_ins,
    item_bounds,
    references,
    scalars,
    values,
    semantics,
    flag_values,
    shared_tails,
    trait_objects,
    crate_shapes,
    writers,
    readers,
    std_values,
    debugs,
    early_returns,
    drop_glue,
    statics,
    conversions,
    std_paths,
    atomics,
    constants,
    control_flow,
    enum_bounds,
    equality,
    unwraps,
    std_iterators,
    std_consumers,
    lazy_consumers,
    btrees,
    map_entries,
    newtypes,
    arithmetic,
    str_patterns,
    list_edits,
    cows,
    std_bytes,
    guarded_arms,
    held_iterators,
    once,
    emitted_shapes,
    blanket_impls,
    trait_generics,
    returns_new,
    narrowed,
    std_escapes,
    std_gaps,
    futures,
    enum_self,
    option_orders,
    object_displays,
    blanket_objects,
    marker_seeds,
    narrowed_rest,
    styled_displays,
    source_names,
);
