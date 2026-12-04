//! Execute the type-system quiz conformance suite in `tools/type_quiz/` with
//! Cargo's prebuilt CLI, the same way `baml_corpus.rs` drives the corpus.
//! Keeping this in `baml_cli` makes the subprocess use the outer invocation's
//! exact binary, including its profile and features, without nested Cargo runs.
//!
//! The suite verifies every quiz item against the real compiler, so a
//! compiler change that alters a verdict, a diagnostic code, or a reflected
//! type kind fails here rather than leaving the quiz teaching a stale
//! language.

/// The workspace root, which `crates/baml_cli` sits two levels under.
fn workspace_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/baml_cli sits two levels under the workspace root")
        .to_path_buf()
}

/// Every `.baml` file of the quiz package, in a stable order.
///
/// The CLI writes a cache under `.baml/` and build output under `target/`,
/// neither of which is source; a plain recursive walk would format-check
/// generated files and fail on whatever happened to be cached.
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

/// The package's structural invariants: the dependency direction between its
/// namespaces, the ban on the stdlib's random generators, and the ban on
/// wildcard match arms outside the engine.
///
/// In CI rather than in a pre-commit hook because a hook gates a commit on
/// the one machine that has it installed, and this gates a merge. `lint.sh`
/// is the single definition either way.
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

/// Every source of the package is already what `baml fmt` would write.
///
/// Checked rather than applied: CI must not rewrite the tree, so each file is
/// compared against `fmt --dry-run`, which writes the formatted text to
/// stdout instead of to the file. This matters beyond tidiness — `lint.sh`
/// reads how a match arm is laid out across lines, so an unformatted tree can
/// make the lint answer a different question than the one it was written to
/// ask.
///
/// `--dry-run` ends each file it writes with a separator newline, so its
/// output is one byte longer than the file it would have written. That byte
/// is dropped before comparing, and only that byte: trimming trailing
/// whitespace instead would stop this noticing a file that gained or lost a
/// final newline, which is a real formatting difference.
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
    // Same isolation as the corpus runner: the CLI's home lives outside the
    // source tree, and the build cache is content-addressed
    // with the compiler fingerprint so a stale hit is impossible.
    let tmp = tempfile::tempdir().expect("tempdir for quiz cache");
    let workspace_root = workspace_root();
    let cache_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .map(|dir| {
            if dir.is_absolute() {
                dir
            } else {
                workspace_root.join(dir)
            }
        })
        .unwrap_or_else(|| workspace_root.join("target"))
        .join("baml-type-quiz-cache");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    // Keep the build cache warm across runs: point `$BAML_HOME/build/cache`
    // at the persistent directory (the symlink is skipped where unavailable,
    // leaving a cold per-run cache).
    #[cfg(unix)]
    {
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::create_dir_all(home.join("build")).unwrap();
        std::os::unix::fs::symlink(&cache_dir, home.join("build").join("cache")).unwrap();
    }
    #[cfg(not(unix))]
    let _ = &cache_dir;
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        // Most of the suite compiles programs through the real compiler, and on
        // a shared runner with the rest of `baml_tests` alongside, the CLI's
        // default five-minute cap per test is met by the slowest of them with
        // nothing wrong. Fifteen minutes is the ceiling for a stall, not a
        // budget the suite uses: the whole of it runs in five on an idle core.
        .args(["test", "--all", "--test-timeout", "15m", "--project-dir"])
        .arg(workspace_root.join("tools/type_quiz"))
        .current_dir(&workspace_root)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        // This conformance suite makes millions of small BAML calls.
        // It needs their results, not telemetry or recording files.
        .env("BAML_TELEMETRY", "off")
        .env("BAML_HOME", &home)
        .status()
        .expect("baml_cli test should not fail");
    assert!(status.success());
}
