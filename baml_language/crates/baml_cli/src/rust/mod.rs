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
pub(crate) mod impact;
mod libraries;
mod output;
mod outside;
mod package;
mod project;
mod sdk;
pub(crate) mod symbol_hash;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use baml_db::{
    BAML_TOML, BAML_WORKSPACE_TOML,
    baml_compiler2_hir::package::{lang_roots, visible_packages},
    canonicalize_lossy,
    manifest::{self, RustProfile},
    relative,
};
use baml_rust_workspace::{slashes, write_file_if_changed_atomic};
pub(crate) use build::{build, build_program, check};
pub(crate) use cargo::Rustfmt;
pub(crate) use outside::Home;
pub(crate) use project::{RustPackage, Written, has_rust, home_of, sync, sync_all};
use serde::Serialize;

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

/// Cargo profile for compiling a project's Rust code.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RustProfileArg {
    Release,
    Dev,
}

impl From<RustProfileArg> for RustProfile {
    fn from(value: RustProfileArg) -> Self {
        match value {
            RustProfileArg::Release => Self::Release,
            RustProfileArg::Dev => Self::Dev,
        }
    }
}

/// How to treat the Rust code of a project.
#[derive(clap::Args, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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

    /// Cargo profile for compiling Rust code (`release` by default, or `dev`).
    #[arg(
        long,
        value_enum,
        value_name = "PROFILE",
        help_heading = "Rust options"
    )]
    pub rust_profile: Option<RustProfileArg>,
}

impl RustOptions {
    /// What is turned on here or in `other`.
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            strict: self.strict || other.strict,
            locked: self.locked || other.locked,
            offline: self.offline || other.offline,
            rust_profile: self.rust_profile.or(other.rust_profile),
        }
    }

    /// Rejects these flags on a command that does nothing with Rust code unless
    /// it has the flag `needed`.
    pub(crate) fn require(self, needed: &str, has_needed: bool) -> Result<()> {
        let given = [
            ("--strict", self.strict),
            ("--locked", self.locked),
            ("--offline", self.offline),
            ("--rust-profile", self.rust_profile.is_some()),
        ];
        match given.iter().find(|(_, is_given)| *is_given) {
            Some((flag, _)) if !has_needed => {
                crate::usage_bail!("`{flag}` can only be used with {needed}.")
            }
            _ => Ok(()),
        }
    }
}

/// Resolve the Cargo profile for `home`: CLI `--rust-profile` > `[rust].profile`
/// in `baml.workspace.toml` (for a workspace) or `baml.toml` (for a standalone
/// package) > `release`.
pub(crate) fn resolve_profile(home: &Home, cli: Option<RustProfileArg>) -> Result<RustProfile> {
    if let Some(profile) = cli {
        return Ok(profile.into());
    }
    let workspace_manifest = home.dir.join(BAML_WORKSPACE_TOML);
    if workspace_manifest.is_file() {
        let text = read(&workspace_manifest)?;
        let parsed = manifest::parse_workspace(&text)
            .with_context(|| format!("cannot parse {}", workspace_manifest.display()))?;
        return Ok(parsed.rust.profile.unwrap_or_default());
    }
    let pkg_manifest = home.dir.join(BAML_TOML);
    if pkg_manifest.is_file() {
        let text = read(&pkg_manifest)?;
        let parsed = manifest::parse(&text)
            .with_context(|| format!("cannot parse {}", pkg_manifest.display()))?;
        return Ok(parsed.rust.profile.unwrap_or_default());
    }
    Ok(RustProfile::default())
}

/// Arguments for internal `baml __rust-info`.
#[derive(clap::Args, Debug, Default)]
pub(crate) struct RustInfoArgs {
    /// Override the resolved Cargo profile reported in JSON output.
    #[arg(long, value_enum, value_name = "PROFILE")]
    pub rust_profile: Option<RustProfileArg>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RustInfoOutput {
    needs_rust: bool,
    rust_version: &'static str,
    rust_profile: &'static str,
    home: Option<PathBuf>,
    lockfile: Option<PathBuf>,
    target_dir: Option<PathBuf>,
}

impl crate::output::Report for RustInfoOutput {
    fn text(
        &self,
        out: &mut dyn std::io::Write,
        _style: &crate::output::Style,
    ) -> std::io::Result<()> {
        serde_json::to_writer(&mut *out, self).map_err(std::io::Error::other)?;
        writeln!(out)
    }
}

impl crate::output::Command for RustInfoArgs {
    type Output = RustInfoOutput;

    fn run(
        &self,
        cx: &crate::output::CommandContext,
    ) -> Result<crate::output::Outcome<Self::Output>> {
        let info = inspect_rust_info(cx.project_dir.as_deref(), self.rust_profile)?;
        Ok(crate::output::Outcome::ok(info))
    }
}

fn inspect_rust_info(
    project_dir: Option<&Path>,
    cli_profile: Option<RustProfileArg>,
) -> Result<RustInfoOutput> {
    use crate::project_load::{PackagesArgs, Scope, build_db_from_packages, read_packages_lenient};

    let empty = || {
        let profile: RustProfile = cli_profile.map(Into::into).unwrap_or_default();
        RustInfoOutput {
            needs_rust: false,
            rust_version: RUST_VERSION,
            rust_profile: profile.as_str(),
            home: None,
            lockfile: None,
            target_dir: None,
        }
    };
    let Ok(scope) = Scope::open_lenient(project_dir) else {
        return Ok(empty());
    };
    let Ok(selected) = scope.many(&PackagesArgs::default()) else {
        return Ok(empty());
    };
    let packages = read_packages_lenient(&selected)?;
    if packages.is_empty() {
        return Ok(empty());
    }
    let (db, roots) = build_db_from_packages(&packages)?;
    let home = home_of(&db, roots[0]);
    let profile = resolve_profile(&home, cli_profile)?;

    let lang = lang_roots(&db);
    let mut all = roots;
    let mut next = 0;
    while let Some(&root) = all.get(next) {
        next += 1;
        for dep in visible_packages(&db, root) {
            if lang.package_of(*dep).is_none() && !all.contains(dep) {
                all.push(*dep);
            }
        }
    }
    let mut needs_rust = false;
    for root in all {
        if project::has_rust(&db, root)? {
            needs_rust = true;
            break;
        }
    }
    let lockfile = home.dir.join(CARGO_LOCK);
    let lockfile = lockfile.is_file().then_some(lockfile);
    let target_dir = Some(RustDirs::of(&home.dir).target());
    Ok(RustInfoOutput {
        needs_rust,
        rust_version: RUST_VERSION,
        rust_profile: profile.as_str(),
        home: Some(home.dir),
        lockfile,
        target_dir,
    })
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

    #[test]
    fn resolve_profile_prefers_cli_over_manifest_over_release_default() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::new(tmp.path().to_path_buf());
        assert_eq!(resolve_profile(&home, None).unwrap(), RustProfile::Release);
        assert_eq!(
            resolve_profile(&home, Some(RustProfileArg::Dev)).unwrap(),
            RustProfile::Dev
        );

        std::fs::write(
            tmp.path().join(BAML_TOML),
            "[package]\nname = \"app\"\n[rust]\nprofile = \"dev\"\n",
        )
        .unwrap();
        assert_eq!(resolve_profile(&home, None).unwrap(), RustProfile::Dev);
        assert_eq!(
            resolve_profile(&home, Some(RustProfileArg::Release)).unwrap(),
            RustProfile::Release
        );

        std::fs::remove_file(tmp.path().join(BAML_TOML)).unwrap();
        std::fs::write(
            tmp.path().join(BAML_WORKSPACE_TOML),
            "[rust]\nprofile = \"dev\"\n",
        )
        .unwrap();
        assert_eq!(resolve_profile(&home, None).unwrap(), RustProfile::Dev);
        assert_eq!(
            resolve_profile(&home, Some(RustProfileArg::Release)).unwrap(),
            RustProfile::Release
        );
    }

    #[test]
    fn rust_info_detects_pure_baml_vs_rust_dependency_and_ignores_unrelated_cargo() {
        let tmp = tempfile::tempdir().unwrap();
        // Empty dir -> no project, needs_rust = false.
        let empty = inspect_rust_info(Some(tmp.path()), None).unwrap();
        assert!(!empty.needs_rust);
        assert_eq!(empty.rust_profile, "release");
        assert!(empty.home.is_none());

        // Workspace with pure app + unrelated root Cargo.toml (monorepo) + unused rust pkg.
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(ws.join("apps/pure/baml_src")).unwrap();
        std::fs::create_dir_all(ws.join("packages/native_lib/baml_src")).unwrap();
        std::fs::write(
            ws.join("baml.workspace.toml"),
            "[rust]\nprofile = \"dev\"\n[dependencies]\nnative_lib = { path = \"packages/native_lib\" }\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("Cargo.toml"),
            "[package]\nname = \"unrelated_service\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("apps/pure/baml.toml"),
            "[package]\nname = \"pure\"\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("apps/pure/baml_src/main.baml"),
            "function main() -> string { \"hi\" }\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("packages/native_lib/baml.toml"),
            "[package]\nname = \"native_lib\"\n",
        )
        .unwrap();
        std::fs::write(
            ws.join("packages/native_lib/baml_src/lib.baml"),
            "rust function double(n: int) -> int\n",
        )
        .unwrap();

        // Inspecting `apps/pure` alone: pure BAML, unrelated Cargo.toml ignored.
        let pure_only = inspect_rust_info(Some(&ws.join("apps/pure")), None).unwrap();
        assert!(!pure_only.needs_rust);
        assert_eq!(pure_only.rust_profile, "dev");

        // CLI override beats manifest.
        let overridden =
            inspect_rust_info(Some(&ws.join("apps/pure")), Some(RustProfileArg::Release)).unwrap();
        assert_eq!(overridden.rust_profile, "release");

        // Workspace root sees `packages/native_lib` -> needs_rust = true.
        let whole_ws = inspect_rust_info(Some(&ws), None).unwrap();
        assert!(whole_ws.needs_rust);
        assert_eq!(whole_ws.rust_profile, "dev");

        // Adding `native_lib = { workspace = true }` to `apps/pure` makes pure app need Rust.
        std::fs::write(
            ws.join("apps/pure/baml.toml"),
            "[package]\nname = \"pure\"\n[dependencies]\nnative_lib = { workspace = true }\n",
        )
        .unwrap();
        let pure_with_dep = inspect_rust_info(Some(&ws.join("apps/pure")), None).unwrap();
        assert!(pure_with_dep.needs_rust);
    }
}
