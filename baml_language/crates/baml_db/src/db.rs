//! `ProjectDatabase` — the concrete Salsa database of the BAML compiler
//! (rust-analyzer's `RootDatabase` analog).
//!
//! `ProjectDatabase` owns the Salsa storage directly (the ty/ruff pattern) and
//! implements every compiler `Db` trait. Its public surface is the
//! source-root model: files are grouped into [`SourceRoot`]s (one package
//! each), the roots live in a single [`SourceRootTable`] input, and every
//! file-level mutation goes through the root that owns the file.
//!
//! It is also the one place that knows where packages and files are on disk.
//! The compiler's inputs hold each file's path within its package and nothing
//! about the directory ([`SourcePath`]); a location handed in here is taken
//! apart once, and a tool that shows one reads it back through
//! [`LocatedDb`], which no compiler query can.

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

/// A compiler database that also knows where its files are.
///
/// For tools that show a file to a person or an editor. It is deliberately
/// not a Salsa database trait: no tracked query can take one, so nothing the
/// compiler computes depends on a location.
pub trait LocatedDb: baml_compiler2_hir::Db {
    /// Where `file` is: its path under its root's directory, virtual for a
    /// file that is not on disk.
    fn file_location(&self, file: SourceFile) -> &Path;
}

impl LocatedDb for ProjectDatabase {
    fn file_location(&self, file: SourceFile) -> &Path {
        ProjectDatabase::file_location(self, file)
    }
}

/// Where a file is in its package, and the location it is kept under.
type Place = (SourcePath, PathBuf);

/// Type alias for Salsa event callbacks.
pub type EventCallback = Box<dyn Fn(salsa::Event) + Send + Sync + 'static>;

/// What a caller asks [`ProjectDatabase::add_source_root`] to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRootSpec {
    /// Root directory (canonicalized when it exists on disk; virtual paths
    /// such as `<builtin>/baml` are kept verbatim).
    pub path: PathBuf,
    pub kind: SourceRootKind,
    /// The package's own name (`[package].name`, or a stdlib package's
    /// language-fixed name); `None` for an unnamed package.
    pub self_name: Option<Name>,
    /// The package's serialized compiler interface when it is served
    /// source-less (a runtime mount, a precompiled stdlib package).
    pub interface: Option<Vec<u8>>,
    /// The package's DECLARED dependency edges. The stdlib prelude is added
    /// by the database to every non-`Stdlib` root; only explicit edges go
    /// here, and every root they name must already be live.
    pub dependencies: Vec<Dependency>,
    /// What the package's manifest claims it is. Ignored for a root served
    /// from an interface, whose blob states the claim it was compiled under,
    /// without a version.
    pub claim: PackageClaim,
}

impl SourceRootSpec {
    /// An unnamed, source-backed root with no declared dependencies.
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

/// Why [`ProjectDatabase::add_source_root`] or
/// [`ProjectDatabase::add_dependency`] refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceRootError {
    /// A live root already sits at this (canonical) path.
    #[error("a source root already exists at this path")]
    PathTaken(SourceRoot),
    /// The edge name is one no package may declare: a stdlib package's name
    /// (already an implicit edge of every package) or a source-level
    /// qualifier (`root`, `env`).
    #[error("dependency name `{name}` is reserved")]
    ReservedDependencyName { name: Name },
    /// The root already has an edge under this name.
    #[error("dependency `{name}` is declared twice")]
    DuplicateDependencyName { name: Name },
    /// The edge names a root that is not live in this database.
    #[error("dependency `{name}` names a source root that does not exist")]
    UnknownDependencyRoot { name: Name },
    /// The edge would make the dependency graph cyclic.
    #[error("dependency `{name}` would form a dependency cycle")]
    DependencyCycle { name: Name },
    /// The interface bytes are not a valid `PackageInterface` artifact.
    #[error("invalid package interface: {message}")]
    InvalidInterface { message: String },
}

/// The main database for BAML projects.
///
/// `ProjectDatabase` owns the Salsa storage directly and implements all the
/// compiler `Db` traits. It provides high-level APIs for:
/// - Source-root management (add/remove roots, longest-prefix lookup)
/// - File management within a root (add/update/remove files)
/// - Diagnostics collection via `check()`
///
/// ## Example
///
/// ```ignore
/// let mut db = ProjectDatabase::new();
/// db.ensure_stdlib_sources();
/// let root = db.add_source_root(SourceRootSpec::new("/my/project", SourceRootKind::Workspace))?;
/// db.add_or_update_file_in(root, Path::new("/my/project/main.baml"), "class Foo {}");
///
/// let result = db.check();
/// for diag in &result.diagnostics {
///     println!("{}", diag.message);
/// }
/// ```
#[salsa::db]
#[derive(Clone)]
pub struct ProjectDatabase {
    /// The Salsa storage - owned directly, not via wrapper.
    storage: salsa::Storage<ProjectDatabase>,
    /// Counter for generating unique `FileId`s.
    next_file_id: Arc<AtomicU32>,
    /// The ordered set of source roots.
    ///
    /// A real `#[salsa::input]` handle, created **once** (empty) in
    /// [`Self::from_storage`] and thereafter mutated in place through its
    /// Salsa setter, so it is always `Some`. Present-from-construction is what
    /// lets table-reading queries record a *tracked* dependency on the
    /// initially-empty root list; were the handle absent until the first root,
    /// a query memoized while it was `None` would record no dependency and a
    /// later root on a reused database would be invisible to the memo.
    source_roots: Option<SourceRootTable>,
    /// Per-file throw facts seeded from a previous compile.
    ///
    /// Same present-from-construction discipline as `source_roots`: a real
    /// `#[salsa::input]` handle created **once** (empty) in
    /// [`Self::from_storage`] and thereafter mutated *in place* by
    /// [`Self::set_seeded_throw_facts`] via its Salsa setter, so it is always
    /// `Some`. That is what makes `throw_inference::file_throw_facts` read the
    /// seed map through a **tracked** dependency: mutating via the setter bumps
    /// the revision and correctly invalidates dependents.
    seeded_throw_facts: Option<SeededThrowFacts>,
    /// The switches this database compiles with. Present from construction
    /// like `source_roots`, so a query that reads one is recompiled when
    /// [`Self::set_compiler_flags`] changes it.
    compiler_flags: Option<baml_compiler2_mir::CompilerFlagsInput>,

    /// Where the language packages live (`baml`, `reflect`, ...): the one
    /// place a package is found by its manifest name. `None` until the
    /// stdlib is installed; created once by [`Self::install_stdlib`] and
    /// re-pointed through its Salsa setter on every later install.
    lang_roots: Option<LangRootsInput>,
    /// Stdlib packages' typed interfaces seeded from a precomputed prefix.
    /// Same present-from-construction discipline as
    /// `seeded_throw_facts`, so `package_interface::package_interface` reads
    /// the seed through a **tracked** dependency (an absent-then-added handle
    /// would leave a stale memo on a reused database, e.g. the LSP's
    /// long-lived `ProjectDatabase`).
    seeded_stdlib_interface: Option<SeededStdlibInterface>,
    /// Per-function `callable_throws` values seeded from a previous compile.
    /// Same present-from-construction discipline as the
    /// other seeds, so `callable::callable_throws` reads the seed through a
    /// **tracked** dependency.
    seeded_callable_throws: Option<SeededCallableThrows>,
    /// The stdlib packages every non-`Stdlib` root implicitly depends on,
    /// under their own names — the `[package] prelude = true` packages of
    /// the embedded stdlib manifests. Filled by the stdlib installer, which
    /// runs before any other root exists, and added to every later root's
    /// edges at creation (see [`Self::add_source_root`]).
    stdlib_prelude: Arc<[Dependency]>,
    /// Maps file locations to their live `SourceFile` handles (every root's
    /// files, stdlib included). A location is the root's canonical directory
    /// and the path the file was found at below it, links left as they are.
    ///
    /// `Arc`-wrapped (with `Arc::make_mut` at the mutation sites) so cloning a
    /// database handle stays O(1): the parallel check and emit drivers mint a
    /// shared-storage handle per work chunk, and a deep per-clone copy of an
    /// N-entry `PathBuf` map made every clone O(files) — quadratic CPU and
    /// peak RSS across a whole compile.
    file_map: Arc<HashMap<PathBuf, SourceFile>>,
    /// Maps `FileId` to file location for reverse lookup (live files only).
    /// `Arc`-wrapped for the same reason as `file_map`.
    file_id_to_path: Arc<HashMap<FileId, PathBuf>>,
    /// `SourceFile` inputs of removed paths. Salsa never frees inputs, so a
    /// delete/recreate cycle (branch switch, codegen rewriting `.baml`
    /// files) would mint a new immortal input per cycle; instead the input
    /// parks here with empty text (releasing the source string and its
    /// downstream memos) and is revived if the path reappears — under
    /// whichever root then owns it. `Arc`-wrapped for the same reason as
    /// `file_map`.
    removed_file_tombstones: Arc<HashMap<PathBuf, SourceFile>>,
    /// Each root's canonical directory, removed roots' included.
    /// `Arc`-wrapped for the same reason as `file_map`.
    root_directories: Arc<HashMap<SourceRoot, PathBuf>>,
    /// Live roots keyed by canonical path, for the longest-prefix lookup in
    /// [`Self::source_root_for_path`]. `Arc`-wrapped for the same reason as
    /// `file_map`.
    roots_by_path: Arc<BTreeMap<PathBuf, SourceRoot>>,
    /// `SourceRoot` inputs of removed roots, parked by canonical path (their
    /// files emptied and tombstoned) and revived if a root is re-added at the
    /// same path — the same immortal-input discipline as
    /// `removed_file_tombstones`.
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

    fn export_inline_mir_bytes(&self, root: SourceRoot) -> Option<(Vec<SourceRoot>, Vec<u8>)> {
        baml_compiler2_mir::export_inline_mir_for_bmeta(self, root)
    }
}

/// The switches this process was started with: `baml run --hot`, and
/// `BAML_UNSAFE_COMPILATION` or `baml mir`. What a database compiles with
/// until it is told otherwise ([`ProjectDatabase::set_compiler_flags`]).
pub(crate) fn process_compiler_flags() -> baml_compiler2_mir::CompilerFlags {
    baml_compiler2_mir::CompilerFlags {
        hot_swap: baml_env::hotswap_enabled(),
        unsafe_compilation: baml_env::unsafe_compilation(),
    }
}

#[salsa::db]
impl baml_compiler2_mir::Db for ProjectDatabase {
    fn compiler_flags(&self) -> baml_compiler2_mir::CompilerFlags {
        let held = self
            .compiler_flags
            .unwrap_or_else(|| unreachable!("the flags are created in ProjectDatabase::new"));
        *held.flags(self)
    }

    fn parallel_mir_db_handle(&self) -> Option<Box<dyn baml_compiler2_mir::Db + Send>> {
        // A shared-storage salsa handle (an `Arc` bump): the clone is MOVED
        // into a MIR worker thread, and all clones share one memo table.
        Some(Box::new(self.clone()))
    }
}

/// Replaces every line break, `\r\n` or a lone `\r`, with `\n`, so file text
/// in the database never contains `\r`.
///
/// Normalizing once where source enters the compiler is what rustc's
/// `normalize_src` does. Rust only folds `\r\n` and rejects a bare `\r`;
/// BAML instead counts a lone `\r` as a line break, as backtick strings
/// already did (BEP-049 §AA, TypeScript parity) and as the LSP's position
/// codec does. Line numbers therefore match what an editor shows, and a
/// string literal spanning lines has the same value however the file was
/// checked out. A real carriage return is written `\r`.
pub(crate) fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Canonicalize the longest existing ancestor of `path` and re-append the
/// rest verbatim; keep the whole path as spelled when nothing exists.
///
/// Applying one rule to roots and files alike is what keeps the root
/// prefix lookup coherent: an existing root under a symlinked directory
/// (`/tmp` → `/private/tmp` on macOS) and a not-yet-written file beneath it
/// (an unsaved editor buffer) must normalize to the same prefix. Virtual
/// paths (`<builtin>/...`, test fixtures that never touch the filesystem)
/// have no existing ancestor and are stored and looked up exactly as
/// spelled (lexically normalized).
///
/// Exported so path producers (the LSP boundary) apply the identical rule
/// instead of maintaining a copy that could drift.
pub fn canonicalize_lossy(path: &Path) -> PathBuf {
    if is_virtual(path) {
        return lexically_normalize(path);
    }
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    // The tail beyond the existing prefix can only be normalized lexically:
    // resolve `.`/`..` up front so the ancestor walk never meets a `..`
    // component (whose `file_name()` is `None` — appending it verbatim would
    // silently drop it from the key).
    let normalized = lexically_normalize(path);
    let mut ancestor = normalized.as_path();
    let mut remainder = Vec::new();
    while let Some(parent) = ancestor.parent() {
        if let Some(name) = ancestor.file_name() {
            remainder.push(name.to_os_string());
        }
        // Stop before the bare root/prefix: canonicalizing it resolves no
        // symlinks (on unix `/` is its own canonical form), and on Windows it
        // SUCCEEDS by resolving to the current drive — grafting a
        // never-existing unix-spelled path (`/fixture/…`) onto
        // `\\?\C:\fixture\…` and changing the stored spelling per platform.
        // A path with no existing named ancestor is kept exactly as spelled.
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

/// Whether `path` is one the compiler made up, which is one under a first
/// component written `<name>` (`<builtin>/baml`, a unit's `<unit>`). No such
/// path is looked for on disk: a folder that happens to have the name, in
/// whatever directory the process runs in, is not the package.
fn is_virtual(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Normal(first))
            if first
                .to_str()
                .is_some_and(|first| first.starts_with('<') && first.ends_with('>'))
    )
}

/// `path`'s location, spelled from the canonical directory of the outermost
/// package it is in (`is_root`) and, below that, as it is written.
///
/// A root is found whichever way its directory is spelled (`/tmp` and
/// `/private/tmp` on macOS), and a link inside a package is left alone: the
/// package is the tree its directory shows, not what its links lead to. A path
/// in no package is [`canonicalize_lossy`]'s, or stays as it is when relative.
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

/// Drop `.` components and resolve `..` lexically (popping at a root or
/// prefix is a no-op, matching `..` at `/`).
///
/// A path with nothing to normalize is returned byte-for-byte as spelled:
/// rebuilding it from components would rejoin them with the platform
/// separator, and on Windows that rewrites the virtual `<builtin>/pkg/…`
/// paths to `<builtin>\pkg\…` — breaking every consumer of the `<builtin>/`
/// prefix contract (the compiler's builtin-syntax gate, emit's builtin-file
/// test, the project content hash, the CLI's relative user paths), which
/// must see the same spelling on every platform.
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
    /// Create a new empty database.
    pub fn new() -> Self {
        Self::from_storage(salsa::Storage::default())
    }

    /// Create a new database with an event callback for tracking query execution.
    ///
    /// The callback will be invoked for various Salsa events, including:
    /// - `WillExecute`: A query is about to be recomputed
    /// - `DidValidateMemoizedValue`: A cached value was reused
    ///
    /// This is useful for tracking incremental compilation behavior.
    pub fn new_with_event_callback(callback: EventCallback) -> Self {
        Self::from_storage(salsa::Storage::new(Some(callback)))
    }

    /// Build a database over `storage`, installing the source-root table and
    /// the seed inputs empty from construction. Holding each
    /// `#[salsa::input]` handle present (not `None`) from the start is what
    /// lets the reading queries record a *tracked* dependency on the
    /// initially-empty values, so a later mutation on a reused database
    /// reliably invalidates their memos; an empty map means "no seeds" and
    /// every file derives honestly. See the field docs.
    fn from_storage(storage: salsa::Storage<Self>) -> Self {
        let mut db = Self {
            storage,
            next_file_id: Arc::new(AtomicU32::new(0)),
            source_roots: None,
            seeded_throw_facts: None,
            compiler_flags: None,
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
        db.compiler_flags = Some(baml_compiler2_mir::CompilerFlagsInput::new(
            &db,
            process_compiler_flags(),
        ));
        db.seeded_stdlib_interface = Some(SeededStdlibInterface::new(&db, BTreeMap::new()));
        db.seeded_callable_throws = Some(SeededCallableThrows::new(&db, HashMap::new()));
        db
    }

    /// The always-present source-root table (see the `source_roots` field).
    fn table(&self) -> SourceRootTable {
        self.source_roots
            .unwrap_or_else(|| unreachable!("SourceRootTable is created in ProjectDatabase::new"))
    }

    // ── Source roots ─────────────────────────────────────────────────────────

    /// Install one `Stdlib` root per embedded builtin package (path
    /// `<builtin>/<pkg>`), holding that package's files from
    /// [`baml_builtins2::ALL`], with the dependency edges its own `baml.toml`
    /// declares.
    ///
    /// Idempotent: a stdlib root that already exists is left in place and its
    /// files are (re)synchronized to the embedded contents, so calling this
    /// on a database that already has the stdlib is a no-op revision-wise.
    pub fn ensure_stdlib_sources(&mut self) {
        self.install_stdlib(|package| StdlibProvenance::Source {
            files: baml_builtins2::ALL
                .iter()
                .filter(|builtin| builtin.package == package)
                .map(|builtin| (PathBuf::from(builtin.virtual_path()), builtin.contents))
                .collect(),
        })
        .unwrap_or_else(|error| unreachable!("a source root has no interface to bind: {error}"));
    }

    /// Install one `Stdlib` root per embedded builtin package served from its
    /// compiler-built interface (`borsh(PackageInterface)`, keyed by package
    /// name) instead of from source — the runtime compiler's shape, where the
    /// stdlib arrives precompiled and no builtin source is materialized. The
    /// dependency edges come from the embedded manifests exactly as for
    /// source roots.
    ///
    /// # Panics
    ///
    /// Panics if `interfaces` lacks a stdlib package: a precompiled stdlib is
    /// all-or-nothing. Panics if an interface does not bind: one the compiler
    /// built always does, so [`Self::try_ensure_precompiled_stdlib`] is for
    /// interfaces that came from elsewhere.
    pub fn ensure_precompiled_stdlib(&mut self, interfaces: &BTreeMap<String, Vec<u8>>) {
        self.try_ensure_precompiled_stdlib(interfaces)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// [`Self::ensure_precompiled_stdlib`] for interfaces nothing has checked
    /// yet.
    ///
    /// # Errors
    ///
    /// The package whose interface does not decode or bind, and why. The
    /// database then holds a standard library that is only partly checked, and
    /// must not compile anything.
    ///
    /// # Panics
    ///
    /// Panics if `interfaces` lacks a stdlib package.
    pub fn try_ensure_precompiled_stdlib(
        &mut self,
        interfaces: &BTreeMap<String, Vec<u8>>,
    ) -> Result<(), String> {
        self.install_stdlib(|package| StdlibProvenance::Interface {
            bytes: interfaces
                .get(package)
                .unwrap_or_else(|| panic!("precompiled stdlib is missing package `{package}`"))
                .clone(),
        })
    }

    /// The one stdlib installer: create (or reuse) the roots of
    /// [`stdlib_layout`] in dependency order, each with its manifest-declared
    /// edges, and record the prelude every later root receives at creation.
    ///
    /// # Panics
    ///
    /// Panics if a non-`Stdlib` root already exists: the stdlib is installed
    /// first, so its roots are the lowest ids in the database and the root
    /// order the type algebra sorts by agrees with the table order emit
    /// iterates.
    ///
    /// # Errors
    ///
    /// A precompiled package whose interface does not decode or bind.
    fn install_stdlib(
        &mut self,
        provenance: impl Fn(&str) -> StdlibProvenance,
    ) -> Result<(), String> {
        // The stdlib is installed before any other root, so the stdlib roots
        // are the lowest ids in the database: the root order the type algebra
        // sorts by (creation order) and the table order emit iterates agree
        // that the stdlib comes first, and every later root receives the
        // prelude edges at creation instead of by retrofit.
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
                // Reuse only matches the provenance the root already has.
                // Switching one would need the root's interface bytes and file
                // set rebuilt, and the reuse path does neither: it would keep
                // a source-backed root and silently discard the interface it
                // was just handed. No caller does this today; fail loudly if
                // one starts.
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
                    self.add_source_root(spec).map_err(|err| {
                        format!(
                            "cannot install the stdlib source root for `{}`: {err}",
                            package.name
                        )
                    })?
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

        // A precompiled root's blob is validated here, with every language
        // package installed and recorded: its dependency table locates its
        // siblings under their fixed names, which no root's edge table shows
        // until the layout is complete.
        for package in &layout.packages {
            let root = roots[package.name];
            let Some(bytes) = root.interface(self) else {
                continue;
            };
            let wire = Self::decode_interface(SourceRootKind::Stdlib, bytes).map_err(|err| {
                format!(
                    "cannot install the stdlib source root for `{}`: {err}",
                    package.name
                )
            })?;
            baml_compiler2_hir_ty::package_interface::import_interface(self, root, &wire).map_err(
                |error| {
                    format!(
                        "cannot install the stdlib source root for `{}`: invalid package \
                         interface: {error}",
                        package.name
                    )
                },
            )?;
        }
        Ok(())
    }

    /// The prelude edges every non-`Stdlib` root carries (empty until the
    /// stdlib is installed).
    pub fn stdlib_prelude(&self) -> &[Dependency] {
        &self.stdlib_prelude
    }

    /// Add a source root, or revive the tombstoned root at the same path.
    ///
    /// Invariants enforced (each is a [`SourceRootError`]):
    /// - at most one live root per canonical path;
    /// - every declared dependency names a live root, under a name that is
    ///   neither reserved nor declared twice;
    /// - a served-from-interface root's bytes decode as a `PackageInterface`.
    ///
    /// Every non-`Stdlib` root also receives the stdlib prelude edges ahead
    /// of its declared ones (see [`Self::stdlib_prelude`]).
    ///
    /// The root is inserted into its kind's bucket of the table (`Stdlib` <
    /// `Dependency` < `Workspace` < `Dynamic`, [`SourceRootKind`]'s order),
    /// preserving the order invariant `compiler2_all_files` relies on.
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

        // Revive the tombstoned input if a root lived at this path before —
        // creating a fresh input would leak the old one forever.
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

        // Insert at the end of this kind's bucket. The table is sorted by
        // kind rank, so `partition_point` finds the boundary.
        let table = self.table();
        let mut roots = table.roots(self).clone();
        let at = roots.partition_point(|root| root.kind(self) <= kind);
        roots.insert(at, root);
        table.set_roots(self).to(roots);
        Arc::make_mut(&mut self.roots_by_path).insert(path, root);
        if claim != root.claim(self) {
            root.set_claim(self).to(claim);
        }

        // A served-from-interface root's blob must be a faithful export of
        // the root it now is: every slot of its dependency table binds
        // through the root's edges, and every row is the row its key exports
        // it as (`import_interface`). A blob that fails either is not
        // mountable here, and the root does not stay. A precompiled stdlib
        // root is validated by `install_stdlib` once the whole layout exists
        // instead: its blob reaches the language packages under their fixed
        // names, which the edge table only carries after the installer has
        // recorded them.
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

    /// Name `root`'s package.
    pub fn set_self_name(&mut self, root: SourceRoot, self_name: Option<Name>) {
        if self_name != root.self_name(self) {
            root.set_self_name(self).to(self_name);
        }
    }

    /// State what `root`'s manifest claims the package is. A tracked input
    /// change: the identity is part of the package's interface, so the root's
    /// interface digest and everything compiled against it follow. The version
    /// is part of its compiled unit alone.
    pub fn set_package_claim(&mut self, root: SourceRoot, claim: PackageClaim) {
        debug_assert!(
            root.interface(self).is_none(),
            "a root served from an interface takes its claim from the blob"
        );
        if claim != root.claim(self) {
            root.set_claim(self).to(claim);
        }
    }

    /// Add one dependency edge to a live root.
    ///
    /// Rejects a reserved or already-declared name, a target that is not
    /// live, and an edge that would close a cycle.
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

    /// Replace the declared dependencies of each of `declared`'s roots. Edges
    /// that can't be added are left out and returned.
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
        // All of them first lose their old edges, which could close a cycle
        // with the new ones.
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

    /// `edges` in the one order a root holds its edges in: the language's own
    /// packages first, as given, then every other edge by name.
    ///
    /// A package's artifacts list its edges, so their order must come from the
    /// package and not from the order a loader declared them in. A root's edge
    /// names are distinct, so the name alone orders them.
    fn in_edge_order(&self, mut edges: Vec<Dependency>) -> Vec<Dependency> {
        use std::cmp::Ordering;
        let is_language = |edge: &Dependency| edge.root.kind(self) == SourceRootKind::Stdlib;
        // Stable, and language edges compare equal, so they keep their order.
        edges.sort_by(|a, b| match (is_language(a), is_language(b)) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => a.name.as_str().cmp(b.name.as_str()),
        });
        edges
    }

    /// Writes `root`'s file list, in path order.
    ///
    /// A package's artifacts number its files and emit its items file by
    /// file, so the order must come from the package and not from the order a
    /// loader read a directory in. Every write of the list goes through here.
    fn set_files_in_path_order(&mut self, root: SourceRoot, mut files: Vec<SourceFile>) {
        files.sort_by_key(|file| file.path(self));
        if files != *root.files(self) {
            root.set_files(self).to(files);
        }
    }

    /// The full edge list of a new root of `kind`: the stdlib prelude (for
    /// every kind but `Stdlib`, which IS the stdlib) followed by the declared
    /// edges, each validated.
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

    /// One edge's admissibility against the edges a root of `kind` already
    /// has. A stdlib package may name its stdlib siblings (that is how the
    /// stdlib graph is declared); every other package reaches them through
    /// the implicit prelude, so for it those names are reserved.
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

    /// A served-from-interface root's bytes must decode: a precompiled stdlib
    /// package is raw `borsh(BcuMeta)`, anything else a versioned
    /// `baml_artifact` — the same distinction `interface_digest` hashes by.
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

    /// Remove a source root: its files are tombstoned (see
    /// [`Self::remove_file`]), the root's `files` is emptied, and the root
    /// itself is parked by path for revival by a later
    /// [`Self::add_source_root`] at the same path.
    ///
    /// Removing a root that is not live is a no-op (and a debug-mode
    /// assertion failure).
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

        // No live root may keep an edge to a root that is gone.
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

    /// All live source roots, in table order (`Stdlib` < `Dependency` <
    /// `Workspace`).
    pub fn source_roots(&self) -> Vec<SourceRoot> {
        self.table().roots(self).clone()
    }

    /// A separate database holding the same packages, with the text of each
    /// file `edit` answers for replaced: for asking what an edit would do.
    /// (A clone shares its storage with `self`, so it cannot be edited.) Also
    /// each file's copy. The packages are at made-up directories, so nothing
    /// here depends on what is on disk by now.
    pub fn with_edits(
        &self,
        edit: impl Fn(SourceFile) -> Option<String>,
    ) -> (Self, HashMap<SourceFile, SourceFile>) {
        let mut db = Self::new();
        let (stdlib, mut roots): (Vec<_>, Vec<_>) = (self.source_roots().into_iter())
            .partition(|root| root.kind(self) == SourceRootKind::Stdlib);
        let interfaces: BTreeMap<String, Vec<u8>> = (stdlib.iter())
            .filter_map(|root| root.self_name(self).zip(root.interface(self).clone()))
            .map(|(name, interface)| (name.to_string(), interface))
            .collect();
        if interfaces.is_empty() {
            db.ensure_stdlib_sources();
        } else {
            db.ensure_precompiled_stdlib(&interfaces);
        }

        let mut files = HashMap::new();
        for root in stdlib {
            let name = root.self_name(self);
            let mut copies = db.source_roots().into_iter();
            let copy = copies.find(|copy| copy.self_name(&db) == name);
            for &file in root.files(self) {
                let mut copies = copy.iter().flat_map(|copy| copy.files(&db));
                if let Some(&copy) = copies.find(|copy| copy.path(&db) == file.path(self)) {
                    files.insert(file, copy);
                }
            }
        }

        // Dependencies first: a package reaches more than any it depends on.
        roots.sort_by_key(|root| package_dependency_closure(self, *root).len());
        let mut copies: HashMap<SourceRoot, SourceRoot> = HashMap::new();
        for root in roots {
            let directory = PathBuf::from(format!("<copy>/{}", copies.len()));
            // The stdlib's edges have no copy here: every new root gets them.
            let edges = root.dependencies(self).iter().filter_map(|edge| {
                let (name, root) = (edge.name.clone(), *copies.get(&edge.root)?);
                Some(Dependency { name, root })
            });
            let mut spec = SourceRootSpec::new(&directory, root.kind(self))
                .depending_on(edges.collect())
                .claiming(root.claim(self));
            spec.self_name = root.self_name(self);
            spec.interface.clone_from(root.interface(self));
            let copy = db
                .add_source_root(spec)
                .unwrap_or_else(|error| unreachable!("a live root can be copied: {error}"));
            db.set_root_exclude_tests(copy, root.exclude_tests(self));
            for &file in root.files(self) {
                let text = edit(file).unwrap_or_else(|| file.text(self).clone());
                let edited = db
                    .add_or_update_file_in(copy, &directory.join(file.path(self).as_path()), &text)
                    .unwrap_or_else(|error| unreachable!("a live file can be copied: {error}"));
                files.insert(file, edited);
            }
            copies.insert(root, copy);
        }
        (db, files)
    }

    /// The first `Workspace` root, if one has been added.
    ///
    /// Test scaffolding: a fixture that adds one workspace root reads it back
    /// here. Production code holds the root it added and threads that — a
    /// database may hold several workspace roots, and none of them is "the"
    /// workspace.
    pub fn workspace_root(&self) -> Option<SourceRoot> {
        self.table()
            .roots(self)
            .iter()
            .copied()
            .find(|root| root.kind(self) == SourceRootKind::Workspace)
    }

    /// The live root whose directory is the longest prefix of `path`'s
    /// location, if any.
    pub fn source_root_for_path(&self, path: &Path) -> Option<SourceRoot> {
        let path = self.location(path);
        // Every prefix of `path` sorts at or before `path` in `PathBuf`'s
        // component-wise order, and among prefixes of one path the longer
        // sorts later — so the first prefix met walking backwards from
        // `path` is the longest one.
        self.roots_by_path
            .range::<Path, _>((
                std::ops::Bound::Unbounded,
                std::ops::Bound::Included(path.as_path()),
            ))
            .rev()
            .find(|(root_path, _)| path.starts_with(root_path))
            .map(|(_, root)| *root)
    }

    // ── Files ────────────────────────────────────────────────────────────────

    /// Where `file` is: its path under its root's directory, virtual for a
    /// file that is not on disk.
    pub fn file_location(&self, file: SourceFile) -> &Path {
        self.file_id_to_path(file.file_id(self))
            .map_or_else(|| file.path(self).as_path(), PathBuf::as_path)
    }

    /// The directory `root`'s files are under: canonical when it is on disk,
    /// `<builtin>/<package>` for the language's.
    pub fn root_directory(&self, root: SourceRoot) -> &Path {
        self.root_directories
            .get(&root)
            .unwrap_or_else(|| unreachable!("every root this database made has a directory"))
    }

    /// The spelling this database keeps `path` under: see [`locate_under`].
    pub fn location(&self, path: &Path) -> PathBuf {
        locate_under(path, |directory| self.roots_by_path.contains_key(directory))
    }

    /// Where `path` is in `root`, and the location to keep it under, which is
    /// the one every lookup of `path` finds. A relative `path` that does not
    /// start with the root's own directory is taken as a path within the
    /// package. One that is in another package is refused.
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

    /// [`Self::place`] for every file, before any of them changes the
    /// database.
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

    /// Mint a fresh `SourceFile` input owned by `root`.
    fn new_file(&mut self, root: SourceRoot, path: SourcePath, text: &str) -> SourceFile {
        let file_id = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
        SourceFile::new(self, text.to_owned(), path, file_id, root)
    }

    /// Create, revive, or update the file at a place so that it is owned by
    /// `root` with content `text`, registering it in the path maps.
    ///
    /// Returns the file and whether it is *newly* owned by `root` — in which
    /// case the caller must append it to `root`'s `files` (callers batch
    /// that write). A live file whose current owner is a different root is
    /// moved: removed from the old root's `files` here and re-pointed at
    /// `root`, so a root added or removed under an existing file never
    /// leaves the file attributed to the wrong package.
    fn upsert_placed(
        &mut self,
        root: SourceRoot,
        (within, path): Place,
        text: &str,
    ) -> (SourceFile, bool) {
        let text = &*normalize_newlines(text);
        // A served root is its interface alone: consumers read its items from
        // the interface, so a file under it would be read by nothing.
        debug_assert!(
            root.interface(self).is_none(),
            "a served root has no files: `{}`",
            path.display()
        );

        if let Some(&existing) = self.file_map.get(&path) {
            self.forget_test_driver(existing);
            // Skip the setter when the text is unchanged: a Salsa set always
            // bumps the revision, and re-parsing an identical file to reach
            // early cutoff is wasted work.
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

        // Revive the tombstoned input if this path existed before — creating
        // a fresh input would leak the old one forever. The owning root may
        // have changed since, so it and the path within it are always re-set.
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

    /// Makes `file` an ordinary one. A file keeps its `SourceFile` when other
    /// code is written to its path.
    fn forget_test_driver(&mut self, file: SourceFile) {
        let root = file.source_root(self);
        if root.test_driver(self) == Some(file) {
            root.set_test_driver(self).to(None);
        }
    }

    /// Detach `file` from the path maps and park it as a tombstone with empty
    /// text (releasing the source string and its downstream memos). Does not
    /// touch the owning root's `files` — callers batch that write.
    fn park_file(&mut self, file: SourceFile) {
        self.forget_test_driver(file);
        let path = self.file_location(file).to_path_buf();
        let file_id = file.file_id(self);
        Arc::make_mut(&mut self.file_map).remove(&path);
        Arc::make_mut(&mut self.file_id_to_path).remove(&file_id);
        file.set_text(self).to(String::new());
        Arc::make_mut(&mut self.removed_file_tombstones).insert(path, file);
    }

    /// Add or update a file in `root`.
    ///
    /// If the file already exists, its content is updated using Salsa's
    /// `set_text` method; otherwise a `SourceFile` is created (or a
    /// tombstoned one revived — with `source_root` re-set to `root`).
    ///
    /// `path` is the file's location, under `root`'s directory, or its path
    /// within the package. Links in it are not followed: a package is the
    /// tree below its root as it is written, so a file reached by two paths
    /// is two files.
    ///
    /// Returns the `SourceFile` handle.
    ///
    /// # Errors
    ///
    /// [`InvalidSourcePath`] when `path` is not within the package.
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

    /// Bulk [`Self::add_or_update_file_in`]: identical per-file semantics
    /// (canonicalization, tombstone revival, map registration), but the
    /// root's `files` list is written once at the end instead of once per
    /// new file. The per-file path clones and re-sets the whole `files` Vec
    /// and bumps the salsa revision each time — O(files²) copies plus one
    /// revision per file during initial project load.
    ///
    /// # Errors
    ///
    /// [`InvalidSourcePath`] when a path is not within the package. No file is
    /// added then.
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

    /// Replace `root`'s file set: every listed file is added or updated, and
    /// every file currently in the root that is not listed is tombstoned. One
    /// `files` write on the root, which holds them in path order.
    ///
    /// # Errors
    ///
    /// [`InvalidSourcePath`] when a path is not within the package. The root
    /// is left as it was then.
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
        // A no-op replacement does not bump the `files` revision: dependents
        // of the file *set* would re-run for a change that isn't one.
        self.set_files_in_path_order(root, next);
        Ok(())
    }

    /// Remove a file from the database.
    ///
    /// Note: Salsa doesn't support true removal. The input is emptied (so its
    /// text and per-file memos can be reclaimed), removed from tracking and
    /// its root's file list, and parked in a tombstone map for reuse if the
    /// same path is re-added later.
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

    /// The files of `root`, in insertion order.
    pub fn root_files(&self, root: SourceRoot) -> Vec<SourceFile> {
        root.files(self).clone()
    }

    /// The files of every `Workspace` root, in table order.
    pub fn workspace_files(&self) -> Vec<SourceFile> {
        self.table()
            .roots(self)
            .iter()
            .filter(|root| root.kind(self) == SourceRootKind::Workspace)
            .flat_map(|root| root.files(self).iter().copied())
            .collect()
    }

    /// Get a `SourceFile` by its location.
    pub fn get_file(&self, path: &Path) -> Option<SourceFile> {
        self.file_map.get(&self.location(path)).copied()
    }

    /// Get the location of a `FileId`'s file.
    pub fn file_id_to_path(&self, file_id: FileId) -> Option<&PathBuf> {
        self.file_id_to_path.get(&file_id)
    }

    // ── Seeds and mounts ─────────────────────────────────────────────────────

    /// Seed per-file throw facts from a previous compile of identical file
    /// content; heads are located by
    /// edge path from the file's own package.
    ///
    /// This mutates the always-present `SeededThrowFacts` input (created in
    /// `new`) through its Salsa setter, so it bumps the revision and correctly
    /// invalidates any already-computed `file_throw_facts` memo — it is safe to
    /// call before *or* after queries have run.
    /// Compile with `flags` from here on.
    pub fn set_compiler_flags(&mut self, flags: baml_compiler2_mir::CompilerFlags) {
        let held = self
            .compiler_flags
            .unwrap_or_else(|| unreachable!("the flags are created in ProjectDatabase::new"));
        held.set_flags(self).to(flags);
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

    /// Seed the stdlib packages' typed interfaces from a previous compile;
    /// keys are package names, values are `borsh(PackageInterface)`.
    ///
    /// Mutates the always-present `SeededStdlibInterface` input (created in
    /// `new`) through its Salsa setter, so it bumps the revision and correctly
    /// invalidates any already-computed `package_interface` memo — it is safe to
    /// call before *or* after queries have run. Only stdlib package names ever
    /// appear in the map, so user packages are never seeded and always derive
    /// their interface honestly.
    pub fn set_seeded_stdlib_interface(&mut self, by_package: BTreeMap<String, Vec<u8>>) {
        let seeds = self.seeded_stdlib_interface.unwrap_or_else(|| {
            unreachable!("SeededStdlibInterface input is created in ProjectDatabase::new")
        });
        seeds.set_by_package(self).to(by_package);
    }

    /// Seed per-function `callable_throws` values from a previous compile of
    /// identical file content; the inner key is an item-tree `LocalItemId::as_u32`.
    ///
    /// Mutates the always-present `SeededCallableThrows` input (created in `new`)
    /// through its Salsa setter, so it bumps the revision and correctly
    /// invalidates any already-computed `callable_throws` memo — safe to call
    /// before *or* after queries have run. Only functions the reuse plan proved
    /// clean (unchanged body and unchanged transitive throw contributors) ever
    /// appear, so a dirty or throws-tainted function is never seeded and always
    /// infers honestly.
    pub fn set_seeded_callable_throws(
        &mut self,
        by_file: HashMap<SourceFile, BTreeMap<u32, baml_type::Ty<baml_type::PathName>>>,
    ) {
        let seeds = self.seeded_callable_throws.unwrap_or_else(|| {
            unreachable!("SeededCallableThrows input is created in ProjectDatabase::new")
        });
        seeds.set_by_file(self).to(by_file);
    }

    // ── Bytecode ─────────────────────────────────────────────────────────────

    /// Exclude test/testset blocks from subsequent compilation of `root` and
    /// its source dependencies. This is a tracked semantic-input change, so
    /// already-queried HIR and package interfaces are invalidated as well.
    ///
    /// SDK generation calls this after checking the complete project. Compile
    /// the resulting program fresh: cached programs/packages include tests.
    pub fn exclude_tests(&mut self, root: SourceRoot) {
        let roots = baml_compiler2_hir::package::world_roots(self, root).clone();
        for root in roots {
            root.set_exclude_tests(self).to(true);
        }
    }

    /// Sets `exclude_tests` on `root` alone without mutating transitive
    /// dependencies (such as shared stdlib roots in a long-lived database).
    pub fn set_root_exclude_tests(&mut self, root: SourceRoot, exclude: bool) {
        if root.exclude_tests(self) != exclude {
            root.set_exclude_tests(self).to(exclude);
        }
    }

    /// Adds the file that runs the tests of `root` ([`SourceRoot::test_driver`]).
    ///
    /// # Errors
    ///
    /// [`InvalidSourcePath`] when the path is not within the package.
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
}

/// How a stdlib package's contents arrive in the database.
enum StdlibProvenance {
    /// The embedded sources.
    Source { files: Vec<(PathBuf, &'static str)> },
    /// A compiler-built `borsh(PackageInterface)`.
    Interface { bytes: Vec<u8> },
}

/// One embedded stdlib package as its manifest declares it.
pub(crate) struct StdlibPackage {
    pub(crate) name: &'static str,
    /// `[package] prelude = true`: implicitly reachable from every package.
    pub(crate) prelude: bool,
    /// `[dependencies]`: the edge name and the stdlib package it reaches,
    /// resolved from the manifest's `path`.
    pub(crate) dependencies: Vec<(Name, &'static str)>,
}

/// The embedded stdlib's package graph, in dependency order (every package
/// after the packages it depends on).
pub(crate) struct StdlibLayout {
    pub(crate) packages: Vec<StdlibPackage>,
}

/// Parse the embedded stdlib manifests once per process.
///
/// # Panics
///
/// The stdlib ships with the compiler, so a manifest that does not parse, a
/// `path` that leaves the stdlib, or a dependency cycle is a build defect,
/// not a runtime condition: each panics with the offending package.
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

        // Dependency order (Kahn), keeping manifest order among the ready set
        // so the table order — and every index space built from it — is the
        // manifest's, not process-dependent.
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

    /// The compiler writes the language's heads in the order the linker
    /// places the language's packages in.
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

        // Branch switches and codegen delete and recreate files; each cycle
        // must revive the tombstoned salsa input instead of minting a new
        // immortal one.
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

        // Installed first, the stdlib roots are the lowest ids: the order the
        // type algebra sorts by (creation) and the table order agree.
        let workspace = db.add_source_root(workspace_spec("/ws")).unwrap();
        assert_eq!(db.source_roots().last().copied(), Some(workspace));
        assert!(
            db.source_roots()
                .iter()
                .take(roots_before.len())
                .all(|root| root.kind(&db) == SourceRootKind::Stdlib && *root < workspace)
        );
        // One stdlib root per builtin package, holding all of its files.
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
        // A root created after the stdlib receives the prelude edges at
        // creation.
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
        // Stdlib roots carry no prelude edges of their own.
        assert!(!edges("log").iter().any(|(name, _)| name == "reflect"));
        // Dependency order: every package after its dependencies.
        let roots = db.source_roots();
        let index = |root: SourceRoot| roots.iter().position(|r| *r == root).unwrap();
        for root in &roots {
            for edge in root.dependencies(&db) {
                assert!(index(edge.root) < index(*root));
            }
        }
    }

    /// The stdlib must compile with no errors under the dependency graph its
    /// own manifests declare: a stdlib package that reaches a sibling it does
    /// not list, or lists a sibling that does not exist, fails here with the
    /// offending file and message rather than deep inside runtime lowering.
    /// Warnings count too: stdlib diagnostics surface in every user's
    /// `baml check`, so one stray warning here is noise for everyone (#5075).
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

    /// Every package the compiler's `"provider/model"` shorthand table names
    /// must be reachable from every package: a literal `client
    /// "bedrock/..."` lowers to `aws.BedrockClient.new(...)` in the user's own
    /// package, and the runtime half is a lambda synthesized there too.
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

    /// The compiler's package table and the stdlib's own inventory are one
    /// set: every stdlib package can be named by identity (a desugar may write
    /// a path into any of them), and nothing is named that the stdlib does not
    /// ship.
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

    /// Every language package is installed by [`ProjectDatabase::ensure_stdlib_sources`],
    /// so a compiler-written path into any of them resolves.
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
        // Test fixtures use absolute unix-spelled paths under a root that
        // exists on no platform. Their only "existing ancestor" is the bare
        // filesystem root, which the ancestor walk must not canonicalize:
        // on Windows that succeeds by resolving to the current drive and
        // grafts the path onto `\\?\C:\…`, so relative rendering (describe
        // listings, diagnostics) diverges from every other
        // platform's snapshot.
        let fixture = Path::new("/no-such-fixture-root/x/file.baml");
        assert_eq!(canonicalize_lossy(fixture).as_os_str(), fixture.as_os_str());
    }

    #[test]
    fn virtual_paths_are_stored_byte_for_byte_as_spelled() {
        // The `<builtin>/` prefix is a wire contract read by string
        // comparison (the compiler's builtin-syntax gate), so the stored
        // spelling must keep its forward slashes on every platform. Rebuilding
        // the path from
        // components would rejoin with `\` on Windows; the byte-level
        // assertions here are what a component-wise `Path` comparison would
        // miss.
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
        // A name is not an identity: two roots may declare one, and both
        // are live roots.
        let dep = db.add_source_root(dependency_spec("/dep", "dep")).unwrap();
        let dep2 = db.add_source_root(dependency_spec("/dep2", "dep")).unwrap();
        assert_ne!(dep, dep2);
        assert_eq!(dep.self_name(&db), dep2.self_name(&db));
        // Dependency roots sort before the workspace root; Dynamic roots
        // (runtime-loaded) sort after it, whatever the insertion order.
        let dynamic = db
            .add_source_root(
                SourceRootSpec::new("<builtin>/mount", SourceRootKind::Dynamic)
                    .named(Name::new("mount")),
            )
            .unwrap();
        assert_eq!(db.source_roots(), vec![dep, dep2, workspace, dynamic]);

        // Edges: the target must be live, the name unique per root, and the
        // graph acyclic.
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
        // Removing a root strips the edges that reached it.
        assert!(workspace.dependencies(&db).is_empty());

        // A served-from-interface root's bytes must decode.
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
                inline_mir: baml_bcu::InlineMirSection::default(),
                quote_files: Vec::new(),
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

    /// `user` is no language rule: it is refused only while the codec maps that
    /// spelling onto the artifact's own package, which would fuse a dependency
    /// called `user` with the package that depends on it. When this fails, the
    /// codec no longer does: delete `USER` in `baml_parser::names` and this test.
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
        // The prelude already reaches `baml`; a declared edge may not reuse
        // a stdlib name, nor a source-level qualifier. `user` is refused for
        // a reason that is not a language rule and will not last: the wire
        // still reads that spelling as the artifact's own package, so an edge
        // carrying it would fuse a dependency's declarations into the
        // emitting package. See `baml_parser::names`.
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
        // Every non-stdlib root gets the prelude, in stdlib table order.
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

    /// Revived inputs retain their identities and restore fresh-root compilation defaults.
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

        // Re-adding at the same path revives the root; re-adding the file
        // revives the file and re-points it at the revived root.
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
        // In path order, whatever order they were listed in.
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
        // Where it is has not changed; where it is in its package has.
        assert_eq!(moved.path(&db).as_str(), "a.baml");
        assert_eq!(db.file_location(moved), path);
        assert!(db.root_files(ws).is_empty());
        assert_eq!(db.root_files(dep), vec![moved]);
    }

    /// A root holds its edges in one order, so declaring the same ones in
    /// another is no change, and must not invalidate what was computed.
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
        // One bad path leaves the package as it was.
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

    /// A package is the tree below its root as it is written: what a link
    /// leads to is not in the file's path.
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
        // The dependency keeps the file the workspace links to.
        assert_eq!(db.root_files(dep), vec![own]);
        assert_eq!(db.get_file(&at("dep/d.baml")), Some(own));
        assert_ne!(db.get_file(&at("ws/dep/d.baml")), Some(own));
        assert!(db.get_file(&at("ws/out/o.baml")).is_some());
        // Spelled through the workspace, the file is the workspace's, as any
        // lookup of that path finds.
        assert!(
            db.add_or_update_file_in(dep, &at("ws/dep/new.baml"), "")
                .is_err()
        );
    }

    /// A path within the package names the same file as its location, and two
    /// packages can each have a file of one name.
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

    /// A root is one package however its directory is spelled.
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
        // Neither file exists: an editor's unsaved buffer.
        let file = db
            .add_or_update_file_in(root, &at("alias/a/new.baml"), "")
            .unwrap();
        assert_eq!(file.path(&db).as_str(), "a/new.baml");
        assert_eq!(db.get_file(&at("real/a/new.baml")), Some(file));
        assert_eq!(db.get_file(&at("alias/a/new.baml")), Some(file));
        assert_eq!(db.source_root_for_path(&at("alias/other.baml")), Some(root));
    }
    /// Interfaces nothing has checked are refused with an error, not a panic,
    /// when one is not an interface at all.
    #[test]
    fn a_standard_library_that_does_not_decode_is_an_error() {
        let interfaces: BTreeMap<String, Vec<u8>> = stdlib_layout()
            .packages
            .iter()
            .map(|package| (package.name.to_owned(), b"not an interface".to_vec()))
            .collect();
        let error = ProjectDatabase::new()
            .try_ensure_precompiled_stdlib(&interfaces)
            .expect_err("the bytes are no interface");
        assert!(error.contains("cannot install"), "{error}");
    }
}
