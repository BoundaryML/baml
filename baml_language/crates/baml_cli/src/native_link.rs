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
const IO_LIB_ENV: &str = "BAML_IO_LIB";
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

/// Additional Windows MSVC system libraries required when linking `bex2_io`
/// (`rustls-platform-verifier` / `aws-lc-rs`).
const MSVC_IO_SYSTEM_LIBS: &[&str] = &["crypt32.lib", "secur32.lib", "ncrypt.lib"];

/// Static library filename for `bex2_runtime` on `target_triple`.
pub(crate) fn runtime_lib_filename(target_triple: &str) -> &'static str {
    if is_windows_msvc(target_triple) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    }
}

/// Static library filename for `bex2_io` on `target_triple`.
pub(crate) fn io_lib_filename(target_triple: &str) -> &'static str {
    if is_windows_msvc(target_triple) {
        "bex2_io.lib"
    } else {
        "libbex2_io.a"
    }
}

/// Host target triple in canonical BAML release format, falling back to
/// Cranelift's `TargetTriple::host()` on non-release host platforms.
pub(crate) fn host_target_triple() -> String {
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

/// Discover the optional `bex2_io` static library (`libbex2_io.a` / `bex2_io.lib`)
/// when `NativeObject::needs_io_runtime == true`.
///
/// Resolution order:
/// 1. Explicit `--io-lib <PATH>`.
/// 2. `BAML_IO_LIB` environment variable (if non-empty).
/// 3. Sibling of `runtime_lib` (`<runtime_lib_dir>/<io_lib_filename>`).
/// 4. Sibling of the current executable (`<exe_dir>/<io_lib_filename>`),
///    when linking for the host target.
pub(crate) fn resolve_io_lib(
    explicit: Option<&Path>,
    runtime_lib: &Path,
    target_triple: &str,
) -> Result<PathBuf> {
    let env_val = non_empty_os_var(IO_LIB_ENV);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let host = host_target_triple();
    resolve_io_lib_with(
        explicit,
        env_val.as_deref(),
        runtime_lib.parent(),
        exe_dir.as_deref(),
        target_triple,
        &host,
    )
}

fn resolve_io_lib_with(
    explicit: Option<&Path>,
    env_val: Option<&OsStr>,
    runtime_lib_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    target_triple: &str,
    host_triple: &str,
) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return validate_io_lib_file(path, "--io-lib");
    }

    if let Some(raw) = env_val {
        let path = PathBuf::from(raw);
        return validate_io_lib_file(&path, IO_LIB_ENV);
    }

    let filename = io_lib_filename(target_triple);
    let mut searched = vec![format!("environment variable `{IO_LIB_ENV}` (not set)")];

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

    let is_host = target_triple == host_triple;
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
        "program requires async I/O (`bex2_io`), but could not locate `{filename}` for target `{target_triple}`.\n\
         Searched:\n\
         {searched_list}\n\
         Build the static I/O runtime with `cargo build -p bex2_io`, \
         or pass its path via `--io-lib <PATH>` or `{IO_LIB_ENV}=<PATH>`."
    )
}

fn validate_io_lib_file(path: &Path, source: &str) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if path.is_dir() {
        anyhow::bail!(
            "I/O library path `{}` (from `{source}`) is a directory, not a static library file",
            path.display()
        );
    }
    anyhow::bail!(
        "I/O library not found at `{}` (from `{source}`). \
         Build it with `cargo build -p bex2_io` or verify the path.",
        path.display()
    )
}

/// Link an in-memory Cranelift [`NativeObject`] against `runtime_lib` (and
/// optional `io_lib` when `obj.needs_io_runtime == true`) and atomically
/// install the resulting standalone executable at `output_path`.
pub(crate) fn link_executable(
    obj: &NativeObject,
    runtime_lib: &Path,
    io_lib: Option<&Path>,
    output_path: &Path,
    target_triple: &str,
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

    let is_msvc = is_windows_msvc(target_triple);
    let obj_path = staging
        .path()
        .join(if is_msvc { "module.obj" } else { "module.o" });
    fs::write(&obj_path, &obj.object)
        .with_context(|| format!("failed to write object file {}", obj_path.display()))?;

    let staged_out = staging.path().join(if is_msvc { "out.exe" } else { "out" });

    let (linker_label, output) = invoke_linker(
        target_triple,
        linker_override.as_deref(),
        &obj_path,
        runtime_lib,
        io_lib,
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
    // A directory is never replaced (moving it aside, then removing the
    // backup, would delete what it holds).
    if fs::symlink_metadata(output_path).is_ok_and(|m| m.is_dir()) {
        anyhow::bail!(
            "the output path {} is a directory; pass a file path to `-o`",
            output_path.display()
        );
    }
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

fn invoke_linker(
    target_triple: &str,
    linker_override: Option<&OsStr>,
    obj_path: &Path,
    runtime_lib: &Path,
    io_lib: Option<&Path>,
    staged_out: &Path,
) -> Result<(String, Output)> {
    let is_msvc = is_windows_msvc(target_triple);
    let safe_obj = safe_linker_path(obj_path, is_msvc);
    let safe_runtime = safe_linker_path(runtime_lib, is_msvc);
    let safe_io = io_lib.map(|p| safe_linker_path(p, is_msvc));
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
        cmd.arg(&safe_obj);
        if let Some(io_path) = &safe_io {
            cmd.arg(io_path);
        }
        cmd.arg(&safe_runtime)
            .arg("-o")
            .arg(&safe_out)
            .arg("-Wl,-dead_strip");
        if safe_io.is_some() {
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
        if let Some(io_path) = &safe_io {
            cmd.arg("-Wl,--start-group")
                .arg(io_path)
                .arg(&safe_runtime)
                .arg("-Wl,--end-group");
        } else {
            cmd.arg(&safe_runtime);
        }
        cmd.arg("-o")
            .arg(&safe_out)
            .args(["-Wl,--gc-sections", "-lm", "-lpthread", "-ldl"]);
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
            if let Some(io_path) = &safe_io {
                cmd.arg(io_path);
            }
            cmd.arg(&safe_runtime)
                .arg(&out_arg)
                .args(["/OPT:REF", "/SUBSYSTEM:CONSOLE"])
                .args(MSVC_SYSTEM_LIBS);
            if safe_io.is_some() {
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

const BOUNDARY_LIB_ENV: &str = "BAML_BOUNDARY_LIB";

/// C functions exported by a `--shared` library (see `bex2_boundary/baml_lib.h`).
const BOUNDARY_EXPORTS: &[&str] = &[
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
];

/// Static library filename for `bex2_boundary` (`--shared` builds, Unix only).
pub(crate) fn boundary_lib_filename() -> &'static str {
    "libbex2_boundary.a"
}

/// Default output filename of a `--shared` build: `lib<name>.dylib` / `lib<name>.so`.
pub(crate) fn shared_lib_filename(basename: &str, target_triple: &str) -> String {
    let ext = if is_apple_darwin(target_triple) {
        "dylib"
    } else {
        "so"
    };
    format!("lib{basename}.{ext}")
}

/// Discover the prebuilt `libbex2_boundary.a` (built with `--features library`).
///
/// Resolution order: `--boundary-lib <PATH>`, `BAML_BOUNDARY_LIB`, then the
/// sibling of the current executable when linking for the host target.
pub(crate) fn resolve_boundary_lib(
    explicit: Option<&Path>,
    target_triple: &str,
) -> Result<PathBuf> {
    let check = |path: &Path, source: &str| -> Result<PathBuf> {
        if path.is_file() {
            Ok(path.to_path_buf())
        } else {
            anyhow::bail!(
                "boundary library not found at `{}` (from `{source}`). Build it with \
                 `cargo build -p bex2_boundary --features library` or verify the path.",
                path.display()
            )
        }
    };
    if let Some(path) = explicit {
        return check(path, "--boundary-lib");
    }
    if let Some(raw) = non_empty_os_var(BOUNDARY_LIB_ENV) {
        return check(Path::new(&raw), BOUNDARY_LIB_ENV);
    }
    if target_triple == host_target_triple()
        && let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        let sibling = dir.join(boundary_lib_filename());
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    anyhow::bail!(
        "could not locate `{}` for target `{target_triple}`. Build it with \
         `cargo build -p bex2_boundary --features library`, or pass its path via \
         `--boundary-lib <PATH>` or `{BOUNDARY_LIB_ENV}=<PATH>`.",
        boundary_lib_filename()
    )
}

/// Link a Cranelift [`NativeObject`] compiled in library mode against
/// `boundary_lib` (and `io_lib` when needed) into a shared library that
/// exports only the `baml_lib_*` C functions, installed at `output_path`.
///
/// Every other symbol stays local, so two such libraries loaded into one
/// process never bind to each other's runtime.
pub(crate) fn link_shared_library(
    obj: &NativeObject,
    boundary_lib: &Path,
    io_lib: Option<&Path>,
    output_path: &Path,
    target_triple: &str,
) -> Result<()> {
    if !is_apple_darwin(target_triple) && !is_linux(target_triple) {
        anyhow::bail!("`--shared` supports macOS and Linux targets only, not `{target_triple}`");
    }
    if target_triple.contains("-musl") {
        // The library would need the host's glibc, and a static musl host cannot load it.
        anyhow::bail!("`--shared` does not support musl targets (`{target_triple}`)");
    }
    let linker_override = resolve_linker_override(target_triple);
    let host_triple = host_target_triple();
    if target_triple != host_triple && linker_override.is_none() {
        anyhow::bail!(
            "cannot cross-link a `--shared` library for `{target_triple}` on host \
             `{host_triple}` without a cross-linker. Set `{BAML_CC_ENV}` or `{CC_ENV}` to a \
             linker targeting `{target_triple}`, and pass a `--boundary-lib` built for it."
        );
    }
    validate_linker_target(target_triple, &host_triple, linker_override.is_some())?;

    let output_dir = match output_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create output directory {}", parent.display())
            })?;
            parent
        }
        _ => Path::new("."),
    };
    let staging = tempfile::Builder::new()
        .prefix(".baml-native-link-")
        .tempdir_in(output_dir)
        .with_context(|| {
            format!(
                "failed to create link staging directory in {}",
                output_dir.display()
            )
        })?;
    let obj_path = staging.path().join("module.o");
    fs::write(&obj_path, &obj.object)
        .with_context(|| format!("failed to write object file {}", obj_path.display()))?;
    let staged_out = staging.path().join("out.lib");
    let install_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("libbaml.dylib")
        .to_string();

    let (program, extra_args) = linker_override
        .as_deref()
        .map(parse_linker_command)
        .unwrap_or_else(|| (OsString::from("cc"), Vec::new()));
    let mut cmd = Command::new(&program);
    cmd.args(&extra_args);
    let safe_obj = safe_linker_path(&obj_path, false);
    let safe_boundary = safe_linker_path(boundary_lib, false);
    let safe_io = io_lib.map(|p| safe_linker_path(p, false));
    let safe_out = safe_linker_path(&staged_out, false);

    if is_apple_darwin(target_triple) {
        let exports_path = staging.path().join("exports.txt");
        let list: String = BOUNDARY_EXPORTS.iter().map(|s| format!("_{s}\n")).collect();
        fs::write(&exports_path, list).context("failed to write the exported symbols list")?;
        if let Some(arch) = darwin_arch_flag(target_triple) {
            cmd.args(["-arch", arch]);
        }
        cmd.arg("-dynamiclib");
        for name in BOUNDARY_EXPORTS {
            cmd.arg(format!("-Wl,-u,_{name}"));
        }
        cmd.arg(&safe_obj);
        if let Some(io_path) = &safe_io {
            cmd.arg(io_path);
        }
        cmd.arg(&safe_boundary)
            .arg("-o")
            .arg(&safe_out)
            .arg("-Wl,-dead_strip")
            .arg(format!("-Wl,-install_name,@rpath/{install_name}"));
        let mut exports_arg = OsString::from("-Wl,-exported_symbols_list,");
        exports_arg.push(exports_path.as_os_str());
        cmd.arg(exports_arg);
        if safe_io.is_some() {
            cmd.args([
                "-framework",
                "Security",
                "-framework",
                "CoreFoundation",
                "-framework",
                "SystemConfiguration",
            ]);
        }
    } else {
        let script_path = staging.path().join("exports.map");
        let globals: String = BOUNDARY_EXPORTS.iter().map(|s| format!("{s}; ")).collect();
        fs::write(&script_path, format!("{{ global: {globals}local: *; }};\n"))
            .context("failed to write the version script")?;
        cmd.arg("-shared");
        // `--require-defined` (also `-u`): an archive that lacks one of the C
        // functions (built before it existed) fails the link instead of
        // producing a library without it. On macOS the exported symbols
        // list already fails for an undefined name.
        for name in BOUNDARY_EXPORTS {
            cmd.arg(format!("-Wl,--require-defined={name}"));
        }
        cmd.arg(&safe_obj).arg("-Wl,--start-group");
        if let Some(io_path) = &safe_io {
            cmd.arg(io_path);
        }
        cmd.arg(&safe_boundary)
            .arg("-Wl,--end-group")
            .arg("-o")
            .arg(&safe_out)
            .arg(format!("-Wl,-soname,{install_name}"));
        let mut script_arg = OsString::from("-Wl,--version-script=");
        script_arg.push(script_path.as_os_str());
        cmd.arg(script_arg)
            .args(["-Wl,--gc-sections", "-lm", "-lpthread", "-ldl"]);
    }

    let label = format_linker_label(&program, &extra_args);
    let output = cmd
        .output()
        .with_context(|| format!("failed to invoke linker `{label}`"))?;
    if !output.status.success() {
        anyhow::bail!(
            "shared library link failed ({label} exited with {}):\n{}{}\n(undefined \
             `baml_lib_*` symbols mean the boundary library was built without its `library` \
             feature: `cargo build -p bex2_boundary --features library`)",
            output
                .status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string()),
            String::from_utf8_lossy(&output.stderr).trim_end(),
            String::from_utf8_lossy(&output.stdout).trim_end(),
        );
    }
    install_linked_executable(&staged_out, output_path, staging.path())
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
        assert_eq!(io_lib_filename("aarch64-apple-darwin"), "libbex2_io.a");
        assert_eq!(io_lib_filename("x86_64-unknown-linux-gnu"), "libbex2_io.a");
        assert_eq!(io_lib_filename("x86_64-pc-windows-msvc"), "bex2_io.lib");
    }

    #[test]
    fn resolve_io_lib_precedence_and_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let explicit = tmp.path().join("explicit-io.a");
        let env_lib = tmp.path().join("env-io.a");
        let rt_dir = tmp.path().join("rt");
        let exe_dir = tmp.path().join("bin");
        fs::create_dir_all(&rt_dir).unwrap();
        fs::create_dir_all(&exe_dir).unwrap();
        let rt_sibling = rt_dir.join("libbex2_io.a");
        let exe_sibling = exe_dir.join("libbex2_io.a");

        fs::write(&explicit, b"explicit").unwrap();
        fs::write(&env_lib, b"env").unwrap();
        fs::write(&rt_sibling, b"rt-sibling").unwrap();
        fs::write(&exe_sibling, b"exe-sibling").unwrap();

        let host = "aarch64-apple-darwin";
        assert_eq!(
            resolve_io_lib_with(
                Some(&explicit),
                Some(env_lib.as_os_str()),
                Some(&rt_dir),
                Some(&exe_dir),
                host,
                host
            )
            .unwrap(),
            explicit
        );
        assert_eq!(
            resolve_io_lib_with(
                None,
                Some(env_lib.as_os_str()),
                Some(&rt_dir),
                Some(&exe_dir),
                host,
                host
            )
            .unwrap(),
            env_lib
        );
        assert_eq!(
            resolve_io_lib_with(None, None, Some(&rt_dir), Some(&exe_dir), host, host).unwrap(),
            rt_sibling
        );
        assert_eq!(
            resolve_io_lib_with(None, None, None, Some(&exe_dir), host, host).unwrap(),
            exe_sibling
        );
        let err = resolve_io_lib_with(
            None,
            None,
            None,
            Some(&exe_dir),
            "x86_64-unknown-linux-gnu",
            host,
        )
        .unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("cargo build -p bex2_io"), "{msg}");
        assert!(msg.contains("--io-lib"), "{msg}");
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
