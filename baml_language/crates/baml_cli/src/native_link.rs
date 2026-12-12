//! Native linking for `baml pack --native`.
//!
//! Keeps all filesystem I/O and external linker invocation inside `baml_cli` so
//! `baml_cranelift` stays strictly pure and compile-only.

use std::{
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
const BAML_CC_ENV: &str = "BAML_CC";
const CC_ENV: &str = "CC";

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
pub fn host_target_triple() -> String {
    baml_release::release_host_target_triple()
        .map(str::to_string)
        .unwrap_or_else(|_| baml_cranelift::TargetTriple::host().0)
}

/// Discover the prebuilt `bex2_runtime` static library (`libbex2_runtime.a` /
/// `bex2_runtime.lib`) for `target_triple`.
///
/// Resolution order:
/// 1. Explicit `--runtime-lib <PATH>`.
/// 2. `BAML_RUNTIME_LIB` environment variable (if non-empty).
/// 3. Sibling of the current executable (`<exe_dir>/<runtime_lib_filename>`),
///    when linking for the host target.
pub(crate) fn resolve_runtime_lib(explicit: Option<&Path>, target_triple: &str) -> Result<PathBuf> {
    let env_val = non_empty_os_var(RUNTIME_LIB_ENV);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let host = host_target_triple();
    resolve_runtime_lib_with(
        explicit,
        env_val.as_deref(),
        exe_dir.as_deref(),
        target_triple,
        &host,
    )
}

fn resolve_runtime_lib_with(
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    exe_dir: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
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
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let host = host_target_triple();
    resolve_std_libs_with(
        &crates,
        explicit_dir,
        env_dir.as_deref(),
        runtime_lib.parent(),
        exe_dir.as_deref(),
        target_triple,
        &host,
    )
}

fn resolve_std_libs_with(
    needed_crates: &[&str],
    explicit_dir: Option<&Path>,
    env_dir: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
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

/// What [`link_executable`] keeps of the executable's symbols on Linux and
/// Darwin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkSymbols {
    /// Drop unreferenced sections, and debug info on Linux (`baml pack --native`).
    Strip,
    /// Keep every section, and on Linux export every symbol to the dynamic
    /// symbol table (`-rdynamic`).
    Export,
}

/// Link an in-memory Cranelift [`NativeObject`] against its required `std_libs`
/// and `runtime_lib` and atomically install the resulting standalone executable
/// at `output_path`.
pub fn link_executable(
    obj: &NativeObject,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    output_path: &Path,
    target_triple: &str,
    symbols: LinkSymbols,
) -> Result<()> {
    let linker_override = resolve_linker_override(target_triple);
    let host = host_target_triple();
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

    // Stage both the `.o`/`.obj` and the linked executable inside a temporary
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

    let (obj_path, staged_out) = staged_files(staging.path(), target_triple);
    fs::write(&obj_path, &obj.object)
        .with_context(|| format!("failed to write object file {}", obj_path.display()))?;

    let (linker_label, output) = invoke_linker(
        target_triple,
        linker_override.as_deref(),
        staging.path(),
        runtime_lib,
        std_libs,
        obj.needs_io_runtime,
        symbols,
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
                "failed to install linked executable at {}",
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
                "failed to install linked executable at {}",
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
    if target_triple != host_triple && !has_linker_override {
        let env_hint = if is_windows_msvc(target_triple) {
            format!("`{BAML_CC_ENV}`")
        } else {
            format!("`{BAML_CC_ENV}` or `{CC_ENV}`")
        };
        anyhow::bail!(
            "cannot cross-link `--native` executable for `{target_triple}` on host `{host_triple}` \
             without a cross-linker. Set {env_hint} to a linker targeting \
             `{target_triple}` (along with a matching `--runtime-lib`)."
        );
    }
    Ok(())
}

/// The object file and the linked executable inside `staging`.
fn staged_files(staging: &Path, target_triple: &str) -> (PathBuf, PathBuf) {
    let (obj, out) = if is_windows_msvc(target_triple) {
        ("module.obj", "out.exe")
    } else {
        ("module.o", "out")
    };
    (staging.join(obj), staging.join(out))
}

/// Links the object [`link_executable`] staged in `staging` into the
/// executable [`staged_files`] names.
fn invoke_linker(
    target_triple: &str,
    linker_override: Option<&OsStr>,
    staging: &Path,
    runtime_lib: &Path,
    std_libs: &[PathBuf],
    needs_io_runtime: bool,
    symbols: LinkSymbols,
) -> Result<(String, Output)> {
    let is_msvc = is_windows_msvc(target_triple);
    let (obj_path, staged_out) = staged_files(staging, target_triple);
    let safe_obj = safe_linker_path(&obj_path, is_msvc);
    let safe_runtime = safe_linker_path(runtime_lib, is_msvc);
    let safe_std_libs: Vec<PathBuf> = std_libs
        .iter()
        .map(|p| safe_linker_path(p, is_msvc))
        .collect();
    let safe_out = safe_linker_path(&staged_out, is_msvc);

    if is_apple_darwin(target_triple) {
        let (program, extra_args) = linker_override
            .map(parse_linker_command)
            .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
        let mut cmd = Command::new(&program);
        cmd.args(&extra_args);
        if let Some(arch) = darwin_arch_flag(target_triple) {
            cmd.args(["-arch", arch]);
        }
        cmd.arg(&safe_obj);
        for lib in &safe_std_libs {
            cmd.arg(lib);
        }
        cmd.arg(&safe_runtime).arg("-o").arg(&safe_out);
        if symbols == LinkSymbols::Strip {
            cmd.arg("-Wl,-dead_strip");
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
        let label = format_linker_label(&program, &extra_args);
        let output = cmd
            .output()
            .with_context(|| format!("failed to invoke linker `{label}`"))?;
        Ok((label, output))
    } else if is_linux(target_triple) {
        let (program, extra_args) = linker_override
            .map(parse_linker_command)
            .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
        let mut cmd = Command::new(&program);
        cmd.args(&extra_args).arg(&safe_obj);
        if !safe_std_libs.is_empty() {
            cmd.arg("-Wl,--start-group");
            for lib in &safe_std_libs {
                cmd.arg(lib);
            }
            cmd.arg(&safe_runtime).arg("-Wl,--end-group");
        } else {
            cmd.arg(&safe_runtime);
        }
        cmd.arg("-o").arg(&safe_out);
        match symbols {
            LinkSymbols::Strip => cmd.args(["-Wl,--gc-sections", "-Wl,--strip-debug"]),
            LinkSymbols::Export => cmd.arg("-rdynamic"),
        };
        cmd.args(["-lm", "-lpthread", "-ldl"]);
        let label = format_linker_label(&program, &extra_args);
        let output = cmd
            .output()
            .with_context(|| format!("failed to invoke linker `{label}`"))?;
        Ok((label, output))
    } else if is_msvc {
        let mut out_arg = OsString::from("/OUT:");
        out_arg.push(safe_out.as_os_str());
        let build_msvc_cmd = |program: &OsStr, extra_args: &[OsString]| {
            let mut cmd = Command::new(program);
            cmd.args(extra_args).arg(&safe_obj);
            for lib in &safe_std_libs {
                cmd.arg(lib);
            }
            cmd.arg(&safe_runtime)
                .arg(&out_arg)
                .args(["/OPT:REF", "/SUBSYSTEM:CONSOLE"])
                .args(MSVC_SYSTEM_LIBS);
            if needs_io_runtime {
                cmd.args(MSVC_IO_SYSTEM_LIBS);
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

fn is_apple_darwin(target_triple: &str) -> bool {
    target_triple.contains("apple-darwin")
}

fn is_linux(target_triple: &str) -> bool {
    target_triple.contains("-linux-")
}

fn is_windows_msvc(target_triple: &str) -> bool {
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
        let err = validate_linker_target("x86_64-unknown-linux-gnu", "aarch64-apple-darwin", false)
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
        validate_linker_target("x86_64-unknown-linux-gnu", "aarch64-apple-darwin", true).unwrap();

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
}
