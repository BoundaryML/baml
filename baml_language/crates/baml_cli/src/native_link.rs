//! Native linking for `baml pack --native`.
//!
//! Keeps all filesystem I/O and external linker invocation inside `baml_cli` so
//! `baml_cranelift` stays strictly pure and compile-only.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Context, Result, anyhow};
use baml_cranelift::NativeObject;

const RUNTIME_LIB_ENV: &str = "BAML_RUNTIME_LIB";
pub(crate) const BOUNDARY_LIB_ENV: &str = "BAML_BOUNDARY_LIB";
const NATIVE_COMPILER_LIB_ENV: &str = "BAML_NATIVE_COMPILER_LIB";
const STD_LIB_DIR_ENV: &str = "BAML_NATIVE_STD_LIB_DIR";
const WASM_RUNTIME_LIB_ENV: &str = "BAML_WASM_RUNTIME_LIB";
const WASM_STD_LIB_DIR_ENV: &str = "BAML_WASM_STD_LIB_DIR";
const WASM_COMPILER_ENV: &str = "BAML_WASM_COMPILER";
const BAML_TOOLCHAIN_DIR_ENV: &str = "BAML_TOOLCHAIN_DIR";

/// Target triple for the WebAssembly backend.
pub const WASM_TARGET_TRIPLE: &str = "wasm32-unknown-unknown";
/// Filename of the lazy-loaded standalone `reflect.Package.compile` sidecar module.
pub const WASM_COMPILER_FILENAME: &str = "baml_wasm_compiler.wasm";

/// Exports pulled from `libbex2_wasm_runtime.a` when linking with `baml-lld -flavor wasm`.
pub const WASM_REQUIRED_EXPORTS: &[&str] = &[
    "baml_wasm_init",
    "baml_wasm_program_descriptor",
    "baml_wasm_register_program",
    "baml_wasm_program_info",
    "baml_wasm_call",
    "baml_wasm_poll",
    "baml_wasm_discard",
    "baml_wasm_tick",
    "baml_wasm_last_error",
    "baml_wasm_panic_message",
    "baml_wasm_alloc",
    "baml_wasm_free",
    "baml_wasm_complete",
];
const BAML_LLD_ENV: &str = "BAML_LLD";
const BAML_SYSROOT_ENV: &str = "BAML_SYSROOT";
const BAML_RUSTC_ENV: &str = "BAML_RUSTC";
const BAML_CC_ENV: &str = "BAML_CC";
const CC_ENV: &str = "CC";

/// Output artifact kind for native AOT linking (`baml pack --native [--shared]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeOutputKind {
    #[default]
    Executable,
    SharedLibrary,
}

/// C functions exported by a `--shared` boundary library (see `bex2_boundary/baml_lib.h`).
pub const BOUNDARY_EXPORTS: &[&str] = &[
    "baml_lib_init",
    "baml_lib_shutdown",
    "baml_lib_describe",
    "baml_lib_call",
    "baml_lib_call_sync",
    "baml_lib_take",
    "baml_lib_cancel",
    "baml_lib_wake_fd",
    "baml_lib_next_event",
    "baml_lib_stats",
    "baml_lib_release",
    "baml_lib_interface_digest",
    "baml_lib_host_reply",
    "baml_lib_reply_sync",
    "baml_lib_instantiate",
    "baml_lib_sysop_complete",
    // Bridge3 flat handle operations (Format v7)
    "baml_lib_last_error",
    "baml_lib_alloc",
    "baml_lib_alloc_typed",
    "baml_lib_instance_fields",
    "baml_lib_field_get",
    "baml_lib_field_set",
    "baml_lib_list_len",
    "baml_lib_list_get",
    "baml_lib_list_set",
    "baml_lib_list_insert",
    "baml_lib_list_push",
    "baml_lib_list_pop",
    "baml_lib_list_remove",
    "baml_lib_list_slice",
    "baml_lib_list_clear",
    "baml_lib_map_len",
    "baml_lib_map_has",
    "baml_lib_map_get",
    "baml_lib_map_set",
    "baml_lib_map_delete",
    "baml_lib_map_keys",
    "baml_lib_map_entries",
    "baml_lib_map_clear",
    "baml_lib_bytes_alloc",
    "baml_lib_bytes_len",
    "baml_lib_bytes_read_at",
    "baml_lib_bytes_write_at",
    "baml_lib_string_alloc",
    "baml_lib_string_len",
    "baml_lib_string_read_utf8",
    "baml_lib_bigint_from_words",
    "baml_lib_bigint_to_words",
    "baml_lib_tuple_len",
    "baml_lib_tuple_get",
    "baml_lib_tuple_elements",
    "baml_lib_handle_retain",
    "baml_lib_handle_kind",
    "baml_lib_handle_type_id",
    "baml_lib_handle_same",
    "baml_lib_handle_downgrade",
    "baml_lib_handle_upgrade",
    "baml_lib_handle_weak_release",
    "baml_lib_repr",
    "baml_lib_future_await",
    "baml_lib_future_cancel",
];

/// What the Rust code of a program adds to the link.
#[derive(Debug, Clone, Default)]
pub struct ExtraLinkInputs {
    /// Additional relocatable object files (e.g. boundary manifest `.o`/`.obj`).
    pub objects: Vec<PathBuf>,
    /// Additional static archives (e.g. `libprogram_<id>.a`).
    pub archives: Vec<PathBuf>,
    /// Native library search directories (`-L <dir>` / `/LIBPATH:<dir>`), from
    /// Cargo JSON `build-script-executed` `linked_paths`.
    pub lib_dirs: Vec<PathBuf>,
    /// macOS framework search directories (`-F <dir>`), from `framework=<dir>`
    /// entries in Cargo JSON `linked_paths`.
    pub framework_dirs: Vec<PathBuf>,
    /// Extra native link arguments parsed (quote-aware) from
    /// `rustc --print=native-static-libs`.
    pub native_static_libs: Vec<String>,
    /// Whether the linker and the sysroot that the environment names are for
    /// another target.
    pub ignore_env: bool,
}

/// Ambient toolchain discovery context shared across runtime, stdlib, LLD,
/// sysroot, and Rust SDK resolvers.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolchainEnv {
    pub toolchain_dir: Option<PathBuf>,
    pub exe_dir: Option<PathBuf>,
    pub baml_home: Option<PathBuf>,
    pub rustc_sysroot: Option<PathBuf>,
    pub host_triple: String,
    pub include_dev_fallback: bool,
}

impl ToolchainEnv {
    /// Capture toolchain discovery paths from the running process environment
    /// without spawning `rustc`.
    pub(crate) fn from_process() -> Self {
        let exe_dir = std::env::current_exe().ok().and_then(|exe| {
            let resolved = fs::canonicalize(&exe).unwrap_or(exe);
            resolved.parent().map(Path::to_path_buf)
        });
        Self {
            toolchain_dir: non_empty_os_var(BAML_TOOLCHAIN_DIR_ENV).map(PathBuf::from),
            exe_dir,
            baml_home: Some(baml_release::baml_home()),
            rustc_sysroot: None,
            host_triple: host_target_triple(),
            include_dev_fallback: true,
        }
    }

    fn with_rustc_sysroot(self) -> Self {
        self.with_rustc_sysroot_pref(false)
    }

    fn with_pinned_rustc_sysroot(self) -> Self {
        self.with_rustc_sysroot_pref(true)
    }

    fn with_rustc_sysroot_pref(mut self, prefer_pinned: bool) -> Self {
        if self.rustc_sysroot.is_none() {
            self.rustc_sysroot = query_rustc_sysroot(&self, prefer_pinned);
        }
        self
    }

    /// Candidate BAML toolchain root directories in priority order:
    /// 1. `$BAML_TOOLCHAIN_DIR`
    /// 2. `<exe_dir>/..` (installed toolchain sibling)
    /// 3. `$BAML_HOME/toolchains/<VER>`
    /// 4. `$BAML_HOME/toolchains/dev`
    pub(crate) fn toolchain_roots(&self) -> Vec<(String, PathBuf)> {
        let mut roots = Vec::new();
        let mut push_unique = |label: String, dir: PathBuf| {
            if !roots.iter().any(|(_, existing)| existing == &dir) {
                roots.push((label, dir));
            }
        };

        if let Some(dir) = &self.toolchain_dir {
            push_unique(format!("{BAML_TOOLCHAIN_DIR_ENV} toolchain"), dir.clone());
        }
        if let Some(parent) = self.exe_dir.as_deref().and_then(Path::parent) {
            push_unique(
                "toolchain beside executable".to_string(),
                parent.to_path_buf(),
            );
        }
        if let Some(home) = &self.baml_home {
            let ver = baml_version::CANONICAL_VERSION;
            push_unique(
                format!("BAML_HOME toolchain ({ver})"),
                home.join("toolchains").join(ver),
            );
            push_unique(
                "BAML_HOME dev toolchain".to_string(),
                home.join("toolchains").join("dev"),
            );
        }
        roots
    }

    /// Candidate toolchain library directories for `target_triple`, in priority order:
    /// `<toolchain_root>/lib/<target_triple>`, plus local dev `target/{debug,release}`
    /// fallbacks when `include_dev_fallback && target_triple == host_triple`.
    fn toolchain_lib_dirs(
        &self,
        target_triple: &str,
        include_dev_fallback: bool,
    ) -> Vec<(String, PathBuf)> {
        let mut dirs = Vec::new();
        let mut push_unique = |label: String, dir: PathBuf| {
            if !dirs.iter().any(|(_, existing)| existing == &dir) {
                dirs.push((label, dir));
            }
        };

        for (label, root) in self.toolchain_roots() {
            push_unique(label, root.join("lib").join(target_triple));
        }

        if include_dev_fallback && target_triple == self.host_triple {
            if let Some(dir) = self.exe_dir.as_deref() {
                if dir.file_name().is_some_and(|n| n == "deps")
                    && let Some(profile_dir) = dir.parent()
                {
                    push_unique("dev target dir".to_string(), profile_dir.to_path_buf());
                    if let Some(target_root) = profile_dir.parent() {
                        for alt in ["debug", "release"] {
                            push_unique(format!("dev target/{alt}"), target_root.join(alt));
                        }
                    }
                } else if let Some(target_root) = dir.parent()
                    && target_root.file_name().is_some_and(|n| n == "target")
                {
                    for alt in ["debug", "release"] {
                        push_unique(format!("dev target/{alt}"), target_root.join(alt));
                    }
                }
            }
            if let Some(manifest_dir) = option_env!("CARGO_MANIFEST_DIR")
                && let Some(workspace_root) =
                    Path::new(manifest_dir).parent().and_then(Path::parent)
            {
                for alt in ["debug", "release"] {
                    let candidate = workspace_root.join("target").join(alt);
                    if candidate.is_dir() {
                        push_unique(format!("workspace dev target/{alt}"), candidate);
                    }
                }
            }
        }

        dirs
    }

    fn find_target_lib(
        &self,
        filename: &str,
        target_triple: &str,
        env_var: &str,
        runtime_lib_dir: Option<&Path>,
        fallback_dirs: &[(String, PathBuf)],
    ) -> std::result::Result<PathBuf, Vec<String>> {
        let mut searched = vec![format!("environment variable `{env_var}` (not set)")];

        if let Some(dir) = runtime_lib_dir {
            let sibling = dir.join(filename);
            if sibling.is_file() {
                return Ok(sibling);
            }
            searched.push(format!(
                "sibling of runtime library (`{}`)",
                sibling.display()
            ));
        }

        if target_triple == self.host_triple {
            if let Some(dir) = &self.exe_dir {
                let sibling = dir.join(filename);
                if sibling.is_file() {
                    return Ok(sibling);
                }
                searched.push(format!(
                    "sibling of current executable (`{}`)",
                    sibling.display()
                ));
            }
        } else {
            searched.push(format!(
                "skipped host executable sibling because target `{target_triple}` differs from host `{}`",
                self.host_triple
            ));
        }

        for (label, dir) in fallback_dirs {
            let candidate = dir.join(filename);
            if candidate.is_file() {
                return Ok(candidate);
            }
            searched.push(format!("{label} (`{}`)", candidate.display()));
        }

        Err(searched)
    }

    /// Directory candidates containing prebuilt `libbex2_wasm_runtime.a` and `libstd_*.a`.
    fn wasm_lib_dirs(&self) -> Vec<(String, PathBuf)> {
        let mut dirs = Vec::new();
        let mut push_unique = |label: String, dir: PathBuf| {
            if !dirs.iter().any(|(_, existing)| existing == &dir) {
                dirs.push((label, dir));
            }
        };
        for (label, root) in self.toolchain_roots() {
            push_unique(label, root.join("lib").join(WASM_TARGET_TRIPLE));
        }
        if self.include_dev_fallback {
            if let Some(raw) = non_empty_os_var("CARGO_TARGET_DIR") {
                let wasm_root = PathBuf::from(raw).join(WASM_TARGET_TRIPLE);
                for prof in ["wasm-runtime", "release", "debug"] {
                    push_unique(
                        format!("CARGO_TARGET_DIR/{WASM_TARGET_TRIPLE}/{prof}"),
                        wasm_root.join(prof),
                    );
                }
            }
            if let Some(dir) = self.exe_dir.as_deref() {
                let target_root = if dir.file_name().is_some_and(|n| n == "deps") {
                    dir.parent().and_then(Path::parent)
                } else {
                    dir.parent()
                };
                let mut candidate_roots = Vec::new();
                if let Some(root) = target_root {
                    candidate_roots.push(root);
                    // When the host CLI itself was built with `--target <host-triple>`,
                    // `exe_dir` is `target/<host-triple>/<profile>` (or `.../deps`),
                    // while `build-wasm-libs.sh` writes to `target/wasm32-unknown-unknown`.
                    if root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(looks_like_target_triple)
                        && let Some(grandparent) = root.parent()
                    {
                        candidate_roots.push(grandparent);
                    }
                }
                for root in candidate_roots {
                    let wasm_root = root.join(WASM_TARGET_TRIPLE);
                    for prof in ["wasm-runtime", "release", "debug"] {
                        push_unique(
                            format!("dev target/{WASM_TARGET_TRIPLE}/{prof}"),
                            wasm_root.join(prof),
                        );
                    }
                }
            }
        }
        dirs
    }
}

/// Resolve the prebuilt wasm32 runtime archive (`libbex2_wasm_runtime.a`).
///
/// An installed toolchain does not bundle `lib/wasm32-unknown-unknown/` by
/// default. When missing on an installed toolchain (detected by
/// `<toolchain>/VERSION`), the `wasm32-unknown-unknown` library archive is
/// fetched once from the matching release manifest and installed atomically
/// into `<toolchain>/lib/wasm32-unknown-unknown/`.
pub fn resolve_wasm_runtime_lib(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        anyhow::bail!(
            "specified wasm runtime archive `{}` does not exist",
            p.display()
        );
    }
    let env_val = non_empty_os_var(WASM_RUNTIME_LIB_ENV);
    if let Some(raw) = &env_val {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Ok(p);
        }
        anyhow::bail!(
            "wasm runtime archive `{}` (from `{WASM_RUNTIME_LIB_ENV}`) does not exist",
            p.display()
        );
    }
    let env = ToolchainEnv::from_process();
    let not_found = match resolve_wasm_runtime_lib_in(&env) {
        Ok(path) => return Ok(path),
        Err(err) => err,
    };
    let Some(toolchain_root) = installed_toolchain_root(&env) else {
        return Err(not_found);
    };
    fetch_release_target_libs(&toolchain_root, WASM_TARGET_TRIPLE).map_err(|fetch_err| {
        not_found.context(format!(
            "could not download WebAssembly libraries for `{WASM_TARGET_TRIPLE}` from the \
             {} release: {fetch_err:#}",
            baml_version::CANONICAL_VERSION
        ))
    })?;
    resolve_wasm_runtime_lib_in(&env)
}

fn resolve_wasm_runtime_lib_in(env: &ToolchainEnv) -> Result<PathBuf> {
    let mut searched = Vec::new();
    for (label, dir) in env.wasm_lib_dirs() {
        let cand = dir.join("libbex2_wasm_runtime.a");
        if cand.is_file() {
            return Ok(cand);
        }
        searched.push(format!("  - {label}: {}", cand.display()));
    }
    anyhow::bail!(
        "could not locate prebuilt wasm32 runtime archive `libbex2_wasm_runtime.a`.\n\
         Install the wasm32 target libraries under `<toolchain>/lib/{WASM_TARGET_TRIPLE}`, \
         build them from a source checkout with `python3 scripts/baml-native-toolchain build-libs --out <dir> --target {WASM_TARGET_TRIPLE}`, \
         or point `{WASM_RUNTIME_LIB_ENV}` at the archive.\nSearched:\n{}",
        searched.join("\n")
    );
}

/// Resolve the standalone wasm32 `reflect.Package.compile` sidecar module
/// (`baml_wasm_compiler.wasm`), bundled inside `lib/wasm32-unknown-unknown/`.
///
/// Only called when a Wasm build/run reaches `reflect.Package.compile`; normal
/// programs filter it out completely. When missing on an installed toolchain,
/// lazily fetches the `wasm32-unknown-unknown` target archive once.
pub fn resolve_wasm_compiler() -> Result<PathBuf> {
    if let Some(raw) = non_empty_os_var(WASM_COMPILER_ENV) {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Ok(p);
        }
        anyhow::bail!(
            "wasm compiler sidecar `{}` (from `{WASM_COMPILER_ENV}`) does not exist",
            p.display()
        );
    }
    let env = ToolchainEnv::from_process();
    let not_found = match resolve_wasm_compiler_in(&env) {
        Ok(path) => return Ok(path),
        Err(err) => err,
    };
    let Some(toolchain_root) = installed_toolchain_root(&env) else {
        return Err(not_found);
    };
    fetch_release_target_libs(&toolchain_root, WASM_TARGET_TRIPLE).map_err(|fetch_err| {
        not_found.context(format!(
            "could not download WebAssembly libraries for `{WASM_TARGET_TRIPLE}` from the \
             {} release: {fetch_err:#}",
            baml_version::CANONICAL_VERSION
        ))
    })?;
    resolve_wasm_compiler_in(&env)
}

fn resolve_wasm_compiler_in(env: &ToolchainEnv) -> Result<PathBuf> {
    let mut searched = Vec::new();
    if let Some(explicit_dir) = non_empty_os_var(WASM_STD_LIB_DIR_ENV) {
        let cand = PathBuf::from(explicit_dir).join(WASM_COMPILER_FILENAME);
        if cand.is_file() {
            return Ok(cand);
        }
        searched.push(format!("  - {WASM_STD_LIB_DIR_ENV}: {}", cand.display()));
    }
    for (label, dir) in env.wasm_lib_dirs() {
        let cand = dir.join(WASM_COMPILER_FILENAME);
        if cand.is_file() {
            return Ok(cand);
        }
        searched.push(format!("  - {label}: {}", cand.display()));
    }
    anyhow::bail!(
        "could not locate prebuilt wasm32 compiler sidecar `{WASM_COMPILER_FILENAME}` \
         (required because this program uses `reflect.Package.compile`).\n\
         Install the wasm32 target libraries under `<toolchain>/lib/{WASM_TARGET_TRIPLE}`, \
         build them from a source checkout with `python3 scripts/baml-native-toolchain build-libs --out <dir> --target {WASM_TARGET_TRIPLE}`, \
         or point `{WASM_COMPILER_ENV}` at `{WASM_COMPILER_FILENAME}`.\nSearched:\n{}",
        searched.join("\n")
    );
}

/// Resolve prebuilt wasm32 `libstd_<crate>.a` archives for `needed_crates`.
pub fn resolve_wasm_std_libs<'a>(
    needed_crates: impl IntoIterator<Item = &'a str>,
    explicit_dir: Option<&Path>,
    runtime_lib: &Path,
) -> Result<Vec<PathBuf>> {
    let crates: Vec<&'a str> = needed_crates.into_iter().collect();
    if crates.is_empty() {
        return Ok(Vec::new());
    }
    let search_dir = if let Some(d) = explicit_dir {
        d.to_path_buf()
    } else if let Some(raw) = non_empty_os_var(WASM_STD_LIB_DIR_ENV) {
        PathBuf::from(raw)
    } else {
        runtime_lib
            .parent()
            .ok_or_else(|| anyhow!("wasm runtime archive has no parent directory"))?
            .to_path_buf()
    };
    let mut out = Vec::with_capacity(crates.len());
    for crate_name in crates {
        let fname = format!("lib{crate_name}.a");
        let cand = search_dir.join(&fname);
        if !cand.is_file() {
            anyhow::bail!(
                "missing prebuilt wasm32 stdlib archive `{}` in `{}`.\n\
                 Install the wasm32 target libraries under `<toolchain>/lib/{WASM_TARGET_TRIPLE}`, \
                 build them from a source checkout with `./scripts/build-wasm-libs.sh`, \
                 or set `{WASM_STD_LIB_DIR_ENV}`.",
                fname,
                search_dir.display()
            );
        }
        out.push(cand);
    }
    Ok(out)
}

/// Links a relocatable `program.o` (emitted by `baml_wasm::compile_object`) with
/// `libbex2_wasm_runtime.a`, optional BEP-092 user umbrella archive(s), and
/// reachable `libstd_*.a` archives via `baml-lld -flavor wasm --gc-sections`.
#[allow(clippy::too_many_arguments)]
pub fn link_wasm_artifact(
    wasm_obj: &baml_wasm::WasmObject,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    extras: &ExtraLinkInputs,
    output_wasm: &Path,
    strip: bool,
    run_wasm_opt: bool,
    export_runtime_for_dynamic: bool,
    dynamic_std_exports: &[String],
) -> Result<()> {
    let lld = resolve_baml_lld()?;
    let tmp = tempfile::Builder::new()
        .prefix("baml-wasm-link-")
        .tempdir()
        .context("failed to create temporary directory for wasm linking")?;
    let obj_path = tmp.path().join("program.o");
    fs::write(&obj_path, &wasm_obj.bytes)
        .with_context(|| format!("failed to write {}", obj_path.display()))?;

    let pre_opt_path = if run_wasm_opt {
        tmp.path().join("linked.wasm")
    } else {
        output_wasm.to_path_buf()
    };
    if let Some(parent) = pre_opt_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut args: Vec<OsString> = vec![
        OsString::from("-flavor"),
        OsString::from("wasm"),
        OsString::from("--gc-sections"),
        OsString::from("--no-entry"),
        OsString::from("--export-table"),
        OsString::from("--growable-table"),
        OsString::from("--stack-first"),
        OsString::from("-z"),
        // 1 MiB Rust/C call stack (wasm32 default): compiled BAML frames run on
        // heap-allocated `BexTaskStack`s rather than the linear-memory C stack,
        // keeping per-instance memory low for 128 MiB Cloudflare Workers isolates.
        OsString::from("stack-size=1048576"),
    ];
    if strip {
        args.push(OsString::from("-O2"));
        args.push(OsString::from("--lto-O2"));
        args.push(OsString::from("--lto-partitions=1"));
        args.push(OsString::from("--strip-all"));
    }
    for exp in WASM_REQUIRED_EXPORTS {
        args.push(OsString::from(format!("--export={exp}")));
    }
    if export_runtime_for_dynamic {
        args.push(OsString::from("--export=baml_wasm_worker_addr"));
        args.push(OsString::from("--export=baml_wasm_close"));
        for sym in baml_wasm::dynamic_host_runtime_exports() {
            args.push(OsString::from(format!("--export={sym}")));
        }
        for sym in dynamic_std_exports {
            args.push(OsString::from(format!("--export={sym}")));
        }
    }
    args.push(safe_linker_path(&obj_path, false).into_os_string());
    args.push(safe_linker_path(runtime_lib, false).into_os_string());
    for archive in &extras.archives {
        args.push(safe_linker_path(archive, false).into_os_string());
    }
    for dir in &extras.lib_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }
    for arg in unwrap_wl_tokens(&extras.native_static_libs) {
        if !arg.is_empty() {
            args.push(OsString::from(arg));
        }
    }
    for std_lib in std_libs {
        args.push(safe_linker_path(std_lib, false).into_os_string());
    }
    args.push(OsString::from("-o"));
    args.push(safe_linker_path(&pre_opt_path, false).into_os_string());

    let mut cmd = Command::new(&lld);
    prepend_rust_lld_dll_dir(&mut cmd, &lld);
    let out = cmd
        .args(&args)
        .output()
        .with_context(|| format!("failed to invoke `{}` for wasm linking", lld.display()))?;
    if !out.status.success() {
        anyhow::bail!(
            "wasm linking failed (`{}` exited with {}):\n{}",
            lld.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim_end()
        );
    }
    verify_wasm_module_file(&pre_opt_path, &lld.display().to_string())?;

    if run_wasm_opt {
        let wasm_opt = find_executable_in_path("wasm-opt").ok_or_else(|| {
            anyhow!(
                "`--wasm-opt` was requested, but `wasm-opt` was not found on PATH (install Binaryen)"
            )
        })?;
        if let Some(parent) = output_wasm.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let opt_out = Command::new(&wasm_opt)
            .args([
                "-Os",
                "--enable-multivalue",
                "--enable-tail-call",
                "--enable-bulk-memory",
                "--enable-sign-ext",
                "--enable-mutable-globals",
                "--enable-nontrapping-float-to-int",
            ])
            .arg(&pre_opt_path)
            .arg("-o")
            .arg(output_wasm)
            .output()
            .with_context(|| format!("failed to invoke `{}`", wasm_opt.display()))?;
        if !opt_out.status.success() {
            anyhow::bail!(
                "`wasm-opt` failed ({}):\n{}",
                opt_out.status,
                String::from_utf8_lossy(&opt_out.stderr).trim_end()
            );
        }
        verify_wasm_module_file(output_wasm, "wasm-opt")?;
    }
    Ok(())
}

/// Verifies that an external linker or optimizer produced a valid, non-empty
/// WebAssembly binary exporting linear `memory` and all `WASM_REQUIRED_EXPORTS`
/// before publishing or replacing an existing artifact.
fn verify_wasm_module_file(path: &Path, tool: &str) -> Result<()> {
    let bytes = fs::read(path).with_context(|| {
        format!(
            "`{tool}` exited successfully but did not create `{}`",
            path.display()
        )
    })?;
    baml_wasm::validate_module_exports(&bytes, WASM_REQUIRED_EXPORTS).map_err(|err| {
        anyhow!(
            "`{tool}` exited successfully but `{}` failed WebAssembly validation: {err}",
            path.display()
        )
    })
}

/// Format a list of searched filesystem locations as indented bullet points.
pub(crate) fn format_searched(entries: &[String]) -> String {
    entries
        .iter()
        .map(|entry| format!("  - {entry}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Full Windows MSVC static library list required by `std` + `bex2_runtime`
/// (matching `rustc --print=native-static-libs` on `*-pc-windows-msvc`).
const MSVC_SYSTEM_LIBS: &[&str] = &[
    "ws2_32.lib",
    "bcrypt.lib",
    "ntdll.lib",
    "userenv.lib",
    "advapi32.lib",
    "kernel32.lib",
    "msvcrt.lib",
    "vcruntime.lib",
    "ucrt.lib",
    "legacy_stdio_definitions.lib",
    "synchronization.lib",
];

/// Additional Windows MSVC system libraries required when linking async I/O
/// stdlib crates (`rustls-platform-verifier` / `aws-lc-rs`).
const MSVC_IO_SYSTEM_LIBS: &[&str] = &["crypt32.lib", "secur32.lib", "ncrypt.lib"];

/// Static library filename for the boundary archive on `target_triple`.
pub(crate) fn boundary_lib_filename(target_triple: &str) -> &'static str {
    if is_windows_msvc(target_triple) {
        "bex2_boundary.lib"
    } else {
        "libbex2_boundary.a"
    }
}

/// Discover the prebuilt `bex2_boundary` static library (`libbex2_boundary.a` /
/// `bex2_boundary.lib`, built with `--features library`) for `baml build --shared`.
pub(crate) fn resolve_boundary_lib(
    explicit: Option<&Path>,
    runtime_lib: Option<&Path>,
    target_triple: &str,
) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return validate_static_lib_file(
            path,
            "boundary library",
            "--boundary-lib",
            "cargo build -p bex2_boundary --features library",
        );
    }
    if let Some(raw) = non_empty_os_var(BOUNDARY_LIB_ENV) {
        let path = PathBuf::from(raw);
        return validate_static_lib_file(
            &path,
            "boundary library",
            BOUNDARY_LIB_ENV,
            "cargo build -p bex2_boundary --features library",
        );
    }
    let filename = boundary_lib_filename(target_triple);
    let env = ToolchainEnv::from_process();
    let fallback_dirs = env.toolchain_lib_dirs(target_triple, env.include_dev_fallback);
    match env.find_target_lib(
        filename,
        target_triple,
        BOUNDARY_LIB_ENV,
        runtime_lib.and_then(Path::parent),
        &fallback_dirs,
    ) {
        Ok(path) => Ok(path),
        Err(searched) => {
            let searched_list = format_searched(&searched);
            anyhow::bail!(
                "boundary library not found: could not locate `{filename}` for target `{target_triple}`.\n\
                 Searched:\n\
                 {searched_list}\n\
                 Build it with `cargo build -p bex2_boundary --features library`, \
                 or pass its path via `--boundary-lib <PATH>` or `{BOUNDARY_LIB_ENV}=<PATH>`."
            )
        }
    }
}

/// Static library filename for the runtime archive on `target_triple`.
pub(crate) fn runtime_lib_filename(target_triple: &str) -> &'static str {
    if target_triple == WASM_TARGET_TRIPLE {
        "libbex2_wasm_runtime.a"
    } else if is_windows_msvc(target_triple) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    }
}

/// Static library filename for a native Rust staticlib crate (e.g. `std_fs`) on
/// `target_triple`.
pub(crate) fn std_lib_filename(crate_name: &str, target_triple: &str) -> String {
    if is_windows_msvc(target_triple) {
        format!("{crate_name}.lib")
    } else {
        format!("lib{crate_name}.a")
    }
}

/// Host target triple in canonical BAML release format, falling back to
/// Cranelift's `TargetTriple::host()` on non-release host platforms.
pub fn host_target_triple() -> String {
    baml_release::release_host_target_triple()
        .map(str::to_string)
        .unwrap_or_else(|_| baml_cranelift::TargetTriple::host().0)
}

/// Discover the prebuilt `bex2_runtime` static library (`libbex2_runtime.a` /
/// `bex2_runtime.lib`) for `target_triple`.
///
/// An installed toolchain carries only its own host's archives. When building
/// for another release target, the missing `lib/<target>/` directory is
/// fetched once from that target's release archive and kept beside the host's.
pub(crate) fn resolve_runtime_lib(
    explicit: Option<&Path>,
    target_triple: &str,
    ignore_env: bool,
) -> Result<PathBuf> {
    let env_val = target_os_var(RUNTIME_LIB_ENV, ignore_env);
    let env = ToolchainEnv::from_process();
    let not_found = match resolve_runtime_lib_in(&env, explicit, env_val.as_deref(), target_triple)
    {
        Ok(path) => return Ok(path),
        Err(err) => err,
    };
    if explicit.is_some() || env_val.is_some() || target_triple == env.host_triple {
        return Err(not_found);
    }
    let Some(toolchain_root) = installed_toolchain_root(&env) else {
        return Err(not_found);
    };
    fetch_release_target_libs(&toolchain_root, target_triple).map_err(|fetch_err| {
        not_found.context(format!(
            "could not download native libraries for `{target_triple}` from the \
             {} release: {fetch_err:#}",
            baml_version::CANONICAL_VERSION
        ))
    })?;
    resolve_runtime_lib_in(&env, None, None, target_triple)
}

/// The root of the installed toolchain this executable runs from
/// (`$BAML_HOME/toolchains/<VER>`), recognised by the `VERSION` file the
/// installer writes. Development builds have none and never download.
fn installed_toolchain_root(env: &ToolchainEnv) -> Option<PathBuf> {
    let root = env.exe_dir.as_deref()?.parent()?;
    let version = fs::read_to_string(root.join("VERSION")).ok()?;
    (version.trim() == baml_version::CANONICAL_VERSION).then(|| root.to_path_buf())
}

/// Download `lib/<target_triple>/` from the matching release toolchain archive
/// into `<toolchain_root>/lib/<target_triple>/`, atomically.
#[allow(clippy::print_stderr)]
fn fetch_release_target_libs(toolchain_root: &Path, target_triple: &str) -> Result<PathBuf> {
    baml_release::validate_target_lib_triple(target_triple)?;
    let kind = if target_triple == WASM_TARGET_TRIPLE {
        "WebAssembly"
    } else {
        "native"
    };
    eprintln!(
        "  Downloading {kind} runtime for {target_triple} ({})",
        baml_version::CANONICAL_VERSION
    );
    let fetcher = baml_release::Fetcher::from_toolchain_manifest(baml_release::ReleaseSpec {
        version: baml_version::CANONICAL_VERSION.to_string(),
        target: target_triple.to_string(),
    })
    .map_err(|err| anyhow!("{err}"))?;
    let prefix = format!("lib/{target_triple}");
    let files = fetcher.fetch_dir(&prefix).map_err(|err| anyhow!("{err}"))?;
    let runtime_name = runtime_lib_filename(target_triple);
    if !files
        .iter()
        .any(|(rel, bytes)| rel == Path::new(runtime_name) && !bytes.is_empty())
    {
        anyhow::bail!(
            "downloaded archive for `{target_triple}` did not contain `{prefix}/{runtime_name}`"
        );
    }
    install_target_lib_files(toolchain_root, target_triple, &files)
}

fn install_target_lib_files(
    toolchain_root: &Path,
    target_triple: &str,
    files: &[(PathBuf, Vec<u8>)],
) -> Result<PathBuf> {
    let lib_root = toolchain_root.join("lib");
    fs::create_dir_all(&lib_root)
        .with_context(|| format!("failed to create {}", lib_root.display()))?;
    let staging = tempfile::Builder::new()
        .prefix(&format!(".{target_triple}."))
        .tempdir_in(&lib_root)
        .with_context(|| {
            format!(
                "failed to create staging directory in {}",
                lib_root.display()
            )
        })?;
    for (relative, bytes) in files {
        let path = staging.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        fs::write(&path, bytes).with_context(|| format!("failed to write {}", path.display()))?;
    }
    let lock_path = lib_root.join(format!(".{target_triple}.install.lock"));
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("failed to open lock file {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("failed to lock {}", lock_path.display()))?;

    let destination = lib_root.join(target_triple);
    let runtime_name = runtime_lib_filename(target_triple);
    let mut backup: Option<PathBuf> = None;
    if destination.exists() {
        if destination.join(runtime_name).is_file() {
            return Ok(destination);
        }
        // Clean up an empty or partial directory left behind by an interrupted
        // or older install by moving it aside before renaming `staging` in.
        let backup_path = lib_root.join(format!(
            ".{target_triple}.{}.{}.backup",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        if fs::rename(&destination, &backup_path).is_ok() {
            backup = Some(backup_path);
        }
    }
    match fs::rename(staging.path(), &destination) {
        Ok(()) => {
            // The directory now lives at `destination`; keep `TempDir` from
            // deleting it.
            let _ = staging.keep();
            if let Some(old) = backup {
                let _ = fs::remove_dir_all(old);
            }
        }
        // A concurrent build installed the same files first.
        Err(_) if destination.join(runtime_name).is_file() => {
            if let Some(old) = backup {
                let _ = fs::remove_dir_all(old);
            }
        }
        Err(err) => {
            if let Some(old) = backup {
                let _ = fs::rename(&old, &destination);
            }
            return Err(err).with_context(|| {
                format!(
                    "failed to install native libraries at {}",
                    destination.display()
                )
            });
        }
    }
    drop(lock_file);
    Ok(destination)
}

fn resolve_runtime_lib_in(
    env: &ToolchainEnv,
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    target_triple: &str,
) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return validate_static_lib_file(
            path,
            "runtime library",
            "--runtime-lib",
            "cargo build -p bex2_runtime --features entry",
        );
    }
    if let Some(raw) = env_val {
        let path = PathBuf::from(raw);
        return validate_static_lib_file(
            &path,
            "runtime library",
            RUNTIME_LIB_ENV,
            "cargo build -p bex2_runtime --features entry",
        );
    }

    let filename = runtime_lib_filename(target_triple);
    let fallback_dirs = env.toolchain_lib_dirs(target_triple, env.include_dev_fallback);
    match env.find_target_lib(
        filename,
        target_triple,
        RUNTIME_LIB_ENV,
        None,
        &fallback_dirs,
    ) {
        Ok(path) => Ok(path),
        Err(searched) => {
            let searched_list = format_searched(&searched);
            anyhow::bail!(
                "could not locate `{filename}` for target `{target_triple}`.\n\
                 Searched:\n\
                 {searched_list}\n\
                 Build the static runtime with `cargo build -p bex2_runtime --features entry`, \
                 or pass its path via `--runtime-lib <PATH>` or `{RUNTIME_LIB_ENV}=<PATH>`."
            )
        }
    }
}

/// Discover the prebuilt native dynamic-compiler static archive
/// (`libbaml_native_compiler.a` / `baml_native_compiler.lib`).
///
/// Only called when `NativeObject::reaches_runtime_compile` is `true`, so
/// ordinary native binaries link zero bytes of compiler code.
pub(crate) fn resolve_native_compiler_lib(
    runtime_lib: &Path,
    target_triple: &str,
    ignore_env: bool,
) -> Result<PathBuf> {
    let env_val = target_os_var(NATIVE_COMPILER_LIB_ENV, ignore_env);
    let env = ToolchainEnv::from_process();
    if let Some(raw) = env_val {
        let path = PathBuf::from(raw);
        return validate_static_lib_file(
            &path,
            "native compiler library",
            NATIVE_COMPILER_LIB_ENV,
            "cargo build -p baml_native_compiler",
        );
    }
    let filename = std_lib_filename("baml_native_compiler", target_triple);
    let fallback_dirs = env.toolchain_lib_dirs(target_triple, env.include_dev_fallback);
    match env.find_target_lib(
        &filename,
        target_triple,
        NATIVE_COMPILER_LIB_ENV,
        runtime_lib.parent(),
        &fallback_dirs,
    ) {
        Ok(path) => Ok(path),
        Err(searched) => {
            let searched_list = format_searched(&searched);
            anyhow::bail!(
                "program uses `reflect.Package.compile`, but could not locate `{filename}` for target `{target_triple}`.\n\
                 Searched:\n\
                 {searched_list}\n\
                 Build the static archive with `cargo build -p baml_native_compiler`, \
                 or set `{NATIVE_COMPILER_LIB_ENV}=<PATH>`."
            )
        }
    }
}

/// Directories that [`resolve_std_libs`] searches for native stdlib archives
/// in precedence order.
pub(crate) fn std_lib_search_dirs(
    explicit_dir: Option<&Path>,
    runtime_lib_dir: Option<&Path>,
    target_triple: &str,
) -> Vec<PathBuf> {
    let env_dir = non_empty_os_var(STD_LIB_DIR_ENV);
    if let Some(dir) = explicit_dir
        .map(Path::to_path_buf)
        .or_else(|| env_dir.map(PathBuf::from))
    {
        return vec![dir];
    }
    let env = ToolchainEnv::from_process();
    let mut dirs = Vec::new();
    let mut push_unique = |dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(dir) = runtime_lib_dir {
        push_unique(dir.to_path_buf());
    }
    if target_triple == env.host_triple
        && let Some(dir) = &env.exe_dir
    {
        push_unique(dir.clone());
    }
    for (_, dir) in env.toolchain_lib_dirs(target_triple, env.include_dev_fallback) {
        push_unique(dir);
    }
    dirs
}

/// Discover the prebuilt static archives for every required native Rust stdlib
/// crate in `needed_crates` (`lib<crate>.a` / `<crate>.lib`).
pub(crate) fn resolve_std_libs<'a>(
    needed_crates: impl IntoIterator<Item = &'a str>,
    explicit_dir: Option<&Path>,
    runtime_lib: &Path,
    target_triple: &str,
    ignore_env: bool,
) -> Result<Vec<PathBuf>> {
    let crates: Vec<&str> = needed_crates.into_iter().collect();
    if crates.is_empty() {
        return Ok(Vec::new());
    }
    let env_dir = target_os_var(STD_LIB_DIR_ENV, ignore_env);
    let env = ToolchainEnv::from_process();
    resolve_std_libs_in(
        &env,
        &crates,
        explicit_dir,
        env_dir.as_deref(),
        runtime_lib.parent(),
        target_triple,
    )
}

fn resolve_std_libs_in(
    env: &ToolchainEnv,
    needed_crates: &[&str],
    explicit_dir: Option<&Path>,
    env_dir: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    target_triple: &str,
) -> Result<Vec<PathBuf>> {
    if needed_crates.is_empty() {
        return Ok(Vec::new());
    }

    let override_dir = explicit_dir
        .map(|d| (d.to_path_buf(), "--std-lib-dir"))
        .or_else(|| env_dir.map(|raw| (PathBuf::from(raw), STD_LIB_DIR_ENV)));
    if let Some((dir, source)) = override_dir {
        validate_std_lib_dir(&dir, source)?;
        return needed_crates
            .iter()
            .map(|crate_name| {
                let path = dir.join(std_lib_filename(crate_name, target_triple));
                validate_static_lib_file(
                    &path,
                    &format!("stdlib archive for `{crate_name}`"),
                    source,
                    &format!("cargo build -p {crate_name}"),
                )
            })
            .collect();
    }

    let fallback_dirs = env.toolchain_lib_dirs(target_triple, env.include_dev_fallback);
    let mut resolved = Vec::with_capacity(needed_crates.len());
    for crate_name in needed_crates {
        let filename = std_lib_filename(crate_name, target_triple);
        match env.find_target_lib(
            &filename,
            target_triple,
            STD_LIB_DIR_ENV,
            runtime_lib_dir,
            &fallback_dirs,
        ) {
            Ok(path) => resolved.push(path),
            Err(searched) => {
                let searched_list = format_searched(&searched);
                anyhow::bail!(
                    "program requires native stdlib crate `{crate_name}`, but could not locate `{filename}` for target `{target_triple}`.\n\
                     Searched:\n\
                     {searched_list}\n\
                     Build the static archive with `cargo build -p {crate_name}`, \
                     or pass its directory via `--std-lib-dir <DIR>` or `{STD_LIB_DIR_ENV}=<DIR>`."
                );
            }
        }
    }

    Ok(resolved)
}

fn validate_std_lib_dir(dir: &Path, source: &str) -> Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    if dir.exists() {
        anyhow::bail!(
            "stdlib library path `{}` (from `{source}`) is not a directory",
            dir.display()
        );
    }
    anyhow::bail!(
        "stdlib library directory not found at `{}` (from `{source}`).",
        dir.display()
    )
}

fn validate_static_lib_file(
    path: &Path,
    kind: &str,
    source: &str,
    build_cmd: &str,
) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if path.is_dir() {
        anyhow::bail!(
            "{kind} path `{}` (from `{source}`) is a directory, not a static library file",
            path.display()
        );
    }
    anyhow::bail!(
        "{kind} not found at `{}` (from `{source}`). \
         Build it with `{build_cmd}` or verify the path.",
        path.display()
    )
}

/// Resolve the bundled or rustup `baml-lld` (`rust-lld`) linker executable.
pub(crate) fn resolve_baml_lld() -> Result<PathBuf> {
    let env_val = non_empty_os_var(BAML_LLD_ENV);
    let mut env = ToolchainEnv::from_process();
    if env_val.is_none() {
        env = env.with_pinned_rustc_sysroot();
    }
    resolve_baml_lld_in(&env, env_val.as_deref())
}

fn resolve_baml_lld_in(env: &ToolchainEnv, env_val: Option<&OsStr>) -> Result<PathBuf> {
    if let Some(raw) = env_val {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Ok(path);
        }
        if path.components().count() == 1
            && let Some(name) = path.to_str()
            && let Some(found) = find_executable_in_path(name)
        {
            return Ok(found);
        }
        anyhow::bail!(
            "linker `{}` (from `{BAML_LLD_ENV}`) was not found.",
            path.display()
        );
    }

    let baml_lld_name = format!("baml-lld{}", std::env::consts::EXE_SUFFIX);
    let rust_lld_name = format!("rust-lld{}", std::env::consts::EXE_SUFFIX);
    let mut searched = vec![format!("environment variable `{BAML_LLD_ENV}` (not set)")];
    let mut checked = HashSet::new();

    let mut try_candidate = |label: String, candidate: PathBuf| -> Option<PathBuf> {
        if !checked.insert(candidate.clone()) {
            return None;
        }
        if candidate.is_file() {
            return Some(candidate);
        }
        searched.push(format!("{label} (`{}`)", candidate.display()));
        None
    };

    if let Some(tc) = &env.toolchain_dir
        && let Some(found) = try_candidate(
            format!("{BAML_TOOLCHAIN_DIR_ENV} bin"),
            tc.join("bin").join(&baml_lld_name),
        )
    {
        return Ok(found);
    }
    if let Some(dir) = &env.exe_dir
        && let Some(found) =
            try_candidate("beside executable".to_string(), dir.join(&baml_lld_name))
    {
        return Ok(found);
    }
    for (label, root) in env.toolchain_roots() {
        if let Some(found) = try_candidate(label, root.join("bin").join(&baml_lld_name)) {
            return Ok(found);
        }
    }

    if let Some(sysroot) = &env.rustc_sysroot {
        let host_candidate = sysroot
            .join("lib")
            .join("rustlib")
            .join(&env.host_triple)
            .join("bin")
            .join(&rust_lld_name);
        if host_candidate.is_file() {
            return Ok(host_candidate);
        }
        searched.push(format!(
            "rustup sysroot `rust-lld` (`{}`)",
            host_candidate.display()
        ));

        let rustlib_dir = sysroot.join("lib").join("rustlib");
        if let Ok(entries) = fs::read_dir(&rustlib_dir) {
            let mut extra_candidates: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin").join(&rust_lld_name))
                .filter(|p| p != &host_candidate && p.is_file())
                .collect();
            extra_candidates.sort();
            if let Some(found) = extra_candidates.into_iter().next() {
                return Ok(found);
            }
        }
    }

    for name in ["baml-lld", "ld.lld"] {
        if let Some(found) = find_executable_in_path(name) {
            return Ok(found);
        }
        searched.push(format!("`{name}` on PATH"));
    }

    let searched_list = format_searched(&searched);
    anyhow::bail!(
        "could not locate `rust-lld` or `ld.lld` for native cross-linking.\n\
         Searched:\n\
         {searched_list}\n\
         Install Rust via https://rustup.rs (which bundles `rust-lld`), install `lld` \
         on PATH (e.g. `apt install lld` or `brew install lld`), or set `{BAML_LLD_ENV}=<PATH>`."
    )
}

/// If `lld_path` is rustup's `rust-lld` (`<sysroot>/lib/rustlib/<host>/bin/rust-lld[.exe]`),
/// return `<sysroot>`.
#[cfg(any(windows, target_os = "macos", test))]
fn rust_lld_sysroot_dir(lld_path: &Path) -> Option<PathBuf> {
    let bin_dir = lld_path.parent()?;
    if bin_dir.file_name() != Some(OsStr::new("bin")) {
        return None;
    }
    let host_dir = bin_dir.parent()?;
    let rustlib_dir = host_dir.parent()?;
    if rustlib_dir.file_name() != Some(OsStr::new("rustlib")) {
        return None;
    }
    let lib_dir = rustlib_dir.parent()?;
    if lib_dir.file_name() != Some(OsStr::new("lib")) {
        return None;
    }
    Some(lib_dir.parent()?.to_path_buf())
}

/// If `lld_path` is rustup's `rust-lld` (`<sysroot>/lib/rustlib/<host>/bin/rust-lld[.exe]`),
/// return `<sysroot>/bin` when it exists. On Windows, `rust-lld.exe` dynamically loads
/// LLVM/rustc DLLs from `<sysroot>/bin`, which must be on `PATH` when invoked directly.
#[cfg(any(windows, test))]
fn rust_lld_dll_dir(lld_path: &Path) -> Option<PathBuf> {
    let sysroot_bin = rust_lld_sysroot_dir(lld_path)?.join("bin");
    sysroot_bin.is_dir().then_some(sysroot_bin)
}

/// If `lld_path` is rustup's `rust-lld` (`<sysroot>/lib/rustlib/<host>/bin/rust-lld`),
/// return `<sysroot>/lib` when it exists. On macOS (e.g. minimal Rust 1.98+ toolchains),
/// `rust-lld` links `@rpath/libLLVM.dylib` which lives in `<sysroot>/lib` rather than
/// `<sysroot>/lib/rustlib/<host>/lib`, so `DYLD_FALLBACK_LIBRARY_PATH` must include it
/// when invoked outside Cargo.
#[cfg(any(target_os = "macos", test))]
fn rust_lld_dylib_dir(lld_path: &Path) -> Option<PathBuf> {
    let sysroot_lib = rust_lld_sysroot_dir(lld_path)?.join("lib");
    sysroot_lib.is_dir().then_some(sysroot_lib)
}

/// Ensures rustup's `rust-lld` can locate its LLVM/rustc shared libraries when invoked
/// directly outside Cargo:
/// - Windows: prepends `<sysroot>/bin` to `PATH`.
/// - macOS: prepends `<sysroot>/lib` to `DYLD_FALLBACK_LIBRARY_PATH`.
fn prepend_rust_lld_dll_dir(cmd: &mut Command, lld_path: &Path) {
    #[cfg(windows)]
    if let Some(dll_dir) = rust_lld_dll_dir(lld_path) {
        let mut paths = vec![dll_dir];
        if let Some(existing) = non_empty_os_var("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(dylib_dir) = rust_lld_dylib_dir(lld_path) {
        let mut paths = vec![dylib_dir];
        if let Some(existing) = non_empty_os_var("DYLD_FALLBACK_LIBRARY_PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("DYLD_FALLBACK_LIBRARY_PATH", joined);
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (cmd, lld_path);
}

fn read_sdk_toolchain_channel(env: &ToolchainEnv) -> Option<String> {
    for (_, root) in env.toolchain_roots() {
        let toml_path = root.join("rust").join("rust-toolchain.toml");
        let Ok(content) = fs::read_to_string(toml_path) else {
            continue;
        };
        if let Ok(value) = toml::from_str::<toml::Value>(&content)
            && let Some(channel) = value
                .get("toolchain")
                .and_then(|t| t.get("channel"))
                .and_then(toml::Value::as_str)
                .filter(|s| !s.trim().is_empty())
        {
            return Some(channel.to_string());
        }
    }
    None
}

fn run_rustc_print_sysroot(rustc_bin: &OsStr, toolchain: Option<&str>) -> Option<PathBuf> {
    let mut cmd = Command::new(rustc_bin);
    if let Some(channel) = toolchain {
        cmd.arg(format!("+{channel}"));
    }
    let output = cmd.args(["--print", "sysroot"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

fn query_rustc_sysroot(env: &ToolchainEnv, prefer_pinned: bool) -> Option<PathBuf> {
    if let Some(explicit) = non_empty_os_var(BAML_RUSTC_ENV) {
        return run_rustc_print_sysroot(&explicit, None);
    }
    let rustc_bin = OsStr::new("rustc");
    if prefer_pinned {
        // Prefer the pinned Rust toolchain matching the prebuilt runtime archives
        // so `rust-lld`'s LLVM version matches the LLVM bitcode/metadata in
        // `libbex2_wasm_runtime.a` even when invoked outside `baml_language/` with
        // an older global default rustup toolchain.
        if let Some(sysroot) = run_rustc_print_sysroot(rustc_bin, Some(crate::rust::RUST_VERSION)) {
            return Some(sysroot);
        }
    }
    if let Some(sysroot) = run_rustc_print_sysroot(rustc_bin, None) {
        return Some(sysroot);
    }
    if !prefer_pinned
        && let Some(sysroot) = run_rustc_print_sysroot(rustc_bin, Some(crate::rust::RUST_VERSION))
    {
        return Some(sysroot);
    }
    // When rustup is installed with `--default-toolchain none`, bare `rustc`
    // exits non-zero outside directories with a `rust-toolchain.toml`. Fall
    // back to the installed BAML Rust SDK's pinned toolchain channel.
    let channel = read_sdk_toolchain_channel(env)?;
    run_rustc_print_sysroot(rustc_bin, Some(&channel))
}

pub(crate) fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let path_var = non_empty_os_var("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !std::env::consts::EXE_SUFFIX.is_empty() {
            let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Resolve the target sysroot directory containing CRT objects and C libraries
/// (`crt1.o`/`libc.a` for musl, stub `.so`s / linker scripts for glibc).
pub(crate) fn resolve_sysroot(
    target_triple: &str,
    runtime_lib: &Path,
    ignore_env: bool,
) -> Result<PathBuf> {
    let env_val = target_os_var(BAML_SYSROOT_ENV, ignore_env);
    let mut env = ToolchainEnv::from_process();
    if env_val.is_none() && is_linux_musl(target_triple) {
        env = env.with_rustc_sysroot();
    }
    resolve_sysroot_in(
        &env,
        env_val.as_deref(),
        runtime_lib.parent(),
        target_triple,
    )
}

fn dir_looks_like_flat_sysroot(dir: &Path) -> bool {
    ["crt1.o", "Scrt1.o", "libc.a", "libc.so"]
        .iter()
        .any(|f| dir.join(f).exists())
}

fn resolve_sysroot_in(
    env: &ToolchainEnv,
    env_val: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    target_triple: &str,
) -> Result<PathBuf> {
    if let Some(raw) = env_val {
        let dir = PathBuf::from(raw);
        if dir.is_dir() {
            return Ok(dir);
        }
        anyhow::bail!(
            "sysroot directory `{}` (from `{BAML_SYSROOT_ENV}`) does not exist.",
            dir.display()
        );
    }

    let mut searched = vec![format!(
        "environment variable `{BAML_SYSROOT_ENV}` (not set)"
    )];

    let candidate_dirs = runtime_lib_dir
        .map(|d| {
            (
                "sysroot beside runtime library".to_string(),
                d.to_path_buf(),
            )
        })
        .into_iter()
        .chain(
            env.toolchain_lib_dirs(target_triple, false)
                .into_iter()
                .map(|(label, dir)| (format!("{label} sysroot"), dir)),
        );
    for (label, base_dir) in candidate_dirs {
        let candidate = base_dir.join("sysroot");
        if candidate.is_dir() {
            return Ok(candidate);
        }
        searched.push(format!("{label} (`{}`)", candidate.display()));
        if dir_looks_like_flat_sysroot(&base_dir) {
            return Ok(base_dir);
        }
    }

    if is_linux_musl(target_triple) {
        let mut sysroots: Vec<PathBuf> = Vec::new();
        if let Some(rsys) = &env.rustc_sysroot {
            sysroots.push(rsys.clone());
        }
        // If the first Rust sysroot lacks the musl self-contained CRT, also
        // check the pinned toolchain sysroot as a fallback when no explicit
        // `BAML_RUSTC` override is set.
        if non_empty_os_var(BAML_RUSTC_ENV).is_none()
            && let Some(pinned) =
                run_rustc_print_sysroot(OsStr::new("rustc"), Some(crate::rust::RUST_VERSION))
            && !sysroots.iter().any(|p| p == &pinned)
        {
            sysroots.push(pinned);
        }
        for rsys in sysroots {
            let self_contained = rsys
                .join("lib")
                .join("rustlib")
                .join(target_triple)
                .join("lib")
                .join("self-contained");
            if self_contained.join("libc.a").is_file() {
                return Ok(self_contained);
            }
            searched.push(format!(
                "rustup musl self-contained sysroot (`{}`)",
                self_contained.display()
            ));
        }
    }

    let searched_list = format_searched(&searched);
    let musl_hint = if target_triple.ends_with("-linux-gnu") {
        let musl_target = target_triple.replace("-linux-gnu", "-linux-musl");
        format!(
            "\nFor zero-setup static Linux cross-builds, target `{musl_target}` instead, \
             or set `{BAML_CC_ENV}` to a target cross-linker."
        )
    } else {
        String::new()
    };
    anyhow::bail!(
        "could not locate target sysroot for `{target_triple}`.\n\
         Searched:\n\
         {searched_list}\n\
         Place target CRT/libc files in `<toolchain>/lib/{target_triple}/sysroot/` \
         or set `{BAML_SYSROOT_ENV}=<DIR>`.{musl_hint}"
    )
}

/// What [`link_native_artifact`] keeps of the artifact's symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSymbols {
    /// Drop unreferenced sections, and debug info on Linux (`baml build`).
    Strip,
    /// Keep every section, and on Linux export every symbol to the dynamic
    /// symbol table (`-rdynamic`).
    Export,
    /// Export only the listed C symbols (pulling them from static archives and
    /// hiding everything else, for `baml build --shared` boundary libraries).
    ExportOnly(&'static [&'static str]),
}

/// Link an in-memory Cranelift [`NativeObject`] into either a standalone
/// executable or a shared library (`.so` / `.dylib` / `.dll`), using pure
/// `baml-lld` (`rust-lld`) for Linux cross-linking / shared libraries and
/// platform-native linkers for host / Darwin / MSVC builds.
///
/// When `release_mode` is `true`, Linux `baml-lld` links pass `--strip-debug`
/// to keep release artifacts compact.
#[allow(clippy::too_many_arguments)]
pub fn link_native_artifact(
    obj: &NativeObject,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    extras: &ExtraLinkInputs,
    output_path: &Path,
    target_triple: &str,
    output_kind: NativeOutputKind,
    release_mode: bool,
    symbols: LinkSymbols,
) -> Result<()> {
    let host = host_target_triple();
    let is_host = target_triple == host;
    let baml_cc = target_os_var(BAML_CC_ENV, extras.ignore_env);
    let linker_override = if is_linux(target_triple) && !is_host {
        // When cross-linking Linux targets from a non-Linux host (e.g. macOS),
        // do not let a host `CC=clang` hijack pure `baml-lld` cross-linking.
        baml_cc.clone()
    } else {
        resolve_linker_override(target_triple, extras.ignore_env)
    };
    validate_linker_target(target_triple, &host, linker_override.is_some())?;

    let output_dir = match output_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create output directory {}", parent.display())
            })?;
            parent
        }
        _ => Path::new("."),
    };

    // Stage both the `.o`/`.obj` and the linked artifact inside a temporary
    // directory in `output_dir`. That guarantees:
    //   1. Failed links never leave a half-written binary at `output_path`.
    //   2. Final `rename` stays on the same filesystem (atomic on Unix).
    //   3. No open file handle blocks `lld-link`/`link.exe` on Windows.
    let staging = tempfile::Builder::new()
        .prefix(".baml-native-link-")
        .tempdir_in(output_dir)
        .with_context(|| {
            format!(
                "failed to create link staging directory in {}",
                output_dir.display()
            )
        })?;

    let is_msvc = is_windows_msvc(target_triple);
    let obj_path = staging
        .path()
        .join(if is_msvc { "module.obj" } else { "module.o" });
    fs::write(&obj_path, &obj.object)
        .with_context(|| format!("failed to write object file {}", obj_path.display()))?;

    let staged_name = match (output_kind, is_msvc, is_apple_darwin(target_triple)) {
        (NativeOutputKind::Executable, true, _) => "out.exe",
        (NativeOutputKind::Executable, false, _) => "out",
        (NativeOutputKind::SharedLibrary, true, _) => "out.dll",
        (NativeOutputKind::SharedLibrary, false, true) => "out.dylib",
        (NativeOutputKind::SharedLibrary, false, false) => "out.so",
    };
    let staged_out = staging.path().join(staged_name);
    let soname = output_path
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| OsString::from(staged_name));

    let (linker_label, output) = invoke_linker(
        target_triple,
        &host,
        output_kind,
        release_mode,
        &soname,
        baml_cc.as_deref(),
        linker_override.as_deref(),
        staging.path(),
        &obj_path,
        runtime_lib,
        std_libs,
        extras,
        obj.needs_io_runtime,
        symbols,
        &staged_out,
    )?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut detail = String::new();
        if !stderr.trim().is_empty() {
            detail.push_str("\nstderr:\n");
            detail.push_str(stderr.trim_end());
        }
        if !stdout.trim().is_empty() {
            detail.push_str("\nstdout:\n");
            detail.push_str(stdout.trim_end());
        }
        if matches!(symbols, LinkSymbols::ExportOnly(_)) && stderr.contains("baml_lib_init") {
            detail.push_str(&format!(
                "\n`{}` does not define the `baml_lib_*` functions: build it with \
                 `cargo build -p bex2_boundary --features library`",
                runtime_lib.display()
            ));
        }
        anyhow::bail!(
            "native link failed ({linker_label} exited with {}){detail}",
            output
                .status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string()),
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_out, fs::Permissions::from_mode(0o755))
            .with_context(|| format!("failed to set permissions on {}", output_path.display()))?;
    }

    install_linked_executable(&staged_out, output_path, staging.path())
}

fn install_linked_executable(
    staged_out: &Path,
    output_path: &Path,
    staging_dir: &Path,
) -> Result<()> {
    #[cfg(windows)]
    {
        replace_file_with_backup(staged_out, output_path, staging_dir)
    }
    #[cfg(not(windows))]
    {
        let _ = staging_dir;
        fs::rename(staged_out, output_path).with_context(|| {
            format!(
                "failed to install linked artifact at {}",
                output_path.display()
            )
        })
    }
}

/// Replace `output_path` with `staged_out` using a backup-and-rollback rename
/// (mirroring `baml_release`) so Windows never deletes an existing executable
/// if the final rename fails, and broken symlinks are detected via
/// `symlink_metadata`.
#[cfg(any(windows, test))]
fn replace_file_with_backup(
    staged_out: &Path,
    output_path: &Path,
    staging_dir: &Path,
) -> Result<()> {
    let backup = staging_dir.join("output.backup");
    let replacing = entry_exists(output_path)
        .with_context(|| format!("failed to inspect {}", output_path.display()))?;
    if replacing {
        if entry_exists(&backup)? {
            remove_entry(&backup)?;
        }
        fs::rename(output_path, &backup).with_context(|| {
            format!(
                "failed to back up existing {} before replacing",
                output_path.display()
            )
        })?;
    }
    if let Err(error) = fs::rename(staged_out, output_path) {
        if replacing {
            let _ = fs::rename(&backup, output_path);
        }
        return Err(error).with_context(|| {
            format!(
                "failed to install linked artifact at {}",
                output_path.display()
            )
        });
    }
    if replacing {
        remove_entry(&backup)
            .with_context(|| format!("failed to remove temporary backup {}", backup.display()))?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn entry_exists(path: &Path) -> std::io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(any(windows, test))]
fn remove_entry(path: &Path) -> std::io::Result<()> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if kind.is_dir() {
        fs::remove_dir_all(path)
    } else if kind.is_symlink() {
        fs::remove_file(path).or_else(|_| fs::remove_dir(path))
    } else {
        fs::remove_file(path)
    }
}

fn is_runnable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Returns `true` when no linker override (`BAML_CC` / `CC`) is configured, or
/// when the configured linker executable exists (and is executable on Unix)
/// on disk or on `PATH`.
pub(crate) fn linker_override_is_valid(target_triple: &str) -> bool {
    let Some(raw) = resolve_linker_override(target_triple, false) else {
        return true;
    };
    let (program, _) = parse_linker_command(&raw);
    let prog_path = Path::new(&program);
    if prog_path.components().count() > 1 || prog_path.is_absolute() {
        return is_runnable_file(prog_path);
    }
    let Some(path_var) = baml_env::os_var("PATH") else {
        return false;
    };
    let path_exts: Vec<OsString> = if cfg!(windows) {
        baml_env::os_var("PATHEXT")
            .and_then(|s| s.into_string().ok())
            .map(|s| {
                s.split(';')
                    .filter(|e| !e.is_empty())
                    .map(OsString::from)
                    .collect()
            })
            .unwrap_or_else(|| {
                vec![
                    OsString::from(".EXE"),
                    OsString::from(".CMD"),
                    OsString::from(".BAT"),
                ]
            })
    } else {
        Vec::new()
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(&program);
        if is_runnable_file(&candidate) {
            return true;
        }
        if cfg!(windows) && candidate.extension().is_none() {
            for ext in &path_exts {
                let mut with_ext = candidate.as_os_str().to_os_string();
                with_ext.push(ext);
                if is_runnable_file(Path::new(&with_ext)) {
                    return true;
                }
            }
        }
    }
    false
}

fn resolve_linker_override(target_triple: &str, ignore_env: bool) -> Option<OsString> {
    resolve_linker_override_from(
        target_triple,
        target_os_var(BAML_CC_ENV, ignore_env),
        target_os_var(CC_ENV, ignore_env),
    )
}

/// Choose the linker override env var for `target_triple`.
///
/// For `*-windows-msvc*`, only `BAML_CC` is honored: `CC` on Windows dev/CI
/// shells routinely points at a C compiler (`cl.exe`, `clang-cl`, `gcc`), not
/// `lld-link`/`link.exe`, and must not hijack MSVC linking or bypass the
/// cross-link guard.
fn resolve_linker_override_from(
    target_triple: &str,
    baml_cc: Option<OsString>,
    cc: Option<OsString>,
) -> Option<OsString> {
    if is_windows_msvc(target_triple) {
        baml_cc
    } else {
        baml_cc.or(cc)
    }
}

/// Split a linker override env var into `(program, extra_args)`.
///
/// If `raw` names an existing filesystem path (e.g. a path containing spaces
/// such as `C:\Program Files\LLVM\bin\lld-link.exe`), treat the entire value as
/// the program with no extra arguments. Otherwise split on ASCII whitespace so
/// wrappers like `CC="ccache cc"` or `BAML_CC="zig cc -target x86_64-linux-gnu"`
/// work cleanly.
fn parse_linker_command(raw: &OsStr) -> (OsString, Vec<OsString>) {
    if Path::new(raw).exists() {
        return (raw.to_os_string(), Vec::new());
    }
    if let Some(text) = raw.to_str() {
        let mut parts = text.split_whitespace();
        if let Some(program) = parts.next() {
            let extra = parts.map(OsString::from).collect();
            return (OsString::from(program), extra);
        }
    }
    (raw.to_os_string(), Vec::new())
}

/// Prefix relative paths starting with `-` (or `/` on MSVC) with `./` so
/// linkers never misinterpret filenames like `-dir/app` or `-foo.a` as flags.
/// Returns true when `name` looks like a Cargo target triple directory
/// (e.g. `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`,
/// `x86_64-pc-windows-msvc`).
fn looks_like_target_triple(name: &str) -> bool {
    let parts: Vec<&str> = name.split('-').collect();
    if !(3..=4).contains(&parts.len()) || parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    let known_arch = matches!(
        parts[0],
        "x86_64"
            | "aarch64"
            | "arm64"
            | "i686"
            | "i586"
            | "arm"
            | "armv7"
            | "riscv64"
            | "riscv64gc"
            | "powerpc64"
            | "powerpc64le"
            | "s390x"
            | "loongarch64"
            | "wasm32"
            | "wasm64"
    );
    let known_vendor_or_os = parts[1..].iter().any(|p| {
        matches!(
            *p,
            "unknown"
                | "apple"
                | "pc"
                | "linux"
                | "darwin"
                | "windows"
                | "freebsd"
                | "netbsd"
                | "openbsd"
                | "wasi"
        )
    });
    known_arch && known_vendor_or_os
}

fn safe_linker_path(path: &Path, is_msvc: bool) -> PathBuf {
    if !path.is_relative() {
        return path.to_path_buf();
    }
    let bytes = path.as_os_str().as_encoded_bytes();
    let needs_prefix = bytes.starts_with(b"-") || (is_msvc && bytes.starts_with(b"/"));
    if !needs_prefix {
        return path.to_path_buf();
    }
    let mut prefixed = OsString::from("./");
    prefixed.push(path.as_os_str());
    PathBuf::from(prefixed)
}

fn darwin_arch_flag(target_triple: &str) -> Option<&'static str> {
    if target_triple.starts_with("aarch64-") || target_triple.starts_with("arm64-") {
        Some("arm64")
    } else if target_triple.starts_with("x86_64-") {
        Some("x86_64")
    } else {
        None
    }
}

fn linux_lld_emulation(target_triple: &str) -> Result<&'static str> {
    if target_triple.starts_with("x86_64-") {
        Ok("elf_x86_64")
    } else if target_triple.starts_with("aarch64-") {
        Ok("aarch64linux")
    } else {
        anyhow::bail!("unsupported Linux architecture in target `{target_triple}`")
    }
}

fn linux_dynamic_linker(target_triple: &str) -> Result<&'static str> {
    if target_triple.starts_with("x86_64-") {
        Ok("/lib64/ld-linux-x86-64.so.2")
    } else if target_triple.starts_with("aarch64-") {
        Ok("/lib/ld-linux-aarch64.so.1")
    } else {
        anyhow::bail!("unsupported Linux dynamic-linker architecture in target `{target_triple}`")
    }
}

fn validate_linker_target(
    target_triple: &str,
    host_triple: &str,
    has_linker_override: bool,
) -> Result<()> {
    if !is_apple_darwin(target_triple)
        && !is_linux(target_triple)
        && !is_windows_msvc(target_triple)
    {
        anyhow::bail!("unsupported native link target `{target_triple}`");
    }
    if target_triple == host_triple || has_linker_override {
        return Ok(());
    }
    // Pure `baml-lld` (`rust-lld`) cross-links Linux targets from any host.
    if is_linux(target_triple) {
        return Ok(());
    }
    // Apple `cc -arch` cross-links between arm64 and x86_64 Darwin targets on macOS.
    if is_apple_darwin(target_triple) && is_apple_darwin(host_triple) {
        return Ok(());
    }
    let env_hint = if is_windows_msvc(target_triple) {
        format!("`{BAML_CC_ENV}`")
    } else {
        format!("`{BAML_CC_ENV}` or `{CC_ENV}`")
    };
    anyhow::bail!(
        "cannot cross-link `--native` artifact for `{target_triple}` on host `{host_triple}` \
         without a cross-linker. Set {env_hint} to a linker targeting \
         `{target_triple}` (along with a matching `--runtime-lib`)."
    );
}

/// Strip ANSI CSI escape sequences (e.g. `\x1b[0m` emitted when
/// `CARGO_TERM_COLOR=always` is set in CI) so color reset codes never leak
/// into linker arguments.
fn strip_ansi_csi(input: &str) -> std::borrow::Cow<'_, str> {
    if !input.contains('\x1b') {
        return std::borrow::Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Parse the argument list after `native-static-libs:` using quote-aware
/// tokenization so paths containing spaces (such as Windows `.lib` paths or
/// quoted Unix library paths) are never split.
///
/// Inside double quotes, `\"` unescapes to `"`, while other backslashes are
/// preserved literally so Windows paths like `"C:\Program Files\foo.lib"` stay
/// intact. Single quotes preserve every character literally until the closing `'`.
pub(crate) fn parse_native_static_libs(raw: &str) -> Vec<String> {
    let cleaned = strip_ansi_csi(raw);
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = cleaned.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' && chars.peek() == Some(&'"') {
                    current.push(chars.next().expect("peeked quote"));
                } else {
                    current.push(ch);
                }
            }
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => {
                if ch.is_ascii_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }

    if in_token {
        tokens.push(current);
    }

    tokens
}

fn lld_needs_flavor_gnu(lld_path: &Path) -> bool {
    let name = lld_path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    !name.eq_ignore_ascii_case("ld.lld") && !name.eq_ignore_ascii_case("ld.lld.exe")
}

fn push_lld_gnu_prefix(args: &mut Vec<OsString>, lld_path: &Path) {
    if lld_needs_flavor_gnu(lld_path) {
        args.push(OsString::from("-flavor"));
        args.push(OsString::from("gnu"));
    }
}

fn sysroot_search_dirs(sysroot: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![sysroot.to_path_buf()];
    for sub in ["lib", "lib64", "usr/lib", "usr/lib64"] {
        let candidate = sysroot.join(sub);
        if candidate.is_dir() && !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    }
    dirs
}

fn find_sysroot_file(search_dirs: &[PathBuf], filename: &str) -> Option<PathBuf> {
    search_dirs
        .iter()
        .map(|d| d.join(filename))
        .find(|p| p.is_file())
}

fn find_any_sysroot_file(search_dirs: &[PathBuf], filenames: &[&str]) -> Option<PathBuf> {
    filenames
        .iter()
        .find_map(|name| find_sysroot_file(search_dirs, name))
}

fn require_sysroot_file(
    search_dirs: &[PathBuf],
    sysroot: &Path,
    filename: &str,
    target_triple: &str,
) -> Result<PathBuf> {
    find_sysroot_file(search_dirs, filename).ok_or_else(|| {
        anyhow!(
            "sysroot `{}` is missing required `{filename}` for `{target_triple}`",
            sysroot.display()
        )
    })
}

fn resolve_sysroot_lib_flag(search_dirs: &[PathBuf], name: &str) -> Option<String> {
    for dir in search_dirs {
        if dir.join(format!("lib{name}.so")).exists() || dir.join(format!("lib{name}.a")).exists() {
            return Some(format!("-l{name}"));
        }
    }
    let prefix = format!("lib{name}.so.");
    for dir in search_dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            let mut matches: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|fname| fname.starts_with(&prefix))
                .collect();
            matches.sort();
            if let Some(first) = matches.into_iter().next() {
                return Some(format!("-l:{first}"));
            }
        }
    }
    None
}

fn is_linux_standard_syslib(name: &str) -> bool {
    matches!(
        name,
        "c" | "m" | "pthread" | "dl" | "rt" | "util" | "gcc_s" | "gcc" | "unwind"
    )
}

fn unwrap_wl_tokens(raw_args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw_args.len());
    for arg in raw_args {
        if let Some(rest) = arg.strip_prefix("-Wl,") {
            for part in rest.split(',') {
                if !part.is_empty() {
                    out.push(part.to_string());
                }
            }
        } else {
            out.push(arg.clone());
        }
    }
    out
}

/// Filter `native-static-libs` tokens for musl links: strips standard
/// system/unwind libs, which `cc` or `<sysroot>/libc.a` (and optional
/// `<sysroot>/libunwind.a`) already provides, while keeping any custom user C
/// libraries (e.g. `-lz`, `/path/to/libfoo.a`).
fn filter_musl_static_libs(raw_args: &[String]) -> Vec<String> {
    unwrap_wl_tokens(raw_args)
        .into_iter()
        .filter(|arg| !arg.strip_prefix("-l").is_some_and(is_linux_standard_syslib))
        .collect()
}

/// Partition `native-static-libs` into `(custom_user_libs, standard_glibc_syslibs)`.
///
/// Custom user libraries (e.g. `-lz`, `/path/to/libfoo.a`) are placed inside
/// `--start-group ... --end-group` before glibc so static archives resolve
/// against `libc_nonshared.a` and `libgcc.a`. Standard glibc/gcc libraries are
/// filtered against `<sysroot>` so missing glibc>=2.34 split libs are skipped
/// and `libgcc.a` is linked even when `libgcc_s.so` is an ELF file rather than
/// a `GROUP ( libgcc_s.so.1 -lgcc )` linker script.
fn partition_glibc_sysroot_libs(
    sysroot_dirs: &[PathBuf],
    raw_native_static_libs: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut custom_libs = Vec::new();
    let mut sys_libs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for std_lib in ["c", "m", "pthread", "dl", "rt", "gcc_s", "gcc"] {
        if let Some(flag) = resolve_sysroot_lib_flag(sysroot_dirs, std_lib)
            && seen.insert(flag.clone())
        {
            sys_libs.push(flag);
        }
    }

    for arg in unwrap_wl_tokens(raw_native_static_libs) {
        if let Some(lib_name) = arg.strip_prefix("-l")
            && is_linux_standard_syslib(lib_name)
        {
            if let Some(flag) = resolve_sysroot_lib_flag(sysroot_dirs, lib_name)
                && seen.insert(flag.clone())
            {
                sys_libs.push(flag);
            }
            continue;
        }
        custom_libs.push(arg);
    }

    (custom_libs, sys_libs)
}

/// Build GNU-flavor `baml-lld` / `rust-lld` arguments for all four Linux
/// link combinations (`{musl, gnu}` × `{Executable, SharedLibrary}`).
#[allow(clippy::too_many_arguments)]
fn build_lld_linux_args(
    lld_path: &Path,
    target_triple: &str,
    output_kind: NativeOutputKind,
    sysroot: &Path,
    soname: &OsStr,
    obj_path: &Path,
    extra_objects: &[PathBuf],
    extra_archives: &[PathBuf],
    std_libs: &[PathBuf],
    runtime_lib: &Path,
    extras: &ExtraLinkInputs,
    staged_out: &Path,
    release_mode: bool,
    export_only: Option<(&[&str], &Path)>,
) -> Result<Vec<OsString>> {
    let is_musl = is_linux_musl(target_triple);
    let is_shared = output_kind == NativeOutputKind::SharedLibrary;
    let emul = linux_lld_emulation(target_triple)?;
    let search_dirs = sysroot_search_dirs(sysroot);

    let (crt_start, crt_end, is_pie, musl_libc_a) = if is_shared {
        (Vec::new(), Vec::new(), false, None)
    } else if is_musl {
        let mut start = vec![
            require_sysroot_file(&search_dirs, sysroot, "crt1.o", target_triple)?,
            require_sysroot_file(&search_dirs, sysroot, "crti.o", target_triple)?,
        ];
        start.extend(find_any_sysroot_file(
            &search_dirs,
            &["crtbeginT.o", "crtbegin.o"],
        ));
        let libc_a = require_sysroot_file(&search_dirs, sysroot, "libc.a", target_triple)?;
        let mut end: Vec<PathBuf> = find_sysroot_file(&search_dirs, "crtend.o")
            .into_iter()
            .collect();
        end.push(require_sysroot_file(
            &search_dirs,
            sysroot,
            "crtn.o",
            target_triple,
        )?);
        (start, end, false, Some(libc_a))
    } else {
        let (pie, crt1) = if let Some(scrt1) = find_sysroot_file(&search_dirs, "Scrt1.o") {
            (true, scrt1)
        } else if let Some(crt1) = find_sysroot_file(&search_dirs, "crt1.o") {
            (false, crt1)
        } else {
            anyhow::bail!(
                "glibc sysroot `{}` is missing `Scrt1.o` / `crt1.o` required to link a dynamic \
                 `{target_triple}` executable. Provide CRT startup objects in the sysroot, \
                 use `--shared` for a `.so`, or target `*-unknown-linux-musl` for a static executable.",
                sysroot.display()
            );
        };
        let begin_names: &[&str] = if pie {
            &["crtbeginS.o", "crtbegin.o"]
        } else {
            &["crtbegin.o"]
        };
        let end_names: &[&str] = if pie {
            &["crtendS.o", "crtend.o"]
        } else {
            &["crtend.o"]
        };
        let mut start = vec![crt1];
        start.extend(find_sysroot_file(&search_dirs, "crti.o"));
        start.extend(find_any_sysroot_file(&search_dirs, begin_names));
        let mut end = Vec::new();
        end.extend(find_any_sysroot_file(&search_dirs, end_names));
        end.extend(find_sysroot_file(&search_dirs, "crtn.o"));
        (start, end, pie, None)
    };

    let mut args = Vec::new();
    push_lld_gnu_prefix(&mut args, lld_path);
    args.extend(["-m", emul].map(OsString::from));
    if is_shared {
        args.push(OsString::from("-shared"));
    } else if is_musl {
        args.push(OsString::from("--static"));
    } else {
        if is_pie {
            args.push(OsString::from("-pie"));
        }
        args.extend(["--dynamic-linker", linux_dynamic_linker(target_triple)?].map(OsString::from));
    }
    args.push(OsString::from("--gc-sections"));
    if release_mode {
        args.push(OsString::from("--strip-debug"));
    }
    if is_shared || !is_musl {
        args.push(OsString::from("--eh-frame-hdr"));
    }
    args.extend(["-z", "noexecstack"].map(OsString::from));
    if is_shared {
        for flag in ["defs", "text", "relro", "now"] {
            args.extend(["-z", flag].map(OsString::from));
        }
    }
    if !is_musl {
        let mut sysroot_arg = OsString::from("--sysroot=");
        sysroot_arg.push(sysroot.as_os_str());
        args.push(sysroot_arg);
    }
    if is_shared {
        args.extend([OsString::from("-soname"), soname.to_os_string()]);
    }
    if let Some((exports, version_script)) = export_only {
        for sym in exports {
            args.push(OsString::from(format!("--require-defined={sym}")));
        }
        let mut vs = OsString::from("--version-script=");
        vs.push(version_script.as_os_str());
        args.push(vs);
    }
    args.extend([OsString::from("-o"), staged_out.as_os_str().to_os_string()]);

    for dir in extras.lib_dirs.iter().chain(&search_dirs) {
        args.extend([OsString::from("-L"), dir.as_os_str().to_os_string()]);
    }

    args.extend(crt_start.into_iter().map(PathBuf::into_os_string));
    args.push(obj_path.as_os_str().to_os_string());
    args.extend(extra_objects.iter().map(|p| p.as_os_str().to_os_string()));

    args.push(OsString::from("--start-group"));
    args.extend(
        extra_archives
            .iter()
            .chain(std_libs)
            .map(|p| p.as_os_str().to_os_string()),
    );
    args.push(runtime_lib.as_os_str().to_os_string());
    if is_musl {
        args.extend(
            filter_musl_static_libs(&extras.native_static_libs)
                .into_iter()
                .map(OsString::from),
        );
        if let Some(libc_a) = musl_libc_a {
            args.push(libc_a.into_os_string());
        } else if find_sysroot_file(&search_dirs, "libc.so").is_some() {
            args.push(OsString::from("-lc"));
        } else if let Some(libc_a) = find_sysroot_file(&search_dirs, "libc.a") {
            args.push(libc_a.into_os_string());
        }
        if let Some(unwind) = find_sysroot_file(&search_dirs, "libunwind.a") {
            args.push(unwind.into_os_string());
        }
        args.push(OsString::from("--end-group"));
    } else {
        let (custom_libs, sys_libs) =
            partition_glibc_sysroot_libs(&search_dirs, &extras.native_static_libs);
        args.extend(custom_libs.into_iter().map(OsString::from));
        args.push(OsString::from("--end-group"));
        args.extend(sys_libs.into_iter().map(OsString::from));
    }

    args.extend(crt_end.into_iter().map(PathBuf::into_os_string));
    Ok(args)
}

fn cc_driver_command(linker_override: Option<&OsStr>) -> (Command, String) {
    let (program, extra_args) = linker_override
        .map(parse_linker_command)
        .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
    let label = format_linker_label(&program, &extra_args);
    let mut cmd = Command::new(program);
    cmd.args(extra_args);
    (cmd, label)
}

fn run_linker_cmd(mut cmd: Command, label: String) -> Result<(String, Output)> {
    let output = cmd
        .output()
        .with_context(|| format!("failed to invoke linker `{label}`"))?;
    Ok((label, output))
}

#[allow(clippy::too_many_arguments)]
fn invoke_linker(
    target_triple: &str,
    host_triple: &str,
    output_kind: NativeOutputKind,
    release_mode: bool,
    soname: &OsStr,
    baml_cc: Option<&OsStr>,
    linker_override: Option<&OsStr>,
    staging_dir: &Path,
    obj_path: &Path,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    extras: &ExtraLinkInputs,
    needs_io_runtime: bool,
    symbols: LinkSymbols,
    staged_out: &Path,
) -> Result<(String, Output)> {
    let is_msvc = is_windows_msvc(target_triple);
    let safe_obj = safe_linker_path(obj_path, is_msvc);
    let safe_extra_objects: Vec<PathBuf> = extras
        .objects
        .iter()
        .map(|p| safe_linker_path(p, is_msvc))
        .collect();
    let safe_runtime = safe_linker_path(runtime_lib, is_msvc);
    let safe_extra_archives: Vec<PathBuf> = extras
        .archives
        .iter()
        .map(|p| safe_linker_path(p, is_msvc))
        .collect();
    let safe_std_libs: Vec<PathBuf> = std_libs
        .iter()
        .map(|p| safe_linker_path(p, is_msvc))
        .collect();
    let safe_out = safe_linker_path(staged_out, is_msvc);

    if is_apple_darwin(target_triple) {
        let (mut cmd, label) = cc_driver_command(linker_override);
        if let Some(arch) = darwin_arch_flag(target_triple) {
            cmd.args(["-arch", arch]);
        }
        if output_kind == NativeOutputKind::SharedLibrary {
            cmd.arg("-dynamiclib");
            let mut install_name = OsString::from("-Wl,-install_name,@rpath/");
            install_name.push(soname);
            cmd.arg(install_name);
        }
        if let LinkSymbols::ExportOnly(exports) = symbols {
            for sym in exports {
                cmd.arg(format!("-Wl,-u,_{sym}"));
            }
        }
        cmd.arg(&safe_obj)
            .args(&safe_extra_objects)
            .args(&safe_extra_archives)
            .args(&safe_std_libs)
            .arg(&safe_runtime);
        for dir in &extras.lib_dirs {
            cmd.arg("-L").arg(dir);
        }
        for dir in &extras.framework_dirs {
            cmd.arg("-F").arg(dir);
        }
        cmd.args(&extras.native_static_libs)
            .arg("-o")
            .arg(&safe_out);
        match symbols {
            LinkSymbols::Strip => {
                cmd.arg("-Wl,-dead_strip");
            }
            LinkSymbols::Export => {}
            LinkSymbols::ExportOnly(exports) => {
                let exports_path = staging_dir.join("exports.txt");
                let list: String = exports.iter().map(|s| format!("_{s}\n")).collect();
                fs::write(&exports_path, list)?;
                cmd.arg("-Wl,-dead_strip");
                cmd.args(["-Xlinker", "-exported_symbols_list", "-Xlinker"])
                    .arg(&exports_path);
            }
        }
        if needs_io_runtime {
            cmd.args([
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation",
                "-framework",
                "SystemConfiguration",
            ]);
        }
        run_linker_cmd(cmd, label)
    } else if is_linux(target_triple) {
        let is_host = target_triple == host_triple;
        let explicit_lld = non_empty_os_var(BAML_LLD_ENV).is_some();

        // Keep existing host `cc` linking untouched when `target == host` and
        // building an `Executable` (unless `BAML_LLD` explicitly opted into lld),
        // or when the user explicitly passed `BAML_CC`.
        let use_cc_driver = baml_cc.is_some()
            || (is_host && output_kind == NativeOutputKind::Executable && !explicit_lld)
            || (is_host
                && output_kind == NativeOutputKind::SharedLibrary
                && !explicit_lld
                && resolve_sysroot(target_triple, runtime_lib, extras.ignore_env).is_err());

        let version_script_path = if let LinkSymbols::ExportOnly(exports) = symbols {
            let script = staging_dir.join("exports.map");
            let globals: String = exports.iter().map(|s| format!("{s}; ")).collect();
            fs::write(&script, format!("{{ global: {globals}local: *; }};\n"))?;
            Some((exports, script))
        } else {
            None
        };

        if use_cc_driver {
            let (mut cmd, label) = cc_driver_command(linker_override);
            if output_kind == NativeOutputKind::SharedLibrary {
                cmd.arg("-shared")
                    .arg("-Xlinker")
                    .arg("-soname")
                    .arg("-Xlinker")
                    .arg(soname);
            }
            if let Some((exports, _)) = &version_script_path {
                for sym in *exports {
                    cmd.arg(format!("-Wl,--require-defined={sym}"));
                }
            }
            cmd.arg(&safe_obj).args(&safe_extra_objects);
            if !safe_extra_archives.is_empty() || !safe_std_libs.is_empty() {
                cmd.arg("-Wl,--start-group")
                    .args(&safe_extra_archives)
                    .args(&safe_std_libs)
                    .arg(&safe_runtime)
                    .arg("-Wl,--end-group");
            } else {
                cmd.arg(&safe_runtime);
            }
            for dir in &extras.lib_dirs {
                cmd.arg("-L").arg(dir);
            }
            // Rust has its own `libunwind.a` for musl, which `cc` does not find.
            // What is in it also comes with `cc`.
            let system_libs = if is_linux_musl(target_triple) {
                filter_musl_static_libs(&extras.native_static_libs)
            } else {
                extras.native_static_libs.clone()
            };
            cmd.args(system_libs).arg("-o").arg(&safe_out);
            match symbols {
                LinkSymbols::Strip => {
                    cmd.args(["-Wl,--gc-sections", "-Wl,--strip-debug"]);
                }
                LinkSymbols::Export => {
                    cmd.arg("-rdynamic");
                }
                LinkSymbols::ExportOnly(_) => {
                    if let Some((_, script)) = &version_script_path {
                        cmd.args(["-Xlinker", "--version-script", "-Xlinker"])
                            .arg(script);
                    }
                    cmd.arg("-Wl,--gc-sections");
                    if release_mode {
                        cmd.arg("-Wl,--strip-debug");
                    }
                }
            }
            cmd.args(["-lm", "-lpthread", "-ldl"]);
            run_linker_cmd(cmd, label)
        } else {
            // Pure `baml-lld` (`rust-lld`) ELF linking: zero `gcc`, zero `zig`.
            let lld_path = resolve_baml_lld()?;
            let sysroot = resolve_sysroot(target_triple, runtime_lib, extras.ignore_env)?;
            let export_only = version_script_path
                .as_ref()
                .map(|(exports, path)| (*exports, path.as_path()));
            let args = build_lld_linux_args(
                &lld_path,
                target_triple,
                output_kind,
                &sysroot,
                soname,
                &safe_obj,
                &safe_extra_objects,
                &safe_extra_archives,
                &safe_std_libs,
                &safe_runtime,
                extras,
                &safe_out,
                release_mode,
                export_only,
            )?;
            let label = format!("{} -flavor gnu", lld_path.display());
            let mut cmd = Command::new(&lld_path);
            prepend_rust_lld_dll_dir(&mut cmd, &lld_path);
            cmd.args(args);
            run_linker_cmd(cmd, label)
        }
    } else if is_msvc {
        let mut out_arg = OsString::from("/OUT:");
        out_arg.push(safe_out.as_os_str());
        let libpath_args: Vec<OsString> = extras
            .lib_dirs
            .iter()
            .map(|dir| {
                let mut flag = OsString::from("/LIBPATH:");
                flag.push(dir.as_os_str());
                flag
            })
            .collect();
        let append_msvc_args = |cmd: &mut Command| {
            cmd.arg(&safe_obj)
                .args(&safe_extra_objects)
                .args(&safe_extra_archives)
                .args(&safe_std_libs)
                .arg(&safe_runtime)
                .args(&libpath_args)
                .arg(&out_arg)
                .arg("/OPT:REF")
                .arg(if output_kind == NativeOutputKind::SharedLibrary {
                    "/DLL"
                } else {
                    "/SUBSYSTEM:CONSOLE"
                });
            if let LinkSymbols::ExportOnly(exports) = symbols {
                for sym in exports {
                    cmd.arg(format!("/INCLUDE:{sym}"));
                    cmd.arg(format!("/EXPORT:{sym}"));
                }
            }
            cmd.args(MSVC_SYSTEM_LIBS);
            if needs_io_runtime {
                cmd.args(MSVC_IO_SYSTEM_LIBS);
            }
            cmd.args(&extras.native_static_libs);
        };
        let build_msvc_cmd = |program: &OsStr, extra_args: &[OsString]| {
            let mut cmd = Command::new(program);
            cmd.args(extra_args);
            append_msvc_args(&mut cmd);
            cmd
        };

        // On Windows outside a Visual Studio Developer Command Prompt, `link.exe`
        // is not on PATH and `LIB` is unset (so even `lld-link` cannot find
        // `kernel32.lib`/`ucrt.lib`/`msvcrt.lib`). Probe Visual Studio via
        // `find-msvc-tools` to recover both `link.exe` and its `LIB` paths.
        #[cfg(windows)]
        let discovered_msvc = find_msvc_tools::find_tool(target_triple, "link.exe");
        #[cfg(windows)]
        let apply_discovered_lib_env = |cmd: &mut Command| {
            if non_empty_os_var("LIB").is_none()
                && let Some(tool) = &discovered_msvc
            {
                for (k, v) in tool.env() {
                    if k.to_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case("LIB"))
                    {
                        cmd.env(k, v);
                    }
                }
            }
        };

        if let Some(raw_override) = linker_override {
            let (program, extra_args) = parse_linker_command(raw_override);
            let label = format_linker_label(&program, &extra_args);
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut cmd = build_msvc_cmd(&program, &extra_args);
            #[cfg(windows)]
            apply_discovered_lib_env(&mut cmd);
            return run_linker_cmd(cmd, label);
        }

        let mut lld_cmd = build_msvc_cmd(OsStr::new("lld-link"), &[]);
        #[cfg(windows)]
        apply_discovered_lib_env(&mut lld_cmd);
        match lld_cmd.output() {
            Ok(output) => Ok(("lld-link".to_string(), output)),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                #[cfg(windows)]
                if let Some(tool) = &discovered_msvc {
                    let label = tool.path().display().to_string();
                    let mut cmd = tool.to_command();
                    append_msvc_args(&mut cmd);
                    return run_linker_cmd(cmd, label);
                }
                let output = build_msvc_cmd(OsStr::new("link.exe"), &[])
                    .output()
                    .map_err(|fallback_err| {
                        anyhow!(
                            "failed to invoke `lld-link` ({err}) or fallback `link.exe` ({fallback_err}); \
                             install Visual Studio Build Tools (C++ workload), ensure `lld-link`/`link.exe` \
                             is on PATH, or set `{BAML_CC_ENV}`"
                        )
                    })?;
                Ok(("link.exe".to_string(), output))
            }
            Err(err) => Err(err).context("failed to invoke linker `lld-link`"),
        }
    } else {
        anyhow::bail!("unsupported native link target `{target_triple}`");
    }
}

fn format_linker_label(program: &OsStr, extra_args: &[OsString]) -> String {
    if extra_args.is_empty() {
        program.to_string_lossy().into_owned()
    } else {
        let mut parts = vec![program.to_string_lossy().into_owned()];
        parts.extend(extra_args.iter().map(|a| a.to_string_lossy().into_owned()));
        parts.join(" ")
    }
}

/// [`non_empty_os_var`] for one that names a tool or a library for a target, unless
/// that is not the target that is built (`ignore_env`).
fn target_os_var(name: &str, ignore_env: bool) -> Option<OsString> {
    if ignore_env {
        return None;
    }
    non_empty_os_var(name)
}

pub(crate) fn non_empty_os_var(name: &str) -> Option<OsString> {
    baml_env::os_var(name).filter(|value| match value.to_str() {
        Some(s) => !s.trim().is_empty(),
        None => !value.is_empty(),
    })
}

pub(crate) fn is_apple_darwin(target_triple: &str) -> bool {
    target_triple.contains("apple-darwin")
}

pub(crate) fn is_linux(target_triple: &str) -> bool {
    target_triple.contains("-linux-")
}

pub(crate) fn is_linux_musl(target_triple: &str) -> bool {
    target_triple.contains("-linux-musl")
}

pub(crate) fn is_windows_msvc(target_triple: &str) -> bool {
    target_triple.contains("windows-msvc")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_sysroot(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let sysroot = tmp.path().join("sysroot");
        fs::create_dir_all(&sysroot).unwrap();
        for f in files {
            fs::write(sysroot.join(f), b"stub").unwrap();
        }
        (tmp, sysroot)
    }

    fn lld_args_strings(
        lld: &Path,
        target: &str,
        kind: NativeOutputKind,
        sysroot: &Path,
        std_libs: &[PathBuf],
        extras: &ExtraLinkInputs,
        release: bool,
    ) -> Result<Vec<String>> {
        let out = if kind == NativeOutputKind::SharedLibrary {
            Path::new("/tmp/out.so")
        } else {
            Path::new("/tmp/out")
        };
        build_lld_linux_args(
            lld,
            target,
            kind,
            sysroot,
            OsStr::new("libdemo.so"),
            Path::new("/tmp/module.o"),
            &extras.objects,
            &extras.archives,
            std_libs,
            Path::new("/tmp/libbex2_runtime.a"),
            extras,
            out,
            release,
            None,
        )
        .map(|args| {
            args.into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        })
    }

    #[test]
    fn runtime_lib_filename_matches_platform() {
        assert_eq!(
            runtime_lib_filename("aarch64-apple-darwin"),
            "libbex2_runtime.a"
        );
        assert_eq!(
            runtime_lib_filename("x86_64-unknown-linux-gnu"),
            "libbex2_runtime.a"
        );
        assert_eq!(
            runtime_lib_filename("x86_64-pc-windows-msvc"),
            "bex2_runtime.lib"
        );
        assert_eq!(
            runtime_lib_filename("aarch64-pc-windows-msvc"),
            "bex2_runtime.lib"
        );
        assert_eq!(
            std_lib_filename("std_fs", "aarch64-apple-darwin"),
            "libstd_fs.a"
        );
        assert_eq!(
            std_lib_filename("std_fs", "x86_64-unknown-linux-gnu"),
            "libstd_fs.a"
        );
        assert_eq!(
            std_lib_filename("std_fs", "x86_64-pc-windows-msvc"),
            "std_fs.lib"
        );
    }

    #[test]
    fn resolve_std_libs_precedence_and_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let explicit_dir = tmp.path().join("explicit");
        let env_dir = tmp.path().join("env");
        let rt_dir = tmp.path().join("rt");
        let exe_dir = tmp.path().join("bin");
        for dir in [&explicit_dir, &env_dir, &rt_dir, &exe_dir] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("libstd_fs.a"), b"archive").unwrap();
        }

        let host = "aarch64-apple-darwin";
        let env = ToolchainEnv {
            exe_dir: Some(exe_dir.clone()),
            host_triple: host.to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_std_libs_in(
                &env,
                &["std_fs"],
                Some(&explicit_dir),
                Some(env_dir.as_os_str()),
                Some(&rt_dir),
                host,
            )
            .unwrap(),
            vec![explicit_dir.join("libstd_fs.a")]
        );
        assert_eq!(
            resolve_std_libs_in(
                &env,
                &["std_fs"],
                None,
                Some(env_dir.as_os_str()),
                Some(&rt_dir),
                host,
            )
            .unwrap(),
            vec![env_dir.join("libstd_fs.a")]
        );
        assert_eq!(
            resolve_std_libs_in(&env, &["std_fs"], None, None, Some(&rt_dir), host).unwrap(),
            vec![rt_dir.join("libstd_fs.a")]
        );
        assert_eq!(
            resolve_std_libs_in(&env, &["std_fs"], None, None, None, host).unwrap(),
            vec![exe_dir.join("libstd_fs.a")]
        );
        let err = resolve_std_libs_in(
            &env,
            &["std_fs"],
            None,
            None,
            None,
            "x86_64-unknown-linux-gnu",
        )
        .unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("cargo build -p std_fs"), "{msg}");
        assert!(msg.contains("--std-lib-dir"), "{msg}");
    }

    #[test]
    fn resolve_runtime_lib_precedence_and_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let explicit = tmp.path().join("explicit.a");
        let env_lib = tmp.path().join("env.a");
        let sibling_dir = tmp.path().join("bin");
        fs::create_dir_all(&sibling_dir).unwrap();
        let sibling = sibling_dir.join("libbex2_runtime.a");

        fs::write(&explicit, b"explicit").unwrap();
        fs::write(&env_lib, b"env").unwrap();
        fs::write(&sibling, b"sibling").unwrap();

        let host = "aarch64-apple-darwin";
        let env = ToolchainEnv {
            exe_dir: Some(sibling_dir),
            host_triple: host.to_string(),
            ..Default::default()
        };

        // 1. Explicit wins over env and sibling.
        assert_eq!(
            resolve_runtime_lib_in(&env, Some(&explicit), Some(env_lib.as_os_str()), host).unwrap(),
            explicit
        );
        // 2. Env wins over sibling.
        assert_eq!(
            resolve_runtime_lib_in(&env, None, Some(env_lib.as_os_str()), host).unwrap(),
            env_lib
        );
        // 3. Sibling used when target matches host.
        assert_eq!(
            resolve_runtime_lib_in(&env, None, None, host).unwrap(),
            sibling
        );

        // 4. Sibling is NOT used for cross-target builds.
        let err = resolve_runtime_lib_in(&env, None, None, "x86_64-unknown-linux-gnu").unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("cargo build -p bex2_runtime --features entry"),
            "{msg}"
        );
        assert!(msg.contains("--runtime-lib"), "{msg}");

        // 5. Missing explicit path fails cleanly.
        let missing = tmp.path().join("does-not-exist.a");
        let err = resolve_runtime_lib_in(&env, Some(&missing), None, host).unwrap_err();
        assert!(format!("{err}").contains("--runtime-lib"));
    }

    #[test]
    fn cross_link_without_override_is_rejected() {
        // Pure `baml-lld` cross-links Linux musl/gnu targets from any host without BAML_CC.
        validate_linker_target("x86_64-unknown-linux-gnu", "aarch64-apple-darwin", false).unwrap();
        validate_linker_target("x86_64-unknown-linux-musl", "aarch64-apple-darwin", false).unwrap();
        validate_linker_target("aarch64-unknown-linux-musl", "aarch64-apple-darwin", false)
            .unwrap();

        // macOS `cc -arch` cross-links Darwin arches on macOS hosts without BAML_CC.
        validate_linker_target("x86_64-apple-darwin", "aarch64-apple-darwin", false).unwrap();
        validate_linker_target("aarch64-apple-darwin", "x86_64-apple-darwin", false).unwrap();

        // Darwin target from Linux host without override is still rejected.
        let err = validate_linker_target("aarch64-apple-darwin", "x86_64-unknown-linux-gnu", false)
            .unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("cross-link"), "{msg}");
        assert!(msg.contains("BAML_CC"), "{msg}");

        // MSVC cross-link error only mentions BAML_CC (not CC).
        let msvc_err =
            validate_linker_target("x86_64-pc-windows-msvc", "aarch64-apple-darwin", false)
                .unwrap_err();
        let msvc_msg = format!("{msvc_err}");
        assert!(msvc_msg.contains("BAML_CC"), "{msvc_msg}");
        assert!(!msvc_msg.contains("or `CC`"), "{msvc_msg}");

        // With override, cross-target is permitted.
        validate_linker_target("x86_64-pc-windows-msvc", "aarch64-apple-darwin", true).unwrap();

        // Host target without override is permitted.
        validate_linker_target("aarch64-apple-darwin", "aarch64-apple-darwin", false).unwrap();
    }

    #[test]
    fn msvc_ignores_cc_and_only_honors_baml_cc() {
        let cc = Some(OsString::from("cl.exe"));
        let baml_cc = Some(OsString::from("lld-link"));

        // MSVC ignores CC when BAML_CC is unset.
        assert_eq!(
            resolve_linker_override_from("x86_64-pc-windows-msvc", None, cc.clone()),
            None
        );
        // MSVC honors BAML_CC.
        assert_eq!(
            resolve_linker_override_from("x86_64-pc-windows-msvc", baml_cc.clone(), cc.clone()),
            baml_cc
        );
        // Unix targets fall back to CC when BAML_CC is unset.
        assert_eq!(
            resolve_linker_override_from("aarch64-apple-darwin", None, cc.clone()),
            cc
        );
        assert_eq!(
            resolve_linker_override_from("x86_64-unknown-linux-gnu", None, cc.clone()),
            cc
        );
    }

    #[cfg(unix)]
    #[test]
    fn runnable_file_requires_executable_bit_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fake-ld");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_runnable_file(&file));

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(is_runnable_file(&file));
    }

    #[test]
    fn msvc_system_libs_include_crt_and_sync_libs() {
        for required in [
            "ws2_32.lib",
            "bcrypt.lib",
            "ntdll.lib",
            "userenv.lib",
            "advapi32.lib",
            "kernel32.lib",
            "msvcrt.lib",
            "vcruntime.lib",
            "ucrt.lib",
            "legacy_stdio_definitions.lib",
            "synchronization.lib",
        ] {
            assert!(
                MSVC_SYSTEM_LIBS.contains(&required),
                "missing required MSVC lib: {required}"
            );
        }
    }

    #[test]
    fn parse_linker_command_splits_wrappers_and_preserves_existing_spaced_paths() {
        // Wrapper with extra args.
        let (prog, args) = parse_linker_command(OsStr::new("ccache cc"));
        assert_eq!(prog, OsString::from("ccache"));
        assert_eq!(args, vec![OsString::from("cc")]);

        // Cross-compiler with flags.
        let (prog, args) = parse_linker_command(OsStr::new("zig cc -target x86_64-linux-gnu"));
        assert_eq!(prog, OsString::from("zig"));
        assert_eq!(
            args,
            vec![
                OsString::from("cc"),
                OsString::from("-target"),
                OsString::from("x86_64-linux-gnu"),
            ]
        );

        // Existing path with spaces must NOT be split.
        let tmp = tempfile::tempdir().unwrap();
        let spaced = tmp.path().join("my linker dir").join("fake-cc");
        fs::create_dir_all(spaced.parent().unwrap()).unwrap();
        fs::write(&spaced, b"#!/bin/sh\n").unwrap();
        let (prog, args) = parse_linker_command(spaced.as_os_str());
        assert_eq!(prog, spaced.as_os_str());
        assert!(args.is_empty());
    }

    #[test]
    fn safe_linker_path_prefixes_leading_dash_relative_paths() {
        assert_eq!(
            safe_linker_path(Path::new("-foo.a"), false),
            PathBuf::from("./-foo.a")
        );
        assert_eq!(
            safe_linker_path(Path::new("-dir/app"), false),
            PathBuf::from("./-dir/app")
        );
        assert_eq!(
            safe_linker_path(Path::new("-foo.lib"), true),
            PathBuf::from("./-foo.lib")
        );
        assert_eq!(
            safe_linker_path(Path::new("normal/path.a"), false),
            PathBuf::from("normal/path.a")
        );
        #[cfg(unix)]
        assert_eq!(
            safe_linker_path(Path::new("/abs/path/-foo.a"), false),
            PathBuf::from("/abs/path/-foo.a")
        );
    }

    #[test]
    fn darwin_arch_flag_matches_triple() {
        assert_eq!(darwin_arch_flag("aarch64-apple-darwin"), Some("arm64"));
        assert_eq!(darwin_arch_flag("x86_64-apple-darwin"), Some("x86_64"));
        assert_eq!(darwin_arch_flag("riscv64-apple-darwin"), None);
    }

    #[test]
    fn replace_file_with_backup_replaces_existing_and_rolls_back_on_error() {
        let tmp = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(tmp.path()).unwrap();
        let target = tmp.path().join("app");
        let staged = staging.path().join("out");

        fs::write(&target, b"old-binary").unwrap();
        fs::write(&staged, b"new-binary").unwrap();

        replace_file_with_backup(&staged, &target, staging.path()).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        assert!(!staging.path().join("output.backup").exists());

        // Rollback when `staged` is missing preserves existing `target`.
        let missing_staged = staging.path().join("does-not-exist");
        assert!(replace_file_with_backup(&missing_staged, &target, staging.path()).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
    }

    #[test]
    fn parse_native_static_libs_strips_ansi_color_codes() {
        assert!(parse_native_static_libs(" \x1b[0m\n").is_empty());
        assert_eq!(
            parse_native_static_libs(" \x1b[1m-lfoo\x1b[0m -lbar\x1b[0m "),
            vec!["-lfoo", "-lbar"]
        );
    }

    #[test]
    fn parse_native_static_libs_preserves_quoted_paths_with_spaces() {
        let parsed = parse_native_static_libs(
            r#"-framework Security -liconv "C:\Program Files (x86)\Windows Kits\10\um\x64\crypt32.lib" '/opt/my lib/libfoo.a' -lSystem"#,
        );
        assert_eq!(
            parsed,
            vec![
                "-framework",
                "Security",
                "-liconv",
                r"C:\Program Files (x86)\Windows Kits\10\um\x64\crypt32.lib",
                "/opt/my lib/libfoo.a",
                "-lSystem",
            ]
        );
    }

    #[test]
    fn resolve_runtime_lib_finds_toolchain_and_baml_home_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let target = "x86_64-unknown-linux-gnu";
        let exe_dir = tmp.path().join("toolchain/bin");
        let rel_lib_dir = tmp.path().join("toolchain/lib").join(target);
        let baml_home = tmp.path().join("baml_home");
        let home_lib_dir = baml_home
            .join("toolchains")
            .join(baml_version::CANONICAL_VERSION)
            .join("lib")
            .join(target);
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&home_lib_dir).unwrap();
        fs::write(home_lib_dir.join("libbex2_runtime.a"), b"home").unwrap();

        let env = ToolchainEnv {
            exe_dir: Some(exe_dir),
            baml_home: Some(baml_home),
            host_triple: "aarch64-apple-darwin".to_string(),
            ..Default::default()
        };

        // Falls back to `$BAML_HOME/toolchains/<VER>/lib/<target>/`.
        assert_eq!(
            resolve_runtime_lib_in(&env, None, None, target).unwrap(),
            home_lib_dir.join("libbex2_runtime.a")
        );

        // `<exe_dir>/../lib/<target>/` takes precedence over `$BAML_HOME`.
        fs::create_dir_all(&rel_lib_dir).unwrap();
        fs::write(rel_lib_dir.join("libbex2_runtime.a"), b"rel").unwrap();
        assert_eq!(
            resolve_runtime_lib_in(&env, None, None, target).unwrap(),
            rel_lib_dir.join("libbex2_runtime.a")
        );
    }

    #[test]
    fn resolve_runtime_lib_prefers_baml_toolchain_dir_and_supports_dev_home() {
        let tmp = tempfile::tempdir().unwrap();
        let target = "x86_64-unknown-linux-musl";
        let baml_home = tmp.path().join("baml_home");
        let dev_lib_dir = baml_home.join("toolchains/dev/lib").join(target);
        fs::create_dir_all(&dev_lib_dir).unwrap();
        fs::write(dev_lib_dir.join("libbex2_runtime.a"), b"dev").unwrap();

        let mut env = ToolchainEnv {
            baml_home: Some(baml_home),
            host_triple: "aarch64-apple-darwin".to_string(),
            ..Default::default()
        };

        // `$BAML_HOME/toolchains/dev/lib/<TRIPLE>/` works as a fallback.
        assert_eq!(
            resolve_runtime_lib_in(&env, None, None, target).unwrap(),
            dev_lib_dir.join("libbex2_runtime.a")
        );

        // Explicit `BAML_TOOLCHAIN_DIR` takes precedence over `$BAML_HOME` and `<exe_dir>/../lib`.
        let tc_dir = tmp.path().join("custom_tc");
        let tc_lib = tc_dir.join("lib").join(target);
        fs::create_dir_all(&tc_lib).unwrap();
        fs::write(tc_lib.join("libbex2_runtime.a"), b"tc").unwrap();
        env.toolchain_dir = Some(tc_dir);
        assert_eq!(
            resolve_runtime_lib_in(&env, None, None, target).unwrap(),
            tc_lib.join("libbex2_runtime.a")
        );
    }

    #[test]
    fn resolve_baml_lld_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let host = "aarch64-apple-darwin";
        let lld_name = format!("baml-lld{}", std::env::consts::EXE_SUFFIX);
        let rust_lld_name = format!("rust-lld{}", std::env::consts::EXE_SUFFIX);

        let env_lld = tmp.path().join("env_lld");
        let tc_dir = tmp.path().join("tc");
        let tc_lld = tc_dir.join("bin").join(&lld_name);
        let exe_dir = tmp.path().join("exe_bin");
        let exe_lld = exe_dir.join(&lld_name);
        let rust_sysroot = tmp.path().join("rust_sysroot");
        let rust_lld = rust_sysroot
            .join("lib/rustlib")
            .join(host)
            .join("bin")
            .join(&rust_lld_name);

        for p in [&env_lld, &tc_lld, &exe_lld, &rust_lld] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"fake-lld").unwrap();
        }

        let mut env = ToolchainEnv {
            toolchain_dir: Some(tc_dir),
            exe_dir: Some(exe_dir),
            rustc_sysroot: Some(rust_sysroot),
            host_triple: host.to_string(),
            ..Default::default()
        };

        // 1. BAML_LLD wins over everything.
        assert_eq!(
            resolve_baml_lld_in(&env, Some(env_lld.as_os_str())).unwrap(),
            env_lld
        );
        // 2. BAML_TOOLCHAIN_DIR/bin/baml-lld wins over exe_dir and rustup.
        assert_eq!(resolve_baml_lld_in(&env, None).unwrap(), tc_lld);
        // 3. <exe_dir>/baml-lld wins over rustup.
        env.toolchain_dir = None;
        assert_eq!(resolve_baml_lld_in(&env, None).unwrap(), exe_lld);
        // 4. Rustup rust-lld fallback.
        env.exe_dir = None;
        assert_eq!(resolve_baml_lld_in(&env, None).unwrap(), rust_lld);
    }

    #[test]
    fn resolve_sysroot_prefers_env_then_runtime_sibling_then_rustup_musl() {
        let tmp = tempfile::tempdir().unwrap();
        let target = "x86_64-unknown-linux-musl";
        let env_sys = tmp.path().join("env_sysroot");
        let rt_dir = tmp.path().join("rt");
        let rt_sys = rt_dir.join("sysroot");
        let rust_sys = tmp.path().join("rust_sys");
        let self_contained = rust_sys
            .join("lib/rustlib")
            .join(target)
            .join("lib/self-contained");
        fs::create_dir_all(&env_sys).unwrap();
        fs::create_dir_all(&rt_sys).unwrap();
        fs::create_dir_all(&self_contained).unwrap();
        fs::write(self_contained.join("libc.a"), b"musl").unwrap();

        let env = ToolchainEnv {
            rustc_sysroot: Some(rust_sys),
            host_triple: "aarch64-apple-darwin".to_string(),
            ..Default::default()
        };

        assert_eq!(
            resolve_sysroot_in(&env, Some(env_sys.as_os_str()), Some(&rt_dir), target).unwrap(),
            env_sys
        );
        assert_eq!(
            resolve_sysroot_in(&env, None, Some(&rt_dir), target).unwrap(),
            rt_sys
        );
        assert_eq!(
            resolve_sysroot_in(&env, None, None, target).unwrap(),
            self_contained
        );
    }

    #[test]
    fn build_lld_linux_musl_executable_args_orders_crt_and_filters_builtin_libs() {
        let (_tmp, sysroot) = make_sysroot(&[
            "crt1.o",
            "crti.o",
            "crtbeginT.o",
            "libc.a",
            "libunwind.a",
            "crtend.o",
            "crtn.o",
        ]);
        let lld = Path::new("/opt/bin/baml-lld");
        let extras = ExtraLinkInputs {
            objects: Vec::new(),
            archives: vec![PathBuf::from("/tmp/libbaml_native_umbrella.a")],
            lib_dirs: vec![PathBuf::from("/tmp/custom_libs")],
            framework_dirs: Vec::new(),
            native_static_libs: vec!["-lunwind".into(), "-lc".into(), "-lm".into(), "-lz".into()],
            ..ExtraLinkInputs::default()
        };
        let strs = lld_args_strings(
            lld,
            "x86_64-unknown-linux-musl",
            NativeOutputKind::Executable,
            &sysroot,
            &[PathBuf::from("/tmp/libstd_fs.a")],
            &extras,
            true,
        )
        .unwrap();

        assert_eq!(&strs[0..2], &["-flavor", "gnu"]);
        assert!(strs.windows(2).any(|w| w == ["-m", "elf_x86_64"]));
        assert!(strs.contains(&"--static".to_string()));
        assert!(strs.contains(&"--gc-sections".to_string()));
        assert!(strs.contains(&"--strip-debug".to_string()));
        assert!(strs.windows(2).any(|w| w == ["-z", "noexecstack"]));
        // Built-in musl libs stripped; custom `-lz` preserved inside group.
        assert!(!strs.contains(&"-lc".to_string()));
        assert!(!strs.contains(&"-lunwind".to_string()));
        assert!(!strs.contains(&"-lm".to_string()));
        assert!(strs.contains(&"-lz".to_string()));

        // Verify CRT bookend ordering: crt1 -> crti -> crtbeginT -> module.o -> --start-group -> libc.a -> libunwind.a -> --end-group -> crtend -> crtn
        let pos = |needle: &str| {
            strs.iter()
                .position(|s| s.ends_with(needle))
                .unwrap_or_else(|| panic!("missing `{needle}` in {strs:?}"))
        };
        assert!(pos("crt1.o") < pos("crti.o"));
        assert!(pos("crti.o") < pos("crtbeginT.o"));
        assert!(pos("crtbeginT.o") < pos("module.o"));
        assert!(pos("module.o") < pos("--start-group"));
        assert!(pos("--start-group") < pos("libbex2_runtime.a"));
        assert!(pos("libbex2_runtime.a") < pos("libc.a"));
        assert!(pos("libc.a") < pos("libunwind.a"));
        assert!(pos("libunwind.a") < pos("--end-group"));
        assert!(pos("--end-group") < pos("crtend.o"));
        assert!(pos("crtend.o") < pos("crtn.o"));

        // Verify aarch64 emulation flag and dev mode omitting `--strip-debug`.
        let aarch64_strs = lld_args_strings(
            lld,
            "aarch64-unknown-linux-musl",
            NativeOutputKind::Executable,
            &sysroot,
            &[],
            &ExtraLinkInputs::default(),
            false,
        )
        .unwrap();
        assert!(aarch64_strs.windows(2).any(|w| w == ["-m", "aarch64linux"]));
        assert!(!aarch64_strs.contains(&"--strip-debug".to_string()));
    }

    #[test]
    fn build_lld_linux_gnu_shared_args_filters_to_sysroot_libs() {
        // Simulate modern glibc >= 2.34 stub sysroot: libc.so, libm.so, versioned libgcc_s.so.1;
        // no separate libpthread.so / libdl.so / librt.so / libutil.so.
        let (_tmp, sysroot) = make_sysroot(&["libc.so", "libm.so", "libgcc_s.so.1"]);
        let lld = Path::new("/opt/bin/rust-lld");
        let extras = ExtraLinkInputs {
            objects: Vec::new(),
            archives: vec![PathBuf::from("/tmp/libbaml_native_umbrella.a")],
            lib_dirs: Vec::new(),
            framework_dirs: Vec::new(),
            native_static_libs: vec![
                "-lgcc_s".into(),
                "-lutil".into(),
                "-lrt".into(),
                "-lpthread".into(),
                "-lm".into(),
                "-ldl".into(),
                "-lc".into(),
                "-lcustom".into(),
            ],
            ..ExtraLinkInputs::default()
        };
        let strs = lld_args_strings(
            lld,
            "x86_64-unknown-linux-gnu",
            NativeOutputKind::SharedLibrary,
            &sysroot,
            &[],
            &extras,
            true,
        )
        .unwrap();

        assert_eq!(&strs[0..2], &["-flavor", "gnu"]);
        assert!(strs.contains(&"-shared".to_string()));
        assert!(strs.contains(&"--strip-debug".to_string()));
        for z in ["noexecstack", "defs", "text", "relro", "now"] {
            assert!(strs.windows(2).any(|w| w == ["-z", z]), "missing -z {z}");
        }
        assert!(strs.windows(2).any(|w| w == ["-soname", "libdemo.so"]));
        assert!(strs.contains(&"-lc".to_string()));
        assert!(strs.contains(&"-lm".to_string()));
        assert!(strs.contains(&"-l:libgcc_s.so.1".to_string()));
        assert!(strs.contains(&"-lcustom".to_string()));
        // Absent split glibc libs are omitted cleanly.
        for absent in ["-lpthread", "-lutil", "-ldl", "-lrt"] {
            assert!(!strs.contains(&absent.to_string()), "unexpected {absent}");
        }

        // Verify musl shared args also emit hardening `-z` flags and respect `release_mode`.
        let musl_strs = lld_args_strings(
            lld,
            "x86_64-unknown-linux-musl",
            NativeOutputKind::SharedLibrary,
            &sysroot,
            &[],
            &ExtraLinkInputs::default(),
            false,
        )
        .unwrap();
        assert!(!musl_strs.contains(&"--strip-debug".to_string()));
        for z in ["defs", "text", "relro", "now"] {
            assert!(
                musl_strs.windows(2).any(|w| w == ["-z", z]),
                "missing -z {z}"
            );
        }
    }

    #[test]
    fn build_lld_linux_gnu_executable_args_sets_dynamic_linker_and_pie() {
        let (_tmp, sysroot) = make_sysroot(&["libc.so"]);
        let lld = Path::new("/opt/bin/baml-lld");
        let empty = ExtraLinkInputs::default();

        // Missing Scrt1.o / crt1.o yields a clear error.
        let err = lld_args_strings(
            lld,
            "x86_64-unknown-linux-gnu",
            NativeOutputKind::Executable,
            &sysroot,
            &[],
            &empty,
            true,
        )
        .unwrap_err();
        assert!(format!("{err}").contains("Scrt1.o"), "{err}");

        // With Scrt1.o, emits `-pie`, `--strip-debug` in release mode, and `--dynamic-linker`.
        for crt in ["Scrt1.o", "crti.o", "crtn.o"] {
            fs::write(sysroot.join(crt), b"crt").unwrap();
        }

        let strs = lld_args_strings(
            lld,
            "x86_64-unknown-linux-gnu",
            NativeOutputKind::Executable,
            &sysroot,
            &[],
            &empty,
            true,
        )
        .unwrap();
        assert!(strs.contains(&"-pie".to_string()));
        assert!(strs.contains(&"--strip-debug".to_string()));
        assert!(
            strs.windows(2)
                .any(|w| w == ["--dynamic-linker", "/lib64/ld-linux-x86-64.so.2"])
        );

        let aarch64_strs = lld_args_strings(
            lld,
            "aarch64-unknown-linux-gnu",
            NativeOutputKind::Executable,
            &sysroot,
            &[],
            &empty,
            false,
        )
        .unwrap();
        assert!(!aarch64_strs.contains(&"--strip-debug".to_string()));
        assert!(
            aarch64_strs
                .windows(2)
                .any(|w| w == ["--dynamic-linker", "/lib/ld-linux-aarch64.so.1"])
        );
    }

    #[test]
    fn build_lld_linux_gnu_places_custom_libs_before_syslibs_and_links_libgcc() {
        let (_tmp, sysroot) = make_sysroot(&[
            "Scrt1.o",
            "crti.o",
            "crtn.o",
            "libc.so",
            "libm.so",
            "libgcc_s.so",
            "libgcc.a",
        ]);
        let lld = Path::new("/opt/bin/rust-lld");
        let extras = ExtraLinkInputs {
            objects: Vec::new(),
            archives: Vec::new(),
            lib_dirs: Vec::new(),
            framework_dirs: Vec::new(),
            native_static_libs: vec!["-lcustom".into(), "-lc".into(), "-lgcc".into()],
            ..ExtraLinkInputs::default()
        };
        let strs = lld_args_strings(
            lld,
            "aarch64-unknown-linux-gnu",
            NativeOutputKind::Executable,
            &sysroot,
            &[],
            &extras,
            true,
        )
        .unwrap();

        let pos = |needle: &str| {
            strs.iter()
                .position(|s| s == needle)
                .unwrap_or_else(|| panic!("missing `{needle}` in {strs:?}"))
        };
        assert!(pos("-lcustom") < pos("--end-group"));
        assert!(pos("--end-group") < pos("-lc"));
        assert!(pos("-lgcc_s") < pos("-lgcc"));
        assert_eq!(strs.iter().filter(|s| s.as_str() == "-lgcc").count(), 1);
    }

    #[test]
    fn read_sdk_toolchain_channel_reads_installed_rust_toolchain_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let tc = tmp.path().join("tc");
        fs::create_dir_all(tc.join("rust")).unwrap();
        fs::write(
            tc.join("rust/rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.98.0\"\n",
        )
        .unwrap();
        let env = ToolchainEnv {
            toolchain_dir: Some(tc),
            host_triple: "x86_64-unknown-linux-gnu".to_string(),
            ..Default::default()
        };
        assert_eq!(read_sdk_toolchain_channel(&env).as_deref(), Some("1.98.0"));
    }

    #[test]
    fn rust_lld_dll_dir_finds_sysroot_bin_and_lib_only_for_rustup_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let sysroot = tmp.path().join("rust-1.98.0");
        let sysroot_bin = sysroot.join("bin");
        let sysroot_lib = sysroot.join("lib");
        let lld = sysroot
            .join("lib/rustlib/x86_64-pc-windows-msvc/bin")
            .join("rust-lld.exe");
        fs::create_dir_all(&sysroot_bin).unwrap();
        fs::create_dir_all(lld.parent().unwrap()).unwrap();
        fs::write(&lld, b"lld").unwrap();

        assert_eq!(rust_lld_dll_dir(&lld), Some(sysroot_bin));
        assert_eq!(rust_lld_dylib_dir(&lld), Some(sysroot_lib));
        assert_eq!(rust_lld_dll_dir(Path::new("/usr/bin/ld.lld")), None);
        assert_eq!(rust_lld_dylib_dir(Path::new("/usr/bin/ld.lld")), None);
    }

    #[test]
    fn install_target_lib_files_replaces_partial_dir_and_keeps_complete_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let target = "aarch64-unknown-linux-gnu";
        let dest = tmp.path().join("lib").join(target);

        // Pre-existing empty/partial directory (missing libbex2_runtime.a) is replaced cleanly.
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("stale.tmp"), b"stale").unwrap();
        let installed = install_target_lib_files(
            tmp.path(),
            target,
            &[
                (PathBuf::from("libbex2_runtime.a"), b"runtime-v1".to_vec()),
                (PathBuf::from("sysroot/libc.so"), b"libc".to_vec()),
            ],
        )
        .unwrap();
        assert_eq!(installed, dest);
        assert_eq!(
            fs::read(dest.join("libbex2_runtime.a")).unwrap(),
            b"runtime-v1"
        );
        assert!(!dest.join("stale.tmp").exists());

        // An already-complete installation is left untouched (concurrent-install safety).
        install_target_lib_files(
            tmp.path(),
            target,
            &[(PathBuf::from("libbex2_runtime.a"), b"runtime-v2".to_vec())],
        )
        .unwrap();
        assert_eq!(
            fs::read(dest.join("libbex2_runtime.a")).unwrap(),
            b"runtime-v1"
        );
    }
}
