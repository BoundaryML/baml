mod build;
mod cargo;
mod files;
mod libraries;
mod output;
mod outside;
mod package;
mod project;
mod sdk;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use baml_db::{canonicalize_lossy, relative};
use baml_rust_workspace::{slashes, write_file_if_changed_atomic};
pub(crate) use build::{build, check};
pub(crate) use cargo::Rustfmt;
pub(crate) use outside::Home;
pub(crate) use project::{RustPackage, Written, home_of, sync, sync_all};

pub(crate) const RUST_VERSION: &str = "1.100.1";

#[derive(Debug, Clone)]
pub(crate) struct RustDirs {
    home: PathBuf,
}

impl RustDirs {
    const GENERATED: &str = ".baml/rust/generated";
    const OUTSIDE: &str = ".baml/rust/outside";

    pub(crate) fn of(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    pub(crate) fn baml(&self) -> PathBuf {
        self.home.join(".baml")
    }

    pub(crate) fn rust(&self) -> PathBuf {
        self.baml().join("rust")
    }

    pub(crate) fn generated(&self) -> PathBuf {
        self.home.join(Self::GENERATED)
    }

    pub(crate) fn generated_from_home(name: &str) -> String {
        format!("{}/{name}", Self::GENERATED)
    }

    pub(crate) fn outside(&self) -> PathBuf {
        self.home.join(Self::OUTSIDE)
    }

    pub(crate) fn names_outside(text: &str, name: &str) -> bool {
        text.contains(&format!("{}/{name}/", Self::OUTSIDE))
    }

    pub(crate) fn versions(&self) -> PathBuf {
        self.rust().join("versions")
    }

    pub(crate) fn program(&self, id: &str) -> PathBuf {
        self.rust().join("program").join(id)
    }

    pub(crate) fn target(&self) -> PathBuf {
        self.rust().join("target")
    }
}
const CARGO_TOML: &str = "Cargo.toml";
const CARGO_LOCK: &str = "Cargo.lock";
const LIB_RS: &str = "lib.rs";

const DO_NOT_EDIT: &str = "Written by baml. Your changes would be lost.";

#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub struct RustOptions {
    #[arg(long, help_heading = "Rust options")]
    pub strict: bool,

    #[arg(long, help_heading = "Rust options")]
    pub locked: bool,

    #[arg(long, help_heading = "Rust options")]
    pub offline: bool,
}

impl RustOptions {
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            strict: self.strict || other.strict,
            locked: self.locked || other.locked,
            offline: self.offline || other.offline,
        }
    }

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

fn write(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().expect("a file is in a folder");
    std::fs::create_dir_all(folder)
        .with_context(|| format!("cannot create the folder {}", folder.display()))?;
    write_file_if_changed_atomic(path, text)
        .with_context(|| format!("cannot write {}", path.display()))
}

fn write_inside(home: &Path, path: &Path, text: &str) -> Result<()> {
    write(&resolve_inside(home, path)?, text)
}

fn resolve_inside(home: &Path, path: &Path) -> Result<PathBuf> {
    let target = canonicalize_lossy(path);
    let inside = target.strip_prefix(canonicalize_lossy(home));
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
