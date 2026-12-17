mod common;

#[path = "fixtures/port/atomics.rs"]
mod atomics;
#[path = "fixtures/port/callables.rs"]
mod callables;
#[path = "fixtures/port/callbacks.rs"]
mod callbacks;
#[path = "fixtures/port/casts.rs"]
mod casts;
#[path = "fixtures/port/cells.rs"]
mod cells;
#[path = "fixtures/port/consts.rs"]
mod consts;
#[path = "fixtures/port/dynamic.rs"]
mod dynamic;
#[path = "fixtures/port/formatting.rs"]
mod formatting;
#[path = "fixtures/port/maps.rs"]
mod maps;
#[path = "fixtures/port/mutex.rs"]
mod mutex;
#[path = "fixtures/port/nonzero.rs"]
mod nonzero;
#[path = "fixtures/port/options.rs"]
mod options;
#[path = "fixtures/port/panics.rs"]
mod panics;
#[path = "fixtures/port/patterns.rs"]
mod patterns;
#[path = "fixtures/port/peekable.rs"]
mod peekable;
#[path = "fixtures/port/pointers.rs"]
mod pointers;
#[path = "fixtures/port/result_try.rs"]
mod result_try;
#[path = "fixtures/port/suffix.rs"]
mod suffix;
#[path = "fixtures/port/tokens.rs"]
mod tokens;
#[path = "fixtures/port/units.rs"]
mod units;

use std::process::Command;

fn cli() -> Command {
    let mut cmd = Command::new(common::baml_cli());
    cmd.env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_HOME", common::shared_baml_home());
    cmd
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn private_binary_state_stays_in_a_staged_rust_class() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    let main = r#"
mod state;
use state::State;
include!(concat!(env!("OUT_DIR"), "/generated.rs"));
enum Outcome { Enabled(State), Disabled(State), Missing }
fn open(n: usize) -> Outcome {
    if n == MISSING { return Outcome::Missing; }
    // SAFETY: n is initialized and Copy.
    let s = state::new(unsafe { std::ptr::read(&n) });
    if s.enabled() { Outcome::Enabled(s) } else { Outcome::Disabled(s) }
}
fn score(n: usize) -> usize {
    use Outcome::*;
    match open(n) {
        Enabled(s) => s.value() + s.value() + 1,
        Disabled(_) => 0,
        Missing => 42,
    }
}
fn main() { println!("{}", score(3)); }
#[test]
fn branches() {
    assert_eq!(score(3), 7);
    assert_eq!(score(0), 0);
    assert_eq!(score(42), 42);
}
"#;
    let state = r#"
pub(crate) struct State(usize);
pub(crate) fn new(n: usize) -> State {
    State(n)
}
impl State {
    pub(crate) fn enabled(&self) -> bool { self.0 != 0 }
    pub(crate) fn value(&self) -> usize { self.0 }
}
"#;
    std::fs::write(root.join("src/main.rs"), main).unwrap();
    std::fs::write(root.join("src/state.rs"), state).unwrap();
    std::fs::write(
        root.join("build.rs"),
        r#"
mod generation;
fn main() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("generated.rs"),generation::SOURCE).unwrap();
}
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("generation.rs"),
        r#"pub const SOURCE: &str = "const MISSING: usize = 42;";"#,
    )
    .unwrap();
    std::fs::write(root.join("src/unrelated.txt"), "not an input").unwrap();
    let project = root.join("output");
    let result = cli()
        .arg("port")
        .arg(root)
        .args([
            "--bin",
            "demo",
            "--function",
            "score",
            "--function",
            "open",
            "--tests",
            "--out-dir",
        ])
        .arg(&project)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let source = std::fs::read_to_string(project.join("baml_src/ported.baml")).unwrap();
    assert!(
        source.contains("rust \"port\" class ")
            && source.contains("function score(")
            && source.contains("match (")
            && !source.contains("__port_native_score"),
        "{source}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src/main.rs")).unwrap(),
        main
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src/state.rs")).unwrap(),
        state
    );
    assert!(
        project
            .join("baml_native/crates/port/shim/generation.rs")
            .is_file()
    );
    assert!(
        !project
            .join("baml_native/crates/port/shim/src/unrelated.txt")
            .exists()
    );
    run_tests(&project, 1, false);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn native_boundary_stops_at_nearest_safe_export() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='memchr'\nversion='2.8.3'\nedition='2024'\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        r#"
mod implementation {
    fn inner(n: usize) -> usize {
        // SAFETY: n is initialized and Copy.
        unsafe { std::ptr::read(&n) }
    }
    pub fn next(n: usize) -> usize { inner(n) + 1 }
}
pub use implementation::next;
pub fn score(n: usize) -> usize { next(n) + 2 }
pub unsafe fn caller_obligations(n: usize) -> usize { n }
pub fn memchr(_byte: u8, _data: &[u8]) -> Option<usize> { Some(99) }
#[test]
fn original() { assert_eq!(score(4), 7); }
"#,
    )
    .unwrap();
    let project = root.join("ported");
    let mut command = cli();
    command
        .arg("port")
        .arg(root)
        .args(["--function", "score", "--tests", "--out-dir"])
        .arg(&project);
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let source = std::fs::read_to_string(project.join("baml_src/ported.baml")).unwrap();
    assert_eq!(source.matches("rust \"port\"").count(), 1, "{source}");
    assert!(source.contains("function score(") && source.contains("__port_native_next("));
    assert!(!source.contains("inner("));
    let adapter =
        std::fs::read_to_string(project.join("baml_native/crates/port/src/lib.rs")).unwrap();
    assert!(
        adapter.contains("r#next(") && !adapter.contains("todo!") && !adapter.contains("unsafe")
    );
    // Exercise the generated project's default native profile, not just the scaffold.
    run_tests(&project, 1, false);
    // A second run must not touch any existing project, including edited adapters.
    assert!(!command.output().unwrap().status.success());
    let rejected = cli()
        .arg("port")
        .arg(root)
        .args(["--native", "--function", "caller_obligations", "--out-dir"])
        .arg(root.join("rejected"))
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("cannot expose unsafe function"),
        "{rejected:?}"
    );
    assert!(!root.join("rejected").exists());
    let unrelated = cli()
        .arg("port")
        .arg(root)
        .args(["--function", "memchr"])
        .output()
        .unwrap();
    assert!(unrelated.status.success(), "{unrelated:?}");
    assert!(String::from_utf8_lossy(&unrelated.stdout).contains("return 99"));
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev, bstr 1.14.0 and the BAML Rust SDK"]
fn registered_codecs_keep_bytes_and_display_in_rust() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        r#"
[package]
name = "codecs"
version = "0.1.0"
edition = "2024"
[dependencies]
renamed = { package = "bstr", version = "=1.14.0" }
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        r#"
use renamed::{ByteSlice, ByteVec};
pub fn encode(bytes: &[u8]) -> String { bytes.escape_bytes().to_string() }
pub fn decode(text: &str) -> Vec<u8> { Vec::unescape_bytes(text) }
#[test]
fn binary() {
    assert_eq!(encode(b"\xff\n"), r"\xFF\n");
    assert_eq!(decode(r"\xFF\n"), b"\xff\n".to_vec());
}
"#,
    )
    .unwrap();
    let project = root.join("output");
    let port = cli()
        .arg("port")
        .arg(root)
        .args(["--all", "--tests", "--out-dir"])
        .arg(&project)
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    let source = std::fs::read_to_string(project.join("baml_src/ported.baml")).unwrap();
    assert_eq!(source.matches("Native: bstr::").count(), 2, "{source}");
    run_tests(&project, 1, false);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and memchr 2.8.3"]
fn registered_byte_search_matches_the_original_crate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        r#"
[package]
name = "byte_search"
version = "0.1.0"
edition = "2024"
[dependencies]
renamed = { package = "memchr", version = "=2.8.3" }
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        r#"
pub fn first(byte: u8, data: &[u8]) -> Option<usize> { renamed::memchr(byte, data) }
pub fn last(byte: u8, data: &[u8]) -> Option<usize> { renamed::memrchr(byte, data) }
#[test]
fn positions() {
    assert_eq!(first(255, b"\xff\0\xff"), Some(0));
    assert_eq!(last(255, b"\xff\0\xff"), Some(2));
    assert_eq!(first(0, b""), None);
    assert_eq!(last(0, b"abc"), None);
}
"#,
    )
    .unwrap();
    let rust = Command::new("rustup")
        .current_dir(root)
        .args(["run", "nightly-2026-09-11", "cargo", "test", "--lib"])
        .output()
        .unwrap();
    assert!(rust.status.success(), "{rust:?}");
    let port = cli()
        .arg("port")
        .arg(root)
        .args(["--all", "--tests", "--prefer-builtins"])
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    let generated = String::from_utf8(port.stdout).unwrap();
    assert_eq!(generated.matches("Registry:").count(), 2, "{generated}");
    run_generated(&generated, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn cargo_follows_reachable_instances_across_renamed_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |file: &str, text: &str| {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[workspace]\nmembers=['app','mid','leaf']\nresolver='3'\n",
    );
    write(
        "app/Cargo.toml",
        r#"
[package]
name = "app"
version = "0.1.0"
edition = "2024"
[features]
extra = []
[dependencies]
renamed = { package = "mid", path = "../mid" }
"#,
    );
    write(
        "app/src/lib.rs",
        r#"
#[cfg(feature = "extra")]
pub fn score(x: usize) -> usize { renamed::add(x) + renamed::add(1) }
#[cfg(feature = "extra")]
#[test]
fn across_crates() { assert_eq!(score(3), 8); }
"#,
    );
    write(
        "mid/Cargo.toml",
        r#"
[package]
name = "mid"
version = "0.1.0"
edition = "2021"
[dependencies]
leaf = { path = "../leaf" }
"#,
    );
    write(
        "mid/build.rs",
        r#"fn main() { println!("cargo:rustc-cfg=generated"); }"#,
    );
    write(
        "mid/src/lib.rs",
        r#"
#[cfg(generated)]
pub fn add(x: usize) -> usize { leaf::identity(x) + 2 }
pub fn unrelated() -> String { String::new() }
"#,
    );
    write(
        "leaf/Cargo.toml",
        "[package]\nname='leaf'\nversion='0.1.0'\nedition='2021'\n",
    );
    write("leaf/src/lib.rs", "pub fn identity<T>(x: T) -> T { x }");
    let port = cli()
        .current_dir(root)
        .args([
            "port",
            ".",
            "-p",
            "app",
            "--features",
            "extra",
            "--all",
            "--tests",
        ])
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    let generated = String::from_utf8(port.stdout).unwrap();
    assert_eq!(generated.matches("function ").count(), 3, "{generated}");
    assert!(!generated.contains("unrelated"));
    run_generated(&generated, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn port_strsim() {
    // Exercise the exact crate used by the CLI without vendoring its implementation.
    let host = Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .unwrap();
    let metadata = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--offline",
            "--format-version=1",
            "--filter-platform",
        ])
        .arg(std::str::from_utf8(&host.stdout).unwrap().trim())
        .output()
        .unwrap();
    assert!(metadata.status.success(), "{metadata:?}");
    let metadata: serde_json::Value = serde_json::from_slice(&metadata.stdout).unwrap();
    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "strsim" && p["version"] == "0.11.1")
        .unwrap();
    let source = package["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"][0] == "lib")
        .unwrap()["src_path"]
        .as_str()
        .unwrap();
    for (function, tests, assertions) in [
        ("osa_distance", 16, 17),
        ("levenshtein", 8, 9),
        ("normalized_levenshtein", 5, 5),
    ] {
        check_port(source, function, tests, assertions);
    }

    let unsupported = cli()
        .args(["port", source, "--function", "generic_levenshtein"])
        .output()
        .unwrap();
    assert!(!unsupported.status.success());
    assert!(unsupported.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&unsupported.stderr).contains("concrete type arguments"),
        "{unsupported:?}"
    );
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn probe_isolates_failures_and_exact_cases_run_natively() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir(root.join("tests")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='cases'\nversion='0.0.0'\nedition='2024'\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tests/contracts.rs"),
        r#"
use std::borrow::Cow;
fn split(x: usize) -> Result<usize, usize> {
    if x == 0 { Err(3) } else { Ok(x) }
}
#[test]
fn results() {
    assert!(split(0).is_err());
    assert!(split(1).is_ok());
    assert_eq!(split(3).unwrap(), 3);
    assert_eq!(split(0).unwrap_err(), 3);
}
#[test]
fn bytes() {
    let borrowed: Cow<'_, [u8]> = Cow::Borrowed(b"abc");
    let owned: Cow<'_, [u8]> = Cow::Owned(b"abc".to_vec());
    assert_eq!(borrowed, owned);
    assert_eq!(owned.into_owned(), b"abc".to_vec());
}
#[test]
fn unsupported() {
    let p = 0usize as *const u8;
    assert!(p.is_null());
}
"#,
    )
    .unwrap();
    let mut command = cli();
    command
        .arg("port")
        .arg(root)
        .args(["--tests", "--test-target", "contracts"]);
    let report = command.arg("--probe-tests").output().unwrap();
    assert!(report.status.success(), "{report:?}");
    let text = String::from_utf8(report.stdout).unwrap();
    let rows = text
        .lines()
        .map(|s| s.split_once('\t').unwrap())
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows["results"], "");
    assert_eq!(rows["bytes"], "");
    assert!(rows["unsupported"].contains("*const u8"), "{text}");
    let port = cli()
        .arg("port")
        .arg(root)
        .args([
            "--tests",
            "--test-target",
            "contracts",
            "--test-case",
            "results",
            "--test-case",
            "bytes",
        ])
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    run_generated(&String::from_utf8(port.stdout).unwrap(), 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn propagates_result_across_distinct_success_types() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/result_try.rs"
    );
    check_port(source, "score", 1, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn boxes_payloads_of_nested_and_unit_options() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/options.rs"
    );
    check_port(source, "classify", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn wraps_narrowing_integer_casts() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/casts.rs");
    check_port(source, "mix", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn steps_peekable_chars_as_a_cursor() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/peekable.rs"
    );
    check_port(source, "count", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn calls_closures_through_trait_objects() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/callables.rs"
    );
    check_port(source, "run", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_hash_maps_to_baml_maps() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/maps.rs");
    check_port(source, "tally", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_diverging_panics() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/panics.rs");
    check_port(source, "sum", 2, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_nonzero_integers() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/nonzero.rs"
    );
    check_port(source, "slots", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn locks_mutexes_as_cells() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/mutex.rs");
    check_port(source, "reuse", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn updates_atomics_as_cells() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/atomics.rs"
    );
    check_port(source, "count", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn tests_unix_path_separators() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/peekable.rs"
    );
    check_port(source, "separators", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_constants_as_fresh_values() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/consts.rs");
    check_port(source, "score", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn drops_unit_payloads() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/units.rs");
    check_port(source, "run", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn derefs_through_user_newtypes() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/tokens.rs");
    check_port(source, "shape", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn copies_mutable_value_borrows_through_slots() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/slots.rs");
    check_port(source, "regex", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_sequence_helpers() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/sequences.rs"
    );
    check_port(source, "summary", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn compares_recursive_derived_equality() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/equality.rs"
    );
    check_port(source, "same", 1, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_io_errors_and_expect() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/io_errors.rs"
    );
    check_port(source, "report", 2, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn renders_user_display_impls() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/display.rs"
    );
    check_port(source, "render", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn converts_errors_through_user_from_impls() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/conversions.rs"
    );
    check_port(source, "status", 1, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn maps_results_and_options_through_callbacks() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/mapping.rs"
    );
    check_port(source, "summary", 1, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_statics_and_lazy_cells() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/statics.rs"
    );
    check_port(source, "describe", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn nests_let_else_continuations() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/let_else.rs"
    );
    check_port(source, "score", 2, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn shares_cell_contents_between_holders() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/cells.rs");
    check_port(source, "tally", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn dispatches_trait_objects_over_their_coerced_types() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/dynamic.rs"
    );
    let generated = check_port(source, "measure", 1, 2);
    assert!(generated.contains("__area("), "{generated}");
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn erases_box_arc_and_rc_to_their_contents() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/pointers.rs"
    );
    check_port(source, "build", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn preserves_mutable_suffix_aliasing_and_option_returns() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/suffix.rs");
    check_port(source, "update", 2, 4);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn preserves_format_arguments_and_reserved_names() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/formatting.rs"
    );
    check_port(source, "report", 2, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn specializes_captured_callbacks() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/callbacks.rs"
    );
    check_port(source, "apply", 2, 5);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn emits_native_matches_and_tagged_variants() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/patterns.rs"
    );
    let port = cli()
        .args(["port", source, "--all", "--tests"])
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    let generated = String::from_utf8(port.stdout).unwrap();
    assert_eq!(generated.matches("match (").count(), 7, "{generated}");
    assert!(
        generated.contains("type Result = Result_Ok | Result_Err"),
        "{generated}"
    );
    run_generated(&generated, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn aliases_and_local_lookalikes_keep_distinct_identities() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("lib.rs");
    std::fs::write(
        &source,
        r#"
use std::cmp::min as smaller;
use std::option::Option::{self as Maybe, None as Absent, Some as Present};
mod cmp {
    pub fn min(x: usize, y: usize) -> usize { x + y }
}
pub fn choose(x: usize, y: usize) -> Maybe<usize> {
    if x == y { Absent } else { Present(cmp::min(x, y) + smaller(x, y)) }
}
#[test]
fn distinct() {
    assert_eq!(choose(2, 5), Present(9));
    assert_eq!(choose(3, 3), Absent);
}
"#,
    )
    .unwrap();
    check_port(source.to_str().unwrap(), "choose", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn specializes_nested_helpers_once_per_type() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("lib.rs");
    std::fs::write(
        &source,
        r#"
fn identity<T>(x: T) -> T { x }
fn relay<T>(x: T) -> T { identity(x) }
pub fn score(n: usize) -> f64 {
    relay(n) as f64 + relay(0.5) + relay(n) as f64
}
#[cfg(test)]
mod tests {
    fn check(n: usize, expected: f64) {
        assert_eq!(super::score(n), expected);
    }
    #[test]
    fn via_helper() { check(2, 4.5); }
}
"#,
    )
    .unwrap();
    let generated = check_port(source.to_str().unwrap(), "score", 1, 1);
    for name in ["relay", "identity"] {
        assert_eq!(generated.matches(&format!("function {name}")).count(), 2);
    }
}

// Compile the same fixture as native Rust tests and as input to `baml port`.
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
#[expect(unsafe_code, reason = "exercise actual host NEON intrinsics")]
#[path = "fixtures/port/neon.rs"]
mod neon;

#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn scalarizes_host_neon() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/neon.rs");
    let generated = check_port(source, "load", 4, 14);
    assert_eq!(generated.matches("function __port_vdupq_n_u8(").count(), 1);
}

#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn rejects_unproven_neon_load() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("lib.rs");
    std::fs::write(
        &source,
        r#"
use std::arch::aarch64::*;
pub fn load(a: &[u8; 16]) -> uint8x16_t {
    unsafe { vld1q_u8(a.as_ptr().wrapping_add(0)) }
}
"#,
    )
    .unwrap();
    let port = cli()
        .arg("port")
        .arg(source)
        .args(["--function", "load"])
        .output()
        .unwrap();
    assert!(!port.status.success());
    assert!(port.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&port.stderr).contains("unsupported NEON load"),
        "{port:?}"
    );
}

fn check_port(source: &str, function: &str, test_count: usize, assertion_count: usize) -> String {
    let port = cli()
        .args([
            "port",
            source,
            "--edition",
            "2015",
            "--function",
            function,
            "--tests",
        ])
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    let generated = String::from_utf8(port.stdout).unwrap();
    assert_eq!(generated.matches("assert.equal(").count(), assertion_count);
    run_generated(&generated, test_count);
    generated
}

fn run_generated(generated: &str, test_count: usize) {
    let project = tempfile::tempdir().unwrap();
    common::write_project(project.path(), generated);
    run_tests(project.path(), test_count, true);
}

fn run_tests(project: &std::path::Path, test_count: usize, explicit_native: bool) {
    let mut cmd = cli();
    cmd.current_dir(project)
        .args(["test", "--output-format", "json"]);
    if explicit_native {
        cmd.arg("--native");
    }
    let tests = cmd.output().unwrap();
    assert!(tests.status.success(), "{tests:?}");
    let report: serde_json::Value = serde_json::from_slice(&tests.stdout).unwrap();
    let cases = report["tests"].as_array().unwrap();
    assert_eq!(cases.len(), test_count);
    assert!(cases.iter().all(|t| t["status"] == "pass"), "{report}");
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn writes_element_borrows_back() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/element_slots.rs"
    );
    check_port(source, "summary", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn elides_unobservable_drops() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/drops.rs");
    check_port(source, "total", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn parses_integers_and_checks_arithmetic() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/int_parsing.rs"
    );
    check_port(
        source,
        "parse_u64,parse_i8,parse_u8,parse_i64,mul_u64,mul_i32,mul_i64,mul_u16,add_u64,sub_u64,\
         add_i64,sub_i64,sub_u8,ok_len",
        3,
        48,
    );
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn lowers_std_adapters() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/std_adapters.rs"
    );
    check_port(
        source,
        "leading_digits,split,classes,required,required_eager,lengths,kept,positive",
        1,
        15,
    );
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn checks_formatted_panic_messages() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/formatted_panics.rs"
    );
    check_port(source, "check", 3, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn walks_std_iterators_sets_and_windows() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/std_iterators.rs"
    );
    check_port(source, "describe", 1, 2);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn converts_through_std_from_try_from_and_from_str() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/std_conversions.rs"
    );
    check_port(source, "convert", 1, 3);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn clones_deep_copy_values() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/port/clones.rs");
    check_port(source, "clones", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn measures_durations() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/durations.rs"
    );
    check_port(source, "durations", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn mutates_through_borrowed_places() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/mutation.rs"
    );
    check_port(source, "mutation", 1, 1);
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev"]
fn drains_iterator_pipelines() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/port/drained.rs"
    );
    check_port(source, "drained", 1, 1);
}
