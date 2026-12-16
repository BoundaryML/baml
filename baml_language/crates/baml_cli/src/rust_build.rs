//! Compiles the Rust that one program needs into one library file.
//!
//! `.baml/rust/program/<id>/` is a small Cargo workspace of its own, with one
//! crate that depends on the connectors of each package. It is not part of the
//! user's workspace, so it gets copies of the `[profile]` and `[patch]` sections
//! and of the `Cargo.lock`.

use std::{
    collections::{HashSet, VecDeque},
    ffi::OsString,
    fmt::Write as _,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use baml_rust_workspace::package::{STRICT_FEATURE, types_crate_name};
use sha2::{Digest as _, Sha256};

use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
    rust_project::{RustPackage, read, relative, rust_dir, slashes, write},
};

/// The Rust that baml's prebuilt runtime was compiled with. Code from another
/// version may not link with it.
pub(crate) const RUST_VERSION: &str = "1.100.1";

/// Points at a `rustc` to use instead of the one from rustup.
const BAML_RUSTC_ENV: &str = "BAML_RUSTC";

/// The name of the crate that everything is packed into.
const PROGRAM: &str = "program";

/// Compiles `packages` for a program whose root package has its home at `home`.
pub(crate) fn build(
    packages: &[RustPackage],
    home: &Path,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
) -> Result<ExtraLinkInputs> {
    let cargo = Cargo::find()?;
    let started = Instant::now();
    let root = RootWorkspace::read(home, packages)?;
    let dir = write_program(packages, home, &root, config.strict)?;
    lock(&cargo, packages, home, &dir)?;

    let host = native_link::host_target_triple();
    let cross_target = (config.target_triple != host).then_some(config.target_triple);
    cargo.pin(&dir, cross_target)?;
    let target_dir = rust_dir(home).join("target");
    let run = cargo.run(|offline| {
        if !offline {
            config.reporter.spin("Fetching", "Rust libraries");
        }
        let mut command = cargo.command(&dir);
        command
            .args(["rustc", "--lib", "--message-format=json-render-diagnostics"])
            .arg("--target-dir")
            .arg(&target_dir);
        if config.profile == NativeBuildProfile::Release {
            command.arg("--release");
        }
        if let Some(triple) = cross_target {
            command.args(["--target", triple]);
            set_linker(&mut command, triple);
        }
        if output_kind == NativeOutputKind::SharedLibrary
            && native_link::is_linux(config.target_triple)
        {
            command.env("CARGO_ENCODED_RUSTFLAGS", "-Crelocation-model=pic");
        }
        if offline {
            command.arg("--offline");
        }
        command.args(["--", "--print=native-static-libs"]);
        run_with_progress(command)
    })?;

    if !run.status.success() {
        let stderr = String::from_utf8_lossy(&run.stderr);
        let hint = cross_target
            .and_then(|triple| cross_c_compiler_hint(triple, &stderr))
            .map(|hint| format!("\n{hint}"))
            .unwrap_or_default();
        bail!("the Rust code does not compile\n\n{}{hint}", stderr.trim());
    }
    if run.built_crates > 0 {
        config.reporter.spin(
            "Compiled",
            format!(
                "{} Rust crate{} in {:.1}s",
                run.built_crates,
                if run.built_crates == 1 { "" } else { "s" },
                started.elapsed().as_secs_f64()
            ),
        );
    }
    let link_flags = dir.join(format!(
        "link_{}_{}.json",
        config.target_triple,
        match config.profile {
            NativeBuildProfile::Dev => "dev",
            NativeBuildProfile::Release => "release",
        }
    ));
    remember_link_flags(run.link_acc.finish(&run.stderr)?, &link_flags)
}

/// Runs `cargo check` on the Rust that the users of `packages` wrote.
pub(crate) fn check(packages: &[RustPackage], strict: bool) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let cargo = Cargo::find()?;
    let mut homes: Vec<&Path> = packages.iter().map(|package| &*package.home).collect();
    homes.sort_unstable();
    homes.dedup();
    for home in homes {
        let output = cargo.run(|offline| {
            let mut command = cargo.command(home);
            command.args(["check", "--quiet"]);
            if console::colors_enabled_stderr() {
                command.args(["--color", "always"]);
            }
            for package in packages.iter().filter(|package| package.home == home) {
                command.args(["--package", &package.crate_name]);
                if strict {
                    let types = types_crate_name(&package.name);
                    command
                        .arg("--features")
                        .arg(format!("{types}/{STRICT_FEATURE}"));
                }
            }
            if offline {
                command.arg("--offline");
            }
            command.output().map_err(cannot_start)
        })?;
        let messages = String::from_utf8_lossy(&output.stderr);
        if !messages.trim().is_empty() {
            #[expect(clippy::print_stderr, reason = "the messages of the Rust compiler")]
            {
                eprintln!("{}", messages.trim_end());
            }
        }
        if !output.status.success() {
            bail!("the Rust code does not compile");
        }
    }
    Ok(())
}

/// rustc says which system libraries to link only when it runs, so a build that
/// had nothing to do needs the answer of the one before.
fn remember_link_flags(mut inputs: ExtraLinkInputs, path: &Path) -> Result<ExtraLinkInputs> {
    if !inputs.native_static_libs.is_empty() {
        write(path, &serde_json::to_string(&inputs)?)?;
    } else if let Ok(text) = fs::read_to_string(path) {
        let before: ExtraLinkInputs = serde_json::from_str(&text)
            .with_context(|| format!("cannot read {}", path.display()))?;
        inputs.native_static_libs = before.native_static_libs;
    }
    Ok(inputs)
}

// ── The program crate ────────────────────────────────────────────────────────

/// The sections of the `Cargo.toml` at `home` that apply to a whole build.
#[derive(Default)]
struct RootWorkspace {
    /// `[profile]` and `[patch]`, ready to go into another `Cargo.toml`.
    sections: String,
}

impl RootWorkspace {
    fn read(home: &Path, packages: &[RustPackage]) -> Result<Self> {
        let path = home.join("Cargo.toml");
        let mut root = if path.is_file() {
            read(&path)?
                .parse::<toml::Table>()
                .with_context(|| format!("cannot read {}", path.display()))?
        } else {
            toml::Table::new()
        };
        let mut sections = toml::Table::new();
        let user_crates: Vec<&str> = packages.iter().map(|p| &*p.crate_name).collect();
        let profiles = profiles(root.remove("profile"), &user_crates)
            .with_context(|| format!("cannot read {}", path.display()))?;
        sections.insert("profile".into(), profiles.into());
        if let Some(mut patch) = root.remove("patch") {
            for source in patch.as_table_mut().into_iter().flatten() {
                for dependency in source.1.as_table_mut().into_iter().flatten() {
                    make_path_absolute(dependency.1, home);
                }
            }
            sections.insert("patch".into(), patch);
        }
        Ok(Self {
            sections: toml::to_string(&sections)?,
        })
    }
}

/// The user's profiles, where libraries have no debug info and no incremental
/// cache unless they say so. Both take a lot of disk space.
fn profiles(own: Option<toml::Value>, user_crates: &[&str]) -> Result<toml::Table> {
    let mut profiles = match own {
        Some(profiles) => profiles.try_into()?,
        None => toml::Table::new(),
    };
    for (_, profile) in &mut profiles {
        if let Some(profile) = profile.as_table_mut() {
            // The runtime catches Rust panics, and is linked with the result.
            profile.remove("panic");
            profile.remove("lto");
        }
    }
    let packages = subtable(subtable(&mut profiles, "dev")?, "package")?;
    let libraries = subtable(packages, "*")?;
    libraries.entry("debug").or_insert(false.into());
    libraries.entry("incremental").or_insert(false.into());
    for name in user_crates {
        subtable(packages, name)?
            .entry("incremental")
            .or_insert(true.into());
    }
    Ok(profiles)
}

/// The table at `key`, which is created if it is missing.
fn subtable<'t>(table: &'t mut toml::Table, key: &str) -> Result<&'t mut toml::Table> {
    table
        .entry(key)
        .or_insert_with(|| toml::Table::new().into())
        .as_table_mut()
        .with_context(|| format!("`{key}` in `[profile]` is not a table"))
}

fn make_path_absolute(dependency: &mut toml::Value, home: &Path) {
    if let Some(toml::Value::String(path)) = dependency
        .as_table_mut()
        .and_then(|table| table.get_mut("path"))
    {
        *path = slashes(&home.join(&*path));
    }
}

/// Writes the crate for this combination of packages, and returns its folder.
fn write_program(
    packages: &[RustPackage],
    home: &Path,
    root: &RootWorkspace,
    strict: bool,
) -> Result<PathBuf> {
    let mut id = Sha256::new();
    for package in packages {
        id.update(
            relative(home, &package.connectors())
                .as_os_str()
                .as_encoded_bytes(),
        );
        id.update([0]);
    }
    let dir = rust_dir(home)
        .join("program")
        .join(hex::encode(&id.finalize()[..8]));

    let mut manifest = format!(
        "# Written by baml. Your changes would be lost.\n\
         [package]\n\
         name = \"{PROGRAM}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [lib]\n\
         crate-type = [\"staticlib\"]\n\
         \n\
         [workspace]\n\
         \n\
         [dependencies]\n"
    );
    let mut code = String::from("// Written by baml. Your changes would be lost.\n\n");
    let strict = if strict {
        format!(", features = [\"{STRICT_FEATURE}\"]")
    } else {
        String::new()
    };
    for (index, package) in packages.iter().enumerate() {
        if let Some(other) = packages[..index]
            .iter()
            .find(|other| other.name == package.name)
        {
            bail!(
                "two packages of this program are both named `{}`, so their Rust cannot be in one \
                 program: {} and {}",
                package.name,
                other.dir.display(),
                package.dir.display()
            );
        }
        let connectors = package.connectors();
        let name = connectors
            .file_name()
            .expect("the connectors have a folder")
            .to_string_lossy();
        let path = slashes(&relative(&dir, &connectors));
        let _ = writeln!(manifest, "{name} = {{ path = \"{path}\"{strict} }}");
        let _ = writeln!(code, "extern crate {name};");
    }
    let _ = write!(manifest, "\n{}", root.sections);
    write(&dir.join("Cargo.toml"), &manifest)?;
    write(&dir.join("src/lib.rs"), &code)?;
    Ok(dir)
}

/// Makes the program use the library versions of the project's `Cargo.lock`.
///
/// Cargo first adds what is missing to that file, as it would in a build.
fn lock(cargo: &Cargo, packages: &[RustPackage], home: &Path, program: &Path) -> Result<()> {
    if !home.join("Cargo.toml").is_file() {
        return Ok(());
    }
    let lockfile = home.join("Cargo.lock");
    let state = || -> Result<String> {
        let mut state = Sha256::new();
        let own = packages.iter().filter(|package| package.home == home);
        let manifests = own.map(|package| package.dir.join("Cargo.toml"));
        for path in manifests.chain([home.join("Cargo.toml"), lockfile.clone()]) {
            state.update(fs::read(path).unwrap_or_default());
            state.update([0]);
        }
        Ok(hex::encode(state.finalize()))
    };
    let seen = program.join("locked");
    if fs::read_to_string(&seen).ok() == Some(state()?) {
        return Ok(());
    }
    let output = cargo.run(|offline| {
        let mut command = cargo.command(home);
        command.args(["update", "--workspace", "--quiet"]);
        if offline {
            command.arg("--offline");
        }
        command.output().map_err(cannot_start)
    })?;
    if !output.status.success() {
        bail!(
            "cannot find versions for the Rust libraries of {}\n\n{}",
            home.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    write(&program.join("Cargo.lock"), &read(&lockfile)?)?;
    write(&seen, &state()?)
}

// ── Cargo ────────────────────────────────────────────────────────────────────

/// Cargo with the Rust version that this baml needs.
pub(crate) struct Cargo {
    /// From `BAML_RUSTC`. rustup chooses the compiler if it is not set.
    rustc: Option<PathBuf>,
}

/// What [`Cargo::run`] needs to know about a finished command.
trait Finished {
    fn status(&self) -> ExitStatus;
    fn stderr(&self) -> &[u8];
}

impl Finished for Output {
    fn status(&self) -> ExitStatus {
        self.status
    }

    fn stderr(&self) -> &[u8] {
        &self.stderr
    }
}

impl Finished for CargoRunResult {
    fn status(&self) -> ExitStatus {
        self.status
    }

    fn stderr(&self) -> &[u8] {
        &self.stderr
    }
}

impl Cargo {
    pub(crate) fn find() -> Result<Self> {
        let Some(rustc) = native_link::non_empty_os_var(BAML_RUSTC_ENV) else {
            if native_link::find_executable_in_path("rustup").is_none() {
                bail!(
                    "this project has Rust code, and rustup is not installed. Get it from \
                     https://rustup.rs (Homebrew's `rustup` is in `$(brew --prefix rustup)/bin`, \
                     which has to be in PATH). If something else manages Rust for you, set \
                     `{BAML_RUSTC_ENV}` to its `rustc`"
                );
            }
            return Ok(Self { rustc: None });
        };
        let rustc = resolve_explicit_rustc_path(PathBuf::from(rustc))?;
        let output = Command::new(&rustc)
            .arg("--version")
            .output()
            .with_context(|| format!("cannot run `{}`", rustc.display()))?;
        let version = String::from_utf8_lossy(&output.stdout);
        if !output.status.success()
            || parse_rustc_version(&version) < parse_rustc_version(&format!("rustc {RUST_VERSION}"))
        {
            bail!(
                "this version of baml needs Rust {RUST_VERSION}, and `{BAML_RUSTC_ENV}` is `{}`, \
                 which is `{}`",
                rustc.display(),
                version.trim()
            );
        }
        Ok(Self { rustc: Some(rustc) })
    }

    /// Cargo in the folder `dir`, without the Rust settings of this machine, so
    /// that the same project gives the same program everywhere.
    pub(crate) fn command(&self, dir: &Path) -> Command {
        let mut command = Command::new("cargo");
        command.current_dir(dir).stdin(Stdio::null());
        #[expect(
            clippy::disallowed_methods,
            reason = "they are for Cargo, not for baml"
        )]
        for (name, _) in std::env::vars_os() {
            if is_rust_setting(&name) {
                command.env_remove(name);
            }
        }
        // Set but empty, this also overrides `~/.cargo/config.toml`.
        command.env("CARGO_ENCODED_RUSTFLAGS", "");
        if let Some(rustc) = &self.rustc {
            command.env("RUSTC", rustc);
        }
        command
    }

    /// Makes rustup use the right version in `dir`, and install it if needed.
    fn pin(&self, dir: &Path, cross_target: Option<&str>) -> Result<()> {
        if self.rustc.is_some() {
            return Ok(());
        }
        let targets = cross_target
            .map(|triple| format!("targets = [\"{triple}\"]\n"))
            .unwrap_or_default();
        write(
            &dir.join("rust-toolchain.toml"),
            &format!("[toolchain]\nchannel = \"{RUST_VERSION}\"\n{targets}"),
        )
    }

    /// Runs a command without the network, and then with it if that is why it
    /// failed.
    fn run<T: Finished>(&self, mut run: impl FnMut(bool) -> Result<T>) -> Result<T> {
        let offline = run(true)?;
        if offline.status().success() || !should_retry_online(offline.stderr()) {
            return Ok(offline);
        }
        run(false)
    }
}

/// Whether an environment variable changes what Rust code compiles to.
fn is_rust_setting(name: &OsString) -> bool {
    let name = name.to_string_lossy();
    matches!(
        &*name,
        "RUSTFLAGS"
            | "RUSTC"
            | "RUSTC_WRAPPER"
            | "RUSTC_WORKSPACE_WRAPPER"
            | "RUSTUP_TOOLCHAIN"
            | "CARGO_INCREMENTAL"
            | "CARGO_TARGET_DIR"
    ) || name.starts_with("CARGO_BUILD_")
        || name.starts_with("CARGO_PROFILE_")
        || (name.starts_with("CARGO_TARGET_") && name.ends_with("_RUSTFLAGS"))
}

/// Links build scripts' test programs for `triple` with baml's own linker,
/// unless the user has chosen one.
fn set_linker(command: &mut Command, triple: &str) {
    let name = format!("{}_LINKER", cargo_target_env_prefix(triple));
    if native_link::non_empty_os_var(&name).is_none()
        && native_link::is_linux(triple)
        && let Ok(lld) = native_link::resolve_baml_lld()
    {
        command.env(name, lld);
    }
}

fn cannot_start(error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow!(
            "`cargo` is not in PATH. It comes with rustup, which you can get from https://rustup.rs"
        )
    } else {
        anyhow::Error::new(error).context("cannot run `cargo`")
    }
}

fn resolve_explicit_rustc_path(raw: PathBuf) -> Result<PathBuf> {
    if raw.is_relative() && raw.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
        std::path::absolute(&raw).with_context(|| {
            format!(
                "failed to resolve relative `{BAML_RUSTC_ENV}` path `{}`",
                raw.display()
            )
        })
    } else {
        Ok(raw)
    }
}

fn parse_rustc_version(version_output: &str) -> Option<(u64, u64, u64)> {
    let token = version_output.split_whitespace().nth(1)?;
    let core = token.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// Compute Cargo's target-specific env var prefix for `target_triple`, e.g.
/// `x86_64-unknown-linux-musl` -> `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL`.
fn cargo_target_env_prefix(target_triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        target_triple.to_ascii_uppercase().replace('-', "_")
    )
}

/// Runs Cargo and shows which crates it compiles.
fn run_with_progress(mut command: Command) -> Result<CargoRunResult> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(cannot_start)?;
    let stdout = child.stdout.take().expect("piped cargo stdout");
    let stderr = child.stderr.take().expect("piped cargo stderr");

    let show_live_spinner =
        crate::output::progress() && !crate::reporter::quiet() && console::Term::stderr().is_term();
    let pb = if show_live_spinner {
        let spinner = indicatif::ProgressBar::new_spinner();
        spinner.set_style(
            indicatif::ProgressStyle::with_template("    {spinner:.magenta} {msg}")
                .unwrap_or_else(|_| indicatif::ProgressStyle::default_spinner()),
        );
        spinner.enable_steady_tick(Duration::from_millis(80));
        spinner.set_message("cargo resolving workspace...");
        Some(spinner)
    } else {
        None
    };

    let state = Arc::new(Mutex::new(CargoProgressState::default()));

    let state_out = Arc::clone(&state);
    let pb_out = pb.clone();
    let stdout_thread = std::thread::spawn(move || {
        let mut acc = CargoLinkAccumulator::default();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some((crate_name, fresh)) = acc.feed_json_line(&line)
                && let Ok(mut guard) = state_out.lock()
            {
                if !fresh && crate_name != PROGRAM {
                    guard.built_crates += 1;
                }
                if !crate_name.is_empty() {
                    let normalized = crate_name.replace('-', "_");
                    if let Some(pos) = guard.in_flight.iter().position(|entry| {
                        entry
                            .split_whitespace()
                            .next()
                            .is_some_and(|n| n.replace('-', "_") == normalized)
                    }) {
                        guard.in_flight.remove(pos);
                    }
                }
                if let Some(spinner) = &pb_out {
                    spinner.set_message(guard.format_message());
                }
            }
            line.clear();
        }
        acc
    });

    let state_err = Arc::clone(&state);
    let pb_err = pb.clone();
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some((kind, label)) = parse_cargo_stderr_crate(&line)
                && let Ok(mut guard) = state_err.lock()
            {
                if kind == "compiling" {
                    if !guard.in_flight.contains(&label) {
                        guard.in_flight.push_back(label);
                    }
                } else {
                    guard.phase = Some(label);
                }
                if let Some(spinner) = &pb_err {
                    spinner.set_message(guard.format_message());
                }
            }
            buf.extend_from_slice(line.as_bytes());
            line.clear();
        }
        buf
    });

    let status = child.wait().context("failed waiting for `cargo rustc`")?;
    let link_acc = stdout_thread.join().unwrap_or_default();
    let stderr_bytes = stderr_thread.join().unwrap_or_default();
    if let Some(spinner) = pb {
        spinner.finish_and_clear();
    }
    let built_crates = state.lock().map(|g| g.built_crates).unwrap_or(0);

    Ok(CargoRunResult {
        status,
        stderr: stderr_bytes,
        built_crates,
        link_acc,
    })
}

#[derive(serde::Deserialize)]
#[serde(tag = "reason")]
enum CargoMessage {
    #[serde(rename = "compiler-artifact")]
    CompilerArtifact {
        #[serde(default)]
        fresh: bool,
        #[serde(default)]
        target: CargoTarget,
        #[serde(default)]
        filenames: Vec<String>,
    },
    #[serde(rename = "build-script-executed")]
    BuildScriptExecuted {
        #[serde(default)]
        linked_paths: Vec<String>,
    },
    #[serde(rename = "compiler-message")]
    CompilerMessage {
        #[serde(default)]
        message: CargoDiagnostic,
    },
    #[serde(other)]
    Other,
}

#[derive(Default, serde::Deserialize)]
struct CargoTarget {
    #[serde(default)]
    name: String,
    #[serde(default)]
    crate_types: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
struct CargoDiagnostic {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    rendered: Option<String>,
}

/// Single-pass Cargo JSON accumulator fed directly from the stdout reader
/// thread, collecting [`ExtraLinkInputs`] while reporting compiled crate names
/// to the live TTY spinner.
#[derive(Default)]
struct CargoLinkAccumulator {
    archive_path: Option<PathBuf>,
    lib_dirs: Vec<PathBuf>,
    framework_dirs: Vec<PathBuf>,
    native_static_libs: Vec<String>,
    seen_lib_dirs: HashSet<PathBuf>,
    seen_framework_dirs: HashSet<PathBuf>,
}

impl CargoLinkAccumulator {
    fn feed_json_line(&mut self, line: &str) -> Option<(String, bool)> {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            return None;
        }
        let msg: CargoMessage = serde_json::from_str(trimmed).ok()?;
        match msg {
            CargoMessage::CompilerArtifact {
                fresh,
                target,
                filenames,
            } => {
                if target.name == PROGRAM && target.crate_types.iter().any(|ct| ct == "staticlib") {
                    for f in filenames {
                        if f.ends_with(".a") || f.ends_with(".lib") {
                            self.archive_path = Some(PathBuf::from(f));
                        }
                    }
                }
                Some((target.name, fresh))
            }
            CargoMessage::BuildScriptExecuted { linked_paths } => {
                for raw in linked_paths {
                    if let Some(fw) = raw.strip_prefix("framework=") {
                        let dir = PathBuf::from(fw);
                        if self.seen_framework_dirs.insert(dir.clone()) {
                            self.framework_dirs.push(dir);
                        }
                    } else if raw.starts_with("crate=") || raw.starts_with("dependency=") {
                        // Rust rlib search directories — not native C library paths.
                    } else {
                        let native = raw
                            .strip_prefix("native=")
                            .or_else(|| raw.strip_prefix("all="))
                            .unwrap_or(&raw);
                        let dir = PathBuf::from(native);
                        if self.seen_lib_dirs.insert(dir.clone()) {
                            self.lib_dirs.push(dir);
                        }
                    }
                }
                None
            }
            CargoMessage::CompilerMessage { message } => {
                let text = message.message.as_deref().or(message.rendered.as_deref());
                if let Some(text) = text
                    && let Some((_, rest)) = text.split_once("native-static-libs:")
                {
                    self.native_static_libs
                        .extend(native_link::parse_native_static_libs(rest));
                }
                None
            }
            CargoMessage::Other => None,
        }
    }

    fn finish(mut self, stderr_bytes: &[u8]) -> Result<ExtraLinkInputs> {
        // Fallback: capture `native-static-libs:` from stderr if Cargo emitted
        // it there instead of as a JSON compiler-message.
        if self.native_static_libs.is_empty() {
            let stderr = String::from_utf8_lossy(stderr_bytes);
            for line in stderr.lines() {
                if let Some((_, rest)) = line.split_once("native-static-libs:") {
                    self.native_static_libs
                        .extend(native_link::parse_native_static_libs(rest));
                }
            }
        }

        let archive = self
            .archive_path
            .context("Cargo finished, but did not say where the compiled library is")?;

        Ok(ExtraLinkInputs {
            archives: vec![archive],
            lib_dirs: self.lib_dirs,
            framework_dirs: self.framework_dirs,
            native_static_libs: self.native_static_libs,
        })
    }
}

struct CargoRunResult {
    status: ExitStatus,
    stderr: Vec<u8>,
    built_crates: usize,
    link_acc: CargoLinkAccumulator,
}

#[derive(Default)]
struct CargoProgressState {
    in_flight: VecDeque<String>,
    built_crates: usize,
    phase: Option<String>,
}

impl CargoProgressState {
    fn format_message(&self) -> String {
        if !self.in_flight.is_empty() {
            let shown: Vec<&str> = self.in_flight.iter().take(3).map(String::as_str).collect();
            let extra = self.in_flight.len().saturating_sub(shown.len());
            let suffix = if extra > 0 {
                format!(" (+{extra} more)")
            } else {
                String::new()
            };
            format!(
                "cargo [{} built] {}{suffix}",
                self.built_crates,
                shown.join(", ")
            )
        } else if let Some(phase) = &self.phase {
            format!("cargo {phase}")
        } else {
            format!("cargo [{} built]", self.built_crates)
        }
    }
}

fn parse_cargo_stderr_crate(line: &str) -> Option<(&'static str, String)> {
    let trimmed = line.trim_start();
    for verb in ["Compiling ", "Checking "] {
        if let Some(rest) = trimmed.strip_prefix(verb) {
            let mut parts = rest.split_whitespace();
            let name = parts.next()?;
            let ver = parts.next();
            let label = match ver {
                Some(v) if v.starts_with('v') => format!("{name} {v}"),
                _ => name.to_string(),
            };
            return Some(("compiling", label));
        }
    }
    for verb in ["Updating ", "Locking ", "Downloading ", "Downloaded "] {
        if trimmed.starts_with(verb) {
            return Some(("phase", trimmed.to_string()));
        }
    }
    None
}

fn cross_c_compiler_hint(target_triple: &str, stderr: &str) -> Option<String> {
    let missing_c_tool = stderr.contains("failed to find tool")
        || stderr.contains("ToolNotFound")
        || (stderr.contains("cc::Build") && stderr.contains("not found"));
    if !missing_c_tool {
        return None;
    }
    let cc_var = format!("CC_{}", target_triple.replace('-', "_"));
    let zig_target = target_triple.replace("-unknown-", "-");
    Some(format!(
        "hint: a Rust dependency compiles C/C++ code for `{target_triple}` via `cc`, \
         which requires a cross C compiler. Install the target cross-compiler (e.g. \
         `{target_triple}-gcc`) or set `{cc_var}=\"zig cc -target {zig_target}\"` \
         (target-scoped so host build scripts and proc-macros keep using the host compiler)."
    ))
}

fn should_retry_online(stderr_bytes: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr_bytes);
    // Never retry online if rustc emitted a real Rust compile error.
    if stderr.contains("error[E") || stderr.contains("aborting due to") {
        return false;
    }
    stderr.contains("offline")
        || stderr.contains("network")
        || stderr.contains("no matching package")
        || stderr.contains("failed to select a version")
        || stderr.contains("failed to get")
        || stderr.contains("failed to load source")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rustc_version_handles_release_and_prerelease() {
        assert_eq!(
            parse_rustc_version("rustc 1.91.1 (ed61e7d7e 2025-11-07)"),
            Some((1, 91, 1))
        );
        assert_eq!(
            parse_rustc_version("rustc 1.98.0-nightly (deadbeef 2026-08-18)"),
            Some((1, 98, 0))
        );
        assert_eq!(parse_rustc_version("not rustc"), None);
    }

    #[test]
    fn cross_c_compiler_hint_triggers_only_for_missing_cc_tool() {
        let hint = cross_c_compiler_hint(
            "aarch64-unknown-linux-gnu",
            "error occurred in cc-rs: failed to find tool \"aarch64-linux-gnu-gcc\": No such file",
        )
        .expect("should produce hint");
        assert!(hint.contains("CC_aarch64_unknown_linux_gnu"), "{hint}");
        assert!(hint.contains("zig cc -target aarch64-linux-gnu"), "{hint}");
        assert_eq!(
            cross_c_compiler_hint(
                "aarch64-unknown-linux-gnu",
                "error[E0308]: mismatched types"
            ),
            None
        );
    }

    #[test]
    fn cargo_link_accumulator_extracts_artifact_paths_and_libs() {
        let json_stdout = concat!(
            r#"{"reason":"build-script-executed","linked_paths":["native=/opt/custom/lib","framework=/Library/Frameworks","dependency=/tmp/deps"]}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"note","message":"native-static-libs: -framework Security -liconv \"C:\\Program Files\\foo.lib\""}}"#,
            "\n",
            r#"{"reason":"compiler-artifact","target":{"name":"program","crate_types":["staticlib"]},"filenames":["/tmp/target/release/libprogram.a"]}"#,
            "\n",
            r#"{"reason":"build-finished","success":true}"#,
            "\n",
        );

        let mut acc = CargoLinkAccumulator::default();
        let mut artifacts = Vec::new();
        for line in json_stdout.lines() {
            if let Some(item) = acc.feed_json_line(line) {
                artifacts.push(item);
            }
        }
        assert_eq!(artifacts, vec![(PROGRAM.to_string(), false)]);

        let extras = acc.finish(b"").unwrap();
        assert_eq!(
            extras.archives,
            vec![PathBuf::from("/tmp/target/release/libprogram.a")]
        );
        assert_eq!(extras.lib_dirs, vec![PathBuf::from("/opt/custom/lib")]);
        assert_eq!(
            extras.framework_dirs,
            vec![PathBuf::from("/Library/Frameworks")]
        );
        assert_eq!(
            extras.native_static_libs,
            vec![
                "-framework",
                "Security",
                "-liconv",
                r"C:\Program Files\foo.lib"
            ]
        );
    }

    #[test]
    fn cargo_target_env_prefix_formats_triples_for_cargo() {
        assert_eq!(
            cargo_target_env_prefix("x86_64-unknown-linux-musl"),
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL"
        );
        assert_eq!(
            cargo_target_env_prefix("aarch64-unknown-linux-gnu"),
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU"
        );
    }

    #[test]
    fn resolve_explicit_rustc_path_absolutizes_relative_paths_with_separators() {
        assert_eq!(
            resolve_explicit_rustc_path(PathBuf::from("rustc")).unwrap(),
            PathBuf::from("rustc")
        );

        let resolved = resolve_explicit_rustc_path(PathBuf::from("./tools/rustc")).unwrap();
        assert!(
            resolved.is_absolute(),
            "expected absolute path: {resolved:?}"
        );
        assert!(resolved.ends_with(Path::new("tools/rustc")), "{resolved:?}");
    }

    #[test]
    fn baml_builds_with_the_rust_of_its_repository() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rust-toolchain.toml");
        let toolchain = fs::read_to_string(path).unwrap();
        assert!(toolchain.contains(&format!("\"{RUST_VERSION}\"")));
    }
}
