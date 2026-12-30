//! BAML packages with functions written in Rust.
//!
//! The *home* of a package is the top of its workspace, or the package itself
//! if it is in none. It has the Cargo workspace:
//!
//! ```text
//! Cargo.toml                      created once
//! rust-toolchain.toml             created once
//! packages/auth/Cargo.toml        created once
//! packages/auth/baml_src/lib.rs   created once
//! .baml/rust/generated/           baml_auth and connectors_auth, always up to date
//! .baml/rust/outside/             packages that are not a part of the project
//! .baml/rust/versions/            the libraries of those, for the `Cargo.lock`
//! .baml/rust/program/             what is compiled for one program
//! .baml/rust/target/              what Cargo compiled for baml
//! ```
//!
//! `baml check --rust` and the native builds share `.baml/rust/target/`, with
//! the same settings, so a `build.rs` runs once for both. `cargo` and editors
//! that you run yourself keep using `target/`.

mod build;
mod cargo;
mod files;
mod libraries;
mod output;
mod outside;
mod package;
mod project;
mod sdk;

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::{Context as _, Result, bail};
use baml_db::{canonicalize_lossy, relative};
use baml_rust_workspace::{slashes, write_file_if_changed_atomic};
pub(crate) use build::{build, check};
pub(crate) use cargo::Rustfmt;
pub(crate) use outside::Home;
pub(crate) use project::{RustPackage, Written, home_of, sync, sync_all};

/// The Rust that baml's prebuilt runtime was compiled with. Code from another
/// version may not link with it.
pub(crate) const RUST_VERSION: &str = "1.100.1";

/// Where baml keeps what it writes about the Rust of the project at a home.
/// The only place that knows these folders.
#[derive(Debug, Clone)]
pub(crate) struct RustDirs {
    home: PathBuf,
}

impl RustDirs {
    /// From the home, as Cargo files there write it.
    const GENERATED: &str = ".baml/rust/generated";
    /// From the home.
    const OUTSIDE: &str = ".baml/rust/outside";

    pub(crate) fn of(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    /// Everything that baml writes into the project.
    pub(crate) fn baml(&self) -> PathBuf {
        self.home.join(".baml")
    }

    /// Everything that baml writes about Rust.
    pub(crate) fn rust(&self) -> PathBuf {
        self.baml().join("rust")
    }

    /// The crates generated for the packages, `baml_auth` and `connectors_auth`.
    pub(crate) fn generated(&self) -> PathBuf {
        self.home.join(Self::GENERATED)
    }

    /// The path to the generated crate `name`, as a `Cargo.toml` in the home
    /// writes it.
    pub(crate) fn generated_from_home(name: &str) -> String {
        format!("{}/{name}", Self::GENERATED)
    }

    /// The packages that are not a part of the project.
    pub(crate) fn outside(&self) -> PathBuf {
        self.home.join(Self::OUTSIDE)
    }

    /// Whether `text`, with `/` between folders, names the folder `name` in
    /// [`Self::outside`].
    pub(crate) fn names_outside(text: &str, name: &str) -> bool {
        text.contains(&format!("{}/{name}/", Self::OUTSIDE))
    }

    /// The libraries of the outside packages, for the `Cargo.lock`.
    pub(crate) fn versions(&self) -> PathBuf {
        self.rust().join("versions")
    }

    /// What is compiled for the program `id`.
    pub(crate) fn program(&self, id: &str) -> PathBuf {
        self.rust().join("program").join(id)
    }

    /// What Cargo compiled, for every command of baml.
    pub(crate) fn target(&self) -> PathBuf {
        self.rust().join("target")
    }
}
const CARGO_TOML: &str = "Cargo.toml";
const CARGO_LOCK: &str = "Cargo.lock";
const LIB_RS: &str = "lib.rs";

/// How every `Cargo.toml` that baml keeps up to date starts, after the `# `.
const DO_NOT_EDIT: &str = "Written by baml. Your changes would be lost.";

/// How to treat the Rust code of a project.
#[derive(clap::Args, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RustOptions {
    /// Fail if a Rust function is still a `baml_todo!`.
    #[arg(long, help_heading = "Rust options")]
    pub strict: bool,

    /// Fail if `Cargo.lock` would have to change.
    #[arg(long, help_heading = "Rust options")]
    pub locked: bool,

    /// Compile without the network, with the Rust libraries that are already here.
    #[arg(long, help_heading = "Rust options")]
    pub offline: bool,

    /// Whether this is for a program that runs macros, whose own folder the user
    /// does not know.
    #[arg(skip)]
    pub for_macros: bool,
}

/// What the user asked for, for the Rust that macros need. A program is loaded in
/// many places, and each of them runs its macros.
static FOR_MACROS: OnceLock<RustOptions> = OnceLock::new();

impl RustOptions {
    pub(crate) fn for_macros() -> Self {
        Self {
            for_macros: true,
            ..FOR_MACROS.get().copied().unwrap_or_default()
        }
    }

    /// Makes [`Self::for_macros`] these. The macros of a program can be used while
    /// the Rust of the program is unfinished, so `--strict` is not for them.
    pub(crate) fn use_for_macros(self) {
        let _ = FOR_MACROS.set(Self {
            strict: false,
            ..self
        });
    }

    /// What is turned on here or in `other`.
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            strict: self.strict || other.strict,
            locked: self.locked || other.locked,
            offline: self.offline || other.offline,
            for_macros: self.for_macros || other.for_macros,
        }
    }

    /// Rejects these flags on a command that does nothing with Rust code unless
    /// it has the flag `needed`.
    pub(crate) fn require(self, needed: &str, has_needed: bool) -> Result<()> {
        let given = [
            ("--strict", self.strict),
            ("--locked", self.locked),
            ("--offline", self.offline),
        ];
        match given.iter().find(|(_, is_given)| *is_given) {
            Some((flag, _)) if !has_needed => {
                crate::usage_bail!("`{flag}` can only be used with {needed}.")
            }
            _ => Ok(()),
        }
    }
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

fn read_toml(path: &Path) -> Result<toml::Table> {
    read(path)?
        .parse()
        .with_context(|| format!("cannot read {}", path.display()))
}

/// Writes `text` unless it is already there, so that Cargo does not compile
/// the file again.
fn write(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().expect("a file is in a folder");
    std::fs::create_dir_all(folder)
        .with_context(|| format!("cannot create the folder {}", folder.display()))?;
    write_file_if_changed_atomic(path, text)
        .with_context(|| format!("cannot write {}", path.display()))
}

/// [`write`] for a file of the project at `home`. If a link leads there, the
/// link stays.
fn write_inside(home: &Path, path: &Path, text: &str) -> Result<()> {
    write(&resolve_inside(home, path)?, text)
}

/// Where `path` really is. An error if that is not in the project at `home`,
/// because baml never changes anything outside it.
fn resolve_inside(home: &Path, path: &Path) -> Result<PathBuf> {
    let target = canonicalize_lossy(path);
    let inside = target.strip_prefix(canonicalize_lossy(home));
    // A link that is left leads to something that does not exist.
    let Some(inside) = inside.ok().filter(|_| !target.is_symlink()) else {
        let target = std::fs::read_link(&target).unwrap_or(target);
        bail!(
            "baml has to write to {}, but a link leads from there to {}, outside this project. \
             Replace the link with a file or folder of its own",
            path.display(),
            target.display()
        );
    };
    Ok(home.join(inside))
}

/// `path` without links. Windows adds `\\?\` to such a path, which Cargo does
/// not accept in a `Cargo.toml`.
fn real_path(path: &Path) -> PathBuf {
    dunce::simplified(&canonicalize_lossy(path)).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baml_builds_with_the_rust_of_its_repository() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rust-toolchain.toml");
        let toolchain = read(&path).unwrap();
        assert!(toolchain.contains(&format!("\"{RUST_VERSION}\"")));
    }
}
