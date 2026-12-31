use std::collections::HashMap;

use baml_base::{Name, SourceFile, line_index::LineIndex};
use baml_compiler2_hir::{
    contributions::{Definition, DefinitionKind},
    package::{PackageItems, lang_roots, package_items},
};
use baml_type::BuiltinTypeName;
use text_size::{TextRange, TextSize};

use crate::symbols::{Internals, Surface};

#[derive(Clone)]
pub enum ResolvedTarget<'db> {
    Package(baml_base::SourceRoot),
    Namespace {
        package: baml_base::SourceRoot,
        ns_path: Vec<Name>,
    },
    Item(Definition<'db>),
    Member {
        parent: Definition<'db>,
        member_name: Name,
    },
    Keyword(String),
}

impl std::fmt::Debug for ResolvedTarget<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolvedTarget::Package(_) => write!(f, "Package(..)"),
            ResolvedTarget::Namespace { ns_path, .. } => {
                write!(f, "Namespace({ns_path:?})")
            }
            ResolvedTarget::Item(_) => write!(f, "Item(..)"),
            ResolvedTarget::Member { member_name, .. } => {
                write!(f, "Member({member_name:?})")
            }
            ResolvedTarget::Keyword(kw) => write!(f, "Keyword({kw:?})"),
        }
    }
}

/// Resolve a name within a single package to a `ResolvedTarget`.
///
/// This function only handles within-package paths: namespaces, items, members.
/// The package-name case (`baml describe baml`) is handled by the CLI dispatcher.
///
/// # Resolution preference
///
/// For input `s1.s2.…sN`, tries interpretations in order (longest prefix first):
/// 1. `[s1..sN]` is a namespace → `Namespace`
/// 2. `[s1..sN-1]` is a namespace, `sN` is an item → `Item`
/// 3. `[s1..sN-2]` is a namespace, `sN-1` is an item, `sN` is a member → `Member`
/// 4. Returns `None` if no structural interpretation matches.
///
/// For empty input (`n == 0`), returns `None` — the dispatcher handles the
/// project-level case.
pub fn resolve_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    if name.is_empty() {
        return None;
    }

    let segments: Vec<&str> = name.split('.').collect();

    if segments.iter().any(|s| s.is_empty()) {
        return None;
    }

    let n = segments.len();
    let pkg = package_items(db, package);

    if n >= 1 {
        let ns_path: Vec<Name> = segments.iter().map(Name::new).collect();
        if is_valid_namespace(pkg, &ns_path) {
            return Some(ResolvedTarget::Namespace { package, ns_path });
        }
    }

    if n >= 1 {
        let ns_path: Vec<Name> = segments[..n - 1].iter().map(Name::new).collect();
        let item_name = Name::new(segments[n - 1]);
        let def = pkg
            .lookup_type(&ns_path, &item_name)
            .or_else(|| pkg.lookup_value(&ns_path, &item_name));
        // `Internals::Show`: reaching an EXACT path is itself the explicit
        // naming the `_` convention asks for — the reader spelled every
        // segment, `_tz_offset_at` included. Hiding here contradicted the
        // did-you-mean list, which uses `Internals::for_query` and so
        // suggested the very path this refused. `LanguageInternal` stays
        // unaddressable either way: `is_listed` rejects it regardless.
        if let Some(def) = def.filter(|def| is_listed(db, &item_name, *def, Internals::Show)) {
            return Some(ResolvedTarget::Item(def));
        }
    }

    if n >= 2 {
        let ns_path: Vec<Name> = segments[..n - 2].iter().map(Name::new).collect();
        let item_name = Name::new(segments[n - 2]);
        let member_name = Name::new(segments[n - 1]);
        let def = pkg
            .lookup_type(&ns_path, &item_name)
            .or_else(|| pkg.lookup_value(&ns_path, &item_name));
        // Show, for the same reason: naming a member of an internal names
        // the internal.
        if let Some(def) = def.filter(|def| is_listed(db, &item_name, *def, Internals::Show)) {
            return Some(ResolvedTarget::Member {
                parent: def,
                member_name,
            });
        }
    }

    None
}

/// Resolve a lowercase builtin type spelling, optionally followed by a member,
/// to its definition in the `baml` package.
///
/// Intrinsic types (`void`, `never`, `unknown`) intentionally return `None`
/// because they have language-reference topics rather than addressable stdlib
/// definitions.
pub fn resolve_builtin_type_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    let (alias, member_path) = name.split_once('.').unwrap_or((name, ""));
    let builtin = BuiltinTypeName::from_alias(alias)?;
    let definition_path = builtin.builtin_definition_path()?;
    let mut target = definition_path.join(".");
    if !member_path.is_empty() {
        target.push('.');
        target.push_str(member_path);
    }

    let package = lang_roots(db).get(baml_base::LangPackage::Baml)?;
    resolve_target(db, package, &target)
}

fn is_valid_namespace(pkg: &PackageItems<'_>, ns_path: &[Name]) -> bool {
    if ns_path.is_empty() {
        return false;
    }
    let has_exact = pkg.namespaces.contains_key(ns_path);
    let has_children = pkg
        .namespaces
        .keys()
        .any(|k| k.len() > ns_path.len() && k.starts_with(ns_path));
    has_exact || has_children
}

#[derive(Clone)]
pub struct ListingEntry {
    pub package_name: Name,
    pub is_own: bool,
    pub kind: DefinitionKind,
    pub ns_path: Vec<Name>,
    pub item_name: Name,
    pub file: SourceFile,
    pub file_path: String,
    pub line: usize,
}

impl ListingEntry {
    pub fn fqn(&self) -> String {
        let local_path = if self.ns_path.is_empty() {
            self.item_name.as_str().to_string()
        } else {
            let parts: Vec<&str> = self.ns_path.iter().map(Name::as_str).collect();
            format!("{}.{}", parts.join("."), self.item_name.as_str())
        };

        if self.is_own {
            local_path
        } else {
            format!("{}.{}", self.package_name.as_str(), local_path)
        }
    }
}

pub fn list_package_items(
    db: &dyn baml_db::LocatedDb,
    viewer: baml_base::SourceRoot,
    package_id: baml_base::SourceRoot,
    internals: Internals,
) -> Vec<ListingEntry> {
    let pkg = package_items(db, package_id);
    let package_name = crate::render::package_address(db, viewer, package_id);
    collect_entries_from_package(db, pkg, &package_name, package_id == viewer, internals)
}

fn collect_entries_from_package(
    db: &dyn baml_db::LocatedDb,
    pkg: &PackageItems<'_>,
    package_name: &Name,
    is_own: bool,
    internals: Internals,
) -> Vec<ListingEntry> {
    let mut entries = Vec::new();
    let mut line_indexes = HashMap::new();

    for (ns_path, ns_items) in &pkg.namespaces {
        for (name, def) in ns_items.types.iter().chain(ns_items.values.iter()) {
            if let Some(entry) = make_entry(
                db,
                &mut line_indexes,
                &ListedPackage {
                    name: package_name,
                    is_own,
                },
                ns_path.clone(),
                name.clone(),
                *def,
                internals,
            ) {
                entries.push(entry);
            }
        }
    }

    entries.sort_by(|a, b| {
        let a_ns: Vec<&str> = a.ns_path.iter().map(Name::as_str).collect();
        let b_ns: Vec<&str> = b.ns_path.iter().map(Name::as_str).collect();
        a_ns.cmp(&b_ns)
            .then(a.file_path.cmp(&b.file_path))
            .then(a.line.cmp(&b.line))
    });
    entries
}

pub fn list_namespace_items(
    db: &dyn baml_db::LocatedDb,
    viewer: baml_base::SourceRoot,
    package_id: baml_base::SourceRoot,
    namespace_path: &[Name],
    internals: Internals,
) -> Option<Vec<ListingEntry>> {
    let pkg = package_items(db, package_id);
    let package_name = &crate::render::package_address(db, viewer, package_id);
    let is_own = package_id == viewer;

    let has_exact = pkg.namespaces.contains_key(namespace_path);
    let has_children = pkg
        .namespaces
        .keys()
        .any(|k| k.len() > namespace_path.len() && k.starts_with(namespace_path));

    if !has_exact && !has_children {
        return None;
    }

    let mut entries = Vec::new();
    let mut line_indexes = HashMap::new();

    for (ns_path, ns_items) in &pkg.namespaces {
        if ns_path.len() < namespace_path.len() {
            continue;
        }
        if !ns_path.starts_with(namespace_path) {
            continue;
        }

        for (name, def) in ns_items.types.iter().chain(ns_items.values.iter()) {
            if let Some(entry) = make_entry(
                db,
                &mut line_indexes,
                &ListedPackage {
                    name: package_name,
                    is_own,
                },
                ns_path.clone(),
                name.clone(),
                *def,
                internals,
            ) {
                entries.push(entry);
            }
        }
    }

    entries.sort_by(|a, b| a.file_path.cmp(&b.file_path).then(a.line.cmp(&b.line)));
    Some(entries)
}

/// What `baml describe`'s listings show, stated once for every call site.
///
/// A listing is an ADDRESSING view: its output is meant to paste back into
/// `baml describe`, so it keeps everything that resolves and drops only what
/// cannot be named at all. That is why it is the one view that shows
/// carriers.
fn is_listed(
    db: &dyn baml_compiler2_hir::Db,
    item_name: &Name,
    def: Definition<'_>,
    internals: Internals,
) -> bool {
    match crate::symbols::surface_of(db, item_name, def) {
        Surface::LanguageInternal => false,
        Surface::Generated => true,
        // `baml.Int` resolves and has documentation worth reading, even
        // though `int` is how one writes it.
        Surface::AliasedCarrier => true,
        Surface::StdlibInternal => internals == Internals::Show,
        Surface::Public => true,
    }
}

struct ListedPackage<'n> {
    name: &'n Name,
    is_own: bool,
}

fn make_entry<'db>(
    db: &'db dyn baml_db::LocatedDb,
    line_indexes: &mut HashMap<SourceFile, LineIndex<'db>>,
    package: &ListedPackage<'_>,
    ns_path: Vec<Name>,
    item_name: Name,
    def: Definition<'db>,
    internals: Internals,
) -> Option<ListingEntry> {
    if !is_listed(db, &item_name, def, internals) {
        return None;
    }
    let (file, name_span) = crate::syntax::definition_span(db, def)?;
    let file_path = db.file_location(file).display().to_string();
    let line = entry_line(db, line_indexes, file, name_span.start());

    Some(ListingEntry {
        package_name: package.name.clone(),
        is_own: package.is_own,
        kind: def.kind(),
        ns_path,
        item_name,
        file,
        file_path,
        line,
    })
}

fn entry_line<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    line_indexes: &mut HashMap<SourceFile, LineIndex<'db>>,
    file: SourceFile,
    offset: TextSize,
) -> usize {
    let written = file.written_range(db, TextRange::empty(offset));
    let index = line_indexes
        .entry(file)
        .or_insert_with(|| LineIndex::new(file.written_text(db)));
    let (line, _column) = index
        .offset_to_position(written.start().into())
        .unwrap_or_else(|| unreachable!("contribution name spans lie inside their file's text"));
    usize::try_from(line).unwrap_or_else(|_| unreachable!("a u32 line number fits in usize")) + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ProjectTest;

    fn list_package_items_user(project: &ProjectTest) -> Vec<ListingEntry> {
        let package_id = project.package;
        list_package_items(&project.db, project.package, package_id, Internals::Hide)
    }

    fn list_namespace_items_user(
        project: &ProjectTest,
        ns_segments: &[&str],
    ) -> Option<Vec<ListingEntry>> {
        let package_id = project.package;
        let ns_path: Vec<Name> = ns_segments.iter().map(Name::new).collect();
        list_namespace_items(
            &project.db,
            project.package,
            package_id,
            &ns_path,
            Internals::Hide,
        )
    }

    fn format_listing_entry(project: &ProjectTest, entry: &ListingEntry) -> String {
        let filename = entry.file.path(&project.db).file_name().to_string();
        format!(
            "{:<16} {:<32} {filename}:{}",
            entry.kind.as_str(),
            entry.fqn(),
            entry.line,
        )
    }

    fn make_multi_ns_project() -> ProjectTest {
        let mut builder = ProjectTest::builder();
        builder.source(
            "types.baml",
            r#"
class Point {
    x: int
    y: int
}
"#,
        );
        builder.source(
            "llm/models.baml",
            r#"
class Config {
    model: string
    temperature: float
}

function llm_identity(input: string) -> string {
    return input;
}
"#,
        );
        builder.source(
            "lorem/types.baml",
            r#"
class Resume {
    name: string
}
"#,
        );
        builder.build()
    }

    fn make_deep_ns_project() -> ProjectTest {
        let mut builder = ProjectTest::builder();
        builder.source(
            "foo/bar/types.baml",
            r#"
class Baz {
    field: int
}
"#,
        );
        builder.build()
    }

    #[test]
    fn list_package_items_multi_namespace() {
        let project = make_multi_ns_project();
        let entries = list_package_items_user(&project);

        assert!(!entries.is_empty());

        let listing: String = entries
            .iter()
            .map(|e| format_listing_entry(&project, e))
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!(listing);
    }

    #[test]
    fn list_package_items_sorted_by_ns_then_file_then_line() {
        let project = make_multi_ns_project();
        let entries = list_package_items_user(&project);

        let fqns: Vec<String> = entries.iter().map(ListingEntry::fqn).collect();
        let root_end = fqns
            .iter()
            .position(|f| f.contains('.'))
            .unwrap_or(fqns.len());
        for fqn in &fqns[..root_end] {
            assert!(!fqn.contains('.'), "expected root item, got {fqn}");
        }
        for fqn in &fqns[root_end..] {
            assert!(fqn.contains('.'), "expected namespaced item, got {fqn}");
        }
    }

    #[test]
    fn list_package_items_fqns_include_namespace() {
        let project = make_multi_ns_project();
        let entries = list_package_items_user(&project);

        assert!(entries.iter().any(|e| e.fqn() == "Point"));

        assert!(entries.iter().any(|e| e.fqn() == "llm.Config"));
        assert!(entries.iter().any(|e| e.fqn() == "llm.llm_identity"));
        assert!(entries.iter().any(|e| e.fqn() == "lorem.Resume"));
    }

    #[test]
    fn a_named_root_lists_its_own_items_bare() {
        use baml_db::{ProjectDatabase, SourceRootKind, SourceRootSpec, testing::TestDbExt};
        let mut db = ProjectDatabase::new();
        let root = db
            .add_source_root(
                SourceRootSpec::new("/named", SourceRootKind::Workspace).named(Name::new("app")),
            )
            .expect("a named root");
        db.file("/named/main.baml", "class Point { x: int }\n");
        let entries = list_package_items(&db, root, root, Internals::Hide);
        let fqns: Vec<String> = entries.iter().map(ListingEntry::fqn).collect();
        assert!(fqns.iter().any(|fqn| fqn == "Point"), "{fqns:?}");
        assert!(!fqns.iter().any(|fqn| fqn.starts_with("app.")), "{fqns:?}");
    }

    #[test]
    fn list_package_items_addresses_a_dependency_by_the_viewers_edge_name() {
        use baml_db::{ProjectDatabase, SourceRootKind, SourceRootSpec, testing::TestDbExt};
        let mut db = ProjectDatabase::new();
        let workspace = db.workspace(std::path::Path::new("/edge-name"));
        let dependency = db
            .add_source_root(
                SourceRootSpec::new("/foo", SourceRootKind::Dependency).named(Name::new("foo")),
            )
            .expect("a named dependency root");
        db.add_dependency(
            workspace,
            baml_base::Dependency {
                name: Name::new("bar"),
                root: dependency,
            },
        )
        .expect("the workspace depends on `foo` as `bar`");
        db.file("/foo/main.baml", "class Point { x: int }\n");
        let entries = list_package_items(&db, workspace, dependency, Internals::Hide);
        let fqns: Vec<String> = entries.iter().map(ListingEntry::fqn).collect();
        assert!(fqns.iter().any(|fqn| fqn == "bar.Point"), "{fqns:?}");
        assert!(!fqns.iter().any(|fqn| fqn.starts_with("foo.")), "{fqns:?}");
    }

    #[test]
    fn list_package_items_builtin_fqns_include_package_name() {
        let project = make_multi_ns_project();
        let pkg_id = lang_roots(&project.db)
            .get(baml_base::LangPackage::Baml)
            .unwrap();
        let entries = list_package_items(&project.db, project.package, pkg_id, Internals::Hide);

        assert!(
            entries.iter().any(|e| e.fqn() == "baml.iter.Range"),
            "expected builtin listing to include package-qualified names"
        );
        assert!(
            !entries.iter().any(|e| e.fqn() == "iter.Range"),
            "builtin listing must not emit unqualified names"
        );
    }

    #[test]
    fn language_internal_functions_are_hidden_from_listing() {
        let mut builder = ProjectTest::builder();
        builder.source(
            "tests.baml",
            r#"
function identity(value: string) -> string {
    value
}

test "identity" {
    assert.equal(identity("ok"), "ok")
}
"#,
        );
        let project = builder.build();
        let pkg_id = project.package;
        let pkg = package_items(&project.db, pkg_id);
        let (internal_name, internal_def) = pkg
            .namespaces
            .values()
            .flat_map(|namespace| namespace.values.iter())
            .find(|(name, _)| baml_compiler2_ast::is_init_test_function(name))
            .expect("test lowering should synthesize an init function");

        assert!(internal_def.is_language_internal(&project.db));
        assert!(
            list_package_items(&project.db, project.package, pkg_id, Internals::Hide)
                .iter()
                .all(|entry| entry.item_name.as_str() != internal_name.as_str())
        );
        assert!(resolve_target(&project.db, pkg_id, internal_name.as_str()).is_none());
    }

    #[test]
    fn list_namespace_items_llm() {
        let project = make_multi_ns_project();
        let entries = list_namespace_items_user(&project, &["llm"]);
        assert!(entries.is_some());
        let entries = entries.unwrap();

        assert!(entries.iter().all(|e| e.fqn().starts_with("llm.")));
        assert!(entries.iter().any(|e| e.fqn() == "llm.Config"));
        assert!(entries.iter().any(|e| e.fqn() == "llm.llm_identity"));

        let listing: String = entries
            .iter()
            .map(|e| format_listing_entry(&project, e))
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!(listing);
    }

    #[test]
    fn list_namespace_items_nonexistent() {
        let project = make_multi_ns_project();
        let entries = list_namespace_items_user(&project, &["nonexistent"]);
        assert!(entries.is_none());
    }

    #[test]
    fn list_namespace_items_lorem() {
        let project = make_multi_ns_project();
        let entries = list_namespace_items_user(&project, &["lorem"]);
        assert!(entries.is_some());
        let entries = entries.unwrap();
        assert!(entries.iter().any(|e| e.fqn() == "lorem.Resume"));
    }

    #[test]
    fn round_trip_listing_to_resolve() {
        let project = make_multi_ns_project();
        let pkg_id = project.package;
        let entries = list_package_items(&project.db, project.package, pkg_id, Internals::Hide);

        for entry in &entries {
            let fqn = entry.fqn();
            let resolved = resolve_target(&project.db, pkg_id, &fqn);
            assert!(
                matches!(resolved, Some(ResolvedTarget::Item(_))),
                "FQN `{fqn}` was listed but does not resolve as Item; got {:?}",
                resolved.as_ref().map(std::mem::discriminant),
            );
        }
    }

    #[test]
    fn round_trip_listing_to_resolve_internals() {
        let project = make_multi_ns_project();
        let stdlib = lang_roots(&project.db)
            .get(baml_base::LangPackage::Baml)
            .unwrap();
        let entries = list_package_items(&project.db, project.package, stdlib, Internals::Show);

        let internals: Vec<String> = entries
            .iter()
            .filter(|entry| entry.item_name.as_str().starts_with('_'))
            .map(super::ListingEntry::fqn)
            .collect();
        assert!(
            !internals.is_empty(),
            "the stdlib declares `_`-prefixed helpers; showing internals must list them"
        );

        for fqn in &internals {
            let within_package = fqn
                .strip_prefix("baml.")
                .unwrap_or_else(|| unreachable!("a `baml` listing is package-qualified: {fqn}"));
            let resolved = resolve_target(&project.db, stdlib, within_package);
            assert!(
                matches!(resolved, Some(ResolvedTarget::Item(_))),
                "`{fqn}` was listed but does not resolve as Item; got {:?}",
                resolved.as_ref().map(std::mem::discriminant),
            );
        }
    }

    #[test]
    fn round_trip_listing_to_resolve_deep_ns() {
        let project = make_deep_ns_project();
        let pkg_id = project.package;
        let entries = list_package_items(&project.db, project.package, pkg_id, Internals::Hide);

        assert!(
            !entries.is_empty(),
            "expected at least one entry in deep_ns project"
        );

        for entry in &entries {
            let fqn = entry.fqn();
            let resolved = resolve_target(&project.db, pkg_id, &fqn);
            assert!(
                matches!(resolved, Some(ResolvedTarget::Item(_))),
                "FQN `{fqn}` was listed but does not resolve as Item; got {:?}",
                resolved.as_ref().map(std::mem::discriminant),
            );
        }
    }

    #[test]
    fn round_trip_namespace() {
        let project = make_multi_ns_project();
        let pkg_id = project.package;
        let pkg = package_items(&project.db, pkg_id);

        for ns_path in pkg.namespaces.keys() {
            if ns_path.is_empty() {
                continue;
            }
            let dotted: String = ns_path
                .iter()
                .map(Name::as_str)
                .collect::<Vec<_>>()
                .join(".");
            let resolved = resolve_target(&project.db, pkg_id, &dotted);
            assert!(
                matches!(resolved, Some(ResolvedTarget::Namespace { .. })),
                "namespace path `{dotted}` should resolve as Namespace; got {:?}",
                resolved.as_ref().map(std::mem::discriminant),
            );
        }
    }

    #[test]
    fn round_trip_namespace_deep() {
        let project = make_deep_ns_project();
        let pkg_id = project.package;
        let pkg = package_items(&project.db, pkg_id);

        let mut checked = 0;
        for ns_path in pkg.namespaces.keys() {
            if ns_path.is_empty() {
                continue;
            }
            let dotted: String = ns_path
                .iter()
                .map(Name::as_str)
                .collect::<Vec<_>>()
                .join(".");
            let resolved = resolve_target(&project.db, pkg_id, &dotted);
            assert!(
                matches!(resolved, Some(ResolvedTarget::Namespace { .. })),
                "namespace path `{dotted}` should resolve as Namespace; got {:?}",
                resolved.as_ref().map(std::mem::discriminant),
            );
            checked += 1;
        }
        assert!(
            checked > 0,
            "expected at least one non-root namespace in deep_ns project"
        );
    }

    #[test]
    fn round_trip_member() {
        let project = make_multi_ns_project();
        let pkg_id = project.package;
        let entries = list_package_items(&project.db, project.package, pkg_id, Internals::Hide);

        let mut checked = 0;

        for entry in &entries {
            let item_fqn = entry.fqn();

            let def = {
                let pkg = package_items(&project.db, pkg_id);
                pkg.lookup_type(&entry.ns_path, &entry.item_name)
                    .or_else(|| pkg.lookup_value(&entry.ns_path, &entry.item_name))
            };
            let Some(def) = def else { continue };

            let Some((item_file, item_name_span)) =
                crate::syntax::definition_span(&project.db, def)
            else {
                continue;
            };
            let outline = crate::outline::file_outline(&project.db, item_file);
            let item_name_text = {
                let text = item_file.text(&project.db);
                text[item_name_span].to_string()
            };

            for outline_item in outline {
                if outline_item.name != item_name_text {
                    continue;
                }
                for child in &outline_item.children {
                    let member_path = format!("{item_fqn}.{}", child.name);
                    let resolved = resolve_target(&project.db, pkg_id, &member_path);
                    assert!(
                        matches!(resolved, Some(ResolvedTarget::Member { .. })),
                        "member `{member_path}` should resolve as Member; got {:?}",
                        resolved.as_ref().map(std::mem::discriminant),
                    );
                    checked += 1;
                }
            }
        }

        assert!(checked > 0, "expected at least one member to be checked");
    }
}
