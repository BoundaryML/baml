//! The Cargo files that belong to the user. baml creates each one once, and
//! after that only reads it and adds new packages to the list in the root file.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use baml_db::{
    outside_suffix_of_folder,
    project_resolution::{BAML_TOML, project_source_root},
};
use baml_rust_workspace::{
    mod_lines::{update_mod_lines, without_dots},
    package::types_crate_name,
};

use super::{
    CARGO_TOML, LIB_RS, RUST_VERSION, RustDirs,
    project::{RustPackage, Written},
    read, read_toml, real_path, relative, slashes, write_inside,
};
use crate::reporter::print_warning_once;

const TOOLCHAIN_TOML: &str = "rust-toolchain.toml";
const LIB_PATH: &str = "baml_src/lib.rs";

// ── Creating ─────────────────────────────────────────────────────────────────

/// Creates the files of the package's own crate that are not there yet, and
/// lists the package in the root `Cargo.toml` of a workspace.
pub(super) fn create_missing(package: &mut RustPackage, starter: &str) -> Result<()> {
    let is_in_workspace = package.home != package.dir;
    let types = types_crate_name(&package.name);
    let mut create = |path: PathBuf, text: &str| -> Result<()> {
        if !path.exists() {
            write_inside(&package.home, &path, text)?;
            package.written.push((Written::Created, path));
        }
        Ok(())
    };
    if is_in_workspace {
        let member = relative(&package.home, &package.dir);
        let root = package.home.join(CARGO_TOML);
        create(root.clone(), WORKSPACE_MANIFEST)?;
        let text = read(&root)?;
        let is_new = !package.dir.join(CARGO_TOML).exists();
        let listed = list_in_workspace(&text, &slashes(&member), &types, is_new)
            .with_context(|| format!("cannot add `{}` to {}", package.name, root.display()))?;
        if listed != text {
            write_inside(&package.home, &root, &listed)?;
        }
    }
    create(package.home.join(TOOLCHAIN_TOML), &toolchain_toml())?;
    create(
        package.dir.join(CARGO_TOML),
        &package_manifest(&package.crate_name, &types, is_in_workspace),
    )?;
    create(project_source_root(&package.dir).join(LIB_RS), starter)
}

/// Lists `files`, which are the other `.rs` files of the package, in its
/// `lib.rs`.
pub(super) fn list_modules(package: &mut RustPackage, files: &[PathBuf]) -> Result<()> {
    let source_dir = project_source_root(&package.dir);
    let lib_rs = source_dir.join(LIB_RS);
    let before = read(&lib_rs)?;
    let lines = update_mod_lines(&source_dir, files)?;
    if lines.lib_rs != before {
        if read(&lib_rs)? != before {
            // An editor saved it in the meantime.
            return list_modules(package, files);
        }
        write_inside(&package.home, &lib_rs, &lines.lib_rs)?;
        package.written.push((Written::Updated, lib_rs));
    }
    for file in lines.unlisted {
        print_warning_once(format_args!(
            "Rust does not compile {}, because no `mod` line leads there",
            source_dir.join(file).display()
        ));
    }
    Ok(())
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
         path = \"{LIB_PATH}\"\n\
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
        let generated = RustDirs::generated_from_home(types);
        out.push_str(&format!(
            "[workspace] # keeps Cargo from looking for one in a parent folder\n\
             \n\
             [dependencies]\n\
             {types} = {{ path = \"{generated}\" }}\n\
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
         channel = \"{RUST_VERSION}\"\n\
         components = [\"clippy\", \"rust-analyzer\", \"rustfmt\"]\n"
    )
}

/// Adds a package to the root `Cargo.toml` if it is not there. Everything else
/// in the file stays as it is. A new package also needs the lints to be there.
fn list_in_workspace(text: &str, member: &str, types: &str, is_new: bool) -> Result<String> {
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
    let is_listed = members
        .iter()
        .filter_map(|item| glob::Pattern::new(item.as_str()?).ok())
        .any(|pattern| pattern.matches_with(member, CARGO_GLOB));
    if !is_listed {
        members.push(member);
    }
    // A member that is written out stays one, as in Cargo.
    let paths = |list: &toml_edit::Array| -> Vec<PathBuf> {
        let paths = list.iter().filter_map(toml_edit::Value::as_str);
        paths.map(plain).collect()
    };
    let is_written_out = paths(members).contains(&plain(member));
    let exclude = workspace.get("exclude").and_then(|list| list.as_array());
    let mut excluded = exclude.map(paths).unwrap_or_default().into_iter();
    if !is_written_out && excluded.any(|path| plain(member).starts_with(path)) {
        bail!("`workspace.exclude` covers `{member}`. Change it, or put the package elsewhere");
    }
    let dependencies = workspace
        .entry("dependencies")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("`workspace.dependencies` is not a table")?;
    if !dependencies.contains_key(types) {
        let mut source = toml_edit::InlineTable::new();
        source.insert("path", RustDirs::generated_from_home(types).into());
        dependencies.insert(types, toml_edit::value(source));
    }
    if is_new && !workspace.contains_key("lints") {
        let mut default: toml_edit::DocumentMut = WORKSPACE_MANIFEST.parse()?;
        workspace.insert("lints", std::mem::take(&mut default["workspace"]["lints"]));
    }
    Ok(document.to_string())
}

/// `*` in `workspace.members` stays in one folder.
const CARGO_GLOB: glob::MatchOptions = glob::MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

// ── Reading ──────────────────────────────────────────────────────────────────

/// The `Cargo.toml` of a home.
pub(super) struct HomeManifest {
    pub(super) table: toml::Table,
    /// The generated crates it lists, such as `baml_auth`.
    pub(super) generated: Vec<String>,
}

impl HomeManifest {
    /// Empty if there is none, as in a project without Rust of its own.
    pub(super) fn read(home: &Path) -> Result<Self> {
        let path = home.join(CARGO_TOML);
        let table = if path.is_file() {
            read_toml(&path)?
        } else {
            toml::Table::new()
        };
        let shared = table
            .get("workspace")
            .and_then(|workspace| workspace.get("dependencies")?.as_table());
        let folder = RustDirs::of(home).generated();
        let generated = dependencies(&table)
            .chain(shared.into_iter().flatten())
            .filter_map(|(_, dependency)| dependency.get("path")?.as_str())
            // An absolute path replaces `home`.
            .map(|path| without_dots(&home.join(path)))
            .filter_map(|path| path.strip_prefix(&folder).ok().map(slashes))
            .collect();
        Ok(Self { table, generated })
    }
}

/// The `Cargo.toml` next to a package's `baml.toml`.
pub(super) struct PackageManifest {
    pub(super) name: String,
    pub(super) table: toml::Table,
}

impl PackageManifest {
    /// `None` if there is none, or if it is for something else than the BAML
    /// package.
    pub(super) fn read(dir: &Path) -> Result<Option<Self>> {
        let path = dir.join(CARGO_TOML);
        if !path.is_file() {
            return Ok(None);
        }
        let table = read_toml(&path)?;
        let text = |section: &str, key: &str| table.get(section)?.get(key)?.as_str();
        let name = match (text("package", "name"), text("lib", "path")) {
            (Some(name), Some(lib)) if plain(lib) == Path::new(LIB_PATH) => name.to_owned(),
            _ => return Ok(None),
        };
        Ok(Some(Self { name, table }))
    }
}

/// Every library that the package of a `Cargo.toml` uses, also those for tests,
/// build scripts and single platforms.
pub(super) fn dependencies(
    manifest: &toml::Table,
) -> impl Iterator<Item = (&String, &toml::Value)> {
    let for_targets = manifest.get("target").and_then(toml::Value::as_table);
    for_targets
        .into_iter()
        .flat_map(toml::Table::values)
        .filter_map(toml::Value::as_table)
        .chain([manifest])
        .flat_map(|parent| {
            ["dependencies", "dev-dependencies", "build-dependencies"]
                .into_iter()
                .filter_map(|section| parent.get(section)?.as_table())
        })
        .flatten()
}

/// Without the `.` in `./baml_src/lib.rs`.
fn plain(path: &str) -> PathBuf {
    without_dots(Path::new(path))
}

// ── Checks ───────────────────────────────────────────────────────────────────

/// Stops if the project asks for another Rust version than this baml needs.
pub(super) fn check_toolchain(home: &Path) -> Result<()> {
    let path = home.join(TOOLCHAIN_TOML);
    if !path.is_file() {
        return Ok(());
    }
    let toolchain = read_toml(&path)?;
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

/// Stops if the package's `Cargo.toml` and the rest of the project do not fit
/// together, and says what to change. `uses` has the folders of the packages
/// in its `baml.toml`.
pub(super) fn check_dependencies(
    package: &RustPackage,
    manifest: &PackageManifest,
    uses: &[PathBuf],
) -> Result<()> {
    let path = package.dir.join(CARGO_TOML);
    let types = types_crate_name(&package.name);
    let is_in_workspace = package.home != package.dir;
    if !dependencies(&manifest.table).any(|(name, _)| *name == types) {
        let source = if is_in_workspace {
            "workspace = true".to_owned()
        } else {
            format!("path = \"{}\"", RustDirs::generated_from_home(&types))
        };
        bail!(
            "{} does not use `{types}`, the crate that baml generates for the package `{}`. Add \
             this line to its `[dependencies]`:\n\n  {types} = {{ {source} }}\n\nIf you renamed \
             the package, also remove the lines with the old name, in every `Cargo.toml` and in \
             your `.rs` files",
            path.display(),
            package.name
        );
    }
    if !is_in_workspace {
        for (name, dependency) in dependencies(&manifest.table) {
            if let Some(other) = dependency.get("path").and_then(toml::Value::as_str) {
                check_is_ours(package, name, &real_path(&package.dir.join(other)))?;
            }
        }
        return Ok(());
    }
    if manifest.table.contains_key("workspace") {
        bail!(
            "{} has a `[workspace]` of its own, but the package is in the workspace {}. Remove \
             the line `[workspace]`",
            path.display(),
            package.home.display()
        );
    }

    let root = package.home.join(CARGO_TOML);
    let shared = if root.is_file() {
        read_toml(&root)?
    } else {
        toml::Table::new()
    };
    let shared = shared
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"));
    let generated = RustDirs::generated_from_home(&types);
    let is_wrong = |path: &str| plain(path) != Path::new(&generated);
    if shared
        .and_then(|shared| shared.get(&types)?.get("path")?.as_str())
        .is_some_and(is_wrong)
    {
        bail!(
            "{} has the wrong path for `{types}`. Change the line to:\n\n  \
             {types} = {{ path = \"{generated}\" }}\n",
            root.display()
        );
    }
    for (name, dependency) in dependencies(&manifest.table) {
        let is_shared = dependency.get("workspace") == Some(&true.into());
        if *name == types && !is_shared {
            bail!(
                "{} has its own path for `{types}`, which is now in {}. Change the line to:\n\n  \
                 {types} = {{ workspace = true }}\n",
                path.display(),
                RustDirs::of(&package.home).generated().display()
            );
        }
        if !is_shared || dependency.get("features").is_some() {
            bail!(
                "{} sets its own {} of `{name}`\n\nIn {} add:\n  [workspace.dependencies]\n  \
                 {name} = {}\n\nIn {} use:\n  {name} = {{ workspace = true{} }}",
                package.name,
                if is_shared { "features" } else { "version" },
                root.display(),
                for_root(
                    dependency,
                    shared.and_then(|shared| shared.get(name)),
                    package
                ),
                path.display(),
                if dependency.get("optional") == Some(&true.into()) {
                    ", optional = true"
                } else {
                    ""
                },
            );
        }
        let Some(other) = shared
            .and_then(|shared| shared.get(name)?.get("path")?.as_str())
            .map(|path| real_path(&package.home.join(path)))
        else {
            continue;
        };
        if !other.join(BAML_TOML).is_file() {
            continue;
        }
        check_is_ours(package, name, &other)?;
        if !uses.contains(&other) {
            bail!(
                "{} uses the Rust code of the BAML package in {}, so it has to depend on that \
                 package in BAML too. Add it to the `[dependencies]` in {}",
                path.display(),
                other.display(),
                package.dir.join(BAML_TOML).display()
            );
        }
    }
    Ok(())
}

/// Stops if `other` is the folder of a BAML package outside the project.
fn check_is_ours(package: &RustPackage, name: &str, other: &Path) -> Result<()> {
    if !other.join(BAML_TOML).is_file() || outside_suffix_of_folder(&package.home, other).is_none()
    {
        return Ok(());
    }
    bail!(
        "{} uses the Rust code of the BAML package in {}, which is outside this project. Only \
         BAML can call such a package. Remove `{name}` from the `[dependencies]`, or move that \
         package into this project",
        package.dir.join(CARGO_TOML).display(),
        other.display()
    );
}

/// What a package says about a library, as the root `Cargo.toml` has to say it.
fn for_root(
    dependency: &toml::Value,
    shared: Option<&toml::Value>,
    package: &RustPackage,
) -> toml::Value {
    let as_table = |value: &toml::Value| match value {
        toml::Value::Table(table) => table.clone(),
        version => toml::Table::from_iter([("version".to_owned(), version.clone())]),
    };
    let mut own = as_table(dependency);
    own.remove("workspace");
    own.remove("optional");
    if let Some(toml::Value::String(path)) = own.get_mut("path") {
        let target = real_path(&package.dir.join(&*path));
        *path = slashes(&relative(&package.home, &target));
    }
    let mut table = shared.map(as_table).unwrap_or_default();
    // Other packages may need the features that are in the root already.
    let mut features: Vec<toml::Value> = Vec::new();
    for from in [&table, &own] {
        for feature in from
            .get("features")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            if !features.contains(feature) {
                features.push(feature.clone());
            }
        }
    }
    table.extend(own);
    if !features.is_empty() {
        table.insert("features".to_owned(), features.into());
    }
    match table.get("version") {
        Some(version) if table.len() == 1 => version.clone(),
        _ => table.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_a_package_keeps_the_rest_of_the_file() {
        let before = "# ours\n[workspace]\nmembers = [\"tools\"] # by hand\n\n\
                      [workspace.dependencies]\nserde = \"1\"\n";
        let after = list_in_workspace(before, "packages/auth", "baml_auth", false).unwrap();
        assert_eq!(
            after,
            "# ours\n[workspace]\nmembers = [\"tools\", \"packages/auth\"] # by hand\n\n\
             [workspace.dependencies]\nserde = \"1\"\n\
             baml_auth = { path = \".baml/rust/generated/baml_auth\" }\n"
        );
        let again = list_in_workspace(&after, "packages/auth", "baml_auth", false).unwrap();
        assert_eq!(again, after);

        let excluded = "[workspace]\nmembers = [\"packages/*\"]\nexclude = [\"packages/auth\"]\n";
        let error = list_in_workspace(excluded, "packages/auth", "baml_auth", false).unwrap_err();
        assert!(error.to_string().contains("workspace.exclude"), "{error}");
        let written_out = excluded.replace("packages/*", "packages/auth");
        list_in_workspace(&written_out, "packages/auth", "baml_auth", false).unwrap();

        let pattern = "[workspace]\nmembers = [\"packages/*\"]\n";
        let after = list_in_workspace(pattern, "packages/auth", "baml_auth", false).unwrap();
        assert!(after.starts_with(pattern), "{after}");
    }

    #[test]
    fn a_new_package_finds_the_lints_it_inherits() {
        let list = |text| list_in_workspace(text, "a", "baml_a", true).unwrap();
        let lints = "[workspace.lints.rust]\nrefining_impl_trait = \"allow\"\n";
        assert!(list("[workspace]\n").contains(lints));
        let own = "[workspace]\nlints.rust.unused = \"deny\"\n";
        assert!(!list(own).contains("refining_impl_trait"));
    }
}
