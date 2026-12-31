//! Packages with Rust that are not a part of the project.
//!
//! Their `Cargo.toml` cannot be used as it is, because `workspace = true` in it
//! means the author's workspace, and baml never changes their folder. So each
//! one gets a folder in the project, with a `Cargo.toml` that works there and
//! links to all other files:
//!
//! ```text
//! .baml/rust/outside/auth_7f3a91c2e05b64d8/
//!   Cargo.toml
//!   baml_src/        link
//!   build.rs         link
//! ```
//!
//! The project's `Cargo.lock` has the versions of the libraries that they use.
//! For that, `.baml/rust/versions/` has an empty crate per package that names
//! the same libraries. It is a member of the user's Cargo workspace. The real
//! one is not, because `cargo fmt` would change the author's files.

use std::{
    cell::OnceCell,
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use baml_db::{
    canonicalize_lossy, home_of_folder, outside_suffix_of_folder,
    project_resolution::BAML_TOML,
    workspace::{NativeFiles, Packages, locate, package_folders, read_package},
};
use baml_rust_workspace::package::{VERSIONS_CRATE, suffixed, types_crate_name};

use super::{
    CARGO_LOCK, CARGO_TOML, DO_NOT_EDIT, RustDirs, files::PackageManifest, libraries::USED_FEATURE,
    read_toml, real_path, relative, resolve_inside, sdk::resolve_rust_sdk, slashes, write_inside,
};

/// The project that a command is about.
pub(crate) struct Home {
    /// The top of the workspace, or the folder of the only package.
    pub(crate) dir: PathBuf,
    outside: OnceCell<Vec<OutsidePackage>>,
}

impl Home {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            outside: OnceCell::new(),
        }
    }

    /// The packages with Rust that any package of this project uses, and that
    /// are not a part of it. Always all of them, so that the `Cargo.lock` does
    /// not depend on which package is built.
    pub(super) fn outside(&self) -> &[OutsidePackage] {
        self.outside.get_or_init(|| {
            let files = NativeFiles;
            let mut packages = Packages::new(&files);
            if locate(&files, &self.dir).workspace.as_ref() == Some(&self.dir) {
                for folder in package_folders(&files, &self.dir) {
                    packages.load(&folder);
                }
            } else {
                packages.load(&self.dir);
            }
            let mut outside: Vec<OutsidePackage> = packages
                .iter()
                .filter_map(|package| {
                    OutsidePackage::read(&self.dir, &package.root, &package.name).ok()?
                })
                .collect();
            outside.sort_by_key(OutsidePackage::folder_name);
            outside.dedup_by_key(|package| package.folder_name());
            outside
        })
    }
}

/// A package with Rust that is not a part of the project.
pub(super) struct OutsidePackage {
    name: String,
    dir: PathBuf,
    /// The top of its author's workspace, or `dir`.
    home: PathBuf,
    suffix: String,
    manifest: PackageManifest,
}

/// What a `path` in the `Cargo.toml` of an outside package leads to.
enum Target {
    /// The types or the Rust of a BAML package.
    Baml {
        /// The folder of the package.
        package: PathBuf,
        /// The crate that stands for it in the project.
        path: PathBuf,
        name: String,
    },
    /// A crate that has nothing to do with BAML.
    Other(PathBuf),
}

impl OutsidePackage {
    /// `None` if the package in `dir` is a part of the project at `home`, or has
    /// no `Cargo.toml`.
    pub(super) fn read(home: &Path, dir: &Path, name: &str) -> Result<Option<Self>> {
        let Some(suffix) = outside_suffix_of_folder(home, dir) else {
            return Ok(None);
        };
        Ok(PackageManifest::read(dir)?.map(|manifest| Self {
            name: name.to_owned(),
            dir: real_path(dir),
            home: real_path(&home_of_folder(dir)),
            suffix,
            manifest,
        }))
    }

    /// Such as `auth_7f3a91c2e05b64d8`.
    fn folder_name(&self) -> String {
        suffixed(&self.name, Some(&self.suffix))
    }

    /// The name of its crate in the project.
    pub(super) fn crate_name(&self) -> String {
        suffixed(&self.manifest.name, Some(&self.suffix))
    }

    /// The name of the crate with its types.
    pub(super) fn types_crate(&self) -> String {
        suffixed(&types_crate_name(&self.name), Some(&self.suffix))
    }

    /// Where its crate is in the project at `home`.
    pub(super) fn folder(&self, home: &Path) -> PathBuf {
        RustDirs::of(home).outside().join(self.folder_name())
    }

    /// Writes its folder in the project at `home`.
    pub(super) fn write(&self, home: &Path) -> Result<()> {
        let folder = own_crate(home, &self.folder(home))?;
        let manifest = format!(
            "# {DO_NOT_EDIT}\n{}",
            toml::to_string(&self.cargo_toml(home)?)?
        );
        write_inside(home, &folder.join(CARGO_TOML), &manifest)?;
        self.link_files(&folder)
            .with_context(|| format!("cannot link the files of `{}`", self.name))
    }

    /// Makes `folder` have a link to everything next to the `Cargo.toml` of the
    /// package.
    fn link_files(&self, folder: &Path) -> Result<()> {
        let is_linked = |name: &std::ffi::OsStr| {
            let others = [
                CARGO_TOML,
                CARGO_LOCK,
                ".baml",
                ".cargo",
                ".git",
                "rust-toolchain.toml",
                "target",
            ];
            !others.iter().any(|other| name == *other)
        };
        for old in fs::read_dir(folder)? {
            let old = old?;
            let is_there = self.dir.join(old.file_name()).exists() && is_linked(&old.file_name());
            if !is_there && old.file_name() != CARGO_TOML {
                remove_link(&old.path())?;
            }
        }
        for file in fs::read_dir(&self.dir)? {
            let file = file?;
            if is_linked(&file.file_name()) {
                link(&file.path(), &folder.join(file.file_name()))?;
            }
        }
        Ok(())
    }

    /// The author's `Cargo.toml`, with everything that it takes from their
    /// workspace written out, and paths that start in its new folder.
    fn cargo_toml(&self, home: &Path) -> Result<toml::Table> {
        let mut table = self.manifest.table.clone();
        for section in [
            "workspace",
            "profile",
            "patch",
            "replace",
            "lints",
            "dev-dependencies",
            "bin",
            "test",
            "bench",
            "example",
        ] {
            table.remove(section);
        }
        let shared = self.shared()?;
        let package = section(&mut table, "package")?;
        let names: Vec<String> = package.keys().cloned().collect();
        for name in names {
            if package[&name].get("workspace") == Some(&true.into()) {
                let value = shared
                    .get("package")
                    .and_then(|shared| shared.get(&name))
                    .with_context(|| self.not_in_root(&format!("package.{name}")))?;
                package[&name] = value.clone();
            }
        }
        for name in ["readme", "license-file", "workspace", "default-run"] {
            package.remove(name);
        }
        package.insert("name".into(), self.crate_name().into());
        for kind in ["autobins", "autotests", "autobenches", "autoexamples"] {
            package.insert(kind.into(), false.into());
        }
        let lib = section(&mut table, "lib")?;
        // Its code may call itself by name.
        lib.entry("name")
            .or_insert_with(|| self.manifest.name.replace('-', "_").into());
        for kind in ["test", "doctest", "bench"] {
            lib.insert(kind.into(), false.into());
        }
        let folder = self.folder(home);
        each_dependency(&mut table, &mut |name, dependency| {
            let (mut dependency, target) = self.written_out(home, &shared, name, dependency)?;
            let path = match target {
                None => return Ok(Some(dependency)),
                Some(Target::Baml { path, name, .. }) => {
                    dependency.insert("package".into(), name.into());
                    path
                }
                Some(Target::Other(path)) => path,
            };
            let path = slashes(&relative(&folder, &path));
            dependency.insert("path".into(), path.into());
            Ok(Some(dependency))
        })?;
        // The compiler says nothing about code that the user cannot change.
        table.insert(
            "lints".into(),
            toml::toml! {
                rust.warnings = "allow"
                clippy.all = "allow"
            }
            .into(),
        );
        Ok(table)
    }

    /// An empty crate that names the libraries of this one. All are optional, so
    /// nothing compiles them. Its feature [`USED_FEATURE`] turns on those that
    /// the package uses unless someone asks for more.
    fn versions_toml(&self, home: &Path, folder: &Path) -> Result<toml::Table> {
        let shared = self.shared()?;
        let mut table = toml::Table::new();
        for name in ["dependencies", "build-dependencies", "target"] {
            if let Some(section) = self.manifest.table.get(name) {
                table.insert(name.into(), section.clone());
            }
        }
        for platform in table
            .get_mut("target")
            .and_then(toml::Value::as_table_mut)
            .into_iter()
            .flat_map(|platforms| platforms.iter_mut())
            .filter_map(|(_, platform)| platform.as_table_mut())
        {
            platform.remove("dev-dependencies");
        }
        let (mut required, mut optional) = (BTreeSet::new(), BTreeSet::new());
        each_dependency(&mut table, &mut |name, dependency| {
            let (mut dependency, target) = self.written_out(home, &shared, name, dependency)?;
            match target {
                // Other BAML packages have a crate like this of their own.
                Some(Target::Baml { .. }) => return Ok(None),
                Some(Target::Other(path)) => {
                    let path = slashes(&relative(folder, &path));
                    dependency.insert("path".into(), path.into());
                }
                None => {}
            }
            let was_optional = dependency.insert("optional".into(), true.into());
            let names = if was_optional == Some(true.into()) {
                &mut optional
            } else {
                &mut required
            };
            names.insert(name.to_owned());
            Ok(Some(dependency))
        })?;
        let name = format!("{VERSIONS_CRATE}_{}", self.folder_name());
        let mut manifest = empty_crate(&name);
        let features = self.manifest.table.get("features");
        let used = used_by_default(
            features.and_then(toml::Value::as_table),
            &required,
            &optional,
        );
        let features = toml::Table::from_iter([(USED_FEATURE.to_owned(), used.into())]);
        manifest.insert("features".into(), features.into());
        manifest.extend(table);
        Ok(manifest)
    }

    /// The folders of the BAML packages that its Rust uses.
    pub(super) fn uses(&self, home: &Path) -> Result<Vec<PathBuf>> {
        let shared = self.shared()?;
        let mut uses = Vec::new();
        each_dependency(&mut self.manifest.table.clone(), &mut |name, dependency| {
            let (_, target) = self.written_out(home, &shared, name, dependency)?;
            if let Some(Target::Baml { package, .. }) = target {
                uses.push(package);
            }
            Ok(None)
        })?;
        Ok(uses)
    }

    /// `[workspace]` in the root `Cargo.toml` of the author.
    fn shared(&self) -> Result<toml::Table> {
        let root = self.home.join(CARGO_TOML);
        if !root.is_file() {
            return Ok(toml::Table::new());
        }
        let mut root = read_toml(&root)?;
        Ok(match root.remove("workspace") {
            Some(toml::Value::Table(workspace)) => workspace,
            _ => toml::Table::new(),
        })
    }

    /// A dependency without `workspace = true`, and where its `path` leads.
    fn written_out(
        &self,
        home: &Path,
        shared: &toml::Table,
        name: &str,
        dependency: &toml::Value,
    ) -> Result<(toml::Table, Option<Target>)> {
        let mut own = as_table(dependency);
        let (mut full, start) = if own.remove("workspace") == Some(true.into()) {
            let root = shared
                .get("dependencies")
                .and_then(|shared| shared.get(name))
                .with_context(|| self.not_in_root(&format!("dependencies.{name}")))?;
            let mut root = as_table(root);
            let features: Vec<toml::Value> = [&root, &own]
                .into_iter()
                .filter_map(|from| from.get("features")?.as_array())
                .flatten()
                .cloned()
                .collect();
            root.extend(own);
            if !features.is_empty() {
                root.insert("features".into(), features.into());
            }
            (root, &self.home)
        } else {
            (own, &self.dir)
        };
        let Some(path) = full.remove("path") else {
            return Ok((full, None));
        };
        let path = path.as_str().context("`path` is not a string")?;
        let path = real_path(&start.join(path));
        Ok((full, Some(self.target(home, path)?)))
    }

    fn target(&self, home: &Path, path: PathBuf) -> Result<Target> {
        if path.parent() == Some(&RustDirs::of(&self.home).generated()) {
            let files = NativeFiles;
            let own = (self.dir.clone(), self.name.clone());
            let mut packages = Packages::new(&files);
            let uses: Vec<PathBuf> = packages
                .load(&self.dir)
                .dependencies
                .iter()
                .filter_map(|dependency| dependency.root.clone().ok())
                .collect();
            let uses = uses.into_iter().map(|dir| {
                let name = read_package(&files, &dir).name;
                (dir, name)
            });
            let file_name = path.file_name().unwrap_or_default();
            let found = std::iter::once(own)
                .chain(uses)
                .find(|(_, name)| file_name == &*types_crate_name(name));
            let Some((dir, name)) = found else {
                bail!(
                    "`{}` in {} uses the crate {}, which is of no package in its `{BAML_TOML}`",
                    self.name,
                    self.dir.display(),
                    path.display()
                );
            };
            let suffix = outside_suffix_of_folder(home, &dir);
            let krate = suffixed(&types_crate_name(&name), suffix.as_deref());
            return Ok(Target::Baml {
                package: real_path(&dir),
                path: RustDirs::of(home).generated().join(&krate),
                name: krate,
            });
        }
        if path.join(BAML_TOML).is_file() {
            let name = read_package(&NativeFiles, &path).name;
            if let Some(other) = Self::read(home, &path, &name)? {
                return Ok(Target::Baml {
                    package: path,
                    path: other.folder(home),
                    name: other.crate_name(),
                });
            }
        }
        Ok(Target::Other(path))
    }

    fn not_in_root(&self, what: &str) -> String {
        format!(
            "`{}` in {} takes `{what}` from its workspace, and {} does not have it. Its author \
             has to fix that",
            self.name,
            self.dir.display(),
            self.home.join(CARGO_TOML).display()
        )
    }
}

/// What turns on the libraries of a package with these `features`, when all of
/// them are optional: those in `required`, and what its default features need.
fn used_by_default(
    features: Option<&toml::Table>,
    required: &BTreeSet<String>,
    optional: &BTreeSet<String>,
) -> Vec<String> {
    // A name can be optional in one section and required in another, such as
    // `[build-dependencies]`. A feature would turn on both.
    let mut used: BTreeSet<String> = required.difference(optional).cloned().collect();
    let mut seen = BTreeSet::new();
    let mut next = vec!["default"];
    while let Some(name) = next.pop() {
        if !seen.insert(name) {
            continue;
        }
        if let Some(needs) = features.and_then(|features| features.get(name)?.as_array()) {
            next.extend(needs.iter().filter_map(toml::Value::as_str));
            continue;
        }
        // `library`, `dep:library`, `library/feature` or `library?/feature`.
        let name = name.strip_prefix("dep:").unwrap_or(name);
        let library = name.split('/').next().unwrap_or(name);
        let library = library.strip_suffix('?').unwrap_or(library);
        // Other BAML packages are not among them.
        if required.contains(library) || optional.contains(library) {
            used.insert(name.to_owned());
        }
    }
    used.into_iter().collect()
}

/// Writes the crates that put the libraries of all outside packages into a
/// `Cargo.lock`, and deletes the folders of packages that are no longer used.
/// With `is_root`, they are a Cargo workspace of their own.
pub(super) fn write_versions(home: &Home, is_root: bool) -> Result<()> {
    let packages = home.outside();
    let versions = RustDirs::of(&home.dir).versions();
    let names: Vec<String> = packages.iter().map(OutsidePackage::folder_name).collect();
    if !packages.is_empty() {
        let mut dependencies = toml::Table::new();
        let mut runtime = toml::Table::new();
        runtime.insert("path".into(), slashes(&resolve_rust_sdk()?).into());
        runtime.insert("features".into(), vec!["tokio"].into());
        runtime.insert("optional".into(), true.into());
        dependencies.insert("baml_native_rt".into(), runtime.into());
        let mut crates = Vec::new();
        for (package, name) in packages.iter().zip(&names) {
            let folder = versions.join(name);
            crates.push((package.versions_toml(&home.dir, &folder)?, folder));
            let source = toml::Table::from_iter([("path".to_owned(), name.clone().into())]);
            dependencies.insert(format!("{VERSIONS_CRATE}_{name}"), source.into());
        }
        let mut manifest = empty_crate(VERSIONS_CRATE);
        manifest.insert("dependencies".into(), dependencies.into());
        if is_root {
            manifest.insert("workspace".into(), toml::Table::new().into());
        }
        // The folder is baml's from its first file on, also if the build
        // stops before the others are written.
        own_versions(&home.dir, &versions)?;
        write_crate(&home.dir, &versions, &manifest)?;
        for (manifest, folder) in crates {
            own_crate(&home.dir, &folder)?;
            write_crate(&home.dir, &folder, &manifest)?;
        }
    }
    for folder in [versions, RustDirs::of(&home.dir).outside()] {
        if !folder.is_dir() {
            continue;
        }
        let folder = own_folder(&home.dir, &folder)?;
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let is_used = names.iter().any(|name| entry.file_name() == **name);
            // Does not follow the links in there.
            if !is_used && entry.file_type()?.is_dir() && is_written_by_baml(&entry.path()) {
                fs::remove_dir_all(entry.path())
                    .with_context(|| format!("cannot delete {}", entry.path().display()))?;
            }
        }
    }
    Ok(())
}

/// `folder`, where baml writes and deletes files. An error if it may be something
/// else: if a link leads there, or if it has files that are not from baml.
fn own_folder(home: &Path, folder: &Path) -> Result<PathBuf> {
    let resolved = resolve_inside(home, folder)?;
    let rust = RustDirs::of(home).rust();
    let is_linked = folder
        .ancestors()
        .take_while(|part| part.starts_with(&rust) && *part != rust)
        .any(|part| {
            canonicalize_lossy(part)
                != canonicalize_lossy(&rust).join(part.strip_prefix(&rust).unwrap_or(part))
        });
    if is_linked {
        bail!(
            "baml writes and deletes files in {}, but a link leads from there to {}. Replace the \
             link with a folder of its own",
            folder.display(),
            resolved.display()
        );
    }
    if folder.join(CARGO_TOML).is_file() && !is_written_by_baml(folder) {
        bail!(
            "baml has to write to {}, but the `{CARGO_TOML}` there is not from baml. Move that \
             folder somewhere else",
            folder.display()
        );
    }
    Ok(resolved)
}

/// [`own_folder`] for the folder of a crate that baml writes: it is new, empty
/// or from baml.
fn own_crate(home: &Path, folder: &Path) -> Result<PathBuf> {
    let resolved = own_folder(home, folder)?;
    let is_empty = fs::read_dir(folder).map_or(true, |mut entries| entries.next().is_none());
    if !is_empty && !is_written_by_baml(folder) {
        bail!(
            "baml has to write to {}, but it has files that are not from baml. Move them \
             somewhere else",
            folder.display()
        );
    }
    Ok(resolved)
}

/// [`own_crate`] for `.baml/rust/versions`, which is also baml's if it has
/// only crates and lockfiles from baml: a build may have stopped before it
/// wrote the rest.
fn own_versions(home: &Path, folder: &Path) -> Result<PathBuf> {
    let only_from_baml = fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().all(|entry| {
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            let is_lockfile = kind.is_file()
                && [CARGO_LOCK, "copied.lock"]
                    .iter()
                    .any(|name| entry.file_name() == **name);
            is_lockfile || (kind.is_dir() && is_written_by_baml(&entry.path()))
        })
    });
    if only_from_baml {
        return own_folder(home, folder);
    }
    own_crate(home, folder)
}

fn is_written_by_baml(folder: &Path) -> bool {
    fs::read_to_string(folder.join(CARGO_TOML))
        .is_ok_and(|text| text.starts_with(&format!("# {DO_NOT_EDIT}")))
}

fn write_crate(home: &Path, folder: &Path, manifest: &toml::Table) -> Result<()> {
    let manifest = format!("# {DO_NOT_EDIT}\n{}", toml::to_string(manifest)?);
    write_inside(home, &folder.join(CARGO_TOML), &manifest)?;
    write_inside(
        home,
        &folder.join("lib.rs"),
        &format!("// {DO_NOT_EDIT}\n// Only there for the libraries in its `Cargo.toml`.\n"),
    )
}

fn empty_crate(name: &str) -> toml::Table {
    toml::toml! {
        [package]
        name = name
        version = "0.0.0"
        edition = "2024"
        publish = false

        [lib]
        path = "lib.rs"
        test = false
        doctest = false

        [lints]
    }
}

pub(super) fn section<'t>(table: &'t mut toml::Table, name: &str) -> Result<&'t mut toml::Table> {
    table
        .entry(name)
        .or_insert_with(|| toml::Table::new().into())
        .as_table_mut()
        .with_context(|| format!("`{name}` is not a table"))
}

/// A dependency may be only a version.
fn as_table(dependency: &toml::Value) -> toml::Table {
    match dependency {
        toml::Value::Table(table) => table.clone(),
        version => toml::Table::from_iter([("version".to_owned(), version.clone())]),
    }
}

/// Replaces every dependency in a `Cargo.toml`, or removes it.
fn each_dependency(
    manifest: &mut toml::Table,
    change: &mut dyn FnMut(&str, &toml::Value) -> Result<Option<toml::Table>>,
) -> Result<()> {
    for name in ["dependencies", "build-dependencies"] {
        let Some(toml::Value::Table(section)) = manifest.get_mut(name) else {
            continue;
        };
        for (name, dependency) in std::mem::take(section) {
            if let Some(changed) = change(&name, &dependency)? {
                section.insert(name, changed.into());
            }
        }
    }
    if let Some(toml::Value::Table(platforms)) = manifest.get_mut("target") {
        for (_, platform) in platforms.iter_mut() {
            if let toml::Value::Table(platform) = platform {
                platform.remove("dev-dependencies");
                each_dependency(platform, change)?;
            }
        }
    }
    Ok(())
}

// ── Links ────────────────────────────────────────────────────────────────────

/// Makes `link` lead to `target`.
fn link(target: &Path, link: &Path) -> Result<()> {
    if fs::symlink_metadata(link).is_ok() {
        if canonicalize_lossy(link) == canonicalize_lossy(target) {
            return Ok(());
        }
        #[cfg(windows)]
        if target.is_file() && fs::read(link).ok() == fs::read(target).ok() {
            return Ok(());
        }
        remove_link(link)?;
    }
    make_link(target, link).with_context(|| format!("cannot create {}", link.display()))
}

#[cfg(not(windows))]
fn make_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Windows allows links only to some users. Everyone can create a junction,
/// which is a link to a folder. Files are copied.
#[cfg(windows)]
fn make_link(target: &Path, link: &Path) -> std::io::Result<()> {
    if target.is_file() {
        return fs::copy(target, link).map(|_| ());
    }
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return Ok(());
    }
    junction::create(target, link)
}

/// Deletes a link, and never what it leads to.
fn remove_link(path: &Path) -> Result<()> {
    let is_folder = fs::symlink_metadata(path)?.is_dir();
    let removed = if is_folder {
        fs::remove_dir_all(path)
    } else {
        // A link to a folder is a folder for Windows.
        fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error))
    };
    removed.with_context(|| format!("cannot delete {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_features_turn_on_optional_libraries() {
        let features = toml::toml! {
            default = ["fast", "tool"]
            fast = ["dep:simd", "json/arbitrary", "weak?/more", "default", "other_package/x"]
            extra = ["dep:unused"]
        };
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        // `both` is also optional in another section.
        let required = names(&["json", "both"]);
        let optional = names(&["simd", "tool", "weak", "unused", "both"]);
        assert_eq!(
            used_by_default(Some(&features), &required, &optional),
            ["json", "json/arbitrary", "simd", "tool", "weak?/more"]
        );
        assert_eq!(used_by_default(None, &required, &optional), ["json"]);
    }

    #[test]
    fn links_lead_to_folders_with_any_name() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("R&D %PATH% ^1");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("file"), "text").unwrap();
        let made = temp.path().join("a&b");
        link(&target, &made).unwrap();
        assert_eq!(fs::read_to_string(made.join("file")).unwrap(), "text");
        link(&target, &made).unwrap();
        remove_link(&made).unwrap();
        assert!(!made.exists());

        // What Windows uses for people who may not create other links.
        #[cfg(windows)]
        {
            junction::create(&target, &made).unwrap();
            assert_eq!(fs::read_to_string(made.join("file")).unwrap(), "text");
            remove_link(&made).unwrap();
            assert!(!made.exists());
        }
        assert!(target.join("file").is_file());
    }

    #[test]
    fn only_folders_from_baml_are_written_to() {
        let temp = tempfile::tempdir().unwrap();
        let home = real_path(temp.path());
        let folder = RustDirs::of(&home).outside().join("auth");
        own_crate(&home, &folder).unwrap();
        fs::create_dir_all(&folder).unwrap();
        own_crate(&home, &folder).unwrap();
        // The lockfiles of baml count only in `versions`.
        fs::write(folder.join("copied.lock"), "mine").unwrap();
        let error = own_crate(&home, &folder).unwrap_err().to_string();
        assert!(error.contains("files that are not from baml"), "{error}");
        fs::remove_file(folder.join("copied.lock")).unwrap();
        fs::write(folder.join("notes.txt"), "mine").unwrap();
        let error = own_crate(&home, &folder).unwrap_err().to_string();
        assert!(error.contains("files that are not from baml"), "{error}");
        fs::write(folder.join(CARGO_TOML), format!("# {DO_NOT_EDIT}\n")).unwrap();
        own_folder(&home, &folder).unwrap();
        fs::write(folder.join(CARGO_TOML), "[package]\n").unwrap();
        let error = own_folder(&home, &folder).unwrap_err().to_string();
        assert!(error.contains("not from baml"), "{error}");

        // What a build that stopped leaves in `versions`.
        let versions = RustDirs::of(&home).versions();
        let inner = versions.join("auth");
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join(CARGO_TOML), format!("# {DO_NOT_EDIT}\n")).unwrap();
        fs::write(versions.join(CARGO_LOCK), "").unwrap();
        own_versions(&home, &versions).unwrap();
        let error = own_crate(&home, &versions).unwrap_err().to_string();
        assert!(error.contains("files that are not from baml"), "{error}");
        fs::create_dir(versions.join("copied.lock")).unwrap();
        let error = own_versions(&home, &versions).unwrap_err().to_string();
        assert!(error.contains("files that are not from baml"), "{error}");
        fs::remove_dir_all(&versions).unwrap();

        // A link to another folder in the project.
        fs::remove_dir_all(RustDirs::of(&home).outside()).unwrap();
        fs::create_dir_all(home.join("crates/auth")).unwrap();
        make_link(&home.join("crates"), &RustDirs::of(&home).outside()).unwrap();
        for path in [&folder, &RustDirs::of(&home).outside()] {
            let error = own_folder(&home, path).unwrap_err().to_string();
            assert!(error.contains("a link leads"), "{error}");
        }
    }
}
