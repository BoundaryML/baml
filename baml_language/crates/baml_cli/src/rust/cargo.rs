//! Runs Cargo so that the same project gives the same program on every machine.

use std::{
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use anyhow::{Context as _, Result, anyhow, bail};

use super::{RUST_VERSION, RustOptions, read_toml};
use crate::native_link;

/// Points at a `rustc` to use instead of the one from rustup.
const BAML_RUSTC_ENV: &str = "BAML_RUSTC";

/// Makes Cargo believe that it is of another release channel.
const CHANNEL_ENV: &str = "__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS";

/// Cargo with the Rust version that this baml needs.
pub(super) struct Cargo {
    rust: Rust,
    /// Never use the network, also not to install parts of Rust.
    offline: bool,
}

/// Where the compiler comes from.
enum Rust {
    Rustup(PathBuf),
    /// From `BAML_RUSTC`, with the `cargo` in PATH.
    Rustc(PathBuf),
}

impl Cargo {
    pub(super) fn find(options: RustOptions) -> Result<Self> {
        let rust = if let Some(rustc) = native_link::non_empty_os_var(BAML_RUSTC_ENV) {
            let rustc = absolute_if_path(PathBuf::from(rustc))?;
            check_version(&rustc)?;
            Rust::Rustc(rustc)
        } else if let Some(rustup) = native_link::find_executable_in_path("rustup") {
            Rust::Rustup(rustup)
        } else {
            bail!(
                "this project has Rust code, and rustup is not installed. Get it from \
                 https://rustup.rs (Homebrew's `rustup` is in `$(brew --prefix rustup)/bin`, \
                 which has to be in PATH). If something else manages Rust for you, set \
                 `{BAML_RUSTC_ENV}` to its `rustc`"
            );
        };
        let cargo = Self {
            rust,
            offline: options.offline,
        };
        if let (Rust::Rustup(rustup), true) = (&cargo.rust, cargo.offline) {
            let rustc = cargo
                .with_rustup(rustup)
                .args(["rustc", "--version"])
                .output();
            if !rustc.context("cannot run `rustup`")?.status.success() {
                bail!(
                    "Rust {RUST_VERSION} is not installed, and with `--offline` baml does not \
                     download it. Run `rustup toolchain install {RUST_VERSION}` first"
                );
            }
        }
        Ok(cargo)
    }

    /// `rustup run` ignores `rust-toolchain.toml` and which `cargo` is in PATH.
    fn with_rustup(&self, rustup: &Path) -> Command {
        let mut command = Command::new(rustup);
        command.arg("run");
        if !self.offline {
            command.arg("--install");
        }
        command.arg(RUST_VERSION);
        command
    }

    /// Cargo in the folder `dir`, without the Rust settings of this machine.
    pub(super) fn command(&self, dir: &Path) -> Command {
        let mut command = match &self.rust {
            Rust::Rustup(rustup) => {
                let mut command = self.with_rustup(rustup);
                command.arg("cargo");
                command
            }
            Rust::Rustc(_) => Command::new("cargo"),
        };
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
        // Set but empty, these also override the user's `config.toml`. Baml reads
        // what Cargo prints, so it must not have color codes.
        command
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_ENCODED_RUSTFLAGS", "")
            .env("RUSTC_WRAPPER", "")
            .env("RUSTC_WORKSPACE_WRAPPER", "");
        if let Rust::Rustc(rustc) = &self.rust {
            command.env("RUSTC", rustc);
        }
        command
    }

    /// Returns the sysroot `target-libdir` directory for `triple` from the
    /// pinned `rustc` toolchain.
    pub(super) fn target_libdir(&self, triple: &str) -> Option<PathBuf> {
        let mut command = match &self.rust {
            Rust::Rustup(rustup) => {
                let mut command = self.with_rustup(rustup);
                command.arg("rustc");
                command
            }
            Rust::Rustc(rustc) => Command::new(rustc),
        };
        let output = command
            .stdin(Stdio::null())
            .args(["--print", "target-libdir", "--target", triple])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let path = String::from_utf8(output.stdout).ok()?;
        let trimmed = path.trim();
        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
    }

    /// Gives each library the features that all crates of the workspace ask for,
    /// not only those that the command builds.
    ///
    /// Cargo has this only on the nightly channel until
    /// <https://github.com/rust-lang/cargo/issues/14774> is done. The variable is
    /// for Cargo's own tests, and unlike `RUSTC_BOOTSTRAP` it changes nothing for
    /// the compiler. If a new Cargo ignores it, programs still compile, but they
    /// share fewer libraries.
    pub(super) fn share_features(command: &mut Command) {
        command
            .env(CHANNEL_ENV, "nightly")
            .args(["--config", "unstable.feature-unification=true"])
            .args(["--config", "resolver.feature-unification=\"workspace\""])
            // Not for a Cargo that a `build.rs` runs.
            .args(["--config", &format!("env.{CHANNEL_ENV}.value=\"stable\"")])
            .args(["--config", &format!("env.{CHANNEL_ENV}.force=true")]);
    }

    /// Whether [`Self::share_features`] changes nothing else in the folder `dir`.
    pub(super) fn can_share_features(dir: &Path) -> bool {
        // Cargo would follow all nightly settings of the user.
        !has_nightly_settings(dir, baml_env::os_var("CARGO_HOME"))
    }

    /// Installs the standard library for another platform.
    pub(super) fn add_target(&self, triple: &str) -> Result<()> {
        let Rust::Rustup(rustup) = &self.rust else {
            return Ok(());
        };
        if self.offline {
            let output = self
                .with_rustup(rustup)
                .args(["rustup", "target", "list", "--installed"])
                .output()
                .context("cannot run `rustup`")?;
            let installed = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && !installed.lines().any(|line| line == triple) {
                bail!(
                    "the Rust standard library for `{triple}` is not installed, and with \
                     `--offline` baml does not download it. Run `rustup target add {triple} \
                     --toolchain {RUST_VERSION}` first"
                );
            }
            return Ok(());
        }
        let output = self
            .with_rustup(rustup)
            .args(["rustup", "target", "add", triple])
            .output()
            .context("cannot run `rustup`")?;
        if !output.status.success() {
            bail!(
                "cannot install the Rust standard library for `{triple}`\n\n{}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }

    /// Runs a command without the network, and then with it if that is why it
    /// failed.
    pub(super) fn run(
        &self,
        command: impl Fn() -> Command,
        run: impl Fn(Command) -> std::io::Result<Output>,
    ) -> Result<Output> {
        let mut offline = command();
        offline.env("CARGO_NET_OFFLINE", "true");
        let output = run(offline).map_err(cannot_start)?;
        if output.status.success() || self.offline || !needs_network(&output.stderr) {
            return Ok(output);
        }
        run(command()).map_err(cannot_start)
    }
}

/// Formats Rust files in the style of the Rust version that this baml needs.
pub(crate) struct Rustfmt(Cargo);

impl Rustfmt {
    pub(crate) fn find() -> Result<Self> {
        Cargo::find(RustOptions::default()).map(Self)
    }

    /// The formatted text of the file at `path`, which holds `source`. Leaves
    /// alone the files that its `mod` lines name.
    pub(crate) fn format(&self, path: &Path, source: &str) -> Result<String> {
        let mut command = match &self.0.rust {
            Rust::Rustup(rustup) => {
                let mut command = self.0.with_rustup(rustup);
                command.arg("rustfmt");
                command
            }
            Rust::Rustc(rustc) => Command::new(rustc.with_file_name("rustfmt")),
        };
        // From the file's folder, it finds the `rustfmt.toml` of the project.
        let folder = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        let mut child = command
            .args(["--edition", "2024"])
            .current_dir(folder.unwrap_or(Path::new(".")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("cannot run `rustfmt`")?;
        let mut stdin = child.stdin.take().expect("it is piped");
        let output = std::thread::scope(|scope| {
            // It may stop early. Its exit status and errors say why.
            scope.spawn(move || stdin.write_all(source.as_bytes()));
            child.wait_with_output()
        })
        .context("cannot run `rustfmt`")?;
        if !output.status.success() {
            let errors = String::from_utf8_lossy(&output.stderr);
            bail!(
                "{}",
                errors.trim().replace("<stdin>", &path.to_string_lossy())
            );
        }
        String::from_utf8(output.stdout).context("`rustfmt` printed text that is not UTF-8")
    }
}

fn check_version(rustc: &Path) -> Result<()> {
    let output = Command::new(rustc)
        .arg("--version")
        .output()
        .with_context(|| format!("cannot run `{}`", rustc.display()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    if text.split_whitespace().nth(1) == Some(RUST_VERSION) {
        return Ok(());
    }
    bail!(
        "this version of baml needs Rust {RUST_VERSION}, and `{BAML_RUSTC_ENV}` is `{}`, which is \
         `{}`",
        rustc.display(),
        text.trim()
    );
}

/// Whether an environment variable changes what Rust code compiles to.
fn is_rust_setting(name: &OsString) -> bool {
    let name = name.to_string_lossy();
    matches!(
        &*name,
        "RUSTFLAGS" | "RUSTC" | "RUSTUP_TOOLCHAIN" | "CARGO_INCREMENTAL" | "CARGO_TARGET_DIR"
    ) || name.starts_with("CARGO_BUILD_")
        || name.starts_with("CARGO_PROFILE_")
        || name.starts_with("CARGO_UNSTABLE_")
        || (name.starts_with("CARGO_TARGET_") && name.ends_with("_RUSTFLAGS"))
}

/// Whether a Cargo configuration file for the folder `dir` has settings that only
/// the nightly channel follows, or may have them in another file. Looks for the
/// files as Cargo does; `cargo_home` is its `CARGO_HOME`.
fn has_nightly_settings(dir: &Path, cargo_home: Option<OsString>) -> bool {
    let cargo_home = cargo_home
        .filter(|path| !path.is_empty())
        // Cargo runs in `dir`.
        .map(|path| dir.join(path))
        .or_else(|| Some(std::env::home_dir()?.join(".cargo")));
    let folders = dir.ancestors().map(|folder| folder.join(".cargo"));
    folders
        .chain(cargo_home)
        // Of two files in a folder, Cargo reads only the first.
        .filter_map(|folder| {
            let files = [folder.join("config"), folder.join("config.toml")];
            files.into_iter().find(|file| file.exists())
        })
        .any(|file| {
            read_toml(&file).map_or(true, |config| {
                config.contains_key("unstable") || config.contains_key("include")
            })
        })
}

fn needs_network(stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr);
    if stderr.contains("error[E") || stderr.contains("aborting due to") {
        return false;
    }
    [
        "offline",
        "network",
        "no matching package",
        "failed to select a version",
        "failed to get",
        "failed to load source",
    ]
    .iter()
    .any(|reason| stderr.contains(reason))
}

fn cannot_start(error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow!("`cargo` is not in PATH. `{BAML_RUSTC_ENV}` needs it")
    } else {
        anyhow::Error::new(error).context("cannot run Cargo")
    }
}

/// A command name such as `rustc` stays as it is, to be found in PATH.
fn absolute_if_path(program: PathBuf) -> Result<PathBuf> {
    if program.components().count() < 2 {
        return Ok(program);
    }
    std::path::absolute(&program).with_context(|| format!("cannot find `{}`", program.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightly_settings_are_found_where_cargo_looks() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join("project/program");
        let home = folder.path().join("home");
        let write = |path: &str, text: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let nightly = "[unstable]\nbuild-std = [\"std\"]\n";
        let found = |home: &Path| has_nightly_settings(&dir, Some(home.into()));

        write("home/config.toml", "[net]\nretry = 3\n");
        write("project/program/Cargo.toml", "");
        assert!(!found(&home));

        // Cargo does not read `config.toml` next to `config`.
        write("project/.cargo/config.toml", nightly);
        assert!(found(&home));
        write("project/.cargo/config", "");
        assert!(!found(&home));
        write("project/.cargo/config", nightly);
        assert!(found(&home));
        write("project/.cargo/config", "not TOML");
        assert!(found(&home));
        std::fs::remove_dir_all(folder.path().join("project/.cargo")).unwrap();

        // A relative `CARGO_HOME` starts at the folder that Cargo runs in.
        write("home/config.toml", nightly);
        assert!(found(&home));
        assert!(found(Path::new("../../home")));
        assert!(!found(Path::new("home")));
    }

    #[test]
    fn offline_never_installs_a_target() {
        let rustup = native_link::find_executable_in_path("rustup").expect("rustup is in PATH");
        let cargo = Cargo {
            rust: Rust::Rustup(rustup),
            offline: true,
        };
        let error = cargo.add_target("no-such-target").unwrap_err().to_string();
        assert!(
            error.contains("rustup target add no-such-target"),
            "{error}"
        );
    }
}
