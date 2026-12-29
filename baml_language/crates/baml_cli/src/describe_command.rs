#![allow(clippy::print_stderr)]

use std::{
    io::{self, Write},
    path::PathBuf,
};

use anyhow::Result;
use baml_db::{ProjectDatabase, SourceFile, SourceRoot, baml_compiler2_hir};
use baml_ide::{ResolvedTarget, SymbolDescription, describe};
use clap::Args;
use serde::Serialize;
use text_size::{TextRange, TextSize};

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, OutputFormat, Report, Style},
    project_session::ProjectSession,
    util::{line_number_at_offset, relative_path},
};

/// Describe BAML symbols and language concepts.
///
/// With no name, lists symbols in the current project. A name can identify a
/// project symbol, builtin package, namespace, type, member, or BAML keyword.
/// Builtin documentation works outside a project, so `baml describe baml` is
/// the entry point for exploring the complete standard library.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  List project symbols:
    baml describe

  Describe the standard library:
    baml describe baml

  Describe a namespace:
    baml describe baml.json

  Describe a class:
    baml describe Array

  Describe a method:
    baml describe String.split

  Describe a keyword:
    baml describe match

  Search for something by what it does:
    baml describe --search 'read a file'")]
pub struct DescribeArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    #[command(flatten)]
    pub package: crate::project_load::PackageArg,

    /// Search, list, or describe across every package of the workspace.
    #[arg(
        long,
        default_value_t = false,
        conflicts_with = "package",
        help_heading = "Package options"
    )]
    pub workspace: bool,

    /// Symbol, namespace, package, or keyword. Omit to list project symbols.
    pub name: Option<String>,

    /// Search names *and* docstrings for NAME, instead of resolving it.
    ///
    /// `describe` answers "what is this called"; `--search` answers "what does
    /// this", which is the question you have when you know the job and not the
    /// name: `baml describe --search 'read a file'`. Matching is on whole words
    /// of names and of docstrings, best first, so it finds a symbol whose
    /// documentation uses your words even when its name does not.
    #[arg(long, help_heading = "Output options")]
    pub search: bool,

    /// Omit the `references` section from symbol descriptions.
    #[arg(long, default_value_t = false, help_heading = "Output options")]
    pub no_refs: bool,

    /// Show the complete item body without line-limit truncation.
    #[arg(long, default_value_t = false, help_heading = "Output options")]
    pub body: bool,

    /// How much text to show: search results, listing rows, or lines of one
    /// description. Defaults to 30, except listings, which are complete.
    /// `--output-format json` is never cut.
    ///
    /// With `--output-format json`, a package name (`root`, `baml`) exports
    /// the whole package surface as one versioned document. Cross-package
    /// references are self-describing ids like `T:baml.time.Duration`: the
    /// prefix is the kind (`T:` type, `V:` value, `M:` method, `F:` field,
    /// `E:` variant, `A:` associated type).
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..),
        help_heading = "Output options"
    )]
    pub limit: Option<u16>,
}

/// Rows or lines shown in text mode when `--limit` is not given.
const DEFAULT_LIMIT: u16 = 30;

/// Rendering options for [`write_description_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescribeOptions {
    /// Whether to include the `references` section.
    pub include_refs: bool,
    /// When `true`, render the complete item body without line-limit truncation.
    pub full_body: bool,
}

impl Default for DescribeOptions {
    fn default() -> Self {
        Self {
            include_refs: true,
            full_body: false,
        }
    }
}

/// What `describe` found. Owns the database so text rendering can highlight
/// source; JSON is never truncated.
pub(crate) struct DescribeReport {
    db: ProjectDatabase,
    root: PathBuf,
    limit: Option<usize>,
    options: DescribeOptions,
    found: Found,
}

enum Found {
    Nothing,
    Search(Vec<baml_ide::SearchHit>),
    Keyword(String),
    Listing(Vec<baml_ide::ListingEntry>),
    /// A whole package's surface, for `--output-format json`.
    Export(serde_json::Value),
    One(Box<SymbolDescription>),
    Many(Vec<SymbolDescription>),
}

impl Serialize for DescribeReport {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let describe = |desc| {
            description_to_json(
                &self.db,
                desc,
                usize::MAX,
                &self.root,
                self.options.include_refs,
            )
        };
        match &self.found {
            Found::Nothing => serializer.serialize_unit(),
            Found::Search(hits) => hits.serialize(serializer),
            Found::Keyword(name) => render_keyword_json(name).serialize(serializer),
            Found::Listing(entries) => listing_to_json(entries, &self.root).serialize(serializer),
            Found::Export(export) => export.serialize(serializer),
            Found::One(desc) => describe(desc).serialize(serializer),
            Found::Many(descs) => serializer.collect_seq(descs.iter().map(describe)),
        }
    }
}

impl Report for DescribeReport {
    /// An unknown name has no description; the suggestions are on stderr.
    fn is_silent(&self) -> bool {
        matches!(self.found, Found::Nothing)
    }

    fn text(&self, mut out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let limit = self.limit.unwrap_or(usize::from(DEFAULT_LIMIT));
        match &self.found {
            Found::Nothing | Found::Export(_) => Ok(()),
            Found::Search(hits) => {
                for hit in hits.iter().take(limit) {
                    let summary = hit
                        .summary
                        .as_deref()
                        .map(|s| format!("  // {s}"))
                        .unwrap_or_default();
                    writeln!(out, "{:<16} {:<40}{summary}", hit.kind, hit.path)?;
                }
                Ok(())
            }
            Found::Keyword(name) => write_keyword(&mut out, style, name),
            Found::Listing(entries) => {
                let shown = self.limit.map_or(entries.len(), |n| n.min(entries.len()));
                write_listing(&mut out, style, &entries[..shown], &self.root)?;
                if shown < entries.len() {
                    writeln!(
                        out,
                        "... {} more (use `--limit {}` for all)",
                        entries.len() - shown,
                        entries.len()
                    )?;
                }
                Ok(())
            }
            Found::One(desc) => write_description_with_options(
                &mut out,
                style,
                &self.db,
                desc,
                limit,
                &self.root,
                self.options,
            ),
            Found::Many(descs) => {
                for (i, desc) in descs.iter().enumerate() {
                    if i > 0 {
                        writeln!(out)?;
                    }
                    write_description_with_options(
                        &mut out,
                        style,
                        &self.db,
                        desc,
                        limit,
                        &self.root,
                        self.options,
                    )?;
                }
                Ok(())
            }
        }
    }
}

/// Find FQNs across the packages `viewer` can name — its own and the ones it
/// reaches by name — that are fuzzy-similar to `name`.
///
/// Used to power "did you mean?" hints when a path doesn't resolve. Returns up
/// to `limit` candidates sorted by Jaro-Winkler similarity (descending).
pub fn suggest_similar(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
    limit: usize,
) -> Vec<String> {
    suggest_similar_kinded(db, viewer, name, limit)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

/// Like [`suggest_similar`], but pairs each suggestion with its definition kind
/// (`None` for namespace/package paths) so callers can color the leaf by kind.
pub fn suggest_similar_kinded(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
    limit: usize,
) -> Vec<(String, Option<baml_ide::DefinitionKind>)> {
    use baml_compiler2_hir::package::package_items;

    type Kind = Option<baml_ide::DefinitionKind>;
    let mut all_paths: Vec<(String, Kind)> = Vec::new();

    // A suggestion is a suggestion, so the stdlib's internal helpers stay
    // out of it — unless the name that failed to resolve reached for one,
    // which is exactly when suggesting its neighbours helps.
    let internals = baml_ide::Internals::for_query(name);

    // The viewer's own package: items (kinded) + namespace dotted paths (no
    // kind).
    for entry in baml_ide::list_package_items(db, viewer, viewer, internals) {
        all_paths.push((entry.fqn(), Some(entry.kind)));
    }
    let own_items = package_items(db, viewer);
    for ns_path in own_items.namespaces.keys() {
        if !ns_path.is_empty() {
            all_paths.push((
                ns_path
                    .iter()
                    .map(baml_db::Name::as_str)
                    .collect::<Vec<_>>()
                    .join("."),
                None,
            ));
        }
    }

    // Every package the viewer reaches by name: the name itself + item paths
    // + namespaces.
    for dependency in viewer.dependencies(db) {
        let (pkg_name, pkg) = (&dependency.name, dependency.root);
        all_paths.push((pkg_name.as_str().to_string(), None));
        for entry in baml_ide::list_package_items(db, viewer, pkg, internals) {
            all_paths.push((entry.fqn(), Some(entry.kind)));
        }
        let pkg_info = package_items(db, pkg);
        for ns_path in pkg_info.namespaces.keys() {
            if !ns_path.is_empty() {
                let dotted = ns_path
                    .iter()
                    .map(baml_db::Name::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                all_paths.push((format!("{}.{dotted}", pkg_name.as_str()), None));
            }
        }
    }

    // Match case-insensitively: agents shouldn't need to remember casing to
    // get a useful "did you mean?" hint. `strsim::jaro_winkler` is case-
    // sensitive, so we lowercase both sides before scoring.
    let needle_lower = name.to_ascii_lowercase();
    let mut scored: Vec<(f64, String, Kind)> = all_paths
        .into_iter()
        .map(|(p, kind)| {
            let p_lower = p.to_ascii_lowercase();
            // Jaro-Winkler on lowercased strings handles typos; substring
            // presence is an extra boost for cases like "Confg" → "Config".
            let mut score = strsim::jaro_winkler(&p_lower, &needle_lower);
            if p_lower.contains(&needle_lower) {
                score += 0.15;
            }
            (score, p, kind)
        })
        .filter(|(s, _, _)| *s > 0.7)
        .collect();

    // Sort by score desc, then alphabetically for stability.
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    // Dedup adjacent duplicates after sort.
    scored.dedup_by(|a, b| a.1 == b.1);
    scored
        .into_iter()
        .take(limit)
        .map(|(_, p, kind)| (p, kind))
        .collect()
}

/// Print a "Did you mean?" hint for `name` to stderr if any similar paths exist.
fn print_did_you_mean(db: &ProjectDatabase, viewer: SourceRoot, name: &str) {
    let suggestions = suggest_similar_kinded(db, viewer, name, 5);
    if !suggestions.is_empty() {
        eprintln!();
        eprintln!("did you mean:");
        // did-you-mean writes to stderr, so use a stderr-bound painter (gets the
        // stderr color decision, never stdout's).
        let painter = crate::paint::Painter::stderr();
        for (s, kind) in suggestions {
            eprintln!("  {}", painter.fqn_opt(&s, kind));
        }
    }
}

/// Returns `true` when `name` resolves to a real keyword topic or existing
/// built-in type / built-in member (excluding non-existent dotted members like
/// `string.custom_str` so a workspace member named `string` is not shadowed).
fn builtin_target_exists(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    all_files: &[baml_db::SourceFile],
    name: &str,
) -> bool {
    baml_builtins2::has_describe_topic(name)
        || match baml_ide::resolve_builtin_type_target(db, name) {
            Some(ResolvedTarget::Member {
                parent,
                member_name,
            }) => {
                !describe::describe_item_member(db, viewer, all_files, parent, member_name.as_str())
                    .is_empty()
            }
            Some(_) => true,
            None => false,
        }
}

/// Returns the workspace-addressable prefix (`<member>` or `<member>.root`)
/// for a local item path inside `member_root`, inserting `.root` whenever the
/// leading segment is shadowed by a dependency edge on `member_root`, is
/// `"root"`, or `<member>.<local_path>` would be hijacked by an existing
/// built-in topic/member (e.g. member `string` defining `length` →
/// `string.root.length`).
fn workspace_local_prefix(
    db: &ProjectDatabase,
    member_root: SourceRoot,
    all_files: &[baml_db::SourceFile],
    member_name: &str,
    local_path: &str,
) -> String {
    let first_seg = local_path.split('.').next().unwrap_or(local_path);
    let shadowed_by_dep = first_seg == baml_compiler2_hir::package::ROOT_SEGMENT
        || baml_compiler2_hir::package::dependency_named(
            db,
            member_root,
            &baml_db::Name::new(first_seg),
        )
        .is_some();
    let candidate = format!("{member_name}.{local_path}");
    if shadowed_by_dep || builtin_target_exists(db, member_root, all_files, &candidate) {
        format!(
            "{member_name}.{}",
            baml_compiler2_hir::package::ROOT_SEGMENT
        )
    } else {
        member_name.to_string()
    }
}

/// Qualify `local_path` inside `member_root` for `describe --workspace`.
fn qualify_workspace_local_path(
    db: &ProjectDatabase,
    member_root: SourceRoot,
    all_files: &[baml_db::SourceFile],
    member_name: &str,
    local_path: &str,
) -> String {
    let prefix = workspace_local_prefix(db, member_root, all_files, member_name, local_path);
    format!("{prefix}.{local_path}")
}

/// Qualify a [`baml_ide::ListingEntry`] for `describe --workspace` output so
/// both text and JSON paths resolve unambiguously back to the owning package.
#[allow(clippy::too_many_arguments)]
fn qualify_workspace_listing_entry(
    db: &ProjectDatabase,
    viewer_root: SourceRoot,
    viewer_name: &str,
    listed_root: SourceRoot,
    member_roots: &[SourceRoot],
    member_names: &[String],
    all_files: &[baml_db::SourceFile],
    entry: &mut baml_ide::ListingEntry,
) {
    if let Some(owner_idx) = member_roots.iter().position(|&r| r == listed_root) {
        let owner_name = &member_names[owner_idx];
        let local_path = if entry.ns_path.is_empty() {
            entry.item_name.as_str().to_string()
        } else {
            let parts: Vec<&str> = entry.ns_path.iter().map(baml_db::Name::as_str).collect();
            format!("{}.{}", parts.join("."), entry.item_name.as_str())
        };
        let prefix = workspace_local_prefix(db, listed_root, all_files, owner_name, &local_path);
        entry.package_name = baml_db::Name::new(prefix);
        entry.is_own = false;
    } else if listed_root.kind(db) != baml_db::SourceRootKind::Stdlib {
        // Use the manifest dependency edge name on `viewer_root` rather than
        // `Viewpoint`'s display label so shadowed aliases still resolve.
        let edge_name = viewer_root
            .dependencies(db)
            .iter()
            .find(|d| d.root == listed_root)
            .map(|d| d.name.as_str())
            .unwrap_or_else(|| entry.package_name.as_str());
        entry.package_name = baml_db::Name::new(format!("{viewer_name}.{edge_name}"));
        entry.is_own = false;
    }
}

/// Print a "Did you mean?" hint aggregated across every workspace member,
/// with every suggestion qualified for `describe --workspace` lookup.
fn print_did_you_mean_workspace(
    db: &ProjectDatabase,
    viewers: &[SourceRoot],
    member_names: &[String],
    name: &str,
) {
    use baml_compiler2_hir::package::package_items;

    type Kind = Option<baml_ide::DefinitionKind>;
    let all_files = baml_compiler2_hir::compiler2_all_files(db);
    let internals = baml_ide::Internals::for_query(name);
    let member_set: std::collections::HashSet<SourceRoot> = viewers.iter().copied().collect();
    let mut seen_deps: std::collections::HashSet<SourceRoot> = member_set.clone();
    let mut all_paths: Vec<(String, Kind)> = Vec::new();

    for (&viewer, member_name) in viewers.iter().zip(member_names.iter()) {
        // Suggest `<member>.root` when a builtin owns the bare package spelling
        // (e.g. a member named `string`) so pasting the hint back opens the
        // member package rather than the builtin type.
        let pkg_suggestion = if builtin_target_exists(db, viewer, &all_files, member_name) {
            format!(
                "{member_name}.{}",
                baml_compiler2_hir::package::ROOT_SEGMENT
            )
        } else {
            member_name.clone()
        };
        all_paths.push((pkg_suggestion, None));
        for entry in baml_ide::list_package_items(db, viewer, viewer, internals) {
            let local_path = entry.fqn();
            all_paths.push((
                qualify_workspace_local_path(db, viewer, &all_files, member_name, &local_path),
                Some(entry.kind),
            ));
        }
        let own_items = package_items(db, viewer);
        for ns_path in own_items.namespaces.keys() {
            if !ns_path.is_empty() {
                let dotted = ns_path
                    .iter()
                    .map(baml_db::Name::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                all_paths.push((
                    qualify_workspace_local_path(db, viewer, &all_files, member_name, &dotted),
                    None,
                ));
            }
        }
        for dependency in viewer.dependencies(db) {
            if !seen_deps.insert(dependency.root) {
                continue;
            }
            let is_stdlib = dependency.root.kind(db) == baml_db::SourceRootKind::Stdlib;
            let pkg_prefix = if is_stdlib {
                dependency.name.as_str().to_string()
            } else {
                format!("{member_name}.{}", dependency.name.as_str())
            };
            all_paths.push((pkg_prefix.clone(), None));
            for mut entry in baml_ide::list_package_items(db, viewer, dependency.root, internals) {
                if !is_stdlib {
                    entry.package_name = baml_db::Name::new(&pkg_prefix);
                    entry.is_own = false;
                }
                all_paths.push((entry.fqn(), Some(entry.kind)));
            }
            let pkg_info = package_items(db, dependency.root);
            for ns_path in pkg_info.namespaces.keys() {
                if !ns_path.is_empty() {
                    let dotted = ns_path
                        .iter()
                        .map(baml_db::Name::as_str)
                        .collect::<Vec<_>>()
                        .join(".");
                    all_paths.push((format!("{pkg_prefix}.{dotted}"), None));
                }
            }
        }
    }

    let needle_lower = name.to_ascii_lowercase();
    let mut scored: Vec<(f64, String, Kind)> = all_paths
        .into_iter()
        .map(|(p, kind)| {
            let p_lower = p.to_ascii_lowercase();
            let leaf_lower = p_lower.rsplit('.').next().unwrap_or(&p_lower);
            let mut score = strsim::jaro_winkler(&p_lower, &needle_lower)
                .max(strsim::jaro_winkler(leaf_lower, &needle_lower));
            if p_lower.contains(&needle_lower) {
                score += 0.15;
            }
            (score, p, kind)
        })
        .filter(|(s, _, _)| *s > 0.7)
        .collect();

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    scored.dedup_by(|a, b| a.1 == b.1);
    scored.truncate(5);

    if !scored.is_empty() {
        eprintln!();
        eprintln!("did you mean:");
        let painter = crate::paint::Painter::stderr();
        for (_, s, kind) in scored {
            eprintln!("  {}", painter.fqn_opt(&s, kind));
        }
    }
}

/// Dispatch a name string to a `ResolvedTarget`, resolving from `viewer` —
/// the user's package.
///
/// Handles the package-name prefix routing (the viewer's own package vs. the
/// packages it reaches by name) and delegates within-package path resolution
/// to `baml_ide::resolve_target`.
///
/// - Empty string or `"root"` → `Package(viewer)`
/// - `"baml"` → `Package(baml)`
/// - `"baml.env"` → `resolve_target(baml_pkg, "env")` → `Namespace`
/// - `"foo.bar.Baz"` → `resolve_target(viewer, "foo.bar.Baz")` → `Item`
pub fn dispatch<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    dispatch_with_options(db, viewer, name, true)
}

fn dispatch_with_options<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
    allow_builtins: bool,
) -> Option<ResolvedTarget<'db>> {
    if name.is_empty() {
        return Some(ResolvedTarget::Package(viewer));
    }

    if allow_builtins {
        // Lowercase primitive/keyword aliases resolve to their builtin `baml`
        // companion class — `string` → `baml.String`, `image` → `baml.media.Image`,
        // `json` → `baml.json.json`. Also handles drilling into a member,
        // `string.length` → `baml.String.length`. Checked before the keyword
        // crosswalk so `baml describe string` shows the class (with its methods),
        // not keyword docs.
        if let Some(target) = baml_ide::resolve_builtin_type_target(db, name) {
            return Some(target);
        }

        // Check for keyword (BAML or TS/JS crosswalk) before package routing.
        if baml_builtins2::has_describe_topic(name) {
            return Some(ResolvedTarget::Keyword(name.to_string()));
        }
    }

    // `root` is the viewer's own package, as it is in source.
    if name == baml_compiler2_hir::package::ROOT_SEGMENT {
        return Some(ResolvedTarget::Package(viewer));
    }

    // Force own-package resolution with the `root.` prefix.
    if let Some(rest) = name.strip_prefix("root.") {
        return baml_ide::resolve_target(db, viewer, rest);
    }

    let (first, rest) = name.split_once('.').unwrap_or((name, ""));

    // A package the viewer reaches by name shadows a namespace of its own
    // spelled the same.
    if let Some(pkg) =
        baml_compiler2_hir::package::dependency_named(db, viewer, &baml_db::Name::new(first))
    {
        return if rest.is_empty() {
            Some(ResolvedTarget::Package(pkg))
        } else {
            baml_ide::resolve_target(db, pkg, rest)
        };
    }

    // The viewer's own package.
    if let Some(target) = baml_ide::resolve_target(db, viewer, name) {
        return Some(target);
    }

    if allow_builtins {
        resolve_unqualified_builtin_member(db, name)
    } else {
        None
    }
}

/// Resolve `Array.reduce`/`String.split`-style builtin class member lookups.
///
/// Bare builtin class names are discoverable through the describe fallback, but
/// dotted member paths need a structural target before rendering can drill into
/// the method. This retry is intentionally after user-package lookup so a user
/// class named `Array` still owns `Array.foo`; `baml.Array.foo` remains the
/// explicit builtin spelling.
fn resolve_unqualified_builtin_member<'db>(
    db: &'db ProjectDatabase,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    let (class_name, _) = name.split_once('.')?;
    let baml_pkg = baml_compiler2_hir::package::lang_roots(db).get(baml_db::LangPackage::Baml)?;
    let baml_items = baml_compiler2_hir::package::package_items(db, baml_pkg);
    let root_ns: Vec<baml_db::Name> = Vec::new();
    let class_name = baml_db::Name::new(class_name);

    baml_items.lookup_type(&root_ns, &class_name)?;
    baml_ide::resolve_target(db, baml_pkg, name)
}

impl Command for DescribeArgs {
    type Output = DescribeReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<DescribeReport>> {
        // Introspection never requires a `baml.toml`: with no project, we
        // fall back to a stdlib-only "default state" so `baml describe
        // baml.String` works anywhere. An empty user-file set is therefore
        // expected, not an error; unresolved names still surface through
        // the per-target "No symbol found" + did-you-mean paths below.
        let json = cx.format != OutputFormat::Text;
        let options = DescribeOptions {
            include_refs: !self.no_refs,
            full_body: self.body,
        };
        if self.workspace {
            return self.in_workspace(cx, json, options);
        }
        let session = match ProjectSession::open_lenient(
            cx.project_dir.as_deref(),
            self.package.package.as_deref(),
            "baml describe",
        ) {
            Ok(session) => session,
            // The standard library is the same whichever package is meant, and
            // whatever is wrong with them.
            Err(error) if self.package.package.is_none() => {
                return self.in_stdlib(cx, json, options)?.ok_or(error);
            }
            Err(error) => return Err(error),
        };
        // Parallel index prime: describe queries the whole-package aggregates,
        // which otherwise derive serially.
        session.prime();
        let (db, package, root) = (session.db, session.package, session.resolved.package.root);
        let name = self.name.as_deref().unwrap_or("");
        let (found, status) = self.find(&db, package, name, json)?;
        Ok(Outcome::new(
            DescribeReport {
                db,
                root,
                limit: self.limit.map(usize::from),
                options,
                found,
            },
            status,
        ))
    }
}

impl DescribeArgs {
    /// Search, list, or describe across every package of the workspace (`--workspace`).
    fn in_workspace(
        &self,
        cx: &CommandContext,
        json: bool,
        options: DescribeOptions,
    ) -> Result<Outcome<DescribeReport>> {
        let name = self.name.as_deref().unwrap_or("");
        let scope = crate::project_load::Scope::open_lenient(cx.project_dir.as_deref())?;
        let display_root = scope
            .workspace
            .clone()
            .or_else(|| scope.packages.first().map(|p| p.root.clone()))
            .unwrap_or_else(|| PathBuf::from("."));
        let is_standalone = scope.workspace.is_none();
        let selected = scope.many(&crate::project_load::PackagesArgs {
            packages: Vec::new(),
            workspace: true,
        })?;
        let resolved = crate::project_load::read_packages_lenient(&selected)?;
        let mut member_names = Vec::with_capacity(selected.len());
        for pkg in &selected {
            // Only admit a standalone package's name into the workspace selector
            // namespace when it came from a validated manifest `[package].name`.
            // A folder-derived fallback name (e.g. a manifestless or broken-manifest
            // directory named `baml` or `team.demo`) stays scoped as `root` so it
            // cannot capture `baml` or break dot-splitting.
            let has_validated_name = pkg.text.is_some()
                && pkg
                    .manifest
                    .package
                    .as_ref()
                    .and_then(|p| p.name.as_deref())
                    .is_some()
                && pkg.problems.is_empty();
            let display_name = if is_standalone && !has_validated_name {
                baml_compiler2_hir::package::ROOT_SEGMENT.to_string()
            } else {
                pkg.name.clone()
            };
            member_names.push(display_name);
        }
        let (db, member_roots) = crate::project_load::build_db_from_packages(&resolved)?;
        let all_files = baml_compiler2_hir::compiler2_all_files(&db);
        baml_db::prime_file_indexes_parallel(&db);

        let primary = *member_roots
            .first()
            .ok_or_else(|| anyhow::anyhow!("workspace has no packages"))?;

        let (found, status) = if self.search {
            let limit = match self.limit {
                Some(limit) => usize::from(limit),
                None if json => usize::MAX,
                None => usize::from(DEFAULT_LIMIT),
            };
            let member_set: std::collections::HashSet<SourceRoot> =
                member_roots.iter().copied().collect();
            let mut seen_pkgs: std::collections::HashSet<SourceRoot> = member_set.clone();
            let mut hits: Vec<baml_ide::SearchHit> = Vec::new();
            let mut seen_hits: std::collections::HashSet<(&'static str, String)> =
                std::collections::HashSet::new();

            // 1. Search each workspace member with itself as viewer, rewriting
            //    `root.` prefixes via `qualify_workspace_local_path` so shadowed
            //    dependency aliases and builtin-name collisions stay addressable.
            for (&root, member_name) in member_roots.iter().zip(member_names.iter()) {
                for mut hit in baml_ide::search_ranked(&db, root, &[root], name, usize::MAX) {
                    if let Some(rest) = hit.path.strip_prefix("root.") {
                        hit.path =
                            qualify_workspace_local_path(&db, root, &all_files, member_name, rest);
                    } else if !hit.path.contains('[') {
                        hit.path = qualify_workspace_local_path(
                            &db,
                            root,
                            &all_files,
                            member_name,
                            &hit.path,
                        );
                    }
                    if seen_hits.insert((hit.kind, hit.path.clone())) {
                        hits.push(hit);
                    }
                }
            }

            // 2. Search non-member dependencies (stdlib keeps `baml.*`; external
            //    deps use the manifest alias `<member_name>.<dep.name>.*` so
            //    shadowed display labels still resolve back to the dependency).
            for (&root, member_name) in member_roots.iter().zip(member_names.iter()) {
                for dep in root.dependencies(&db) {
                    if !seen_pkgs.insert(dep.root) {
                        continue;
                    }
                    let is_stdlib = dep.root.kind(&db) == baml_db::SourceRootKind::Stdlib;
                    let vp_prefix = baml_ide::render::package_address(&db, root, dep.root);
                    for mut hit in baml_ide::search_ranked(&db, root, &[dep.root], name, usize::MAX)
                    {
                        if !is_stdlib {
                            let rest_after_prefix = hit
                                .path
                                .strip_prefix(vp_prefix.as_str())
                                .and_then(|s| s.strip_prefix('.'));
                            // Ordinary dependency hits start with `<vp_prefix>.<item>`
                            // (and member hits have >= 3 segments: `<vp_prefix>.<type>.<member>`).
                            // Free `implement` methods emit `<Receiver>.<method>` without a
                            // package prefix, so keep the receiver segment intact.
                            if let Some(suffix) = rest_after_prefix
                                .filter(|rest| hit.kind != "method" || rest.contains('.'))
                            {
                                hit.path = format!("{member_name}.{}.{suffix}", dep.name.as_str());
                            } else if !hit.path.contains('[') {
                                hit.path =
                                    format!("{member_name}.{}.{}", dep.name.as_str(), hit.path);
                            }
                        }
                        if seen_hits.insert((hit.kind, hit.path.clone())) {
                            hits.push(hit);
                        }
                    }
                }
            }

            hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
            hits.truncate(limit);
            if hits.is_empty() {
                eprintln!("no symbol matches: {name}");
                print_did_you_mean_workspace(&db, &member_roots, &member_names, name);
            }
            (Found::Search(hits), ExitCode::Success)
        } else if name.is_empty() {
            let internals = baml_ide::Internals::for_query("");
            let mut entries = Vec::new();
            for (&root, member_name) in member_roots.iter().zip(member_names.iter()) {
                for mut entry in baml_ide::list_package_items(&db, root, root, internals) {
                    qualify_workspace_listing_entry(
                        &db,
                        root,
                        member_name,
                        root,
                        &member_roots,
                        &member_names,
                        &all_files,
                        &mut entry,
                    );
                    entries.push(entry);
                }
            }
            if entries.is_empty() {
                eprintln!("no symbols found");
                (Found::Nothing, ExitCode::Failure)
            } else {
                (Found::Listing(entries), ExitCode::Success)
            }
        } else {
            let (first, rest) = name.split_once('.').unwrap_or((name, ""));
            // Check keyword / built-in type topics before workspace member
            // names so a member named e.g. `string` does not shadow
            // `string.length` or `string`. For dotted builtin members like
            // `string.custom_str`, only give builtin precedence when the
            // builtin member actually exists; otherwise fall through to the
            // `string` workspace member.
            if builtin_target_exists(&db, primary, &all_files, name) {
                self.find(&db, primary, name, json)?
            } else if let Some(idx) = member_names.iter().position(|m| m == first) {
                let target_root = member_roots[idx];
                let member_name = &member_names[idx];
                let (mut found, status) = self.find_scoped(
                    &db,
                    target_root,
                    rest,
                    json,
                    Some(target_root.files(&db)),
                    false,
                    Some(member_name.as_str()),
                )?;
                if let Found::Listing(ref mut entries) = found {
                    let listed_root = match dispatch_with_options(&db, target_root, rest, false) {
                        Some(
                            ResolvedTarget::Package(pkg)
                            | ResolvedTarget::Namespace { package: pkg, .. },
                        ) => pkg,
                        _ => target_root,
                    };
                    for entry in entries.iter_mut() {
                        qualify_workspace_listing_entry(
                            &db,
                            target_root,
                            member_name,
                            listed_root,
                            &member_roots,
                            &member_names,
                            &all_files,
                            entry,
                        );
                    }
                }
                (found, status)
            } else {
                // Try resolving across every workspace member package.
                let mut descs: Vec<SymbolDescription> = Vec::new();
                let mut seen_spans: std::collections::HashSet<(
                    baml_db::SourceFile,
                    text_size::TextRange,
                )> = std::collections::HashSet::new();
                let mut ns_entries: Vec<baml_ide::ListingEntry> = Vec::new();
                let mut seen_ns_entries: std::collections::HashSet<(
                    baml_compiler2_hir::contributions::DefinitionKind,
                    baml_db::SourceFile,
                    Vec<baml_db::Name>,
                    baml_db::Name,
                )> = std::collections::HashSet::new();
                let mut pkg_matches: Vec<(SourceRoot, &str, SourceRoot)> = Vec::new();
                let mut seen_pkg_targets: Vec<SourceRoot> = Vec::new();
                for (&member_root, member_name) in member_roots.iter().zip(member_names.iter()) {
                    // Existing builtin targets were already handled above via
                    // `builtin_target_exists`, so disable builtin dispatch here
                    // to avoid hijacking a dependency alias like `string.custom_str`.
                    match dispatch_with_options(&db, member_root, name, false) {
                        Some(ResolvedTarget::Item(def)) => {
                            if let Some(desc) =
                                describe::describe_by_definition(&db, member_root, &all_files, def)
                                && seen_spans.insert((desc.file, desc.item_range))
                            {
                                descs.push(desc);
                            }
                        }
                        Some(ResolvedTarget::Member {
                            parent,
                            member_name,
                        }) => {
                            for desc in describe::describe_item_member(
                                &db,
                                member_root,
                                &all_files,
                                parent,
                                member_name.as_str(),
                            ) {
                                if seen_spans.insert((desc.file, desc.item_range)) {
                                    descs.push(desc);
                                }
                            }
                        }
                        Some(ResolvedTarget::Package(listed)) => {
                            pkg_matches.push((member_root, member_name.as_str(), listed));
                            if !seen_pkg_targets.contains(&listed) {
                                seen_pkg_targets.push(listed);
                            }
                        }
                        Some(ResolvedTarget::Namespace {
                            package: listed,
                            ns_path,
                        }) => {
                            let internals = baml_ide::Internals::for_query(name);
                            let entries = baml_ide::list_namespace_items(
                                &db,
                                member_root,
                                listed,
                                &ns_path,
                                internals,
                            )
                            .unwrap_or_default();
                            for mut entry in entries {
                                qualify_workspace_listing_entry(
                                    &db,
                                    member_root,
                                    member_name,
                                    listed,
                                    &member_roots,
                                    &member_names,
                                    &all_files,
                                    &mut entry,
                                );
                                if seen_ns_entries.insert((
                                    entry.kind,
                                    entry.file,
                                    entry.ns_path.clone(),
                                    entry.item_name.clone(),
                                )) {
                                    ns_entries.push(entry);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if descs.is_empty() && seen_pkg_targets.len() == 1 {
                    let (viewer_root, viewer_name, listed) = pkg_matches[0];
                    if json {
                        let export = baml_ide::export_package(&db, viewer_root, listed);
                        (
                            Found::Export(serde_json::to_value(&export)?),
                            ExitCode::Success,
                        )
                    } else {
                        let internals = baml_ide::Internals::for_query(name);
                        let mut entries =
                            baml_ide::list_package_items(&db, viewer_root, listed, internals);
                        for entry in &mut entries {
                            qualify_workspace_listing_entry(
                                &db,
                                viewer_root,
                                viewer_name,
                                listed,
                                &member_roots,
                                &member_names,
                                &all_files,
                                entry,
                            );
                        }
                        if entries.is_empty() {
                            eprintln!("no symbols found");
                            (Found::Nothing, ExitCode::Failure)
                        } else {
                            (Found::Listing(entries), ExitCode::Success)
                        }
                    }
                } else if descs.is_empty() && seen_pkg_targets.len() > 1 {
                    let qualified: Vec<String> = pkg_matches
                        .iter()
                        .map(|(_, m, _)| format!("`{m}.{name}`"))
                        .collect();
                    eprintln!(
                        "ambiguous package alias `{name}` refers to multiple packages; \
                         specify one of: {}",
                        qualified.join(", ")
                    );
                    (Found::Nothing, ExitCode::Failure)
                } else if descs.is_empty() && !ns_entries.is_empty() {
                    (Found::Listing(ns_entries), ExitCode::Success)
                } else {
                    if descs.is_empty() {
                        // Exact-name fallback: describe each workspace member's
                        // own files with that member as viewer so local symbols
                        // retain their bodies rather than appearing as foreign
                        // dependencies, then apply global exact-name tier
                        // precedence (top-level items > members > locals).
                        for &member_root in &member_roots {
                            for desc in
                                describe::describe(&db, member_root, member_root.files(&db), name)
                            {
                                if seen_spans.insert((desc.file, desc.item_range)) {
                                    descs.push(desc);
                                }
                            }
                        }
                        let exact_tier = |desc: &SymbolDescription| -> u8 {
                            match desc.kind {
                                describe::SymbolKind::Local { .. } => 2,
                                describe::SymbolKind::Member { .. } => 1,
                                _ => 0,
                            }
                        };
                        if let Some(best_tier) = descs.iter().map(exact_tier).min() {
                            descs.retain(|d| exact_tier(d) == best_tier);
                        }
                        // Fall back to remaining compiler-visible files (stdlib/deps).
                        if descs.is_empty() {
                            for desc in describe::describe(&db, primary, &all_files, name) {
                                if seen_spans.insert((desc.file, desc.item_range)) {
                                    descs.push(desc);
                                }
                            }
                        }
                    }
                    match descs.len() {
                        0 => {
                            eprintln!("no symbol found: {name}");
                            print_did_you_mean_workspace(&db, &member_roots, &member_names, name);
                            (Found::Nothing, ExitCode::Failure)
                        }
                        1 => (Found::One(Box::new(descs.remove(0))), ExitCode::Success),
                        _ => (Found::Many(descs), ExitCode::Success),
                    }
                }
            }
        };

        Ok(Outcome::new(
            DescribeReport {
                db,
                root: display_root,
                limit: self.limit.map(usize::from),
                options,
                found,
            },
            status,
        ))
    }

    /// What the name means in the standard library alone, if anything.
    fn in_stdlib(
        &self,
        cx: &CommandContext,
        json: bool,
        options: DescribeOptions,
    ) -> Result<Option<Outcome<DescribeReport>>> {
        let name = self.name.as_deref().unwrap_or("");
        if self.search || name.is_empty() || name == baml_compiler2_hir::package::ROOT_SEGMENT {
            return Ok(None);
        }
        let session = ProjectSession::projectless(cx.project_dir.as_deref())?;
        session.prime();
        let (db, package, root) = (session.db, session.package, session.resolved.package.root);
        if dispatch(&db, package, name).is_none() {
            let files = baml_compiler2_hir::compiler2_all_files(&db);
            // A parameter or a field may share its name with anything.
            let is_item = |found: &SymbolDescription| {
                !matches!(
                    found.kind,
                    describe::SymbolKind::Member { .. } | describe::SymbolKind::Local { .. }
                )
            };
            let matches = describe::describe(&db, package, &files, name);
            if !matches.iter().any(is_item) {
                return Ok(None);
            }
        }
        let (found, status) = self.find(&db, package, name, json)?;
        Ok(Some(Outcome::new(
            DescribeReport {
                db,
                root,
                limit: self.limit.map(usize::from),
                options,
                found,
            },
            status,
        )))
    }

    fn find(
        &self,
        db: &ProjectDatabase,
        package: SourceRoot,
        name: &str,
        json: bool,
    ) -> Result<(Found, ExitCode)> {
        self.find_scoped(db, package, name, json, None, true, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn find_scoped(
        &self,
        db: &ProjectDatabase,
        package: SourceRoot,
        name: &str,
        json: bool,
        fallback_files: Option<&[baml_db::SourceFile]>,
        allow_builtins: bool,
        workspace_member: Option<&str>,
    ) -> Result<(Found, ExitCode)> {
        let not_found = || {
            eprintln!("no symbol found: {name}");
            if let Some(member_name) = workspace_member {
                print_did_you_mean_workspace(db, &[package], &[member_name.to_string()], name);
            } else {
                print_did_you_mean(db, package, name);
            }
            Ok((Found::Nothing, ExitCode::Failure))
        };
        let found = |found| Ok((found, ExitCode::Success));
        // A listing is a menu of a package or namespace, so the stdlib's
        // internal helpers stay out of it, by the same rule every other
        // surface uses: what the reader wrote decides.
        let listed_internals = baml_ide::Internals::for_query(name);

        if self.search {
            // The user's package and every package it reaches by name: the
            // ones a hit's path can address.
            let packages: Vec<SourceRoot> = std::iter::once(package)
                .chain(
                    package
                        .dependencies(db)
                        .iter()
                        .map(|dependency| dependency.root),
                )
                .collect();
            let limit = match self.limit {
                Some(limit) => usize::from(limit),
                None if json => usize::MAX,
                None => usize::from(DEFAULT_LIMIT),
            };
            let hits = baml_ide::search_ranked(db, package, &packages, name, limit);
            if hits.is_empty() {
                // Not an error: "nothing does this" is a real answer about the
                // standard library, and the caller asked a question rather than
                // named something that should exist. Fall back to the name
                // suggestions, which are fuzzy where this is literal: a query
                // for `iterate` matches no docstring, because they all say
                // "iterator", but it is close enough to a name to be offered.
                eprintln!("no symbol matches: {name}");
                print_did_you_mean(db, package, name);
            }
            return found(Found::Search(hits));
        }

        match dispatch_with_options(db, package, name, allow_builtins) {
            Some(ResolvedTarget::Keyword(keyword)) => found(Found::Keyword(keyword.to_string())),
            Some(ResolvedTarget::Package(listed)) if json => {
                let export = baml_ide::export_package(db, package, listed);
                found(Found::Export(serde_json::to_value(&export)?))
            }
            Some(ResolvedTarget::Package(listed)) => {
                let entries = baml_ide::list_package_items(db, package, listed, listed_internals);
                if entries.is_empty() {
                    eprintln!("no symbols found");
                    return Ok((Found::Nothing, ExitCode::Failure));
                }
                // Check for name collision: does the user also have an item
                // matching the package name? Only hint when the bare name named
                // a package the user's package reaches, not a user item.
                let pkg_name = name.split('.').next().unwrap_or(name);
                let names_dependency = baml_compiler2_hir::package::dependency_named(
                    db,
                    package,
                    &baml_db::Name::new(pkg_name),
                )
                .is_some();
                if names_dependency && baml_ide::resolve_target(db, package, pkg_name).is_some() {
                    eprintln!(
                        "note: your project also defines `{pkg_name}`. \
                         Use `baml describe root.{pkg_name}` to see your definition."
                    );
                }
                found(Found::Listing(entries))
            }
            Some(ResolvedTarget::Namespace {
                package: listed,
                ns_path,
            }) => {
                let entries =
                    baml_ide::list_namespace_items(db, package, listed, &ns_path, listed_internals)
                        .unwrap_or_default();
                if entries.is_empty() {
                    eprintln!("no symbols found in namespace");
                    return Ok((Found::Nothing, ExitCode::Failure));
                }
                found(Found::Listing(entries))
            }
            Some(ResolvedTarget::Item(def)) => {
                let files = baml_compiler2_hir::compiler2_all_files(db);
                match describe::describe_by_definition(db, package, &files, def) {
                    Some(desc) => found(Found::One(Box::new(desc))),
                    None => not_found(),
                }
            }
            Some(ResolvedTarget::Member {
                parent,
                member_name,
            }) => {
                let files = baml_compiler2_hir::compiler2_all_files(db);
                let mut descs = describe::describe_item_member(
                    db,
                    package,
                    &files,
                    parent,
                    member_name.as_str(),
                );
                match descs.len() {
                    0 => not_found(),
                    1 => found(Found::One(Box::new(descs.remove(0)))),
                    // Several impls of the class provide a method of this
                    // name; each description carries its block's head, so
                    // show them all, exactly like an ambiguous bare name.
                    _ => found(Found::Many(descs)),
                }
            }
            None => {
                // Exact-name fallback: an unqualified name may live in any
                // namespace of any package (`Point` declared under
                // `shapes/`), or be a local (parameter, let binding). Scan
                // the allowed files and show every match.
                let owned_files;
                let files = match fallback_files {
                    Some(files) => files,
                    None => {
                        owned_files = baml_compiler2_hir::compiler2_all_files(db);
                        &owned_files
                    }
                };
                let matches = describe::describe(db, package, files, name);
                if matches.is_empty() {
                    return not_found();
                }
                found(Found::Many(matches))
            }
        }
    }
}

/// Render keyword documentation to a writer.
pub fn write_keyword(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    name: &str,
) -> std::io::Result<()> {
    if let Some(doc) = baml_builtins2::language_topic(name) {
        writeln!(w, "{} — {}", painter.keyword(name), doc.summary)?;
        if let Some(ref syntax) = doc.syntax {
            writeln!(w)?;
            writeln!(w, "Syntax:")?;
            for line in syntax.trim_end().lines() {
                writeln!(w, "  {}", painter.fragment(line))?;
            }
        }
        if let Some(ref details) = doc.details {
            writeln!(w)?;
            writeln!(w, "{details}")?;
        }
    } else if let Some(doc) = baml_builtins2::typescript_crosswalk_topic(name) {
        writeln!(w, "{} — {}", painter.keyword(name), doc.message)?;
        if let Some(ref see) = doc.see {
            writeln!(w)?;
            writeln!(w, "see: `baml describe {}`", painter.fragment(see))?;
        }
    }
    Ok(())
}

/// Render keyword documentation as JSON.
fn render_keyword_json(name: &str) -> serde_json::Value {
    if let Some(doc) = baml_builtins2::language_topic(name) {
        serde_json::json!({
            "type": "keyword",
            "name": name,
            "summary": doc.summary,
            "syntax": doc.syntax,
            "details": doc.details,
        })
    } else if let Some(doc) = baml_builtins2::typescript_crosswalk_topic(name) {
        serde_json::json!({
            "type": "crosswalk",
            "name": name,
            "message": doc.message,
            "see": doc.see,
        })
    } else {
        serde_json::json!(null)
    }
}

// The full-output hint is computed before sections are rendered, so fixed
// layout groups have explicit costs shared by the planner and renderer.
const ITEM_HEADER_COST: usize = 1;
const SECTION_HEADER_COST: usize = 2;
const CONTAINER_SECTION_COST: usize = 3;
const LIST_ENTRY_COST: usize = 1;

/// Render a SymbolDescription to a writer with default options.
pub fn write_description(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
) -> std::io::Result<()> {
    write_description_with_options(
        w,
        painter,
        db,
        desc,
        budget,
        project_root,
        DescribeOptions::default(),
    )
}

/// Render a SymbolDescription to a writer with explicit [`DescribeOptions`].
pub fn write_description_with_options(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
    options: DescribeOptions,
) -> std::io::Result<()> {
    if desc.file.expansion(db).is_none() {
        return write_text_description(w, painter, db, desc, budget, project_root, options);
    }
    let mut text = Vec::new();
    write_text_description(&mut text, painter, db, desc, budget, project_root, options)?;
    // The marks are only for the compiler.
    let text = String::from_utf8_lossy(&text);
    w.write_all(baml_db::without_variable_marks(&text).as_bytes())
}

fn write_text_description(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
    options: DescribeOptions,
) -> std::io::Result<()> {
    let file_path = db.file_location(desc.file);
    let (start_line, end_line) = written_lines(db, desc.file, desc.item_range);

    // ── Header: kind name  (canonical-fqn)  file:start-end ──────────────────
    // The canonical FQN appears in parentheses only when it differs from the
    // bare name (a builtin alias like `string`, or a namespaced/dependency type
    // like `root.ns.Foo`).
    let definition_kind = desc.kind.definition_kind();
    let kind_str = definition_kind.as_str();
    let rel_path = relative_path(file_path, project_root);
    let colors = painter.enabled();
    let hl = crate::paint::Highlighter::new(db);
    let fqn_part = desc
        .kind
        .canonical_fqn()
        .map(|f| format!("  ({})", painter.fqn(f, definition_kind)))
        .unwrap_or_default();
    // An impl-tier method names the block it belongs to — the one thing that
    // tells `Duration.mul` for `Multiply<int>` from the one for
    // `Multiply<bigint>`.
    let implements_part = desc
        .kind
        .implements()
        .map(|head| {
            format!(
                "  ({})",
                painter.fqn(&format!("implements {head}"), definition_kind)
            )
        })
        .unwrap_or_default();
    let name_display = painter.fqn(&desc.name, definition_kind);
    let loc = painter.location(
        file_path,
        &rel_path.display().to_string(),
        &format!("{start_line}-{end_line}"),
    );

    writeln!(
        w,
        "{} {name_display}{fqn_part}{implements_part}  {loc}",
        painter.keyword(kind_str)
    )?;

    let mut lines_used = ITEM_HEADER_COST;

    // ── Body ─────────────────────────────────────────────────────────────────
    // The body slice already includes any leading `///` doc-comments
    // (the CST parser attaches them as the first children of the item
    // node, so they fall inside `node.text_range()` and round-trip
    // through `slice_text`). Rendering `desc.docstring` separately
    // would just duplicate the same lines, so leave the docstring
    // surfacing to JSON consumers and let the body show it once.
    let is_local = matches!(desc.kind, baml_ide::SymbolKind::Local { .. });
    // Interfaces render from the structured member surface (facet-layered),
    // never from a raw source slice, so the highlighted-slice machinery is
    // skipped for them.
    let interface = match &desc.kind {
        baml_ide::SymbolKind::Interface {
            members,
            implementations,
            ..
        } => Some((members.as_slice(), implementations.as_slice())),
        _ => None,
    };
    let raw_full_source: Option<&str> = (options.full_body
        && matches!(
            desc.kind,
            baml_ide::SymbolKind::ConcreteType { .. }
                | baml_ide::SymbolKind::Item {
                    kind: baml_ide::ItemKind::Function,
                    ..
                }
                | baml_ide::SymbolKind::Member {
                    kind: baml_ide::MemberKind::Method,
                    ..
                }
        )
        && desc.file.source_root(db).kind(db) != baml_db::SourceRootKind::Stdlib)
        .then(|| {
            let (text, range) = desc.file.shown(db, desc.item_range);
            let start: usize = range.start().into();
            let end: usize = range.end().into();
            text.get(start..end)
        })
        .flatten();
    let body_lines: Vec<&str> = match raw_full_source {
        Some(slice) => {
            let mut lines: Vec<&str> = slice.lines().collect();
            while lines.first().is_some_and(|l| l.trim().is_empty()) {
                lines.remove(0);
            }
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            lines
        }
        None => desc.full_body.lines().collect(),
    };
    let highlighted_body =
        (colors && interface.is_none()).then(|| hl.range(desc.file, desc.item_range));
    let highlighted_body_lines = highlighted_body.as_deref().map(trim_blank_edge_lines);
    let body_line_count = if let Some((members, _)) = interface {
        interface_full_line_count(desc, members)
    } else {
        highlighted_body_lines
            .as_ref()
            .map_or(body_lines.len(), Vec::len)
    };
    let full_output_budget =
        minimum_full_output_budget(desc, body_line_count, is_local, options.include_refs);

    if let Some((members, implementations)) = interface {
        writeln!(w)?;
        let available_for_body = if options.full_body {
            usize::MAX
        } else {
            budget.saturating_sub(lines_used)
        };
        lines_used += write_interface_body(
            w,
            painter,
            desc,
            members,
            implementations,
            available_for_body,
            full_output_budget,
        )?;
    } else if !is_local {
        // The separator blank line is deliberately not counted against the
        // budget: the body's available-line computation predates the section
        // budgeting below and is a documented guarantee (a fields-only class
        // body must fit at budget 5).
        writeln!(w)?;
        let available_for_body = if options.full_body {
            usize::MAX
        } else {
            budget.saturating_sub(lines_used)
        };

        // Colored TTY output renders the verbatim definition slice through the
        // compiler's semantic tokens. Plain output (pipes, JSON, tests) uses
        // the cleaned body representation.
        if let Some(lines) = highlighted_body_lines.as_deref() {
            lines_used += write_highlighted_body(w, lines, available_for_body, full_output_budget)?;
        } else {
            let was_truncated = body_lines.len() > available_for_body;
            let shown_body_lines;
            if body_lines.len() <= available_for_body {
                for line in &body_lines {
                    writeln!(w, "{line}")?;
                }
                shown_body_lines = body_lines.len();
                lines_used += shown_body_lines;
            } else if available_for_body >= 5 {
                let truncated = truncate_body(&body_lines, available_for_body);
                for line in &truncated {
                    writeln!(w, "{line}")?;
                }
                shown_body_lines = truncated.len();
                lines_used += shown_body_lines;
            } else {
                let elided_text = shape_with_elision(&desc.shape, &desc.full_body);
                let elided_lines: Vec<&str> = elided_text.lines().collect();
                for line in &elided_lines {
                    writeln!(w, "{line}")?;
                }
                shown_body_lines = elided_lines.len();
                lines_used += shown_body_lines;
            }
            if was_truncated {
                writeln!(w)?;
                writeln!(
                    w,
                    "[INFO] showing {shown} of {total} lines; use `--limit {needed}` for full output",
                    shown = shown_body_lines,
                    total = body_lines.len(),
                    needed = full_output_budget,
                )?;
                lines_used += 2;
            }
        }
    }

    // Whatever budget the body didn't consume flows into the list sections
    // below (methods, dependencies, references), in priority order. The
    // budget is soft: section headers are always emitted (so the symbol's
    // surface stays discoverable), entries are never split mid-unit, and
    // anything elided is replaced by an explicit "… <n> more lines" marker.
    let mut render_budget =
        RenderBudget::new(budget.saturating_sub(lines_used), full_output_budget);

    // ── Methods (concrete types) ─────────────────────────────────────────────
    if let baml_ide::SymbolKind::ConcreteType {
        instance_methods,
        static_methods,
        ..
    } = &desc.kind
    {
        write_method_section(
            w,
            db,
            painter,
            project_root,
            "methods",
            instance_methods,
            &mut render_budget,
        )?;
        write_method_section(
            w,
            db,
            painter,
            project_root,
            "static_methods",
            static_methods,
            &mut render_budget,
        )?;
    }

    // ── Container ────────────────────────────────────────────────────────────
    // Always shown in full: it's a single entry and part of the symbol's
    // identity, like the header.
    if let Some(c) = desc.kind.container() {
        writeln!(w)?;
        writeln!(w, "container:")?;
        let c_abs = db.file_location(c.file);
        let c_path = relative_path(c_abs, project_root);
        let c_line = written_line(db, c.file, c.name_span.start());
        write_kind_row(
            w,
            painter,
            c.kind,
            &c.name,
            c_abs,
            &c_path.display().to_string(),
            c_line,
        )?;
        render_budget.consume(CONTAINER_SECTION_COST);
    }

    // ── Dependencies ─────────────────────────────────────────────────────────
    if !desc.dependencies.is_empty() {
        writeln!(w)?;
        writeln!(w, "dependencies:")?;
        render_budget.consume(SECTION_HEADER_COST);
        let mut elided = 0usize;
        for dep in &desc.dependencies {
            if !render_budget.can_start_atomic() {
                elided += 1;
                continue;
            }
            let dep_abs = db.file_location(dep.file);
            let dep_path = relative_path(dep_abs, project_root);
            let dep_line = written_line(db, dep.file, dep.name_span.start());
            write_kind_row(
                w,
                painter,
                dep.kind,
                &dep.name,
                dep_abs,
                &dep_path.display().to_string(),
                dep_line,
            )?;
            render_budget.consume(LIST_ENTRY_COST);
        }
        write_elision_marker(w, elided, render_budget.full_output)?;
    }

    // ── Implementations ──────────────────────────────────────────────────────
    // Interfaces: the impl blocks whose head names this interface — the "who
    // implements it" list, separate from references (which no longer repeat
    // the head mentions these rows own). Concrete types: every impl that
    // applies to the type — of the type first, then the blanket/pattern
    // impls it falls under (rustdoc parity) — each with the methods it
    // provides listed under it, since those belong to that instantiation and
    // target; a dependency's precompiled impl has no site.
    let implementations = kind_implementations(&desc.kind);
    if !implementations.is_empty() {
        writeln!(w)?;
        writeln!(w, "implementations ({}):", implementations.len())?;
        render_budget.consume(SECTION_HEADER_COST);
        let mut elided = 0usize;
        for imp in implementations {
            if !render_budget.can_start_atomic() {
                elided += impl_row_cost(imp);
                continue;
            }
            let display = styled_declaration(painter, &imp.display);
            match &imp.location {
                Some(location) => {
                    let imp_abs = db.file_location(location.file);
                    let imp_path = relative_path(imp_abs, project_root);
                    let imp_line = written_line(db, location.file, location.span.start());
                    let loc = painter.location(
                        imp_abs,
                        &imp_path.display().to_string(),
                        &imp_line.to_string(),
                    );
                    writeln!(w, "  {display}  {loc}")?;
                }
                None => writeln!(w, "  {display}")?,
            }
            render_budget.consume(LIST_ENTRY_COST);
            // What the impl binds and provides, as its block spells them.
            let bindings =
                imp.associated_types
                    .iter()
                    .map(|(name, ty)| format!("type {name} = {ty}"))
                    .chain(imp.field_links.iter().map(|(iface_field, class_field)| {
                        format!("{iface_field} as {class_field}")
                    }));
            for binding in bindings {
                if !render_budget.can_start_atomic() {
                    elided += LIST_ENTRY_COST;
                    continue;
                }
                writeln!(w, "    {}", styled_declaration(painter, &binding))?;
                render_budget.consume(LIST_ENTRY_COST);
            }
            for m in &imp.methods {
                let unit_cost = method_line_cost(m);
                if !render_budget.can_start_atomic() {
                    elided += unit_cost;
                    continue;
                }
                write_method_row(w, db, painter, project_root, "    ", m)?;
                render_budget.consume(unit_cost);
            }
        }
        write_elision_marker(w, elided, render_budget.full_output)?;
    }

    // ── References ───────────────────────────────────────────────────────────
    // Lowest priority: references are the first thing to give way under a
    // tight budget. Omitted entirely when `--no-refs` is passed.
    if options.include_refs {
        writeln!(w)?;
        writeln!(w, "references ({}):", desc.references.len())?;
        render_budget.consume(SECTION_HEADER_COST);
        let mut elided = 0usize;
        for r in &desc.references {
            if !render_budget.can_start_atomic() {
                elided += 1;
                continue;
            }
            let ref_abs = db.file_location(r.file);
            let ref_path = relative_path(ref_abs, project_root);
            // Where macros were run, the colors are of the text that they made,
            // and the line shown is the one that the user wrote.
            let preview = if colors && r.file.expansion(db).is_none() {
                let h = hl.enclosing_line(r.file, r.range);
                if h.is_empty() {
                    r.line_text.trim().to_string()
                } else {
                    h
                }
            } else {
                r.line_text.trim().to_string()
            };
            let loc = painter.location(
                ref_abs,
                &ref_path.display().to_string(),
                &r.line_number.to_string(),
            );
            writeln!(w, "  {loc}  {preview}")?;
            render_budget.consume(LIST_ENTRY_COST);
        }
        write_elision_marker(w, elided, render_budget.full_output)?;
    }

    Ok(())
}

/// Every line an interface body renders at full disclosure: the item
/// docstring, the block skeleton (header + one declaration per member +
/// closing brace), each member docstring, and each defaulted body's extra
/// lines beyond the declaration it replaces. Shared by the renderer's
/// truncation report and the full-output budget planner.
fn interface_full_line_count(
    desc: &SymbolDescription,
    members: &[baml_ide::InterfaceMember],
) -> usize {
    let doc_lines = doc_line_count(desc.docstring.as_deref());
    let facets: usize = members
        .iter()
        .map(|member| doc_line_count(member.docstring.as_deref()) + member_body_extra_lines(member))
        .sum();
    doc_lines + interface_skeleton_lines(desc, members) + facets
}

/// The always-rendered part of the interface body: header + one declaration
/// line per member + closing brace. An interface with no structured members
/// (empty, or a resolver-less fallback) falls back to its shape's line count.
fn interface_skeleton_lines(
    desc: &SymbolDescription,
    members: &[baml_ide::InterfaceMember],
) -> usize {
    if members.is_empty() {
        desc.shape.lines().count()
    } else {
        2 + members.len()
    }
}

fn doc_line_count(docstring: Option<&str>) -> usize {
    docstring.map_or(0, |doc| doc.lines().count())
}

/// A defaulted body's cost beyond the declaration line it replaces.
fn member_body_extra_lines(member: &baml_ide::InterfaceMember) -> usize {
    member
        .body
        .as_deref()
        .map_or(0, |body| body.lines().count().saturating_sub(1))
}

/// Style a one-line declaration that is not parseable on its own — a bare
/// method signature, an `implement … for …` head — by classifying it with an
/// empty `{}` body appended and stripping the body back off the styled text.
/// The fragment highlighter refuses text that does not parse, and these rows
/// are body-less forms only interface bodies (or nothing) admit; `{}` is
/// punctuation the classifier never styles, so it survives the round trip
/// verbatim — including through the plain fallback for a declaration that
/// still does not parse.
fn styled_declaration(painter: &crate::paint::Painter, declaration: &str) -> String {
    let styled = painter.fragment(&format!("{declaration} {{}}"));
    match styled.strip_suffix(" {}") {
        Some(bare) => bare.to_string(),
        None => styled,
    }
}

/// The full cost of the sections that OUTRANK a defaulted body's disclosure —
/// dependencies and implementations; not references, which stay the lowest
/// priority overall (an interface is a top-level item, so it structurally has
/// no container section). A body is an interface's least important facet
/// (the ruling: signature, then docstring, then body), so the body layer
/// admits only from budget these sections will not consume.
fn interface_higher_section_cost(
    desc: &SymbolDescription,
    implementations: &[baml_ide::ImplRow],
) -> usize {
    let mut cost = 0;
    if !desc.dependencies.is_empty() {
        cost += SECTION_HEADER_COST + desc.dependencies.len() * LIST_ENTRY_COST;
    }
    if !implementations.is_empty() {
        cost += SECTION_HEADER_COST + implementations.iter().map(impl_row_cost).sum::<usize>();
    }
    cost
}

/// Render an interface body with facet-layered budgeting.
///
/// The member ENUMERATION — header, one declaration per member, closing
/// brace — always renders in full: it is the interface's identity, and a
/// complete listing is what lets the reader drill into a specific member
/// instead of paging the whole thing. Docstrings are then admitted while
/// budget remains — the item's own first, then the members' in declaration
/// priority order (associated types, fields, required methods, defaulted
/// methods) — and defaulted bodies last, replacing their `{ ... }`-marked
/// declaration line. A facet is atomic: it renders whole or not at all (it
/// may start on the last remaining line and run over, the same rule the
/// list sections use), so a docstring is never cut mid-sentence.
///
/// Colored output classifies the assembled block as ONE fragment — the
/// reconstruction is a valid interface declaration, where any single line
/// in isolation is not, and the fragment highlighter refuses text that
/// does not parse.
///
/// Returns the number of lines written (excluding the caller's separator
/// blank line).
fn write_interface_body(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    desc: &SymbolDescription,
    members: &[baml_ide::InterfaceMember],
    implementations: &[baml_ide::ImplRow],
    available: usize,
    full_output_budget: usize,
) -> std::io::Result<usize> {
    // Facet admission. `remaining` covers only the disclosure layers; the
    // skeleton is unconditional.
    let mut remaining = available.saturating_sub(interface_skeleton_lines(desc, members));
    let admit = |cost: usize, remaining: &mut usize| -> bool {
        // A zero-cost facet (an absent docstring; a one-line body that costs
        // nothing over its declaration) is always disclosed.
        if cost == 0 {
            return true;
        }
        if *remaining == 0 {
            return false;
        }
        *remaining = remaining.saturating_sub(cost);
        true
    };
    let item_doc_admitted = admit(doc_line_count(desc.docstring.as_deref()), &mut remaining);
    let docs_admitted: Vec<bool> = members
        .iter()
        .map(|member| admit(doc_line_count(member.docstring.as_deref()), &mut remaining))
        .collect();
    // Bodies are the lowest disclosure layer: they admit only from budget the
    // higher-ranked sections below the block will not consume, and only when
    // they fit WHOLE — the `{ ... }`-marked declaration already shows, so an
    // atomic-start overshoot would buy nothing a drill-in doesn't.
    let mut body_budget =
        remaining.saturating_sub(interface_higher_section_cost(desc, implementations));
    let bodies_admitted: Vec<bool> = members
        .iter()
        .map(|member| {
            let cost = member_body_extra_lines(member);
            if cost <= body_budget {
                body_budget -= cost;
                true
            } else {
                false
            }
        })
        .collect();

    // The fragment highlighter refuses text that does not parse, and every
    // line here is un-parseable in isolation — so the block is assembled
    // FIRST and classified ONCE: the reconstruction (docstring, header,
    // member declarations, admitted bodies) is itself a valid interface
    // declaration. The one non-syntax piece — a defaulted method's `{ ... }`
    // marker — is held out of the classified text (its bodyless signature is
    // valid interface syntax) and re-appended per line after styling, which
    // is safe because no styling run ever crosses a newline.
    let mut lines: Vec<(String, bool)> = Vec::new();
    fn push_doc(lines: &mut Vec<(String, bool)>, doc: &str, indent: &str) {
        for line in doc.lines() {
            let text = if line.is_empty() {
                format!("{indent}///")
            } else {
                format!("{indent}/// {line}")
            };
            lines.push((text, false));
        }
    }

    if item_doc_admitted && let Some(doc) = desc.docstring.as_deref() {
        push_doc(&mut lines, doc, "");
    }

    if members.is_empty() {
        // No structured members: the shape (bare header, or a resolver-less
        // fallback) is the whole block.
        lines.extend(desc.shape.lines().map(|line| (line.to_string(), false)));
    } else {
        // The header line (`interface Foo<T> requires Bar {`) is the shape's
        // first line; declarations and the close come from the structured
        // surface, so the two renderings cannot disagree about a member.
        let header = desc.shape.lines().next().unwrap_or_default();
        lines.push((header.to_string(), false));
        for (i, member) in members.iter().enumerate() {
            if docs_admitted[i]
                && let Some(doc) = member.docstring.as_deref()
            {
                push_doc(&mut lines, doc, "    ");
            }
            if bodies_admitted[i]
                && let Some(body) = member.body.as_deref()
            {
                lines.extend(body.lines().map(|line| (line.to_string(), false)));
            } else if let Some(bare) = member.declaration.strip_suffix(" { ... }") {
                // Only a defaulted method's declaration carries the marker;
                // stripping it here is what re-appends it below.
                lines.push((format!("    {bare}"), true));
            } else {
                lines.push((format!("    {}", member.declaration), false));
            }
        }
        lines.push(("}".to_string(), false));
    }

    let classified = painter.fragment(
        &lines
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    debug_assert_eq!(
        classified.split('\n').count(),
        lines.len().max(1),
        "fragment styling preserves line structure"
    );
    for (styled, (_, marker)) in classified.split('\n').zip(&lines) {
        if *marker {
            writeln!(w, "{styled} {{ ... }}")?;
        } else {
            writeln!(w, "{styled}")?;
        }
    }
    let mut printed = lines.len();

    let total = interface_full_line_count(desc, members);
    if printed < total {
        writeln!(w)?;
        writeln!(
            w,
            "[INFO] showing {printed} of {total} lines; use `--limit {full_output_budget}` for full output",
        )?;
        printed += 2;
    }
    Ok(printed)
}

/// Render the definition body with ANSI highlighting (colored-output path).
///
/// Highlights the verbatim source slice of the item via the compiler's semantic
/// tokens, then applies the soft line budget by line count (so an ANSI escape
/// run is never split). Returns the number of output lines consumed.
fn write_highlighted_body(
    w: &mut impl std::io::Write,
    lines: &[&str],
    available_for_body: usize,
    full_output_budget: usize,
) -> std::io::Result<usize> {
    if lines.len() <= available_for_body {
        for line in lines {
            writeln!(w, "{line}")?;
        }
        return Ok(lines.len());
    }

    // Doesn't fit: show a head/tail window with a skip marker, split purely on
    // line count. One line is reserved for the marker; `saturating_sub` keeps a
    // tiny budget (0..=2) from underflowing or dumping the whole body, and
    // biasing `head` upward favors showing the declaration line.
    let window = available_for_body.saturating_sub(1);
    let head = window.div_ceil(2);
    let tail = window - head;
    for line in &lines[..head] {
        writeln!(w, "{line}")?;
    }
    writeln!(w, "  [... skipped {} lines ...]", lines.len() - head - tail)?;
    for line in &lines[lines.len() - tail..] {
        writeln!(w, "{line}")?;
    }
    writeln!(w)?;
    writeln!(
        w,
        "[INFO] showing {} of {} lines; use `--limit {}` for full output",
        head + tail + 1,
        lines.len(),
        full_output_budget,
    )?;
    Ok(head + tail + 3)
}

fn trim_blank_edge_lines(text: &str) -> Vec<&str> {
    let all: Vec<&str> = text.lines().collect();
    let first = all
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(0);
    let last = all
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(first, |end| end + 1);
    all[first..last].to_vec()
}

/// Tracks the minimum starting budget needed to render every guarded unit.
///
/// Soft overhead is always printed, even after the budget is exhausted, so it
/// only advances `consumed`. A required block must fit in full. An atomic unit
/// may start whenever one line remains, even when its full cost is larger.
#[derive(Default)]
struct BudgetRequirement {
    consumed: usize,
    minimum: usize,
}

struct RenderBudget {
    remaining: usize,
    full_output: usize,
}

impl RenderBudget {
    fn new(remaining: usize, full_output: usize) -> Self {
        Self {
            remaining,
            full_output,
        }
    }

    fn consume(&mut self, cost: usize) {
        self.remaining = self.remaining.saturating_sub(cost);
    }

    fn can_start_atomic(&self) -> bool {
        self.remaining > 0
    }
}

impl BudgetRequirement {
    fn add_soft_overhead(&mut self, cost: usize) {
        self.consumed = self.consumed.saturating_add(cost);
    }

    fn add_required(&mut self, cost: usize) {
        self.add_soft_overhead(cost);
        self.minimum = self.minimum.max(self.consumed);
    }

    fn add_atomic(&mut self, cost: usize) {
        debug_assert!(cost > 0);
        self.minimum = self.minimum.max(self.consumed.saturating_add(1));
        self.add_soft_overhead(cost);
    }
}

fn minimum_full_output_budget(
    desc: &SymbolDescription,
    body_line_count: usize,
    is_local: bool,
    include_refs: bool,
) -> usize {
    let mut required = BudgetRequirement::default();
    let header = ITEM_HEADER_COST;

    if is_local {
        required.add_soft_overhead(header);
    } else {
        required.add_required(header.saturating_add(body_line_count));
    }

    if let baml_ide::SymbolKind::ConcreteType {
        instance_methods,
        static_methods,
        ..
    } = &desc.kind
    {
        add_method_budget(&mut required, instance_methods);
        add_method_budget(&mut required, static_methods);
    }

    if desc.kind.container().is_some() {
        required.add_soft_overhead(CONTAINER_SECTION_COST);
    }

    if !desc.dependencies.is_empty() {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for _ in &desc.dependencies {
            required.add_atomic(LIST_ENTRY_COST);
        }
    }

    let implementations = kind_implementations(&desc.kind);
    if !implementations.is_empty() {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for imp in implementations {
            required.add_atomic(LIST_ENTRY_COST);
            for _ in 0..imp.associated_types.len() + imp.field_links.len() {
                required.add_atomic(LIST_ENTRY_COST);
            }
            for method in &imp.methods {
                required.add_atomic(method_line_cost(method));
            }
        }
    }

    if include_refs {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for _ in &desc.references {
            required.add_atomic(LIST_ENTRY_COST);
        }
    }

    // Interface default method bodies admit only when `available` leaves enough
    // budget after the interface skeleton, docs, and all higher-ranked sections
    // (`dependencies` + `implementations`), so ensure the advertised `--limit`
    // hint satisfies that admission check even when `--no-refs` omits references.
    if let baml_ide::SymbolKind::Interface {
        members,
        implementations,
        ..
    } = &desc.kind
        && members.iter().any(|m| member_body_extra_lines(m) > 0)
    {
        let iface_bodies_min = header
            .saturating_add(body_line_count)
            .saturating_add(interface_higher_section_cost(desc, implementations));
        required.minimum = required.minimum.max(iface_bodies_min);
    }

    required.minimum
}

/// The implementations a described symbol lists: an interface's implementors,
/// a class's applicable impls; empty for every other kind.
fn kind_implementations(kind: &baml_ide::SymbolKind) -> &[baml_ide::ImplRow] {
    match kind {
        baml_ide::SymbolKind::Interface {
            implementations, ..
        }
        | baml_ide::SymbolKind::ConcreteType {
            implementations, ..
        } => implementations,
        baml_ide::SymbolKind::Item { .. }
        | baml_ide::SymbolKind::Member { .. }
        | baml_ide::SymbolKind::Local { .. } => &[],
    }
}

fn add_method_budget(required: &mut BudgetRequirement, methods: &[describe::MethodRef]) {
    if !methods.is_empty() {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for method in methods {
            required.add_atomic(method_line_cost(method));
        }
    }
}

fn method_line_cost(method: &describe::MethodRef) -> usize {
    1 + usize::from(method.docstring.is_some())
}

/// The lines an impl row renders: its header, its bindings (associated
/// types, field links), and every method under it.
fn impl_row_cost(imp: &describe::ImplRow) -> usize {
    LIST_ENTRY_COST
        + (imp.associated_types.len() + imp.field_links.len()) * LIST_ENTRY_COST
        + imp.methods.iter().map(method_line_cost).sum::<usize>()
}

/// Write the soft-budget elision marker for `elided` hidden lines (no-op when
/// nothing was elided).
fn write_elision_marker(
    w: &mut impl std::io::Write,
    elided: usize,
    full_output_budget: usize,
) -> std::io::Result<()> {
    if elided > 0 {
        writeln!(
            w,
            "  \u{2026} {elided} more lines (re-run with a higher `--limit` to see more; use `--limit {full_output_budget}` for full output)"
        )?;
    }
    Ok(())
}

/// The line of the file on which the code at `offset` was written, or the
/// `#[...]` that made it.
fn written_line(db: &ProjectDatabase, file: SourceFile, offset: TextSize) -> usize {
    let written = file.written_range(db, TextRange::empty(offset));
    line_number_at_offset(file.written_text(db), written.start().into())
}

/// The lines of the file on which the declaration at `range` was written.
fn written_lines(db: &ProjectDatabase, file: SourceFile, range: TextRange) -> (usize, usize) {
    if file.expansion(db).is_none() {
        return definition_line_range(file.text(db), range.start().into(), range.end().into());
    }
    let written = match file.shown(db, range) {
        (text, range) if text == file.written_text(db) => range,
        _ => file.written_range(db, range),
    };
    definition_line_range(
        file.written_text(db),
        written.start().into(),
        written.end().into(),
    )
}

/// The 1-based inclusive line range of a definition, given the trivia-inclusive
/// byte range of its CST/HIR node.
///
/// Node ranges swallow leading blank lines, `///` doc-comments and `//` line
/// comments, plus trailing whitespace up to the next sibling. This trims both
/// ends so the range covers the real declaration: the start is the first line
/// that is neither blank nor a comment (the `class`/`function`/… line), and the
/// end is the last line carrying non-whitespace (the closing brace).
pub(crate) fn definition_line_range(
    text: &str,
    start_off: usize,
    end_off: usize,
) -> (usize, usize) {
    let end_off = end_off.min(text.len());
    let span = text.get(start_off..end_off).unwrap_or("");

    // Forward to the first non-blank, non-comment line.
    let mut real_start = start_off;
    let mut cursor = start_off;
    for chunk in span.split_inclusive('\n') {
        let trimmed = chunk.trim_start();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            cursor += chunk.len();
            real_start = cursor;
        } else {
            real_start = cursor;
            break;
        }
    }

    // Backward over trailing whitespace to the last content byte.
    let bytes = text.as_bytes();
    let mut real_end = end_off.saturating_sub(1);
    while real_end > real_start && bytes[real_end].is_ascii_whitespace() {
        real_end -= 1;
    }
    // A span with no content (empty or comment-only) would leave
    // `real_end < real_start`; clamp so the range never reverses.
    real_end = real_end.max(real_start);

    (
        line_number_at_offset(text, real_start),
        line_number_at_offset(text, real_end),
    )
}

/// Render a `methods:` / `static_methods:` section — a type's INHERENT
/// methods (impl-provided methods sit under their impl in the
/// implementations section, rustdoc's shape).
///
/// Each method shows its first-line docstring (when present) followed by its
/// canonical signature and full definition line range. The section consumes
/// from the shared soft line `budget`: the header is always emitted, each
/// method is an atomic unit (docstring + signature are never split, even if
/// the last one runs slightly over), and methods that don't fit are summarized
/// by an elision marker.
fn write_method_section(
    w: &mut impl std::io::Write,
    db: &ProjectDatabase,
    painter: &crate::paint::Painter,
    project_root: &std::path::Path,
    label: &str,
    methods: &[describe::MethodRef],
    budget: &mut RenderBudget,
) -> std::io::Result<()> {
    if methods.is_empty() {
        return Ok(());
    }
    writeln!(w)?;
    writeln!(w, "{label}:")?;
    budget.consume(SECTION_HEADER_COST);
    let mut elided_lines = 0usize;
    for m in methods {
        let unit_cost = method_line_cost(m);
        if !budget.can_start_atomic() {
            elided_lines += unit_cost;
            continue;
        }
        write_method_row(w, db, painter, project_root, "  ", m)?;
        budget.consume(unit_cost);
    }
    write_elision_marker(w, elided_lines, budget.full_output)?;
    Ok(())
}

/// One method's lines at `indent`: its first-line docstring (when present),
/// then its canonical signature and definition line range — no range for a
/// dependency's precompiled impl method, which has no source here.
fn write_method_row(
    w: &mut impl std::io::Write,
    db: &ProjectDatabase,
    painter: &crate::paint::Painter,
    project_root: &std::path::Path,
    indent: &str,
    m: &describe::MethodRef,
) -> std::io::Result<()> {
    if let Some(doc) = &m.docstring {
        // `fragment` renders `///` lines as comments (and self-gates on color).
        let doc_line = painter.fragment(&format!("/// {doc}"));
        writeln!(w, "{indent}{doc_line}")?;
    }
    let sig = styled_declaration(painter, &m.signature);
    match &m.location {
        Some(location) => {
            let (start, end) = written_lines(db, location.file, location.item_range);
            let m_abs = db.file_location(location.file);
            let m_path = relative_path(m_abs, project_root);
            let loc = painter.location(
                m_abs,
                &m_path.display().to_string(),
                &format!("{start}-{end}"),
            );
            writeln!(w, "{indent}{sig}  {loc}")
        }
        None => writeln!(w, "{indent}{sig}"),
    }
}

/// Render a flat listing of entries to a writer.
pub fn write_listing(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    entries: &[baml_ide::ListingEntry],
    project_root: &std::path::Path,
) -> std::io::Result<()> {
    for entry in entries {
        let abs = std::path::Path::new(&entry.file_path);
        let rel = relative_path(abs, project_root);
        let loc = painter.location(abs, &rel.display().to_string(), &entry.line.to_string());
        write_symbol_row(w, painter, "", entry.kind, &entry.fqn(), &loc)?;
    }
    Ok(())
}

/// Write one `kind  name  location` row, colored by kind. `indent` is prepended
/// verbatim and `location` is preformatted (e.g. `path:line`).
fn write_symbol_row(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    indent: &str,
    kind: baml_ide::DefinitionKind,
    name: &str,
    location: &str,
) -> std::io::Result<()> {
    writeln!(
        w,
        "{indent}{} {} {location}",
        painter.kind_label(kind, 16),
        painter.name_padded(name, kind, 32),
    )
}

/// Write an indented dependency / container row, colored by kind.
fn write_kind_row(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    kind: baml_ide::DefinitionKind,
    name: &str,
    abs_path: &std::path::Path,
    rel_display: &str,
    line: usize,
) -> std::io::Result<()> {
    let loc = painter.location(abs_path, rel_display, &line.to_string());
    write_symbol_row(w, painter, "  ", kind, name, &loc)
}

/// Convert listing entries to JSON array.
fn listing_to_json(
    entries: &[baml_ide::ListingEntry],
    project_root: &std::path::Path,
) -> Vec<serde_json::Value> {
    entries
        .iter()
        .map(|entry| {
            let rel = relative_path(std::path::Path::new(&entry.file_path), project_root);
            serde_json::json!({
                "kind": entry.kind.as_str(),
                "name": entry.fqn(),
                "file": rel.to_string_lossy(),
                "line": entry.line,
            })
        })
        .collect()
}

/// Truncate a function body to fit within a line budget while preserving key content.
///
/// When the budget is too tight for even truncated output, produce a shape
/// with `{ ... }` appended to indicate a body was elided.
///
/// If the full body contains a `{` block but the shape doesn't end with one,
/// appends ` { ... }`. Otherwise returns the shape as-is.
pub fn shape_with_elision(shape: &str, full_body: &str) -> String {
    let has_block = full_body.contains('{');
    let shape_already_has_block = shape.contains('{');
    if has_block && !shape_already_has_block {
        format!("{shape} {{ ... }}")
    } else {
        shape.to_string()
    }
}

/// Priority:
/// 1. Always show the function header (first line)
/// 2. Preserve `//# ...` annotated comment blocks and their following content
/// 3. Show first `head_lines` and last `tail_lines` of the body
/// 4. Insert "... skipped N lines ..." at the appropriate indentation
pub fn truncate_body(body_lines: &[&str], available_lines: usize) -> Vec<String> {
    if body_lines.len() <= available_lines {
        return body_lines.iter().map(|s| s.to_string()).collect();
    }

    // Find annotated comment blocks (lines starting with `//#` after trimming).
    let mut annotated_ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < body_lines.len() {
        if body_lines[i].trim().starts_with("//#") {
            let start = i;
            // Include the comment and following non-empty, non-comment lines
            // until we hit another //# or a blank line or end of body.
            i += 1;
            while i < body_lines.len() {
                let trimmed = body_lines[i].trim();
                if trimmed.is_empty() || trimmed.starts_with("//#") {
                    break;
                }
                i += 1;
            }
            annotated_ranges.push((start, i));
        } else {
            i += 1;
        }
    }

    // Calculate how many lines annotated blocks consume.
    let annotated_line_count: usize = annotated_ranges
        .iter()
        .map(|(start, end)| end - start)
        .sum();

    // Reserve lines for: header (1), skip messages (up to 2).
    let skip_line_reserve = 2;
    let header_reserve = 1;
    let remaining_for_content = available_lines
        .saturating_sub(header_reserve)
        .saturating_sub(skip_line_reserve)
        .saturating_sub(annotated_line_count);

    // Distribute remaining between head and tail.
    let head_lines_count = remaining_for_content / 2;
    let tail_lines_count = remaining_for_content.saturating_sub(head_lines_count);

    let mut included: std::collections::HashSet<usize> = std::collections::HashSet::new();

    // Always include header (line 0).
    included.insert(0);

    // Include head lines (after header).
    for idx in 1..(1 + head_lines_count).min(body_lines.len()) {
        included.insert(idx);
    }

    // Include tail lines.
    let tail_start = body_lines.len().saturating_sub(tail_lines_count);
    for idx in tail_start..body_lines.len() {
        included.insert(idx);
    }

    // Include annotated ranges.
    for (start, end) in &annotated_ranges {
        for idx in *start..*end {
            included.insert(idx);
        }
    }

    // Build output with skip markers.
    let mut result = Vec::new();
    let mut last_included: Option<usize> = None;

    for (idx, line) in body_lines.iter().enumerate() {
        if included.contains(&idx) {
            // Check if we need a skip marker.
            if let Some(last) = last_included {
                let skipped = idx - last - 1;
                if skipped > 0 {
                    // Detect indentation from the current line.
                    let indent = line.len() - line.trim_start().len();
                    let indent_str: String = line.chars().take(indent).collect();
                    result.push(format!("{}[... skipped {} lines ...]", indent_str, skipped));
                }
            }
            result.push(line.to_string());
            last_included = Some(idx);
        }
    }

    result
}

fn budget_body(desc: &SymbolDescription, budget: usize) -> String {
    let body_lines: Vec<&str> = desc.full_body.lines().collect();

    if body_lines.len() <= budget {
        desc.full_body.clone()
    } else if budget >= 5 {
        truncate_body(&body_lines, budget).join("\n")
    } else {
        shape_with_elision(&desc.shape, &desc.full_body)
    }
}

fn method_json(
    db: &ProjectDatabase,
    project_root: &std::path::Path,
    methods: &[baml_ide::MethodRef],
) -> Vec<serde_json::Value> {
    methods
        .iter()
        .map(|method| {
            // `null` location fields: a dependency's precompiled impl method
            // has no source in this database.
            let site = method.location.as_ref().map(|location| {
                let path = relative_path(db.file_location(location.file), project_root);
                (
                    path.to_string_lossy().into_owned(),
                    written_line(db, location.file, location.item_range.start()),
                    written_line(db, location.file, location.item_range.end()),
                )
            });
            serde_json::json!({
                "name": method.name,
                "signature": method.signature,
                "docstring": method.docstring,
                "file": site.as_ref().map(|(path, _, _)| path.clone()),
                "line_start": site.as_ref().map(|(_, start, _)| *start),
                "line_end": site.as_ref().map(|(_, _, end)| *end),
            })
        })
        .collect()
}

fn description_to_json(
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
    include_refs: bool,
) -> serde_json::Value {
    let file_path = relative_path(db.file_location(desc.file), project_root);
    let body = budget_body(desc, budget);
    // The wire shape keeps every section field present (empty for kinds that
    // don't carry it), so consumers never branch on absence.
    let (instance_methods, static_methods): (&[baml_ide::MethodRef], &[baml_ide::MethodRef]) =
        match &desc.kind {
            baml_ide::SymbolKind::ConcreteType {
                instance_methods,
                static_methods,
                ..
            } => (instance_methods, static_methods),
            _ => (&[], &[]),
        };
    let interface_members: &[baml_ide::InterfaceMember] = match &desc.kind {
        baml_ide::SymbolKind::Interface { members, .. } => members,
        _ => &[],
    };
    let implementations = kind_implementations(&desc.kind);
    let mut json = serde_json::json!({
        "name": desc.name,
        "kind": desc.kind.definition_kind().as_str(),
        "file": file_path.to_string_lossy(),
        "line": written_line(db, desc.file, desc.name_span.start()),
        "shape": desc.shape,
        "body": body,
        "docstring": desc.docstring,
        "resolved_type": desc.resolved_type,
        "dependencies": desc.dependencies.iter().map(|dep| {
            let dep_path = relative_path(db.file_location(dep.file), project_root);
            serde_json::json!({
                "name": dep.name,
                "kind": dep.kind.as_str(),
                "file": dep_path.to_string_lossy(),
                "line": written_line(db, dep.file, dep.name_span.start()),
            })
        }).collect::<Vec<_>>(),
        "references": if include_refs {
            desc.references.iter().map(|reference| {
                let ref_path = relative_path(db.file_location(reference.file), project_root);
                serde_json::json!({
                    "file": ref_path.to_string_lossy(),
                    "line": reference.line_number,
                    "text": reference.line_text.trim(),
                })
            }).collect::<Vec<_>>()
        } else {
            Vec::new()
        },
        "instance_methods": method_json(db, project_root, instance_methods),
        "static_methods": method_json(db, project_root, static_methods),
        "interface_members": interface_members.iter().map(|member| {
            let path = relative_path(db.file_location(member.file), project_root);
            serde_json::json!({
                "category": member.category,
                "name": member.name,
                "declaration": member.declaration,
                "docstring": member.docstring,
                "body": member.body,
                "file": path.to_string_lossy(),
                "line_start": written_line(db, member.file, member.item_range.start()),
                "line_end": written_line(db, member.file, member.item_range.end()),
            })
        }).collect::<Vec<_>>(),
        "implementations": implementations.iter().map(|imp| {
            // `null` site fields: a dependency's precompiled impl.
            let site = imp.location.as_ref().map(|location| {
                let path = relative_path(db.file_location(location.file), project_root);
                (
                    path.to_string_lossy().into_owned(),
                    written_line(db, location.file, location.span.start()),
                )
            });
            serde_json::json!({
                "display": imp.display,
                "file": site.as_ref().map(|(path, _)| path.clone()),
                "line": site.as_ref().map(|(_, line)| *line),
                "associated_types": imp.associated_types.iter().map(|(name, ty)| {
                    serde_json::json!({ "name": name, "type": ty })
                }).collect::<Vec<_>>(),
                "field_links": imp.field_links.iter().map(|(iface_field, class_field)| {
                    serde_json::json!({ "interface_field": iface_field, "class_field": class_field })
                }).collect::<Vec<_>>(),
                "methods": method_json(db, project_root, &imp.methods),
            })
        }).collect::<Vec<_>>(),
        "implements": desc.kind.implements(),
        "container": desc.kind.container().map(|container| {
            let path = relative_path(db.file_location(container.file), project_root);
            serde_json::json!({
                "name": container.name,
                "kind": container.kind.as_str(),
                "file": path.to_string_lossy(),
                "line": written_line(db, container.file, container.name_span.start()),
            })
        }),
    });
    remove_variable_marks(&mut json);
    json
}

/// Takes the marks out of the code in `json`, which is everything but the paths:
/// they are only for the compiler.
fn remove_variable_marks(json: &mut serde_json::Value) {
    match json {
        serde_json::Value::String(text) if text.contains(baml_db::VARIABLE_MARK) => {
            *text = baml_db::without_variable_marks(text);
        }
        serde_json::Value::Array(values) => values.iter_mut().for_each(remove_variable_marks),
        serde_json::Value::Object(fields) => fields
            .iter_mut()
            .filter(|(key, _)| *key != "file")
            .for_each(|(_, value)| remove_variable_marks(value)),
        _ => {}
    }
}
