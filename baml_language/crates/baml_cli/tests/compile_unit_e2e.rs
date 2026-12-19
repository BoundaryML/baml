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

/// Run the command on `bytes` in an empty directory, with an environment
/// that holds nothing of the developer's.
fn run(dir: &Path, bytes: &[u8]) -> Output {
    std::fs::write(dir.join("unit.input"), bytes).unwrap();
    Command::new(common::baml_cli())
        .args(["__compile-unit", "unit.input", "--out", "out"])
        .current_dir(dir)
        .env_clear()
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .output()
        .unwrap()
}

#[test]
fn the_command_writes_what_the_function_gives() {
    let input = input("class Point { x int }\nfunction make(x: int) -> Point { Point { x: x } }");
    let expected = compile_unit(&input).expect("the package compiles");
    let dir = tempfile::tempdir().unwrap();
    let output = run(dir.path(), &input.encode());
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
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
