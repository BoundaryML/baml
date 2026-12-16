//! Where a project's Rust is, and the files that baml writes for it.
//!
//! The *home* of a package is the top of its workspace, or the package itself
//! if it is in none. It has the Cargo workspace:
//!
//! ```text
//! Cargo.toml                  created once
//! rust-toolchain.toml         created once
//! packages/auth/Cargo.toml    created once
//! packages/auth/baml_src/lib.rs   created once
//! .baml/rust/generated/       baml_auth and connectors_auth, always up to date
//! .baml/rust/program/         what `native_build` compiles
//! ```

use std::{
    ffi::OsStr,
    fs,
    path::{Component, Path, PathBuf},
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
use baml_rust_workspace::{
    RuntimeDepSpec,
    package::{GeneratedCrate, Locations, connectors_crate_name, types_crate_name},
    write_file_if_changed_atomic,
};

use crate::{
    native_link::{self, ToolchainEnv},
    rust_build::RUST_VERSION,
    rust_package,
};

/// The folder for everything that baml writes about Rust. Git ignores it.
const RUST_DIR: &str = ".baml/rust";
const CARGO_TOML: &str = "Cargo.toml";
const LIB_RS: &str = "lib.rs";
const TOOLCHAIN_TOML: &str = "rust-toolchain.toml";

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
    pub(crate) fn connectors(&self) -> PathBuf {
        generated_dir(&self.home).join(connectors_crate_name(&self.name))
    }
}

/// The folder where baml builds the Rust of the project at `home`.
pub(crate) fn rust_dir(home: &Path) -> PathBuf {
    home.join(RUST_DIR)
}

fn generated_dir(home: &Path) -> PathBuf {
    rust_dir(home).join("generated")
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
    all.into_iter()
        .filter_map(|package| sync(db, package).transpose())
        .collect()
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
    let own_manifest = Manifest::of_package(&dir)?;
    if !may_have_rust && own_manifest.is_none() {
        return Ok(None);
    }
    let bcu: Arc<BcuModule> = lower_package_local(db, root, OptLevel::Zero)
        .as_ref()
        .map_err(|error| anyhow!("cannot compile `{}`: {error}", dir.display()))?
        .clone();
    let has_rust = bcu.has_rust();
    // The user's `Cargo.toml` refers to the generated crate, so that has to
    // stay after the last Rust function is gone.
    if !has_rust && own_manifest.is_none() {
        return Ok(None);
    }

    let Some(name) = root.claim(db).name.clone() else {
        bail!(
            "Rust functions need a package. Run `baml init` in `{}` to create a `baml.toml`",
            dir.display()
        );
    };
    if own_manifest.is_none() && dir.join(CARGO_TOML).exists() {
        bail!(
            "{} is for another Rust crate. Move the BAML package to a folder of its own, where \
             baml can create its `Cargo.toml`",
            dir.join(CARGO_TOML).display()
        );
    }
    let home = home_of(&dir);
    let mut package = RustPackage {
        crate_name: own_manifest
            .as_ref()
            .map_or_else(|| name.clone(), |manifest| manifest.name.clone()),
        dir,
        home,
        name,
        created: Vec::new(),
    };
    check_toolchain(&package.home)?;

    let generated = generated_dir(&package.home);
    let locations = Locations {
        runtime: resolve_rust_sdk()?,
        user_crate: relative(&package.connectors(), &package.dir),
        user_crate_name: package.crate_name.clone(),
        types_crate: Path::new("..").join(types_crate_name(&package.name)),
    };
    let crates = rust_package::generate(
        db,
        root,
        &package.name,
        &bcu,
        rust_files(&project_source_root(&package.dir))?,
        &locations,
    )?;
    ignore_generated_files(&package.home)?;
    write_crate(&generated, &crates.types)?;
    write_crate(&generated, &crates.connectors)?;
    create_missing_files(&mut package, &crates.starter)?;
    Ok(Some(package))
}

// ── Generated files ──────────────────────────────────────────────────────────

/// Writes only what changed, so that Cargo does not compile it again.
fn write_crate(generated: &Path, krate: &GeneratedCrate) -> Result<()> {
    let dir = generated.join(&krate.name);
    for (path, text) in &krate.files {
        write(&dir.join(path), text)?;
    }
    Ok(())
}

pub(crate) fn write(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().expect("a file is in a folder");
    fs::create_dir_all(folder)
        .with_context(|| format!("cannot create the folder {}", folder.display()))?;
    write_file_if_changed_atomic(path, text)
        .with_context(|| format!("cannot write {}", path.display()))
}

fn ignore_generated_files(home: &Path) -> Result<()> {
    let path = home.join(".baml/.gitignore");
    if path.exists() {
        return Ok(());
    }
    write(&path, "*\n")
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

// ── Files that are created once ──────────────────────────────────────────────

/// Creates the files of the package's own crate that are not there yet, and
/// lists the package in the root `Cargo.toml` of a workspace.
fn create_missing_files(package: &mut RustPackage, starter: &str) -> Result<()> {
    let is_in_workspace = package.home != package.dir;
    let types = types_crate_name(&package.name);
    let mut create = |path: PathBuf, text: &str| -> Result<()> {
        if !path.exists() {
            write(&path, text)?;
            package.created.push(path);
        }
        Ok(())
    };
    if is_in_workspace {
        let member = relative(&package.home, &package.dir);
        let root = package.home.join(CARGO_TOML);
        create(root.clone(), WORKSPACE_MANIFEST)?;
        let text = read(&root)?;
        let listed = list_in_workspace(&text, &slashes(&member), &types)
            .with_context(|| format!("cannot add `{}` to {}", package.name, root.display()))?;
        if listed != text {
            write(&root, &listed)?;
        }
    }
    create(package.home.join(TOOLCHAIN_TOML), &toolchain_toml())?;
    create(
        package.dir.join(CARGO_TOML),
        &package_manifest(&package.crate_name, &types, is_in_workspace),
    )?;
    create(project_source_root(&package.dir).join(LIB_RS), starter)
}

const WORKSPACE_MANIFEST: &str = "\
[workspace]
resolver = \"3\"
members = []

[workspace.dependencies]

[workspace.lints.rust]
refining_impl_trait = \"allow\"
";

fn package_manifest(name: &str, types: &str, is_in_workspace: bool) -> String {
    let mut out = format!(
        "[package]\n\
         name = \"{name}\"\n\
         version = \"0.0.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         \n\
         [lib]\n\
         path = \"baml_src/lib.rs\"\n\
         \n"
    );
    if is_in_workspace {
        out.push_str(&format!(
            "[dependencies]\n\
             {types} = {{ workspace = true }}\n\
             \n\
             [lints]\n\
             workspace = true\n"
        ));
    } else {
        out.push_str(&format!(
            "[workspace] # keeps Cargo from looking for one in a parent folder\n\
             \n\
             [dependencies]\n\
             {types} = {{ path = \"{RUST_DIR}/generated/{types}\" }}\n\
             \n\
             [lints.rust]\n\
             refining_impl_trait = \"allow\"\n"
        ));
    }
    out
}

fn toolchain_toml() -> String {
    format!(
        "[toolchain]\n\
         channel = \"{}\"\n\
         components = [\"clippy\", \"rust-analyzer\", \"rustfmt\"]\n",
        RUST_VERSION
    )
}

/// Adds a package to the root `Cargo.toml` if it is not there. Everything else
/// in the file stays as it is.
fn list_in_workspace(text: &str, member: &str, types: &str) -> Result<String> {
    let mut document: toml_edit::DocumentMut = text.parse()?;
    let workspace = document
        .entry("workspace")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("`workspace` is not a table")?;
    let members = workspace
        .entry("members")
        .or_insert_with(|| toml_edit::value(toml_edit::Array::new()))
        .as_array_mut()
        .context("`workspace.members` is not a list")?;
    if !members.iter().any(|item| item.as_str() == Some(member)) {
        members.push(member);
    }
    let dependencies = workspace
        .entry("dependencies")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("`workspace.dependencies` is not a table")?;
    if !dependencies.contains_key(types) {
        let mut source = toml_edit::InlineTable::new();
        source.insert("path", format!("{RUST_DIR}/generated/{types}").into());
        dependencies.insert(types, toml_edit::value(source));
    }
    Ok(document.to_string())
}

/// The parts of a package's `Cargo.toml` that baml has to know.
struct Manifest {
    name: String,
}

impl Manifest {
    /// Reads the `Cargo.toml` next to a package's `baml.toml`. `None` if there
    /// is none.
    ///
    /// # Errors
    /// If it is for something else, such as an app that has BAML added to it.
    fn of_package(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(CARGO_TOML);
        if !path.is_file() {
            return Ok(None);
        }
        let manifest: toml::Table = read(&path)?
            .parse()
            .with_context(|| format!("cannot read {}", path.display()))?;
        let text = |table: &str, key: &str| manifest.get(table)?.get(key)?.as_str();
        match (text("package", "name"), text("lib", "path")) {
            (Some(name), Some("baml_src/lib.rs")) => Ok(Some(Self {
                name: name.to_owned(),
            })),
            _ => Ok(None),
        }
    }
}

// ── Checks ───────────────────────────────────────────────────────────────────

/// Stops if the project asks for another Rust version than this baml needs.
fn check_toolchain(home: &Path) -> Result<()> {
    let path = home.join(TOOLCHAIN_TOML);
    if !path.is_file() {
        return Ok(());
    }
    let toolchain: toml::Table = read(&path)?
        .parse()
        .with_context(|| format!("cannot read {}", path.display()))?;
    let channel = toolchain
        .get("toolchain")
        .and_then(|table| table.get("channel"))
        .and_then(toml::Value::as_str);
    if channel == Some(RUST_VERSION) {
        return Ok(());
    }
    bail!(
        "this version of baml needs Rust {RUST_VERSION}, and {} has {}. Change the line to:\n\n  \
         channel = \"{RUST_VERSION}\"\n",
        path.display(),
        channel.map_or_else(|| "no version".to_owned(), |channel| format!("`{channel}`")),
    );
}

// ── The support code ─────────────────────────────────────────────────────────

const RUST_SDK_DIR_ENV: &str = "BAML_RUST_SDK_DIR";

/// Finds `baml_native_rt`, which the generated crates depend on.
///
/// Resolution order:
/// 1. `BAML_RUST_SDK_DIR` environment variable
/// 2. `<toolchain_root>/rust/` across `$BAML_TOOLCHAIN_DIR`, `<exe_dir>/..`,
///    and `$BAML_HOME/toolchains/{<VER>,dev}`
/// 3. Local BAML repo checkout (`baml_language/`)
fn resolve_rust_sdk() -> Result<RuntimeDepSpec> {
    let env_dir = native_link::non_empty_os_var(RUST_SDK_DIR_ENV).map(PathBuf::from);
    let env = ToolchainEnv::from_process();
    let manifest_dir = option_env!("CARGO_MANIFEST_DIR").map(Path::new);
    resolve_rust_sdk_in(&env, env_dir.as_deref(), manifest_dir)
}

fn resolve_rust_sdk_in(
    env: &ToolchainEnv,
    env_dir: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Result<RuntimeDepSpec> {
    let mut searched = Vec::new();

    if let Some(dir) = env_dir {
        if let Some(sdk) = inspect_sdk_dir(dir) {
            return Ok(sdk);
        }
        anyhow::bail!(
            "Rust SDK directory `{}` (from `{RUST_SDK_DIR_ENV}`) does not contain \
             `baml_native_rt/Cargo.toml` or `crates/baml_native_rt/Cargo.toml`.",
            dir.display()
        );
    }
    searched.push(format!(
        "environment variable `{RUST_SDK_DIR_ENV}` (not set)"
    ));

    for (label, root) in env.toolchain_roots() {
        let rust_dir = root.join("rust");
        if let Some(sdk) = inspect_sdk_dir(&rust_dir) {
            return Ok(sdk);
        }
        searched.push(format!("{label} rust SDK (`{}`)", rust_dir.display()));
    }

    // Local BAML repo checkout fallback: walk ancestors of `exe_dir`, then
    // compile-time `CARGO_MANIFEST_DIR`.
    for start in env.exe_dir.as_deref().into_iter().chain(manifest_dir) {
        for ancestor in start.ancestors() {
            if let Some(sdk) = inspect_repo_checkout(ancestor) {
                return Ok(sdk);
            }
        }
    }

    let searched_list = native_link::format_searched(&searched);
    anyhow::bail!(
        "could not locate the BAML Rust SDK (`baml_native_rt`).\n\
         Searched:\n\
         {searched_list}\n\
         Install a BAML native toolchain or set `{RUST_SDK_DIR_ENV}` to a directory \
         containing `baml_native_rt/`."
    )
}

fn inspect_sdk_dir(dir: &Path) -> Option<RuntimeDepSpec> {
    if dir.join("baml_native_rt/Cargo.toml").is_file() {
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        // Absolute, because Cargo allows only one path to a crate in a build.
        return Some(RuntimeDepSpec::Path(canonical.join("baml_native_rt")));
    }
    inspect_repo_checkout(dir)
}

fn inspect_repo_checkout(dir: &Path) -> Option<RuntimeDepSpec> {
    let rt_dir = dir.join("crates/baml_native_rt");
    if rt_dir.join("Cargo.toml").is_file() {
        let canonical_rt = fs::canonicalize(&rt_dir).unwrap_or(rt_dir);
        return Some(RuntimeDepSpec::Path(canonical_rt));
    }
    None
}

// ── Paths ────────────────────────────────────────────────────────────────────

pub(crate) fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

/// The path from the folder `from` to `to`, which are both absolute.
pub(crate) fn relative(from: &Path, to: &Path) -> PathBuf {
    let shared = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        // Another drive on Windows.
        return to.to_path_buf();
    }
    let up = from.components().skip(shared).map(|_| Component::ParentDir);
    up.chain(to.components().skip(shared)).collect()
}

/// A path for a TOML file, which has `/` on Windows too.
pub(crate) fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_rust_sdk_uses_one_absolute_path_for_standalone_and_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let standalone = tmp.path().join("sdk_rust");
        fs::create_dir_all(standalone.join("baml_native_rt")).unwrap();
        fs::write(
            standalone.join("baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let empty_env = ToolchainEnv::default();
        let sdk = resolve_rust_sdk_in(&empty_env, Some(&standalone), None).unwrap();
        assert_eq!(
            sdk,
            RuntimeDepSpec::Path(
                fs::canonicalize(&standalone)
                    .unwrap()
                    .join("baml_native_rt")
            )
        );

        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join("crates/baml_native_rt")).unwrap();
        fs::write(
            repo.join("crates/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let sdk = resolve_rust_sdk_in(&empty_env, Some(&repo), None).unwrap();
        assert!(matches!(sdk, RuntimeDepSpec::Path(_)));
    }

    #[test]
    fn resolve_rust_sdk_honors_toolchain_dir_and_dev_baml_home() {
        let tmp = tempfile::tempdir().unwrap();
        let tc = tmp.path().join("tc");
        fs::create_dir_all(tc.join("rust/baml_native_rt")).unwrap();
        fs::write(
            tc.join("rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();

        let tc_env = ToolchainEnv {
            toolchain_dir: Some(tc),
            ..Default::default()
        };
        let sdk = resolve_rust_sdk_in(&tc_env, None, None).unwrap();
        assert!(matches!(sdk, RuntimeDepSpec::Path(_)));

        let home = tmp.path().join("home");
        fs::create_dir_all(home.join("toolchains/dev/rust/baml_native_rt")).unwrap();
        fs::write(
            home.join("toolchains/dev/rust/baml_native_rt/Cargo.toml"),
            "[package]\nname = \"baml_native_rt\"\n",
        )
        .unwrap();
        let home_env = ToolchainEnv {
            baml_home: Some(home),
            ..Default::default()
        };
        let sdk = resolve_rust_sdk_in(&home_env, None, None).unwrap();
        assert!(matches!(sdk, RuntimeDepSpec::Path(_)));
    }

    #[test]
    fn a_relative_path_goes_up_and_down() {
        let path = |from, to| slashes(&relative(Path::new(from), Path::new(to)));
        assert_eq!(path("/a/.baml/rust/x", "/a"), "../../..");
        assert_eq!(path("/a", "/a/packages/auth"), "packages/auth");
        assert_eq!(path("/a/b", "/a/c/d"), "../c/d");
    }

    #[test]
    fn listing_a_package_keeps_the_rest_of_the_file() {
        let before = "# ours\n[workspace]\nmembers = [\"tools\"] # by hand\n\n\
                      [workspace.dependencies]\nserde = \"1\"\n";
        let after = list_in_workspace(before, "packages/auth", "baml_auth").unwrap();
        assert_eq!(
            after,
            "# ours\n[workspace]\nmembers = [\"tools\", \"packages/auth\"] # by hand\n\n\
             [workspace.dependencies]\nserde = \"1\"\n\
             baml_auth = { path = \".baml/rust/generated/baml_auth\" }\n"
        );
        let again = list_in_workspace(&after, "packages/auth", "baml_auth").unwrap();
        assert_eq!(again, after);
    }
}
