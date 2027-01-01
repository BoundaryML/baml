use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, File, TryLockError},
    hash::{Hash, Hasher},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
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
}

/// What `baml build --shared` links: the boundary library and the directory of
/// the `std_*` archives.
pub(crate) struct SharedLibraryArchives {
    pub(crate) boundary: PathBuf,
    pub(crate) std_dir: PathBuf,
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

/// Keeps parallel nextest processes from running the fallback `cargo build` at
/// the same time, until the result is dropped or the process ends in any way.
fn lock_build(path: &Path) -> File {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create lock directory");
    }
    let file = File::create(path).expect("open the build lock");
    let deadline = Instant::now() + Duration::from_mins(15);
    loop {
        match file.try_lock() {
            Ok(()) => return file,
            Err(TryLockError::WouldBlock) => {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for the native archive build lock at {}",
                    path.display()
                );
                thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(err)) => {
                panic!("failed to acquire build lock at {}: {err}", path.display());
            }
        }
    }
}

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

fn setup_prebuilt() -> bool {
    std::env::var("BAML_RUNTIME_LIB_PREBUILT").is_ok_and(|v| v == "1")
}

fn std_archives_present(bin_dir: &Path) -> bool {
    STD_CRATES
        .iter()
        .all(|c| bin_dir.join(std_lib_filename(c)).is_file())
}

/// Cargo builds into the directory of the `baml-cli` under test, one test
/// process at a time.
struct ArchiveBuild {
    target_triple: Option<String>,
    profile_name: String,
    _lock: File,
}

impl ArchiveBuild {
    fn lock(bin_dir: &Path) -> Self {
        let tmpdir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let target_root = tmpdir
            .parent()
            .expect("CARGO_TARGET_TMPDIR should sit directly under target/");
        let (target_triple, profile_name) = detect_target_and_profile(bin_dir, target_root);
        let mut hasher = DefaultHasher::new();
        bin_dir.hash(&mut hasher);
        let lock_path = tmpdir.join(format!("baml-runtime-lib-{:016x}.lock", hasher.finish()));
        Self {
            target_triple,
            profile_name,
            _lock: lock_build(&lock_path),
        }
    }

    fn cargo_build(&self, packages: &[&str], features: &str) {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let mut build = Command::new(cargo);
        build.arg("build");
        for package in packages {
            build.args(["-p", package]);
        }
        if !features.is_empty() {
            build.args(["--features", features]);
        }
        if let Some(triple) = &self.target_triple {
            build.args(["--target", triple]);
        }
        match self.profile_name.as_str() {
            "debug" => {}
            "release" => {
                build.arg("--release");
            }
            other => {
                build.args(["--profile", other]);
            }
        }
        let status = build.status().expect("spawn cargo build");
        assert!(
            status.success(),
            "cargo build of {packages:?} failed for target={:?}, profile=`{}`",
            self.target_triple,
            self.profile_name
        );
    }
}

/// Ensure `bex2_runtime` staticlib (with `entry,checks`) and every `std_*`
/// static archive are built in one unified Cargo invocation into the exact
/// same directory as `baml-cli` so sibling auto-discovery works without extra
/// configuration.
pub(crate) fn ensure_native_built() -> &'static NativeBuiltPaths {
    NATIVE_BUILT.get_or_init(|| {
        let baml_cli = crate::common::baml_cli();
        let bin_dir = baml_cli
            .parent()
            .expect("CARGO_BIN_EXE_baml-cli should have a parent directory");
        let runtime_lib = bin_dir.join(runtime_lib_filename());
        let compiler_lib = bin_dir.join(std_lib_filename("baml_native_compiler"));
        if !(setup_prebuilt()
            && runtime_lib.is_file()
            && compiler_lib.is_file()
            && std_archives_present(bin_dir))
        {
            let packages = [&["bex2_runtime", "baml_native_compiler"], STD_CRATES].concat();
            ArchiveBuild::lock(bin_dir)
                .cargo_build(&packages, "bex2_runtime/entry,bex2_runtime/checks");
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
        }
    })
}

/// Ensure the archives `baml build --shared` links, or take the ones
/// `BAML_BOUNDARY_LIB` and `BAML_NATIVE_STD_LIB_DIR` name.
/// `BAML_NATIVE_BOUNDARY_LIB` alone names just the boundary library. One built
/// here is copied aside, because another build of the crate without its
/// `library` feature writes the same file.
pub(crate) fn ensure_shared_library_archives() -> &'static SharedLibraryArchives {
    static BUILT: OnceLock<SharedLibraryArchives> = OnceLock::new();
    BUILT.get_or_init(|| {
        if let (Ok(boundary), Ok(std_dir)) = (
            std::env::var("BAML_BOUNDARY_LIB"),
            std::env::var("BAML_NATIVE_STD_LIB_DIR"),
        ) {
            return SharedLibraryArchives {
                boundary: PathBuf::from(boundary),
                std_dir: PathBuf::from(std_dir),
            };
        }
        let baml_cli = crate::common::baml_cli();
        let bin_dir = baml_cli
            .parent()
            .expect("CARGO_BIN_EXE_baml-cli should have a parent directory");
        let build = ArchiveBuild::lock(bin_dir);
        if !(setup_prebuilt() && std_archives_present(bin_dir)) {
            build.cargo_build(STD_CRATES, "");
        }
        let boundary = if let Some(explicit) = std::env::var_os("BAML_NATIVE_BOUNDARY_LIB")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
        {
            explicit
        } else {
            let filename = std_lib_filename("bex2_boundary");
            let built = bin_dir.join(&filename);
            if !(setup_prebuilt() && built.is_file()) {
                build.cargo_build(&["bex2_boundary"], "library");
            }
            let aside = bin_dir.join("native-sdk-libs");
            fs::create_dir_all(&aside).unwrap();
            let boundary = aside.join(&filename);
            let partial = aside.join(format!("{filename}.{}.tmp", std::process::id()));
            fs::copy(&built, &partial).unwrap();
            fs::rename(&partial, &boundary).unwrap();
            boundary
        };
        SharedLibraryArchives {
            boundary,
            std_dir: bin_dir.to_path_buf(),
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
