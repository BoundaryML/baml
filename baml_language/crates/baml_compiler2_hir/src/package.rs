//! Package-level cross-file symbol aggregation.
//!
//! A package IS a [`SourceRoot`]: package identity is the root's input id,
//! every package-level query is keyed on it, and a package reaches another
//! only through an edge in its own [`SourceRoot::dependencies`] list, under
//! the name that edge carries.

use std::collections::BTreeSet;

use baml_base::{
    Dependency, LangRoots, Name, PathOrigin, SourceFile, SourceRoot, SourceRootKind, Span,
};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase};
use baml_type::{
    DeclName, PathName,
    normalize::{PackageOrder, Relation},
    wire::{DepSlot, Dependencies, Digest, EdgePath},
};
use indexmap::{IndexMap, IndexSet};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use crate::{
    body::{FunctionBody, function_body},
    contributions::Definition,
    item_data::{file_functions, is_required_interface_method},
    loc::FunctionLoc,
    namespace::{
        NameConflict, NamespaceId, NamespaceItems, namespace_declares, namespace_files,
        namespace_items,
    },
};

/// A namespace and a root-level declaration with the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceShadow<'db> {
    /// The namespace name that shadows (e.g., "foo" from `foo/`).
    pub ns_name: Name,
    /// The root-level definition being shadowed.
    pub shadowed_def: Definition<'db>,
}

impl<'db> NamespaceShadow<'db> {
    /// The error, at the item's name.
    pub fn to_diagnostic(&self, db: &'db dyn crate::Db) -> Diagnostic {
        let def = self.shadowed_def;
        let file = def.file(db);
        let kind = def.kind_name();
        let mut diag = Diagnostic::error(
            DiagnosticId::NamespaceNameCollision,
            format!(
                "`{}` is both a root-level {kind} and the namespace `{}/`",
                self.ns_name, self.ns_name
            ),
        );
        let contributions = crate::file_symbol_contributions(db, file);
        let named = (contributions.types.iter())
            .chain(&contributions.values)
            .find(|(_, contribution)| contribution.definition == def);
        if let Some((_, contribution)) = named {
            diag = diag.with_primary(
                Span {
                    file_id: file.file_id(db),
                    range: contribution.name_span,
                },
                format!(
                    "`root.{0}.X` would have two meanings: rename this {kind} or the folder, or \
                     call the folder `_{0}/` if it shouldn't be a namespace",
                    self.ns_name
                ),
            );
        }
        diag.with_phase(DiagnosticPhase::Validation)
    }
}

// ── Roots as packages ────────────────────────────────────────────────────────

/// Packages in the order they were found.
type RootSet = IndexSet<SourceRoot, FxBuildHasher>;

/// `found` and every package `edges` leads to from there: breadth-first, the
/// edges of each package in the order given. No package is asked twice.
fn reach<I: IntoIterator<Item = SourceRoot>>(
    mut found: RootSet,
    mut edges: impl FnMut(SourceRoot) -> I,
) -> RootSet {
    let mut next = 0;
    while let Some(&root) = found.get_index(next) {
        found.extend(edges(root));
        next += 1;
    }
    found
}

/// The packages `root` lists that are not the language's, by edge name.
fn edges_by_name(db: &dyn crate::Db, root: SourceRoot) -> Vec<SourceRoot> {
    let mut edges: Vec<&Dependency> = root
        .dependencies(db)
        .iter()
        .filter(|edge| edge.root.kind(db) != SourceRootKind::Stdlib)
        .collect();
    edges.sort_by_key(|edge| &edge.name);
    edges.into_iter().map(|edge| edge.root).collect()
}

/// The `Workspace`-kind source roots, in table order.
#[salsa::tracked(returns(ref))]
pub fn workspace_roots(db: &dyn crate::Db) -> Vec<SourceRoot> {
    db.source_roots()
        .roots(db)
        .iter()
        .copied()
        .filter(|root| root.kind(db) == SourceRootKind::Workspace)
        .collect()
}

/// The packages `viewer` can see: itself, then its dependency closure
/// breadth-first, each package's edges in declared order. Every "which impls
/// (or items) exist?" question is asked from a package and answered over
/// exactly this set — never the whole database, which also holds packages
/// `viewer` cannot name.
#[salsa::tracked(returns(ref))]
pub fn visible_packages(db: &dyn crate::Db, viewer: SourceRoot) -> Vec<SourceRoot> {
    reach(RootSet::from_iter([viewer]), |root| {
        root.dependencies(db).iter().map(|edge| edge.root)
    })
    .into_iter()
    .collect()
}

/// [`visible_packages`] without `root` itself.
pub fn package_dependency_closure(db: &dyn crate::Db, root: SourceRoot) -> &[SourceRoot] {
    &visible_packages(db, root)[1..]
}

/// The roots emitted into `root`'s program — `root` and its dependency
/// closure — in source-root table order (`Stdlib < Dependency < Workspace <
/// Dynamic`), so the stdlib keeps its user-independent prefix of every index
/// space. This is the world an emit sees: never the whole database, which
/// may hold other workspace roots that cannot share a program with this one.
#[salsa::tracked(returns(ref))]
pub fn world_roots(db: &dyn crate::Db, root: SourceRoot) -> Vec<SourceRoot> {
    let visible = visible_packages(db, root);
    db.source_roots()
        .roots(db)
        .iter()
        .copied()
        .filter(|candidate| visible.contains(candidate))
        .collect()
}

/// Every file of [`world_roots`], root by root in table order, each root's
/// files in its own order — the file set a program built for `root` is
/// emitted from.
#[salsa::tracked(returns(ref))]
pub fn world_files(db: &dyn crate::Db, root: SourceRoot) -> Vec<SourceFile> {
    world_roots(db, root)
        .iter()
        .flat_map(|root| root.files(db).iter().copied())
        .collect()
}

/// The dependency edge of `root` named `name`, if it has one.
///
/// The ONE place an edge name becomes the package it reaches: `baml` in
/// `baml.Array` resolves through the spelling package's own edge list and
/// nowhere else. A package that lists no edge under a name cannot reach it,
/// whatever else the database holds.
pub fn dependency_named(db: &dyn crate::Db, root: SourceRoot, name: &Name) -> Option<SourceRoot> {
    root.dependencies(db)
        .iter()
        .find(|dependency| dependency.name == *name)
        .map(|dependency| dependency.root)
}

/// A package's edge table: every package it reaches, by the name it reaches
/// it under — its manifest edges, then the language packages under their
/// fixed names. The language packages are reachable from every package,
/// their own siblings included: `reflect` calls methods of `baml`'s builtin
/// carriers (`Array.push`) while `baml` depends on `reflect`, which no
/// manifest edge could express without a cycle. A non-stdlib root already
/// carries the prelude as explicit edges, so for it the fixed names add
/// nothing.
#[salsa::tracked(returns(ref))]
pub fn edge_table(db: &dyn crate::Db, root: SourceRoot) -> Vec<(Name, SourceRoot)> {
    let mut edges: Vec<(Name, SourceRoot)> = root
        .dependencies(db)
        .iter()
        .map(|edge| (edge.name.clone(), edge.root))
        .collect();
    let lang = lang_roots(db);
    for package in baml_base::LangPackage::ALL {
        let name = package.manifest_name();
        if let Some(lang_root) = lang.get(package)
            && lang_root != root
            && !edges.iter().any(|(edge, _)| edge == name)
        {
            edges.push((Name::new(name), lang_root));
        }
    }
    edges
}

/// The spelling of the edge from a package to itself.
pub use baml_parser::names::ROOT_SEGMENT;

/// How the first segment of a path is read. Decided ONCE, here in HIR, and
/// handed to every consumer: nothing downstream maps a head name to a
/// package. The reading of the segments after the head follows from it.
///
/// Precedence for a WRITTEN path, outermost claim last: a binding in scope
/// (the caller's, before [`path_head`] is asked), an item of the writer's
/// own namespace, then `root` or an edge of the writer's package. An item
/// spelled like a package shadows the package entirely (`#4543`): with a
/// class `reflect` in the namespace, `reflect.signature` is a member of that
/// class, and the package `reflect` is unreachable by that name from there.
/// A compiler-written path is read by identity instead ([`PathHead::Lang`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathHead {
    /// `root`, or a dependency edge of the reading package: the package it
    /// reaches. The rest of the path is `<namespaces>.<item>` inside that
    /// package, then members of the item. A lexical name shadows it, as a
    /// binding does in a body.
    Package(SourceRoot),
    /// A language package the COMPILER named, by identity
    /// ([`PathOrigin::Compiler`]): read exactly like `Package`, except that
    /// no name in any scope shadows it — rustc's `$crate`. What lowered
    /// syntax reaches the standard library through.
    Lang(SourceRoot),
    /// A plain name of the surrounding scope: an item of the file's own
    /// namespace, or a name only a lexical scope declares (a generic
    /// parameter). The rest of the path are members of what it names. Also
    /// the head of an item the COMPILER named (`Owner.Method`), which
    /// is the namespace's item and nothing a binding can shadow.
    Plain,
}

/// The package `first` names when it heads a qualified path written in
/// `own`: `root` is `own` itself, any other name is `own`'s edge of that
/// name ([`dependency_named`]). `None` when `first` names no package the
/// writer can see — the path is then read in the surrounding scope.
///
/// A package's own declared name is NOT among its edges: a package spells
/// itself as `root` and nothing else (Rust's `crate`), so the standard
/// library writes `root.json.json` inside `baml`, and a project named `app`
/// that writes `app.Foo` names an item `app` of its scope. The name on the
/// manifest is display metadata and the default a dependent spells the
/// package by, never a way to reach it.
///
/// Stdlib roots additionally reach their siblings through the implicit edges
/// of [`edge_table`]: `trace.Span` uses `baml.errors.Context`, while `baml`
/// already depends on `trace`.
///
/// The ONE place a written first segment becomes a package; whether the
/// segment is read as one at all is [`path_head`]'s call.
pub fn path_package(db: &dyn crate::Db, own: SourceRoot, first: &Name) -> Option<SourceRoot> {
    if first == ROOT_SEGMENT {
        return Some(own);
    }
    if own.kind(db) != SourceRootKind::Stdlib {
        return dependency_named(db, own, first);
    }
    edge_table(db, own)
        .iter()
        .find(|(edge, _)| edge == first)
        .map(|&(_, target)| target)
}

/// The package `first` names as a qualifier written in the namespace
/// `namespace` of `own`; `None` when an item of that namespace claims it.
pub(crate) fn qualifier_package(
    db: &dyn crate::Db,
    own: SourceRoot,
    namespace: &[Name],
    first: &Name,
) -> Option<SourceRoot> {
    // `root` before any item: nothing may be named `root` (E0176), so a
    // refused item of that name cannot take every `root.X` of its namespace
    // down with it.
    if first != ROOT_SEGMENT && namespace_declares(db, own, namespace, first) {
        return None;
    }
    path_package(db, own, first)
}

/// The [`PathHead`] of `segments`, written in the namespace `namespace` of
/// `own`, once no binding has claimed the first segment. An item of that
/// namespace claims it next ([`crate::namespace::namespace_declares`]); only
/// then is the segment read as `root` or an edge. A package segment is a
/// QUALIFIER — it has a path after it — so a lone name is never a package:
/// `log` alone is the item `log`, `log.info` starts at the package. Nothing
/// else about the path's length decides anything: `Cart.empty` is `Plain`
/// and reads as the item `Cart` followed by its member.
pub fn path_head(
    db: &dyn crate::Db,
    own: SourceRoot,
    namespace: &[Name],
    segments: &[Name],
) -> PathHead {
    match segments {
        [first, _, ..] => {
            qualifier_package(db, own, namespace, first).map_or(PathHead::Plain, PathHead::Package)
        }
        _ => PathHead::Plain,
    }
}

/// The [`PathHead`] of a path the COMPILER wrote ([`PathOrigin::Compiler`]),
/// never looked up in any scope: a language package's fixed name is read by
/// identity from where the stdlib is installed (not installed, it is a plain
/// name that resolves to nothing); any other first segment is an item of the
/// writer's own namespace ([`baml_base::Path::compiler_item`]).
fn compiler_path_head(db: &dyn crate::Db, segments: &[Name]) -> PathHead {
    match segments {
        [first, _, ..] => baml_base::LangPackage::from_manifest_name(first)
            .and_then(|package| lang_roots(db).get(package))
            .map_or(PathHead::Plain, PathHead::Lang),
        [_] => PathHead::Plain,
        [] => unreachable!("a compiler-written path names an item"),
    }
}

/// The [`PathHead`] of `segments` as `origin` says it was written:
/// [`path_head`] or `compiler_path_head`.
pub fn path_head_for(
    db: &dyn crate::Db,
    own: SourceRoot,
    namespace: &[Name],
    origin: PathOrigin,
    segments: &[Name],
) -> PathHead {
    match origin {
        PathOrigin::Written => path_head(db, own, namespace, segments),
        PathOrigin::Compiler => compiler_path_head(db, segments),
    }
}

/// Where the language packages are installed in this database.
pub fn lang_roots(db: &dyn crate::Db) -> LangRoots {
    db.lang_roots_input()
        .map(|input| input.roots(db))
        .unwrap_or_default()
}

/// What an internal error calls `root`: the package's own name, or its id when
/// it has none. Never compared, stored or parsed.
pub fn package_label(db: &dyn crate::Db, root: SourceRoot) -> String {
    root.self_name(db)
        .map_or_else(|| format!("{root:?}"), |name| name.to_string())
}

/// The order one package writes type heads in: every package it can see, in
/// one line.
///
/// A union the compiler normalizes has no declared order, so it needs one
/// that is the same in every session that compiles the package. The line
/// keeps to the order type tags are meant to have where the package can know
/// it ([`Relation::Known`]), and is a fixed choice where it cannot:
///
/// 1. The language's packages come first, in the order the compiler installs
///    them, which is the order a program places them in.
/// 2. A package comes after everything it depends on.
/// 3. Two packages neither of which depends on the other have no order any
///    runtime must keep. The one with the lesser route from the owner comes
///    first: fewer edges, then the edges' names. That is the owner's own
///    spelling of them, so it does not depend on the session, and it is
///    [`Relation::Arbitrary`], which carries [`Unrelated`].
///
/// Two heads of one package are in name order, which is not this type's to
/// say. The line is read from each root's edge list, which for a package
/// served from its interface is what the interface records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenPackageOrder(FxHashMap<SourceRoot, Place>);

/// Where a visible package stands in a [`WrittenPackageOrder`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    rank: usize,
    /// Every package it depends on, directly or not, but the language's.
    /// `None` for a language package, which every package may reach.
    reaches: Option<FxHashSet<SourceRoot>>,
}

/// Two packages no program is bound to order: neither depends on the other,
/// or the owner cannot see one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unrelated;

impl PackageOrder<SourceRoot> for WrittenPackageOrder {
    type Arbitrary = Unrelated;

    /// How `a` and `b` stand. A package the owner cannot see comes after
    /// every one it can, in an order that means nothing.
    fn relation(&self, a: &SourceRoot, b: &SourceRoot) -> Relation<Unrelated> {
        if a == b {
            return Relation::Known(std::cmp::Ordering::Equal);
        }
        let known = |place: &Place, other: &SourceRoot| {
            (place.reaches.as_ref()).is_none_or(|reaches| reaches.contains(other))
        };
        match (self.0.get(a), self.0.get(b)) {
            (Some(at_a), Some(at_b)) => {
                let ordering = at_a.rank.cmp(&at_b.rank);
                if known(at_a, b) || known(at_b, a) {
                    Relation::Known(ordering)
                } else {
                    Relation::Arbitrary(ordering, Unrelated)
                }
            }
            (at_a, at_b) => Relation::Arbitrary(
                (at_a.is_none().cmp(&at_b.is_none())).then_with(|| a.cmp(b)),
                Unrelated,
            ),
        }
    }
}

/// The order `owner` writes type heads in. See [`WrittenPackageOrder`].
#[salsa::tracked(returns(ref))]
pub fn written_package_order(db: &dyn crate::Db, owner: SourceRoot) -> WrittenPackageOrder {
    let is_language = |root: &SourceRoot| root.kind(db) == SourceRootKind::Stdlib;
    // The linker places the language's packages by the same table
    // ([`program_order`]).
    let language = db.source_roots().roots(db).iter().copied();
    let mut places: FxHashMap<SourceRoot, Place> = language
        .filter(is_language)
        .enumerate()
        .map(|(rank, root)| {
            (
                root,
                Place {
                    rank,
                    reaches: None,
                },
            )
        })
        .collect();

    // Every other package the owner sees, by its least route. A dependency
    // is placed before its dependent; among the packages that may come next,
    // the least route first.
    let mut waiting: IndexMap<SourceRoot, Vec<SourceRoot>, FxBuildHasher> = IndexMap::default();
    if !is_language(&owner) {
        reach(RootSet::from_iter([owner]), |root| {
            let edges = edges_by_name(db, root);
            waiting.insert(root, edges.clone());
            edges
        });
    }
    while !waiting.is_empty() {
        let ready = waiting
            .values()
            .position(|edges| !edges.iter().any(|target| waiting.contains_key(target)))
            // A cycle of edges is refused before anything is compiled. If
            // one is here all the same, the route alone orders it.
            .unwrap_or(0);
        let Some((package, edges)) = waiting.shift_remove_index(ready) else {
            break;
        };
        // Every dependency's set is complete by now.
        let mut reaches = FxHashSet::default();
        for target in edges {
            reaches.insert(target);
            let place = places.get(&target).and_then(|place| place.reaches.as_ref());
            reaches.extend(place.into_iter().flatten());
        }
        let rank = places.len();
        places.insert(
            package,
            Place {
                rank,
                reaches: Some(reaches),
            },
        );
    }
    WrittenPackageOrder(places)
}

/// Where each of `packages` sits in `root`'s program — a function of the
/// world graph alone, so one world links to one executable however its
/// packages were installed: the stdlib packages first, in the order given
/// (the stdlib's user-independent prefix of every index space), then `root`
/// and every package it reaches, breadth-first, a package's edges
/// in name order. A package the walk does not reach (one behind a dependency
/// missing from `packages`) follows in the order given.
/// The rule is [`baml_base::package_order::placement_order`].
pub fn program_order(
    db: &dyn crate::Db,
    root: SourceRoot,
    packages: &[SourceRoot],
) -> Vec<SourceRoot> {
    let position = |target: SourceRoot| packages.iter().position(|&package| package == target);
    let edges: Vec<Vec<usize>> = packages
        .iter()
        .map(|&package| {
            let edges = edges_by_name(db, package).into_iter();
            edges.filter_map(position).collect()
        })
        .collect();
    baml_base::package_order::placement_order(
        &edges,
        |index| packages[index].kind(db) == SourceRootKind::Stdlib,
        position(root),
    )
    .into_iter()
    .map(|index| packages[index])
    .collect()
}

/// Whether `function` owns neither a global slot nor a pooled object. A
/// required interface method is signature-only; a `builtin function` /
/// `$await_any` body is never called (its call sites lower to an intrinsic
/// statement / an await-any terminator). Every pass that enumerates
/// functions skips exactly this set — slot assignment, the stdlib splice
/// replay, the reuse gate, rule baking — so their orders agree by
/// construction instead of by four copies of one test.
///
/// The body kind is read from the span-free `function_body` firewall query,
/// not from a lowered body's kind: fully lowering every function just to
/// inspect that one field would double the lowering work.
pub fn owns_no_slot<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    is_required_interface_method(db, function)
        || matches!(
            function_body(db, function).as_ref(),
            FunctionBody::Builtin(kind) if kind.lowers_at_call_site()
        )
}

/// Every function of `root` that owns a slot ([`owns_no_slot`] is false),
/// in slot order: file order, each file's functions in source order. A
/// lambda is not here: it belongs to the function it is written in.
#[salsa::tracked(returns(ref))]
pub fn package_functions(db: &dyn crate::Db, root: SourceRoot) -> Vec<FunctionLoc<'_>> {
    root.files(db)
        .iter()
        .flat_map(|&file| file_functions(db, file).iter().copied())
        .filter(|&function| !owns_no_slot(db, function))
        .collect()
}

/// Whether `root` is served from its serialized compiler interface rather
/// than from source (a runtime mount, or a precompiled stdlib package in a
/// runtime compile). Such a package has no files: its interface is the
/// semantic authority, and its rows are its declarations.
pub fn is_served_from_interface(db: &dyn crate::Db, root: SourceRoot) -> bool {
    root.interface(db).is_some()
}

/// Whether `root` is a compiler-built, image-immutable stdlib package served
/// from its interface. Ordinary runtime mounts remain replaceable and keep
/// the conservative mounted impl-facts shape; these rows are build artifacts
/// from this exact compiler and can be re-hydrated like source-backed facts.
pub fn is_precompiled_stdlib(db: &dyn crate::Db, root: SourceRoot) -> bool {
    root.kind(db) == SourceRootKind::Stdlib && is_served_from_interface(db, root)
}

// ── Package items ────────────────────────────────────────────────────────────

/// All items across all namespaces within a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageItems<'db> {
    /// The package these items belong to — the scope in which they, and any
    /// impls resolving their members, are visible.
    pub root: SourceRoot,
    /// Namespace path -> items within that namespace.
    pub namespaces: IndexMap<Vec<Name>, NamespaceItems<'db>>,
    conflicts: Vec<NameConflict<'db>>,
    shadows: Vec<NamespaceShadow<'db>>,
}

// ── Salsa retention safety ────────────────────────────────────────────────

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for PackageItems<'_> {}

impl<'db> PackageItems<'db> {
    /// The names declared more than once in one namespace, by name.
    pub fn conflicts(&self) -> &[NameConflict<'db>] {
        &self.conflicts
    }

    /// The namespaces that share their name with a root-level declaration,
    /// by name.
    pub fn shadows(&self) -> &[NamespaceShadow<'db>] {
        &self.shadows
    }

    /// Look up a type by explicit namespace and item name.
    ///
    /// `namespace` is the namespace path (e.g. `["llm"]` or `[]` for root).
    /// `item` is the unqualified item name (e.g. `"Response"`).
    pub fn lookup_type(&self, namespace: &[Name], item: &Name) -> Option<Definition<'db>> {
        self.namespaces.get(namespace)?.types.get(item).copied()
    }

    /// Look up a value by explicit namespace and item name.
    pub fn lookup_value(&self, namespace: &[Name], item: &Name) -> Option<Definition<'db>> {
        self.namespaces.get(namespace)?.values.get(item).copied()
    }
}

/// Merges the [`namespace_items`] of every namespace of a package, each of
/// which Salsa caches on its own.
///
/// `namespaces` is in the order the package's files first name them. That
/// order is kept because consumers that key by short name
/// (`baml_compiler2_mir::lower::enum_variants`) take the last of two
/// namespaces that declare one name.
#[salsa::tracked(returns(ref))]
pub fn package_items<'db>(db: &'db dyn crate::Db, root: SourceRoot) -> PackageItems<'db> {
    let namespaces: IndexMap<Vec<Name>, NamespaceItems<'db>> = namespace_files(db, root)
        .iter()
        .map(|(path, _)| {
            let id = NamespaceId::new(db, root, path.clone());
            (path.clone(), namespace_items(db, id).clone())
        })
        .collect();

    let mut conflicts: Vec<NameConflict<'db>> = namespaces
        .values()
        .flat_map(|items| items.conflicts().iter().cloned())
        .collect();
    conflicts.sort_by(|a, b| a.name.cmp(&b.name));

    let mut shadows = Vec::new();
    if let Some(top) = namespaces.get(&[][..]) {
        let folders: BTreeSet<&Name> = namespaces.keys().filter_map(|path| path.first()).collect();
        shadows.extend(folders.into_iter().filter_map(|name| {
            let shadowed_def = *top.types.get(name).or_else(|| top.values.get(name))?;
            Some(NamespaceShadow {
                ns_name: name.clone(),
                shadowed_def,
            })
        }));
    }

    PackageItems {
        root,
        namespaces,
        conflicts,
        shadows,
    }
}

#[cfg(test)]
mod tests {
    use baml_base::{Dependency, Name, SourceRoot, SourceRootKind, SourceRootTable};
    use baml_type::normalize::{PackageOrder, Relation};
    use salsa::Setter;

    use super::{
        PathHead, Unrelated, dependency_named, edge_spelling, package_dependency_closure,
        path_head, written_package_order,
    };
    use crate::Db;

    #[salsa::db]
    struct TestDb {
        storage: salsa::Storage<TestDb>,
        roots: Option<SourceRootTable>,
    }

    impl Default for TestDb {
        fn default() -> Self {
            let mut db = Self {
                storage: salsa::Storage::default(),
                roots: None,
            };
            db.roots = Some(SourceRootTable::new(&db, Vec::new()));
            db
        }
    }

    impl TestDb {
        fn add_root(
            &mut self,
            self_name: Option<&str>,
            kind: SourceRootKind,
            dependencies: Vec<Dependency>,
        ) -> SourceRoot {
            let root = SourceRoot::new(
                self,
                kind,
                self_name.map(Name::new),
                Vec::new(),
                None,
                dependencies,
            );
            let table = self.roots.expect("table present from construction");
            let mut roots = table.roots(self).clone();
            roots.push(root);
            table.set_roots(self).to(roots);
            root
        }
    }

    #[salsa::db]
    impl salsa::Database for TestDb {}

    #[salsa::db]
    impl Db for TestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("table present from construction")
        }
    }

    /// `app` over `left` and `right`, which share `leaf`, and `zed`, which
    /// shares nothing; every package over the language's `baml`. The roots
    /// are created in the order given, which is the only thing a session
    /// adds. Answers each root by its name.
    fn diamond(creation: [&str; 6]) -> (TestDb, impl Fn(&str) -> SourceRoot) {
        let mut db = TestDb::default();
        let mut roots: Vec<(&str, SourceRoot)> = Vec::new();
        for name in creation {
            let kind = match name {
                "baml" => SourceRootKind::Stdlib,
                "app" => SourceRootKind::Workspace,
                _ => SourceRootKind::Dependency,
            };
            roots.push((name, db.add_root(Some(name), kind, Vec::new())));
        }
        let root = move |name: &str| {
            roots
                .iter()
                .find(|(root, _)| *root == name)
                .unwrap_or_else(|| panic!("no root {name}"))
                .1
        };
        // Edges are declared in an order of their own, last name first.
        for (from, edges) in [
            ("app", vec!["zed", "right", "left", "baml"]),
            ("left", vec!["leaf", "baml"]),
            ("right", vec!["leaf", "baml"]),
            ("zed", vec!["baml"]),
            ("leaf", vec!["baml"]),
        ] {
            let edges = edges
                .into_iter()
                .map(|edge| Dependency {
                    name: Name::new(edge),
                    root: root(edge),
                })
                .collect();
            root(from).set_dependencies(&mut db).to(edges);
        }
        (db, root)
    }

    #[test]
    fn a_package_s_written_order_follows_its_graph_and_not_the_session() {
        const NAMES: [&str; 6] = ["baml", "leaf", "left", "right", "zed", "app"];
        let line = |creation: [&str; 6]| -> Vec<&'static str> {
            let (db, root) = diamond(creation);
            let order = written_package_order(&db, root("app"));
            let mut line = NAMES.to_vec();
            line.sort_by(|a, b| order.relation(&root(a), &root(b)).ordering());
            line
        };
        // The language first, a dependency before its dependent, and `zed`
        // before `leaf` because its route from `app` is shorter.
        let expected = ["baml", "zed", "leaf", "left", "right", "app"];
        assert_eq!(
            line(["baml", "leaf", "left", "right", "zed", "app"]),
            expected
        );
        assert_eq!(
            line(["app", "zed", "right", "left", "leaf", "baml"]),
            expected
        );
        assert_eq!(
            line(["right", "app", "leaf", "baml", "zed", "left"]),
            expected
        );
    }

    #[test]
    fn a_written_order_says_which_pairs_every_program_orders() {
        use std::cmp::Ordering::{Greater, Less};
        let (mut db, root) = diamond(["app", "zed", "right", "left", "leaf", "baml"]);
        let stranger = db.add_root(None, SourceRootKind::Dependency, Vec::new());
        let order = written_package_order(&db, root("app"));
        let relation = |a: &str, b: &str| order.relation(&root(a), &root(b));

        // The language's packages, and a package and what it depends on.
        assert_eq!(relation("baml", "leaf"), Relation::Known(Less));
        assert_eq!(relation("app", "baml"), Relation::Known(Greater));
        assert_eq!(relation("leaf", "left"), Relation::Known(Less));
        assert_eq!(relation("app", "leaf"), Relation::Known(Greater));
        // Siblings: an order, and one no program is held to.
        assert_eq!(
            relation("left", "right"),
            Relation::Arbitrary(Less, Unrelated)
        );
        assert_eq!(
            relation("leaf", "zed"),
            Relation::Arbitrary(Greater, Unrelated)
        );
        // A package `app` cannot see comes after every one it can.
        assert_eq!(
            order.relation(&root("app"), &stranger),
            Relation::Arbitrary(Less, Unrelated)
        );
    }

    #[test]
    fn edges_resolve_by_name_and_close_transitively() {
        let mut db = TestDb::default();
        let leaf = db.add_root(Some("leaf"), SourceRootKind::Dependency, Vec::new());
        let mid = db.add_root(
            Some("mid"),
            SourceRootKind::Dependency,
            vec![Dependency {
                name: Name::new("leaf"),
                root: leaf,
            }],
        );
        // The same root reached under a different spelling: names are on
        // edges, so the consumer's alias resolves to the one root.
        let app = db.add_root(
            None,
            SourceRootKind::Workspace,
            vec![
                Dependency {
                    name: Name::new("middle"),
                    root: mid,
                },
                Dependency {
                    name: Name::new("l"),
                    root: leaf,
                },
            ],
        );

        assert_eq!(dependency_named(&db, app, &Name::new("middle")), Some(mid));
        assert_eq!(dependency_named(&db, app, &Name::new("l")), Some(leaf));
        assert_eq!(dependency_named(&db, app, &Name::new("mid")), None);
        assert_eq!(dependency_named(&db, app, &Name::new("leaf")), None);
        assert_eq!(package_dependency_closure(&db, app), &[mid, leaf]);
        assert_eq!(package_dependency_closure(&db, leaf), &[]);
    }

    /// Two equally short edge paths reach `l` from an app that depends on
    /// `b` and `c`, both of which depend on `l`. The spelling is the one
    /// whose edge names come first, whichever order the app lists its edges
    /// in, so two databases that list them differently agree.
    #[test]
    fn a_tie_between_equally_short_edge_paths_is_broken_by_edge_name() {
        let mut db = TestDb::default();
        let leaf = db.add_root(Some("l"), SourceRootKind::Dependency, Vec::new());
        let on_leaf = || {
            vec![Dependency {
                name: Name::new("l"),
                root: leaf,
            }]
        };
        let b = db.add_root(Some("b"), SourceRootKind::Dependency, on_leaf());
        let c = db.add_root(Some("c"), SourceRootKind::Dependency, on_leaf());
        let edge = |name: &str, root| Dependency {
            name: Name::new(name),
            root,
        };
        let c_first = db.add_root(
            None,
            SourceRootKind::Workspace,
            vec![edge("c", c), edge("b", b)],
        );
        let b_first = db.add_root(
            None,
            SourceRootKind::Workspace,
            vec![edge("b", b), edge("c", c)],
        );
        let spelled = |owner| {
            edge_spelling(&db, owner, leaf)
                .0
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(spelled(c_first), ["b", "l"]);
        assert_eq!(spelled(b_first), ["b", "l"]);
    }

    #[test]
    fn a_path_head_is_root_an_edge_or_a_plain_name() {
        let mut db = TestDb::default();
        let lib = db.add_root(Some("lib"), SourceRootKind::Dependency, Vec::new());
        let app = db.add_root(
            None,
            SourceRootKind::Workspace,
            vec![Dependency {
                name: Name::new("util"),
                root: lib,
            }],
        );
        let path = |segments: &[&str]| segments.iter().copied().map(Name::new).collect::<Vec<_>>();

        // `root` is the package itself; an edge name is the package it reaches.
        assert_eq!(
            path_head(&db, app, &[], &path(&["root", "Foo"])),
            PathHead::Package(app)
        );
        assert_eq!(
            path_head(&db, app, &[], &path(&["util", "Foo"])),
            PathHead::Package(lib)
        );
        // A name no edge carries - the dependency's OWN name included - is a
        // plain name of the scope: `Cart.empty` starts at the item `Cart`.
        // A package's own declared name is not an edge either: `lib` spells
        // itself as `root` only, and `lib.Foo` written inside it is the item
        // `lib` of its scope followed by a member.
        assert_eq!(
            path_head(&db, lib, &[], &path(&["lib", "Foo"])),
            PathHead::Plain
        );
        assert_eq!(
            path_head(&db, lib, &[], &path(&["root", "Foo"])),
            PathHead::Package(lib)
        );
        assert_eq!(
            path_head(&db, app, &[], &path(&["lib", "Foo"])),
            PathHead::Plain
        );
        assert_eq!(
            path_head(&db, app, &[], &path(&["Cart", "empty"])),
            PathHead::Plain
        );
        // A package segment qualifies what follows it; alone, a name is the
        // item of that name, whatever packages are called.
        assert_eq!(path_head(&db, app, &[], &path(&["util"])), PathHead::Plain);
        assert_eq!(path_head(&db, app, &[], &path(&["root"])), PathHead::Plain);
    }
}

// ── Dependency tables ────────────────────────────────────────────────────────

/// The shortest edge path from `owner` to `target`, as `(parent, edge name,
/// child)` hops in order — breadth-first over the edge tables, so the located
/// root is always the nearest one. Among equally short paths it is the one
/// whose edge names come first in name order: each package's edges are
/// followed sorted by name, so the answer depends on the edges' names and
/// targets alone, never on the order a database lists them in. `None` when
/// no edge path from `owner` reaches `target`.
pub fn edge_path(
    db: &dyn crate::Db,
    owner: SourceRoot,
    target: SourceRoot,
) -> Option<Vec<(SourceRoot, Name, SourceRoot)>> {
    // Every package found so far, in order, with the edge that found it.
    let mut found: IndexMap<SourceRoot, Option<(SourceRoot, &Name)>, FxBuildHasher> =
        IndexMap::from_iter([(owner, None)]);
    let mut next = 0;
    while !found.contains_key(&target) {
        let (&parent, _) = found.get_index(next)?;
        next += 1;
        let mut edges: Vec<&(Name, SourceRoot)> = edge_table(db, parent).iter().collect();
        edges.sort_by_key(|(edge, _)| edge);
        for (edge, child) in edges {
            found.entry(*child).or_insert(Some((parent, edge)));
        }
    }
    let mut hops = Vec::new();
    let mut child = target;
    while let Some((parent, edge)) = found[&child] {
        hops.push((parent, edge.clone(), child));
        child = parent;
    }
    hops.reverse();
    Some(hops)
}

/// `target` as `owner` locates it: the edge names of the shortest edge path
/// ([`edge_path`]), empty for `owner` itself. A function of the two packages'
/// edge tables alone, so every artifact of `owner` spells `target` the same
/// way.
///
/// # Panics
///
/// When no edge path from `owner` reaches `target` — the same internal
/// invariant as [`DependencyTable::slot`].
pub fn edge_spelling(db: &dyn crate::Db, owner: SourceRoot, target: SourceRoot) -> EdgePath {
    EdgePath(
        edge_path(db, owner, target)
            .unwrap_or_else(|| {
                unreachable!(
                    "package `{}` names package `{}`, which no edge path from it reaches",
                    package_label(db, owner),
                    package_label(db, target)
                )
            })
            .into_iter()
            .map(|(_, edge, _)| edge)
            .collect(),
    )
}

/// A compile-time head as `owner` locates it: its declaring package by edge
/// path ([`edge_spelling`]). The spelling of a head in anything several
/// artifacts of `owner` must agree on, or that outlives the compile — an
/// identity component, a cached seed.
///
/// # Panics
///
/// When no edge path from `owner` reaches the head's package (see
/// [`edge_spelling`]).
pub fn located_head(db: &dyn crate::Db, owner: SourceRoot, decl: &DeclName) -> PathName {
    decl.map_key(|declaring| edge_spelling(db, owner, *declaring))
}

/// An artifact's dependency table under construction: one slot per package
/// root the artifact's owner names. [`Self::locators`] turns it into what the
/// artifact carries, where a language package is named by identity and any
/// other by the edges that lead to it.
#[derive(Debug, Clone)]
pub struct DependencyTable {
    owner: SourceRoot,
    /// Slot `k + 1`: the root it binds.
    entries: RootSet,
}

impl DependencyTable {
    pub fn new(owner: SourceRoot) -> Self {
        Self {
            owner,
            entries: RootSet::default(),
        }
    }

    /// The package bound to `slot` (`DepSlot::SELF` is the table's owner).
    pub fn root_of(&self, slot: DepSlot) -> SourceRoot {
        match slot.dependency_index() {
            None => self.owner,
            Some(idx) => self.entries[idx],
        }
    }

    /// Number of external dependency slots (excluding [`DepSlot::SELF`]).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no external dependency slots have been interned.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove every dependency slot at index `>= base` and return their roots
    /// in slot order.
    pub fn drain_roots_from(&mut self, base: usize) -> Vec<SourceRoot> {
        self.entries.drain(base..).collect()
    }

    /// The slot `root` is (or becomes) bound to.
    ///
    /// How the package is reached is not decided here: [`Self::locators`]
    /// reads every route once the table is whole.
    ///
    /// # Panics
    ///
    /// In debug builds, if `root` is neither a language package nor reachable
    /// from `owner` via edge tables.
    pub fn slot(&mut self, db: &dyn crate::Db, root: SourceRoot) -> DepSlot {
        if root == self.owner {
            return DepSlot::SELF;
        }
        let (index, new) = self.entries.insert_full(root);
        debug_assert!(
            !new || lang_roots(db).package_of(root).is_some()
                || edge_path(db, self.owner, root).is_some(),
            "package `{}` names package `{}`, which no edge path from it reaches",
            package_label(db, self.owner),
            package_label(db, root)
        );
        DepSlot::of_dependency_index(index)
    }

    /// The roots bound to slots `1..`, in slot order.
    pub fn roots(&self) -> impl Iterator<Item = SourceRoot> + '_ {
        self.entries.iter().copied()
    }

    /// The table as an artifact carries it.
    ///
    /// A language package is [`Locator::Prelude`](baml_type::wire::Locator::Prelude), by identity. Any other is
    /// [`Locator::Package`](baml_type::wire::Locator::Package): `digest(root)`, the interface payload the owner
    /// compiled against, and the edges it was followed out by. Every slot,
    /// the owner's included, holds the edges through which a package of the
    /// table reached the owner, and the entries are in no particular order:
    /// the artifact's deterministic form arranges them.
    ///
    /// Such an edge is an edge of the owner's to a package of the table, or
    /// one that `passed_on` reports for a package: an edge from that
    /// package's own table, which it holds because it passes a declaration
    /// of the target on. `passed_on` is asked about each package in the table
    /// and about each package an edge found so far leads to. A package an
    /// edge to a package of the table starts at joins the table after the
    /// slots already given out, so the result can be longer than
    /// [`Self::len`]. An edge that a package
    /// uses only inside itself is never read here.
    pub fn locators(
        &self,
        db: &dyn crate::Db,
        mut digest: impl FnMut(SourceRoot) -> Digest,
        mut passed_on: impl FnMut(SourceRoot) -> Vec<PassedOn>,
    ) -> Dependencies {
        let lang = lang_roots(db);
        let ordinary = |root: SourceRoot| root != self.owner && lang.package_of(root).is_none();
        let mut edges: Vec<PassedOn> = edge_table(db, self.owner)
            .iter()
            .filter(|(_, to)| ordinary(*to))
            .map(|(edge, to)| PassedOn {
                from: self.owner,
                edge: edge.clone(),
                to: *to,
            })
            .collect();

        // Read the table of every package an edge leads to, then grow this
        // one until it holds every package an edge to one of its packages
        // starts at. A package nothing here names can still stand between
        // the owner and one it does name, so the reading follows the edges
        // forward and the growing follows them back. Both follow the owner's
        // edges and the tables read, never a session's ids.
        let to_ask = self.roots().chain(edges.iter().map(|edge| edge.to));
        reach(to_ask.filter(|root| ordinary(*root)).collect(), |root| {
            let passed = passed_on(root);
            let ends = passed.iter().flat_map(|edge| [edge.from, edge.to]);
            let next: Vec<SourceRoot> = ends.filter(|root| ordinary(*root)).collect();
            edges.extend(passed);
            next
        });

        // Every package the owner can name reached it by an edge of its own or
        // through a table. Should one not have, fall back on its shortest edge
        // path. With no path at all the entry stays unreached, and a table it
        // is unreached in does not bind.
        for root in self.roots().filter(|root| ordinary(*root)) {
            if edges.iter().any(|edge| edge.to == root) {
                continue;
            }
            debug_assert!(
                false,
                "package `{}` reached `{}` by no recorded edge",
                package_label(db, self.owner),
                package_label(db, root)
            );
            let hops = edge_path(db, self.owner, root).unwrap_or_default();
            edges.extend(
                hops.into_iter()
                    .map(|(from, edge, to)| PassedOn { from, edge, to }),
            );
        }
        let slots = reach(self.entries.clone(), |root| {
            let owner = self.owner;
            (edges.iter())
                .filter(move |edge| edge.to == root && edge.from != owner)
                .map(|edge| edge.from)
        });

        let mut table = Dependencies::default();
        for root in &slots {
            match lang.package_of(*root) {
                Some(language) => table.add_language(language),
                None => table.add_package(digest(*root)),
            };
        }
        let slot_of = |root: SourceRoot| {
            if root == self.owner {
                return Some(DepSlot::SELF);
            }
            slots.get_index_of(&root).map(DepSlot::of_dependency_index)
        };
        for edge in edges {
            if let (Some(from), Some(to)) = (slot_of(edge.from), slot_of(edge.to)) {
                table.link(from, edge.edge, to);
            }
        }
        table
    }
}

/// An edge a dependency passes on to its dependents because it leads to a
/// package whose declaration the dependency passes on: edge `edge` of
/// package `from` leads to package `to`. Read from the dependency's own
/// table, so `from` is the dependency or a package its table holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedOn {
    pub from: SourceRoot,
    pub edge: Name,
    pub to: SourceRoot,
}
