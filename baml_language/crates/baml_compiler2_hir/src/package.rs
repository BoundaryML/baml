use std::collections::{HashMap, HashSet, VecDeque};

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

use crate::{
    body::{FunctionBody, function_body},
    contributions::Definition,
    item_data::{file_functions, is_required_interface_method},
    loc::FunctionLoc,
    namespace::{NameConflict, NamespaceId, NamespaceItems, namespace_items},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceShadow<'db> {
    pub ns_name: Name,
    pub shadowed_def: Definition<'db>,
}

impl<'db> NamespaceShadow<'db> {
    pub fn to_diagnostic(&self, db: &'db dyn crate::Db) -> Diagnostic {
        let def = self.shadowed_def;
        let file = def.file(db);
        let file_id = file.file_id(db);

        let contribs = crate::file_symbol_contributions(db, file);
        let name_span = contribs
            .types
            .iter()
            .chain(contribs.values.iter())
            .find(|(_, c)| c.definition == def)
            .map(|(_, c)| c.name_span);

        let kind = def.kind_name();
        let message = format!(
            "`{}` is both a root-level {kind} and the namespace `{}/`",
            self.ns_name, self.ns_name
        );

        let mut diag = Diagnostic::error(DiagnosticId::NamespaceNameCollision, message);

        if let Some(range) = name_span {
            diag = diag.with_primary(
                Span { file_id, range },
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

#[salsa::tracked(returns(ref))]
pub fn workspace_roots(db: &dyn crate::Db) -> Vec<SourceRoot> {
    db.source_roots()
        .roots(db)
        .iter()
        .copied()
        .filter(|root| root.kind(db) == SourceRootKind::Workspace)
        .collect()
}

#[salsa::tracked(returns(ref))]
pub fn visible_packages(db: &dyn crate::Db, viewer: SourceRoot) -> Vec<SourceRoot> {
    std::iter::once(viewer)
        .chain(package_dependency_closure(db, viewer).iter().copied())
        .collect()
}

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

#[salsa::tracked(returns(ref))]
pub fn world_files(db: &dyn crate::Db, root: SourceRoot) -> Vec<SourceFile> {
    world_roots(db, root)
        .iter()
        .flat_map(|root| root.files(db).iter().copied())
        .collect()
}

pub fn dependency_named(db: &dyn crate::Db, root: SourceRoot, name: &Name) -> Option<SourceRoot> {
    root.dependencies(db)
        .iter()
        .find(|dependency| dependency.name == *name)
        .map(|dependency| dependency.root)
}

#[salsa::tracked(returns(ref))]
pub fn edge_table(db: &dyn crate::Db, root: SourceRoot) -> Vec<(Name, SourceRoot)> {
    let mut edges: Vec<(Name, SourceRoot)> = root
        .dependencies(db)
        .iter()
        .map(|dependency| (dependency.name.clone(), dependency.root))
        .collect();
    let lang = lang_roots(db);
    for package in baml_base::LangPackage::ALL {
        let Some(lang_root) = lang.get(package) else {
            continue;
        };
        let name = Name::new(package.manifest_name());
        if lang_root != root && !edges.iter().any(|(edge, _)| *edge == name) {
            edges.push((name, lang_root));
        }
    }
    edges
}

pub use baml_parser::names::ROOT_SEGMENT;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathHead {
    Package(SourceRoot),
    Lang(SourceRoot),
    Plain,
}

pub fn path_package(db: &dyn crate::Db, own: SourceRoot, first: &Name) -> Option<SourceRoot> {
    if first.as_str() == ROOT_SEGMENT {
        return Some(own);
    }
    dependency_named(db, own, first).or_else(|| {
        (own.kind(db) == SourceRootKind::Stdlib)
            .then(|| {
                edge_table(db, own)
                    .iter()
                    .find(|(edge, _)| edge == first)
                    .map(|(_, target)| *target)
            })
            .flatten()
    })
}

pub fn path_head(
    db: &dyn crate::Db,
    own: SourceRoot,
    namespace: &[Name],
    segments: &[Name],
) -> PathHead {
    match segments {
        [first, _, ..] if first.as_str() == ROOT_SEGMENT => PathHead::Package(own),
        [first, _, ..] => {
            if crate::namespace::namespace_declares(db, own, namespace, first) {
                return PathHead::Plain;
            }
            path_package(db, own, first).map_or(PathHead::Plain, PathHead::Package)
        }
        [] | [_] => PathHead::Plain,
    }
}

pub fn compiler_path_head(db: &dyn crate::Db, segments: &[Name]) -> PathHead {
    match segments {
        [first, _, ..] => match baml_base::LangPackage::from_manifest_name(first.as_str()) {
            Some(package) => lang_roots(db)
                .get(package)
                .map_or(PathHead::Plain, PathHead::Lang),
            None => PathHead::Plain,
        },
        [_] => PathHead::Plain,
        [] => unreachable!("a compiler-written path names an item"),
    }
}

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

pub fn lang_roots(db: &dyn crate::Db) -> LangRoots {
    db.lang_roots_input()
        .map(|input| input.roots(db))
        .unwrap_or_default()
}

#[salsa::tracked(returns(ref))]
pub fn package_dependency_closure(db: &dyn crate::Db, root: SourceRoot) -> Vec<SourceRoot> {
    let mut seen: std::collections::HashSet<SourceRoot> = std::collections::HashSet::new();
    let mut order: Vec<SourceRoot> = Vec::new();
    let mut queue: std::collections::VecDeque<SourceRoot> = root
        .dependencies(db)
        .iter()
        .map(|dependency| dependency.root)
        .collect();
    while let Some(dep) = queue.pop_front() {
        if dep == root || !seen.insert(dep) {
            continue;
        }
        order.push(dep);
        queue.extend(
            dep.dependencies(db)
                .iter()
                .map(|dependency| dependency.root),
        );
    }
    order
}

pub fn package_label(db: &dyn crate::Db, root: SourceRoot) -> String {
    root.self_name(db)
        .map_or_else(|| format!("{root:?}"), |name| name.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenPackageOrder {
    rank: rustc_hash::FxHashMap<SourceRoot, usize>,
    reaches: Vec<rustc_hash::FxHashSet<usize>>,
    language: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unrelated;

impl PackageOrder<SourceRoot> for WrittenPackageOrder {
    type Arbitrary = Unrelated;

    fn relation(&self, a: &SourceRoot, b: &SourceRoot) -> Relation<Unrelated> {
        use std::cmp::Ordering;
        if a == b {
            return Relation::Known(Ordering::Equal);
        }
        match (self.rank.get(a), self.rank.get(b)) {
            (Some(&a), Some(&b)) => {
                let ordering = a.cmp(&b);
                if a < self.language
                    || b < self.language
                    || self.reaches[a].contains(&b)
                    || self.reaches[b].contains(&a)
                {
                    Relation::Known(ordering)
                } else {
                    Relation::Arbitrary(ordering, Unrelated)
                }
            }
            (Some(_), None) => Relation::Arbitrary(Ordering::Less, Unrelated),
            (None, Some(_)) => Relation::Arbitrary(Ordering::Greater, Unrelated),
            (None, None) => Relation::Arbitrary(a.cmp(b), Unrelated),
        }
    }
}

#[salsa::tracked(returns(ref))]
pub fn written_package_order(db: &dyn crate::Db, owner: SourceRoot) -> WrittenPackageOrder {
    let is_language = |root: SourceRoot| root.kind(db) == SourceRootKind::Stdlib;
    let edges = |root: SourceRoot| -> Vec<SourceRoot> {
        let mut edges: Vec<&Dependency> = root
            .dependencies(db)
            .iter()
            .filter(|edge| !is_language(edge.root))
            .collect();
        edges.sort_by(|a, b| a.name.cmp(&b.name));
        edges.into_iter().map(|edge| edge.root).collect()
    };

    let mut by_route: Vec<SourceRoot> = if is_language(owner) {
        Vec::new()
    } else {
        vec![owner]
    };
    let mut next = 0;
    while let Some(&package) = by_route.get(next) {
        next += 1;
        for target in edges(package) {
            if !by_route.contains(&target) {
                by_route.push(target);
            }
        }
    }

    let language: Vec<SourceRoot> = db
        .source_roots()
        .roots(db)
        .iter()
        .copied()
        .filter(|&root| is_language(root))
        .collect();

    let mut placed: Vec<SourceRoot> = Vec::with_capacity(by_route.len());
    let mut waiting = by_route.clone();
    while !waiting.is_empty() {
        let ready = waiting
            .iter()
            .position(|&package| {
                edges(package)
                    .iter()
                    .all(|target| placed.contains(target) || !waiting.contains(target))
            })
            .unwrap_or(0);
        placed.push(waiting.remove(ready));
    }

    let line: Vec<SourceRoot> = language.iter().copied().chain(placed).collect();
    let rank: rustc_hash::FxHashMap<SourceRoot, usize> = line
        .iter()
        .enumerate()
        .map(|(rank, &package)| (package, rank))
        .collect();
    let mut reaches: Vec<rustc_hash::FxHashSet<usize>> =
        vec![rustc_hash::FxHashSet::default(); line.len()];
    for (index, &package) in line.iter().enumerate().skip(language.len()) {
        let mut reached = rustc_hash::FxHashSet::default();
        for target in edges(package) {
            if let Some(&target) = rank.get(&target) {
                reached.insert(target);
                reached.extend(reaches[target].iter().copied());
            }
        }
        reaches[index] = reached;
    }
    WrittenPackageOrder {
        rank,
        reaches,
        language: language.len(),
    }
}

pub fn program_order(
    db: &dyn crate::Db,
    root: SourceRoot,
    packages: &[SourceRoot],
) -> Vec<SourceRoot> {
    let position = |target: SourceRoot| packages.iter().position(|&package| package == target);
    let edges: Vec<Vec<usize>> = packages
        .iter()
        .map(|&package| {
            let mut edges: Vec<&(Name, SourceRoot)> = edge_table(db, package)
                .iter()
                .filter(|(_, target)| target.kind(db) != SourceRootKind::Stdlib)
                .collect();
            edges.sort_by(|(left, _), (right, _)| left.cmp(right));
            edges
                .into_iter()
                .filter_map(|&(_, target)| position(target))
                .collect()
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

pub fn owns_no_slot<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    is_required_interface_method(db, function)
        || matches!(
            function_body(db, function).as_ref(),
            FunctionBody::Builtin(kind) if kind.lowers_at_call_site()
        )
}

#[salsa::tracked(returns(ref))]
pub fn package_functions(db: &dyn crate::Db, root: SourceRoot) -> Vec<FunctionLoc<'_>> {
    root.files(db)
        .iter()
        .flat_map(|&file| file_functions(db, file).iter().copied())
        .filter(|&function| !owns_no_slot(db, function))
        .collect()
}

pub fn is_served_from_interface(db: &dyn crate::Db, root: SourceRoot) -> bool {
    root.interface(db).is_some()
}

pub fn is_precompiled_stdlib(db: &dyn crate::Db, root: SourceRoot) -> bool {
    root.kind(db) == SourceRootKind::Stdlib && root.interface(db).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageItemsExtra<'db> {
    pub conflicts: Vec<NameConflict<'db>>,
    pub shadows: Vec<NamespaceShadow<'db>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageItems<'db> {
    pub root: SourceRoot,
    pub namespaces: IndexMap<Vec<Name>, NamespaceItems<'db>>,
    pub extra: Option<Box<PackageItemsExtra<'db>>>,
}

impl<'db> PackageItems<'db> {
    pub fn conflicts(&self) -> &[NameConflict<'db>] {
        self.extra
            .as_ref()
            .map(|e| e.conflicts.as_slice())
            .unwrap_or(&[])
    }

    pub fn shadows(&self) -> &[NamespaceShadow<'db>] {
        self.extra
            .as_ref()
            .map(|e| e.shadows.as_slice())
            .unwrap_or(&[])
    }
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for PackageItems<'_> {}

impl<'db> PackageItems<'db> {
    pub fn lookup_type(&self, namespace: &[Name], item: &Name) -> Option<Definition<'db>> {
        self.namespaces.get(namespace)?.types.get(item).copied()
    }

    pub fn lookup_value(&self, namespace: &[Name], item: &Name) -> Option<Definition<'db>> {
        self.namespaces.get(namespace)?.values.get(item).copied()
    }
}

#[salsa::tracked(returns(ref))]
pub fn package_items<'db>(db: &'db dyn crate::Db, root: SourceRoot) -> PackageItems<'db> {
    let mut ns_paths: indexmap::IndexSet<Vec<Name>> = indexmap::IndexSet::new();
    for file in root.files(db) {
        let pkg_info = crate::file_package::file_package(db, *file);
        debug_assert_eq!(pkg_info.root, root);
        ns_paths.insert(pkg_info.namespace_path);
    }

    let mut namespaces: IndexMap<Vec<Name>, NamespaceItems<'db>> = IndexMap::new();
    let mut all_conflicts: Vec<NameConflict<'db>> = Vec::new();
    for ns_path in ns_paths {
        let ns_id = NamespaceId::new(db, root, ns_path.clone());
        let items = namespace_items(db, ns_id);
        all_conflicts.extend(items.conflicts().iter().cloned());
        namespaces.insert(ns_path, items.clone());
    }

    let mut shadows: Vec<NamespaceShadow<'db>> = Vec::new();
    if let Some(root_ns) = namespaces.get(&vec![] as &Vec<Name>) {
        let top_level: indexmap::IndexSet<&Name> =
            namespaces.keys().filter_map(|path| path.first()).collect();
        for name in top_level {
            if let Some(def) = root_ns.types.get(name).or_else(|| root_ns.values.get(name)) {
                shadows.push(NamespaceShadow {
                    ns_name: name.clone(),
                    shadowed_def: *def,
                });
            }
        }
    }
    shadows.sort_by(|a, b| a.ns_name.cmp(&b.ns_name));

    all_conflicts.sort_by(|a, b| a.name.cmp(&b.name));

    let extra = if all_conflicts.is_empty() && shadows.is_empty() {
        None
    } else {
        Some(Box::new(PackageItemsExtra {
            conflicts: all_conflicts,
            shadows,
        }))
    };

    PackageItems {
        root,
        namespaces,
        extra,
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

        assert_eq!(relation("baml", "leaf"), Relation::Known(Less));
        assert_eq!(relation("app", "baml"), Relation::Known(Greater));
        assert_eq!(relation("leaf", "left"), Relation::Known(Less));
        assert_eq!(relation("app", "leaf"), Relation::Known(Greater));
        assert_eq!(
            relation("left", "right"),
            Relation::Arbitrary(Less, Unrelated)
        );
        assert_eq!(
            relation("leaf", "zed"),
            Relation::Arbitrary(Greater, Unrelated)
        );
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

        assert_eq!(
            path_head(&db, app, &[], &path(&["root", "Foo"])),
            PathHead::Package(app)
        );
        assert_eq!(
            path_head(&db, app, &[], &path(&["util", "Foo"])),
            PathHead::Package(lib)
        );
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
        assert_eq!(path_head(&db, app, &[], &path(&["util"])), PathHead::Plain);
        assert_eq!(path_head(&db, app, &[], &path(&["root"])), PathHead::Plain);
    }
}

pub fn edge_path(
    db: &dyn crate::Db,
    owner: SourceRoot,
    target: SourceRoot,
) -> Option<Vec<(SourceRoot, Name, SourceRoot)>> {
    let mut parents: HashMap<SourceRoot, (SourceRoot, Name)> = HashMap::new();
    let mut queue = VecDeque::from([owner]);
    while let Some(current) = queue.pop_front() {
        if current == target {
            break;
        }
        let mut edges: Vec<&(Name, SourceRoot)> = edge_table(db, current).iter().collect();
        edges.sort_by(|(left, _), (right, _)| left.as_str().cmp(right.as_str()));
        for (edge, root) in edges {
            let root = *root;
            if root == owner || parents.contains_key(&root) {
                continue;
            }
            parents.insert(root, (current, edge.clone()));
            queue.push_back(root);
        }
    }
    let mut hops = Vec::new();
    let mut child = target;
    while let Some((parent, edge)) = parents.get(&child) {
        hops.push((*parent, edge.clone(), child));
        child = *parent;
    }
    if child != owner {
        return None;
    }
    hops.reverse();
    Some(hops)
}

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

pub fn edge_target(db: &dyn crate::Db, owner: SourceRoot, path: &EdgePath) -> Option<SourceRoot> {
    path.0.iter().try_fold(owner, |current, edge| {
        edge_table(db, current)
            .iter()
            .find_map(|(name, root)| (name == edge).then_some(*root))
    })
}

pub fn located_head(db: &dyn crate::Db, owner: SourceRoot, decl: &DeclName) -> PathName {
    decl.map_key(|declaring| edge_spelling(db, owner, *declaring))
}

pub fn resolve_located(db: &dyn crate::Db, owner: SourceRoot, name: &PathName) -> Option<DeclName> {
    name.try_map_key(|path| edge_target(db, owner, path).ok_or(()))
        .ok()
}

#[derive(Debug, Clone)]
pub struct DependencyTable {
    owner: SourceRoot,
    entries: Vec<SourceRoot>,
}

impl DependencyTable {
    pub fn new(owner: SourceRoot) -> Self {
        Self {
            owner,
            entries: Vec::new(),
        }
    }

    pub fn root_of(&self, slot: DepSlot) -> SourceRoot {
        match slot.dependency_index() {
            None => self.owner,
            Some(idx) => self.entries[idx],
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn drain_roots_from(&mut self, base: usize) -> Vec<SourceRoot> {
        self.entries.drain(base..).collect()
    }

    pub fn slot(&mut self, db: &dyn crate::Db, root: SourceRoot) -> DepSlot {
        if root == self.owner {
            return DepSlot::SELF;
        }
        if let Some(slot) = self.existing(root) {
            return slot;
        }
        debug_assert!(
            lang_roots(db).package_of(root).is_some() || edge_path(db, self.owner, root).is_some(),
            "package `{}` names package `{}`, which no edge path from it reaches",
            package_label(db, self.owner),
            package_label(db, root)
        );
        self.entries.push(root);
        DepSlot::of_dependency_index(self.entries.len() - 1)
    }

    fn existing(&self, root: SourceRoot) -> Option<DepSlot> {
        self.entries
            .iter()
            .position(|bound| *bound == root)
            .map(DepSlot::of_dependency_index)
    }

    pub fn roots(&self) -> impl Iterator<Item = SourceRoot> + '_ {
        self.entries.iter().copied()
    }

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

        let mut to_ask: VecDeque<SourceRoot> = self
            .roots()
            .chain(edges.iter().map(|edge| edge.to))
            .collect();
        let mut asked: HashSet<SourceRoot> = HashSet::new();
        while let Some(root) = to_ask.pop_front() {
            if ordinary(root) && asked.insert(root) {
                let passed = passed_on(root);
                to_ask.extend(passed.iter().flat_map(|edge| [edge.from, edge.to]));
                edges.extend(passed);
            }
        }

        let reached: HashSet<SourceRoot> = edges.iter().map(|edge| edge.to).collect();
        for root in self.roots() {
            if !ordinary(root) || reached.contains(&root) {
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

        let mut starts_at: HashMap<SourceRoot, Vec<SourceRoot>> = HashMap::new();
        for edge in &edges {
            starts_at.entry(edge.to).or_default().push(edge.from);
        }
        let mut slots: IndexSet<SourceRoot> = self.roots().collect();
        let mut next = 0;
        while let Some(&root) = slots.get_index(next) {
            let from = starts_at.get(&root).into_iter().flatten().copied();
            slots.extend(from.filter(|from| *from != self.owner));
            next += 1;
        }

        let mut table = Dependencies::default();
        for root in &slots {
            match lang.package_of(*root) {
                Some(language) => table.add_language(language),
                None => table.add_package(digest(*root)),
            };
        }
        let slot_of = |root: SourceRoot| match slots.get_index_of(&root) {
            _ if root == self.owner => Some(DepSlot::SELF),
            index => index.map(DepSlot::of_dependency_index),
        };
        for edge in edges {
            if let (Some(from), Some(to)) = (slot_of(edge.from), slot_of(edge.to)) {
                table.link(from, edge.edge, to);
            }
        }
        table
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedOn {
    pub from: SourceRoot,
    pub edge: Name,
    pub to: SourceRoot,
}
