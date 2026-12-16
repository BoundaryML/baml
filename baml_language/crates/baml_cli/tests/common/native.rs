//! Builds the runtime and standard library archives that `--native` links, and
//! runs the CLI with them.

use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
    time::{Duration, Instant, SystemTime},
};

const STD_CRATES: &[&str] = &[
    "std_core",
    "std_env",
    "std_io",
    "std_sys",
    "std_process",
    "std_fs",
    "std_net",
    "std_http",
    "std_ws",
    "std_json",
    "std_time",
    "std_random",
    "std_regex",
    "std_crypto",
    "std_csv",
    "std_toml",
    "std_url",
    "std_yaml",
    "std_glob",
    "std_archive",
    "std_sap",
];

pub(crate) struct NativeBuiltPaths {
    pub(crate) baml_cli: PathBuf,
    pub(crate) runtime_lib: PathBuf,
    pub(crate) std_lib_dir: PathBuf,
}

static NATIVE_BUILT: OnceLock<NativeBuiltPaths> = OnceLock::new();

pub(crate) fn runtime_lib_filename() -> &'static str {
    if cfg!(windows) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    }
}

fn std_lib_filename(crate_name: &str) -> String {
    if cfg!(windows) {
        format!("{crate_name}.lib")
    } else {
        format!("lib{crate_name}.a")
    }
}

/// Cross-process lockfile guard so parallel nextest processes running the
/// fallback `cargo build` never race while writing `libbex2_runtime.a`.
struct BuildLock {
    path: PathBuf,
}

impl BuildLock {
    fn acquire(lock_path: PathBuf) -> Self {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).expect("create lock directory");
        }
        let deadline = Instant::now() + Duration::from_secs(300);
        let stale_after = Duration::from_secs(600);
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "pid={}", std::process::id());
                    return Self { path: lock_path };
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    if let Ok(meta) = fs::metadata(&lock_path)
                        && let Ok(modified) = meta.modified()
                        && SystemTime::now()
                            .duration_since(modified)
                            .is_ok_and(|age| age > stale_after)
                    {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for bex2_runtime build lock at {}",
                        lock_path.display()
                    );
                    thread::sleep(Duration::from_millis(100));
                }
                Err(err) => {
                    panic!(
                        "failed to acquire build lock at {}: {err}",
                        lock_path.display()
                    );
                }
            }
        }
    }
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Infer `(optional_target_triple, profile_name)` from `bin_dir` relative to
/// Cargo's target directory (`target/<profile>` vs `target/<triple>/<profile>`).
fn detect_target_and_profile(bin_dir: &Path, target_root: &Path) -> (Option<String>, String) {
    let norm_bin = fs::canonicalize(bin_dir).unwrap_or_else(|_| bin_dir.to_path_buf());
    let norm_root = fs::canonicalize(target_root).unwrap_or_else(|_| target_root.to_path_buf());

    if let Ok(rel) = norm_bin.strip_prefix(&norm_root) {
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => s.to_str().map(str::to_string),
                _ => None,
            })
            .collect();
        match parts.as_slice() {
            [profile] => return (None, profile.clone()),
            [triple, profile] => return (Some(triple.clone()), profile.clone()),
            _ => {}
        }
    }

    let profile = bin_dir
        .file_name()
        .and_then(|n| n.to_str())
        .expect("target profile dir name")
        .to_string();
    (None, profile)
}

/// Ensure `bex2_runtime` staticlib (with `entry,checks`) and all 20 `std_*`
/// static archives are built in one unified Cargo invocation into the exact
/// same directory as `baml-cli` so sibling auto-discovery works without extra
/// configuration.
pub(crate) fn ensure_native_built() -> &'static NativeBuiltPaths {
    NATIVE_BUILT.get_or_init(|| {
        let baml_cli = crate::common::baml_cli();
        let bin_dir = baml_cli
            .parent()
            .expect("CARGO_BIN_EXE_baml-cli should have a parent directory")
            .to_path_buf();
        let runtime_lib = bin_dir.join(runtime_lib_filename());
        let all_std_present = || {
            STD_CRATES
                .iter()
                .all(|c| bin_dir.join(std_lib_filename(c)).is_file())
        };

        let setup_prebuilt =
            std::env::var("BAML_RUNTIME_LIB_PREBUILT").is_ok_and(|v| v == "1");
        if !(setup_prebuilt && runtime_lib.is_file() && all_std_present()) {
            let tmpdir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
            let target_root = tmpdir
                .parent()
                .expect("CARGO_TARGET_TMPDIR should sit directly under target/");
            let (target_triple, profile_name) = detect_target_and_profile(&bin_dir, target_root);

            let mut hasher = DefaultHasher::new();
            bin_dir.hash(&mut hasher);
            let lock_path = tmpdir.join(format!("baml-runtime-lib-{:016x}.lock", hasher.finish()));
            let _lock = BuildLock::acquire(lock_path);

            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
            let mut build = Command::new(&cargo);
            build.args(["build", "-p", "bex2_runtime"]);
            for crate_name in STD_CRATES {
                build.args(["-p", crate_name]);
            }
            build.args(["--features", "bex2_runtime/entry,bex2_runtime/checks"]);
            if let Some(triple) = &target_triple {
                build.args(["--target", triple]);
            }
            match profile_name.as_str() {
                "debug" => {}
                "release" => {
                    build.arg("--release");
                }
                other => {
                    build.args(["--profile", other]);
                }
            }
            let status = build
                .status()
                .expect("spawn unified cargo build for bex2_runtime + std_*");
            assert!(
                status.success(),
                "unified cargo build for bex2_runtime + std_* failed for target={target_triple:?}, profile=`{profile_name}`"
            );
        }

        assert!(
            runtime_lib.is_file(),
            "expected static runtime at {}",
            runtime_lib.display()
        );
        for crate_name in STD_CRATES {
            let path = bin_dir.join(std_lib_filename(crate_name));
            assert!(
                path.is_file(),
                "expected static stdlib archive `{crate_name}` at {}",
                path.display()
            );
        }

        NativeBuiltPaths {
            baml_cli,
            runtime_lib,
            std_lib_dir: bin_dir,
        }
    })
}

pub(crate) fn baml_cli_cmd(baml_cli: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(baml_cli);
    cmd.args(args)
        .env("BAML_HOME", crate::common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env_remove("BAML_RUNTIME_LIB")
        .env_remove("BAML_NATIVE_STD_LIB_DIR");
    cmd
}
