//! Keeps the generated Rust crates of BAML packages up to date.

use std::{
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
    is_rust_file,
    project_resolution::{BAML_TOML, BAML_WORKSPACE_TOML, project_source_root},
};
use baml_rust_workspace::package::{
    GeneratedCrate, Locations, connectors_crate_name, connectors_of_types_crate, placeholder_crate,
    types_crate_name,
};

use super::{
    CARGO_TOML, DO_NOT_EDIT, GENERATED_DIR, LIB_RS, RUST_DIR,
    files::{self, HomeManifest, PackageManifest},
    package::generate,
    real_path, relative, resolve_inside,
    sdk::resolve_rust_sdk,
    write_inside,
};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Written {
    Created,
    Updated,
}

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
    /// The files of the user that baml created or updated just now.
    pub(crate) written: Vec<(Written, PathBuf)>,
}

impl RustPackage {
    /// The folder of the crate that connects it to compiled BAML.
    pub(super) fn connectors(&self) -> PathBuf {
        self.home
            .join(GENERATED_DIR)
            .join(connectors_crate_name(&self.name))
    }
}

/// The top of the workspace that the package at `root` is in, or its folder.
pub(crate) fn home_of(db: &ProjectDatabase, root: SourceRoot) -> Result<PathBuf> {
    let dir = dir_of(db, root)?;
    let top = dir
        .ancestors()
        .find(|folder| folder.join(BAML_WORKSPACE_TOML).is_file());
    Ok(top.unwrap_or(&dir).to_path_buf())
}

fn dir_of(db: &ProjectDatabase, root: SourceRoot) -> Result<PathBuf> {
    Ok(real_path(&std::path::absolute(root.path(db))?))
}

/// What to do about Rust in a package that is not a part of the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outside {
    Skip,
    /// An error, because its files are not ours to change.
    Refuse,
}

/// [`sync`] for the packages at `roots`, which all have the home `home`, and
/// every package that they use.
pub(crate) fn sync_all(
    db: &ProjectDatabase,
    roots: &[SourceRoot],
    home: &Path,
    outside: Outside,
) -> Result<Vec<RustPackage>> {
    let lang = lang_roots(db);
    let mut all: Vec<SourceRoot> = roots.to_vec();
    let mut packages = Vec::new();
    let mut next = 0;
    while let Some(&root) = all.get(next) {
        next += 1;
        for package in visible_packages(db, root) {
            if lang.package_of(*package).is_none() && !all.contains(package) {
                all.push(*package);
            }
        }
        if outside == Outside::Refuse || home_of(db, root)? == home {
            packages.extend(sync(db, root, home)?);
        }
    }
    if !packages.is_empty() {
        complete(home)?;
    }
    Ok(packages)
}

/// Writes the Rust crates of the package at `root`, and the files it needs to
/// start with. `None` if it has no Rust. An error if it has, and is not a part
/// of the project at `home`, because its files are not ours to change.
pub(crate) fn sync(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &Path,
) -> Result<Option<RustPackage>> {
    // Most packages have no Rust, and for those this has to cost nothing.
    let may_have_rust = root
        .files(db)
        .iter()
        .any(|file| file.text(db).contains("rust"));
    let dir = dir_of(db, root)?;
    let manifest = PackageManifest::read(&dir);
    let has_manifest = matches!(manifest, Ok(Some(_)));
    if !may_have_rust && !has_manifest {
        return Ok(None);
    }
    let bcu: Arc<BcuModule> = lower_package_local(db, root, OptLevel::Zero)
        .as_ref()
        .map_err(|error| anyhow!("cannot compile `{}`: {error}", dir.display()))?
        .clone();
    // The user's `Cargo.toml` refers to the generated crate, so that has to
    // stay after the last Rust function is gone.
    let is_ours = home_of(db, root)? == home;
    if !bcu.has_rust() && !(has_manifest && is_ours) {
        return Ok(None);
    }
    let manifest = manifest?;

    let Some(name) = root.claim(db).name.clone() else {
        bail!(
            "Rust functions need a package. Run `baml init` in `{}` to create a `baml.toml`",
            dir.display()
        );
    };
    if !is_ours {
        bail!(
            "the package `{name}` in {} has Rust code and is outside this project, which does not \
             work yet. Move it into {}",
            dir.display(),
            if home.join(BAML_WORKSPACE_TOML).is_file() {
                home.join("packages").display().to_string()
            } else {
                "a workspace together with this project".to_owned()
            }
        );
    }
    let mut package = RustPackage {
        crate_name: manifest
            .as_ref()
            .map_or_else(|| name.clone(), |manifest| manifest.name.clone()),
        dir,
        home: home.to_path_buf(),
        name,
        written: Vec::new(),
    };
    files::check_toolchain(&package.home)?;
    if let Some(manifest) = &manifest {
        let uses: Vec<PathBuf> = root
            .dependencies(db)
            .iter()
            .map(|edge| real_path(edge.root.path(db)))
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
    let generated = generate(db, root, &package.name, &bcu, &locations)?;
    let _lock = lock(&package.home)?;
    files::create_missing(&mut package, &generated.starter)?;
    let source_dir = project_source_root(&package.dir);
    files::list_modules(&mut package, &rust_files(&source_dir)?)?;
    write_crate(&package.home, &generated.types)?;
    write_crate(&package.home, &generated.connectors)?;
    Ok(Some(package))
}

/// Keeps other baml processes from changing the files of this home until the
/// result is dropped. They would undo each other's changes to the root
/// `Cargo.toml`.
fn lock(home: &Path) -> Result<fs::File> {
    // Covers every folder that baml writes to or deletes from.
    resolve_inside(home, &home.join(GENERATED_DIR))?;
    let folder = home.join(RUST_DIR);
    fs::create_dir_all(&folder)
        .with_context(|| format!("cannot create the folder {}", folder.display()))?;
    let path = resolve_inside(home, &folder.join("lock"))?;
    let file = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    match file.lock() {
        // Some network drives have no locks.
        Err(error) if error.kind() != std::io::ErrorKind::Unsupported => {
            Err(error).with_context(|| format!("cannot lock {}", path.display()))
        }
        _ => Ok(file),
    }
}

/// Makes the Cargo workspace at `home` one that Cargo can load, and returns its
/// `Cargo.toml`.
///
/// Cargo reads every package of a workspace, also those that this command did
/// not look at. After a fresh clone their generated crates are missing.
pub(super) fn complete(home: &Path) -> Result<HomeManifest> {
    let _lock = lock(home)?;
    write_inside(home, &home.join(".baml/.gitignore"), "*\n")?;
    // `cargo fmt` also goes through the generated crates.
    let no_format = "disable_all_formatting = true\n";
    write_inside(home, &home.join(".baml/rustfmt.toml"), no_format)?;
    let folder = home.join(GENERATED_DIR);
    let manifest = HomeManifest::read(home)?;
    for name in &manifest.generated {
        let krate = resolve_inside(home, &folder.join(name))?;
        if krate.join(CARGO_TOML).is_file() && krate.join("src").join(LIB_RS).is_file() {
            continue;
        }
        let placeholder = placeholder_crate(name, &resolve_rust_sdk()?);
        for (path, text) in &placeholder.files {
            write_if_missing(&resolve_inside(home, &krate.join(path))?, text)?;
        }
    }
    // A package that was renamed or removed leaves its crates behind. Anything
    // that baml did not write stays.
    let start = format!("# {DO_NOT_EDIT}");
    for path in entries_in(&folder)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let is_used = manifest
            .generated
            .iter()
            .any(|types| *types == name || connectors_of_types_crate(types) == name);
        let is_ours = || {
            let manifest = fs::read_to_string(path.join(CARGO_TOML));
            manifest.is_ok_and(|text| text.starts_with(&start))
        };
        if !is_used && is_ours() {
            fs::remove_dir_all(&path)
                .with_context(|| format!("cannot delete {}", path.display()))?;
        }
    }
    Ok(manifest)
}

fn write_crate(home: &Path, krate: &GeneratedCrate) -> Result<()> {
    let dir = home.join(GENERATED_DIR).join(&krate.name);
    for (path, text) in &krate.files {
        write_inside(home, &dir.join(path), text)?;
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

fn entries_in(folder: &Path) -> Result<Vec<PathBuf>> {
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
            } else if is_rust_file(&path) {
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
