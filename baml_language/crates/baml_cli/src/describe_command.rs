#![allow(clippy::print_stderr)]

use std::{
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

// The full-output hint is computed before sections are rendered, so fixed
// layout groups have explicit costs shared by the planner and renderer.
const ITEM_HEADER_COST: usize = 1;
const SECTION_HEADER_COST: usize = 2;
const CONTAINER_SECTION_COST: usize = 3;
const LIST_ENTRY_COST: usize = 1;

pub fn write_description_with_options(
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
    let raw_full_source: Option<String> = (options.full_body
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
            let (tree, range) = declaration_source(db, desc.file, desc.item_range);
            baml_db::without_variable_marks(&tree.text()[range])
        });
    let body_lines: Vec<&str> = match &raw_full_source {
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
    let highlighted_body = (colors && interface.is_none())
        .then(|| baml_db::without_variable_marks(&hl.declaration(desc.file, desc.item_range)));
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
    let mut remaining = available.saturating_sub(interface_skeleton_lines(desc, members));
    let admit = |cost: usize, remaining: &mut usize| -> bool {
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
        lines.extend(desc.shape.lines().map(|line| (line.to_string(), false)));
    } else {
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

fn impl_row_cost(imp: &describe::ImplRow) -> usize {
    LIST_ENTRY_COST
        + (imp.associated_types.len() + imp.field_links.len()) * LIST_ENTRY_COST
        + imp.methods.iter().map(method_line_cost).sum::<usize>()
}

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

fn write_method_row(
    w: &mut impl std::io::Write,
    db: &ProjectDatabase,
    painter: &crate::paint::Painter,
    project_root: &std::path::Path,
    indent: &str,
    m: &describe::MethodRef,
) -> std::io::Result<()> {
    if let Some(doc) = &m.docstring {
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

    let mut annotated_ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < body_lines.len() {
        if body_lines[i].trim().starts_with("//#") {
            let start = i;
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

    let annotated_line_count: usize = annotated_ranges
        .iter()
        .map(|(start, end)| end - start)
        .sum();

    let skip_line_reserve = 2;
    let header_reserve = 1;
    let remaining_for_content = available_lines
        .saturating_sub(header_reserve)
        .saturating_sub(skip_line_reserve)
        .saturating_sub(annotated_line_count);

    let head_lines_count = remaining_for_content / 2;
    let tail_lines_count = remaining_for_content.saturating_sub(head_lines_count);

    let mut included: std::collections::HashSet<usize> = std::collections::HashSet::new();

    included.insert(0);

    for idx in 1..(1 + head_lines_count).min(body_lines.len()) {
        included.insert(idx);
    }

    let tail_start = body_lines.len().saturating_sub(tail_lines_count);
    for idx in tail_start..body_lines.len() {
        included.insert(idx);
    }

    for (start, end) in &annotated_ranges {
        for idx in *start..*end {
            included.insert(idx);
        }
    }

    let mut result = Vec::new();
    let mut last_included: Option<usize> = None;

    for (idx, line) in body_lines.iter().enumerate() {
        if included.contains(&idx) {
            if let Some(last) = last_included {
                let skipped = idx - last - 1;
                if skipped > 0 {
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
    serde_json::json!({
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
