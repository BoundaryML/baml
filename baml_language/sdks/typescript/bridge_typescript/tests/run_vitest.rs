use std::process::Command;

#[test]
#[ignore]
fn vitest() {
    let manifest_dir = std::env!("CARGO_MANIFEST_DIR");

    let install = Command::new("pnpm")
        .arg("install")
        .current_dir(manifest_dir)
        .status()
        .expect("failed to run pnpm install");
    assert!(install.success(), "pnpm install failed");

    let build = Command::new("pnpm")
        .args(["build:debug"])
        .current_dir(manifest_dir)
        .status()
        .expect("failed to run pnpm build:debug");
    assert!(build.success(), "pnpm build:debug failed");

    let test = Command::new("pnpm")
        .arg("test")
        .current_dir(manifest_dir)
        .status()
        .expect("failed to run pnpm test");
    assert!(test.success(), "Vitest tests failed");
}
