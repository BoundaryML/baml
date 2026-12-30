// End-to-end tests for `baml __compile-unit`: the command is a shell over
// `baml_db::unit::compile_unit`, so its files are that function's bytes.

mod common;
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Command, Output},
};

use baml_db::{
    ClaimedIdentity, PackageClaim, SourcePath,
    unit::{FullGraph, UnitInput, UnitParts, compile_unit, language_interfaces},
};

fn input(source: &str) -> UnitInput {
    UnitInput::new(UnitParts {
        claim: PackageClaim {
            identity: ClaimedIdentity {
                name: Some("lib".to_owned()),
                ..ClaimedIdentity::default()
            },
            version: Some("1.0.0".to_owned()),
        },
        files: BTreeMap::from([(SourcePath::new("lib.baml").unwrap(), source.to_owned())]),
        language: language_interfaces(),
        graph: FullGraph::<u32>::default()
            .sparse(&BTreeMap::new())
            .unwrap()
            .0,
        ..UnitParts::default()
    })
    .unwrap()
}

/// Run the command on `bytes` in `dir`, with an environment that holds
/// `env` and nothing else.
fn run_with(dir: &Path, bytes: &[u8], env: &[(&str, &str)]) -> Output {
    std::fs::write(dir.join("unit.input"), bytes).unwrap();
    Command::new(common::baml_cli())
        .args(["__compile-unit", "unit.input", "--out", "out"])
        .current_dir(dir)
        .env_clear()
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

/// Run the command on `bytes` in `dir`, with an empty environment.
fn run(dir: &Path, bytes: &[u8]) -> Output {
    run_with(dir, bytes, &[])
}

#[test]
fn the_command_writes_what_the_function_gives() {
    let input = input("class Point { x: int }\nfunction make(x: int) -> Point { Point { x: x } }");
    let expected = compile_unit(&input).expect("the package compiles");
    let dir = tempfile::tempdir().unwrap();
    let output = run(dir.path(), &input.encode());
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let read = |name: &str| std::fs::read(dir.path().join("out").join(name)).unwrap();
    assert!(read("package.bmeta") == expected.bmeta, "`.bmeta` differs");
    assert!(read("package.bcu") == expected.bcu, "`.bcu` differs");
    // Nothing but the two artifacts and the input is left behind.
    let mut left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["out", "unit.input"]);
}

#[test]
fn a_compile_error_fails_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(
        dir.path(),
        &input("function broken() -> int { \"no\" }").encode(),
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("lib.baml:"), "{stderr}");
    assert!(stderr.contains("error["), "{stderr}");
    assert!(!dir.path().join("out").exists());
}

#[test]
fn bytes_that_are_no_input_are_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(dir.path(), b"not a unit input");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!dir.path().join("out").exists());
}

/// The switches every other command reads at startup are not read here: a
/// value no other command accepts changes nothing.
#[test]
fn the_environment_changes_nothing() {
    let input = input("class Point { x: int }");
    let expected = compile_unit(&input).expect("the package compiles");
    let dir = tempfile::tempdir().unwrap();
    let output = run_with(
        dir.path(),
        &input.encode(),
        &[
            ("BAML_CLI_ALLOW_DIRECT", "neither"),
            ("BAML_UNSAFE_COMPILATION", "1"),
        ],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let bcu = std::fs::read(dir.path().join("out/package.bcu")).unwrap();
    assert!(bcu == expected.bcu, "`.bcu` differs");
}

/// A diagnostic names a file by its place in the package, whatever the folder
/// the command runs in holds. The database keeps the package at a path of its
/// own, which a folder of that name on disk would turn into an absolute one.
#[cfg(unix)]
#[test]
fn a_diagnostic_names_a_file_the_same_in_every_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("<unit>")).unwrap();
    let output = run(
        dir.path(),
        &input("function broken() -> int { \"no\" }").encode(),
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.lines().all(|line| line.starts_with("lib.baml:")),
        "{stderr}"
    );
}

/// The paths the database keeps its packages under are its own. Folders or
/// links of those names in the folder the command runs in are not read.
#[cfg(unix)]
#[test]
fn folders_named_like_the_compilers_own_paths_change_nothing() {
    let input = input("class Point { x: int }");
    let expected = compile_unit(&input).expect("the package compiles");
    let dir = tempfile::tempdir().unwrap();
    // `<unit>` and `<builtin>/log` as two names of one folder.
    std::fs::create_dir(dir.path().join("real")).unwrap();
    std::fs::create_dir(dir.path().join("<builtin>")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("<unit>")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("<builtin>/log")).unwrap();
    let output = run(dir.path(), &input.encode());
    assert!(output.status.success(), "{output:?}");
    let bcu = std::fs::read(dir.path().join("out/package.bcu")).unwrap();
    assert!(bcu == expected.bcu, "`.bcu` differs");
}
