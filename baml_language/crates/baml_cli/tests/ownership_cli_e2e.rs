//! End-to-end CLI subprocess tests for ownership checking and execution.

use std::process::Command;

#[test]
fn e2e_baml_cli_check_and_run() {
    let cli_bin = env!("CARGO_BIN_EXE_baml-cli");

    let home_tmp = tempfile::tempdir().expect("tempdir for cli home");
    let home = home_tmp.path().join("home");
    std::fs::create_dir_all(&home).expect("create cli home");
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n")
        .expect("write cli config.toml");

    // 1. Valid ownership project: `baml-cli check` and `baml-cli run main` succeed.
    let valid_dir = tempfile::tempdir().expect("valid project tempdir");
    std::fs::write(
        valid_dir.path().join("baml.toml"),
        "[package]\nname = \"own_cli_valid\"\n",
    )
    .expect("write valid baml.toml");
    std::fs::create_dir_all(valid_dir.path().join("baml_src")).expect("create valid baml_src");
    std::fs::write(
        valid_dir.path().join("baml_src/main.baml"),
        r#"
class Box {
    mut value: int,
}

function bump(mut b: Box) -> void throws never {
    b.value += 1;
}

function main() -> string throws never {
    own b = Box { value: 41 };
    bump(mut b);
    "cli-ok:" + b.value.to_string()
}
"#,
    )
    .expect("write valid main.baml");

    let check_ok = Command::new(cli_bin)
        .env("CI", "true")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_HOME", &home)
        .arg("--project-dir")
        .arg(valid_dir.path())
        .arg("check")
        .output()
        .expect("run baml-cli check on valid project");
    assert!(
        check_ok.status.success(),
        "baml-cli check failed on valid ownership project:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check_ok.stdout),
        String::from_utf8_lossy(&check_ok.stderr),
    );

    let run_ok = Command::new(cli_bin)
        .env("CI", "true")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_HOME", &home)
        .arg("--project-dir")
        .arg(valid_dir.path())
        .arg("run")
        .arg("main")
        .output()
        .expect("run baml-cli run on valid project");
    assert!(
        run_ok.status.success(),
        "baml-cli run failed on valid ownership project:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_ok.stdout),
        String::from_utf8_lossy(&run_ok.stderr),
    );
    let stdout = String::from_utf8_lossy(&run_ok.stdout);
    assert!(
        stdout.contains("cli-ok:42"),
        "expected `cli-ok:42` in baml-cli run stdout, got:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&run_ok.stderr),
    );

    // 2. Invalid ownership project (use-after-move): `baml-cli check` fails cleanly with diagnostic.
    let invalid_dir = tempfile::tempdir().expect("invalid project tempdir");
    std::fs::write(
        invalid_dir.path().join("baml.toml"),
        "[package]\nname = \"own_cli_invalid\"\n",
    )
    .expect("write invalid baml.toml");
    std::fs::create_dir_all(invalid_dir.path().join("baml_src")).expect("create invalid baml_src");
    std::fs::write(
        invalid_dir.path().join("baml_src/main.baml"),
        r#"
function consume(own xs: int[]) -> int throws never {
    xs.length()
}

function main() -> int throws never {
    own xs = [1, 2, 3];
    own n = consume(own xs);
    n + xs.length()
}
"#,
    )
    .expect("write invalid main.baml");

    let check_err = Command::new(cli_bin)
        .env("CI", "true")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_HOME", &home)
        .arg("--project-dir")
        .arg(invalid_dir.path())
        .arg("check")
        .output()
        .expect("run baml-cli check on invalid project");
    assert!(
        !check_err.status.success(),
        "expected baml-cli check to fail on use-after-move project, but it succeeded!\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check_err.stdout),
        String::from_utf8_lossy(&check_err.stderr),
    );
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&check_err.stdout),
        String::from_utf8_lossy(&check_err.stderr),
    );
    assert!(
        combined.contains("xs"),
        "expected diagnostic mentioning `xs` in baml-cli check output, got:\n{combined}",
    );
}
