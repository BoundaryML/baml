fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/baml_cli sits two levels under the workspace root")
        .to_path_buf()
}

fn quiz_sources(package: &std::path::Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let entries =
            std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("readable dir entry").path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|ext| ext == "baml") {
                out.push(path);
            }
        }
    }

    let mut found = Vec::new();
    walk(package, &mut found);
    found.sort();
    assert!(
        !found.is_empty(),
        "no .baml sources under {}",
        package.display()
    );
    found
}

#[test]
fn type_quiz_lint() {
    let script = workspace_root().join("tools/type_quiz/lint.sh");
    let status = std::process::Command::new(&script)
        .status()
        .unwrap_or_else(|e| panic!("run {}: {e}", script.display()));
    assert!(
        status.success(),
        "{} reported a violation",
        script.display()
    );
}

#[test]
fn type_quiz_formatted() {
    let workspace_root = workspace_root();
    let package = workspace_root.join("tools/type_quiz");
    let mut unformatted = Vec::new();
    for source in quiz_sources(&package) {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"))
            .args(["fmt", "--dry-run"])
            .arg(&source)
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .current_dir(&workspace_root)
            .output()
            .expect("baml_cli fmt --dry-run should run");
        assert!(
            output.status.success(),
            "baml fmt --dry-run failed on {}:\n{}",
            source.display(),
            String::from_utf8_lossy(&output.stderr),
        );
        let on_disk =
            std::fs::read(&source).unwrap_or_else(|e| panic!("read {}: {e}", source.display()));
        let written = output
            .stdout
            .strip_suffix(b"\n")
            .expect("fmt --dry-run ends every file with a separator newline");
        if written != on_disk {
            unformatted.push(
                source
                    .strip_prefix(&workspace_root)
                    .unwrap_or(&source)
                    .display()
                    .to_string(),
            );
        }
    }
    assert!(
        unformatted.is_empty(),
        "unformatted; run `mise run fmt-type-quiz`:\n  {}",
        unformatted.join("\n  "),
    );
}

#[test]
fn type_quiz_conformance() {
    let tmp = tempfile::tempdir().expect("tempdir for quiz home");
    let workspace_root = workspace_root();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        .args(["test", "--all", "--test-timeout", "15m", "--project-dir"])
        .arg(workspace_root.join("tools/type_quiz"))
        .current_dir(&workspace_root)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("BAML_HOME", &home)
        .status()
        .expect("baml_cli test should not fail");
    assert!(status.success());
}
