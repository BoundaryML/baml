use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use baml_base::{
    Dependency, FileId, InvalidSourcePath, Name, PackageClaim, SourceFile, SourcePath, SourceRoot,
    SourceRootKind, SourceRootTable,
};
use baml_compiler2_hir::{
    inputs::{LangRootsInput, SeededCallableThrows, SeededStdlibInterface, SeededThrowFacts},
    package::package_dependency_closure,
};
use baml_parser::names::{Position, why_refused};
use salsa::Setter;

pub trait LocatedDb: baml_compiler2_hir::Db {
    fn file_location(&self, file: SourceFile) -> &Path;
}

impl LocatedDb for ProjectDatabase {
    fn file_location(&self, file: SourceFile) -> &Path {
        ProjectDatabase::file_location(self, file)
    }
}

type Place = (SourcePath, PathBuf);

pub type EventCallback = Box<dyn Fn(salsa::Event) + Send + Sync + 'static>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRootSpec {
    pub path: PathBuf,
    pub kind: SourceRootKind,
    pub self_name: Option<Name>,
    pub interface: Option<Vec<u8>>,
    pub dependencies: Vec<Dependency>,
    pub claim: PackageClaim,
}

impl SourceRootSpec {
    pub fn new(path: impl Into<PathBuf>, kind: SourceRootKind) -> Self {
        Self {
            path: path.into(),
            kind,
            self_name: None,
            interface: None,
            dependencies: Vec::new(),
            claim: PackageClaim::default(),
        }
    }

    #[must_use]
    pub fn named(mut self, name: Name) -> Self {
        self.self_name = Some(name);
        self
    }

    #[must_use]
    pub fn served_from(mut self, interface: Vec<u8>) -> Self {
        self.interface = Some(interface);
        self
    }

    #[must_use]
    pub fn depending_on(mut self, dependencies: Vec<Dependency>) -> Self {
        self.dependencies = dependencies;
        self
    }

    #[must_use]
    pub fn claiming(mut self, claim: PackageClaim) -> Self {
        self.claim = claim;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceRootError {
    #[error("a source root already exists at this path")]
    PathTaken(SourceRoot),
    #[error("dependency name `{name}` is reserved")]
    ReservedDependencyName { name: Name },
    #[error("dependency `{name}` is declared twice")]
    DuplicateDependencyName { name: Name },
    #[error("dependency `{name}` names a source root that does not exist")]
    UnknownDependencyRoot { name: Name },
    #[error("dependency `{name}` would form a dependency cycle")]
    DependencyCycle { name: Name },
    #[error("invalid package interface: {message}")]
    InvalidInterface { message: String },
}

#[salsa::db]
#[derive(Clone)]
pub struct ProjectDatabase {
    storage: salsa::Storage<ProjectDatabase>,
    next_file_id: Arc<AtomicU32>,
    source_roots: Option<SourceRootTable>,
    seeded_throw_facts: Option<SeededThrowFacts>,

    lang_roots: Option<LangRootsInput>,
    seeded_stdlib_interface: Option<SeededStdlibInterface>,
    seeded_callable_throws: Option<SeededCallableThrows>,
    stdlib_prelude: Arc<[Dependency]>,
    file_map: Arc<HashMap<PathBuf, SourceFile>>,
    file_id_to_path: Arc<HashMap<FileId, PathBuf>>,
    removed_file_tombstones: Arc<HashMap<PathBuf, SourceFile>>,
    root_directories: Arc<HashMap<SourceRoot, PathBuf>>,
    roots_by_path: Arc<BTreeMap<PathBuf, SourceRoot>>,
    removed_root_tombstones: Arc<HashMap<PathBuf, SourceRoot>>,
}

#[salsa::db]
impl salsa::Database for ProjectDatabase {}

#[salsa::db]
impl baml_compiler2_hir::Db for ProjectDatabase {
    fn source_roots(&self) -> SourceRootTable {
        self.table()
    }

    fn seeded_throw_facts(&self) -> Option<SeededThrowFacts> {
        self.seeded_throw_facts
    }

    fn seeded_stdlib_interface(&self) -> Option<SeededStdlibInterface> {
        self.seeded_stdlib_interface
    }

    fn seeded_callable_throws(&self) -> Option<SeededCallableThrows> {
        self.seeded_callable_throws
    }

    fn lang_roots_input(&self) -> Option<LangRootsInput> {
        self.lang_roots
    }
}

#[salsa::db]
impl baml_compiler2_mir::Db for ProjectDatabase {
    fn parallel_mir_db_handle(&self) -> Option<Box<dyn baml_compiler2_mir::Db + Send>> {
        Some(Box::new(self.clone()))
    }
}

#[salsa::db]
impl baml_compiler2_emit::Db for ProjectDatabase {
    fn parallel_db_handle(&self) -> Option<Box<dyn baml_compiler2_emit::Db + Send>> {
        Some(Box::new(self.clone()))
    }
}

fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

pub fn canonicalize_lossy(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let normalized = lexically_normalize(path);
    let mut ancestor = normalized.as_path();
    let mut remainder = Vec::new();
    while let Some(parent) = ancestor.parent() {
        if let Some(name) = ancestor.file_name() {
            remainder.push(name.to_os_string());
        }
        if parent.file_name().is_none() {
            break;
        }
        if let Ok(canonical) = parent.canonicalize() {
            let mut out = canonical;
            for name in remainder.into_iter().rev() {
                out.push(name);
            }
            return out;
        }
        ancestor = parent;
    }
    normalized
}

pub fn locate_under(path: &Path, is_root: impl Fn(&Path) -> bool) -> PathBuf {
    let in_package = |path: &Path| path.ancestors().any(&is_root);
    let normalized = lexically_normalize(path);
    if in_package(&normalized) {
        return normalized;
    }
    let ancestors: Vec<&Path> = normalized.ancestors().skip(1).collect();
    for ancestor in ancestors.into_iter().rev() {
        if let Ok(directory) = ancestor.canonicalize()
            && in_package(&directory)
            && let Ok(rest) = normalized.strip_prefix(ancestor)
        {
            return directory.join(rest);
        }
    }
    let canonical = canonicalize_lossy(path);
    if path.is_absolute() || in_package(&canonical) {
        canonical
    } else {
        normalized
    }
}

fn lexically_normalize(path: &Path) -> PathBuf {
    let needs_normalization = path.components().any(|component| {
        matches!(
            component,
            std::path::Component::CurDir | std::path::Component::ParentDir
        )
    });
    if !needs_normalization {
        return path.to_path_buf();
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::Normal(_) => {
                out.push(component.as_os_str());
            }
        }
    }
    out
}

impl ProjectDatabase {
    pub fn new() -> Self {
        Self::from_storage(salsa::Storage::default())
    }

    pub fn new_with_event_callback(callback: EventCallback) -> Self {
        Self::from_storage(salsa::Storage::new(Some(callback)))
    }

    fn from_storage(storage: salsa::Storage<Self>) -> Self {
        let mut db = Self {
            storage,
            next_file_id: Arc::new(AtomicU32::new(0)),
            source_roots: None,
            seeded_throw_facts: None,
            lang_roots: None,
            seeded_stdlib_interface: None,
            seeded_callable_throws: None,
            stdlib_prelude: Arc::from(Vec::new()),
            file_map: Arc::new(HashMap::new()),
            file_id_to_path: Arc::new(HashMap::new()),
            removed_file_tombstones: Arc::new(HashMap::new()),
            root_directories: Arc::new(HashMap::new()),
            roots_by_path: Arc::new(BTreeMap::new()),
            removed_root_tombstones: Arc::new(HashMap::new()),
        };
        db.source_roots = Some(SourceRootTable::new(&db, Vec::new()));
        db.seeded_throw_facts = Some(SeededThrowFacts::new(&db, HashMap::new()));
        db.seeded_stdlib_interface = Some(SeededStdlibInterface::new(&db, BTreeMap::new()));
        db.seeded_callable_throws = Some(SeededCallableThrows::new(&db, HashMap::new()));
        db
    }

    fn table(&self) -> SourceRootTable {
        self.source_roots
            .unwrap_or_else(|| unreachable!("SourceRootTable is created in ProjectDatabase::new"))
    }

    pub fn ensure_stdlib_sources(&mut self) {
        self.install_stdlib(|package| StdlibProvenance::Source {
            files: baml_builtins2::ALL
                .iter()
                .filter(|builtin| builtin.package == package)
                .map(|builtin| (PathBuf::from(builtin.virtual_path()), builtin.contents))
                .collect(),
        });
    }

    pub fn ensure_precompiled_stdlib(&mut self, interfaces: &BTreeMap<String, Vec<u8>>) {
        self.install_stdlib(|package| StdlibProvenance::Interface {
            bytes: interfaces
                .get(package)
                .unwrap_or_else(|| panic!("precompiled stdlib is missing package `{package}`"))
                .clone(),
        });
    }

    fn install_stdlib(&mut self, provenance: impl Fn(&str) -> StdlibProvenance) {
        let late = self
            .roots_by_path
            .values()
            .find(|root| root.kind(self) != SourceRootKind::Stdlib);
        assert!(
            late.is_none(),
            "the stdlib must be installed before any other source root is added (found {:?} at {})",
            late.map(|root| root.kind(self)),
            late.map_or_else(String::new, |root| self
                .root_directory(*root)
                .display()
                .to_string()),
        );
        let layout = stdlib_layout();
        let mut roots: HashMap<&'static str, SourceRoot> = HashMap::new();
        for package in &layout.packages {
            let path = PathBuf::from(format!("<builtin>/{}", package.name));
            let dependencies: Vec<Dependency> = package
                .dependencies
                .iter()
                .map(|(name, target)| Dependency {
                    name: name.clone(),
                    root: roots[target],
                })
                .collect();
            let root = match self.roots_by_path.get(&path) {
                Some(&root) => {
                    assert_eq!(
                        root.interface(self).is_some(),
                        matches!(provenance(package.name), StdlibProvenance::Interface { .. }),
                        "the stdlib root for `{}` is already installed with the other provenance",
                        package.name
                    );
                    root
                }
                None => {
                    let mut spec = SourceRootSpec::new(path, SourceRootKind::Stdlib)
                        .named(Name::new(package.name))
                        .depending_on(dependencies);
                    if let StdlibProvenance::Interface { bytes } = provenance(package.name) {
                        spec = spec.served_from(bytes);
                    }
                    self.add_source_root(spec).unwrap_or_else(|err| {
                        panic!(
                            "cannot install the stdlib source root for `{}`: {err}",
                            package.name
                        )
                    })
                }
            };
            if let StdlibProvenance::Source { files } = provenance(package.name) {
                self.add_or_update_files_in(
                    root,
                    files
                        .iter()
                        .map(|(path, contents)| (path.as_path(), *contents)),
                )
                .unwrap_or_else(|err| panic!("stdlib package `{}`: {err}", package.name));
            }
            roots.insert(package.name, root);
        }
        let lang = baml_base::LangPackage::ALL
            .into_iter()
            .filter_map(|package| {
                roots
                    .get(package.manifest_name())
                    .map(|&root| (package, root))
            })
            .fold(baml_base::LangRoots::default(), |lang, (package, root)| {
                lang.with(package, root)
            });
        match self.lang_roots {
            Some(input) => {
                input.set_roots(self).to(lang);
            }
            None => self.lang_roots = Some(LangRootsInput::new(self, lang)),
        }
        let prelude: Vec<Dependency> = layout
            .packages
            .iter()
            .filter(|package| package.prelude)
            .map(|package| Dependency {
                name: Name::new(package.name),
                root: roots[package.name],
            })
            .collect();
        self.stdlib_prelude = Arc::from(prelude);

        for package in &layout.packages {
            let root = roots[package.name];
            let Some(bytes) = root.interface(self) else {
                continue;
            };
            let wire =
                Self::decode_interface(SourceRootKind::Stdlib, bytes).unwrap_or_else(|err| {
                    panic!(
                        "cannot install the stdlib source root for `{}`: {err}",
                        package.name
                    )
                });
            if let Err(error) =
                baml_compiler2_hir_ty::package_interface::import_interface(self, root, &wire)
            {
                panic!(
                    "cannot install the stdlib source root for `{}`: invalid package interface: \
                     {error}",
                    package.name
                );
            }
        }
    }

    pub fn stdlib_prelude(&self) -> &[Dependency] {
        &self.stdlib_prelude
    }

    pub fn add_source_root(&mut self, spec: SourceRootSpec) -> Result<SourceRoot, SourceRootError> {
        let SourceRootSpec {
            path,
            kind,
            self_name,
            interface,
            dependencies,
            claim,
        } = spec;
        let path = canonicalize_lossy(&path);

        if let Some(&existing) = self.roots_by_path.get(&path) {
            return Err(SourceRootError::PathTaken(existing));
        }
        let wire_interface = interface
            .as_deref()
            .map(|bytes| Self::decode_interface(kind, bytes))
            .transpose()?;
        let dependencies = self.in_edge_order(self.complete_dependencies(kind, dependencies)?);
        let claim = wire_interface.as_ref().map_or(claim, |wire| PackageClaim {
            identity: wire.claimed.clone(),
            version: None,
        });

        let root = match self.removed_root_tombstones.get(&path).copied() {
            Some(root) => {
                Arc::make_mut(&mut self.removed_root_tombstones).remove(&path);
                debug_assert!(
                    root.files(self).is_empty(),
                    "a tombstoned root must have had its files emptied on removal"
                );
                root.set_kind(self).to(kind);
                root.set_self_name(self).to(self_name);
                root.set_exclude_tests(self).to(false);
                root.set_claim(self).to(PackageClaim::default());
                root.set_interface(self).to(interface);
                root.set_dependencies(self).to(dependencies);
                root
            }
            None => SourceRoot::new(self, kind, self_name, Vec::new(), interface, dependencies),
        };
        Arc::make_mut(&mut self.root_directories).insert(root, path.clone());

        let table = self.table();
        let mut roots = table.roots(self).clone();
        let at = roots.partition_point(|root| root.kind(self) <= kind);
        roots.insert(at, root);
        table.set_roots(self).to(roots);
        Arc::make_mut(&mut self.roots_by_path).insert(path, root);
        if claim != root.claim(self) {
            root.set_claim(self).to(claim);
        }

        if kind != SourceRootKind::Stdlib
            && let Some(wire) = wire_interface
            && let Err(error) =
                baml_compiler2_hir_ty::package_interface::import_interface(self, root, &wire)
        {
            self.remove_source_root(root);
            return Err(SourceRootError::InvalidInterface {
                message: error.to_string(),
            });
        }
        Ok(root)
    }

    pub fn set_self_name(&mut self, root: SourceRoot, self_name: Option<Name>) {
        if self_name != root.self_name(self) {
            root.set_self_name(self).to(self_name);
        }
    }

    pub fn set_package_claim(&mut self, root: SourceRoot, claim: PackageClaim) {
        debug_assert!(
            root.interface(self).is_none(),
            "a root served from an interface takes its claim from the blob"
        );
        if claim != root.claim(self) {
            root.set_claim(self).to(claim);
        }
    }

    pub fn add_dependency(
        &mut self,
        from: SourceRoot,
        dependency: Dependency,
    ) -> Result<(), SourceRootError> {
        self.validate_dependency(from.kind(self), from.dependencies(self), &dependency)?;
        if dependency.root == from
            || package_dependency_closure(self, dependency.root).contains(&from)
        {
            return Err(SourceRootError::DependencyCycle {
                name: dependency.name,
            });
        }
        let mut edges = from.dependencies(self).clone();
        edges.push(dependency);
        let edges = self.in_edge_order(edges);
        from.set_dependencies(self).to(edges);
        Ok(())
    }

    pub fn replace_dependencies(
        &mut self,
        declared: Vec<(SourceRoot, Vec<Dependency>)>,
    ) -> Vec<(SourceRoot, SourceRootError)> {
        let prelude: Vec<Dependency> = self.stdlib_prelude.iter().cloned().collect();
        let changed: Vec<(SourceRoot, Vec<Dependency>)> = declared
            .into_iter()
            .filter(|(root, edges)| {
                let declared = prelude.iter().chain(edges).cloned().collect();
                self.in_edge_order(declared) != *root.dependencies(self)
            })
            .collect();
        for (root, _) in &changed {
            root.set_dependencies(self).to(prelude.clone());
        }
        let mut refused = Vec::new();
        for (root, edges) in changed {
            for edge in edges {
                if let Err(error) = self.add_dependency(root, edge) {
                    refused.push((root, error));
                }
            }
        }
        refused
    }

    fn in_edge_order(&self, mut edges: Vec<Dependency>) -> Vec<Dependency> {
        use std::cmp::Ordering;
        let is_language = |edge: &Dependency| edge.root.kind(self) == SourceRootKind::Stdlib;
        edges.sort_by(|a, b| match (is_language(a), is_language(b)) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => a.name.as_str().cmp(b.name.as_str()),
        });
        edges
    }

    fn set_files_in_path_order(&mut self, root: SourceRoot, mut files: Vec<SourceFile>) {
        files.sort_by_key(|file| file.path(self));
        if files != *root.files(self) {
            root.set_files(self).to(files);
        }
    }

    fn complete_dependencies(
        &self,
        kind: SourceRootKind,
        declared: Vec<Dependency>,
    ) -> Result<Vec<Dependency>, SourceRootError> {
        let mut edges: Vec<Dependency> = if kind == SourceRootKind::Stdlib {
            Vec::new()
        } else {
            self.stdlib_prelude.iter().cloned().collect()
        };
        for dependency in declared {
            self.validate_dependency(kind, &edges, &dependency)?;
            edges.push(dependency);
        }
        Ok(edges)
    }

    fn validate_dependency(
        &self,
        kind: SourceRootKind,
        existing: &[Dependency],
        dependency: &Dependency,
    ) -> Result<(), SourceRootError> {
        let name = dependency.name.as_str();
        let position = if kind == SourceRootKind::Stdlib {
            Position::StdlibDependency
        } else {
            Position::Dependency
        };
        if why_refused(name, position).is_some() {
            return Err(SourceRootError::ReservedDependencyName {
                name: dependency.name.clone(),
            });
        }
        if existing.iter().any(|edge| edge.name == dependency.name) {
            return Err(SourceRootError::DuplicateDependencyName {
                name: dependency.name.clone(),
            });
        }
        if !self
            .roots_by_path
            .values()
            .any(|root| *root == dependency.root)
        {
            return Err(SourceRootError::UnknownDependencyRoot {
                name: dependency.name.clone(),
            });
        }
        Ok(())
    }

    fn decode_interface(
        kind: SourceRootKind,
        bytes: &[u8],
    ) -> Result<baml_compiler2_hir_ty::package_interface::BcuMeta, SourceRootError> {
        use baml_compiler2_hir_ty::package_interface::BcuMeta;
        let decoded = if kind == SourceRootKind::Stdlib {
            borsh::from_slice::<BcuMeta>(bytes).map_err(|error| error.to_string())
        } else {
            BcuMeta::decode_artifact(bytes).map_err(|error| error.to_string())
        };
        decoded.map_err(|message| SourceRootError::InvalidInterface { message })
    }

    pub fn remove_source_root(&mut self, root: SourceRoot) {
        let table = self.table();
        let position = table.roots(self).iter().position(|r| *r == root);
        debug_assert!(
            position.is_some(),
            "remove_source_root called with a root that is not in the table"
        );
        let Some(position) = position else {
            return;
        };
        let mut roots = table.roots(self).clone();
        roots.remove(position);
        table.set_roots(self).to(roots);

        let live: Vec<SourceRoot> = self.roots_by_path.values().copied().collect();
        for other in live {
            if other
                .dependencies(self)
                .iter()
                .any(|edge| edge.root == root)
            {
                let remaining: Vec<Dependency> = other
                    .dependencies(self)
                    .iter()
                    .filter(|edge| edge.root != root)
                    .cloned()
                    .collect();
                other.set_dependencies(self).to(remaining);
            }
        }

        for file in root.files(self).clone() {
            self.park_file(file);
        }
        root.set_files(self).to(Vec::new());
        root.set_dependencies(self).to(Vec::new());

        let path = self.root_directory(root).to_path_buf();
        Arc::make_mut(&mut self.roots_by_path).remove(&path);
        Arc::make_mut(&mut self.removed_root_tombstones).insert(path, root);
    }

    pub fn source_roots(&self) -> Vec<SourceRoot> {
        self.table().roots(self).clone()
    }

    pub fn workspace_root(&self) -> Option<SourceRoot> {
        self.table()
            .roots(self)
            .iter()
            .copied()
            .find(|root| root.kind(self) == SourceRootKind::Workspace)
    }

    pub fn source_root_for_path(&self, path: &Path) -> Option<SourceRoot> {
        let path = self.location(path);
        self.roots_by_path
            .range::<Path, _>((
                std::ops::Bound::Unbounded,
                std::ops::Bound::Included(path.as_path()),
            ))
            .rev()
            .find(|(root_path, _)| path.starts_with(root_path))
            .map(|(_, root)| *root)
    }

    pub fn file_location(&self, file: SourceFile) -> &Path {
        self.file_id_to_path(file.file_id(self))
            .map_or_else(|| file.path(self).as_path(), PathBuf::as_path)
    }

    pub fn root_directory(&self, root: SourceRoot) -> &Path {
        self.root_directories
            .get(&root)
            .unwrap_or_else(|| unreachable!("every root this database made has a directory"))
    }

    pub fn location(&self, path: &Path) -> PathBuf {
        locate_under(path, |directory| self.roots_by_path.contains_key(directory))
    }

    fn place(&self, root: SourceRoot, path: &Path) -> Result<Place, InvalidSourcePath> {
        let directory = self.root_directory(root);
        let location = self.location(path);
        if let Ok(within) = location.strip_prefix(directory) {
            return Ok((SourcePath::from_relative(within)?, location));
        }
        let within = SourcePath::from_relative(path)?;
        let location = directory.join(within.as_path());
        Ok((within, location))
    }

    fn place_all<'a>(
        &self,
        root: SourceRoot,
        files: impl IntoIterator<Item = (&'a Path, &'a str)>,
    ) -> Result<Vec<(Place, &'a str)>, InvalidSourcePath> {
        files
            .into_iter()
            .map(|(path, text)| Ok((self.place(root, path)?, text)))
            .collect()
    }

    fn new_file(&mut self, root: SourceRoot, path: SourcePath, text: &str) -> SourceFile {
        let file_id = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
        SourceFile::new(self, text.to_owned(), path, file_id, root)
    }

    fn upsert_placed(
        &mut self,
        root: SourceRoot,
        (within, path): Place,
        text: &str,
    ) -> (SourceFile, bool) {
        let text = &*normalize_newlines(text);
        debug_assert!(
            root.interface(self).is_none(),
            "a served root has no files: `{}`",
            path.display()
        );

        if let Some(&existing) = self.file_map.get(&path) {
            self.forget_test_driver(existing);
            if existing.text(self) != text {
                existing.set_text(self).to(text.to_owned());
            }
            let current_root = existing.source_root(self);
            if current_root == root {
                return (existing, false);
            }
            let remaining: Vec<SourceFile> = current_root
                .files(self)
                .iter()
                .copied()
                .filter(|file| *file != existing)
                .collect();
            current_root.set_files(self).to(remaining);
            existing.set_source_root(self).to(root);
            existing.set_path(self).to(within);
            return (existing, true);
        }

        let file = match self.removed_file_tombstones.get(&path).copied() {
            Some(file) => {
                Arc::make_mut(&mut self.removed_file_tombstones).remove(&path);
                file.set_text(self).to(text.to_owned());
                file.set_source_root(self).to(root);
                file.set_path(self).to(within);
                file
            }
            None => self.new_file(root, within, text),
        };
        let file_id = file.file_id(self);
        Arc::make_mut(&mut self.file_map).insert(path.clone(), file);
        Arc::make_mut(&mut self.file_id_to_path).insert(file_id, path);
        (file, true)
    }

    fn forget_test_driver(&mut self, file: SourceFile) {
        let root = file.source_root(self);
        if root.test_driver(self) == Some(file) {
            root.set_test_driver(self).to(None);
        }
    }

    fn park_file(&mut self, file: SourceFile) {
        self.forget_test_driver(file);
        let path = self.file_location(file).to_path_buf();
        let file_id = file.file_id(self);
        Arc::make_mut(&mut self.file_map).remove(&path);
        Arc::make_mut(&mut self.file_id_to_path).remove(&file_id);
        file.set_text(self).to(String::new());
        Arc::make_mut(&mut self.removed_file_tombstones).insert(path, file);
    }

    pub fn add_or_update_file_in(
        &mut self,
        root: SourceRoot,
        path: &Path,
        text: &str,
    ) -> Result<SourceFile, InvalidSourcePath> {
        let place = self.place(root, path)?;
        let (file, newly_owned) = self.upsert_placed(root, place, text);
        if newly_owned {
            let mut files = root.files(self).clone();
            files.push(file);
            self.set_files_in_path_order(root, files);
        }
        Ok(file)
    }

    pub fn add_or_update_files_in<'a, I>(
        &mut self,
        root: SourceRoot,
        files: I,
    ) -> Result<(), InvalidSourcePath>
    where
        I: IntoIterator<Item = (&'a Path, &'a str)>,
    {
        let files = self.place_all(root, files)?;
        let mut added: Vec<SourceFile> = Vec::new();
        for (place, text) in files {
            let (file, newly_owned) = self.upsert_placed(root, place, text);
            if newly_owned {
                added.push(file);
            }
        }
        if !added.is_empty() {
            let mut root_files = root.files(self).clone();
            root_files.extend(added);
            self.set_files_in_path_order(root, root_files);
        }
        Ok(())
    }

    pub fn set_root_files<'a, I>(
        &mut self,
        root: SourceRoot,
        files: I,
    ) -> Result<(), InvalidSourcePath>
    where
        I: IntoIterator<Item = (&'a Path, &'a str)>,
    {
        let files = self.place_all(root, files)?;
        let previous: Vec<SourceFile> = root.files(self).clone();
        let mut next: Vec<SourceFile> = Vec::new();
        let mut kept: std::collections::HashSet<SourceFile> = std::collections::HashSet::new();
        for (place, text) in files {
            let (file, _) = self.upsert_placed(root, place, text);
            if kept.insert(file) {
                next.push(file);
            }
        }
        for file in &previous {
            if !kept.contains(file) {
                self.park_file(*file);
            }
        }
        self.set_files_in_path_order(root, next);
        Ok(())
    }

    pub fn remove_file(&mut self, path: &Path) {
        let path = self.location(path);
        let Some(&file) = self.file_map.get(&path) else {
            return;
        };
        let root = file.source_root(self);
        let remaining: Vec<SourceFile> = root
            .files(self)
            .iter()
            .copied()
            .filter(|f| *f != file)
            .collect();
        root.set_files(self).to(remaining);
        self.park_file(file);
    }

    pub fn root_files(&self, root: SourceRoot) -> Vec<SourceFile> {
        root.files(self).clone()
    }

    pub fn workspace_files(&self) -> Vec<SourceFile> {
        self.table()
            .roots(self)
            .iter()
            .filter(|root| root.kind(self) == SourceRootKind::Workspace)
            .flat_map(|root| root.files(self).iter().copied())
            .collect()
    }

    pub fn get_file(&self, path: &Path) -> Option<SourceFile> {
        self.file_map.get(&self.location(path)).copied()
    }

    pub fn file_id_to_path(&self, file_id: FileId) -> Option<&PathBuf> {
        self.file_id_to_path.get(&file_id)
    }

    pub fn set_seeded_throw_facts(
        &mut self,
        by_file: HashMap<
            SourceFile,
            Vec<baml_type::throw_facts::FunctionThrowFacts<baml_type::PathName>>,
        >,
    ) {
        let seeds = self.seeded_throw_facts.unwrap_or_else(|| {
            unreachable!("SeededThrowFacts input is created in ProjectDatabase::new")
        });
        seeds.set_by_file(self).to(by_file);
    }

    pub fn set_seeded_stdlib_interface(&mut self, by_package: BTreeMap<String, Vec<u8>>) {
        let seeds = self.seeded_stdlib_interface.unwrap_or_else(|| {
            unreachable!("SeededStdlibInterface input is created in ProjectDatabase::new")
        });
        seeds.set_by_package(self).to(by_package);
    }

    pub fn set_seeded_callable_throws(
        &mut self,
        by_file: HashMap<SourceFile, BTreeMap<u32, baml_type::Ty<baml_type::PathName>>>,
    ) {
        let seeds = self.seeded_callable_throws.unwrap_or_else(|| {
            unreachable!("SeededCallableThrows input is created in ProjectDatabase::new")
        });
        seeds.set_by_file(self).to(by_file);
    }

    pub fn exclude_tests(&mut self, root: SourceRoot) {
        let roots = baml_compiler2_hir::package::world_roots(self, root).clone();
        for root in roots {
            root.set_exclude_tests(self).to(true);
        }
    }

    pub fn set_root_exclude_tests(&mut self, root: SourceRoot, exclude: bool) {
        if root.exclude_tests(self) != exclude {
            root.set_exclude_tests(self).to(exclude);
        }
    }

    pub fn add_test_driver(
        &mut self,
        root: SourceRoot,
        path: &Path,
        text: &str,
    ) -> Result<SourceFile, InvalidSourcePath> {
        let file = self.add_or_update_file_in(root, path, text)?;
        root.set_test_driver(self).to(Some(file));
        Ok(file)
    }

    pub fn get_bytecode(
        &self,
        root: SourceRoot,
    ) -> Result<bex_vm_types::Program, crate::program::CompileProgramError> {
        crate::program::CheckedWorld::collect(self, root)?
            .compile(baml_compiler2_emit::OptLevel::Two)
    }
}

enum StdlibProvenance {
    Source { files: Vec<(PathBuf, &'static str)> },
    Interface { bytes: Vec<u8> },
}

pub(crate) struct StdlibPackage {
    pub(crate) name: &'static str,
    pub(crate) prelude: bool,
    pub(crate) dependencies: Vec<(Name, &'static str)>,
}

pub(crate) struct StdlibLayout {
    pub(crate) packages: Vec<StdlibPackage>,
}

pub(crate) fn stdlib_layout() -> &'static StdlibLayout {
    static LAYOUT: std::sync::OnceLock<StdlibLayout> = std::sync::OnceLock::new();
    LAYOUT.get_or_init(|| {
        let known: Vec<&'static str> = baml_builtins2::MANIFESTS
            .iter()
            .map(|manifest| manifest.package)
            .collect();
        let mut packages: Vec<StdlibPackage> = baml_builtins2::MANIFESTS
            .iter()
            .map(|manifest| {
                let parsed = crate::manifest::parse(manifest.contents).unwrap_or_else(|error| {
                    panic!("stdlib package `{}` has an invalid baml.toml: {error}", manifest.package)
                });
                let package = parsed.package.as_ref().unwrap_or_else(|| {
                    panic!("stdlib package `{}` declares no [package]", manifest.package)
                });
                assert_eq!(
                    package.name.as_deref(),
                    Some(manifest.package),
                    "stdlib package `{}` must be named after its directory",
                    manifest.package
                );
                let dependencies = parsed
                    .dependencies
                    .iter()
                    .map(|(edge, spec)| {
                        let path = spec.path.as_deref().unwrap_or_default();
                        let target = lexically_normalize(
                            &PathBuf::from(format!("<builtin>/{}", manifest.package))
                                .join(path),
                        );
                        let target = target
                            .strip_prefix("<builtin>")
                            .ok()
                            .and_then(|rest| rest.to_str())
                            .and_then(|rest| known.iter().copied().find(|name| *name == rest))
                            .unwrap_or_else(|| {
                                panic!(
                                    "stdlib package `{}` depends on `{}` at `{}`, which is not an embedded stdlib package",
                                    manifest.package, edge, path
                                )
                            });
                        (Name::new(edge.as_str()), target)
                    })
                    .collect();
                StdlibPackage {
                    name: manifest.package,
                    prelude: package.prelude,
                    dependencies,
                }
            })
            .collect();

        let mut ordered: Vec<StdlibPackage> = Vec::with_capacity(packages.len());
        let mut placed: Vec<&'static str> = Vec::new();
        while !packages.is_empty() {
            let Some(index) = packages.iter().position(|package| {
                package
                    .dependencies
                    .iter()
                    .all(|(_, target)| placed.contains(target))
            }) else {
                panic!(
                    "stdlib dependency cycle among {:?}",
                    packages.iter().map(|p| p.name).collect::<Vec<_>>()
                );
            };
            let package = packages.remove(index);
            placed.push(package.name);
            ordered.push(package);
        }
        StdlibLayout { packages: ordered }
    })
}

impl Default for ProjectDatabase {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ProjectDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectDatabase")
            .field("root_count", &self.roots_by_path.len())
            .field("file_count", &self.file_map.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_spec(path: &str) -> SourceRootSpec {
        SourceRootSpec::new(path, SourceRootKind::Workspace)
    }

    fn dependency_spec(path: &str, package: &str) -> SourceRootSpec {
        SourceRootSpec::new(path, SourceRootKind::Dependency).named(Name::new(package))
    }

    #[test]
    fn the_language_s_written_order_is_its_place_in_a_program() {
        use baml_compiler2_hir::package::{program_order, written_package_order};
        use baml_type::normalize::{PackageOrder, Relation};

        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let app = db.add_source_root(workspace_spec("/app")).unwrap();
        let language: Vec<SourceRoot> = program_order(&db, app, &db.source_roots())
            .into_iter()
            .filter(|root| root.kind(&db) == SourceRootKind::Stdlib)
            .collect();
        assert!(language.len() > 1, "the stdlib is installed");
        let order = written_package_order(&db, app);
        for pair in language.windows(2) {
            assert_eq!(
                order.relation(&pair[0], &pair[1]),
                Relation::Known(std::cmp::Ordering::Less),
                "{:?} is placed before {:?}",
                pair[0].self_name(&db),
                pair[1].self_name(&db)
            );
        }
    }

    #[test]
    fn add_and_update_file_in_root() {
        let mut db = ProjectDatabase::new();
        let root = db.add_source_root(workspace_spec("/virt")).unwrap();
        let path = Path::new("/virt/test.baml");

        let file1 = db
            .add_or_update_file_in(root, path, "class Foo {}")
            .unwrap();
        assert_eq!(file1.text(&db), "class Foo {}");
        assert_eq!(file1.source_root(&db), root);
        assert_eq!(db.root_files(root), vec![file1]);
        assert_eq!(db.get_file(path), Some(file1));
        assert_eq!(
            db.file_id_to_path(file1.file_id(&db)),
            Some(&path.to_path_buf())
        );

        let file2 = db
            .add_or_update_file_in(root, path, "class Bar {}")
            .unwrap();
        assert_eq!(file1.file_id(&db), file2.file_id(&db));
        assert_eq!(file1.text(&db), "class Bar {}");
        assert_eq!(db.root_files(root).len(), 1);
    }

    #[test]
    fn removed_files_are_revived_not_recreated() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db.add_source_root(workspace_spec("/churn")).unwrap();
        let path = Path::new("/churn/churn.baml");
        let original = db
            .add_or_update_file_in(
                root,
                path,
                "function a(input: string) -> string {\n  input\n}\n",
            )
            .unwrap();
        let original_id = original.file_id(&db);
        let baseline = crate::check::collect_compiler2_diagnostics(&db).len();

        for i in 0..3 {
            db.remove_file(path);
            assert!(db.get_file(path).is_none());
            assert!(db.root_files(root).is_empty());
            assert!(
                crate::check::collect_compiler2_diagnostics(&db).len() >= baseline,
                "diagnostics must still compute while the file is removed"
            );
            let revived = db
                .add_or_update_file_in(
                    root,
                    path,
                    &format!("function a(input: string) -> string {{\n  //# v{i}\n  input\n}}\n"),
                )
                .unwrap();
            assert_eq!(
                revived.file_id(&db),
                original_id,
                "re-adding a removed path must reuse its SourceFile input"
            );
            assert_eq!(revived.source_root(&db), root);
        }

        assert_eq!(
            crate::check::collect_compiler2_diagnostics(&db).len(),
            baseline
        );
    }

    #[test]
    fn stdlib_sources_are_idempotent_and_first() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let roots_before = db.source_roots();
        let file_count = db.file_map.len();
        db.ensure_stdlib_sources();
        assert_eq!(db.source_roots(), roots_before);
        assert_eq!(db.file_map.len(), file_count);

        let workspace = db.add_source_root(workspace_spec("/ws")).unwrap();
        assert_eq!(db.source_roots().last().copied(), Some(workspace));
        assert!(
            db.source_roots()
                .iter()
                .take(roots_before.len())
                .all(|root| root.kind(&db) == SourceRootKind::Stdlib && *root < workspace)
        );
        for name in baml_builtins2::STDLIB_PACKAGE_NAMES {
            let root = db
                .source_root_for_path(Path::new(&format!("<builtin>/{name}")))
                .expect("stdlib root");
            assert_eq!(root.self_name(&db).as_ref().map(Name::as_str), Some(*name));
            let expected = baml_builtins2::ALL
                .iter()
                .filter(|b| b.package == *name)
                .count();
            assert_eq!(db.root_files(root).len(), expected);
        }
        assert_eq!(db.workspace_root(), Some(workspace));
        let prelude: Vec<&str> = workspace
            .dependencies(&db)
            .iter()
            .map(|edge| edge.name.as_str())
            .collect();
        assert!(prelude.contains(&"baml") && prelude.contains(&"reflect"));
    }

    #[test]
    #[should_panic(expected = "the stdlib must be installed before any other source root")]
    fn stdlib_refuses_to_install_after_other_roots() {
        let mut db = ProjectDatabase::new();
        db.add_source_root(workspace_spec("/ws")).unwrap();
        db.ensure_stdlib_sources();
    }

    #[test]
    fn stdlib_graph_comes_from_the_stdlib_manifests() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root_of = |name: &str| {
            db.source_root_for_path(Path::new(&format!("<builtin>/{name}")))
                .expect("stdlib root")
        };
        let edges = |name: &str| -> Vec<(String, SourceRoot)> {
            root_of(name)
                .dependencies(&db)
                .iter()
                .map(|edge| (edge.name.to_string(), edge.root))
                .collect()
        };
        assert_eq!(edges("log"), vec![]);
        assert_eq!(
            edges("baml"),
            vec![
                ("log".to_string(), root_of("log")),
                ("reflect".to_string(), root_of("reflect")),
                ("trace".to_string(), root_of("trace")),
            ]
        );
        assert_eq!(
            edges("testing"),
            vec![
                ("baml".to_string(), root_of("baml")),
                ("reflect".to_string(), root_of("reflect")),
            ]
        );
        assert!(edges("openai").iter().any(|(name, _)| name == "ai"));
        assert!(!edges("log").iter().any(|(name, _)| name == "reflect"));
        let roots = db.source_roots();
        let index = |root: SourceRoot| roots.iter().position(|r| *r == root).unwrap();
        for root in &roots {
            for edge in root.dependencies(&db) {
                assert!(index(edge.root) < index(*root));
            }
        }
    }

    #[test]
    fn stdlib_compiles_cleanly_under_its_declared_graph() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let problems: Vec<String> = crate::check::collect_diagnostics(&db)
            .into_iter()
            .filter(|diagnostic| {
                matches!(
                    diagnostic.severity,
                    baml_compiler_diagnostics::Severity::Error
                        | baml_compiler_diagnostics::Severity::Warning
                )
            })
            .map(|diagnostic| {
                let at = diagnostic
                    .primary_span()
                    .and_then(|span| db.file_id_to_path(span.file_id).cloned())
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                format!("{at}: {}", diagnostic.message)
            })
            .collect();
        assert!(
            problems.is_empty(),
            "the embedded stdlib has errors or warnings under its declared graph:\n{}",
            problems.join("\n")
        );
    }

    #[test]
    fn every_shorthand_provider_package_is_in_the_prelude() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let prelude: Vec<&str> = db
            .stdlib_prelude()
            .iter()
            .map(|edge| edge.name.as_str())
            .collect();
        for (prefix, constructor) in baml_compiler2_ast::SHORTHAND_PROVIDERS {
            let package = constructor[0].as_str();
            assert!(
                prelude.contains(&package),
                "shorthand `{prefix}/…` constructs a client from `{package}`, which is not a prelude package"
            );
        }
    }

    #[test]
    fn the_language_package_table_is_the_stdlib_inventory() {
        let mut known: Vec<&str> = baml_base::LangPackage::ALL
            .into_iter()
            .map(baml_base::LangPackage::manifest_name)
            .collect();
        let mut shipped = baml_builtins2::STDLIB_PACKAGE_NAMES.to_vec();
        known.sort_unstable();
        shipped.sort_unstable();
        assert_eq!(known, shipped);
    }

    #[test]
    fn every_language_package_is_installed_with_the_stdlib() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let lang = baml_compiler2_hir::package::lang_roots(&db);
        for package in baml_base::LangPackage::ALL {
            assert!(
                lang.get(package).is_some(),
                "`{}` is not installed",
                package.manifest_name()
            );
        }
    }

    #[test]
    fn fixture_paths_with_no_existing_ancestor_stay_as_spelled() {
        let fixture = Path::new("/no-such-fixture-root/x/file.baml");
        assert_eq!(canonicalize_lossy(fixture).as_os_str(), fixture.as_os_str());
    }

    #[test]
    fn virtual_paths_are_stored_byte_for_byte_as_spelled() {
        let virtual_path = Path::new("<builtin>/baml/string.baml");
        assert_eq!(
            canonicalize_lossy(virtual_path).as_os_str(),
            virtual_path.as_os_str()
        );

        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        for root in db.source_roots() {
            for file in db.root_files(root) {
                let path = db.file_location(file);
                assert!(
                    path.to_string_lossy().starts_with("<builtin>/"),
                    "stdlib path lost its wire spelling: {}",
                    path.display()
                );
                assert!(
                    !path.to_string_lossy().contains('\\'),
                    "stdlib path grew a platform separator: {}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn root_invariants_are_enforced() {
        let mut db = ProjectDatabase::new();
        let workspace = db.add_source_root(workspace_spec("/ws")).unwrap();
        assert_eq!(
            db.add_source_root(workspace_spec("/ws")),
            Err(SourceRootError::PathTaken(workspace))
        );
        let dep = db.add_source_root(dependency_spec("/dep", "dep")).unwrap();
        let dep2 = db.add_source_root(dependency_spec("/dep2", "dep")).unwrap();
        assert_ne!(dep, dep2);
        assert_eq!(dep.self_name(&db), dep2.self_name(&db));
        let dynamic = db
            .add_source_root(
                SourceRootSpec::new("<builtin>/mount", SourceRootKind::Dynamic)
                    .named(Name::new("mount")),
            )
            .unwrap();
        assert_eq!(db.source_roots(), vec![dep, dep2, workspace, dynamic]);

        let edge = |name: &str, root: SourceRoot| Dependency {
            name: Name::new(name),
            root,
        };
        db.add_dependency(workspace, edge("dep", dep)).unwrap();
        assert_eq!(
            db.add_dependency(workspace, edge("dep", dynamic)),
            Err(SourceRootError::DuplicateDependencyName {
                name: Name::new("dep")
            })
        );
        assert_eq!(
            db.add_dependency(dep, edge("ws", workspace)),
            Err(SourceRootError::DependencyCycle {
                name: Name::new("ws")
            })
        );
        assert_eq!(
            db.add_dependency(dep, edge("me", dep)),
            Err(SourceRootError::DependencyCycle {
                name: Name::new("me")
            })
        );
        db.remove_source_root(dep);
        assert_eq!(
            db.add_dependency(workspace, edge("gone", dep)),
            Err(SourceRootError::UnknownDependencyRoot {
                name: Name::new("gone")
            })
        );
        assert!(workspace.dependencies(&db).is_empty());

        assert!(matches!(
            db.add_source_root(
                SourceRootSpec::new("<mount>/bad", SourceRootKind::Dynamic)
                    .named(Name::new("bad"))
                    .served_from(vec![1, 2, 3]),
            ),
            Err(SourceRootError::InvalidInterface { .. })
        ));
        let blob = baml_artifact::encode(
            baml_artifact::ArtifactKind::PackageInterface,
            &baml_compiler2_hir_ty::package_interface::BcuMeta {
                claimed: baml_base::ClaimedIdentity::default(),
                compiler_version: baml_compiler2_hir_ty::package_interface::COMPILER_VERSION
                    .to_owned(),
                dependencies: baml_type::wire::Dependencies::default(),
                rows: baml_compiler2_hir_ty::package_interface::PackageInterface::<
                    baml_type::WireName,
                > {
                    types: std::iter::empty().collect(),
                    functions: std::iter::empty().collect(),
                    values: indexmap::IndexMap::default(),
                    throw_sets:
                        baml_compiler2_hir_ty::package_interface::FunctionThrowSets::default(),
                    namespaces: std::collections::BTreeSet::default(),
                    impls: Vec::default(),
                    reexports: indexmap::IndexMap::default(),
                },
            },
        )
        .unwrap();
        db.add_source_root(
            SourceRootSpec::new("<mount>/good", SourceRootKind::Dynamic)
                .named(Name::new("good"))
                .served_from(blob),
        )
        .unwrap();
    }

    #[test]
    fn user_is_refused_only_while_the_wire_codec_claims_it() {
        use baml_parser::names::{Position, why_refused};

        assert!(why_refused("user", Position::Dependency).is_some());
        assert_eq!(
            baml_type::Package::from_name(Name::new("user")),
            baml_type::Package::Local
        );
    }

    #[test]
    fn reserved_edge_names_are_rejected_for_user_packages() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let baml = db
            .source_root_for_path(Path::new("<builtin>/baml"))
            .expect("stdlib root");
        let workspace = db.add_source_root(workspace_spec("/ws")).unwrap();
        for name in ["baml", "root", "env", "user"] {
            assert_eq!(
                db.add_dependency(
                    workspace,
                    Dependency {
                        name: Name::new(name),
                        root: baml
                    }
                ),
                Err(SourceRootError::ReservedDependencyName {
                    name: Name::new(name)
                })
            );
        }
        let prelude: Vec<&str> = workspace
            .dependencies(&db)
            .iter()
            .map(|edge| edge.name.as_str())
            .collect();
        assert_eq!(
            prelude,
            db.stdlib_prelude()
                .iter()
                .map(|edge| edge.name.as_str())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn removed_roots_are_revived_and_files_tombstoned() {
        let mut db = ProjectDatabase::new();
        let dep = db.add_source_root(dependency_spec("/dep", "dep")).unwrap();
        let path = Path::new("/dep/a.baml");
        let file = db.add_or_update_file_in(dep, path, "class A {}").unwrap();
        let file_id = file.file_id(&db);
        db.exclude_tests(dep);

        db.remove_source_root(dep);
        assert!(db.source_roots().is_empty());
        assert!(db.get_file(path).is_none());
        assert!(db.source_root_for_path(path).is_none());
        assert_eq!(file.text(&db), "");

        let revived = db.add_source_root(dependency_spec("/dep", "dep2")).unwrap();
        assert_eq!(revived, dep);
        assert_eq!(
            revived.self_name(&db).as_ref().map(Name::as_str),
            Some("dep2")
        );
        let file_again = db
            .add_or_update_file_in(revived, path, "class B {} test \"restored\" { null }")
            .unwrap();
        assert_eq!(file_again.file_id(&db), file_id);
        assert_eq!(file_again.source_root(&db), revived);
        assert_eq!(db.root_files(revived), vec![file_again]);
        assert!(
            baml_compiler2_hir::item_data::file_functions(&db, file_again)
                .iter()
                .any(|&function| {
                    baml_compiler2_hir::item_data::function_data(&db, function)
                        .metadata
                        .origin
                        == baml_compiler2_ast::FunctionOrigin::TestInitializer
                }),
            "a revived root must include tests by default"
        );
    }

    #[test]
    fn source_root_for_path_is_longest_prefix() {
        let mut db = ProjectDatabase::new();
        let outer = db.add_source_root(workspace_spec("/proj")).unwrap();
        let inner = db
            .add_source_root(dependency_spec("/proj/vendor/dep", "dep"))
            .unwrap();
        let sibling = db
            .add_source_root(dependency_spec("/proj/vendor/depz", "depz"))
            .unwrap();
        assert_eq!(
            db.source_root_for_path(Path::new("/proj/a.baml")),
            Some(outer)
        );
        assert_eq!(
            db.source_root_for_path(Path::new("/proj/vendor/dep/x/y.baml")),
            Some(inner)
        );
        assert_eq!(
            db.source_root_for_path(Path::new("/proj/vendor/depz/y.baml")),
            Some(sibling)
        );
        assert_eq!(
            db.source_root_for_path(Path::new("/proj/vendor/other.baml")),
            Some(outer)
        );
        assert_eq!(
            db.source_root_for_path(Path::new("/elsewhere/z.baml")),
            None
        );
    }

    #[test]
    fn set_root_files_replaces_and_tombstones() {
        let mut db = ProjectDatabase::new();
        let root = db.add_source_root(workspace_spec("/ws")).unwrap();
        let a = db
            .add_or_update_file_in(root, Path::new("/ws/a.baml"), "class A {}")
            .unwrap();
        let b = db
            .add_or_update_file_in(root, Path::new("/ws/b.baml"), "class B {}")
            .unwrap();

        db.set_root_files(
            root,
            [
                (Path::new("/ws/c.baml"), "class C {}"),
                (Path::new("/ws/b.baml"), "class B2 {}"),
            ],
        )
        .unwrap();
        let files = db.root_files(root);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0], b);
        assert_eq!(files[1].path(&db).as_str(), "c.baml");
        assert_eq!(db.file_location(files[1]), Path::new("/ws/c.baml"));
        assert_eq!(b.text(&db), "class B2 {}");
        assert!(db.get_file(Path::new("/ws/a.baml")).is_none());
        assert_eq!(a.text(&db), "");
        assert_eq!(db.workspace_files(), files);
    }

    #[test]
    fn upsert_moves_file_between_roots() {
        let mut db = ProjectDatabase::new();
        let ws = db.add_source_root(workspace_spec("/ws")).unwrap();
        let path = Path::new("/ws/vendor/dep/a.baml");
        let file = db.add_or_update_file_in(ws, path, "class A {}").unwrap();
        let dep = db
            .add_source_root(dependency_spec("/ws/vendor/dep", "dep"))
            .unwrap();
        assert_eq!(db.source_root_for_path(path), Some(dep));

        let moved = db.add_or_update_file_in(dep, path, "class A {}").unwrap();
        assert_eq!(moved, file);
        assert_eq!(moved.source_root(&db), dep);
        assert_eq!(moved.path(&db).as_str(), "a.baml");
        assert_eq!(db.file_location(moved), path);
        assert!(db.root_files(ws).is_empty());
        assert_eq!(db.root_files(dep), vec![moved]);
    }

    #[test]
    fn declaring_the_same_dependencies_again_changes_nothing() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let ws = db.add_source_root(workspace_spec("/ws")).unwrap();
        let edge = |db: &mut ProjectDatabase, name: &str| Dependency {
            name: Name::new(name),
            root: db
                .add_source_root(dependency_spec(&format!("/{name}"), name))
                .unwrap(),
        };
        let (a, z) = (edge(&mut db, "a"), edge(&mut db, "z"));

        let declared = vec![(ws, vec![z.clone(), a.clone()])];
        assert!(db.replace_dependencies(declared).is_empty());
        let before = salsa::plumbing::current_revision(&db);
        for edges in [vec![z.clone(), a.clone()], vec![a, z.clone()]] {
            assert!(db.replace_dependencies(vec![(ws, edges)]).is_empty());
        }
        assert_eq!(salsa::plumbing::current_revision(&db), before);

        assert!(db.replace_dependencies(vec![(ws, vec![z])]).is_empty());
        assert_ne!(salsa::plumbing::current_revision(&db), before);
    }

    #[test]
    fn a_file_outside_its_package_is_refused() {
        let mut db = ProjectDatabase::new();
        let root = db.add_source_root(workspace_spec("/ws")).unwrap();
        for path in ["/elsewhere/a.baml", "/ws/../a.baml", "../a.baml", "/ws"] {
            assert!(
                db.add_or_update_file_in(root, Path::new(path), "").is_err(),
                "{path}"
            );
        }
        let refused = db.add_or_update_files_in(
            root,
            [
                (Path::new("/ws/a.baml"), ""),
                (Path::new("/elsewhere/b.baml"), ""),
            ],
        );
        assert!(refused.is_err());
        assert!(db.root_files(root).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_in_a_package_are_files_of_the_package() {
        let temp = tempfile::TempDir::new().unwrap();
        let at = |path: &str| temp.path().join(path);
        for directory in ["ws/real", "dep", "outside"] {
            std::fs::create_dir_all(at(directory)).unwrap();
        }
        for file in ["ws/real/a.baml", "dep/d.baml", "outside/o.baml"] {
            std::fs::write(at(file), "").unwrap();
        }
        for (target, link) in [
            ("ws/real", "ws/again"),
            ("dep", "ws/dep"),
            ("outside", "ws/out"),
        ] {
            std::os::unix::fs::symlink(at(target), at(link)).unwrap();
        }

        let mut db = ProjectDatabase::new();
        let dep = db
            .add_source_root(dependency_spec(at("dep").to_str().unwrap(), "dep"))
            .unwrap();
        let ws = db
            .add_source_root(workspace_spec(at("ws").to_str().unwrap()))
            .unwrap();
        let own = db
            .add_or_update_file_in(dep, &at("dep/d.baml"), "")
            .unwrap();
        let files = ["real/a.baml", "again/a.baml", "dep/d.baml", "out/o.baml"];
        for file in files {
            db.add_or_update_file_in(ws, &at("ws").join(file), "")
                .unwrap();
        }

        let paths: Vec<&str> = ws
            .files(&db)
            .iter()
            .map(|file| file.path(&db).as_str())
            .collect();
        assert_eq!(
            paths,
            ["again/a.baml", "dep/d.baml", "out/o.baml", "real/a.baml"]
        );
        assert_eq!(db.root_files(dep), vec![own]);
        assert_eq!(db.get_file(&at("dep/d.baml")), Some(own));
        assert_ne!(db.get_file(&at("ws/dep/d.baml")), Some(own));
        assert!(db.get_file(&at("ws/out/o.baml")).is_some());
        assert!(
            db.add_or_update_file_in(dep, &at("ws/dep/new.baml"), "")
                .is_err()
        );
    }

    #[test]
    fn a_relative_path_is_a_path_within_the_package() {
        let mut db = ProjectDatabase::new();
        let a = db.add_source_root(workspace_spec("/fixture-a")).unwrap();
        let b = db.add_source_root(workspace_spec("/fixture-b")).unwrap();
        let name = Path::new("main.baml");
        let in_a = db.add_or_update_file_in(a, name, "a").unwrap();
        let in_b = db.add_or_update_file_in(b, name, "b").unwrap();

        assert_ne!(in_a, in_b);
        assert_eq!(db.root_files(a), vec![in_a]);
        assert_eq!(db.root_files(b), vec![in_b]);
        assert_eq!(in_a.text(&db), "a");
        assert_eq!(db.file_location(in_a), Path::new("/fixture-a/main.baml"));
        assert_eq!(db.get_file(Path::new("/fixture-b/main.baml")), Some(in_b));
    }

    #[cfg(unix)]
    #[test]
    fn a_root_reached_by_a_link_is_the_same_package() {
        let temp = tempfile::TempDir::new().unwrap();
        let at = |path: &str| temp.path().join(path);
        std::fs::create_dir(at("real")).unwrap();
        std::os::unix::fs::symlink(at("real"), at("alias")).unwrap();

        let mut db = ProjectDatabase::new();
        let root = db
            .add_source_root(workspace_spec(at("alias").to_str().unwrap()))
            .unwrap();
        let file = db
            .add_or_update_file_in(root, &at("alias/a/new.baml"), "")
            .unwrap();
        assert_eq!(file.path(&db).as_str(), "a/new.baml");
        assert_eq!(db.get_file(&at("real/a/new.baml")), Some(file));
        assert_eq!(db.get_file(&at("alias/a/new.baml")), Some(file));
        assert_eq!(db.source_root_for_path(&at("alias/other.baml")), Some(root));
    }
}
