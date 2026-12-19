#[test]
#[ignore]
fn pytest() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));

    let develop = std::process::Command::new("uv")
        .args(["run", "maturin", "develop", "--uv"])
        .current_dir(manifest_dir)
        .status()
        .expect("failed to run `uv` — is it installed?");
    assert!(develop.success(), "maturin develop failed");

    let pytest = std::process::Command::new("uv")
        .args(["run", "pytest", "tests/", "-v"])
        .current_dir(manifest_dir)
        .status()
        .expect("failed to run pytest");
    assert!(pytest.success(), "pytest failed");
}
