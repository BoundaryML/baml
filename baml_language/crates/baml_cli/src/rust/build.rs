//! Compiles the Rust that one program needs into one library file.
//!
//! `.baml/rust/program/` is one Cargo workspace for every program of the
//! project, with one `Cargo.lock`. It is not part of the user's workspace, so
//! it gets copies of the `[profile]` and `[patch]` sections and of the
//! `Cargo.lock`. Each program has a crate `program_<id>` there, which depends
//! on the connectors of its packages.
//!
//! Cargo picks the features of a library from the crates that one command
//! builds, so two programs with other packages would compile the same library
//! twice, with other features. `program_all` depends on the connectors of every
//! package, and each build compiles it too: the libraries get the same
//! features in every program.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Instant,
};

use anyhow::{Context as _, Result, anyhow, bail};
use baml_rust_workspace::package::{STRICT_FEATURE, suffixed, types_crate_name};
use sha2::{Digest as _, Sha256};

use super::{
    CARGO_LOCK, CARGO_TOML, DO_NOT_EDIT, LIB_RS, Locked, RustDirs, RustOptions,
    cargo::Cargo,
    files::HomeManifest,
    lock_file,
    output::{self, Compiled},
    outside::Home,
    project::{RustPackage, complete},
    read, read_toml, relative, resolve_inside, slashes, write, write_inside,
};
use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    native_link::{self, ExtraLinkInputs, NativeOutputKind},
};

/// Compiles `packages` for a program whose root package has its home at `home`.
/// `all` also has the packages that only their Rust uses.
pub(crate) fn build(
    packages: &[RustPackage],
    all: &[RustPackage],
    project: &Home,
    output_kind: NativeOutputKind,
    config: &NativeBuildConfig<'_>,
) -> Result<ExtraLinkInputs> {
    let started = Instant::now();
    let cargo = Cargo::find(config.rust)?;
    let manifest = complete(project)?;
    let home = &*project.dir;
    // Until Cargo is done: another baml would change the workspace under it.
    let workspace = Workspace::open(home, &manifest, config.rust.strict)?;
    let program = workspace.add(packages, config.rust.strict)?;
    workspace.write_root(&manifest)?;
    lock(&cargo, home, &manifest, &workspace.dir, config.rust.locked)?;

    let triple = config.target_triple;
    let is_cross = triple != native_link::host_target_triple();
    if is_cross {
        cargo.add_target(triple)?;
    }
    let profile = match config.profile {
        NativeBuildProfile::Dev => "dev",
        NativeBuildProfile::Release => "release",
    };
    let run = |with_all: bool| -> Result<Output> {
        let command = || {
            let mut command = cargo.command(&workspace.dir);
            command.args(["build", "--lib", "--message-format=json-render-diagnostics"]);
            command.args(["--package", &program.name]);
            if with_all {
                command.args(["--package", ALL]);
            }
            shared_args(&mut command, home, profile, triple, &workspace.profiles);
            if config.rust.locked {
                command.arg("--locked");
            }
            if is_cross && triple != native_link::WASM_TARGET_TRIPLE {
                set_linker(&mut command, triple);
            }
            if output_kind == NativeOutputKind::SharedLibrary && native_link::is_linux(triple) {
                let flags = [RUSTFLAGS, "-Crelocation-model=pic"].join("\x1f");
                command.env("CARGO_ENCODED_RUSTFLAGS", flags);
            }
            command
        };
        cargo.run(command, output::run_with_progress)
    };
    let mut output = run(true)?;
    let mut with_all = true;
    if !output.status.success() {
        // The Rust of a package that this program does not use may not
        // compile. Then this program gets libraries of its own.
        output = run(false)?;
        with_all = false;
    }
    if !output.status.success() {
        let stderr = output::without_progress(&String::from_utf8_lossy(&output.stderr));
        let hint = is_cross
            .then(|| cross_c_compiler_hint(triple, &stderr))
            .flatten()
            .map(|hint| format!("\n{hint}"))
            .unwrap_or_default();
        let outside = outside_hint(all, home, &stderr);
        bail!(
            "the Rust code does not compile\n\n{}{hint}{outside}",
            stderr.trim()
        );
    }
    // The other packages' build scripts must not change where the linker
    // looks for this program's native libraries.
    let used = if with_all {
        Some(dependencies_of(
            &cargo,
            &workspace.dir,
            &program.name,
            triple,
            config.rust.locked,
        )?)
    } else {
        None
    };
    let compiled = Compiled::read(&output, &program.name, used.as_ref())?;
    if compiled.new_crates > 0 {
        config.reporter.spin(
            "Compiled",
            format!(
                "{} Rust crate{} in {:.1}s",
                compiled.new_crates,
                if compiled.new_crates == 1 { "" } else { "s" },
                started.elapsed().as_secs_f64()
            ),
        );
    }
    Ok(compiled.link)
}

/// Runs `cargo check` on the Rust that the users of `packages` wrote.
pub(crate) fn check(packages: &[RustPackage], home: &Home, options: RustOptions) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let cargo = Cargo::find(options)?;
    let ids: Vec<String> = packages.iter().map(package_id).collect::<Result<_>>()?;
    let manifest = HomeManifest::read(&home.dir)?;
    let user_crates = Connectors::on_disk(&home.dir)?.user_crates();
    let profiles = profiles(manifest.table.get("profile"), &user_crates)?;
    let host = native_link::host_target_triple();
    let command = || {
        let mut command = cargo.command(&home.dir);
        command.args(["check", "--quiet"]);
        // What `baml test --native` compiles for this computer can be used
        // again, and the other way round.
        shared_args(&mut command, &home.dir, "dev", &host, &profiles);
        if console::colors_enabled_stderr() {
            command.args(["--color", "always"]);
        }
        if options.locked {
            command.arg("--locked");
        }
        for (package, id) in packages.iter().zip(&ids) {
            command.args(["--package", id]);
            if options.strict {
                let types = types_crate_name(&package.name);
                command.args(["--features", &format!("{types}/{STRICT_FEATURE}")]);
            }
        }
        command
    };
    let output = cargo.run(command, |mut command| command.output())?;
    let messages = String::from_utf8_lossy(&output.stderr);
    if !messages.trim().is_empty() {
        #[expect(clippy::print_stderr, reason = "the messages of the Rust compiler")]
        {
            eprintln!("{}", messages.trim_end());
        }
    }
    if !output.status.success() {
        bail!("the Rust code does not compile");
    }
    Ok(())
}

/// The package's own crate for `cargo --package`. Its name alone could also mean
/// a library that it uses.
fn package_id(package: &RustPackage) -> Result<String> {
    let url = url::Url::from_file_path(&package.dir)
        .map_err(|()| anyhow!("{} is not an absolute path", package.dir.display()))?;
    Ok(format!("path+{url}#{}", package.crate_name))
}

// ── The connectors ───────────────────────────────────────────────────────────

/// The connectors crates that baml wrote for the packages of a project, in the
/// order of their folders. Baml writes one when it looks at a package.
struct Connectors(Vec<Connector>);

struct Connector {
    dir: PathBuf,
    /// The name of the package's own crate.
    user_crate: String,
}

impl Connectors {
    fn on_disk(home: &Path) -> Result<Self> {
        let folder = RustDirs::of(home).generated();
        let mut connectors = Vec::new();
        for dir in crates_in(&folder)? {
            let manifest = read_toml(&dir.join(CARGO_TOML))?;
            let user_crate = manifest
                .get("dependencies")
                .and_then(|dependencies| dependencies.get(USER_CRATE)?.get("package")?.as_str());
            if let Some(user_crate) = user_crate {
                connectors.push(Connector {
                    dir,
                    user_crate: user_crate.to_owned(),
                });
            }
        }
        Ok(Self(connectors))
    }

    /// The crates of the users, which get the incremental cache in every
    /// command, so that each command can use what another one compiled.
    fn user_crates(&self) -> Vec<String> {
        let mut names: Vec<String> = self.0.iter().map(|c| c.user_crate.clone()).collect();
        names.sort();
        names.dedup();
        names
    }
}

/// What the connectors call the package's own crate.
const USER_CRATE: &str = "user_crate";

/// The folders in `folder` with a `Cargo.toml` that baml wrote, by name.
fn crates_in(folder: &Path) -> Result<Vec<PathBuf>> {
    if !folder.is_dir() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(folder).and_then(Iterator::collect::<std::io::Result<Vec<_>>>);
    let entries = entries.with_context(|| format!("cannot read {}", folder.display()))?;
    let mut crates: Vec<PathBuf> = entries
        .iter()
        .map(fs::DirEntry::path)
        .filter(|path| is_ours(path))
        .collect();
    crates.sort();
    Ok(crates)
}

fn is_ours(dir: &Path) -> bool {
    fs::read_to_string(dir.join(CARGO_TOML))
        .is_ok_and(|text| text.starts_with(&format!("# {DO_NOT_EDIT}")))
}

// ── The workspace ────────────────────────────────────────────────────────────

/// The crate that depends on the connectors of every package.
const ALL: &str = "program_all";

/// `.baml/rust/program/`, which no other baml changes while this is alive.
struct Workspace {
    dir: PathBuf,
    home: PathBuf,
    /// Its `[profile]`.
    profiles: toml::Table,
    connectors: Connectors,
    lock: Locked,
}

/// What a folder in the workspace is.
enum Member {
    /// A crate that baml finished writing, and that Cargo can load.
    Ready,
    /// A crate that baml wrote, which Cargo cannot load: its packages are gone,
    /// a baml stopped writing it, or an older baml wrote it.
    Old,
    /// Something that baml did not write. It stays, and is no member.
    Unknown,
}

impl Workspace {
    /// Writes `program_all`.
    fn open(home: &Path, manifest: &HomeManifest, strict: bool) -> Result<Self> {
        let dirs = RustDirs::of(home);
        let lock = lock_file(home, &dirs.rust().join("program.lock"))?;
        // Before anything is deleted: a link from there out of the project
        // would make baml delete outside it.
        let dir = resolve_inside(home, &dirs.programs())?;
        let connectors = Connectors::on_disk(home)?;
        let profiles = profiles(manifest.table.get("profile"), &connectors.user_crates())?;
        let workspace = Self {
            dir,
            home: home.to_path_buf(),
            profiles,
            connectors,
            lock,
        };
        let every: Vec<&Path> = workspace.connectors.0.iter().map(|c| &*c.dir).collect();
        workspace.write_crate(ALL, "lib", &every, strict)?;
        Ok(workspace)
    }

    /// Writes the crate for this combination of packages.
    fn add(&self, packages: &[RustPackage], strict: bool) -> Result<Program> {
        check_names(packages)?;
        // The same packages in another order are the same program.
        let mut connectors: Vec<PathBuf> = packages.iter().map(RustPackage::connectors).collect();
        connectors.sort();
        connectors.dedup();
        let mut id = Sha256::new();
        for folder in &connectors {
            id.update(slashes(&relative(&self.home, folder)));
            id.update([0]);
        }
        id.update([u8::from(strict)]);
        let name = format!("program_{}", hex::encode(&id.finalize()[..8]));
        let connectors: Vec<&Path> = connectors.iter().map(PathBuf::as_path).collect();
        self.write_crate(&name, "staticlib", &connectors, strict)?;
        Ok(Program { name })
    }

    /// Writes a member `name` that depends on the connectors crates in
    /// `connectors`.
    fn write_crate(
        &self,
        name: &str,
        crate_type: &str,
        connectors: &[&Path],
        strict: bool,
    ) -> Result<()> {
        let dir = self.dir.join(name);
        let features = if strict { vec![STRICT_FEATURE] } else { vec![] };
        let mut code = format!("// {DO_NOT_EDIT}\n\n");
        let mut dependencies = toml::Table::new();
        for folder in connectors {
            let crate_name = folder.file_name().expect("the connectors have a folder");
            let crate_name = crate_name.to_string_lossy();
            code.push_str(&format!("extern crate {crate_name};\n"));
            let mut source = toml::Table::new();
            source.insert("path".into(), slashes(&relative(&dir, folder)).into());
            source.insert("features".into(), features.clone().into());
            dependencies.insert(crate_name.into_owned(), source.into());
        }
        let name = name.to_owned();
        let crate_type = crate_type.to_owned();
        let mut file = toml::toml! {
            [package]
            name = name
            version = "0.0.0"
            edition = "2024"
            publish = false

            [lib]
            crate-type = [crate_type]
        };
        file.insert("dependencies".into(), dependencies.into());
        let file = format!("# {DO_NOT_EDIT}\n{}", toml::to_string(&file)?);
        // The `Cargo.toml` last: with it, the crate is finished and baml's.
        write_inside(&self.home, &dir.join("src").join(LIB_RS), &code)?;
        write_inside(&self.home, &dir.join(CARGO_TOML), &file)
    }

    /// Writes the root `Cargo.toml`, whose members are the crates that baml
    /// finished. Deletes those that Cargo cannot load, if no other baml can
    /// be writing them now.
    fn write_root(&self, manifest: &HomeManifest) -> Result<()> {
        let entries = fs::read_dir(&self.dir)
            .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
            .with_context(|| format!("cannot read {}", self.dir.display()))?;
        let mut members = Vec::new();
        for entry in entries {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            match member(&dir)? {
                Member::Ready => members.push(entry.file_name().to_string_lossy().into_owned()),
                Member::Old if self.lock.held => fs::remove_dir_all(&dir)
                    .with_context(|| format!("cannot delete {}", dir.display()))?,
                Member::Old | Member::Unknown => {}
            }
        }
        members.sort();
        let mut file = toml::toml! {
            [workspace]
            resolver = "3"
        };
        let workspace = file["workspace"].as_table_mut().expect("it is a table");
        workspace.insert("members".into(), members.into());
        file.insert("profile".into(), self.profiles.clone().into());
        if let Some(patch) = manifest.table.get("patch") {
            file.insert("patch".into(), with_absolute_paths(patch, &self.home));
        }
        let file = format!("# {DO_NOT_EDIT}\n{}", toml::to_string(&file)?);
        write_inside(&self.home, &self.dir.join(CARGO_TOML), &file)
    }
}

/// What the folder `dir` in the workspace is.
fn member(dir: &Path) -> Result<Member> {
    if !is_ours(dir) {
        return Ok(Member::Unknown);
    }
    let is_program = dir
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("program_"));
    if !is_program || !dir.join("src").join(LIB_RS).is_file() {
        return Ok(Member::Old);
    }
    let Ok(manifest) = read(&dir.join(CARGO_TOML))?.parse::<toml::Table>() else {
        return Ok(Member::Old);
    };
    let paths = manifest
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(_, source)| source.get("path")?.as_str());
    let mut paths = paths.map(|path| dir.join(path).join(CARGO_TOML));
    Ok(if paths.all(|path| path.is_file()) {
        Member::Ready
    } else {
        Member::Old
    })
}

/// The crate of one program, which everything is packed into.
struct Program {
    /// Has the id too, because Cargo puts the libraries of all programs in one
    /// folder and other programs may be built at the same time.
    name: String,
}

/// The crates that the crate `name` of the workspace at `dir` is linked with on
/// `triple`, as Cargo names them in its messages.
fn dependencies_of(
    cargo: &Cargo,
    dir: &Path,
    name: &str,
    triple: &str,
    locked: bool,
) -> Result<HashSet<String>> {
    let command = || {
        let mut command = cargo.command(dir);
        command.args([
            "metadata",
            "--format-version",
            "1",
            "--filter-platform",
            triple,
        ]);
        if locked {
            command.arg("--locked");
        }
        command
    };
    let output = cargo.run(command, |mut command| command.output())?;
    if !output.status.success() {
        bail!(
            "cannot read the Rust libraries of {}\n\n{}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).context("cannot read `cargo metadata`")?;
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    let packages = metadata["packages"].as_array().into_iter().flatten();
    let root = packages
        .filter(|package| package["name"] == name)
        .find_map(|package| text(&package["id"]))
        .with_context(|| format!("Cargo does not know the crate `{name}`"))?;
    let nodes: HashMap<String, &serde_json::Value> = metadata["resolve"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| Some((text(&node["id"])?, node)))
        .collect();
    let mut used = HashSet::from([root.clone()]);
    let mut next = vec![root];
    while let Some(id) = next.pop() {
        let deps = nodes.get(&id).and_then(|node| node["deps"].as_array());
        for dep in deps.into_iter().flatten() {
            // Not build scripts and tests: those are not linked.
            let kinds = dep["dep_kinds"].as_array().into_iter().flatten();
            let is_linked = kinds.clone().any(|kind| kind["kind"].is_null());
            if let Some(dep) = text(&dep["pkg"]).filter(|_| is_linked)
                && used.insert(dep.clone())
            {
                next.push(dep);
            }
        }
    }
    Ok(used)
}

fn check_names(packages: &[RustPackage]) -> Result<()> {
    for (index, package) in packages.iter().enumerate() {
        let mut before = packages[..index].iter();
        if let Some(other) =
            before.find(|other| other.name == package.name && other.suffix == package.suffix)
        {
            bail!(
                "two packages of this program are both named `{}`, so their Rust cannot be in one \
                 program: {} and {}",
                package.name,
                other.dir.display(),
                package.dir.display()
            );
        }
    }
    Ok(())
}

/// Makes the static library of a program say what it has to be linked with.
/// Other crates print nothing.
const RUSTFLAGS: &str = "--print=native-static-libs";

/// What every command of baml passes to Cargo for the Rust of the project at
/// `home`, so that Cargo can use what another one compiled: `build.rs`
/// scripts run once. Cargo uses again only what it compiled with the same
/// settings, for the same target.
fn shared_args(
    command: &mut Command,
    home: &Path,
    profile: &str,
    triple: &str,
    profiles: &toml::Table,
) {
    let panic = if triple == native_link::WASM_TARGET_TRIPLE {
        "abort"
    } else {
        "unwind"
    };
    command
        .args(["--profile", profile, "--target", triple, "--target-dir"])
        .arg(RustDirs::of(home).target())
        // Native runtimes catch Rust panics; the wasm runtime is built with
        // `panic = "abort"`, and Rust linked with it has to match.
        .args(["--config", &format!("profile.{profile}.panic=\"{panic}\"")])
        .args(["--config", &format!("profile.{profile}.lto=false")])
        // For the crates of `triple`. Cargo gives them to build scripts too,
        // and runs a script again for other flags.
        .env("CARGO_ENCODED_RUSTFLAGS", RUSTFLAGS);
    // The settings of each crate in [`profiles`]. Only the `Cargo.toml` of the
    // programs has them.
    let packages = profiles
        .get(profile)
        .and_then(|settings| settings.get("package"))
        .and_then(toml::Value::as_table);
    for (name, settings) in packages.into_iter().flatten() {
        let name = toml::Value::String(name.clone());
        for (key, value) in settings.as_table().into_iter().flatten() {
            let setting = format!("profile.{profile}.package.{name}.{key}={value}");
            command.args(["--config", &setting]);
        }
    }
}

/// The user's profiles, where libraries have no debug info and no incremental
/// cache unless they say so. Both take a lot of disk space.
fn profiles(own: Option<&toml::Value>, user_crates: &[String]) -> Result<toml::Table> {
    let mut profiles = match own {
        Some(profiles) => profiles
            .as_table()
            .context("`profile` is not a table")?
            .clone(),
        None => toml::Table::new(),
    };
    let packages = subtable(subtable(&mut profiles, "dev")?, "package")?;
    let libraries = subtable(packages, "*")?;
    libraries.entry("debug").or_insert(false.into());
    libraries.entry("incremental").or_insert(false.into());
    for name in user_crates {
        subtable(packages, name)?
            .entry("incremental")
            .or_insert(true.into());
    }
    Ok(profiles)
}

/// The table at `key`, which is created if it is missing.
fn subtable<'t>(table: &'t mut toml::Table, key: &str) -> Result<&'t mut toml::Table> {
    table
        .entry(key)
        .or_insert_with(|| toml::Table::new().into())
        .as_table_mut()
        .with_context(|| format!("`{key}` in `[profile]` is not a table"))
}

/// `[patch]`, for a `Cargo.toml` in another folder.
fn with_absolute_paths(patch: &toml::Value, home: &Path) -> toml::Value {
    let mut patch = patch.clone();
    let sources = patch.as_table_mut().into_iter().flatten();
    let libraries = sources.filter_map(|(_, source)| source.as_table_mut());
    for (_, library) in libraries.flatten() {
        if let Some(toml::Value::String(path)) = library.get_mut("path") {
            *path = slashes(&home.join(&*path));
        }
    }
    patch
}

/// Says which of the packages in an error are not the user's to fix.
fn outside_hint(packages: &[RustPackage], home: &Path, stderr: &str) -> String {
    let stderr = stderr.replace('\\', "/");
    let is_named = |package: &&RustPackage| {
        let folder = suffixed(&package.name, package.suffix.as_deref());
        package.suffix.is_some() && RustDirs::names_outside(&stderr, &folder)
    };
    let outside = packages.iter().filter(is_named).map(|package| {
        format!(
            "\n\n`{}` is outside this project, in {}. Its author has to fix it",
            package.name,
            relative(home, &package.dir).display()
        )
    });
    outside.collect()
}

/// Makes the program use the library versions of the project's `Cargo.lock`.
fn lock(
    cargo: &Cargo,
    home: &Path,
    manifest: &HomeManifest,
    program: &Path,
    locked: bool,
) -> Result<()> {
    let versions = if manifest.generated.is_empty() {
        lock_without_rust(cargo, home, locked)?
    } else {
        complete_lockfile(cargo, home, locked)?;
        read(&home.join(CARGO_LOCK))?
    };
    copy_lockfile(&versions, program)?;
    if locked {
        // The copy never has the program's own crates at first, so `--locked`
        // works only after Cargo has added them. Nothing else may be new.
        complete_lockfile(cargo, program, false)?;
        let added = added_libraries(&versions, &read(&program.join(CARGO_LOCK))?)?;
        if !added.is_empty() {
            bail!(
                "`--locked` is set, and the program needs Rust libraries that are not in {}: {}",
                home.join(CARGO_LOCK).display(),
                added.join(", ")
            );
        }
    }
    Ok(())
}

/// The `Cargo.lock` of a project that has no Rust, but uses packages that do.
/// Cargo cannot write it, because there is no `Cargo.toml` for it.
fn lock_without_rust(cargo: &Cargo, home: &Path, locked: bool) -> Result<String> {
    let path = home.join(CARGO_LOCK);
    let before = if path.is_file() {
        read(&path)?
    } else {
        "version = 4\n".to_owned()
    };
    let versions = RustDirs::of(home).versions();
    copy_lockfile(&before, &versions)?;
    complete_lockfile(cargo, &versions, false)?;
    let after = only_libraries(&read(&versions.join(CARGO_LOCK))?);
    if home.join(CARGO_TOML).is_file() {
        // The lockfile is of something else, so baml leaves it alone. It still
        // has to have every library for `--locked`.
        let added = added_libraries(&before, &after)?;
        if locked && !added.is_empty() {
            let more = match added.len() {
                ..=3 => String::new(),
                n => format!(" and {} more", n - 3),
            };
            bail!(
                "`--locked` is set, and the program needs Rust libraries that are not in {}: \
                 {}{more}. baml does not change that file, because the {CARGO_TOML} next to it \
                 has nothing to do with BAML",
                path.display(),
                added[..added.len().min(3)].join(", ")
            );
        }
        return Ok(after);
    }
    if after != before {
        if locked {
            bail!(
                "`--locked` is set, and {} would have to change",
                path.display()
            );
        }
        write_inside(home, &path, &after)?;
    }
    Ok(after)
}

/// A lockfile without the crates that are folders, such as those that baml
/// writes.
fn only_libraries(lockfile: &str) -> String {
    const PACKAGE: &str = "[[package]]\n";
    let mut parts = lockfile.split(PACKAGE);
    let start = parts.next().unwrap_or_default().to_owned();
    let mut libraries = start;
    for part in parts.filter(|part| part.contains("\nsource = ")) {
        libraries.push_str(PACKAGE);
        libraries.push_str(part.trim_end());
        libraries.push_str("\n\n");
    }
    libraries.truncate(libraries.trim_end().len());
    libraries.push('\n');
    libraries
}

/// Adds what is missing to the `Cargo.lock` in `dir`, as Cargo would in a build.
/// With `locked`, stops if anything is.
fn complete_lockfile(cargo: &Cargo, dir: &Path, locked: bool) -> Result<()> {
    let command = || {
        let mut command = cargo.command(dir);
        command.args(["update", "--workspace", "--quiet"]);
        if locked {
            command.arg("--locked");
        }
        command
    };
    let output = cargo.run(command, |mut command| command.output())?;
    if !output.status.success() {
        bail!(
            "cannot find versions for the Rust libraries of {}\n\n{}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Starts the program's `Cargo.lock` with `versions`, the project's. Cargo adds
/// the program's own crates to it, so what was copied is remembered next to it.
fn copy_lockfile(versions: &str, program: &Path) -> Result<()> {
    let lockfile = program.join(CARGO_LOCK);
    let copied = program.join("copied.lock");
    if !lockfile.is_file() || std::fs::read_to_string(&copied).ok().as_deref() != Some(versions) {
        write(&lockfile, versions)?;
        write(&copied, versions)?;
    }
    Ok(())
}

/// The downloaded libraries in the lockfile `program` that are not the same in
/// the lockfile `project`.
fn added_libraries(project: &str, program: &str) -> Result<Vec<String>> {
    let libraries = |lockfile: &str| -> Result<Vec<[String; 4]>> {
        let lockfile: toml::Table = lockfile.parse().context("cannot read a `Cargo.lock`")?;
        let packages = lockfile.get("package").and_then(toml::Value::as_array);
        let text = |package: &toml::Value, key| {
            let value = package.get(key).and_then(toml::Value::as_str);
            value.unwrap_or_default().to_owned()
        };
        Ok(packages
            .into_iter()
            .flatten()
            .filter(|package| package.get("source").is_some())
            .map(|package| ["name", "version", "source", "checksum"].map(|key| text(package, key)))
            .collect())
    };
    let known = libraries(project)?;
    Ok(libraries(program)?
        .into_iter()
        .filter(|library| !known.contains(library))
        .map(|[name, version, ..]| format!("{name} {version}"))
        .collect())
}

// ── Other platforms ──────────────────────────────────────────────────────────

/// Links build scripts' test programs for `triple` with baml's own linker,
/// unless the user has chosen one.
fn set_linker(command: &mut Command, triple: &str) {
    let name = format!("{}_LINKER", cargo_target_env_prefix(triple));
    if native_link::non_empty_os_var(&name).is_none()
        && native_link::is_linux(triple)
        && let Ok(lld) = native_link::resolve_baml_lld()
    {
        command.env(name, lld);
    }
}

/// Compute Cargo's target-specific env var prefix for `target_triple`, e.g.
/// `x86_64-unknown-linux-musl` -> `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL`.
fn cargo_target_env_prefix(target_triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        target_triple.to_ascii_uppercase().replace('-', "_")
    )
}

fn cross_c_compiler_hint(target_triple: &str, stderr: &str) -> Option<String> {
    let missing_c_tool = stderr.contains("failed to find tool")
        || stderr.contains("ToolNotFound")
        || (stderr.contains("cc::Build") && stderr.contains("not found"));
    if !missing_c_tool {
        return None;
    }
    let cc_var = format!("CC_{}", target_triple.replace('-', "_"));
    let zig_target = target_triple.replace("-unknown-", "-");
    Some(format!(
        "hint: a Rust dependency compiles C/C++ code for `{target_triple}` via `cc`, \
         which requires a cross C compiler. Install the target cross-compiler (e.g. \
         `{target_triple}-gcc`) or set `{cc_var}=\"zig cc -target {zig_target}\"` \
         (target-scoped so host build scripts and proc-macros keep using the host compiler)."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_c_compiler_hint_triggers_only_for_missing_cc_tool() {
        let hint = cross_c_compiler_hint(
            "aarch64-unknown-linux-gnu",
            "error occurred in cc-rs: failed to find tool \"aarch64-linux-gnu-gcc\": No such file",
        )
        .expect("should produce hint");
        assert!(hint.contains("CC_aarch64_unknown_linux_gnu"), "{hint}");
        assert!(hint.contains("zig cc -target aarch64-linux-gnu"), "{hint}");
        assert_eq!(
            cross_c_compiler_hint(
                "aarch64-unknown-linux-gnu",
                "error[E0308]: mismatched types"
            ),
            None
        );
    }

    #[test]
    fn a_program_starts_with_the_lockfile_of_the_project() {
        let program = tempfile::tempdir().unwrap();
        let lockfile = program.path().join(CARGO_LOCK);
        copy_lockfile("one", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "one");

        write(&lockfile, "one and the program").unwrap();
        copy_lockfile("one", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "one and the program");

        std::fs::remove_file(&lockfile).unwrap();
        copy_lockfile("one", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "one");

        copy_lockfile("two", program.path()).unwrap();
        assert_eq!(read(&lockfile).unwrap(), "two");
    }

    #[test]
    fn only_downloaded_libraries_count_as_added() {
        let library = |name: &str, version: &str| {
            format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
                 source = \"registry+https://example.com\"\nchecksum = \"{version}\"\n"
            )
        };
        let project = library("serde", "1.0.0") + &library("itoa", "1.0.0");
        let own = "[[package]]\nname = \"program_1\"\nversion = \"0.0.0\"\n";
        let same = library("serde", "1.0.0") + own;
        assert!(added_libraries(&project, &same).unwrap().is_empty());

        let other = library("serde", "1.0.1") + own + &library("ryu", "1.0.0");
        let added = added_libraries(&project, &other).unwrap();
        assert_eq!(added, ["serde 1.0.1", "ryu 1.0.0"]);
    }

    #[test]
    fn cargo_target_env_prefix_formats_triples_for_cargo() {
        assert_eq!(
            cargo_target_env_prefix("x86_64-unknown-linux-musl"),
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL"
        );
        assert_eq!(
            cargo_target_env_prefix("aarch64-unknown-linux-gnu"),
            "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU"
        );
    }
}
