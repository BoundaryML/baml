#![allow(clippy::print_stderr)]

use std::{
    borrow::Cow,
    collections::HashSet,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::Result;
use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot, SourceRootKind,
    baml_compiler2_hir::{
        self,
        package::{ROOT_SEGMENT, dependency_named, package_items, path_package},
    },
};
use baml_ide::{
    Internals, ListingEntry, ResolvedTarget, SymbolDescription, SymbolKind, describe,
    metrics::{declaration_source, written_place},
};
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

const DEFAULT_LIMIT: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescribeOptions {
    pub include_refs: bool,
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
    Listing(Vec<ListingEntry>),
    Export(serde_json::Value),
    Symbols {
        descs: Vec<SymbolDescription>,
        /// In JSON, a list even of one: what a bare name matched.
        list: bool,
    },
}

impl Serialize for DescribeReport {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let describe =
            |desc| description_to_json(&self.db, desc, &self.root, self.options.include_refs);
        match &self.found {
            Found::Nothing => serializer.serialize_unit(),
            Found::Search(hits) => hits.serialize(serializer),
            Found::Keyword(name) => render_keyword_json(name).serialize(serializer),
            Found::Listing(entries) => listing_to_json(entries, &self.root).serialize(serializer),
            Found::Export(export) => export.serialize(serializer),
            Found::Symbols { descs, list: false } if descs.len() == 1 => {
                describe(&descs[0]).serialize(serializer)
            }
            Found::Symbols { descs, .. } => serializer.collect_seq(descs.iter().map(describe)),
        }
    }
}

impl Report for DescribeReport {
    /// An unknown name has no description; the suggestions are on stderr.
    fn is_silent(&self) -> bool {
        matches!(self.found, Found::Nothing)
    }

    fn text(&self, mut out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT);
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
            Found::Symbols { descs, .. } => {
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

/// A package that names are looked up from.
pub(crate) struct Viewer {
    pub(crate) root: SourceRoot,
    /// What `--workspace` calls the package: the first segment of its paths.
    /// Empty in a plain `describe`, whose paths start inside the package.
    pub(crate) name: String,
}

/// How far a name is looked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// One package and everything it can name.
    Package,
    /// Every member of the workspace and everything they can name.
    Workspace,
    /// The member that the name started with, and nothing outside its paths.
    Member,
}

/// Finds what a name means to `viewers`, and spells every path it returns so
/// that the same command finds it again.
#[derive(Clone, Copy)]
pub(crate) struct Lookup<'a> {
    pub(crate) db: &'a ProjectDatabase,
    pub(crate) files: &'a [SourceFile],
    /// Every package that has a name of its own in paths.
    pub(crate) members: &'a [Viewer],
    /// The members to look from. Never empty.
    pub(crate) viewers: &'a [Viewer],
    pub(crate) reach: Reach,
}

impl<'a> Lookup<'a> {
    fn describe(&self, name: &str, json: bool) -> Result<Found> {
        let internals = Internals::for_query(name);
        let db = self.db;
        let items = |viewer: &Viewer, package| {
            let entries = baml_ide::list_package_items(db, viewer.root, package, internals);
            self.addressed(viewer, package, entries)
        };
        if name.is_empty() && self.reach == Reach::Workspace {
            let entries = self.viewers.iter().flat_map(|one| items(one, one.root));
            return Ok(listing(entries.collect(), "no symbols found"));
        }

        // Builtins come before members, so that a member called `string` does
        // not take `string.length`, and members before what they contain.
        let primary = &self.viewers[0];
        let mut targets: Vec<(&Viewer, ResolvedTarget<'_>)> = Vec::new();
        if self.reach != Reach::Member
            && let Some(target) = builtin_target(db, primary.root, self.files, name)
        {
            targets.push((primary, target));
        } else {
            let (first, rest) = name.split_once('.').unwrap_or((name, ""));
            if self.reach == Reach::Workspace
                && let Some(member) = self.viewers.iter().find(|one| one.name == first)
            {
                let member = Lookup {
                    viewers: std::slice::from_ref(member),
                    reach: Reach::Member,
                    ..*self
                };
                return member.describe(rest, json);
            }
            for viewer in self.viewers {
                targets.extend(resolve_path(db, viewer.root, name).map(|found| (viewer, found)));
            }
            if targets.is_empty() && self.reach != Reach::Member {
                targets
                    .extend(resolve_unqualified_builtin_member(db, name).map(|it| (primary, it)));
            }
        }

        let mut descs: Vec<SymbolDescription> = Vec::new();
        let mut packages: Vec<(&Viewer, SourceRoot)> = Vec::new();
        let mut namespaces: Vec<(&Viewer, SourceRoot, Vec<Name>)> = Vec::new();
        for (viewer, target) in targets {
            match target {
                ResolvedTarget::Keyword(keyword) => return Ok(Found::Keyword(keyword)),
                ResolvedTarget::Package(package) => packages.push((viewer, package)),
                ResolvedTarget::Namespace { package, ns_path } => {
                    if !namespaces
                        .iter()
                        .any(|(_, other, path)| *other == package && *path == ns_path)
                    {
                        namespaces.push((viewer, package, ns_path));
                    }
                }
                ResolvedTarget::Item(def) => descs.extend(describe::describe_by_definition(
                    db,
                    viewer.root,
                    self.files,
                    def,
                )),
                // Several impls of the class can provide a method of this
                // name; each description carries its block's head.
                ResolvedTarget::Member {
                    parent,
                    member_name,
                } => descs.extend(describe::describe_item_member(
                    db,
                    viewer.root,
                    self.files,
                    parent,
                    member_name.as_str(),
                )),
            }
        }

        if !descs.is_empty() {
            // Two members can reach one item.
            let mut seen = HashSet::new();
            descs.retain(|desc| seen.insert((desc.file, desc.item_range)));
            return Ok(Found::Symbols { descs, list: false });
        }
        if let Some(&(viewer, package)) = packages.first() {
            if packages.iter().any(|(_, other)| *other != package) {
                let paths: Vec<String> = packages
                    .iter()
                    .map(|(viewer, _)| format!("`{}.{name}`", viewer.name))
                    .collect();
                eprintln!(
                    "ambiguous package alias `{name}` refers to multiple packages; \
                     specify one of: {}",
                    paths.join(", ")
                );
                return Ok(Found::Nothing);
            }
            if json {
                let export = baml_ide::export_package(db, viewer.root, package);
                return Ok(Found::Export(serde_json::to_value(&export)?));
            }
            // The package took the name from an item of the viewer's own.
            if package != viewer.root && baml_ide::resolve_target(db, viewer.root, name).is_some() {
                let flag = match self.reach {
                    Reach::Package => "",
                    Reach::Workspace | Reach::Member => "--workspace ",
                };
                eprintln!(
                    "note: your project also defines `{name}`. \
                     Use `baml describe {flag}{}` to see your definition.",
                    self.address(self.members, viewer, viewer.root, name)
                );
            }
            return Ok(listing(items(viewer, package), "no symbols found"));
        }
        if !namespaces.is_empty() {
            let entries = namespaces.iter().flat_map(|(viewer, package, ns_path)| {
                let entries =
                    baml_ide::list_namespace_items(db, viewer.root, *package, ns_path, internals);
                self.addressed(viewer, *package, entries.unwrap_or_default())
            });
            return Ok(listing(entries.collect(), "no symbols found in namespace"));
        }

        let descs = self.exact_name(name);
        if descs.is_empty() {
            eprintln!("no symbol found: {name}");
            self.print_did_you_mean(name);
            return Ok(Found::Nothing);
        }
        Ok(Found::Symbols {
            descs,
            list: self.reach != Reach::Workspace,
        })
    }

    /// Every symbol called `name`, wherever it is: an unqualified name may live
    /// in any namespace of any package (`Point` declared under `shapes/`), or
    /// be a local (parameter, let binding).
    fn exact_name(&self, name: &str) -> Vec<SymbolDescription> {
        let mut descs = Vec::new();
        if self.reach != Reach::Package {
            // Each member describes its own, which keeps the bodies.
            for viewer in self.viewers {
                let files = viewer.root.files(self.db);
                descs.extend(describe::describe(self.db, viewer.root, files, name));
            }
            // `describe` prefers items to members and members to locals within
            // one package; this does so across packages.
            let tier = |desc: &SymbolDescription| match desc.kind {
                SymbolKind::Local { .. } => 2,
                SymbolKind::Member { .. } => 1,
                _ => 0,
            };
            let best = descs.iter().map(tier).min();
            descs.retain(|desc| Some(tier(desc)) == best);
        }
        if descs.is_empty() && self.reach != Reach::Member {
            descs = describe::describe(self.db, self.viewers[0].root, self.files, name);
        }
        descs
    }

    /// Search names and docstrings, best match first.
    fn search(&self, query: &str, limit: usize) -> Vec<baml_ide::SearchHit> {
        let mut hits = Vec::new();
        let mut seen = HashSet::new();
        for (viewer, package) in self.packages() {
            let found =
                baml_ide::search_ranked(self.db, viewer.root, &[package], query, usize::MAX);
            for mut hit in found {
                self.address_hit(viewer, package, &mut hit);
                // One type can have several impls with the same method.
                if seen.insert((hit.kind, hit.path.clone(), hit.summary.clone())) {
                    hits.push(hit);
                }
            }
        }
        hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
        hits.truncate(limit);
        if hits.is_empty() {
            // Not an error: "nothing does this" is a real answer about the
            // standard library, and the caller asked a question rather than
            // named something that should exist. Fall back to the name
            // suggestions, which are fuzzy where this is literal: a query
            // for `iterate` matches no docstring, because they all say
            // "iterator", but it is close enough to a name to be offered.
            eprintln!("no symbol matches: {query}");
            self.print_did_you_mean(query);
        }
        hits
    }

    fn print_did_you_mean(&self, name: &str) {
        let suggestions = self.suggestions(name, 5);
        if !suggestions.is_empty() {
            eprintln!();
            eprintln!("did you mean:");
            let painter = crate::paint::Painter::stderr();
            for (path, kind) in suggestions {
                eprintln!("  {}", painter.fqn_opt(&path, kind));
            }
        }
    }

    /// Up to `limit` paths that look like `name`, the closest first. A
    /// namespace or package has no kind.
    pub(crate) fn suggestions(
        &self,
        name: &str,
        limit: usize,
    ) -> Vec<(String, Option<baml_ide::DefinitionKind>)> {
        // A suggestion is a suggestion, so the stdlib's internal helpers stay
        // out of it — unless the name that failed to resolve reached for one,
        // which is exactly when suggesting its neighbours helps.
        let internals = Internals::for_query(name);
        let mut paths = Vec::new();
        for (viewer, package) in self.packages() {
            let address = |local: &str| self.address(self.viewers, viewer, package, local);
            paths.push((address(""), None));
            for entry in baml_ide::list_package_items(self.db, viewer.root, package, internals) {
                paths.push((address(&local_path(&entry)), Some(entry.kind)));
            }
            for ns_path in package_items(self.db, package).namespaces.keys() {
                if !ns_path.is_empty() {
                    paths.push((address(&dotted(ns_path)), None));
                }
            }
        }

        // Match case-insensitively: agents shouldn't need to remember casing to
        // get a useful "did you mean?" hint. `strsim::jaro_winkler` is case-
        // sensitive, so we lowercase both sides before scoring.
        let needle = name.to_ascii_lowercase();
        let mut scored: Vec<_> = paths
            .into_iter()
            .filter(|(path, _)| !path.is_empty())
            .map(|(path, kind)| {
                let lower = path.to_ascii_lowercase();
                let leaf = lower.rsplit('.').next().unwrap_or(&lower);
                // The leaf is what a reader who does not know the namespace
                // types. Substring presence is an extra boost for a name that
                // is only the start of one.
                let mut score =
                    strsim::jaro_winkler(&lower, &needle).max(strsim::jaro_winkler(leaf, &needle));
                if lower.contains(&needle) {
                    score += 0.15;
                }
                (score, path, kind)
            })
            .filter(|(score, _, _)| *score > 0.7)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.dedup_by(|a, b| a.1 == b.1);
        scored.truncate(limit);
        scored
            .into_iter()
            .map(|(_, path, kind)| (path, kind))
            .collect()
    }

    /// Each package that the viewers reach by name, once, with the first viewer
    /// that reaches it. A viewer's own package is always reached by itself.
    fn packages(&self) -> Vec<(&'a Viewer, SourceRoot)> {
        let mut packages: Vec<_> = self.viewers.iter().map(|one| (one, one.root)).collect();
        for viewer in self.viewers {
            for dependency in viewer.root.dependencies(self.db) {
                if packages.iter().all(|(_, seen)| *seen != dependency.root) {
                    packages.push((viewer, dependency.root));
                }
            }
        }
        packages
    }

    /// The path that finds `local`, a path inside `package`, when `viewer` is
    /// the one that reached it. With no `local`, the path of the package.
    fn address(
        &self,
        owners: &[Viewer],
        viewer: &Viewer,
        package: SourceRoot,
        local: &str,
    ) -> String {
        join(&self.prefix(owners, viewer, package, local), local)
    }

    /// What [`Self::address`] puts before `local`: the name of the package if it
    /// is one of `owners`, else the name `viewer` reaches it by. `root` follows
    /// the name of an owner when the path would mean something else without it:
    /// a dependency (`desk.root.identity`), or a builtin (`string.root.length`).
    fn prefix(
        &self,
        owners: &[Viewer],
        viewer: &Viewer,
        package: SourceRoot,
        local: &str,
    ) -> String {
        if let Some(owner) = owners.iter().find(|one| one.root == package) {
            let first = Name::new(local.split('.').next().unwrap_or(local));
            let captured = path_package(self.db, package, &first).is_some()
                || builtin_target(self.db, package, self.files, &join(&owner.name, local))
                    .is_some();
            return join(&owner.name, if captured { ROOT_SEGMENT } else { "" });
        }
        // The edge, since the label of a package is not always a name that
        // reaches it.
        let edge = viewer
            .root
            .dependencies(self.db)
            .iter()
            .find(|dependency| dependency.root == package)
            .map_or_else(
                || baml_ide::render::package_address(self.db, viewer.root, package),
                |dependency| dependency.name.clone(),
            );
        if package.kind(self.db) == SourceRootKind::Stdlib {
            edge.to_string()
        } else {
            join(&viewer.name, edge.as_str())
        }
    }

    fn addressed(
        &self,
        viewer: &Viewer,
        package: SourceRoot,
        mut entries: Vec<ListingEntry>,
    ) -> Vec<ListingEntry> {
        for entry in &mut entries {
            let prefix = self.prefix(self.members, viewer, package, &local_path(entry));
            entry.is_own = prefix.is_empty();
            entry.package_name = Name::new(prefix);
        }
        entries
    }

    /// Search spells the viewer's own items `root.<item>`, and the ones of a
    /// dependency `<edge>.<item>`. Neither has the member that `--workspace`
    /// needs.
    fn address_hit(&self, viewer: &Viewer, package: SourceRoot, hit: &mut baml_ide::SearchHit) {
        let own = package == viewer.root;
        if package.kind(self.db) == SourceRootKind::Stdlib || (own && viewer.name.is_empty()) {
            return;
        }
        let shown = if own {
            Name::new(ROOT_SEGMENT)
        } else {
            baml_ide::render::package_address(self.db, viewer.root, package)
        };
        // A method of a free `implement` block is `<Receiver>.<method>`, with no
        // package, even when the receiver is called what the package is.
        let local = hit
            .path
            .strip_prefix(shown.as_str())
            .and_then(|path| path.strip_prefix('.'))
            .filter(|path| hit.kind != "method" || path.contains('.'));
        // `T[].sort` is no path.
        if let Some(local) = local.or((!hit.path.contains('[')).then_some(&hit.path)) {
            hit.path = self.address(self.viewers, viewer, package, local);
        }
    }
}

fn listing(entries: Vec<ListingEntry>, none: &str) -> Found {
    if entries.is_empty() {
        eprintln!("{none}");
        return Found::Nothing;
    }
    Found::Listing(entries)
}

/// `left.right`, or the one that is not empty.
fn join(left: &str, right: &str) -> String {
    let dot = if left.is_empty() || right.is_empty() {
        ""
    } else {
        "."
    };
    format!("{left}{dot}{right}")
}

fn dotted(names: &[Name]) -> String {
    names.iter().map(Name::as_str).collect::<Vec<_>>().join(".")
}

/// The path of `entry` inside its package.
fn local_path(entry: &ListingEntry) -> String {
    join(&dotted(&entry.ns_path), entry.item_name.as_str())
}

/// Dispatch a name string to a `ResolvedTarget`, resolving from `viewer` —
/// the user's package.
///
/// - Empty string or `"root"` → `Package(viewer)`
/// - `"baml"` → `Package(baml)`
/// - `"baml.env"` → `resolve_target(baml_pkg, "env")` → `Namespace`
/// - `"foo.bar.Baz"` → `resolve_target(viewer, "foo.bar.Baz")` → `Item`
pub(crate) fn dispatch<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    files: &[SourceFile],
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    builtin_target(db, viewer, files, name)
        .or_else(|| resolve_path(db, viewer, name))
        .or_else(|| resolve_unqualified_builtin_member(db, name))
}

/// What `name` means before any package is asked: a lowercase type, a member of
/// one, or a language topic.
fn builtin_target<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    files: &[SourceFile],
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    // Lowercase primitive/keyword aliases resolve to their builtin `baml`
    // companion class — `string` → `baml.String`, `image` → `baml.media.Image`,
    // `json` → `baml.json.json`. Also handles drilling into a member,
    // `string.length` → `baml.String.length`. Checked before the keyword
    // crosswalk so `baml describe string` shows the class (with its methods),
    // not keyword docs.
    baml_ide::resolve_builtin_type_target(db, name)
        // A member that the type does not have leaves the name to a package or
        // namespace called `string`.
        .filter(|target| match target {
            ResolvedTarget::Member {
                parent,
                member_name,
            } => !describe::describe_item_member(db, viewer, files, *parent, member_name.as_str())
                .is_empty(),
            _ => true,
        })
        .or_else(|| {
            baml_builtins2::has_describe_topic(name)
                .then(|| ResolvedTarget::Keyword(name.to_string()))
        })
}

/// What `name` means as a path from `viewer`, like one in its source: through
/// `root`, a package it reaches by name, or its own namespaces.
fn resolve_path<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    if name.is_empty() || name == ROOT_SEGMENT {
        return Some(ResolvedTarget::Package(viewer));
    }
    let (first, rest) = name.split_once('.').unwrap_or((name, ""));
    if first == ROOT_SEGMENT {
        return baml_ide::resolve_target(db, viewer, rest);
    }
    // A package the viewer reaches by name shadows a namespace of its own
    // spelled the same.
    match dependency_named(db, viewer, &Name::new(first)) {
        Some(package) if rest.is_empty() => Some(ResolvedTarget::Package(package)),
        Some(package) => baml_ide::resolve_target(db, package, rest),
        None => baml_ide::resolve_target(db, viewer, name),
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
        if self.workspace {
            return self.in_workspace(cx);
        }
        let session = match ProjectSession::open_lenient(
            cx.project_dir.as_deref(),
            self.package.package.as_deref(),
            "baml describe",
        ) {
            Ok(session) => session,
            Err(error) if self.package.package.is_none() => {
                self.stdlib_session(cx)?.ok_or(error)?
            }
            Err(error) => return Err(error),
        };
        let viewer = Viewer {
            root: session.package,
            name: String::new(),
        };
        let root = session.resolved.package.root;
        self.look_up(cx, session.db, root, &[viewer], Reach::Package)
    }
}

impl DescribeArgs {
    fn in_workspace(&self, cx: &CommandContext) -> Result<Outcome<DescribeReport>> {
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
        let (db, roots) = crate::project_load::build_db_from_packages(&resolved)?;
        let viewers: Vec<Viewer> = selected
            .iter()
            .zip(roots)
            .map(|(package, root)| {
                // Only admit a standalone package's name into the workspace selector
                // namespace when it came from a validated manifest `[package].name`.
                // A folder-derived fallback name (e.g. a manifestless or broken-manifest
                // directory named `baml` or `team.demo`) stays scoped as `root` so it
                // cannot capture `baml` or break dot-splitting.
                let manifest = package.manifest.package.as_ref();
                let has_validated_name = package.text.is_some()
                    && manifest.is_some_and(|manifest| manifest.name.is_some())
                    && package.problems.is_empty();
                let name = if is_standalone && !has_validated_name {
                    ROOT_SEGMENT.to_string()
                } else {
                    package.name.clone()
                };
                Viewer { root, name }
            })
            .collect();
        anyhow::ensure!(!viewers.is_empty(), "workspace has no packages");
        self.look_up(cx, db, display_root, &viewers, Reach::Workspace)
    }

    /// The standard library alone, if the name means anything there.
    fn stdlib_session(&self, cx: &CommandContext) -> Result<Option<ProjectSession>> {
        let name = self.name.as_deref().unwrap_or("");
        if self.search || name.is_empty() || name == ROOT_SEGMENT {
            return Ok(None);
        }
        let session = ProjectSession::projectless(cx.project_dir.as_deref())?;
        session.prime();
        let (db, package) = (&session.db, session.package);
        let files = baml_compiler2_hir::compiler2_all_files(db);
        // A parameter or a field may share its name with anything.
        let is_item = |found: &SymbolDescription| {
            !matches!(
                found.kind,
                SymbolKind::Member { .. } | SymbolKind::Local { .. }
            )
        };
        let known = dispatch(db, package, &files, name).is_some()
            || describe::describe(db, package, &files, name)
                .iter()
                .any(is_item);
        Ok(known.then_some(session))
    }

    fn look_up(
        &self,
        cx: &CommandContext,
        db: ProjectDatabase,
        root: PathBuf,
        viewers: &[Viewer],
        reach: Reach,
    ) -> Result<Outcome<DescribeReport>> {
        // Describe queries the whole-package aggregates, which otherwise derive
        // serially.
        baml_db::prime_file_indexes_parallel(&db);
        let name = self.name.as_deref().unwrap_or("");
        let json = cx.format != OutputFormat::Text;
        let limit = self.limit.map(usize::from);
        let files = baml_compiler2_hir::compiler2_all_files(&db);
        let lookup = Lookup {
            db: &db,
            files: &files,
            members: viewers,
            viewers,
            reach,
        };
        let found = if self.search {
            let all = if json { usize::MAX } else { DEFAULT_LIMIT };
            Found::Search(lookup.search(name, limit.unwrap_or(all)))
        } else {
            lookup.describe(name, json)?
        };
        let status = match found {
            Found::Nothing => ExitCode::Failure,
            _ => ExitCode::Success,
        };
        let report = DescribeReport {
            db,
            root,
            limit,
            options: DescribeOptions {
                include_refs: !self.no_refs,
                full_body: self.body,
            },
            found,
        };
        Ok(Outcome::new(report, status))
    }
}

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

/// The line that says what the symbol is.
const ITEM_HEADER_COST: usize = 1;
/// The blank line and the title of a section.
const SECTION_HEADER_COST: usize = 2;

/// One of the lists below the body.
struct Section<'a> {
    title: String,
    rows: Vec<Row<'a>>,
    /// Printed whatever the budget, as the header is: it says what the symbol is.
    always: bool,
}

impl<'a> Section<'a> {
    fn new(title: impl Into<String>, rows: impl Iterator<Item = Row<'a>>) -> Self {
        Self {
            title: title.into(),
            rows: rows.collect(),
            always: false,
        }
    }

    fn cost(&self) -> usize {
        SECTION_HEADER_COST + self.rows.iter().map(Row::cost).sum::<usize>()
    }
}

/// What a section prints whole or not at all. Styling is not free, so a row is
/// only turned into text once it is known to be printed.
enum Row<'a> {
    Symbol(&'a baml_ide::DepRef),
    /// A one-line declaration, under the first line of its docs.
    Declaration {
        indent: &'static str,
        doc: Option<&'a str>,
        text: Cow<'a, str>,
        /// `None` for one that a precompiled dependency has: it has no source
        /// here.
        place: Option<Place>,
    },
    Reference(&'a baml_ide::RefSite),
}

enum Place {
    Line(SourceFile, TextSize),
    Lines(SourceFile, TextRange),
}

impl<'a> Row<'a> {
    fn method(indent: &'static str, method: &'a describe::MethodRef) -> Self {
        Row::Declaration {
            indent,
            doc: method.docstring.as_deref(),
            text: Cow::Borrowed(&method.signature),
            place: method
                .location
                .as_ref()
                .map(|at| Place::Lines(at.file, at.item_range)),
        }
    }

    /// The number of lines it prints.
    fn cost(&self) -> usize {
        match self {
            Row::Declaration { doc: Some(_), .. } => 2,
            Row::Declaration { .. } | Row::Symbol(_) | Row::Reference(_) => 1,
        }
    }

    fn write(&self, w: &mut impl std::io::Write, page: &Page<'_>) -> std::io::Result<()> {
        let painter = page.painter;
        match self {
            Row::Symbol(symbol) => {
                let place = page.place(&Place::Line(symbol.file, symbol.name_span.start()));
                write_symbol_row(w, painter, "  ", symbol.kind, &symbol.name, &place)
            }
            Row::Declaration {
                indent,
                doc,
                text,
                place,
            } => {
                if let Some(doc) = doc {
                    writeln!(w, "{indent}{}", painter.fragment(&format!("/// {doc}")))?;
                }
                write!(w, "{indent}{}", styled_declaration(painter, text))?;
                match place {
                    Some(place) => writeln!(w, "  {}", page.place(place)),
                    None => writeln!(w),
                }
            }
            Row::Reference(reference) => {
                // Where macros were run, the colors are of the text that they made,
                // and the line shown is the one that the user wrote.
                let styled = (painter.enabled() && reference.file.expansion(page.db).is_none())
                    .then(|| {
                        page.highlighter
                            .enclosing_line(reference.file, reference.range)
                    })
                    .filter(|line| !line.is_empty());
                let line = styled.unwrap_or_else(|| reference.line_text.trim().to_string());
                let place = page.location(reference.file, &reference.line_number.to_string());
                writeln!(w, "  {place}  {line}")
            }
        }
    }
}

/// What every row needs to be printed.
struct Page<'a> {
    db: &'a ProjectDatabase,
    painter: &'a crate::paint::Painter,
    highlighter: crate::paint::Highlighter<'a>,
    project_root: &'a std::path::Path,
}

impl Page<'_> {
    fn location(&self, file: SourceFile, lines: &str) -> String {
        let path = self.db.file_location(file);
        let shown = relative_path(path, self.project_root);
        self.painter
            .location(path, &shown.display().to_string(), lines)
    }

    fn place(&self, place: &Place) -> String {
        match *place {
            Place::Line(file, offset) => {
                self.location(file, &written_line(self.db, file, offset).to_string())
            }
            Place::Lines(file, range) => {
                let (start, end) = written_lines(self.db, file, range);
                self.location(file, &format!("{start}-{end}"))
            }
        }
    }
}

/// The sections of `desc` but its references, the most important first.
fn sections(desc: &SymbolDescription) -> Vec<Section<'_>> {
    let mut sections = Vec::new();
    // A type's INHERENT methods: the ones an impl provides belong to that
    // instantiation and target, so they sit under it (rustdoc's shape).
    if let SymbolKind::ConcreteType {
        instance_methods,
        static_methods,
        ..
    } = &desc.kind
    {
        for (title, methods) in [
            ("methods", instance_methods),
            ("static_methods", static_methods),
        ] {
            let rows = methods.iter().map(|method| Row::method("  ", method));
            sections.push(Section::new(title, rows));
        }
    }
    sections.push(Section {
        always: true,
        ..Section::new(
            "container",
            desc.kind.container().map(Row::Symbol).into_iter(),
        )
    });
    sections.push(Section::new(
        "dependencies",
        desc.dependencies.iter().map(Row::Symbol),
    ));
    let implementations = kind_implementations(&desc.kind);
    sections.push(Section::new(
        format!("implementations ({})", implementations.len()),
        implementations.iter().flat_map(|imp| {
            let plain = |indent, text, place| Row::Declaration {
                indent,
                doc: None,
                text,
                place,
            };
            let place = imp
                .location
                .as_ref()
                .map(|at| Place::Line(at.file, at.span.start()));
            let types = imp
                .associated_types
                .iter()
                .map(|(name, ty)| format!("type {name} = {ty}"));
            let links = imp
                .field_links
                .iter()
                .map(|(iface_field, class_field)| format!("{iface_field} as {class_field}"));
            std::iter::once(plain("  ", Cow::Borrowed(&*imp.display), place))
                .chain(
                    types
                        .chain(links)
                        .map(move |text| plain("    ", Cow::Owned(text), None)),
                )
                .chain(imp.methods.iter().map(|method| Row::method("    ", method)))
        }),
    ));
    sections.retain(|section| !section.rows.is_empty());
    sections
}

/// The smallest `--limit` that hides nothing, for a body of `body` lines. The
/// body must fit; a row is printed when one line is left for it, even if it has
/// two; titles are always printed.
fn full_output_budget(body: usize, sections: &[Section<'_>]) -> usize {
    let mut used = ITEM_HEADER_COST + body;
    let mut needed = if body == 0 { 0 } else { used };
    for section in sections {
        used += SECTION_HEADER_COST;
        for row in &section.rows {
            if !section.always {
                needed = needed.max(used + 1);
            }
            used += row.cost();
        }
    }
    needed
}

pub fn write_description_with_options(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
    options: DescribeOptions,
) -> std::io::Result<()> {
    let page = Page {
        db,
        painter,
        highlighter: crate::paint::Highlighter::new(db),
        project_root,
    };

    let kind = desc.kind.definition_kind();
    write!(
        w,
        "{} {}",
        painter.keyword(kind.as_str()),
        painter.fqn(&desc.name, kind)
    )?;
    if let Some(fqn) = desc.kind.canonical_fqn() {
        write!(w, "  ({})", painter.fqn(fqn, kind))?;
    }
    if let Some(head) = desc.kind.implements() {
        write!(
            w,
            "  ({})",
            painter.fqn(&format!("implements {head}"), kind)
        )?;
    }
    let place = Place::Lines(desc.file, desc.item_range);
    writeln!(w, "  {}", page.place(&place))?;

    // ── Body ─────────────────────────────────────────────────────────────────
    // The body slice already includes any leading `///` doc-comments
    // (the CST parser attaches them as the first children of the item
    // node, so they fall inside `node.text_range()` and round-trip
    // through `slice_text`). Rendering `desc.docstring` separately
    // would just duplicate the same lines, so leave the docstring
    // surfacing to JSON consumers and let the body show it once.
    //
    // Interfaces render from the structured member surface (facet-layered),
    // never from a raw source slice.
    let interface = match &desc.kind {
        SymbolKind::Interface { members, .. } => Some(interface_parts(desc, members)),
        _ => None,
    };
    let has_full_source = options.full_body
        && matches!(
            desc.kind,
            SymbolKind::ConcreteType { .. }
                | SymbolKind::Item {
                    kind: baml_ide::ItemKind::Function,
                    ..
                }
                | SymbolKind::Member {
                    kind: baml_ide::MemberKind::Method,
                    ..
                }
        )
        && desc.file.source_root(db).kind(db) != SourceRootKind::Stdlib;
    // Colored output shows the definition as it was written, through the
    // compiler's semantic tokens. Plain output (pipes, tests) shows the cleaned
    // body, or with `--body` the source of anything that has one.
    let source = if interface.is_some() {
        None
    } else if painter.enabled() {
        Some(page.highlighter.declaration(desc.file, desc.item_range))
    } else if has_full_source {
        let (tree, range) = declaration_source(db, desc.file, desc.item_range);
        Some(tree.text()[range].to_string())
    } else {
        None
    };
    let source = source.map(|text| baml_db::without_variable_marks(&text));
    let body_lines: Vec<&str> = match &source {
        Some(text) => trim_blank_edge_lines(text),
        None => desc.full_body.lines().collect(),
    };
    let body_line_count = match (&interface, &desc.kind) {
        (Some(parts), _) => parts.iter().map(Part::cost).sum(),
        (None, SymbolKind::Local { .. }) => 0,
        (None, _) => body_lines.len(),
    };

    let mut sections = sections(desc);
    let outranking: usize = sections.iter().map(Section::cost).sum();
    // Lowest priority: references are the first thing to give way under a
    // tight budget.
    if options.include_refs {
        sections.push(Section::new(
            format!("references ({})", desc.references.len()),
            desc.references.iter().map(Row::Reference),
        ));
    }
    let mut full_output = full_output_budget(body_line_count, &sections);
    let has_bodies = |parts: &Vec<Part<'_>>| parts.iter().any(|part| part.body_cost() > 0);
    if interface.as_ref().is_some_and(has_bodies) {
        full_output = full_output.max(ITEM_HEADER_COST + body_line_count + outranking);
    }

    // The blank line before the body is deliberately not counted against the
    // budget: a fields-only class body must fit at budget 5.
    let mut remaining = budget.saturating_sub(ITEM_HEADER_COST);
    let available = if options.full_body {
        usize::MAX
    } else {
        remaining
    };
    if body_line_count > 0 {
        writeln!(w)?;
        let (shown, cut) = match &interface {
            Some(parts) => {
                let shown = write_interface_body(w, painter, parts, available, outranking)?;
                (shown, shown < body_line_count)
            }
            None => write_body(w, painter, desc, &body_lines, available)?,
        };
        remaining = remaining.saturating_sub(shown);
        if cut {
            writeln!(w)?;
            writeln!(
                w,
                "[INFO] showing {shown} of {body_line_count} lines; use `--limit {full_output}` for full output",
            )?;
            remaining = remaining.saturating_sub(2);
        }
    }

    // Whatever budget the body didn't consume flows into the sections, in
    // priority order. The budget is soft: titles are always printed (so the
    // symbol's surface stays discoverable), rows are never split, and anything
    // elided is replaced by an explicit "… <n> more lines" marker.
    for section in &sections {
        writeln!(w)?;
        writeln!(w, "{}:", section.title)?;
        remaining = remaining.saturating_sub(SECTION_HEADER_COST);
        let mut elided = 0;
        for row in &section.rows {
            if remaining == 0 && !section.always {
                elided += row.cost();
                continue;
            }
            row.write(w, &page)?;
            remaining = remaining.saturating_sub(row.cost());
        }
        if elided > 0 {
            writeln!(
                w,
                "  \u{2026} {elided} more lines (re-run with a higher `--limit` to see more; use `--limit {full_output}` for full output)"
            )?;
        }
    }
    Ok(())
}

/// A piece of an interface's body: its header, or one member. The declaration
/// always shows; the docs and the body show when there is room.
struct Part<'a> {
    indent: &'static str,
    doc: &'a str,
    declaration: &'a str,
    /// Replaces the declaration.
    body: Option<&'a str>,
}

impl Part<'_> {
    fn doc_cost(&self) -> usize {
        self.doc.lines().count()
    }

    fn declaration_cost(&self) -> usize {
        self.declaration.lines().count()
    }

    /// What the body adds to the declaration.
    fn body_cost(&self) -> usize {
        self.body.map_or(0, |body| {
            body.lines().count().saturating_sub(self.declaration_cost())
        })
    }

    fn cost(&self) -> usize {
        self.doc_cost() + self.declaration_cost() + self.body_cost()
    }
}

/// The declaration in parts: the header, the members in priority order
/// (associated types, fields, required methods, defaulted methods), and the
/// closing brace.
fn interface_parts<'a>(
    desc: &'a SymbolDescription,
    members: &'a [baml_ide::InterfaceMember],
) -> Vec<Part<'a>> {
    let part = |doc: &'a Option<String>, declaration| Part {
        indent: "",
        doc: doc.as_deref().unwrap_or_default(),
        declaration,
        body: None,
    };
    if members.is_empty() {
        return vec![part(&desc.docstring, &desc.shape)];
    }
    let header = desc.shape.lines().next().unwrap_or_default();
    let mut parts = vec![part(&desc.docstring, header)];
    parts.extend(members.iter().map(|member| Part {
        indent: "    ",
        body: member.body.as_deref(),
        ..part(&member.docstring, &member.declaration)
    }));
    parts.push(part(&None, "}"));
    parts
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

/// Render an interface body with facet-layered budgeting.
///
/// The member ENUMERATION — header, one declaration per member, closing
/// brace — always renders in full: it is the interface's identity, and a
/// complete listing is what lets the reader drill into a specific member
/// instead of paging the whole thing. Docstrings are then admitted while
/// budget remains, in the order of the parts, and defaulted bodies last,
/// replacing their `{ ... }`-marked declaration line. A docstring is atomic:
/// it renders whole or not at all (it may start on the last remaining line and
/// run over, the same rule the sections use), so it is never cut mid-sentence.
///
/// Returns the number of lines written.
fn write_interface_body(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    parts: &[Part<'_>],
    available: usize,
    outranking: usize,
) -> std::io::Result<usize> {
    let skeleton: usize = parts.iter().map(Part::declaration_cost).sum();
    let mut remaining = available.saturating_sub(skeleton);
    let with_doc: Vec<bool> = parts
        .iter()
        .map(|part| {
            let fits = remaining > 0;
            remaining = remaining.saturating_sub(part.doc_cost());
            fits
        })
        .collect();
    // Bodies are the lowest disclosure layer: they admit only from budget the
    // `outranking` sections below the block will not consume, and only when
    // they fit WHOLE — the `{ ... }`-marked declaration already shows, so an
    // atomic-start overshoot would buy nothing a drill-in doesn't.
    let mut remaining = remaining.saturating_sub(outranking);

    // The fragment highlighter refuses text that does not parse, and every
    // line here is un-parseable in isolation — so the block is assembled
    // FIRST and classified ONCE: the reconstruction (docstring, header,
    // member declarations, admitted bodies) is itself a valid interface
    // declaration. The one non-syntax piece — a defaulted method's `{ ... }`
    // marker — is held out of the classified text (its bodyless signature is
    // valid interface syntax) and re-appended per line after styling, which
    // is safe because no styling run ever crosses a newline.
    const MARKER: &str = " { ... }";
    let mut lines: Vec<(String, &str)> = Vec::new();
    for (part, with_doc) in parts.iter().zip(with_doc) {
        let indent = part.indent;
        if with_doc {
            for line in part.doc.lines() {
                let space = if line.is_empty() { "" } else { " " };
                lines.push((format!("{indent}///{space}{line}"), ""));
            }
        }
        if let Some(body) = part.body
            && part.body_cost() <= remaining
        {
            remaining -= part.body_cost();
            lines.extend(body.lines().map(|line| (line.to_string(), "")));
            continue;
        }
        for line in part.declaration.lines() {
            let (line, marker) = match line.strip_suffix(MARKER) {
                Some(bare) if part.body.is_some() => (bare, MARKER),
                _ => (line, ""),
            };
            lines.push((format!("{indent}{line}"), marker));
        }
    }

    let text: Vec<&str> = lines.iter().map(|(text, _)| text.as_str()).collect();
    let classified = painter.fragment(&text.join("\n"));
    debug_assert_eq!(
        classified.split('\n').count(),
        lines.len().max(1),
        "fragment styling preserves line structure"
    );
    for (styled, (_, marker)) in classified.split('\n').zip(&lines) {
        writeln!(w, "{styled}{marker}")?;
    }
    Ok(lines.len())
}

/// Print the body, or as much of it as `available` lines hold: a window on it,
/// or below five lines only its shape. Returns the number of lines printed, and
/// whether that leaves anything out: the shape of a class can be all of it.
fn write_body(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    desc: &SymbolDescription,
    lines: &[&str],
    available: usize,
) -> std::io::Result<(usize, bool)> {
    let shown: Vec<String> = if lines.len() <= available {
        lines.iter().map(ToString::to_string).collect()
    } else if available >= 5 {
        truncate_body(lines, available)
    } else {
        let shape = elided_shape(painter, desc);
        shape.lines().map(str::to_string).collect()
    };
    for line in &shown {
        writeln!(w, "{line}")?;
    }
    // The shape is highlighted without the project, so equal text can differ in
    // color.
    let plain = |line| console::strip_ansi_codes(line);
    let cut = !shown
        .iter()
        .map(|line| plain(line))
        .eq(lines.iter().map(|line| plain(line)));
    Ok((shown.len(), cut))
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

fn kind_implementations(kind: &SymbolKind) -> &[baml_ide::ImplRow] {
    match kind {
        SymbolKind::Interface {
            implementations, ..
        }
        | SymbolKind::ConcreteType {
            implementations, ..
        } => implementations,
        SymbolKind::Item { .. } | SymbolKind::Member { .. } | SymbolKind::Local { .. } => &[],
    }
}

/// The line of the file on which the code at `offset` was written, or the
/// `#[...]` that made it.
fn written_line(db: &ProjectDatabase, file: SourceFile, offset: TextSize) -> usize {
    let written = file.written_range(db, TextRange::empty(offset));
    line_number_at_offset(file.written_text(db), written.start().into())
}

/// The lines of the file on which the declaration at `range` was written.
fn written_lines(db: &ProjectDatabase, file: SourceFile, range: TextRange) -> (usize, usize) {
    let written = written_place(db, file, range);
    definition_line_range(
        file.written_text(db),
        written.start().into(),
        written.end().into(),
    )
}

/// The lines on which the text of the declaration at `range` starts and ends.
fn first_and_last_line(db: &ProjectDatabase, file: SourceFile, range: TextRange) -> (usize, usize) {
    let written = written_place(db, file, range);
    let line = |offset: TextSize| line_number_at_offset(file.written_text(db), offset.into());
    (line(written.start()), line(written.end()))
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

/// The shape of `desc`, with `{ ... }` for a body that it leaves out.
fn elided_shape(painter: &crate::paint::Painter, desc: &SymbolDescription) -> String {
    if desc.full_body.contains('{') && !desc.shape.contains('{') {
        format!("{} {{ ... }}", styled_declaration(painter, &desc.shape))
    } else {
        painter.fragment(&desc.shape)
    }
}

/// Cut `lines` down to `available`, colored or not: the declaration, every
/// `//# ...` comment with the block under it, and what else fits from both ends.
/// `[... skipped N lines ...]` stands for each gap.
pub(crate) fn truncate_body(lines: &[&str], available: usize) -> Vec<String> {
    let plain: Vec<_> = lines
        .iter()
        .map(|line| console::strip_ansi_codes(line))
        .collect();
    let mut annotated = false;
    let mut keep: Vec<bool> = plain
        .iter()
        .map(|line| {
            let line = line.trim();
            annotated = line.starts_with("//#") || (annotated && !line.is_empty());
            annotated
        })
        .collect();
    // Below its docs and attributes.
    let declaration = plain.iter().position(|line| {
        let line = line.trim_start();
        !line.is_empty() && !line.starts_with("//") && !line.starts_with("#[")
    });
    keep[declaration.unwrap_or(0)] = true;
    // A marker takes the room of a line, so a line that is all of a gap is free.
    let is_whole_gap = |keep: &[bool], i: usize| {
        (i == 0 || keep[i - 1]) && keep.get(i + 1).is_none_or(|kept| *kept)
    };
    let runs = keep.chunk_by(|a, b| a == b);
    let mut cost: usize = runs.map(|run| if run[0] { run.len() } else { 1 }).sum();
    let (mut front, mut back) = (0, keep.len());
    for from_end in [true, false].into_iter().cycle() {
        let next = if from_end {
            keep[..back].iter().rposition(|kept| !kept)
        } else {
            let next = keep[front..].iter().position(|kept| !kept);
            next.map(|i| front + i)
        };
        let Some(next) = next else { break };
        cost += usize::from(!is_whole_gap(&keep, next));
        if cost > available {
            break;
        }
        keep[next] = true;
        if from_end {
            back = next;
        } else {
            front = next + 1;
        }
    }
    for i in 0..keep.len() {
        if is_whole_gap(&keep, i) {
            keep[i] = true;
        }
    }

    let mut shown = Vec::new();
    let mut skipped = 0;
    for (i, line) in lines.iter().enumerate() {
        if !keep[i] {
            skipped += 1;
            continue;
        }
        if skipped > 0 {
            let indent = plain[i].len() - plain[i].trim_start().len();
            let indent = &plain[i][..indent];
            shown.push(format!("{indent}[... skipped {skipped} lines ...]"));
            skipped = 0;
        }
        shown.push((*line).to_string());
    }
    if skipped > 0 {
        shown.push(format!("[... skipped {skipped} lines ...]"));
    }
    shown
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
                let (start, end) = first_and_last_line(db, location.file, location.item_range);
                (path.to_string_lossy().into_owned(), start, end)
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
    project_root: &std::path::Path,
    include_refs: bool,
) -> serde_json::Value {
    let file_path = relative_path(db.file_location(desc.file), project_root);
    // The wire shape keeps every section field present (empty for kinds that
    // don't carry it), so consumers never branch on absence.
    let (instance_methods, static_methods): (&[baml_ide::MethodRef], &[baml_ide::MethodRef]) =
        match &desc.kind {
            SymbolKind::ConcreteType {
                instance_methods,
                static_methods,
                ..
            } => (instance_methods, static_methods),
            _ => (&[], &[]),
        };
    let interface_members: &[baml_ide::InterfaceMember] = match &desc.kind {
        SymbolKind::Interface { members, .. } => members,
        _ => &[],
    };
    let implementations = kind_implementations(&desc.kind);
    serde_json::json!({
        "name": desc.name,
        "kind": desc.kind.definition_kind().as_str(),
        "file": file_path.to_string_lossy(),
        "line": written_line(db, desc.file, desc.name_span.start()),
        "shape": desc.shape,
        "body": desc.full_body,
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
            let (start, end) = first_and_last_line(db, member.file, member.item_range);
            serde_json::json!({
                "category": member.category,
                "name": member.name,
                "declaration": member.declaration,
                "docstring": member.docstring,
                "body": member.body,
                "file": path.to_string_lossy(),
                "line_start": start,
                "line_end": end,
            })
        }).collect::<Vec<_>>(),
        "implementations": implementations.iter().map(|imp| {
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
    })
}
