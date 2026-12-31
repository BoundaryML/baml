#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::exit,
    clippy::doc_link_with_quotes
)]

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use cargo_metadata::MetadataCommand;
use clap::Parser;
use serde::Deserialize;
use toml_edit::{DocumentMut, Formatted, InlineTable, Item, Table, Value};

#[derive(Debug, Clone, Deserialize)]
pub struct Namespace {
    pub name: String,
    #[serde(default)]
    pub approved_prefixes: Vec<String>,
    #[serde(default)]
    pub approved_suffixes: Vec<String>,
    #[serde(default)]
    pub test_crate_exceptions: Vec<String>,
    #[serde(default)]
    pub dependency_rules: Vec<DependencyRule>,
    #[serde(default)]
    pub name_exceptions: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct Config {
    pub namespaces: Vec<Namespace>,
    #[serde(default)]
    pub dependency_rules: Vec<DependencyRule>,
    #[serde(default)]
    pub ignore_crates: Vec<String>,

    // Legacy fields for backward compatibility (converted to single namespace)
    #[serde(default)]
    approved_prefixes: Vec<String>,
    #[serde(default)]
    test_crate_exceptions: Vec<String>,
}

#[derive(Debug)]
pub enum ConfigError {
    NotFound,
    ParseError(String),
}

impl Config {
    pub fn load(workspace_root: &Path) -> Result<Self, ConfigError> {
        let stow_toml = workspace_root.join("stow.toml");
        if stow_toml.exists() {
            let content = std::fs::read_to_string(&stow_toml)
                .map_err(|e| ConfigError::ParseError(format!("Failed to read stow.toml: {e}")))?;
            let config = toml::from_str::<Config>(&content).map_err(|e| {
                ConfigError::ParseError(format!("Failed to parse {}: {e}", stow_toml.display()))
            })?;
            eprintln!("Loaded config from {}", stow_toml.display());
            return Ok(config.normalize());
        }

        let cargo_toml = workspace_root.join("Cargo.toml");
        if cargo_toml.exists() {
            if let Ok(content) = std::fs::read_to_string(&cargo_toml) {
                if let Ok(doc) = content.parse::<toml::Table>() {
                    if let Some(workspace) = doc.get("workspace").and_then(|w| w.as_table()) {
                        if let Some(metadata) = workspace.get("metadata").and_then(|m| m.as_table())
                        {
                            if let Some(stow) = metadata.get("stow") {
                                let config = stow.clone().try_into::<Config>().map_err(|e| {
                                    ConfigError::ParseError(format!(
                                        "Failed to parse [workspace.metadata.stow]: {e}"
                                    ))
                                })?;
                                eprintln!(
                                    "Loaded config from [workspace.metadata.stow] in {}",
                                    cargo_toml.display()
                                );
                                return Ok(config.normalize());
                            }
                        }
                    }
                }
            }
        }

        Err(ConfigError::NotFound)
    }

    fn normalize(mut self) -> Self {
        if self.namespaces.is_empty() && !self.approved_prefixes.is_empty() {
            self.namespaces = vec![Namespace {
                name: "baml".into(),
                approved_prefixes: std::mem::take(&mut self.approved_prefixes),
                approved_suffixes: vec![],
                test_crate_exceptions: std::mem::take(&mut self.test_crate_exceptions),
                dependency_rules: vec![],
                name_exceptions: HashMap::new(),
            }];
        }
        // Sort namespaces by name length descending so more-specific prefixes
        // are matched first (e.g., "baml_lsp" before "baml")
        self.namespaces
            .sort_by_key(|b| std::cmp::Reverse(b.name.len()));
        self
    }

    pub fn get_namespace(&self, crate_name: &str) -> Option<&Namespace> {
        self.namespaces
            .iter()
            .find(|ns| crate_name.starts_with(&format!("{}_", ns.name)))
    }

    pub fn get_namespace_for_crate(&self, crate_name: &str) -> Option<&Namespace> {
        if let Some(ns) = self.get_namespace(crate_name) {
            return Some(ns);
        }
        self.namespaces
            .iter()
            .find(|ns| ns.name_exceptions.values().any(|v| v == crate_name))
    }

    pub fn is_internal_crate(&self, crate_name: &str) -> bool {
        self.get_namespace_for_crate(crate_name).is_some()
    }

    pub fn is_ignored_crate(&self, crate_name: &str) -> bool {
        self.ignore_crates
            .iter()
            .any(|pattern| glob_match(pattern, crate_name))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Pattern {
    Simple(String),
    WithExclusions {
        select: String,
        #[serde(default)]
        exclude: Vec<String>,
    },
}

impl Pattern {
    fn matches(&self, dep_name: &str) -> bool {
        match self {
            Pattern::Simple(pattern) => glob_match(pattern, dep_name),
            Pattern::WithExclusions { select, exclude } => {
                if !glob_match(select, dep_name) {
                    return false;
                }
                for excl in exclude {
                    if glob_match(excl, dep_name) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DependencyRule {
    pub pattern: Pattern,
    #[serde(default)]
    pub allowed_prefixes: Vec<String>,
    #[serde(default)]
    pub allowed_crates: Vec<String>,
    #[serde(default)]
    pub regular_deps_only: bool,
    #[serde(default)]
    pub reason: String,
}

impl DependencyRule {
    fn matches_dependency(&self, dep_name: &str) -> bool {
        self.pattern.matches(dep_name)
    }

    fn is_allowed(&self, crate_name: &str, config: &Config) -> bool {
        if crate_name.ends_with("_test") || crate_name.ends_with("_tests") {
            return true;
        }

        for prefix in &self.allowed_prefixes {
            for ns in &config.namespaces {
                let prefix_pattern = format!("{}_{prefix}_", ns.name);
                let exact_match = format!("{}_{prefix}", ns.name);
                if crate_name.starts_with(&prefix_pattern) || crate_name == exact_match {
                    return true;
                }
            }
        }

        for pattern in &self.allowed_crates {
            if glob_match(pattern, crate_name) {
                return true;
            }
        }

        false
    }
}

#[derive(Parser)]
#[command(name = "cargo")]
#[command(bin_name = "cargo")]
enum Cargo {
    Stow(Args),
}

#[derive(Parser)]
#[command(
    author,
    version,
    about = "Workspace linting and structure validation for Rust monorepos",
    long_about = "cargo-stow validates workspace structure, enforces naming conventions, and keeps dependencies organized.\n\n\
    Run `cargo stow init` to generate a configuration file, then `cargo stow` to validate."
)]
struct Args {
    /// Subcommand to run
    #[command(subcommand)]
    command: Option<Command>,

    /// Check for validation errors (default if no subcommand)
    #[arg(long, conflicts_with = "fix")]
    check: bool,

    /// Automatically fix issues
    #[arg(long, conflicts_with = "check")]
    fix: bool,

    /// Show verbose output
    #[arg(short, long)]
    verbose: bool,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Initialize a new stow.toml configuration file
    Init {
        /// Generate a minimal configuration instead of a fully commented template
        #[arg(long)]
        minimal: bool,
    },
}

#[derive(Debug)]
struct ValidationError {
    crate_name: String,
    #[allow(dead_code)]
    file_path: PathBuf,
    message: String,
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.crate_name, self.message)
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if !pattern.contains('*') {
        return pattern == text;
    }

    let parts: Vec<&str> = pattern.split('*').collect();

    match parts.as_slice() {
        [prefix, ""] => text.starts_with(prefix),
        ["", suffix] => text.ends_with(suffix),
        ["", middle, ""] => text.contains(middle),
        [prefix, suffix] => {
            text.starts_with(prefix)
                && text.ends_with(suffix)
                && text.len() >= prefix.len() + suffix.len()
        }
        _ => glob_match_recursive(text, &parts, 0),
    }
}

fn glob_match_recursive(text: &str, parts: &[&str], part_idx: usize) -> bool {
    if part_idx >= parts.len() {
        return text.is_empty();
    }

    let part = parts[part_idx];
    let is_last = part_idx == parts.len() - 1;
    let is_first = part_idx == 0;

    if part.is_empty() {
        if is_last {
            return true;
        }
        let next_part = parts[part_idx + 1];
        if next_part.is_empty() {
            return glob_match_recursive(text, parts, part_idx + 1);
        }
        for i in 0..=text.len().saturating_sub(next_part.len()) {
            if text[i..].starts_with(next_part)
                && glob_match_recursive(&text[i + next_part.len()..], parts, part_idx + 2)
            {
                return true;
            }
        }
        false
    } else if is_first {
        text.starts_with(part) && glob_match_recursive(&text[part.len()..], parts, part_idx + 1)
    } else if is_last {
        text.ends_with(part)
    } else {
        if let Some(pos) = text.find(part) {
            glob_match_recursive(&text[pos + part.len()..], parts, part_idx + 1)
        } else {
            false
        }
    }
}

fn is_internal_dep(name: &str, config: &Config) -> bool {
    config.is_internal_crate(name)
}

#[inline]
fn extract_crate_name<'a>(doc: &'a DocumentMut, folder_name: &'a str) -> &'a str {
    doc.get("package")
        .and_then(|p| p.as_table())
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or(folder_name)
}

struct CrateInfo {
    cargo_path: PathBuf,
    folder_name: String,
    crate_name: String,
    doc: DocumentMut,
}

impl CrateInfo {
    fn load(crate_dir: &Path) -> Option<Self> {
        let cargo_path = crate_dir.join("Cargo.toml");
        let folder_name = crate_dir.file_name()?.to_string_lossy().into_owned();

        let content = std::fs::read_to_string(&cargo_path).ok()?;
        let doc: DocumentMut = content.parse().ok()?;
        let crate_name = extract_crate_name(&doc, &folder_name).to_owned();

        Some(CrateInfo {
            cargo_path,
            folder_name,
            crate_name,
            doc,
        })
    }

    fn reload(&mut self) -> std::io::Result<()> {
        let content = std::fs::read_to_string(&self.cargo_path)?;
        self.doc = content.parse().map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("Parse error: {e}"))
        })?;
        self.crate_name = extract_crate_name(&self.doc, &self.folder_name).to_owned();
        Ok(())
    }
}

struct ManifestSelection {
    root_dir: PathBuf,
    manifest_path: PathBuf,
    is_workspace: bool,
}

fn find_best_manifest() -> Option<ManifestSelection> {
    let mut dir = std::env::current_dir().ok()?;
    let mut fallback_manifest: Option<PathBuf> = None;

    loop {
        let cargo_toml = dir.join("Cargo.toml");
        if cargo_toml.exists() {
            if let Ok(content) = std::fs::read_to_string(&cargo_toml) {
                if let Ok(doc) = content.parse::<toml::Table>() {
                    if doc.get("workspace").is_some() {
                        return Some(ManifestSelection {
                            root_dir: dir,
                            manifest_path: cargo_toml,
                            is_workspace: true,
                        });
                    }
                }
            }
            if fallback_manifest.is_none() {
                fallback_manifest = Some(cargo_toml);
            }
        }
        if !dir.pop() {
            break;
        }
    }

    fallback_manifest.and_then(|manifest_path| {
        let root_dir = manifest_path.parent()?.to_path_buf();
        Some(ManifestSelection {
            root_dir,
            manifest_path,
            is_workspace: false,
        })
    })
}

fn find_crate_dirs(crates_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(crates_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("Cargo.toml").exists() {
                dirs.push(path);
            }
        }
    }
    dirs.sort();
    dirs
}

fn load_metadata(manifest_path: &Path) -> cargo_metadata::Metadata {
    MetadataCommand::new()
        .manifest_path(manifest_path)
        .exec()
        .unwrap_or_else(|e| panic!("Failed to load cargo metadata: {e}"))
}

fn toml_array_strings(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(std::string::ToString::to_string))
                .collect::<Vec<String>>()
        })
        .unwrap_or_default()
}

fn derive_member_roots(workspace_root: &Path, members: &[String]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();

    for member in members {
        let normalized = member.replace('\\', "/");
        let wildcard_pos = normalized.find(['*', '?', '[']);
        let base = match wildcard_pos {
            None => normalized.as_str(),
            Some(pos) => {
                let prefix = &normalized[..pos];
                match prefix.rfind('/') {
                    Some(idx) => &prefix[..idx],
                    None => "",
                }
            }
        };
        let base = base.trim_end_matches('/');
        let root = if base.is_empty() {
            workspace_root.to_path_buf()
        } else {
            workspace_root.join(base)
        };
        if seen.insert(root.clone()) {
            roots.push(root);
        }
    }

    roots.sort();
    roots
}

fn workspace_member_roots(workspace_root: &Path, workspace_cargo: &Path) -> Vec<PathBuf> {
    let content = std::fs::read_to_string(workspace_cargo).unwrap_or_default();
    let doc: toml::Table = content.parse().unwrap_or_default();

    let workspace = doc.get("workspace").and_then(|w| w.as_table());
    let members = workspace
        .map(|w| toml_array_strings(w.get("members")))
        .unwrap_or_default();

    if members.is_empty() {
        return vec![workspace_root.join("crates")];
    }

    derive_member_roots(workspace_root, &members)
}

fn workspace_crate_dirs(metadata: &cargo_metadata::Metadata, fallback_root: &Path) -> Vec<PathBuf> {
    let member_ids: HashSet<_> = metadata.workspace_members.iter().collect();
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();

    for package in &metadata.packages {
        if !member_ids.contains(&package.id) {
            continue;
        }
        let manifest_path = PathBuf::from(package.manifest_path.as_str());
        if let Some(dir) = manifest_path.parent() {
            let dir = dir.to_path_buf();
            if seen.insert(dir.clone()) {
                dirs.push(dir);
            }
        }
    }

    if dirs.is_empty() {
        let crates_dir = fallback_root.join("crates");
        return find_crate_dirs(&crates_dir);
    }

    dirs.sort();
    dirs
}

fn get_workspace_dependencies(workspace_cargo: &Path) -> HashSet<String> {
    let content = std::fs::read_to_string(workspace_cargo).unwrap_or_default();
    let doc: DocumentMut = content.parse().unwrap_or_default();

    let mut deps = HashSet::new();
    if let Some(workspace) = doc.get("workspace").and_then(|w| w.as_table()) {
        if let Some(ws_deps) = workspace.get("dependencies").and_then(|d| d.as_table()) {
            for (key, _) in ws_deps {
                deps.insert(key.to_string());
            }
        }
    }
    deps
}

fn collect_dep_names(doc: &DocumentMut) -> HashSet<String> {
    let mut deps = HashSet::new();
    let dep_sections = ["dependencies", "dev-dependencies", "build-dependencies"];

    for section in dep_sections {
        if let Some(table) = doc.get(section).and_then(|d| d.as_table_like()) {
            for (dep_name, _) in table.iter() {
                deps.insert(dep_name.to_string());
            }
        }
    }

    if let Some(target) = doc.get("target").and_then(|t| t.as_table_like()) {
        for (_, target_data) in target.iter() {
            if let Some(target_table) = target_data.as_table_like() {
                for section in dep_sections {
                    if let Some(table) = target_table.get(section).and_then(|d| d.as_table_like()) {
                        for (dep_name, _) in table.iter() {
                            deps.insert(dep_name.to_string());
                        }
                    }
                }
            }
        }
    }

    deps
}

fn check_no_nested_crates(
    crate_dir: &Path,
    workspace_root: &Path,
    member_roots: &[PathBuf],
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    for root in member_roots {
        if let Ok(relative) = crate_dir.strip_prefix(root) {
            if relative.components().count() > 1 {
                let root_display = match root.strip_prefix(workspace_root) {
                    Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
                    _ => root.display().to_string(),
                };
                errors.push(ValidationError {
                    crate_name: crate_dir
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                    file_path: crate_dir.join("Cargo.toml"),
                    message: format!(
                        "Nested crate detected at '{}'. All crates must be directly under {}/",
                        relative.display(),
                        root_display
                    ),
                });
            }
            break;
        }
    }
    errors
}

fn check_crate_name_matches_folder(
    folder_name: &str,
    doc: &DocumentMut,
    cargo_path: &Path,
    config: &Config,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    if let Some(package) = doc.get("package").and_then(|p| p.as_table()) {
        if let Some(name) = package.get("name").and_then(|n| n.as_str()) {
            if name != folder_name {
                let has_exception = config.namespaces.iter().any(|ns| {
                    ns.name_exceptions
                        .get(folder_name)
                        .is_some_and(|allowed| allowed == name)
                });

                if !has_exception {
                    errors.push(ValidationError {
                        crate_name: folder_name.to_string(),
                        file_path: cargo_path.to_path_buf(),
                        message: format!(
                            "Crate name '{name}' does not match folder name '{folder_name}'"
                        ),
                    });
                }
            }
        }
    }
    errors
}

const AUTO_ALLOWED_SUFFIXES: &[&str] = &["types", "test", "tests"];

fn check_crate_naming_convention(
    folder_name: &str,
    doc: &DocumentMut,
    cargo_path: &Path,
    config: &Config,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let crate_name = doc
        .get("package")
        .and_then(|p| p.as_table())
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or(folder_name);

    let has_name_exception = config.namespaces.iter().any(|ns| {
        ns.name_exceptions
            .get(folder_name)
            .is_some_and(|allowed| allowed == crate_name)
    });
    if has_name_exception {
        return errors;
    }

    let Some(namespace) = config.get_namespace(crate_name) else {
        let ns_names: Vec<_> = config.namespaces.iter().map(|ns| &ns.name).collect();
        errors.push(ValidationError {
            crate_name: crate_name.to_string(),
            file_path: cargo_path.to_path_buf(),
            message: format!(
                "Crate name must start with a known namespace prefix. Known namespaces: {ns_names:?}, got '{crate_name}'"
            ),
        });
        return errors;
    };

    let suffix = &crate_name[namespace.name.len() + 1..];

    if namespace.approved_suffixes.iter().any(|s| s == suffix) {
        return errors;
    }

    let parts: Vec<&str> = suffix.split('_').collect();

    match parts.len() {
        1 => {
            let word = parts[0];
            let simple_lowercase = word.chars().all(|c| c.is_ascii_lowercase());
            let approved_prefix = namespace.approved_prefixes.iter().any(|p| *p == word);
            if !simple_lowercase && !approved_prefix {
                errors.push(ValidationError {
                    crate_name: crate_name.to_string(),
                    file_path: cargo_path.to_path_buf(),
                    message: format!(
                        "Crate suffix '{word}' should be a simple lowercase word or an approved prefix",
                    ),
                });
            }
        }
        2 => {
            let (first, second) = (parts[0], parts[1]);

            if AUTO_ALLOWED_SUFFIXES.contains(&second) {
            } else {
                let prefix_approved = namespace.approved_prefixes.iter().any(|p| p == first);
                if !prefix_approved {
                    errors.push(ValidationError {
                        crate_name: crate_name.to_string(),
                        file_path: cargo_path.to_path_buf(),
                        message: format!(
                            "Crate name '{}' has unapproved prefix '{}'. Approved for {}: {:?}",
                            crate_name, first, namespace.name, namespace.approved_prefixes
                        ),
                    });
                }
            }
        }
        3 => {
            let (prefix, _, last) = (parts[0], parts[1], parts[2]);

            let prefix_approved = namespace.approved_prefixes.iter().any(|p| p == prefix);
            let suffix_allowed = AUTO_ALLOWED_SUFFIXES.contains(&last);

            if !prefix_approved || !suffix_allowed {
                errors.push(ValidationError {
                    crate_name: crate_name.to_string(),
                    file_path: cargo_path.to_path_buf(),
                    message: format!(
                        "Crate name '{crate_name}' has unapproved structure. Expected {ns}_<word>, {ns}_<approved>_<word>, or ending in _types/_test/_tests",
                        ns = namespace.name
                    ),
                });
            }
        }
        _ => {
            errors.push(ValidationError {
                crate_name: crate_name.to_string(),
                file_path: cargo_path.to_path_buf(),
                message: format!(
                    "Crate name '{crate_name}' has too many underscore-separated parts"
                ),
            });
        }
    }

    errors
}

fn check_test_crate_has_prefix(
    crate_name: &str,
    all_crate_names: &HashSet<String>,
    cargo_path: &Path,
    config: &Config,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();

    if let Some(namespace) = config.get_namespace(crate_name) {
        if namespace
            .test_crate_exceptions
            .iter()
            .any(|e| e == crate_name)
        {
            return errors;
        }
    }

    for suffix in ["_test", "_tests"] {
        if let Some(prefix_crate) = crate_name.strip_suffix(suffix) {
            if !all_crate_names.contains(prefix_crate) {
                errors.push(ValidationError {
                    crate_name: crate_name.to_string(),
                    file_path: cargo_path.to_path_buf(),
                    message: format!(
                        "Test crate '{crate_name}' requires corresponding crate '{prefix_crate}' which was not found"
                    ),
                });
            }
            break;
        }
    }

    errors
}

fn is_workspace_dependency(item: &Item) -> bool {
    if let Some(table) = item.as_inline_table() {
        return table.get("workspace").and_then(toml_edit::Value::as_bool) == Some(true);
    }
    if let Some(table) = item.as_table_like() {
        return table.get("workspace").and_then(toml_edit::Item::as_bool) == Some(true);
    }
    false
}

fn check_workspace_dependencies(
    crate_name: &str,
    doc: &DocumentMut,
    cargo_path: &Path,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let dep_sections = ["dependencies", "dev-dependencies", "build-dependencies"];

    for section in dep_sections {
        if let Some(deps) = doc.get(section).and_then(|d| d.as_table_like()) {
            for (dep_name, dep_value) in deps.iter() {
                if !is_workspace_dependency(dep_value) {
                    errors.push(ValidationError {
                        crate_name: crate_name.to_string(),
                        file_path: cargo_path.to_path_buf(),
                        message: format!(
                            "Dependency '{dep_name}' in [{section}] must use '{{ workspace = true }}' format"
                        ),
                    });
                }
            }
        }
    }

    if let Some(target) = doc.get("target").and_then(|t| t.as_table_like()) {
        for (target_name, target_data) in target.iter() {
            if let Some(target_table) = target_data.as_table_like() {
                for section in dep_sections {
                    if let Some(deps) = target_table.get(section).and_then(|d| d.as_table_like()) {
                        for (dep_name, dep_value) in deps.iter() {
                            if !is_workspace_dependency(dep_value) {
                                errors.push(ValidationError {
                                    crate_name: crate_name.to_string(),
                                    file_path: cargo_path.to_path_buf(),
                                    message: format!(
                                        "Dependency '{dep_name}' in [target.'{target_name}'.{section}] must use '{{ workspace = true }}' format"
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    errors
}

fn check_dependency_restrictions(
    crate_name: &str,
    doc: &DocumentMut,
    cargo_path: &Path,
    config: &Config,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let dep_sections = ["dependencies", "dev-dependencies", "build-dependencies"];

    let mut all_deps: Vec<(&str, &str)> = Vec::new();

    for section in dep_sections {
        if let Some(deps) = doc.get(section).and_then(|d| d.as_table_like()) {
            for (dep_name, _) in deps.iter() {
                all_deps.push((dep_name, section));
            }
        }
    }

    let mut applicable_rules: Vec<&DependencyRule> = config.dependency_rules.iter().collect();

    if let Some(namespace) = config.get_namespace(crate_name) {
        applicable_rules.extend(namespace.dependency_rules.iter());
    }

    for (dep_name, section) in all_deps {
        for rule in &applicable_rules {
            if rule.regular_deps_only && section != "dependencies" {
                continue;
            }

            if rule.matches_dependency(dep_name) && !rule.is_allowed(crate_name, config) {
                errors.push(ValidationError {
                    crate_name: crate_name.to_string(),
                    file_path: cargo_path.to_path_buf(),
                    message: format!(
                        "Crate '{}' is not allowed to use '{}' (found in [{}]). {}",
                        crate_name, dep_name, section, rule.reason
                    ),
                });
            }
        }
    }

    errors
}

fn check_dependencies_sorted(
    crate_name: &str,
    doc: &DocumentMut,
    cargo_path: &Path,
    config: &Config,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let dep_sections = ["dependencies", "dev-dependencies", "build-dependencies"];

    for section in dep_sections {
        if let Some(deps) = doc.get(section).and_then(|d| d.as_table_like()) {
            let dep_names: Vec<&str> = deps.iter().map(|(k, _)| k).collect();
            if dep_names.is_empty() {
                continue;
            }

            let mut internal: Vec<&str> = dep_names
                .iter()
                .copied()
                .filter(|n| is_internal_dep(n, config))
                .collect();
            let mut external: Vec<&str> = dep_names
                .iter()
                .copied()
                .filter(|n| !is_internal_dep(n, config))
                .collect();

            internal.sort_by_key(|s| s.to_lowercase());
            external.sort_by_key(|s| s.to_lowercase());
            let expected: Vec<&str> = internal.into_iter().chain(external).collect();

            if dep_names != expected {
                let mut seen_external = false;
                let mut has_grouping_issue = false;
                for name in &dep_names {
                    if is_internal_dep(name, config) {
                        if seen_external {
                            has_grouping_issue = true;
                            break;
                        }
                    } else {
                        seen_external = true;
                    }
                }

                if has_grouping_issue {
                    errors.push(ValidationError {
                        crate_name: crate_name.to_string(),
                        file_path: cargo_path.to_path_buf(),
                        message: format!(
                            "Dependencies in [{section}] have internal deps interleaved with external deps. Internal deps should come first."
                        ),
                    });
                } else {
                    errors.push(ValidationError {
                        crate_name: crate_name.to_string(),
                        file_path: cargo_path.to_path_buf(),
                        message: format!(
                            "Dependencies in [{section}] are not sorted. Expected internal first (sorted), then external (sorted)."
                        ),
                    });
                }
            }
        }
    }

    errors
}

fn sort_dependencies_table(table: &mut Table, config: &Config) {
    let entries: Vec<(String, Item)> = table
        .iter()
        .map(|(k, v)| {
            let mut item = v.clone();
            if let Some(inline) = item.as_inline_table_mut() {
                inline.decor_mut().clear();
                inline.set_dotted(false);
            }
            (k.to_string(), item)
        })
        .collect();

    let mut internal: Vec<(String, Item)> = entries
        .iter()
        .filter(|(k, _)| is_internal_dep(k, config))
        .cloned()
        .collect();
    let mut external: Vec<(String, Item)> = entries
        .iter()
        .filter(|(k, _)| !is_internal_dep(k, config))
        .cloned()
        .collect();

    internal.sort_by_key(|a| a.0.to_lowercase());
    external.sort_by_key(|a| a.0.to_lowercase());

    let has_internal = !internal.is_empty();
    let has_external = !external.is_empty();

    table.clear();

    for (key, value) in internal {
        table.insert(&key, value);
    }

    for (key, value) in external {
        table.insert(&key, value);
    }

    let _ = (has_internal, has_external);
}

fn convert_to_workspace_dep(item: &Item) -> Item {
    let mut new_table = InlineTable::new();
    new_table.insert("workspace", Value::Boolean(Formatted::new(true)));

    if let Some(table) = item.as_inline_table() {
        if let Some(features) = table.get("features") {
            new_table.insert("features", features.clone());
        }
    } else if let Some(table) = item.as_table_like() {
        if let Some(features) = table.get("features") {
            if let Some(arr) = features.as_array() {
                new_table.insert("features", Value::Array(arr.clone()));
            }
        }
    }

    Item::Value(Value::InlineTable(new_table))
}

fn fix_cargo_toml(
    cargo_path: &Path,
    workspace_deps: &HashSet<String>,
    config: &Config,
) -> std::io::Result<bool> {
    let content = std::fs::read_to_string(cargo_path)?;
    let mut doc: DocumentMut = content.parse().map_err(|e| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, format!("Parse error: {e}"))
    })?;

    let mut modified = false;
    let dep_sections = ["dependencies", "dev-dependencies", "build-dependencies"];

    for section in dep_sections {
        if let Some(deps) = doc.get_mut(section).and_then(|d| d.as_table_mut()) {
            if deps.is_empty() {
                continue;
            }

            let keys: Vec<String> = deps.iter().map(|(k, _)| k.to_string()).collect();
            for key in keys {
                if let Some(item) = deps.get(&key) {
                    if !is_workspace_dependency(item) && workspace_deps.contains(&key) {
                        let new_item = convert_to_workspace_dep(item);
                        deps.insert(&key, new_item);
                    }
                }
            }

            sort_dependencies_table(deps, config);
            modified = true;
        }
    }

    if modified {
        use std::io::Write;
        let file = std::fs::File::create(cargo_path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(doc.to_string().as_bytes())?;
        writer.flush()?;
        writer.into_inner()?.sync_all()?;
    }

    Ok(modified)
}

fn format_toml_file(path: &Path) -> std::io::Result<bool> {
    let content = std::fs::read_to_string(path)?;

    let formatted = taplo::formatter::format(
        &content,
        taplo::formatter::Options {
            align_entries: false,
            align_comments: true,
            align_single_comments: true,
            array_trailing_comma: true,
            array_auto_expand: true,
            array_auto_collapse: false,
            compact_arrays: false,
            compact_inline_tables: false,
            inline_table_expand: false,
            compact_entries: false,
            column_width: 100,
            indent_tables: false,
            indent_entries: false,
            indent_string: "  ".to_string(),
            trailing_newline: true,
            reorder_keys: false,
            reorder_arrays: false,
            allowed_blank_lines: 1,
            crlf: false,
        },
    );

    if formatted != content {
        use std::io::Write;
        let file = std::fs::File::create(path)?;
        let mut writer = std::io::BufWriter::new(file);
        writer.write_all(formatted.as_bytes())?;
        writer.flush()?;
        writer.into_inner()?.sync_all()?;
        Ok(true)
    } else {
        Ok(false)
    }
}

fn format_all_cargo_tomls(
    crate_dirs: &[PathBuf],
    workspace_cargo: &Path,
) -> std::io::Result<usize> {
    let mut count = 0;

    if format_toml_file(workspace_cargo)? {
        count += 1;
    }

    for crate_dir in crate_dirs {
        let cargo_toml = crate_dir.join("Cargo.toml");
        if cargo_toml.exists() {
            if format_toml_file(&cargo_toml)? {
                count += 1;
            }
        }
    }

    Ok(count)
}

fn load_crates(crate_dirs: &[PathBuf], config: &Config) -> Vec<CrateInfo> {
    crate_dirs
        .iter()
        .filter_map(|dir| {
            CrateInfo::load(dir).or_else(|| {
                eprintln!("Warning: Failed to load crate at {}", dir.display());
                None
            })
        })
        .filter(|info| !config.is_ignored_crate(&info.crate_name))
        .collect()
}

const STOW_TEMPLATE: &str = include_str!("stow_template.toml");

const STOW_TEMPLATE_MINIMAL: &str = r#"# cargo-stow configuration
# See https://github.com/boundaryml/baml/tree/main/baml_language/crates/tools_stow for documentation

[[namespaces]]
name = "myproject"
approved_prefixes = []
test_crate_exceptions = []
"#;

fn run_init(workspace_root: &Path, minimal: bool) {
    let stow_toml = workspace_root.join("stow.toml");

    if stow_toml.exists() {
        eprintln!("Error: stow.toml already exists at {}", stow_toml.display());
        eprintln!("Remove it first if you want to regenerate.");
        std::process::exit(1);
    }

    let template = if minimal {
        STOW_TEMPLATE_MINIMAL
    } else {
        STOW_TEMPLATE
    };

    if let Err(e) = std::fs::write(&stow_toml, template) {
        eprintln!("Error: Failed to write stow.toml: {e}");
        std::process::exit(1);
    }

    println!("✅ Created {}", stow_toml.display());
    println!();
    println!("Next steps:");
    println!("  1. Edit stow.toml to configure your namespace(s)");
    println!("  2. Run `cargo stow` to validate your workspace");
    println!("  3. Run `cargo stow --fix` to auto-fix sortable issues");
}

fn main() {
    let Cargo::Stow(args) = Cargo::parse();

    let ManifestSelection {
        root_dir: manifest_root,
        manifest_path: workspace_cargo,
        is_workspace,
    } = find_best_manifest().expect("Could not find Cargo.toml");

    let metadata = load_metadata(&workspace_cargo);
    let workspace_root = PathBuf::from(metadata.workspace_root.as_str());

    if let Some(Command::Init { minimal }) = args.command {
        run_init(&workspace_root, minimal);
        return;
    }

    let config = match Config::load(&workspace_root) {
        Ok(config) => config,
        Err(ConfigError::NotFound) => {
            eprintln!("Error: No stow.toml found.");
            eprintln!();
            eprintln!("Run `cargo stow init` to create a configuration file.");
            eprintln!();
            eprintln!("Alternatively, add [workspace.metadata.stow] to your Cargo.toml.");
            std::process::exit(1);
        }
        Err(ConfigError::ParseError(msg)) => {
            eprintln!("Error: {msg}");
            std::process::exit(1);
        }
    };

    // Load workspace dependencies
    let workspace_deps = get_workspace_dependencies(&workspace_cargo);

    println!("Selected Cargo.toml: {}", workspace_cargo.display());
    if is_workspace {
        println!("Workspace root: {}", workspace_root.display());
    }
    println!();

    let mut discovered_crate_dirs = workspace_crate_dirs(&metadata, &workspace_root);
    if discovered_crate_dirs.is_empty() {
        discovered_crate_dirs.push(manifest_root);
    }
    let workspace_member_ids: HashSet<_> = metadata.workspace_members.iter().collect();
    let mut workspace_member_names: HashSet<String> = HashSet::new();
    for package in &metadata.packages {
        if workspace_member_ids.contains(&package.id) {
            workspace_member_names.insert(package.name.to_string());
        }
    }
    let member_roots = if is_workspace {
        workspace_member_roots(&workspace_root, &workspace_cargo)
    } else {
        vec![workspace_root.clone()]
    };

    let mut crates = load_crates(&discovered_crate_dirs, &config);
    let crate_dirs: Vec<PathBuf> = crates
        .iter()
        .filter_map(|info| info.cargo_path.parent().map(PathBuf::from))
        .collect();

    let all_crate_names: HashSet<String> = crates.iter().map(|c| c.crate_name.clone()).collect();

    if args.fix {
        println!("🔧 Fixing crates...\n");
        let mut total_fixed = 0;

        for crate_info in &crates {
            match fix_cargo_toml(&crate_info.cargo_path, &workspace_deps, &config) {
                Ok(true) => {
                    println!("Fixed {}", crate_info.crate_name);
                    total_fixed += 1;
                }
                Ok(false) => {}
                Err(e) => {
                    eprintln!("Error fixing {}: {e}", crate_info.crate_name);
                }
            }
        }

        if total_fixed > 0 {
            println!("\n✅ Fixed {total_fixed} file(s)");

            println!("\nFormatting TOML files...");
            match format_all_cargo_tomls(&crate_dirs, &workspace_cargo) {
                Ok(formatted) => {
                    if formatted > 0 {
                        println!("Formatted {formatted} file(s)");
                    }
                }
                Err(e) => {
                    eprintln!("Warning: formatting failed: {e}");
                }
            }

            println!("\nRe-running validation...\n");

            for crate_info in &mut crates {
                if let Err(e) = crate_info.reload() {
                    eprintln!("Warning: Failed to reload {}: {e}", crate_info.crate_name);
                }
            }
        } else {
            println!("No fixes needed.\n");
        }
    }

    let mut all_errors: Vec<ValidationError> = Vec::new();

    for crate_dir in &crate_dirs {
        all_errors.extend(check_no_nested_crates(
            crate_dir,
            &workspace_root,
            &member_roots,
        ));
    }

    for crate_info in &crates {
        if args.verbose {
            println!("Checking crate: {}", crate_info.crate_name);
        }

        all_errors.extend(check_crate_name_matches_folder(
            &crate_info.folder_name,
            &crate_info.doc,
            &crate_info.cargo_path,
            &config,
        ));
        all_errors.extend(check_crate_naming_convention(
            &crate_info.folder_name,
            &crate_info.doc,
            &crate_info.cargo_path,
            &config,
        ));
        all_errors.extend(check_test_crate_has_prefix(
            &crate_info.crate_name,
            &all_crate_names,
            &crate_info.cargo_path,
            &config,
        ));
        all_errors.extend(check_workspace_dependencies(
            &crate_info.crate_name,
            &crate_info.doc,
            &crate_info.cargo_path,
        ));
        all_errors.extend(check_dependency_restrictions(
            &crate_info.crate_name,
            &crate_info.doc,
            &crate_info.cargo_path,
            &config,
        ));
        all_errors.extend(check_dependencies_sorted(
            &crate_info.crate_name,
            &crate_info.doc,
            &crate_info.cargo_path,
            &config,
        ));
    }

    let mut used_workspace_deps: HashSet<String> = HashSet::new();
    for crate_info in &crates {
        used_workspace_deps.extend(collect_dep_names(&crate_info.doc));
    }
    for dep_name in &workspace_deps {
        if workspace_member_names.contains(dep_name) {
            continue;
        }
        if !used_workspace_deps.contains(dep_name) {
            all_errors.push(ValidationError {
                crate_name: "workspace".to_string(),
                file_path: workspace_cargo.clone(),
                message: format!("Workspace dependency '{dep_name}' is not used by any crate"),
            });
        }
    }

    if all_errors.is_empty() {
        println!("✅ All crates passed validation!");
        std::process::exit(0);
    }

    println!("❌ Found {} validation error(s):\n", all_errors.len());

    let mut errors_by_crate: BTreeMap<String, Vec<&ValidationError>> = BTreeMap::new();
    for error in &all_errors {
        errors_by_crate
            .entry(error.crate_name.clone())
            .or_default()
            .push(error);
    }

    for (crate_name, crate_errors) in &errors_by_crate {
        println!("  {crate_name}:");
        for error in crate_errors {
            println!("    • {}", error.message);
        }
        println!();
    }

    std::process::exit(1);
}
