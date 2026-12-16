//! Finds the Rust support code that ships with baml.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;

use crate::native_link::{self, ToolchainEnv};

const RUST_SDK_DIR_ENV: &str = "BAML_RUST_SDK_DIR";

/// Finds `baml_native_rt`, which the generated crates depend on.
///
/// Resolution order:
/// 1. `BAML_RUST_SDK_DIR` environment variable
/// 2. `<toolchain_root>/rust/` across `$BAML_TOOLCHAIN_DIR`, `<exe_dir>/..`,
///    and `$BAML_HOME/toolchains/{<VER>,dev}`
/// 3. Local BAML repo checkout (`baml_language/`)
pub(super) fn resolve_rust_sdk() -> Result<PathBuf> {
    let env_dir = native_link::non_empty_os_var(RUST_SDK_DIR_ENV).map(PathBuf::from);
    let env = ToolchainEnv::from_process();
    let manifest_dir = option_env!("CARGO_MANIFEST_DIR").map(Path::new);
    resolve_rust_sdk_in(&env, env_dir.as_deref(), manifest_dir)
}

fn resolve_rust_sdk_in(
    env: &ToolchainEnv,
    env_dir: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Result<PathBuf> {
    let mut searched = Vec::new();

    if let Some(dir) = env_dir {
        if let Some(sdk) = inspect_sdk_dir(dir) {
            return Ok(sdk);
        }
        anyhow::bail!(
            "Rust SDK directory `{}` (from `{RUST_SDK_DIR_ENV}`) does not contain \
             `baml_native_rt/Cargo.toml` or `crates/baml_native_rt/Cargo.toml`.",
            dir.display()
        );
    }
    searched.push(format!(
        "environment variable `{RUST_SDK_DIR_ENV}` (not set)"
    ));

    for (label, root) in env.toolchain_roots() {
        let rust_dir = root.join("rust");
        if let Some(sdk) = inspect_sdk_dir(&rust_dir) {
            return Ok(sdk);
        }
        searched.push(format!("{label} rust SDK (`{}`)", rust_dir.display()));
    }

    // Local BAML repo checkout fallback: walk ancestors of `exe_dir`, then
    // compile-time `CARGO_MANIFEST_DIR`.
    for start in env.exe_dir.as_deref().into_iter().chain(manifest_dir) {
        for ancestor in start.ancestors() {
            if let Some(sdk) = inspect_repo_checkout(ancestor) {
                return Ok(sdk);
            }
        }
    }

    let searched_list = native_link::format_searched(&searched);
    anyhow::bail!(
        "could not locate the BAML Rust SDK (`baml_native_rt`).\n\
         Searched:\n\
         {searched_list}\n\
         Install a BAML native toolchain or set `{RUST_SDK_DIR_ENV}` to a directory \
         containing `baml_native_rt/`."
    )
}

fn inspect_sdk_dir(dir: &Path) -> Option<PathBuf> {
    if dir.join("baml_native_rt/Cargo.toml").is_file() {
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        // Absolute, because Cargo allows only one path to a crate in a build.
        return Some(canonical.join("baml_native_rt"));
    }
    inspect_repo_checkout(dir)
}

fn inspect_repo_checkout(dir: &Path) -> Option<PathBuf> {
    let rt_dir = dir.join("crates/baml_native_rt");
    if rt_dir.join("Cargo.toml").is_file() {
        let canonical_rt = fs::canonicalize(&rt_dir).unwrap_or(rt_dir);
        return Some(canonical_rt);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_rust_sdk_uses_one_absolute_path_for_standalone_and_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let standalone = tmp.path().join("sdk_rust");
        fs::create_dir_all(standalone.join("baml_native_rt")).unwrap();
        fs::write(
            standalone.join("baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let empty_env = ToolchainEnv::default();
        let sdk = resolve_rust_sdk_in(&empty_env, Some(&standalone), None).unwrap();
        assert_eq!(
            sdk,
            fs::canonicalize(&standalone)
                .unwrap()
                .join("baml_native_rt")
        );

        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join("crates/baml_native_rt")).unwrap();
        fs::write(
            repo.join("crates/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let sdk = resolve_rust_sdk_in(&empty_env, Some(&repo), None).unwrap();
        assert_eq!(
            sdk,
            fs::canonicalize(repo.join("crates/baml_native_rt")).unwrap()
        );
    }

    #[test]
    fn resolve_rust_sdk_honors_toolchain_dir_and_dev_baml_home() {
        let tmp = tempfile::tempdir().unwrap();
        let tc = tmp.path().join("tc");
        fs::create_dir_all(tc.join("rust/baml_native_rt")).unwrap();
        fs::write(
            tc.join("rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let tc_env = ToolchainEnv {
            toolchain_dir: Some(tc),
            ..Default::default()
        };
        let sdk = resolve_rust_sdk_in(&tc_env, None, None).unwrap();
        assert_eq!(
            sdk,
            fs::canonicalize(tmp.path().join("tc/rust/baml_native_rt")).unwrap()
        );

        let home = tmp.path().join("home");
        fs::create_dir_all(home.join("toolchains/dev/rust/baml_native_rt")).unwrap();
        fs::write(
            home.join("toolchains/dev/rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();
        let home_env = ToolchainEnv {
            baml_home: Some(home),
            ..Default::default()
        };
        let sdk = resolve_rust_sdk_in(&home_env, None, None).unwrap();
        assert_eq!(
            sdk,
            fs::canonicalize(tmp.path().join("home/toolchains/dev/rust/baml_native_rt")).unwrap()
        );
    }
}
