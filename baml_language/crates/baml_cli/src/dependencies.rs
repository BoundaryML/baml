//! The packages of a registry that a project depends on: choosing their versions, downloading
//! them, and `baml add`.
//!
//! A dependency such as `http = { package = "boundary/http_client", version = "^2.1" }` is a
//! folder by the time a compiler reads the project: the lockfile says which version it is, and
//! that version's source is unpacked under the BAML home. `baml_db` follows it there and asks
//! nothing of a registry. What it needs to be in place is put there by [`sync`], which every
//! command that loads a project runs first:
//!
//! 1. Each requirement of the project's own packages has a version in the lockfile. If one has
//!    none, versions are chosen again from the registry, keeping what the lockfile holds where
//!    it still does, and the lockfile is written. With `--locked` that is an error instead.
//! 2. Each version in the lockfile is unpacked on this machine. One that is not is downloaded,
//!    checked against the digest the lockfile names, and unpacked.
//!
//! A project whose lockfile and sources are in place costs no request. So there is no step to
//! install anything, and a build with everything downloaded works with no network.
//!
//! The registry is the one at the Boundary API URL, as for `baml cloud packages`. It is asked
//! with the login saved for that URL if there is one, and with none otherwise, which a public
//! registry needs none of.

use std::{
    borrow::Cow,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context as _, Result, bail};
use baml_db::workspace::{self, NativeFiles, Packages};
use baml_packages::{
    PackageId, Wanted,
    core::{
        Blob, PackageKey, PackageVersion, SourceLimits, SourceTree,
        history::{Deprecation, PackageHistory, Standing},
    },
    lock::Lockfile,
    resolve::{self, Histories, ResolveError, Root},
    store::Store,
};
use clap::Args;
use serde::Serialize;

use crate::{
    cloud::packages::Connection,
    output::{Command, CommandContext, Outcome, Report, Style, layout::Fields},
    reporter::Reporter,
};

/// Whether `--locked` was given: the lockfile is used as it is, and is never written.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// Called once, before any command loads a project.
pub(crate) fn init(locked: bool) {
    LOCKED.store(locked, Ordering::Relaxed);
}

/// Whether `--locked` was given. It says the same of every lockfile a command keeps: BAML's
/// own, and the `Cargo.lock` of a project's Rust.
pub(crate) fn locked() -> bool {
    LOCKED.load(Ordering::Relaxed)
}

/// The most a downloaded source may unpack to. A registry has limits of its own for what it
/// accepts; these bound what any registry can make this machine write.
const LIMITS: SourceLimits = SourceLimits {
    files: 100_000,
    file_bytes: 64 << 20,
    manifest_bytes: 1 << 20,
    unpacked_bytes: 256 << 20,
};

/// A registry, as far as using its packages goes.
pub(crate) trait Remote {
    /// The verified history of `package`, or None if the registry has none the caller may read.
    fn history(&mut self, package: &PackageKey) -> Result<Option<Arc<PackageHistory>>>;

    /// The files of the archive `archive` of `package`, checked against it.
    fn source(&mut self, package: &PackageKey, archive: &Blob) -> Result<SourceTree>;
}

impl Remote for Connection {
    fn history(&mut self, package: &PackageKey) -> Result<Option<Arc<PackageHistory>>> {
        let registry = self.reads();
        let Some(reference) = registry.reference(package)? else {
            return Ok(None);
        };
        Ok(Some(Arc::new(registry.history(package, &reference)?)))
    }

    fn source(&mut self, package: &PackageKey, archive: &Blob) -> Result<SourceTree> {
        Ok(self.reads().source(package, archive, &LIMITS)?)
    }
}

/// A registry that is connected to when it is first asked something.
struct Lazy<'a, 'r> {
    open: Open<'a, 'r>,
    opened: Option<Box<dyn Remote + 'r>>,
}

/// How a registry is connected to.
type Open<'a, 'r> = &'a mut dyn FnMut() -> Result<Box<dyn Remote + 'r>>;

impl<'r> Lazy<'_, 'r> {
    fn remote(&mut self) -> Result<&mut (dyn Remote + 'r)> {
        if self.opened.is_none() {
            self.opened = Some((self.open)()?);
        }
        Ok(self.opened.as_deref_mut().expect("it was just opened"))
    }
}

impl Histories for Lazy<'_, '_> {
    type Error = anyhow::Error;

    fn history(&mut self, package: &PackageKey) -> Result<Option<Arc<PackageHistory>>> {
        (self.remote()?.history(package))
            .with_context(|| format!("could not read `{package}` from the registry"))
    }
}

/// The project's own packages around a location: every package of its workspace, or the one
/// package that is in none.
fn members(location: &workspace::Location) -> Vec<PathBuf> {
    match (&location.workspace, &location.package) {
        (Some(top), _) => workspace::package_folders(&NativeFiles, top),
        (None, Some(root)) => vec![root.clone()],
        (None, None) => Vec::new(),
    }
}

/// The one registry of the project's packages `members`.
fn connect(members: &[PathBuf]) -> Result<Box<dyn Remote + 'static>> {
    let mut urls = Vec::new();
    for root in members {
        let url = crate::cloud::packages::registry_url(Some(root))?;
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    match urls.as_slice() {
        [url] => Ok(Box::new(Connection::open(url)?)),
        [] => bail!("there is no package here to take a registry from"),
        [one, other, ..] => bail!(
            "the packages of this workspace name different Boundary API URLs, `{one}` and \
             `{other}`, and a workspace takes its packages from one registry. Give them the same \
             `api_url` under `[boundary]`, or set `BOUNDARY_API_URL`"
        ),
    }
}

/// Whether to keep the versions a lockfile holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// Where they still do.
    Keep,
}

/// What [`sync`] found and did.
#[derive(Debug)]
pub(crate) struct Synced {
    pub lock_path: PathBuf,
    /// The lockfile as it is now.
    pub lock: Lockfile,
    /// The versions the lockfile did not hold before.
    pub added: Vec<PackageId>,
    /// The versions it held and no longer does.
    pub removed: Vec<PackageId>,
    /// The versions that were downloaded.
    pub downloaded: Vec<PackageId>,
}

/// Puts the lockfile and the sources of the project at `location` in place, with the registry
/// the project names. Asks nothing of it when they already are.
pub(crate) fn sync(location: &workspace::Location) -> Result<Option<Synced>> {
    let members = members(location);
    let Some(store) = Packages::new(&NativeFiles).store().cloned() else {
        return Ok(None);
    };
    let locked = locked();
    sync_with(&members, &store, Held::Keep, locked, &mut || {
        connect(&members)
    })
}

/// [`sync`], for the project's own packages `members`, the store `store` and the registry that
/// `open` connects to. None for a project that uses no package of a registry.
pub(crate) fn sync_with(
    members: &[PathBuf],
    store: &Store,
    held: Held,
    locked: bool,
    open: Open<'_, '_>,
) -> Result<Option<Synced>> {
    let Some(first) = members.first() else {
        return Ok(None);
    };
    let lock_path = workspace::lock_path(&NativeFiles, first);
    let mut packages = Packages::new(&NativeFiles).with_store(store.clone());
    for root in members {
        packages.load(root);
    }
    // What the project's own packages ask of the registry. A package that was unpacked from it
    // asks through the lockfile.
    let mut roots = Vec::new();
    for package in packages.iter() {
        if packages.published(&package.root).is_some() {
            continue;
        }
        let manifest = package.root.join(baml_db::BAML_TOML);
        for dependency in &package.dependencies {
            if let Some(wanted) = &dependency.wanted {
                let dependent = format!("`{}` in `{}`", dependency.key, manifest.display());
                roots.push(Root {
                    dependent,
                    wanted: wanted.clone(),
                });
            }
        }
    }
    if roots.is_empty() {
        return Ok(None);
    }
    let before = (packages.lockfile(&lock_path))
        .map_err(|why| anyhow::anyhow!("`{}` cannot be read: {why}", lock_path.display()))?
        .clone();
    let reporter = Reporter::new();
    let mut remote = Lazy { open, opened: None };
    let unmet = (roots.iter()).find(|root| before.for_project(&root.wanted).is_none());
    let lock = match (unmet, held) {
        (None, Held::Keep) => before.clone(),
        (Some(root), Held::Keep) if locked => bail!(
            "{} is `{}`, and `{}` has no version chosen for it. The lockfile is out of date, and \
             `--locked` does not change it. Run the command without `--locked`, and commit the \
             lockfile",
            root.dependent,
            root.wanted,
            lock_path.display()
        ),
        (Some(_), Held::Keep) => {
            let baml: PackageVersion = (crate::commands::release_version().parse())
                .context("this BAML's version is not one a package can ask for")?;
            let request = resolve::Request {
                roots: &roots,
                held: &before,
                baml: &baml,
            };
            let lock = resolve::resolve(&request, &mut remote).map_err(|error| match error {
                ResolveError::Histories(error) => error,
                ResolveError::Conflict(conflict) => anyhow::Error::new(*conflict)
                    .context("no versions could be chosen for this project's dependencies"),
            })?;
            write_atomic(&lock_path, &lock.render())?;
            lock
        }
    };
    let added: Vec<PackageId> = (lock.packages().map(|(id, _)| id))
        .filter(|id| before.get(id).is_none())
        .cloned()
        .collect();
    let removed: Vec<PackageId> = (before.packages().map(|(id, _)| id))
        .filter(|id| lock.get(id).is_none())
        .cloned()
        .collect();
    for id in &removed {
        reporter.status("Removing", id.to_string());
    }
    for id in &added {
        reporter.status("Adding", id.to_string());
    }
    // A lockfile kept as it is may hold packages nothing asks for any more. Those are not
    // needed, so they are not fetched.
    let reached = lock.reached_from(roots.iter().map(|root| &root.wanted));
    let mut downloaded = Vec::new();
    for (id, held) in reached.packages() {
        if store.folder(id, &held.source.sha256).is_dir() {
            continue;
        }
        reporter.status("Downloading", id.to_string());
        let source = (remote.remote()?.source(&id.package, &held.source))
            .with_context(|| format!("could not download `{id}`"))?;
        let manifest = source.manifest();
        let is_it = *manifest.organization() == id.package.org
            && *manifest.name() == id.package.name
            && *manifest.version() == id.version;
        if !is_it {
            bail!(
                "the registry's source for `{id}` says it is `{}/{} {}`",
                manifest.organization(),
                manifest.name(),
                manifest.version()
            );
        }
        (store.unpack(id, &held.source.sha256, &source))
            .with_context(|| format!("could not unpack `{id}` under {}", store.root().display()))?;
        downloaded.push(id.clone());
    }
    Ok(Some(Synced {
        lock_path,
        lock,
        added,
        removed,
        downloaded,
    }))
}

/// Replaces the file at `path` with `text`, so that a reader finds the old file or the new one.
fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().context("a file is in a folder")?;
    let mut file = tempfile::NamedTempFile::new_in(folder)
        .with_context(|| format!("could not write in {}", folder.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.as_file().sync_all())
        .with_context(|| format!("could not write {}", path.display()))?;
    file.persist(path)
        .with_context(|| format!("could not replace {}", path.display()))?;
    Ok(())
}

/// `baml add`.
#[derive(Args, Debug)]
pub(crate) struct AddArgs {
    /// The package, as `organization/name`. Add `@` and a requirement, such as
    /// `boundary/http_client@^2.1`, to say which versions will do; the newest is taken
    /// otherwise.
    #[arg(value_name = "PACKAGE")]
    pub package: String,

    /// The name this project's code calls the package by. Its own name when omitted.
    #[arg(long, value_name = "NAME")]
    pub rename: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct AddReport {
    package: String,
    /// The version the lockfile gives the dependency.
    version: String,
    /// The requirement written in `baml.toml`.
    requirement: String,
    /// The name the project's code calls it by.
    name: String,
    manifest: String,
    lockfile: String,
    /// Every version the lockfile gained, this package's among them.
    locked: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deprecated: Option<String>,
}

impl Report for AddReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let mut fields: Vec<(Cow<'static, str>, String)> = vec![
            ("Added".into(), format!("{} {}", self.package, self.version)),
            (
                "As".into(),
                format!(
                    "{} {}",
                    self.name,
                    style.dim(format!("= \"{}\" in {}", self.requirement, self.manifest))
                ),
            ),
            (
                "Locked".into(),
                format!(
                    "{} {}",
                    self.locked.len(),
                    style.dim(format!("new package version(s) in {}", self.lockfile))
                ),
            ),
        ];
        if let Some(deprecated) = &self.deprecated {
            fields.push(("Deprecated".into(), deprecated.clone()));
        }
        Fields::new(fields).write(out, style)?;
        writeln!(out, "\nCommit both files.")
    }
}

/// What `baml add` was asked for: a package, and the versions that will do if it says.
fn asked(text: &str) -> Result<(PackageKey, Option<String>)> {
    let (package, req) = match text.split_once('@') {
        Some((package, req)) => (package, Some(req.to_owned())),
        None => (text, None),
    };
    let key = baml_packages::package_key(package)
        .with_context(|| format!("`{package}` is not a package: spell it organization/name"))?;
    Ok((key, req))
}

/// The requirement to write for `package` when none was asked for: `^` of its newest version
/// that this BAML can use, a release if it has one.
fn newest_requirement(history: &PackageHistory, package: &PackageKey) -> Result<String> {
    let baml: PackageVersion = (crate::commands::release_version().parse())
        .context("this BAML's version is not one a package can ask for")?;
    let usable = |pre: bool| {
        history.state().versions().rev().find(|version| {
            let published = version.published();
            matches!(version.standing(), Standing::Available)
                && published.version.pre().is_empty() != pre
                && (published.baml.as_ref()).is_none_or(|needed| needed.matches(&baml))
        })
    };
    let newest = usable(false).or_else(|| usable(true)).with_context(|| {
        format!("`{package}` has no version that this BAML ({baml}) can use and that is not yanked")
    })?;
    Ok(format!("^{}", newest.published().version))
}

/// Writes `name = { package, version }` under `[dependencies]` of the manifest `text`.
fn with_dependency(text: &str, name: &str, wanted: &Wanted) -> Result<String> {
    let mut document: toml_edit::DocumentMut = text.parse().context("`baml.toml` is not TOML")?;
    let dependencies = document
        .entry("dependencies")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_like_mut()
        .context("`dependencies` in `baml.toml` is not a table")?;
    let package = wanted.package.to_string();
    if let Some(entry) = dependencies.get(name) {
        let names = (entry.as_table_like())
            .and_then(|entry| entry.get("package")?.as_str().map(str::to_owned));
        if names.as_deref() != Some(package.as_str()) {
            bail!(
                "this package already has a dependency named `{name}`, which is not `{package}`. \
                 Pass `--rename` to call `{package}` something else"
            );
        }
    }
    let mut entry = toml_edit::InlineTable::new();
    entry.insert("package", package.into());
    entry.insert("version", wanted.req.as_str().into());
    dependencies.insert(name, toml_edit::value(entry));
    Ok(document.to_string())
}

impl AddArgs {
    /// Adds the dependency to the package at `root`, whose project's own packages are
    /// `members`, from the registry `open` connects to. With `locked`, a lockfile that would
    /// have to change refuses it.
    fn add(
        &self,
        root: &Path,
        members: &[PathBuf],
        store: &Store,
        locked: bool,
        open: Open<'_, '_>,
    ) -> Result<AddReport> {
        let (package, req) = asked(&self.package)?;
        let name = (self.rename.clone()).unwrap_or_else(|| package.name.as_str().to_owned());
        let mut remote = Lazy { open, opened: None };
        let history = Histories::history(&mut remote, &package)?.with_context(|| {
            format!("the registry has no package `{package}` that you can read")
        })?;
        let req = match req {
            Some(req) => req,
            None => newest_requirement(&history, &package)?,
        };
        let wanted = Wanted::parse(&package.to_string(), &req)
            .with_context(|| format!("`{req}` is not a version requirement such as `^2.1`"))?;
        let manifest = root.join(baml_db::BAML_TOML);
        let before = std::fs::read_to_string(&manifest)
            .with_context(|| format!("could not read {}", manifest.display()))?;
        let lock_path = workspace::lock_path(&NativeFiles, root);
        let lock_before = match std::fs::read_to_string(&lock_path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("could not read {}", lock_path.display()));
            }
        };
        write_atomic(&manifest, &with_dependency(&before, &name, &wanted)?)?;
        // Anything that stops the dependency from being usable leaves both files as they were.
        let added = (|| {
            let mut open = || (remote.opened.take()).context("the registry is connected to once");
            let synced = sync_with(members, store, Held::Keep, locked, &mut open)?
                .context("the dependency that was just written is not in the manifest")?;
            let mut packages = Packages::new(&NativeFiles).with_store(store.clone());
            let dependencies = &packages.load(root).dependencies;
            let entry = (dependencies.iter().find(|entry| entry.key == name))
                .context("the dependency that was just written is not in the manifest")?;
            let folder = entry
                .root
                .clone()
                .map_err(|problem| anyhow::anyhow!("{problem}"))?;
            let id = (packages.published(&folder))
                .context("the dependency does not lead to a package of the registry")?;
            Ok::<_, anyhow::Error>((synced, id))
        })();
        let (synced, id) = match added {
            Ok(added) => added,
            Err(error) => {
                write_atomic(&manifest, &before)?;
                match &lock_before {
                    // Left alone where nothing changed it, as under `--locked`.
                    Some(text)
                        if std::fs::read_to_string(&lock_path).ok().as_ref() == Some(text) => {}
                    Some(text) => write_atomic(&lock_path, text)?,
                    None => match std::fs::remove_file(&lock_path) {
                        Err(error) if error.kind() != io::ErrorKind::NotFound => {
                            return Err(error).with_context(|| {
                                format!("could not remove {}", lock_path.display())
                            });
                        }
                        Ok(()) | Err(_) => {}
                    },
                }
                return Err(error.context(format!(
                    "`{package}` was not added, and {} is as it was",
                    manifest.display()
                )));
            }
        };
        let deprecated = match history.state().deprecation() {
            Deprecation::NotDeprecated => None,
            Deprecation::Deprecated { successor: None } => Some("yes".to_owned()),
            Deprecation::Deprecated {
                successor: Some(next),
            } => Some(format!("yes, use {}/{}", next.org, next.name)),
        };
        Ok(AddReport {
            package: package.to_string(),
            version: id.version.to_string(),
            requirement: req,
            name,
            manifest: manifest.display().to_string(),
            lockfile: synced.lock_path.display().to_string(),
            locked: synced.added.iter().map(ToString::to_string).collect(),
            deprecated,
        })
    }
}

impl Command for AddArgs {
    type Output = AddReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<AddReport>> {
        let (root, location) = crate::project_load::package_here(cx.project_dir.as_deref())?;
        let members = members(&location);
        let store = (Packages::new(&NativeFiles).store().cloned())
            .context("this machine has nowhere to unpack packages")?;
        let report = self.add(&root, &members, &store, locked(), &mut || connect(&members))?;
        Ok(Outcome::ok(report))
    }
}

#[cfg(test)]
mod tests {
    use baml_packages::testing::Registry;

    use super::*;
    use crate::output::text_of;

    /// The registry of a test, which counts what is asked of it.
    struct Fake<'a> {
        registry: &'a mut Registry,
        downloads: &'a mut Vec<String>,
    }

    impl Remote for Fake<'_> {
        fn history(&mut self, package: &PackageKey) -> Result<Option<Arc<PackageHistory>>> {
            match Histories::history(self.registry, package) {
                Ok(history) => Ok(history),
                Err(never) => match never {},
            }
        }

        fn source(&mut self, package: &PackageKey, archive: &Blob) -> Result<SourceTree> {
            let history = (self.history(package)?).context("no such package")?;
            let version = (history.state().versions())
                .find(|version| version.published().source == *archive)
                .context("no such archive")?;
            let id = PackageId {
                package: package.clone(),
                version: version.published().version.clone(),
            };
            self.downloads.push(id.to_string());
            Ok(self.registry.source(&id).clone())
        }
    }

    /// A project, a BAML home and a registry.
    struct World {
        folder: tempfile::TempDir,
        registry: Registry,
        downloads: Vec<String>,
    }

    impl World {
        fn new(files: &[(&str, &str)]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            for (path, text) in files {
                let path = folder.path().join("project").join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self {
                folder,
                registry: Registry::default(),
                downloads: Vec::new(),
            }
        }

        fn project(&self) -> PathBuf {
            std::fs::canonicalize(self.folder.path().join("project")).unwrap()
        }

        fn store(&self) -> Store {
            Store::in_home(
                &std::fs::canonicalize(self.folder.path())
                    .unwrap()
                    .join("home"),
            )
        }

        fn write(&self, path: &str, text: &str) {
            std::fs::write(self.project().join(path), text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.project().join(path)).unwrap_or_default()
        }

        /// Runs `run` with a registry that can be connected to, and says whether it was.
        fn with_registry<T>(&mut self, run: impl FnOnce(Open<'_, '_>) -> T) -> (T, bool) {
            let mut connected = false;
            let mut fake = Some(Fake {
                registry: &mut self.registry,
                downloads: &mut self.downloads,
            });
            let result = run(&mut || {
                connected = true;
                let fake = fake.take().context("the registry is connected to once")?;
                Ok(Box::new(fake))
            });
            (result, connected)
        }

        fn add(&mut self, package: &str, rename: Option<&str>) -> Result<AddReport> {
            self.add_locked(package, rename, false)
        }

        fn add_locked(
            &mut self,
            package: &str,
            rename: Option<&str>,
            locked: bool,
        ) -> Result<AddReport> {
            let (root, store) = (self.project(), self.store());
            let args = AddArgs {
                package: package.to_owned(),
                rename: rename.map(str::to_owned),
            };
            let members = vec![root.clone()];
            (self.with_registry(|open| args.add(&root, &members, &store, locked, open))).0
        }

        fn sync(&mut self, locked: bool) -> (Result<Option<Synced>>, bool) {
            let (members, store) = (vec![self.project()], self.store());
            self.with_registry(|open| sync_with(&members, &store, Held::Keep, locked, open))
        }
    }

    const APP: &str = "[package]\nname = \"app\" # the app\n";

    fn registry(world: &mut World) {
        world
            .registry
            .publish("acme/json 1.3.0", &[])
            .publish("acme/json 1.4.0", &[])
            .publish("acme/http 2.1.0", &["acme/json ^1.3"])
            .publish("acme/http 2.2.0", &["acme/json ^1.3"])
            .publish("acme/http 3.0.0-rc.1", &[]);
    }

    #[test]
    fn adding_a_package_writes_the_manifest_and_the_lockfile_and_downloads_what_it_needs() {
        let mut world = World::new(&[("baml.toml", APP), ("baml_src/main.baml", "")]);
        registry(&mut world);
        let report = world.add("acme/http", None).unwrap();
        assert_eq!(
            world.read("baml.toml"),
            "[package]\nname = \"app\" # the app\n\n[dependencies]\nhttp = { package = \
             \"acme/http\", version = \"^2.2.0\" }\n"
        );
        let lock = Lockfile::parse(&world.read("baml.lock")).unwrap();
        let locked: Vec<String> = lock.packages().map(|(id, _)| id.to_string()).collect();
        assert_eq!(locked, ["acme/http 2.2.0", "acme/json 1.4.0"]);
        assert_eq!(world.downloads, locked);
        assert_eq!(report.locked, locked);
        let text = text_of(&report);
        assert!(
            text.starts_with("Added   acme/http 2.2.0\nAs      http = \"^2.2.0\" in "),
            "{text}"
        );
        assert!(text.ends_with("\nCommit both files.\n"), "{text}");

        // The project now loads with no registry: its dependency is a folder with the source.
        let mut packages = Packages::new(&NativeFiles).with_store(world.store());
        let app = packages.load(&world.project());
        let http = app.dependencies[0].root.clone().unwrap();
        assert_eq!(
            packages.published(&http).unwrap().to_string(),
            "acme/http 2.2.0"
        );
        assert_eq!(
            std::fs::read_to_string(http.join("baml_src/main.baml")).unwrap(),
            "// acme/http 2.2.0\n"
        );
        let app = packages.get(&world.project()).unwrap();
        let json = packages.used_by(app, &http).unwrap().dependencies[0]
            .root
            .clone()
            .unwrap();
        assert_eq!(
            packages.published(&json).unwrap().to_string(),
            "acme/json 1.4.0"
        );

        // With everything in place the registry is not connected to.
        let (synced, connected) = world.sync(true);
        let synced = synced.unwrap().unwrap();
        assert!(!connected);
        assert!(synced.added.is_empty() && synced.downloaded.is_empty());
    }

    #[test]
    fn adding_another_package_moves_nothing_that_is_locked() {
        let mut world = World::new(&[("baml.toml", APP), ("baml_src/main.baml", "")]);
        world.registry.publish("acme/json 1.3.0", &[]);
        world.add("acme/json", None).unwrap();
        world
            .registry
            .publish("acme/json 1.4.0", &[])
            .publish("acme/yaml 0.3.1", &["acme/json ^1"]);
        let report = world.add("acme/yaml@0.3", Some("y")).unwrap();
        assert_eq!(
            (report.name.as_str(), report.version.as_str()),
            ("y", "0.3.1")
        );
        assert_eq!(report.locked, ["acme/yaml 0.3.1"]);
        assert!(world.read("baml.toml").ends_with(
            "json = { package = \"acme/json\", version = \"^1.3.0\" }\ny = { package = \
             \"acme/yaml\", version = \"0.3\" }\n"
        ));
        // Asking again for a package changes its requirement and keeps its name.
        world.add("acme/json@^1.4", None).unwrap();
        assert!(
            world
                .read("baml.toml")
                .contains("json = { package = \"acme/json\", version = \"^1.4\" }")
        );
        let lock = Lockfile::parse(&world.read("baml.lock")).unwrap();
        let locked: Vec<String> = lock.packages().map(|(id, _)| id.to_string()).collect();
        assert_eq!(locked, ["acme/json 1.4.0", "acme/yaml 0.3.1"]);
    }

    #[test]
    fn a_package_that_cannot_be_added_leaves_the_project_as_it_was() {
        let mut world = World::new(&[
            (
                "baml.toml",
                "[package]\nname = \"app\"\n[dependencies]\nhttp = { path = \"../http\" }\n",
            ),
            ("baml_src/main.baml", ""),
        ]);
        registry(&mut world);
        world
            .registry
            .publish("acme/broken 1.0.0", &["acme/missing ^1"]);
        let before = world.read("baml.toml");
        let refused = |world: &mut World, package: &str, rename: Option<&str>| {
            let error = format!("{:#}", world.add(package, rename).unwrap_err());
            assert_eq!(world.read("baml.toml"), before, "{package}");
            assert_eq!(world.read("baml.lock"), "", "{package}");
            error
        };
        assert!(refused(&mut world, "http", None).contains("spell it organization/name"));
        assert!(refused(&mut world, "acme/none", None).contains("has no package `acme/none`"));
        assert!(
            refused(&mut world, "acme/http", None)
                .contains("already has a dependency named `http`")
        );
        assert!(
            refused(&mut world, "acme/json@^9", None).contains("has no version that `^9` accepts")
        );
        assert!(
            refused(&mut world, "acme/json@nine", None).contains("is not a version requirement")
        );
        assert!(
            refused(&mut world, "acme/broken", None)
                .contains("the registry has no package `acme/missing`")
        );
        assert!(world.downloads.is_empty());
        // What only reading the project finds wrong is found after its versions were chosen.
        assert!(refused(&mut world, "acme/json", Some("log")).contains("is reserved"));
    }

    #[test]
    fn a_lockfile_that_is_out_of_date_is_an_error_when_locked() {
        let mut world = World::new(&[
            (
                "baml.toml",
                "[package]\nname = \"app\"\n[dependencies]\njson = { package = \"acme/json\", \
                 version = \"^1\" }\n",
            ),
            ("baml_src/main.baml", ""),
        ]);
        registry(&mut world);
        let (refused, connected) = world.sync(true);
        let refused = format!("{:#}", refused.unwrap_err());
        assert!(
            refused.contains("`--locked` does not change it"),
            "{refused}"
        );
        assert!(!connected);
        assert_eq!(world.read("baml.lock"), "");
        // Without it, versions are chosen and downloaded as part of loading the project.
        let synced = world.sync(false).0.unwrap().unwrap();
        assert_eq!(synced.added.len(), 1);
        assert_eq!(world.downloads, ["acme/json 1.4.0"]);
        // A source that was deleted is downloaded again, and the lockfile stays.
        std::fs::remove_dir_all(world.store().root()).unwrap();
        let synced = world.sync(true).0.unwrap().unwrap();
        assert!(synced.added.is_empty());
        assert_eq!(synced.downloaded.len(), 1);
    }

    #[test]
    fn adding_a_package_changes_no_lockfile_when_locked() {
        let mut world = World::new(&[("baml.toml", APP), ("baml_src/main.baml", "")]);
        registry(&mut world);
        let refused = format!(
            "{:#}",
            world.add_locked("acme/json", None, true).unwrap_err()
        );
        assert!(
            refused.contains("`--locked` does not change it"),
            "{refused}"
        );
        assert_eq!(world.read("baml.toml"), APP);
        assert_eq!(world.read("baml.lock"), "");
        // A lockfile that already has the version is enough.
        world.add("acme/json", None).unwrap();
        let lock = world.read("baml.lock");
        world.write("baml.toml", APP);
        world.add_locked("acme/json", None, true).unwrap();
        assert_eq!(world.read("baml.lock"), lock);
    }

    #[test]
    fn a_locked_package_that_nothing_asks_for_is_not_downloaded() {
        let mut world = World::new(&[("baml.toml", APP), ("baml_src/main.baml", "")]);
        registry(&mut world);
        world.registry.publish("acme/yaml 0.3.1", &[]);
        world.add("acme/json", None).unwrap();
        let only_json = world.read("baml.toml");
        world.add("acme/yaml", None).unwrap();
        // The requirement goes, and the lockfile still holds its version.
        world.write("baml.toml", &only_json);
        std::fs::remove_dir_all(world.store().root()).unwrap();
        world.downloads.clear();
        let synced = world.sync(true).0.unwrap().unwrap();
        assert!(
            synced
                .lock
                .get(&"acme/yaml 0.3.1".parse().unwrap())
                .is_some()
        );
        assert_eq!(world.downloads, ["acme/json 1.4.0"]);
    }
}
