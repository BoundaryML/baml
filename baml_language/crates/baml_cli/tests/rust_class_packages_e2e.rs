//! Two packages that each have a `rust class`, where one depends on the other
//! in `baml.toml` and in `Cargo.toml`. Both generated crates implement
//! `RustClass` in the same Cargo build, which used to fail with E0119.
//!
//! What the packages do is tested in BAML, in `rust_class_packages/`.

mod common;
#[path = "common/native.rs"]
#[expect(dead_code, reason = "pack_native_e2e needs more of it")]
mod native;

use std::{ffi::OsStr, fs, path::Path, process::Output};

use native::{baml_cli_cmd, ensure_native_built};

#[test]
fn rust_classes_of_two_packages() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rust_class_packages");
    let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust_class_packages");
    copy_sources(&workspace, &copy);
    for command in [["check", "--rust"].as_slice(), ["test"].as_slice()] {
        // Compiled BAML cannot switch between tasks on Windows yet.
        if cfg!(windows) && command[0] == "test" {
            continue;
        }
        let output = run(&copy, &command);
        assert!(output.status.success(), "{command:?}\n{}", text(&output));
    }
}

/// Makes `to` the same as `from`, except for the output of baml and Cargo,
/// which are kept for the next run.
fn copy_sources(from: &Path, to: &Path) {
    let sources_in = |folder: &Path| {
        let entries = fs::read_dir(folder).unwrap().map(Result::unwrap);
        entries.filter(|entry| {
            ![".baml", "target"]
                .map(OsStr::new)
                .contains(&&*entry.file_name())
        })
    };
    fs::create_dir_all(to).unwrap();
    for old in sources_in(to) {
        let is_dir = old.file_type().unwrap().is_dir();
        let new = from.join(old.file_name());
        if new.exists() && new.is_dir() == is_dir {
            continue;
        }
        if is_dir {
            fs::remove_dir_all(old.path()).unwrap();
        } else {
            fs::remove_file(old.path()).unwrap();
        }
    }
    for entry in sources_in(from) {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_sources(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn run(project: &Path, args: &[&str]) -> Output {
    baml_cli_cmd(&ensure_native_built().baml_cli, args)
        .current_dir(project)
        .env("CARGO_TERM_COLOR", "always")
        .output()
        .expect("run baml")
}

fn text(output: &Output) -> String {
    let (stdout, stderr) = (&output.stdout, &output.stderr);
    String::from_utf8_lossy(stdout).into_owned() + &String::from_utf8_lossy(stderr)
}
