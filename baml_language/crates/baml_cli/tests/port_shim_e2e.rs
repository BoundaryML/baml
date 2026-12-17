mod common;

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli() -> Command {
    let mut cmd = Command::new(common::baml_cli());
    cmd.env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_HOME", common::shared_baml_home());
    cmd
}

fn port(root: &Path, source: &str) -> Output {
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        format!("{source}\nfn main() {{}}\n#[test]\nfn original() {{ assert_eq!(score(3), 7); }}"),
    )
    .unwrap();
    cli()
        .arg("port")
        .arg(root)
        .args([
            "--bin",
            "demo",
            "--function",
            "score",
            "--tests",
            "--out-dir",
        ])
        .arg(root.join("ported"))
        .output()
        .unwrap()
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn binary_main_preserves_exit_status_and_native_output() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        r#"
use std::process::ExitCode;
struct Failure(u8);
fn run() -> Result<ExitCode, Failure> {
    let code = 7u8;
    // SAFETY: code is initialized and Copy.
    let code = unsafe { std::ptr::read(&code) };
    print!("record\0");
    if std::env::args_os().len() == 1 { Ok(ExitCode::SUCCESS) } else { Err(Failure(code)) }
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {}", error.0);
            if error.0 != 0 { return ExitCode::from(error.0); }
            ExitCode::FAILURE
        }
    }
}
"#,
    )
    .unwrap();
    let project = root.join("ported");
    let port = cli()
        .arg("port")
        .arg(root)
        .args(["--bin", "demo", "--function", "main", "--out-dir"])
        .arg(&project)
        .output()
        .unwrap();
    assert!(port.status.success(), "{port:?}");
    let source = fs::read_to_string(project.join("baml_src/ported.baml")).unwrap();
    assert!(
        source.contains("match (run())") && source.contains("baml.sys.exit("),
        "{source}"
    );
    let bin = root
        .join("demo")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let pack = cli()
        .current_dir(project)
        .args(["pack", "main", "--native", "-o"])
        .arg(&bin)
        .output()
        .unwrap();
    assert!(pack.status.success(), "{pack:?}");
    let ok = Command::new(&bin).output().unwrap();
    assert!(ok.status.success(), "{ok:?}");
    assert_eq!(ok.stdout, b"record\0");
    let err = Command::new(bin).arg("--fail").output().unwrap();
    assert_eq!(err.status.code(), Some(7), "{err:?}");
    assert_eq!(err.stdout, b"record\0");
    assert_eq!(
        String::from_utf8(err.stderr).unwrap().trim_end(),
        "error: 7"
    );
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn unrelated_unsafe_producer_does_not_make_safe_state_opaque() {
    let temp = tempfile::tempdir().unwrap();
    let output = port(
        temp.path(),
        r#"
struct State { value: usize }
fn unrelated(n: usize) -> State {
    State { value: unsafe { std::ptr::read(&n) } }
}
fn score(n: usize) -> usize {
    let state = State { value: n };
    state.value + 4
}
"#,
    );
    assert!(output.status.success(), "{output:?}");
    let source = fs::read_to_string(temp.path().join("ported/baml_src/ported.baml")).unwrap();
    assert!(
        source.contains("function score(") && !source.contains("rust \"port\""),
        "{source}"
    );
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn copying_a_handle_does_not_alias_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let output = port(
        temp.path(),
        r#"
#[derive(Clone, Copy)]
struct State(usize);
fn open(n: usize) -> State { State(unsafe { std::ptr::read(&n) }) }
fn same(a: &State, b: &State) -> bool { std::ptr::eq(a, b) }
fn score(n: usize) -> usize {
    let a = open(n);
    let b = a;
    if same(&a, &b) { 0 } else { 7 }
}
"#,
    );
    assert!(output.status.success(), "{output:?}");
    run_generated(temp.path());
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn associated_function_uses_impl_owner_not_handle_type() {
    let temp = tempfile::tempdir().unwrap();
    let output = port(
        temp.path(),
        r#"
struct State(usize);
fn open(n: usize) -> State { State(unsafe { std::ptr::read(&n) }) }
impl State { fn value(&self) -> usize { self.0 } }
struct Other;
impl Other { fn value(s: &State) -> usize { s.0 + 4 } }
fn score(n: usize) -> usize {
    let state = open(n);
    Other::value(&state)
}
"#,
    );
    assert!(output.status.success(), "{output:?}");
    run_generated(temp.path());
}

fn run_generated(root: &Path) {
    let tests = cli()
        .current_dir(root.join("ported"))
        .args(["test", "--output-format", "json"])
        .output()
        .unwrap();
    assert!(tests.status.success(), "{tests:?}");
    let report: serde_json::Value = serde_json::from_slice(&tests.stdout).unwrap();
    assert_eq!(report["tests"][0]["status"], "pass", "{report}");
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn scoped_drop_is_not_deferred_to_native_class_finalization() {
    let temp = tempfile::tempdir().unwrap();
    let output = port(
        temp.path(),
        r#"
struct Guard(usize);
impl Drop for Guard { fn drop(&mut self) {} }
fn open(n: usize) -> Guard { Guard(unsafe { std::ptr::read(&n) }) }
fn read(g: &Guard) -> usize { g.0 }
fn score(n: usize) -> usize { let g = open(n); read(&g) + 4 }
"#,
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Drop implementation"),
        "{output:?}"
    );
    assert!(!temp.path().join("ported").exists());
}

#[test]
#[ignore = "requires nightly-2026-09-11 with rustc-dev and the BAML Rust SDK"]
fn test_only_native_function_is_rejected_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let output = port(
        temp.path(),
        r#"
#[cfg(test)]
fn test_only(n: usize) -> usize { unsafe { std::ptr::read(&n) } }
#[cfg(test)]
fn score(n: usize) -> usize { test_only(n) + 4 }
"#,
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("test_only"),
        "{output:?}"
    );
    assert!(!temp.path().join("ported").exists());
}
