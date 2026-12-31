//! `cargo stow`: checks a workspace's crate names, layout and dependencies.
//! `README.md` lists the rules and `stow.toml` configures them.
//!
//! What a crate depends on comes from `cargo metadata`, so the rules see through
//! renames and cover target-specific dependencies. Only how a manifest is written
//! ([`check_manifest`]) is read from its text.

#![allow(clippy::print_stderr)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    process::{Command, ExitCode, Stdio},
};

use anyhow::{Context, Result, ensure};
use glob::{MatchOptions, Pattern, PatternError};
use serde::Deserialize;
use toml_edit::{DocumentMut, Item, TableLike};

// ----- configuration ---------------------------------------------------------

/// `stow.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    /// Crates no check applies to.
    #[serde(default)]
    ignore: Patterns,
    /// Allowed crate names, where `*` is one lowercase word.
    names: Vec<String>,
    /// Folders whose crate has another name: folder to crate.
    #[serde(default)]
    renamed: BTreeMap<String, String>,
    #[serde(default)]
    rules: Vec<Rule>,
}

/// Which `crates` may depend on `deps`: only those in `allow`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    #[serde(default = "Patterns::all")]
    crates: Patterns,
    deps: Patterns,
    #[serde(default)]
    allow: Patterns,
    /// Allowed as a dev or build dependency only.
    #[serde(default)]
    allow_dev: Patterns,
    #[serde(default)]
    reason: String,
}

/// Globs, any of which may match; one that starts with `!` is an exception.
#[derive(Default, Deserialize)]
struct Patterns(Vec<String>);

impl Patterns {
    fn all() -> Self {
        Self(vec!["*".into()])
    }

    fn matches(&self, name: &str) -> bool {
        let hit = |pattern: &str| glob(pattern, name, |_| true);
        self.0.iter().any(|p| hit(p)) && !self.0.iter().filter_map(|p| p.strip_prefix('!')).any(hit)
    }
}

/// Whether `text` matches `pattern`, where `*` is any run of `star` characters.
fn glob(pattern: &str, text: &str, star: fn(char) -> bool) -> bool {
    let Some((literal, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(text) = text.strip_prefix(literal) else {
        return false;
    };
    let run = text.find(|c| !star(c)).unwrap_or(text.len());
    (0..=run).any(|end| text.is_char_boundary(end) && glob(rest, &text[end..], star))
}

// ----- workspace -------------------------------------------------------------

/// The parts of `cargo metadata` read here.
#[derive(Deserialize)]
struct Metadata {
    workspace_root: String,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: String,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    rename: Option<String>,
    /// `None` for `[dependencies]`, else `dev` or `build`.
    kind: Option<String>,
}

struct Workspace {
    metadata: Metadata,
    /// The `members` globs, matched as Cargo does.
    members: Vec<Pattern>,
    /// `[workspace.dependencies]`: each key and the crate it stands for.
    shared: BTreeMap<String, String>,
}

impl Workspace {
    fn load() -> Result<Self> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let output = Command::new(cargo)
            .args(["metadata", "--no-deps", "--format-version=1"])
            .stderr(Stdio::inherit())
            .output()
            .context("could not run cargo")?;
        ensure!(output.status.success(), "`cargo metadata` failed");
        let metadata: Metadata = serde_json::from_slice(&output.stdout)?;

        let manifest: DocumentMut = read(&metadata.path("Cargo.toml"))?.parse()?;
        let table = manifest.get("workspace");
        let members = table
            .and_then(|w| w.get("members")?.as_array())
            .into_iter()
            .flatten()
            .filter_map(|member| member.as_str())
            .map(|member| member_pattern(&metadata.relative(member)))
            .collect::<Result<_, _>>()?;
        let shared = table
            .and_then(|w| w.get("dependencies")?.as_table_like())
            .into_iter()
            .flat_map(|deps| deps.iter())
            .map(|(key, dep)| {
                let package = dep.get("package").and_then(Item::as_str);
                (key.to_owned(), package.unwrap_or(key).to_owned())
            })
            .collect();
        Ok(Self {
            metadata,
            members,
            shared,
        })
    }

    fn crate_names(&self) -> BTreeSet<&str> {
        self.metadata.packages.iter().map(|p| &*p.name).collect()
    }

    /// What manifests call the workspace's crates: their names and any aliases.
    fn crate_keys(&self) -> BTreeSet<&str> {
        let mut keys = self.crate_names();
        let aliases = self.shared.iter();
        let aliases: Vec<_> = aliases.filter(|(_, p)| keys.contains(&***p)).collect();
        keys.extend(aliases.into_iter().map(|(key, _)| &**key));
        keys
    }

    fn is_member(&self, dir: &str) -> bool {
        let options = MatchOptions {
            require_literal_separator: true,
            ..MatchOptions::default()
        };
        self.members.iter().any(|m| m.matches_with(dir, options))
    }
}

/// Cargo ignores `.` parts and extra slashes in `members`, as in `./crates/*/`,
/// and takes absolute paths, which `relative` has shortened.
fn member_pattern(member: &str) -> Result<Pattern, PatternError> {
    let parts = member.split('/').filter(|part| !matches!(*part, "" | "."));
    Pattern::new(&parts.collect::<Vec<_>>().join("/"))
}

impl Metadata {
    fn path(&self, file: &str) -> String {
        format!("{}/{file}", self.workspace_root)
    }

    /// `path` from the workspace root, with `/` separators.
    fn relative(&self, path: &str) -> String {
        path.strip_prefix(&self.workspace_root)
            .unwrap_or(path)
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_owned()
    }
}

fn read(path: &str) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("could not read {path}"))
}

// ----- manifests -------------------------------------------------------------

/// What is wrong with how a manifest writes its dependencies: each must be
/// inherited from the workspace, and they go in order, workspace crates first.
fn check_manifest(manifest: &str, crates: &BTreeSet<&str>) -> Result<Vec<String>> {
    let manifest: DocumentMut = manifest.parse()?;
    let mut problems = Vec::new();
    for (section, deps) in dependency_tables(&manifest) {
        let rank = |name: &str| (!crates.contains(name), name.to_lowercase());
        let mut last: Vec<&str> = Vec::new();
        for (name, dep) in deps.iter() {
            if dep.get("workspace").and_then(Item::as_bool) != Some(true) {
                problems.push(format!(
                    "[{section}] `{name}` must be `{{ workspace = true }}`"
                ));
            }
            // `last` holds the ordered entries so far, so one that is out of
            // place is reported once and does not displace those after it.
            let place = last.partition_point(|before| rank(before) <= rank(name));
            if let Some(next) = last.get(place) {
                problems.push(format!("[{section}] `{name}` must come before `{next}`"));
            }
            last.insert(place, name);
        }
    }
    Ok(problems)
}

/// Each dependency table and its header, the target-specific ones included.
fn dependency_tables(manifest: &DocumentMut) -> Vec<(String, &dyn TableLike)> {
    let targets = manifest.get("target").and_then(Item::as_table_like);
    let targets = targets.into_iter().flat_map(|targets| targets.iter());
    let targets = targets.map(|(target, table)| (format!("target.'{target}'."), table));
    std::iter::once((String::new(), manifest.as_item()))
        .chain(targets)
        .flat_map(|(prefix, table)| {
            ["dependencies", "dev-dependencies", "build-dependencies"]
                .into_iter()
                .filter_map(move |kind| {
                    let deps = table.get(kind)?.as_table_like()?;
                    Some((format!("{prefix}{kind}"), deps))
                })
        })
        .collect()
}

// ----- crates and rules ------------------------------------------------------

/// What is wrong with the workspace, as (file, message) pairs.
fn lint(workspace: &Workspace, config: &Config) -> Vec<(String, String)> {
    let mut problems = Vec::new();
    let names = workspace.crate_names();
    let packages = &workspace.metadata.packages;
    let checked = || packages.iter().filter(|p| !config.ignore.matches(&p.name));

    for package in checked() {
        let file = workspace.metadata.relative(&package.manifest_path);
        let mut problem = |message| problems.push((file.clone(), message));
        let name = &*package.name;
        let dir = file.trim_end_matches("Cargo.toml").trim_end_matches('/');
        let folder = dir.rsplit('/').next().unwrap_or(dir);

        if !dir.is_empty() && !workspace.is_member(dir) {
            problem(format!(
                "nested crate: no `members` entry covers `{dir}`; move it next to the others"
            ));
        }
        let renamed = config.renamed.get(folder).is_some_and(|to| to == name);
        if !renamed && !folder.is_empty() && folder != name {
            problem(format!(
                "crate `{name}` is in folder `{folder}`; the names must be equal"
            ));
        } else if let Err(message) = check_name(name, renamed, &names, &config.names) {
            problem(message);
        }
        if is_test_crate(name) {
            continue;
        }
        let rules = config.rules.iter().filter(|rule| rule.crates.matches(name));
        for rule in rules {
            let banned = package.dependencies.iter().filter(|dep| {
                rule.deps.matches(&dep.name)
                    && !rule.allow.matches(name)
                    && !(dep.kind.is_some() && rule.allow_dev.matches(name))
            });
            for dep in banned.map(|dep| &dep.name).collect::<BTreeSet<_>>() {
                let message = format!("`{name}` may not depend on `{dep}`. {}", rule.reason);
                problem(message.trim_end().to_owned());
            }
        }
    }

    for rule in &config.rules {
        let allow = rule.allow.0.iter().map(|a| (a, &rule.allow, false));
        let allow_dev = rule.allow_dev.0.iter().map(|a| (a, &rule.allow_dev, true));
        for (allowed, patterns, dev_only) in allow.chain(allow_dev) {
            let used = allowed == "*"
                || allowed.starts_with('!')
                || checked().any(|package| {
                    !is_test_crate(&package.name)
                        && rule.crates.matches(&package.name)
                        && patterns.matches(&package.name)
                        && glob(allowed, &package.name, |_| true)
                        && package.dependencies.iter().any(|dep| {
                            rule.deps.matches(&dep.name) && (dep.kind.is_some() || !dev_only)
                        })
                });
            if !used {
                let deps = rule.deps.0.join(", ");
                let message = format!("`{allowed}` is allowed to use `{deps}` but does not");
                problems.push(("stow.toml".into(), message));
            }
        }
    }

    let used: BTreeSet<_> = packages
        .iter()
        .flat_map(|p| &p.dependencies)
        .map(|dep| dep.rename.as_ref().unwrap_or(&dep.name))
        .collect();
    for (dep, package) in &workspace.shared {
        if !used.contains(dep) && !names.contains(&**package) {
            let message = format!("no crate uses workspace dependency `{dep}`");
            problems.push(("Cargo.toml".into(), message));
        }
    }
    problems
}

/// Test crates may depend on anything.
fn is_test_crate(name: &str) -> bool {
    name.ends_with("_test") || name.ends_with("_tests")
}

/// A name must match one of `patterns`, unless it is in `[renamed]`. One listed
/// in full always passes; otherwise `x_types`, `x_test` and `x_tests` are named
/// after `x`, and a test crate needs an `x` to test.
fn check_name(
    name: &str,
    renamed: bool,
    names: &BTreeSet<&str>,
    patterns: &[String],
) -> Result<(), String> {
    if patterns.iter().any(|p| p == name) {
        return Ok(());
    }
    let tested = name.strip_suffix("_tests").or(name.strip_suffix("_test"));
    if let Some(tested) = tested.filter(|tested| !names.contains(tested)) {
        return Err(format!("`{name}` has no crate `{tested}` to test"));
    }
    let base = tested.or(name.strip_suffix("_types")).unwrap_or(name);
    let fits = |name| {
        patterns
            .iter()
            .any(|p| glob(p, name, |c| c.is_ascii_lowercase()))
    };
    if renamed || fits(name) || fits(base) {
        return Ok(());
    }
    Err(format!("no pattern in `names` in stow.toml fits `{name}`"))
}

// ----- entry point -----------------------------------------------------------

fn run() -> Result<bool> {
    let workspace = Workspace::load()?;
    let metadata = &workspace.metadata;
    let config: Config =
        toml_edit::de::from_str(&read(&metadata.path("stow.toml"))?).context("stow.toml")?;
    let crates = workspace.crate_keys();

    let mut problems = lint(&workspace, &config);
    for package in &metadata.packages {
        if !config.ignore.matches(&package.name) {
            let file = metadata.relative(&package.manifest_path);
            let found = check_manifest(&read(&package.manifest_path)?, &crates)
                .with_context(|| file.clone())?;
            problems.extend(found.into_iter().map(|message| (file.clone(), message)));
        }
    }
    problems.sort();
    for (file, message) in &problems {
        eprintln!("{file}: {message}");
    }
    Ok(problems.is_empty())
}

fn main() -> ExitCode {
    // `cargo stow` runs `cargo-stow stow`.
    if let Some(arg) = std::env::args().skip(1).find(|arg| arg != "stow") {
        eprintln!("error: unexpected argument `{arg}`; usage: cargo stow");
        return ExitCode::FAILURE;
    }
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
