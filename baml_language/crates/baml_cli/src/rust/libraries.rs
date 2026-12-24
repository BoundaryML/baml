//! The crates whose libraries end up in the programs of a project.
//!
//! Cargo picks the features of a library from the crates that one command
//! builds. So two programs with other packages would compile the same library
//! twice, with other features. Here every program has an empty crate next to it
//! that depends on the crates of all packages, and Cargo gives each library the
//! features that this whole workspace asks for. See [`Cargo::share_features`].
//!
//! Cargo only reads the `Cargo.toml` files for that, so it does not matter
//! whether the Rust of the other packages compiles. But the features that they
//! ask for have to work on the platform of the program.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use baml_rust_workspace::package::VERSIONS_CRATE;

use super::{RustDirs, cargo::Cargo, real_path, relative, slashes};

/// The feature of a crate in `.baml/rust/versions/` that turns on the libraries
/// which its package always uses.
pub(super) const USED_FEATURE: &str = "baml_used";

/// The crate that all Rust of baml packages is compiled with.
const RUNTIME: &str = "baml_native_rt";

/// The crates of a Cargo workspace whose libraries end up in programs.
pub(super) struct Members {
    /// Those that the users wrote for their packages.
    own: Vec<Member>,
    /// Those that stand for packages outside the project.
    outside: Vec<Member>,
}

struct Member {
    name: String,
    dir: PathBuf,
    features: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
}

#[derive(serde::Deserialize)]
struct MetadataPackage {
    name: String,
    manifest_path: PathBuf,
    features: BTreeMap<String, Vec<String>>,
    dependencies: Vec<MetadataDependency>,
}

#[derive(serde::Deserialize)]
struct MetadataDependency {
    path: Option<PathBuf>,
}

impl Members {
    /// Those of the Cargo workspace in `dir`, in the project at `home`.
    pub(super) fn read(cargo: &Cargo, dir: &Path, home: &Path) -> Result<Self> {
        let command = || {
            let mut command = cargo.command(dir);
            command.args(["metadata", "--no-deps", "--format-version", "1"]);
            command
        };
        let output = cargo.run(command, |mut command| command.output())?;
        if !output.status.success() {
            bail!(
                "cannot read the Rust crates of {}\n\n{}",
                dir.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let metadata: Metadata =
            serde_json::from_slice(&output.stdout).context("cannot read `cargo metadata`")?;
        let dirs = RustDirs::of(home);
        let (from_baml, generated) = (real_path(&dirs.rust()), real_path(&dirs.generated()));
        let mut members = Self {
            own: Vec::new(),
            outside: Vec::new(),
        };
        for package in metadata.packages {
            let uses_types = package.dependencies.iter().any(|dependency| {
                let path = dependency.path.as_deref().map(real_path);
                path.is_some_and(|path| path.starts_with(&generated))
            });
            let is_from_baml = real_path(&package.manifest_path).starts_with(&from_baml);
            let members = match is_from_baml {
                true if package.name.starts_with(VERSIONS_CRATE) => &mut members.outside,
                false if uses_types => &mut members.own,
                _ => continue,
            };
            members.push(Member {
                name: package.name,
                dir: package.manifest_path.parent().unwrap_or(dir).to_path_buf(),
                features: package.features.into_keys().collect(),
            });
        }
        Ok(members)
    }

    /// The names of the crates that the users wrote.
    pub(super) fn own(&self) -> impl Iterator<Item = &str> {
        self.own.iter().map(|member| &*member.name)
    }

    /// The `[dependencies]` on all of them, for a crate in `folder`.
    pub(super) fn dependencies(&self, folder: &Path) -> toml::Table {
        let mut dependencies = toml::Table::new();
        for member in self.own.iter().chain(&self.outside) {
            let mut dependency = toml::Table::new();
            let path = slashes(&relative(folder, &member.dir));
            dependency.insert("path".into(), path.into());
            if member.name.starts_with(VERSIONS_CRATE) {
                // Their libraries are optional, so that nothing compiles them.
                let features: Vec<&str> = [USED_FEATURE, RUNTIME]
                    .into_iter()
                    .filter(|feature| member.features.iter().any(|name| name == feature))
                    .collect();
                dependency.insert("features".into(), features.into());
            }
            dependencies.insert(member.name.clone(), dependency.into());
        }
        dependencies
    }
}
