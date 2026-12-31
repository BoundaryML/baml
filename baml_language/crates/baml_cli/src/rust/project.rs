use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, anyhow, bail};
use baml_bcu::BcuModule;
use baml_db::{
    OptLevel, ProjectDatabase, SourceRoot,
    baml_compiler2_hir::package::{lang_roots, visible_packages},
    baml_compiler2_mir::lower_package,
    discover_rust_files, outside_suffix,
    project_resolution::project_source_root,
};
use baml_rust_workspace::package::{
    GeneratedCrate, Locations, connectors_crate_name, connectors_of_types_crate, placeholder_crate,
    suffixed, types_crate_name, user_crate_name,
};

use super::{
    CARGO_TOML, DO_NOT_EDIT, LIB_RS, RustDirs,
    files::{self, HomeManifest, PackageManifest},
    outside::{Home, OutsidePackage, write_versions},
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

#[derive(Debug, Clone)]
pub(crate) struct RustPackage {
    pub(crate) name: String,
    pub(crate) dir: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) crate_name: String,
    pub(super) suffix: Option<String>,
    pub(crate) written: Vec<(Written, PathBuf)>,
}

impl RustPackage {
    pub(super) fn connectors(&self) -> PathBuf {
        RustDirs::of(&self.home).generated().join(suffixed(
            &connectors_crate_name(&self.name),
            self.suffix.as_deref(),
        ))
    }
}

pub(crate) fn home_of(db: &ProjectDatabase, root: SourceRoot) -> Home {
    Home::new(real_path(&baml_db::home_of(db, root)))
}

fn is_ours(db: &ProjectDatabase, root: SourceRoot, home: &Home) -> bool {
    home_of(db, root).dir == home.dir
}

fn dir_of(db: &ProjectDatabase, root: SourceRoot) -> Result<PathBuf> {
    Ok(real_path(&std::path::absolute(db.root_directory(root))?))
}

pub(crate) fn sync_all(
    db: &ProjectDatabase,
    roots: &[SourceRoot],
    home: &Home,
) -> Result<Vec<RustPackage>> {
    let lang = lang_roots(db);
    let mut all: Vec<SourceRoot> = roots.to_vec();
    let mut next = 0;
    while let Some(&root) = all.get(next) {
        next += 1;
        for package in visible_packages(db, root) {
            if lang.package_of(*package).is_none() && !all.contains(package) {
                all.push(*package);
            }
        }
    }
    let (ours, outside): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|root| is_ours(db, *root, home));
    let mut packages = Vec::new();
    for root in ours {
        packages.extend(sync(db, root, home)?);
    }
    let mut needed: Vec<SourceRoot> = outside
        .iter()
        .copied()
        .filter(|root| roots.contains(root))
        .collect();
    let mut next = 0;
    while let Some(&root) = needed.get(next) {
        next += 1;
        let Some(package) = sync(db, root, home)? else {
            continue;
        };
        if let Some(own) = OutsidePackage::read(&home.dir, &package.dir, &package.name)? {
            let uses = own.uses(&home.dir)?;
            for other in &outside {
                if !needed.contains(other) && uses.contains(&dir_of(db, *other)?) {
                    needed.push(*other);
                }
            }
        }
        packages.push(package);
    }
    if !packages.is_empty() {
        complete(home)?;
    }
    Ok(packages)
}

pub(crate) fn sync(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &Home,
) -> Result<Option<RustPackage>> {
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
    let bcu: Arc<BcuModule> = lower_package(db, root, OptLevel::Zero)
        .as_ref()
        .map_err(|error| anyhow!("cannot compile `{}`: {error}", dir.display()))?
        .clone();
    // The user's `Cargo.toml` refers to the generated crate, so that has to
    // stay after the last Rust function is gone.
    let is_ours = is_ours(db, root, home);
    if !bcu.has_rust() && !has_manifest {
        return Ok(None);
    }
    let manifest = manifest?;

    let Some(name) = root.claim(db).identity.name else {
        bail!(
            "Rust functions need a package. Run `baml init` in `{}` to create a `baml.toml`",
            dir.display()
        );
    };
    if !is_ours {
        return sync_outside(db, root, home, &bcu, name.as_str()).map(Some);
    }
    let mut package = RustPackage {
        crate_name: manifest
            .as_ref()
            .map_or_else(|| user_crate_name(&name), |manifest| manifest.name.clone()),
        dir,
        home: home.dir.clone(),
        name,
        suffix: None,
        written: Vec::new(),
    };
    files::check_toolchain(&package.home)?;
    if let Some(manifest) = &manifest {
        let uses: Vec<PathBuf> = root
            .dependencies(db)
            .iter()
            .map(|edge| real_path(db.root_directory(edge.root)))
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
        has_versions: !home.outside().is_empty(),
    };
    let generated = generate(db, root, &home.dir, (&package.name, None), &bcu, &locations)?;
    let _lock = lock(&package.home)?;
    files::create_missing(&mut package, &generated.starter)?;
    let source_dir = project_source_root(&package.dir);
    files::list_modules(&mut package, &rust_files(&source_dir))?;
    write_crate(&package.home, &generated.types)?;
    write_crate(&package.home, &generated.connectors)?;
    Ok(Some(package))
}

fn sync_outside(
    db: &ProjectDatabase,
    root: SourceRoot,
    home: &Home,
    bcu: &BcuModule,
    name: &str,
) -> Result<RustPackage> {
    let dir = dir_of(db, root)?;
    let missing = |what: &Path| {
        anyhow!(
            "the package `{name}` in {} has Rust functions, but no `{}`. It is outside this \
             project, so baml does not create one. Its author has to run `baml check` in it and \
             write the Rust code",
            dir.display(),
            what.display()
        )
    };
    let outside = OutsidePackage::read(&home.dir, &dir, name)?;
    let outside = outside.ok_or_else(|| missing(Path::new(CARGO_TOML)))?;
    let lib_rs = project_source_root(&dir).join(LIB_RS);
    if !lib_rs.is_file() {
        return Err(missing(&relative(&dir, &lib_rs)));
    }
    let suffix = outside_suffix(db, &home.dir, root);
    let package = RustPackage {
        name: name.to_owned(),
        home: home.dir.clone(),
        crate_name: outside.crate_name(),
        suffix: suffix.clone(),
        written: Vec::new(),
        dir,
    };
    let types = suffixed(&types_crate_name(name), suffix.as_deref());
    let locations = Locations {
        runtime: resolve_rust_sdk()?,
        user_crate: relative(&package.connectors(), &outside.folder(&home.dir)),
        user_crate_name: package.crate_name.clone(),
        types_crate: Path::new("..").join(types),
        has_versions: false,
    };
    let own = (name, suffix.as_deref());
    let generated = generate(db, root, &home.dir, own, bcu, &locations)?;
    let _lock = lock(&home.dir)?;
    outside.write(&home.dir)?;
    write_crate(&home.dir, &generated.types)?;
    write_crate(&home.dir, &generated.connectors)?;
    Ok(package)
}

pub(super) fn lock(home: &Path) -> Result<fs::File> {
    let dirs = RustDirs::of(home);
    resolve_inside(home, &dirs.generated())?;
    let folder = dirs.rust();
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
pub(super) fn complete(project: &Home) -> Result<HomeManifest> {
    let home = &*project.dir;
    let _lock = lock(home)?;
    let dirs = RustDirs::of(home);
    write_inside(home, &dirs.baml().join(".gitignore"), "*\n")?;
    // `cargo fmt` also goes through the generated crates.
    let no_format = "disable_all_formatting = true\n";
    write_inside(home, &dirs.baml().join("rustfmt.toml"), no_format)?;
    let folder = dirs.generated();
    let manifest = HomeManifest::read(home)?;
    write_versions(project, manifest.generated.is_empty())?;
    let has_versions = !project.outside().is_empty();
    let start = format!("# {DO_NOT_EDIT}");
    for name in &manifest.generated {
        let krate = resolve_inside(home, &folder.join(name))?;
        let placeholder = placeholder_crate(name, &resolve_rust_sdk()?, has_versions);
        for (path, text) in &placeholder.files {
            let path = resolve_inside(home, &krate.join(path))?;
            let is_old = path.ends_with(CARGO_TOML)
                && fs::read_to_string(&path).is_ok_and(|old| old.starts_with(&start));
            if is_old {
                write_inside(home, &path, text)?;
            } else {
                write_if_missing(&path, text)?;
            }
        }
    }
    for path in entries_in(&folder)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let outside = project.outside().iter().map(OutsidePackage::types_crate);
        let used: Vec<String> = manifest.generated.iter().cloned().chain(outside).collect();
        let is_used = used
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
    let dir = RustDirs::of(home).generated().join(&krate.name);
    for (path, text) in &krate.files {
        write_inside(home, &dir.join(path), text)?;
    }
    Ok(())
}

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

fn rust_files(source_dir: &Path) -> Vec<PathBuf> {
    discover_rust_files(source_dir)
        .into_iter()
        .filter_map(|file| Some(file.strip_prefix(source_dir).ok()?.to_path_buf()))
        .filter(|file| file != Path::new(LIB_RS))
        .collect()
}
