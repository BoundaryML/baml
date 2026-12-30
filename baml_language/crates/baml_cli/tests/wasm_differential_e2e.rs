//! Differential tests for the WebAssembly backend: runs all 12 `wasm_diff`
//! programs via `baml-cli run --wasm` and compares exact exit status and
//! byte-for-byte stdout against their golden `.out` snapshots.

#![allow(clippy::print_stderr)]

#[path = "common/json_enum_rename.rs"]
mod json_enum_rename;

use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn baml_cli_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_baml-cli"))
}

fn wasm_archives_present() -> bool {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../../target"));
    target_dir
        .join("wasm32-unknown-unknown/wasm-runtime/libbex2_wasm_runtime.a")
        .is_file()
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn wasm_e2e_ready(name: &str) -> bool {
    let archives = wasm_archives_present();
    let node = node_available();
    if archives && node {
        return true;
    }
    assert!(
        std::env::var("BAML_WASM_E2E_REQUIRED").ok().as_deref() != Some("1"),
        "BAML_WASM_E2E_REQUIRED=1 but prerequisites are missing for {name} (wasm_archives_present={archives}, node_available={node})"
    );
    eprintln!("skipping {name}: prebuilt wasm archives or node not available");
    false
}

fn normalize_newlines(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\r' && raw.get(i + 1) == Some(&b'\n') {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    out
}

fn parse_golden(raw: &[u8]) -> (i32, Vec<u8>) {
    let normalized = normalize_newlines(raw);
    let stdout_marker = b"\n--- stdout\n";
    let stderr_marker = b"\n--- stderr\n";
    let p1 = normalized
        .windows(stdout_marker.len())
        .position(|w| w == stdout_marker)
        .expect("golden .out missing `--- stdout`");
    let status_line = std::str::from_utf8(&normalized[..p1]).expect("utf8 status header");
    let status: i32 = status_line
        .strip_prefix("status: ")
        .expect("golden .out missing `status: `")
        .trim()
        .parse()
        .expect("integer exit status");
    let rest = &normalized[p1 + stdout_marker.len()..];
    let p2 = rest
        .windows(stderr_marker.len())
        .position(|w| w == stderr_marker)
        .or_else(|| {
            let tail = b"\n--- stderr";
            rest.ends_with(tail).then(|| rest.len() - tail.len())
        })
        .expect("golden .out missing `--- stderr`");
    (status, rest[..p2].to_vec())
}

fn run_diff_case(name: &str) {
    if !wasm_e2e_ready(name) {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wasm_diff");
    let baml_path = dir.join(format!("{name}.baml"));
    let out_path = dir.join(format!("{name}.out"));
    let golden_raw = std::fs::read(&out_path).expect("read golden .out");
    let (exp_status, exp_stdout) = parse_golden(&golden_raw);

    let out = Command::new(baml_cli_bin())
        .args([
            "run",
            "--wasm",
            "--file",
            baml_path.to_str().unwrap(),
            "main",
        ])
        .output()
        .expect("run baml-cli run --wasm");

    let got_status = out.status.code().unwrap_or(-1);
    assert_eq!(
        got_status,
        exp_status,
        "{name}: exit status mismatch (got {got_status}, expected {exp_status})\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // `baml-cli run` always terminates a printed return value with `\n`, whereas
    // golden `.out` files omit the extra newline before `--- stderr` for single-string
    // return values that don't already end with `\n`.
    let norm_stdout = normalize_newlines(&out.stdout);
    let got_stdout = if !exp_stdout.ends_with(b"\n") && norm_stdout.ends_with(b"\n") {
        &norm_stdout[..norm_stdout.len() - 1]
    } else {
        norm_stdout.as_slice()
    };
    assert_eq!(
        got_stdout,
        exp_stdout.as_slice(),
        "{name}: stdout mismatch\nexpected ({} B):\n{}\ngot ({} B):\n{}",
        exp_stdout.len(),
        String::from_utf8_lossy(&exp_stdout),
        got_stdout.len(),
        String::from_utf8_lossy(got_stdout),
    );
}

macro_rules! diff_tests {
    ($($name:ident),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                run_diff_case(stringify!($name));
            }
        )*
    };
}

diff_tests!(
    bigint_operators,
    bigint_size_limit,
    classes_and_matches,
    collections,
    control_flow,
    exceptions_and_closures,
    float_operators,
    generics_and_tuples,
    int_operators,
    runtime_hooks,
    strings,
    tail_call_stack_args,
);

/// The same calls run natively in `pack_native_e2e`.
#[test]
fn json_enum_rename_matches_native() {
    if !wasm_e2e_ready("json_enum_rename_matches_native") {
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().join("colors");
    let mut build = Command::new(baml_cli_bin());
    build
        .args(["build", "--wasm", "-o"])
        .arg(&base)
        .env("CI", "true")
        .env("BAML_CLI_ALLOW_DIRECT", "1");
    json_enum_rename::check(build, || {
        let mut run = Command::new("node");
        run.arg(base.with_extension("mjs"));
        run
    });
}
