//! Keeps the generated Rust crates of BAML packages up to date.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, anyhow, bail};
use baml_bcu::BcuModule;
use baml_db::{
    ProjectDatabase, SourceRoot,
    baml_compiler2_emit::OptLevel,
    baml_compiler2_hir::package::{lang_roots, visible_packages},
    baml_compiler2_mir::lower_package_local,
    canonicalize_lossy,
    project_resolution::{BAML_TOML, BAML_WORKSPACE_TOML, project_source_root},
};
use baml_rust_workspace::package::{
    GeneratedCrate, Locations, connectors_crate_name, connectors_of_types_crate, placeholder_crate,
    types_crate_name,
};

use super::{
    CARGO_TOML, GENERATED_DIR, LIB_RS,
    files::{self, HomeManifest, PackageManifest},
    package::generate,
    relative,
    sdk::resolve_rust_sdk,
    write,
};

/// A package whose Rust crates are on disk.
#[derive(Debug, Clone)]
pub(crate) struct RustPackage {
    /// As in `baml.toml`.
    pub(crate) name: String,
    /// The folder with its `baml.toml`.
    pub(crate) dir: PathBuf,
    /// The top of its workspace, or `dir`.
    pub(crate) home: PathBuf,
    /// The `name` in its `Cargo.toml`.
    pub(crate) crate_name: String,
    /// Files that baml created just now, for the user to edit.
    pub(crate) created: Vec<PathBuf>,
}

impl RustPackage {
    /// The folder of the crate that connects it to compiled BAML.
    pub(super) fn connectors(&self) -> PathBuf {
        self.home
            .join(GENERATED_DIR)
            .join(connectors_crate_name(&self.name))
    }
}

/// The top of the workspace that the package in `dir` is in, or `dir`.
pub(crate) fn home_of(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|folder| folder.join(BAML_WORKSPACE_TOML).is_file())
        .unwrap_or(dir)
        .to_path_buf()
}

/// [`sync`] for the packages at `roots` and every package that they use.
pub(crate) fn sync_all(db: &ProjectDatabase, roots: &[SourceRoot]) -> Result<Vec<RustPackage>> {
    let lang = lang_roots(db);
    let mut all: Vec<SourceRoot> = Vec::new();
    for root in roots {
        for package in visible_packages(db, *root) {
            if lang.package_of(*package).is_none() && !all.contains(package) {
                all.push(*package);
            }
        }
    }
    let packages: Vec<RustPackage> = all
        .into_iter()
        .filter_map(|package| sync(db, package).transpose())
        .collect::<Result<_>>()?;
    for home in homes(&packages) {
        complete(home)?;
    }
    Ok(packages)
}

pub(super) fn homes(packages: &[RustPackage]) -> Vec<&Path> {
    let mut homes: Vec<&Path> = packages.iter().map(|package| &*package.home).collect();
    homes.sort_unstable();
    homes.dedup();
    homes
}

/// Writes the Rust crates of the package at `root`, and the files it needs to
/// start with. `None` if it has no Rust.
pub(crate) fn sync(db: &ProjectDatabase, root: SourceRoot) -> Result<Option<RustPackage>> {
    // Most packages have no Rust, and for those this has to cost nothing.
    let may_have_rust = root
        .files(db)
        .iter()
        .any(|file| file.text(db).contains("rust"));
    let dir = canonicalize_lossy(&std::path::absolute(root.path(db))?);
    let manifest = match PackageManifest::read(&dir) {
        Ok(manifest) => manifest,
        Err(error) if may_have_rust => return Err(error),
        Err(_) => None,
    };
    if !may_have_rust && manifest.is_none() {
        return Ok(None);
    }
    let bcu: Arc<BcuModule> = lower_package_local(db, root, OptLevel::Zero)
        .as_ref()
        .map_err(|error| anyhow!("cannot compile `{}`: {error}", dir.display()))?
        .clone();
    // The user's `Cargo.toml` refers to the generated crate, so that has to
    // stay after the last Rust function is gone.
    if !bcu.has_rust() && manifest.is_none() {
        return Ok(None);
    }

    let Some(name) = root.claim(db).name.clone() else {
        bail!(
            "Rust functions need a package. Run `baml init` in `{}` to create a `baml.toml`",
            dir.display()
        );
    };
    let home = home_of(&dir);
    let mut package = RustPackage {
        crate_name: manifest
            .as_ref()
            .map_or_else(|| name.clone(), |manifest| manifest.name.clone()),
        dir,
        home,
        name,
        created: Vec::new(),
    };
    files::check_toolchain(&package.home)?;
    if let Some(manifest) = &manifest {
        let uses: Vec<PathBuf> = root
            .dependencies(db)
            .iter()
            .map(|edge| canonicalize_lossy(edge.root.path(db)))
            .collect();
        files::check_dependencies(&package, manifest, &uses)?;
    } else if package.dir.join(CARGO_TOML).exists() {
        bail!(
            "{} is for another Rust crate. Move the BAML package to a folder of its own, where \
             baml can create its `Cargo.toml`",
            package.dir.join(CARGO_TOML).display()
        );
    }

    let locations = Locations {
        runtime: resolve_rust_sdk()?,
        user_crate: relative(&package.connectors(), &package.dir),
        user_crate_name: package.crate_name.clone(),
        types_crate: Path::new("..").join(types_crate_name(&package.name)),
    };
    let generated = generate(
        db,
        root,
        &package.name,
        &bcu,
        rust_files(&project_source_root(&package.dir))?,
        &locations,
    )?;
    files::create_missing(&mut package, &generated.starter)?;
    write_crate(&package.home, &generated.types)?;
    write_crate(&package.home, &generated.connectors)?;
    Ok(Some(package))
}

/// Makes the Cargo workspace at `home` one that Cargo can load, and returns its
/// `Cargo.toml` if baml uses that.
///
/// Cargo reads every package of a workspace, also those that this command did
/// not look at. After a fresh clone their generated crates are missing.
pub(super) fn complete(home: &Path) -> Result<Option<HomeManifest>> {
    write(&home.join(".baml/.gitignore"), "*\n")?;
    let folder = home.join(GENERATED_DIR);
    // Before the manifest, because another baml process may add a package now.
    // It lists that first.
    let before = folders_in(&folder)?;
    let Some(manifest) = HomeManifest::read(home)? else {
        return Ok(None);
    };
    for name in &manifest.generated {
        if folder.join(name).join(CARGO_TOML).is_file() {
            continue;
        }
        let placeholder = placeholder_crate(name, &resolve_rust_sdk()?);
        for (path, text) in &placeholder.files {
            write_if_missing(&folder.join(name).join(path), text)?;
        }
    }
    // A package that was renamed or removed leaves its crates behind.
    for path in before {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let is_used = manifest
            .generated
            .iter()
            .any(|types| *types == name || connectors_of_types_crate(types) == name);
        if !is_used {
            fs::remove_dir_all(&path)
                .with_context(|| format!("cannot delete {}", path.display()))?;
        }
    }
    Ok(Some(manifest))
}

fn write_crate(home: &Path, krate: &GeneratedCrate) -> Result<()> {
    let dir = home.join(GENERATED_DIR).join(&krate.name);
    for (path, text) in &krate.files {
        write(&dir.join(path), text)?;
    }
    Ok(())
}

/// Never replaces a file that another baml process writes at the same time.
fn write_if_missing(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().expect("a file is in a folder");
    let attempt = || -> std::io::Result<()> {
        fs::create_dir_all(folder)?;
        let file = tempfile::NamedTempFile::new_in(folder)?;
        fs::write(file.path(), text)?;
        match file.persist_noclobber(path) {
            Err(error) if error.error.kind() != std::io::ErrorKind::AlreadyExists => {
                Err(error.error)
            }
            _ => Ok(()),
        }
    };
    attempt().with_context(|| format!("cannot write {}", path.display()))
}

fn folders_in(folder: &Path) -> Result<Vec<PathBuf>> {
    if !folder.is_dir() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(folder).and_then(Iterator::collect::<std::io::Result<Vec<_>>>);
    let entries = entries.with_context(|| format!("cannot read {}", folder.display()))?;
    Ok(entries.iter().map(fs::DirEntry::path).collect())
}

/// Every `.rs` file below `source_dir` except its `lib.rs`, in a fixed order.
/// The files of a package inside this one are not its own.
fn rust_files(source_dir: &Path) -> Result<Vec<PathBuf>> {
    fn visit(dir: &Path, source_dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                if !path.join(BAML_TOML).is_file() {
                    visit(&path, source_dir, out)?;
                }
            } else if path.extension() == Some(OsStr::new("rs")) {
                let path = path
                    .strip_prefix(source_dir)
                    .expect("it was found below the folder");
                out.push(path.to_path_buf());
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    visit(source_dir, source_dir, &mut files)
        .with_context(|| format!("cannot read {}", source_dir.display()))?;
    files.retain(|file| file != Path::new(LIB_RS));
    files.sort();
    Ok(files)
}
