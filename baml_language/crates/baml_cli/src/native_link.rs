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
const STD_LIB_DIR_ENV: &str = "BAML_NATIVE_STD_LIB_DIR";
const BAML_HOME_ENV: &str = "BAML_HOME";
const BAML_TOOLCHAIN_DIR_ENV: &str = "BAML_TOOLCHAIN_DIR";
const BAML_LLD_ENV: &str = "BAML_LLD";
const BAML_SYSROOT_ENV: &str = "BAML_SYSROOT";
const BAML_RUSTC_ENV: &str = "BAML_RUSTC";
const BAML_CC_ENV: &str = "BAML_CC";
const CC_ENV: &str = "CC";

/// Output artifact kind for native AOT linking (`baml pack --native [--shared]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum NativeOutputKind {
    #[default]
    Executable,
    SharedLibrary,
}

/// Additional linker inputs produced by a BEP-092 Option A Cargo umbrella build.
#[derive(Debug, Clone, Default)]
pub(crate) struct ExtraLinkInputs {
    /// Additional static archives (e.g. `libbaml_native_umbrella.a`).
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

/// Static library filename for `bex2_runtime` on `target_triple`.
pub(crate) fn runtime_lib_filename(target_triple: &str) -> &'static str {
    if is_windows_msvc(target_triple) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    }
}

/// Static library filename for a native Rust stdlib crate (e.g. `std_fs`) on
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
pub(crate) fn host_target_triple() -> String {
    baml_release::release_host_target_triple()
        .map(str::to_string)
        .unwrap_or_else(|_| baml_cranelift::TargetTriple::host().0)
}

/// Resolve `$BAML_HOME`, defaulting to `$HOME/.baml` (or `$USERPROFILE/.baml` on Windows).
pub(crate) fn baml_home_dir() -> Option<PathBuf> {
    if let Some(val) = non_empty_os_var(BAML_HOME_ENV) {
        return Some(PathBuf::from(val));
    }
    non_empty_os_var("HOME")
        .or_else(|| non_empty_os_var("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".baml"))
}

/// Resolve explicit `$BAML_TOOLCHAIN_DIR` override (e.g. `/tmp/baml-xcompile-home/toolchains/dev`).
pub(crate) fn baml_toolchain_dir() -> Option<PathBuf> {
    non_empty_os_var(BAML_TOOLCHAIN_DIR_ENV).map(PathBuf::from)
}

/// Candidate toolchain library directories for `target_triple`, in priority order:
/// 1. `$BAML_TOOLCHAIN_DIR/lib/<target_triple>` (explicit toolchain dir override)
/// 2. `<exe_dir>/../lib/<target_triple>` (installed toolchain sibling)
/// 3. `$BAML_HOME/toolchains/<VER>/lib/<target_triple>`
/// 4. `$BAML_HOME/toolchains/dev/lib/<target_triple>`
/// 5. Local dev `target/` fallback (when `target_triple == host_triple`):
///    - `<exe_dir>/..` if `exe_dir` is `.../deps`
///    - `<exe_dir>` sibling profile (`target/debug` <-> `target/release`)
///    - compile-time workspace `target/{debug,release}` when running a dev build.
fn toolchain_lib_dirs(
    toolchain_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
    include_dev_fallback: bool,
) -> Vec<(String, PathBuf)> {
    let mut dirs = Vec::new();
    let mut push_unique = |label: String, dir: PathBuf| {
        if !dirs.iter().any(|(_, existing)| existing == &dir) {
            dirs.push((label, dir));
        }
    };

    if let Some(dir) = toolchain_dir {
        push_unique(
            format!("{BAML_TOOLCHAIN_DIR_ENV} toolchain"),
            dir.join("lib").join(target_triple),
        );
    }

    if let Some(dir) = exe_dir
        && let Some(parent) = dir.parent()
    {
        let rel_lib = parent.join("lib").join(target_triple);
        push_unique("toolchain lib beside executable".to_string(), rel_lib);
    }

    if let Some(home) = baml_home {
        let ver = baml_version::CANONICAL_VERSION;
        push_unique(
            format!("BAML_HOME toolchain ({ver})"),
            home.join("toolchains")
                .join(ver)
                .join("lib")
                .join(target_triple),
        );
        push_unique(
            "BAML_HOME dev toolchain".to_string(),
            home.join("toolchains")
                .join("dev")
                .join("lib")
                .join(target_triple),
        );
    }

    if include_dev_fallback && target_triple == host_triple {
        if let Some(dir) = exe_dir {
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
            && let Some(workspace_root) = Path::new(manifest_dir).parent().and_then(Path::parent)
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

/// Discover the prebuilt `bex2_runtime` static library (`libbex2_runtime.a` /
/// `bex2_runtime.lib`) for `target_triple`.
///
/// Resolution order:
/// 1. Explicit `--runtime-lib <PATH>`.
/// 2. `BAML_RUNTIME_LIB` environment variable (if non-empty).
/// 3. Sibling of the current executable (`<exe_dir>/<runtime_lib_filename>`),
///    when linking for the host target.
/// 4. `$BAML_TOOLCHAIN_DIR/lib/<target_triple>/<runtime_lib_filename>`.
/// 5. `<exe_dir>/../lib/<target_triple>/<runtime_lib_filename>`.
/// 6. `$BAML_HOME/toolchains/<VER>/lib/<target_triple>/<runtime_lib_filename>`
///    (and `dev/` fallback).
/// 7. Local dev `target/{debug,release}/` fallback (host target only).
pub(crate) fn resolve_runtime_lib(explicit: Option<&Path>, target_triple: &str) -> Result<PathBuf> {
    let env_val = non_empty_os_var(RUNTIME_LIB_ENV);
    let toolchain_dir = baml_toolchain_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let baml_home = baml_home_dir();
    let host = host_target_triple();
    resolve_runtime_lib_with_toolchain(
        explicit,
        env_val.as_deref(),
        toolchain_dir.as_deref(),
        exe_dir.as_deref(),
        baml_home.as_deref(),
        target_triple,
        &host,
        true,
    )
}

#[cfg(test)]
fn resolve_runtime_lib_with(
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    exe_dir: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
) -> Result<PathBuf> {
    resolve_runtime_lib_with_toolchain(
        explicit,
        env_val,
        None,
        exe_dir,
        None,
        target_triple,
        host_triple,
        false,
    )
}

#[cfg(test)]
fn resolve_runtime_lib_with_home(
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
    include_dev_fallback: bool,
) -> Result<PathBuf> {
    resolve_runtime_lib_with_toolchain(
        explicit,
        env_val,
        None,
        exe_dir,
        baml_home,
        target_triple,
        host_triple,
        include_dev_fallback,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_runtime_lib_with_toolchain(
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    toolchain_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
    include_dev_fallback: bool,
) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return validate_runtime_lib_file(path, "--runtime-lib");
    }

    if let Some(raw) = env_val {
        let path = PathBuf::from(raw);
        return validate_runtime_lib_file(&path, RUNTIME_LIB_ENV);
    }

    let filename = runtime_lib_filename(target_triple);
    let is_host = target_triple == host_triple;
    let mut searched = vec![format!(
        "environment variable `{RUNTIME_LIB_ENV}` (not set)"
    )];

    if is_host {
        if let Some(dir) = exe_dir {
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
            "skipped host executable sibling because target `{target_triple}` differs from host `{host_triple}`"
        ));
    }

    for (label, dir) in toolchain_lib_dirs(
        toolchain_dir,
        exe_dir,
        baml_home,
        target_triple,
        host_triple,
        include_dev_fallback,
    ) {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            return Ok(candidate);
        }
        searched.push(format!("{label} (`{}`)", candidate.display()));
    }

    let searched_list = searched
        .into_iter()
        .map(|entry| format!("  - {entry}"))
        .collect::<Vec<_>>()
        .join("\n");

    anyhow::bail!(
        "could not locate `{filename}` for target `{target_triple}`.\n\
         Searched:\n\
         {searched_list}\n\
         Build the static runtime with `cargo build -p bex2_runtime --features entry`, \
         or pass its path via `--runtime-lib <PATH>` or `{RUNTIME_LIB_ENV}=<PATH>`."
    )
}

fn validate_runtime_lib_file(path: &Path, source: &str) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if path.is_dir() {
        anyhow::bail!(
            "runtime library path `{}` (from `{source}`) is a directory, not a static library file",
            path.display()
        );
    }
    anyhow::bail!(
        "runtime library not found at `{}` (from `{source}`). \
         Build it with `cargo build -p bex2_runtime --features entry` or verify the path.",
        path.display()
    )
}

/// Discover the prebuilt static archives for every required native Rust stdlib
/// crate in `needed_crates` (`lib<crate>.a` / `<crate>.lib`).
///
/// Resolution order per crate:
/// 1. Explicit `--std-lib-dir <DIR>` (`<dir>/<filename>`).
/// 2. `BAML_NATIVE_STD_LIB_DIR` environment variable (if non-empty).
/// 3. Sibling of `runtime_lib` (`<runtime_lib_dir>/<filename>`).
/// 4. Sibling of the current executable (`<exe_dir>/<filename>`), when linking
///    for the host target.
/// 5. `$BAML_TOOLCHAIN_DIR/lib/<target_triple>/<filename>`.
/// 6. `<exe_dir>/../lib/<target_triple>/<filename>`.
/// 7. `$BAML_HOME/toolchains/<VER>/lib/<target_triple>/<filename>`
///    (and `dev/` fallback).
/// 8. Local dev `target/{debug,release}/` fallback (host target only).
pub(crate) fn resolve_std_libs<'a>(
    needed_crates: impl IntoIterator<Item = &'a str>,
    explicit_dir: Option<&Path>,
    runtime_lib: &Path,
    target_triple: &str,
) -> Result<Vec<PathBuf>> {
    let crates: Vec<&str> = needed_crates.into_iter().collect();
    if crates.is_empty() {
        return Ok(Vec::new());
    }
    let env_dir = non_empty_os_var(STD_LIB_DIR_ENV);
    let toolchain_dir = baml_toolchain_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let baml_home = baml_home_dir();
    let host = host_target_triple();
    resolve_std_libs_with_toolchain(
        &crates,
        explicit_dir,
        env_dir.as_deref(),
        runtime_lib.parent(),
        toolchain_dir.as_deref(),
        exe_dir.as_deref(),
        baml_home.as_deref(),
        target_triple,
        &host,
        true,
    )
}

#[cfg(test)]
fn resolve_std_libs_with(
    needed_crates: &[&str],
    explicit_dir: Option<&Path>,
    env_dir: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
) -> Result<Vec<PathBuf>> {
    resolve_std_libs_with_toolchain(
        needed_crates,
        explicit_dir,
        env_dir,
        runtime_lib_dir,
        None,
        exe_dir,
        None,
        target_triple,
        host_triple,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_std_libs_with_toolchain(
    needed_crates: &[&str],
    explicit_dir: Option<&Path>,
    env_dir: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    toolchain_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
    include_dev_fallback: bool,
) -> Result<Vec<PathBuf>> {
    if needed_crates.is_empty() {
        return Ok(Vec::new());
    }

    if let Some(dir) = explicit_dir {
        validate_std_lib_dir(dir, "--std-lib-dir")?;
        return needed_crates
            .iter()
            .map(|crate_name| {
                let filename = std_lib_filename(crate_name, target_triple);
                let path = dir.join(&filename);
                validate_std_lib_file(&path, crate_name, "--std-lib-dir")
            })
            .collect();
    }

    if let Some(raw) = env_dir {
        let dir = PathBuf::from(raw);
        validate_std_lib_dir(&dir, STD_LIB_DIR_ENV)?;
        return needed_crates
            .iter()
            .map(|crate_name| {
                let filename = std_lib_filename(crate_name, target_triple);
                let path = dir.join(&filename);
                validate_std_lib_file(&path, crate_name, STD_LIB_DIR_ENV)
            })
            .collect();
    }

    let is_host = target_triple == host_triple;
    let fallback_dirs = toolchain_lib_dirs(
        toolchain_dir,
        exe_dir,
        baml_home,
        target_triple,
        host_triple,
        include_dev_fallback,
    );
    let mut resolved = Vec::with_capacity(needed_crates.len());
    for crate_name in needed_crates {
        let filename = std_lib_filename(crate_name, target_triple);
        let mut searched = vec![format!(
            "environment variable `{STD_LIB_DIR_ENV}` (not set)"
        )];

        if let Some(dir) = runtime_lib_dir {
            let sibling = dir.join(&filename);
            if sibling.is_file() {
                resolved.push(sibling);
                continue;
            }
            searched.push(format!(
                "sibling of runtime library (`{}`)",
                sibling.display()
            ));
        }

        if is_host {
            if let Some(dir) = exe_dir {
                let sibling = dir.join(&filename);
                if sibling.is_file() {
                    resolved.push(sibling);
                    continue;
                }
                searched.push(format!(
                    "sibling of current executable (`{}`)",
                    sibling.display()
                ));
            }
        } else {
            searched.push(format!(
                "skipped host executable sibling because target `{target_triple}` differs from host `{host_triple}`"
            ));
        }

        let mut found = None;
        for (label, dir) in &fallback_dirs {
            let candidate = dir.join(&filename);
            if candidate.is_file() {
                found = Some(candidate);
                break;
            }
            searched.push(format!("{label} (`{}`)", candidate.display()));
        }
        if let Some(path) = found {
            resolved.push(path);
            continue;
        }

        let searched_list = searched
            .into_iter()
            .map(|entry| format!("  - {entry}"))
            .collect::<Vec<_>>()
            .join("\n");

        anyhow::bail!(
            "program requires native stdlib crate `{crate_name}`, but could not locate `{filename}` for target `{target_triple}`.\n\
             Searched:\n\
             {searched_list}\n\
             Build the static archive with `cargo build -p {crate_name}`, \
             or pass its directory via `--std-lib-dir <DIR>` or `{STD_LIB_DIR_ENV}=<DIR>`."
        );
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

fn validate_std_lib_file(path: &Path, crate_name: &str, source: &str) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if path.is_dir() {
        anyhow::bail!(
            "stdlib archive path `{}` for `{crate_name}` (from `{source}`) is a directory, not a static library file",
            path.display()
        );
    }
    anyhow::bail!(
        "stdlib archive for `{crate_name}` not found at `{}` (from `{source}`). \
         Build it with `cargo build -p {crate_name}` or verify the directory.",
        path.display()
    )
}

/// Resolve the bundled or rustup `baml-lld` (`rust-lld`) linker executable.
///
/// Resolution order:
/// 1. `BAML_LLD` environment variable (if non-empty).
/// 2. `$BAML_TOOLCHAIN_DIR/bin/baml-lld`.
/// 3. `<exe_dir>/baml-lld` and `<exe_dir>/../bin/baml-lld`.
/// 4. `$BAML_HOME/toolchains/<VER>/bin/baml-lld` (and `dev/` fallback).
/// 5. Rustup's `rust-lld` (`<rustc_sysroot>/lib/rustlib/<host>/bin/rust-lld`).
/// 6. `baml-lld` on `PATH`.
pub(crate) fn resolve_baml_lld() -> Result<PathBuf> {
    let env_val = non_empty_os_var(BAML_LLD_ENV);
    let toolchain_dir = baml_toolchain_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let baml_home = baml_home_dir();
    let rustc_sysroot = query_rustc_sysroot();
    let host = host_target_triple();
    resolve_baml_lld_with(
        env_val.as_deref(),
        toolchain_dir.as_deref(),
        exe_dir.as_deref(),
        baml_home.as_deref(),
        rustc_sysroot.as_deref(),
        &host,
    )
}

fn lld_exe_name(stem: &str) -> String {
    #[cfg(windows)]
    {
        format!("{stem}.exe")
    }
    #[cfg(not(windows))]
    {
        stem.to_string()
    }
}

fn resolve_baml_lld_with(
    env_val: Option<&OsStr>,
    toolchain_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    rustc_sysroot: Option<&Path>,
    host_triple: &str,
) -> Result<PathBuf> {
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

    let baml_lld_name = lld_exe_name("baml-lld");
    let rust_lld_name = lld_exe_name("rust-lld");
    let mut searched = vec![format!("environment variable `{BAML_LLD_ENV}` (not set)")];

    if let Some(tc) = toolchain_dir {
        let candidate = tc.join("bin").join(&baml_lld_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
        searched.push(format!(
            "{BAML_TOOLCHAIN_DIR_ENV} bin (`{}`)",
            candidate.display()
        ));
    }

    if let Some(dir) = exe_dir {
        let sibling = dir.join(&baml_lld_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
        searched.push(format!("beside executable (`{}`)", sibling.display()));

        if let Some(parent) = dir.parent() {
            let parent_bin = parent.join("bin").join(&baml_lld_name);
            if parent_bin != sibling {
                if parent_bin.is_file() {
                    return Ok(parent_bin);
                }
                searched.push(format!(
                    "toolchain bin beside executable (`{}`)",
                    parent_bin.display()
                ));
            }
        }
    }

    if let Some(home) = baml_home {
        let ver = baml_version::CANONICAL_VERSION;
        for (label, subdir) in [
            (format!("BAML_HOME toolchain ({ver})"), ver),
            ("BAML_HOME dev toolchain".to_string(), "dev"),
        ] {
            let candidate = home
                .join("toolchains")
                .join(subdir)
                .join("bin")
                .join(&baml_lld_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
            searched.push(format!("{label} (`{}`)", candidate.display()));
        }
    }

    if let Some(sysroot) = rustc_sysroot {
        let host_candidate = sysroot
            .join("lib")
            .join("rustlib")
            .join(host_triple)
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

    if let Some(found) = find_executable_in_path("baml-lld") {
        return Ok(found);
    }

    let searched_list = searched
        .into_iter()
        .map(|entry| format!("  - {entry}"))
        .collect::<Vec<_>>()
        .join("\n");
    anyhow::bail!(
        "could not locate `baml-lld` (or rustup's `rust-lld`) for native cross-linking.\n\
         Searched:\n\
         {searched_list}\n\
         Install a BAML toolchain with `baml-lld`, ensure `rustc` is on PATH, \
         or set `{BAML_LLD_ENV}=<PATH>`."
    )
}

fn query_rustc_sysroot() -> Option<PathBuf> {
    let rustc_bin = non_empty_os_var(BAML_RUSTC_ENV).unwrap_or_else(|| OsString::from("rustc"));
    let output = Command::new(rustc_bin)
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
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

fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let path_var = non_empty_os_var("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Resolve the target sysroot directory containing CRT objects and C libraries
/// (`crt1.o`/`libc.a` for musl, stub `.so`s / linker scripts for glibc).
///
/// Resolution order:
/// 1. `BAML_SYSROOT` environment variable (if non-empty).
/// 2. `<runtime_lib_dir>/sysroot` (or `<runtime_lib_dir>` if it directly contains sysroot files).
/// 3. `<toolchain_lib_dir>/sysroot` across `$BAML_TOOLCHAIN_DIR`, `<exe_dir>/../lib/<target>`,
///    and `$BAML_HOME/toolchains/{<VER>,dev}/lib/<target>`.
/// 4. For `*-unknown-linux-musl`: rustup's `lib/rustlib/<target>/lib/self-contained`.
pub(crate) fn resolve_sysroot(target_triple: &str, runtime_lib: &Path) -> Result<PathBuf> {
    let env_val = non_empty_os_var(BAML_SYSROOT_ENV);
    let toolchain_dir = baml_toolchain_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let baml_home = baml_home_dir();
    let rustc_sysroot = is_linux_musl(target_triple)
        .then(query_rustc_sysroot)
        .flatten();
    let host = host_target_triple();
    resolve_sysroot_with(
        env_val.as_deref(),
        runtime_lib.parent(),
        toolchain_dir.as_deref(),
        exe_dir.as_deref(),
        baml_home.as_deref(),
        rustc_sysroot.as_deref(),
        target_triple,
        &host,
    )
}

fn dir_looks_like_flat_sysroot(dir: &Path) -> bool {
    ["crt1.o", "Scrt1.o", "libc.a", "libc.so"]
        .iter()
        .any(|f| dir.join(f).exists())
}

#[allow(clippy::too_many_arguments)]
fn resolve_sysroot_with(
    env_val: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    toolchain_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    baml_home: Option<&Path>,
    rustc_sysroot: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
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

    if let Some(rt_dir) = runtime_lib_dir {
        let candidate = rt_dir.join("sysroot");
        if candidate.is_dir() {
            return Ok(candidate);
        }
        searched.push(format!(
            "sysroot beside runtime library (`{}`)",
            candidate.display()
        ));
        if dir_looks_like_flat_sysroot(rt_dir) {
            return Ok(rt_dir.to_path_buf());
        }
    }

    for (label, lib_dir) in toolchain_lib_dirs(
        toolchain_dir,
        exe_dir,
        baml_home,
        target_triple,
        host_triple,
        false,
    ) {
        let candidate = lib_dir.join("sysroot");
        if candidate.is_dir() {
            return Ok(candidate);
        }
        searched.push(format!("{label} sysroot (`{}`)", candidate.display()));
        if dir_looks_like_flat_sysroot(&lib_dir) {
            return Ok(lib_dir);
        }
    }

    if is_linux_musl(target_triple)
        && let Some(rsys) = rustc_sysroot
    {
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

    let searched_list = searched
        .into_iter()
        .map(|entry| format!("  - {entry}"))
        .collect::<Vec<_>>()
        .join("\n");
    anyhow::bail!(
        "could not locate target sysroot for `{target_triple}`.\n\
         Searched:\n\
         {searched_list}\n\
         Place target CRT/libc files in `<toolchain>/lib/{target_triple}/sysroot/` \
         or set `{BAML_SYSROOT_ENV}=<DIR>`."
    )
}

/// Link an in-memory Cranelift [`NativeObject`] into either a standalone
/// executable or a shared library (`.so` / `.dylib` / `.dll`), using pure
/// `baml-lld` (`rust-lld`) for Linux cross-linking / shared libraries and
/// platform-native linkers for host / Darwin / MSVC builds.
///
/// When `release_mode` is `true`, Linux `baml-lld` links pass `--strip-debug`
/// to keep release artifacts compact.
#[allow(clippy::too_many_arguments)]
pub(crate) fn link_native_artifact(
    obj: &NativeObject,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    extras: &ExtraLinkInputs,
    output_path: &Path,
    target_triple: &str,
    output_kind: NativeOutputKind,
    release_mode: bool,
) -> Result<()> {
    let host = host_target_triple();
    let is_host = target_triple == host;
    let baml_cc = non_empty_os_var(BAML_CC_ENV);
    let linker_override = if is_linux(target_triple) && !is_host {
        // When cross-linking Linux targets from a non-Linux host (e.g. macOS),
        // do not let a host `CC=clang` hijack pure `baml-lld` cross-linking.
        baml_cc.clone()
    } else {
        resolve_linker_override(target_triple)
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
        &obj_path,
        runtime_lib,
        std_libs,
        extras,
        obj.needs_io_runtime,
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

fn resolve_linker_override(target_triple: &str) -> Option<OsString> {
    resolve_linker_override_from(
        target_triple,
        non_empty_os_var(BAML_CC_ENV),
        non_empty_os_var(CC_ENV),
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

/// Parse the argument list after `native-static-libs:` using quote-aware
/// tokenization so paths containing spaces (such as Windows `.lib` paths or
/// quoted Unix library paths) are never split.
///
/// Inside double quotes, `\"` unescapes to `"`, while other backslashes are
/// preserved literally so Windows paths like `"C:\Program Files\foo.lib"` stay
/// intact. Single quotes preserve every character literally until the closing `'`.
pub(crate) fn parse_native_static_libs(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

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
        "c" | "m" | "pthread" | "dl" | "rt" | "util" | "gcc_s" | "unwind"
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

/// Filter `native-static-libs` tokens for static musl `baml-lld` links:
/// strips standard system/unwind libs already satisfied by `<sysroot>/libc.a`
/// (and optional `<sysroot>/libunwind.a`), while keeping any custom user C
/// libraries (e.g. `-lz`, `/path/to/libfoo.a`).
fn filter_musl_static_libs(raw_args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for arg in unwrap_wl_tokens(raw_args) {
        if let Some(lib_name) = arg.strip_prefix("-l")
            && is_linux_standard_syslib(lib_name)
        {
            continue;
        }
        out.push(arg);
    }
    out
}

/// Collect standard glibc system libraries and filtered `native-static-libs`
/// against the target `<sysroot>` search directories without duplicating or
/// emitting missing glibc>=2.34 split libs (`-lpthread`, `-ldl`, `-lrt`, `-lutil`).
fn collect_glibc_sysroot_libs(
    sysroot_dirs: &[PathBuf],
    raw_native_static_libs: &[String],
) -> Vec<String> {
    let mut libs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for std_lib in ["c", "m", "pthread", "dl", "rt", "gcc_s"] {
        if let Some(flag) = resolve_sysroot_lib_flag(sysroot_dirs, std_lib)
            && seen.insert(flag.clone())
        {
            libs.push(flag);
        }
    }

    for arg in unwrap_wl_tokens(raw_native_static_libs) {
        if let Some(lib_name) = arg.strip_prefix("-l")
            && is_linux_standard_syslib(lib_name)
        {
            if let Some(flag) = resolve_sysroot_lib_flag(sysroot_dirs, lib_name)
                && seen.insert(flag.clone())
            {
                libs.push(flag);
            }
            continue;
        }
        libs.push(arg);
    }

    libs
}

#[allow(clippy::too_many_arguments)]
fn build_lld_linux_musl_executable_args(
    lld_path: &Path,
    target_triple: &str,
    sysroot: &Path,
    obj_path: &Path,
    extra_archives: &[PathBuf],
    std_libs: &[PathBuf],
    runtime_lib: &Path,
    extras: &ExtraLinkInputs,
    staged_out: &Path,
    release_mode: bool,
) -> Result<Vec<OsString>> {
    let emul = linux_lld_emulation(target_triple)?;
    let search_dirs = sysroot_search_dirs(sysroot);

    let crt1 = find_sysroot_file(&search_dirs, "crt1.o").ok_or_else(|| {
        anyhow!(
            "musl sysroot `{}` is missing required `crt1.o` for `{target_triple}`",
            sysroot.display()
        )
    })?;
    let crti = find_sysroot_file(&search_dirs, "crti.o").ok_or_else(|| {
        anyhow!(
            "musl sysroot `{}` is missing required `crti.o` for `{target_triple}`",
            sysroot.display()
        )
    })?;
    let crtn = find_sysroot_file(&search_dirs, "crtn.o").ok_or_else(|| {
        anyhow!(
            "musl sysroot `{}` is missing required `crtn.o` for `{target_triple}`",
            sysroot.display()
        )
    })?;
    let libc_a = find_sysroot_file(&search_dirs, "libc.a").ok_or_else(|| {
        anyhow!(
            "musl sysroot `{}` is missing required `libc.a` for `{target_triple}`",
            sysroot.display()
        )
    })?;
    let crtbegin = find_sysroot_file(&search_dirs, "crtbeginT.o")
        .or_else(|| find_sysroot_file(&search_dirs, "crtbegin.o"));
    let crtend = find_sysroot_file(&search_dirs, "crtend.o");
    let libunwind = find_sysroot_file(&search_dirs, "libunwind.a");

    let mut args = Vec::new();
    push_lld_gnu_prefix(&mut args, lld_path);
    args.push(OsString::from("-m"));
    args.push(OsString::from(emul));
    args.push(OsString::from("--static"));
    args.push(OsString::from("--gc-sections"));
    if release_mode {
        args.push(OsString::from("--strip-debug"));
    }
    args.push(OsString::from("-z"));
    args.push(OsString::from("noexecstack"));
    args.push(OsString::from("-o"));
    args.push(staged_out.as_os_str().to_os_string());

    for dir in &extras.lib_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }
    for dir in &search_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }

    args.push(crt1.into_os_string());
    args.push(crti.into_os_string());
    if let Some(begin) = crtbegin {
        args.push(begin.into_os_string());
    }
    args.push(obj_path.as_os_str().to_os_string());

    args.push(OsString::from("--start-group"));
    for archive in extra_archives {
        args.push(archive.as_os_str().to_os_string());
    }
    for lib in std_libs {
        args.push(lib.as_os_str().to_os_string());
    }
    args.push(runtime_lib.as_os_str().to_os_string());
    for custom_lib in filter_musl_static_libs(&extras.native_static_libs) {
        args.push(OsString::from(custom_lib));
    }
    args.push(libc_a.into_os_string());
    if let Some(unwind) = libunwind {
        args.push(unwind.into_os_string());
    }
    args.push(OsString::from("--end-group"));

    if let Some(end) = crtend {
        args.push(end.into_os_string());
    }
    args.push(crtn.into_os_string());
    Ok(args)
}

#[allow(clippy::too_many_arguments)]
fn build_lld_linux_musl_shared_args(
    lld_path: &Path,
    target_triple: &str,
    sysroot: &Path,
    soname: &OsStr,
    obj_path: &Path,
    extra_archives: &[PathBuf],
    std_libs: &[PathBuf],
    runtime_lib: &Path,
    extras: &ExtraLinkInputs,
    staged_out: &Path,
    release_mode: bool,
) -> Result<Vec<OsString>> {
    let emul = linux_lld_emulation(target_triple)?;
    let search_dirs = sysroot_search_dirs(sysroot);

    let mut args = Vec::new();
    push_lld_gnu_prefix(&mut args, lld_path);
    args.push(OsString::from("-m"));
    args.push(OsString::from(emul));
    args.push(OsString::from("-shared"));
    args.push(OsString::from("--gc-sections"));
    if release_mode {
        args.push(OsString::from("--strip-debug"));
    }
    args.push(OsString::from("--eh-frame-hdr"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("noexecstack"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("defs"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("text"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("relro"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("now"));
    args.push(OsString::from("-soname"));
    args.push(soname.to_os_string());
    args.push(OsString::from("-o"));
    args.push(staged_out.as_os_str().to_os_string());

    for dir in &extras.lib_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }
    for dir in &search_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }

    args.push(obj_path.as_os_str().to_os_string());
    args.push(OsString::from("--start-group"));
    for archive in extra_archives {
        args.push(archive.as_os_str().to_os_string());
    }
    for lib in std_libs {
        args.push(lib.as_os_str().to_os_string());
    }
    args.push(runtime_lib.as_os_str().to_os_string());
    for custom_lib in filter_musl_static_libs(&extras.native_static_libs) {
        args.push(OsString::from(custom_lib));
    }
    if find_sysroot_file(&search_dirs, "libc.so").is_some() {
        args.push(OsString::from("-lc"));
    } else if let Some(libc_a) = find_sysroot_file(&search_dirs, "libc.a") {
        args.push(libc_a.into_os_string());
    }
    if let Some(unwind) = find_sysroot_file(&search_dirs, "libunwind.a") {
        args.push(unwind.into_os_string());
    }
    args.push(OsString::from("--end-group"));

    Ok(args)
}

#[allow(clippy::too_many_arguments)]
fn build_lld_linux_gnu_shared_args(
    lld_path: &Path,
    target_triple: &str,
    sysroot: &Path,
    soname: &OsStr,
    obj_path: &Path,
    extra_archives: &[PathBuf],
    std_libs: &[PathBuf],
    runtime_lib: &Path,
    extras: &ExtraLinkInputs,
    staged_out: &Path,
    release_mode: bool,
) -> Result<Vec<OsString>> {
    let emul = linux_lld_emulation(target_triple)?;
    let search_dirs = sysroot_search_dirs(sysroot);

    let mut args = Vec::new();
    push_lld_gnu_prefix(&mut args, lld_path);
    args.push(OsString::from("-m"));
    args.push(OsString::from(emul));
    args.push(OsString::from("-shared"));
    args.push(OsString::from("--gc-sections"));
    if release_mode {
        args.push(OsString::from("--strip-debug"));
    }
    args.push(OsString::from("--eh-frame-hdr"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("noexecstack"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("defs"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("text"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("relro"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("now"));
    let mut sysroot_arg = OsString::from("--sysroot=");
    sysroot_arg.push(sysroot.as_os_str());
    args.push(sysroot_arg);
    args.push(OsString::from("-soname"));
    args.push(soname.to_os_string());
    args.push(OsString::from("-o"));
    args.push(staged_out.as_os_str().to_os_string());

    args.push(obj_path.as_os_str().to_os_string());
    args.push(OsString::from("--start-group"));
    for archive in extra_archives {
        args.push(archive.as_os_str().to_os_string());
    }
    for lib in std_libs {
        args.push(lib.as_os_str().to_os_string());
    }
    args.push(runtime_lib.as_os_str().to_os_string());
    args.push(OsString::from("--end-group"));

    for dir in &extras.lib_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }
    for dir in &search_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }

    for lib_flag in collect_glibc_sysroot_libs(&search_dirs, &extras.native_static_libs) {
        args.push(OsString::from(lib_flag));
    }

    Ok(args)
}

#[allow(clippy::too_many_arguments)]
fn build_lld_linux_gnu_executable_args(
    lld_path: &Path,
    target_triple: &str,
    sysroot: &Path,
    obj_path: &Path,
    extra_archives: &[PathBuf],
    std_libs: &[PathBuf],
    runtime_lib: &Path,
    extras: &ExtraLinkInputs,
    staged_out: &Path,
    release_mode: bool,
) -> Result<Vec<OsString>> {
    let emul = linux_lld_emulation(target_triple)?;
    let dyn_linker = linux_dynamic_linker(target_triple)?;
    let search_dirs = sysroot_search_dirs(sysroot);

    let (is_pie, crt1) = if let Some(scrt1) = find_sysroot_file(&search_dirs, "Scrt1.o") {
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
    let crti = find_sysroot_file(&search_dirs, "crti.o");
    let crtbegin = if is_pie {
        find_sysroot_file(&search_dirs, "crtbeginS.o")
            .or_else(|| find_sysroot_file(&search_dirs, "crtbegin.o"))
    } else {
        find_sysroot_file(&search_dirs, "crtbegin.o")
    };
    let crtend = if is_pie {
        find_sysroot_file(&search_dirs, "crtendS.o")
            .or_else(|| find_sysroot_file(&search_dirs, "crtend.o"))
    } else {
        find_sysroot_file(&search_dirs, "crtend.o")
    };
    let crtn = find_sysroot_file(&search_dirs, "crtn.o");

    let mut args = Vec::new();
    push_lld_gnu_prefix(&mut args, lld_path);
    args.push(OsString::from("-m"));
    args.push(OsString::from(emul));
    if is_pie {
        args.push(OsString::from("-pie"));
    }
    args.push(OsString::from("--dynamic-linker"));
    args.push(OsString::from(dyn_linker));
    args.push(OsString::from("--gc-sections"));
    if release_mode {
        args.push(OsString::from("--strip-debug"));
    }
    args.push(OsString::from("--eh-frame-hdr"));
    args.push(OsString::from("-z"));
    args.push(OsString::from("noexecstack"));
    let mut sysroot_arg = OsString::from("--sysroot=");
    sysroot_arg.push(sysroot.as_os_str());
    args.push(sysroot_arg);
    args.push(OsString::from("-o"));
    args.push(staged_out.as_os_str().to_os_string());

    args.push(crt1.into_os_string());
    if let Some(i) = crti {
        args.push(i.into_os_string());
    }
    if let Some(begin) = crtbegin {
        args.push(begin.into_os_string());
    }
    args.push(obj_path.as_os_str().to_os_string());

    args.push(OsString::from("--start-group"));
    for archive in extra_archives {
        args.push(archive.as_os_str().to_os_string());
    }
    for lib in std_libs {
        args.push(lib.as_os_str().to_os_string());
    }
    args.push(runtime_lib.as_os_str().to_os_string());
    args.push(OsString::from("--end-group"));

    for dir in &extras.lib_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }
    for dir in &search_dirs {
        args.push(OsString::from("-L"));
        args.push(dir.as_os_str().to_os_string());
    }

    for lib_flag in collect_glibc_sysroot_libs(&search_dirs, &extras.native_static_libs) {
        args.push(OsString::from(lib_flag));
    }

    if let Some(end) = crtend {
        args.push(end.into_os_string());
    }
    if let Some(n) = crtn {
        args.push(n.into_os_string());
    }

    Ok(args)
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
    obj_path: &Path,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    extras: &ExtraLinkInputs,
    needs_io_runtime: bool,
    staged_out: &Path,
) -> Result<(String, Output)> {
    let is_msvc = is_windows_msvc(target_triple);
    let safe_obj = safe_linker_path(obj_path, is_msvc);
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
        let (program, extra_args) = linker_override
            .map(parse_linker_command)
            .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
        let mut cmd = Command::new(&program);
        cmd.args(&extra_args);
        if let Some(arch) = darwin_arch_flag(target_triple) {
            cmd.args(["-arch", arch]);
        }
        if output_kind == NativeOutputKind::SharedLibrary {
            cmd.arg("-dynamiclib");
            let mut install_name = OsString::from("-Wl,-install_name,@rpath/");
            install_name.push(soname);
            cmd.arg(install_name);
        }
        cmd.arg(&safe_obj);
        for archive in &safe_extra_archives {
            cmd.arg(archive);
        }
        for lib in &safe_std_libs {
            cmd.arg(lib);
        }
        cmd.arg(&safe_runtime);
        for dir in &extras.lib_dirs {
            cmd.arg("-L").arg(dir);
        }
        for dir in &extras.framework_dirs {
            cmd.arg("-F").arg(dir);
        }
        for arg in &extras.native_static_libs {
            cmd.arg(arg);
        }
        cmd.arg("-o").arg(&safe_out).arg("-Wl,-dead_strip");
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
        let label = format_linker_label(&program, &extra_args);
        let output = cmd
            .output()
            .with_context(|| format!("failed to invoke linker `{label}`"))?;
        Ok((label, output))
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
                && resolve_sysroot(target_triple, runtime_lib).is_err());

        if use_cc_driver {
            let (program, extra_args) = linker_override
                .map(parse_linker_command)
                .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
            let mut cmd = Command::new(&program);
            cmd.args(&extra_args);
            if output_kind == NativeOutputKind::SharedLibrary {
                cmd.arg("-shared");
                let mut soname_flag = OsString::from("-Wl,-soname,");
                soname_flag.push(soname);
                cmd.arg(soname_flag);
            }
            cmd.arg(&safe_obj);
            if !safe_extra_archives.is_empty() || !safe_std_libs.is_empty() {
                cmd.arg("-Wl,--start-group");
                for archive in &safe_extra_archives {
                    cmd.arg(archive);
                }
                for lib in &safe_std_libs {
                    cmd.arg(lib);
                }
                cmd.arg(&safe_runtime).arg("-Wl,--end-group");
            } else {
                cmd.arg(&safe_runtime);
            }
            for dir in &extras.lib_dirs {
                cmd.arg("-L").arg(dir);
            }
            for arg in &extras.native_static_libs {
                cmd.arg(arg);
            }
            cmd.arg("-o").arg(&safe_out).args([
                "-Wl,--gc-sections",
                "-Wl,--strip-debug",
                "-lm",
                "-lpthread",
                "-ldl",
            ]);
            let label = format_linker_label(&program, &extra_args);
            let output = cmd
                .output()
                .with_context(|| format!("failed to invoke linker `{label}`"))?;
            Ok((label, output))
        } else {
            // Pure `baml-lld` (`rust-lld`) ELF linking: zero `gcc`, zero `zig`.
            let lld_path = resolve_baml_lld()?;
            let sysroot = resolve_sysroot(target_triple, runtime_lib)?;
            let args = match (is_linux_musl(target_triple), output_kind) {
                (true, NativeOutputKind::Executable) => build_lld_linux_musl_executable_args(
                    &lld_path,
                    target_triple,
                    &sysroot,
                    &safe_obj,
                    &safe_extra_archives,
                    &safe_std_libs,
                    &safe_runtime,
                    extras,
                    &safe_out,
                    release_mode,
                )?,
                (true, NativeOutputKind::SharedLibrary) => build_lld_linux_musl_shared_args(
                    &lld_path,
                    target_triple,
                    &sysroot,
                    soname,
                    &safe_obj,
                    &safe_extra_archives,
                    &safe_std_libs,
                    &safe_runtime,
                    extras,
                    &safe_out,
                    release_mode,
                )?,
                (false, NativeOutputKind::SharedLibrary) => build_lld_linux_gnu_shared_args(
                    &lld_path,
                    target_triple,
                    &sysroot,
                    soname,
                    &safe_obj,
                    &safe_extra_archives,
                    &safe_std_libs,
                    &safe_runtime,
                    extras,
                    &safe_out,
                    release_mode,
                )?,
                (false, NativeOutputKind::Executable) => build_lld_linux_gnu_executable_args(
                    &lld_path,
                    target_triple,
                    &sysroot,
                    &safe_obj,
                    &safe_extra_archives,
                    &safe_std_libs,
                    &safe_runtime,
                    extras,
                    &safe_out,
                    release_mode,
                )?,
            };
            let label = format!("{} -flavor gnu", lld_path.display());
            let output = Command::new(&lld_path)
                .args(&args)
                .output()
                .with_context(|| format!("failed to invoke linker `{label}`"))?;
            Ok((label, output))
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
        let build_msvc_cmd = |program: &OsStr, extra_args: &[OsString]| {
            let mut cmd = Command::new(program);
            cmd.args(extra_args).arg(&safe_obj);
            for archive in &safe_extra_archives {
                cmd.arg(archive);
            }
            for lib in &safe_std_libs {
                cmd.arg(lib);
            }
            cmd.arg(&safe_runtime)
                .args(&libpath_args)
                .arg(&out_arg)
                .arg("/OPT:REF");
            if output_kind == NativeOutputKind::SharedLibrary {
                cmd.arg("/DLL");
            } else {
                cmd.arg("/SUBSYSTEM:CONSOLE");
            }
            cmd.args(MSVC_SYSTEM_LIBS);
            if needs_io_runtime {
                cmd.args(MSVC_IO_SYSTEM_LIBS);
            }
            for arg in &extras.native_static_libs {
                cmd.arg(arg);
            }
            cmd
        };

        if let Some(raw_override) = linker_override {
            let (program, extra_args) = parse_linker_command(raw_override);
            let label = format_linker_label(&program, &extra_args);
            let output = build_msvc_cmd(&program, &extra_args)
                .output()
                .with_context(|| format!("failed to invoke linker `{label}`"))?;
            return Ok((label, output));
        }

        match build_msvc_cmd(OsStr::new("lld-link"), &[]).output() {
            Ok(output) => Ok(("lld-link".to_string(), output)),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let output = build_msvc_cmd(OsStr::new("link.exe"), &[])
                    .output()
                    .map_err(|fallback_err| {
                        anyhow!(
                            "failed to invoke `lld-link` ({err}) or fallback `link.exe` ({fallback_err}); \
                             ensure LLVM `lld-link` or the MSVC build tools are on PATH, or set `{BAML_CC_ENV}`"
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

fn non_empty_os_var(name: &str) -> Option<OsString> {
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
        assert_eq!(
            resolve_std_libs_with(
                &["std_fs"],
                Some(&explicit_dir),
                Some(env_dir.as_os_str()),
                Some(&rt_dir),
                Some(&exe_dir),
                host,
                host
            )
            .unwrap(),
            vec![explicit_dir.join("libstd_fs.a")]
        );
        assert_eq!(
            resolve_std_libs_with(
                &["std_fs"],
                None,
                Some(env_dir.as_os_str()),
                Some(&rt_dir),
                Some(&exe_dir),
                host,
                host
            )
            .unwrap(),
            vec![env_dir.join("libstd_fs.a")]
        );
        assert_eq!(
            resolve_std_libs_with(
                &["std_fs"],
                None,
                None,
                Some(&rt_dir),
                Some(&exe_dir),
                host,
                host
            )
            .unwrap(),
            vec![rt_dir.join("libstd_fs.a")]
        );
        assert_eq!(
            resolve_std_libs_with(&["std_fs"], None, None, None, Some(&exe_dir), host, host)
                .unwrap(),
            vec![exe_dir.join("libstd_fs.a")]
        );
        let err = resolve_std_libs_with(
            &["std_fs"],
            None,
            None,
            None,
            Some(&exe_dir),
            "x86_64-unknown-linux-gnu",
            host,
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

        // 1. Explicit wins over env and sibling.
        let found = resolve_runtime_lib_with(
            Some(&explicit),
            Some(env_lib.as_os_str()),
            Some(&sibling_dir),
            host,
            host,
        )
        .unwrap();
        assert_eq!(found, explicit);

        // 2. Env wins over sibling.
        let found = resolve_runtime_lib_with(
            None,
            Some(env_lib.as_os_str()),
            Some(&sibling_dir),
            host,
            host,
        )
        .unwrap();
        assert_eq!(found, env_lib);

        // 3. Sibling used when target matches host.
        let found = resolve_runtime_lib_with(None, None, Some(&sibling_dir), host, host).unwrap();
        assert_eq!(found, sibling);

        // 4. Sibling is NOT used for cross-target builds.
        let err = resolve_runtime_lib_with(
            None,
            None,
            Some(&sibling_dir),
            "x86_64-unknown-linux-gnu",
            host,
        )
        .unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("cargo build -p bex2_runtime --features entry"),
            "{msg}"
        );
        assert!(msg.contains("--runtime-lib"), "{msg}");

        // 5. Missing explicit path fails cleanly.
        let missing = tmp.path().join("does-not-exist.a");
        let err = resolve_runtime_lib_with(Some(&missing), None, Some(&sibling_dir), host, host)
            .unwrap_err();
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
        let host = "aarch64-apple-darwin";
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

        // Falls back to `$BAML_HOME/toolchains/<VER>/lib/<target>/`.
        let found = resolve_runtime_lib_with_home(
            None,
            None,
            Some(&exe_dir),
            Some(&baml_home),
            target,
            host,
            false,
        )
        .unwrap();
        assert_eq!(found, home_lib_dir.join("libbex2_runtime.a"));

        // `<exe_dir>/../lib/<target>/` takes precedence over `$BAML_HOME`.
        fs::create_dir_all(&rel_lib_dir).unwrap();
        fs::write(rel_lib_dir.join("libbex2_runtime.a"), b"rel").unwrap();
        let found = resolve_runtime_lib_with_home(
            None,
            None,
            Some(&exe_dir),
            Some(&baml_home),
            target,
            host,
            false,
        )
        .unwrap();
        assert_eq!(found, rel_lib_dir.join("libbex2_runtime.a"));
    }

    #[test]
    fn resolve_runtime_lib_prefers_baml_toolchain_dir_and_supports_dev_home() {
        let tmp = tempfile::tempdir().unwrap();
        let target = "x86_64-unknown-linux-musl";
        let host = "aarch64-apple-darwin";
        let baml_home = tmp.path().join("baml_home");
        let dev_lib_dir = baml_home.join("toolchains/dev/lib").join(target);
        fs::create_dir_all(&dev_lib_dir).unwrap();
        fs::write(dev_lib_dir.join("libbex2_runtime.a"), b"dev").unwrap();

        // `$BAML_HOME/toolchains/dev/lib/<TRIPLE>/` works as a fallback.
        let found = resolve_runtime_lib_with_toolchain(
            None,
            None,
            None,
            None,
            Some(&baml_home),
            target,
            host,
            false,
        )
        .unwrap();
        assert_eq!(found, dev_lib_dir.join("libbex2_runtime.a"));

        // Explicit `BAML_TOOLCHAIN_DIR` takes precedence over `$BAML_HOME` and `<exe_dir>/../lib`.
        let tc_dir = tmp.path().join("custom_tc");
        let tc_lib = tc_dir.join("lib").join(target);
        fs::create_dir_all(&tc_lib).unwrap();
        fs::write(tc_lib.join("libbex2_runtime.a"), b"tc").unwrap();
        let found = resolve_runtime_lib_with_toolchain(
            None,
            None,
            Some(&tc_dir),
            None,
            Some(&baml_home),
            target,
            host,
            false,
        )
        .unwrap();
        assert_eq!(found, tc_lib.join("libbex2_runtime.a"));
    }

    #[test]
    fn resolve_baml_lld_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let host = "aarch64-apple-darwin";
        let lld_name = lld_exe_name("baml-lld");
        let rust_lld_name = lld_exe_name("rust-lld");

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

        // 1. BAML_LLD wins over everything.
        assert_eq!(
            resolve_baml_lld_with(
                Some(env_lld.as_os_str()),
                Some(&tc_dir),
                Some(&exe_dir),
                None,
                Some(&rust_sysroot),
                host,
            )
            .unwrap(),
            env_lld
        );
        // 2. BAML_TOOLCHAIN_DIR/bin/baml-lld wins over exe_dir and rustup.
        assert_eq!(
            resolve_baml_lld_with(
                None,
                Some(&tc_dir),
                Some(&exe_dir),
                None,
                Some(&rust_sysroot),
                host,
            )
            .unwrap(),
            tc_lld
        );
        // 3. <exe_dir>/baml-lld wins over rustup.
        assert_eq!(
            resolve_baml_lld_with(None, None, Some(&exe_dir), None, Some(&rust_sysroot), host)
                .unwrap(),
            exe_lld
        );
        // 4. Rustup rust-lld fallback.
        assert_eq!(
            resolve_baml_lld_with(None, None, None, None, Some(&rust_sysroot), host).unwrap(),
            rust_lld
        );
    }

    #[test]
    fn resolve_sysroot_prefers_env_then_runtime_sibling_then_rustup_musl() {
        let tmp = tempfile::tempdir().unwrap();
        let target = "x86_64-unknown-linux-musl";
        let host = "aarch64-apple-darwin";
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

        assert_eq!(
            resolve_sysroot_with(
                Some(env_sys.as_os_str()),
                Some(&rt_dir),
                None,
                None,
                None,
                Some(&rust_sys),
                target,
                host,
            )
            .unwrap(),
            env_sys
        );
        assert_eq!(
            resolve_sysroot_with(
                None,
                Some(&rt_dir),
                None,
                None,
                None,
                Some(&rust_sys),
                target,
                host,
            )
            .unwrap(),
            rt_sys
        );
        assert_eq!(
            resolve_sysroot_with(None, None, None, None, None, Some(&rust_sys), target, host)
                .unwrap(),
            self_contained
        );
    }

    #[test]
    fn build_lld_linux_musl_executable_args_orders_crt_and_filters_builtin_libs() {
        let tmp = tempfile::tempdir().unwrap();
        let sysroot = tmp.path().join("sysroot");
        fs::create_dir_all(&sysroot).unwrap();
        for f in [
            "crt1.o",
            "crti.o",
            "crtbeginT.o",
            "libc.a",
            "libunwind.a",
            "crtend.o",
            "crtn.o",
        ] {
            fs::write(sysroot.join(f), b"obj").unwrap();
        }
        let lld = PathBuf::from("/opt/bin/baml-lld");
        let extras = ExtraLinkInputs {
            archives: vec![PathBuf::from("/tmp/libbaml_native_umbrella.a")],
            lib_dirs: vec![PathBuf::from("/tmp/custom_libs")],
            framework_dirs: Vec::new(),
            native_static_libs: vec!["-lunwind".into(), "-lc".into(), "-lm".into(), "-lz".into()],
        };
        let args = build_lld_linux_musl_executable_args(
            &lld,
            "x86_64-unknown-linux-musl",
            &sysroot,
            Path::new("/tmp/module.o"),
            &extras.archives,
            &[PathBuf::from("/tmp/libstd_fs.a")],
            Path::new("/tmp/libbex2_runtime.a"),
            &extras,
            Path::new("/tmp/out"),
            true,
        )
        .unwrap();
        let strs: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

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
        let aarch64_args = build_lld_linux_musl_executable_args(
            &lld,
            "aarch64-unknown-linux-musl",
            &sysroot,
            Path::new("/tmp/module.o"),
            &[],
            &[],
            Path::new("/tmp/libbex2_runtime.a"),
            &ExtraLinkInputs::default(),
            Path::new("/tmp/out"),
            false,
        )
        .unwrap();
        let aarch64_strs: Vec<String> = aarch64_args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(aarch64_strs.windows(2).any(|w| w == ["-m", "aarch64linux"]));
        assert!(!aarch64_strs.contains(&"--strip-debug".to_string()));
    }

    #[test]
    fn build_lld_linux_gnu_shared_args_filters_to_sysroot_libs() {
        let tmp = tempfile::tempdir().unwrap();
        let sysroot = tmp.path().join("sysroot");
        fs::create_dir_all(&sysroot).unwrap();
        // Simulate modern glibc >= 2.34 stub sysroot: libc.so, libm.so, versioned libgcc_s.so.1;
        // no separate libpthread.so / libdl.so / librt.so / libutil.so.
        fs::write(sysroot.join("libc.so"), b"stub").unwrap();
        fs::write(sysroot.join("libm.so"), b"stub").unwrap();
        fs::write(sysroot.join("libgcc_s.so.1"), b"stub").unwrap();

        let lld = PathBuf::from("/opt/bin/rust-lld");
        let extras = ExtraLinkInputs {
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
        };
        let args = build_lld_linux_gnu_shared_args(
            &lld,
            "x86_64-unknown-linux-gnu",
            &sysroot,
            OsStr::new("libdemo.so"),
            Path::new("/tmp/module.o"),
            &extras.archives,
            &[],
            Path::new("/tmp/libbex2_runtime.a"),
            &extras,
            Path::new("/tmp/out.so"),
            true,
        )
        .unwrap();
        let strs: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

        assert_eq!(&strs[0..2], &["-flavor", "gnu"]);
        assert!(strs.contains(&"-shared".to_string()));
        assert!(strs.contains(&"--strip-debug".to_string()));
        assert!(strs.windows(2).any(|w| w == ["-z", "noexecstack"]));
        assert!(strs.windows(2).any(|w| w == ["-z", "defs"]));
        assert!(strs.windows(2).any(|w| w == ["-z", "text"]));
        assert!(strs.windows(2).any(|w| w == ["-z", "relro"]));
        assert!(strs.windows(2).any(|w| w == ["-z", "now"]));
        assert!(strs.windows(2).any(|w| w == ["-soname", "libdemo.so"]));
        assert!(strs.contains(&"-lc".to_string()));
        assert!(strs.contains(&"-lm".to_string()));
        assert!(strs.contains(&"-l:libgcc_s.so.1".to_string()));
        assert!(strs.contains(&"-lcustom".to_string()));
        // Absent split glibc libs are omitted cleanly.
        assert!(!strs.contains(&"-lpthread".to_string()));
        assert!(!strs.contains(&"-lutil".to_string()));
        assert!(!strs.contains(&"-ldl".to_string()));
        assert!(!strs.contains(&"-lrt".to_string()));

        // Verify musl shared args also emit hardening `-z` flags and respect `release_mode`.
        let musl_shared = build_lld_linux_musl_shared_args(
            &lld,
            "x86_64-unknown-linux-musl",
            &sysroot,
            OsStr::new("libdemo.so"),
            Path::new("/tmp/module.o"),
            &[],
            &[],
            Path::new("/tmp/libbex2_runtime.a"),
            &ExtraLinkInputs::default(),
            Path::new("/tmp/out.so"),
            false,
        )
        .unwrap();
        let musl_strs: Vec<String> = musl_shared
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!musl_strs.contains(&"--strip-debug".to_string()));
        assert!(musl_strs.windows(2).any(|w| w == ["-z", "defs"]));
        assert!(musl_strs.windows(2).any(|w| w == ["-z", "text"]));
        assert!(musl_strs.windows(2).any(|w| w == ["-z", "relro"]));
        assert!(musl_strs.windows(2).any(|w| w == ["-z", "now"]));
    }

    #[test]
    fn build_lld_linux_gnu_executable_args_sets_dynamic_linker_and_pie() {
        let tmp = tempfile::tempdir().unwrap();
        let sysroot = tmp.path().join("sysroot");
        fs::create_dir_all(&sysroot).unwrap();
        fs::write(sysroot.join("libc.so"), b"stub").unwrap();

        let lld = PathBuf::from("/opt/bin/baml-lld");
        // Missing Scrt1.o / crt1.o yields a clear error.
        let err = build_lld_linux_gnu_executable_args(
            &lld,
            "x86_64-unknown-linux-gnu",
            &sysroot,
            Path::new("/tmp/module.o"),
            &[],
            &[],
            Path::new("/tmp/libbex2_runtime.a"),
            &ExtraLinkInputs::default(),
            Path::new("/tmp/out"),
            true,
        )
        .unwrap_err();
        assert!(format!("{err}").contains("Scrt1.o"), "{err}");

        // With Scrt1.o, emits `-pie`, `--strip-debug` in release mode, and `--dynamic-linker`.
        fs::write(sysroot.join("Scrt1.o"), b"crt").unwrap();
        fs::write(sysroot.join("crti.o"), b"crt").unwrap();
        fs::write(sysroot.join("crtn.o"), b"crt").unwrap();

        let args = build_lld_linux_gnu_executable_args(
            &lld,
            "x86_64-unknown-linux-gnu",
            &sysroot,
            Path::new("/tmp/module.o"),
            &[],
            &[],
            Path::new("/tmp/libbex2_runtime.a"),
            &ExtraLinkInputs::default(),
            Path::new("/tmp/out"),
            true,
        )
        .unwrap();
        let strs: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(strs.contains(&"-pie".to_string()));
        assert!(strs.contains(&"--strip-debug".to_string()));
        assert!(
            strs.windows(2)
                .any(|w| w == ["--dynamic-linker", "/lib64/ld-linux-x86-64.so.2"])
        );

        let aarch64_args = build_lld_linux_gnu_executable_args(
            &lld,
            "aarch64-unknown-linux-gnu",
            &sysroot,
            Path::new("/tmp/module.o"),
            &[],
            &[],
            Path::new("/tmp/libbex2_runtime.a"),
            &ExtraLinkInputs::default(),
            Path::new("/tmp/out"),
            false,
        )
        .unwrap();
        let aarch64_strs: Vec<String> = aarch64_args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!aarch64_strs.contains(&"--strip-debug".to_string()));
        assert!(
            aarch64_strs
                .windows(2)
                .any(|w| w == ["--dynamic-linker", "/lib/ld-linux-aarch64.so.1"])
        );
    }
}
