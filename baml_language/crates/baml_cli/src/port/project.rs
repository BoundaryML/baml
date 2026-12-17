//! The stable CLI side of native ports. Use the normal BAML code generator
//! for the ABI and fill only the fresh user scaffold, never an existing one.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use baml_db::{CheckedWorld, ProjectDiagnostics};
use cargo_metadata::Metadata;

use crate::project_load;

#[derive(Default)]
pub(super) struct Dependencies {
    packages: BTreeMap<PathBuf, toml::Table>,
    pub(super) binary: Option<BinaryShim>,
}

pub(super) struct BinaryShim {
    root: PathBuf,
    entry: PathBuf,
    manifest: String,
    inputs: Vec<PathBuf>,
    package: String,
}

// The original package may inherit its edition and dependencies from a
// workspace. Use Cargo's resolved host graph, not a relocated manifest.
pub(super) fn binary_manifest(
    dir: &Path,
    metadata: &Metadata,
    package: &cargo_metadata::Package,
    unit: &cargo_metadata::Target,
) -> Result<BinaryShim> {
    use serde_json::json;
    ensure!(
        !package.targets.iter().any(|t| t.is_lib()
            || t.is_rlib()
            || t.is_dylib()
            || t.is_cdylib()
            || t.is_staticlib()
            || t.is_proc_macro()),
        "cannot stage binary `{}`: package `{}` also has a library target",
        unit.name,
        package.name
    );
    let root = package
        .manifest_path
        .parent()
        .context("missing package directory")?;
    let entry = unit
        .src_path
        .strip_prefix(root)
        .context("binary outside package")?;
    let mut manifest = json!({
        "package": {
            "name": package.name,
            "version": package.version,
            "edition": unit.edition,
            "autobins": false,
            "autotests": false,
            "autoexamples": false,
            "autobenches": false,
        },
        "lib": {"path": entry, "name": unit.name.replace('-', "_")},
    });
    binary_dependencies(&mut manifest, metadata, package)?;
    let mut inputs = BTreeSet::new();
    let mut files = fs::read_to_string(dir.join("binary.inputs"))?;
    if let Some(build) = package.targets.iter().find(|t| t.is_custom_build()) {
        let path = build
            .src_path
            .strip_prefix(root)
            .context("build script outside package")?;
        manifest["package"]["build"] = json!(path);
        files.push('\0');
        files.push_str(
            &fs::read_to_string(dir.join("build.inputs"))
                .context("missing binary build script input inventory")?,
        );
    }
    let root = root.canonicalize()?;
    for file in files.split('\0') {
        let path = metadata
            .workspace_root
            .as_std_path()
            .join(file)
            .canonicalize()?;
        let relative = path
            .strip_prefix(&root)
            .with_context(|| format!("binary input outside package: {}", path.display()))?;
        inputs.insert(relative.to_owned());
    }
    Ok(BinaryShim {
        root,
        entry: entry.as_std_path().to_owned(),
        manifest: toml::to_string_pretty(&manifest)?,
        inputs: inputs.into_iter().collect(),
        package: package.name.to_string(),
    })
}

fn binary_dependencies(
    manifest: &mut serde_json::Value,
    metadata: &Metadata,
    package: &cargo_metadata::Package,
) -> Result<()> {
    use cargo_metadata::DependencyKind;
    use serde_json::json;

    // Even a filtered edge can include inactive cfg declarations. Keep their
    // predicates and let Cargo resolve features separately for host and target
    // instead of using node.features, which also includes dev builds.
    let node = metadata
        .resolve
        .as_ref()
        .context("missing Cargo dependency graph")?
        .nodes
        .iter()
        .find(|n| n.id == package.id)
        .context("missing binary dependency graph")?;
    let mut active = BTreeSet::new();
    for edge in &node.deps {
        let pkg = &metadata[&edge.pkg];
        ensure!(
            !edge.dep_kinds.is_empty(),
            "missing dependency kinds for {}",
            pkg.name
        );
        for kind in &edge.dep_kinds {
            let section = match kind.kind {
                DependencyKind::Normal => "dependencies",
                DependencyKind::Build => "build-dependencies",
                DependencyKind::Development => continue,
                _ => anyhow::bail!("unsupported dependency kind for {}", pkg.name),
            };
            let mut declarations = package.dependencies.iter().filter(|dep| {
                dep.name == pkg.name.as_str()
                    && dep.kind == kind.kind
                    && dep.target == kind.target
                    && (dep.path.is_some() || dep.req.matches(&pkg.version))
                    && dep
                        .rename
                        .as_ref()
                        .is_none_or(|name| name.replace('-', "_") == edge.name)
            });
            let dep = declarations
                .next()
                .with_context(|| format!("missing {section} declaration for `{}`", edge.name))?;
            ensure!(
                declarations.next().is_none(),
                "ambiguous {section} declaration for `{}`",
                edge.name
            );
            let name = dep.rename.as_ref().unwrap_or(&dep.name);
            let mut spec = json!({
                "package": pkg.name,
                "default-features": dep.uses_default_features,
                "features": dep.features,
                "optional": dep.optional,
            });
            match &pkg.source {
                Some(src) if src.is_crates_io() => {
                    spec["version"] = json!(format!("={}", pkg.version))
                }
                None => {
                    spec["path"] = json!(
                        pkg.manifest_path
                            .parent()
                            .context("missing dependency path")?
                    )
                }
                Some(_) => anyhow::bail!("unsupported binary dependency source for {}", pkg.name),
            }
            let table = match &kind.target {
                Some(target) => &mut manifest["target"][target.to_string()],
                None => &mut *manifest,
            };
            ensure!(
                table[section][name].is_null(),
                "conflicting {section} declaration for `{name}`"
            );
            table[section][name] = spec;
            active.insert(name.as_str());
        }
    }

    // The bridge enables the binary's actual cfg features. Keep their forwarding
    // rules, excluding references to dependencies omitted from this host graph.
    for (name, members) in &package.features {
        let retained = members
            .iter()
            .filter(|member| {
                let dependency = member.strip_prefix("dep:").or_else(|| {
                    member
                        .split_once('/')
                        .map(|(name, _)| name.trim_end_matches('?'))
                });
                dependency.is_none_or(|name| active.contains(name))
            })
            .collect::<Vec<_>>();
        manifest["features"][name] = json!(retained);
    }
    Ok(())
}

#[test]
fn binary_keeps_host_and_target_feature_requests_separate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("dep"))?;
    fs::write(root.join("src/main.rs"), "fn main() {}")?;
    fs::write(root.join("build.rs"), "fn main() {}")?;
    fs::write(root.join("binary.inputs"), "src/main.rs")?;
    fs::write(root.join("build.inputs"), "build.rs")?;
    fs::write(root.join("dep/lib.rs"), "")?;
    fs::write(
        root.join("dep/Cargo.toml"),
        r#"[package]
name = "helper"
version = "0.1.0"
edition = "2024"
[lib]
path = "lib.rs"
[features]
default = []
runtime = []
platform = []
forwarded = []
host = []
"#,
    )?;
    fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "app"
version = "0.1.0"
edition = "2024"
[workspace]
resolver = "3"
[features]
default = ["my-helper/forwarded"]
[dependencies]
my-helper = { package = "helper", path = "dep", default-features = false, features = ["runtime"] }
[target.'cfg(all())'.dependencies]
my-helper = { package = "helper", path = "dep", default-features = false, features = ["platform"] }
[build-dependencies]
my-helper = { package = "helper", path = "dep", features = ["host"] }
"#,
    )?;
    let metadata = cargo_metadata::MetadataCommand::new()
        .current_dir(root)
        .other_options(vec!["--offline".into()])
        .exec()?;
    let package = metadata.root_package().unwrap();
    let unit = package.targets.iter().find(|t| t.is_bin()).unwrap();
    let shim = binary_manifest(root, &metadata, package, unit)?;
    let manifest: toml::Table = toml::from_str(&shim.manifest)?;
    let runtime = &manifest["dependencies"]["my-helper"];
    let host = &manifest["build-dependencies"]["my-helper"];
    let platform = &manifest["target"]["cfg(all())"]["dependencies"]["my-helper"];
    assert_eq!(runtime["default-features"].as_bool(), Some(false));
    assert_eq!(host["default-features"].as_bool(), Some(true));
    assert_eq!(runtime["features"], toml::Value::from(vec!["runtime"]));
    assert_eq!(host["features"], toml::Value::from(vec!["host"]));
    assert_eq!(platform["features"], toml::Value::from(vec!["platform"]));
    assert_eq!(
        manifest["features"]["default"],
        toml::Value::from(vec!["my-helper/forwarded"])
    );
    Ok(())
}

impl BinaryShim {
    fn stage(&self, dir: &Path, staged: &Path) -> Result<()> {
        for relative in &self.inputs {
            let path = self.root.join(relative).canonicalize()?;
            ensure!(
                path.starts_with(&self.root)
                    && !relative
                        .components()
                        .any(|c| c.as_os_str().to_string_lossy().starts_with('.')),
                "cannot stage binary input {}",
                relative.display()
            );
            let copy = staged.join(relative);
            fs::create_dir_all(copy.parent().context("missing source parent")?)?;
            fs::write(copy, fs::read(path)?)?;
        }
        let source = staged.join(&self.entry);
        let mut text = fs::read_to_string(&source)?;
        text.push('\n');
        text.push_str(&fs::read_to_string(dir.join("binary.rs"))?);
        fs::write(source, text)?;
        fs::write(staged.join("Cargo.toml"), &self.manifest)?;
        Ok(())
    }
}

pub(super) fn configure(cmd: &mut Command, metadata: &Metadata) -> Result<Dependencies> {
    // Bind Cargo provenance to rustc's manifest directory. A path dependency
    // with the same name and version must never pick up a registry mapping.
    let mut packages = BTreeMap::new();
    for package in &metadata.packages {
        if !package.targets.iter().any(|t| t.is_lib() || t.is_rlib()) {
            continue;
        }
        let path = package
            .manifest_path
            .parent()
            .context("missing package directory")?
            .canonicalize()?;
        let mut spec = toml::Table::new();
        spec.insert("package".into(), package.name.to_string().into());
        spec.insert("default-features".into(), false.into());
        match &package.source {
            Some(source) if source.is_crates_io() => {
                spec.insert("version".into(), format!("={}", package.version).into());
                if package.name.as_str() == "memchr" && package.version.to_string() == "2.8.3" {
                    cmd.env("BAML_PORT_MEMCHR", &path);
                }
                if package.name.as_str() == "bstr" && package.version.to_string() == "1.14.0" {
                    cmd.env("BAML_PORT_BSTR", &path);
                }
            }
            None => {
                spec.insert(
                    "path".into(),
                    path.to_str().context("non-UTF-8 package path")?.into(),
                );
            }
            Some(_) => continue,
        }
        packages.insert(path, spec);
    }
    Ok(Dependencies {
        packages,
        binary: None,
    })
}

pub(super) fn write(
    destination: &Path,
    dir: &Path,
    files: &[(PathBuf, String)],
    dependencies: Dependencies,
) -> Result<()> {
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".port-")
        .tempdir_in(parent)?;
    let root = stage.path().canonicalize()?;
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "ported"

[test]
default = "native"

[test.profiles.native]
args = ["--native"]
"#,
    )?;
    let src = root.join("baml_src");
    fs::create_dir(&src)?;
    for (path, text) in files {
        let path = src.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
    }
    let resolved = project_load::resolve_package(&project_load::Selected::alone(&root))?;
    let (db, package) = project_load::build_db_from_sources(&resolved);
    let diagnostics = ProjectDiagnostics::collect(&db);
    if let Err(refused) = CheckedWorld::check(&diagnostics, package) {
        anyhow::bail!(
            "generated BAML failed type checking:\n{}",
            crate::check_command::render_project_diagnostics(&db, refused.errors())
        );
    }
    let mut bridges = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "bridge") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .context("invalid bridge name")?;
            bridges.insert(name.to_owned(), fs::read_to_string(&path)?);
        }
    }
    if !bridges.is_empty() {
        crate::native_build::sync_codegen_only(&db, package)?;
        implement(
            &root.join("baml_native/crates/port"),
            dir,
            bridges,
            dependencies,
        )?;
        crate::native_build::check_staged_workspace(&root.join("baml_native"), dir)?;
    }
    ensure!(
        !destination.try_exists()?,
        "output path already exists: {}",
        destination.display()
    );
    fs::rename(&root, destination)?;
    Ok(())
}

fn implement(
    root: &Path,
    dir: &Path,
    mut bridges: BTreeMap<String, String>,
    dependencies: Dependencies,
) -> Result<()> {
    let Dependencies {
        mut packages,
        binary,
    } = dependencies;
    if let Some(binary) = binary {
        binary.stage(dir, &root.join("shim"))?;
        let mut spec = toml::Table::new();
        spec.insert("package".into(), binary.package.into());
        spec.insert("path".into(), "shim".into());
        spec.insert("default-features".into(), false.into());
        packages.insert(binary.root, spec);
    }
    let manifest = root.join("Cargo.toml");
    let mut cargo: toml::Table = toml::from_str(&fs::read_to_string(&manifest)?)?;
    let deps = cargo
        .get_mut("dependencies")
        .and_then(toml::Value::as_table_mut)
        .context("missing native scaffold dependencies")?;
    let lib = root.join("src/lib.rs");
    let mut file = syn::parse_file(&fs::read_to_string(&lib)?)?;
    for item in &mut file.items {
        if let syn::Item::Struct(s) = item {
            let name = &s.ident;
            let handle = dir.join(format!("{name}.handle"));
            if handle.exists() {
                let alias = fs::read_to_string(handle)?;
                *s = syn::parse_str(&format!("pub struct {name}({alias}::{name});"))?;
            }
        }
        let syn::Item::Impl(block) = item else {
            continue;
        };
        for member in &mut block.items {
            let syn::ImplItem::Fn(method) = member else {
                continue;
            };
            let name = method.sig.ident.to_string();
            let data = bridges
                .remove(&name)
                .with_context(|| format!("missing implementation for {name}"))?;
            let mut fields = data.split('\0');
            let (Some(path), Some(alias), Some(body)) =
                (fields.next(), fields.next(), fields.next())
            else {
                anyhow::bail!("invalid native bridge {name}");
            };
            let mut spec = packages
                .get(Path::new(path))
                .with_context(|| {
                    format!(
                        "cannot bind {name}: expected a local or crates.io Rust library at {path}"
                    )
                })?
                .clone();
            spec.insert(
                "features".into(),
                toml::Value::Array(fields.map(toml::Value::from).collect()),
            );
            deps.insert(alias.to_owned(), toml::Value::Table(spec));
            method.block = syn::parse_str(body)
                .with_context(|| format!("invalid native adapter for {name}"))?;
        }
    }
    ensure!(
        bridges.is_empty(),
        "native bindings missing from scaffold: {:?}",
        bridges.keys()
    );
    fs::write(manifest, toml::to_string_pretty(&cargo)?)?;
    fs::write(lib, prettyplease::unparse(&file))?;
    Ok(())
}
