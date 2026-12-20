//! One package compiled from one value.
//!
//! [`UnitInput`] is everything a package's `.bmeta` and `.bcu` may depend on,
//! besides the compiler itself: its sources, what its manifest claims, and the
//! interface of every package its compile can read. [`compile_unit`] builds a
//! new database from that value alone, so nothing a longer-lived database
//! holds can reach the output, and [`UnitInput::key`] hashes the same value,
//! so an input the compile reads is an input the key covers.
//!
//! A dependency is known by its interface only. The language's own packages
//! arrive the same way as any other, as interfaces.
//!
//! # Two graphs
//!
//! A [`FullGraph`] is the packages as whoever resolved them knows them: every
//! package under that caller's own identity for it, with every edge it
//! declares. A [`SparseGraph`] is the part of one a compile can read, which
//! is the part the key covers: a dependency's edge is in it only when that
//! dependency's interface passes a declaration on through the edge. Which
//! edges those are is read from each `.bmeta`. Where they lead is not, and is
//! taken from the full graph: two packages with one interface are two
//! packages, and only the graph says whether two edges meet at one.

use std::{collections::BTreeMap, fmt::Display, path::PathBuf};

use baml_base::{
    Dependency, LangPackage, Name, PackageClaim, SourcePath, SourceRoot, SourceRootKind,
};
use baml_bcu::{BcuMeta, mir::OptLevel};
pub use baml_type::dynamic_compile::UnitDiagnostic;
use baml_type::{
    dynamic_compile::{
        DiagnosticAnnotation, DiagnosticHighlight, DiagnosticRelatedInfo, DiagnosticSeverity,
    },
    wire::{DepSlot, Dependencies, InterfaceCheck, Locator},
};
use borsh::{BorshDeserialize, BorshSerialize};
use sha2::{Digest as _, Sha256};

use crate::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRootSpec};

/// Where the compiled package's files are placed in the database. No output
/// holds it: a file is known to the compiler by its [`SourcePath`].
const UNIT_ROOT: &str = "<unit>";
const MOUNT_PREFIX: &str = "<builtin>/mounts";

/// What an edge leads to, with a package named by `Id`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub enum Target<Id> {
    /// One of the language's packages.
    Language(LangPackage),
    Package(Id),
}

/// One package of a [`FullGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullPackage<Id> {
    /// Its `.bmeta`, as stored.
    pub interface: Vec<u8>,
    /// Every edge it declares, by name.
    pub edges: BTreeMap<String, Target<Id>>,
}

/// The packages of a build, as their resolver knows them.
///
/// `Id` is the resolver's identity for a package, whatever that is: a lock
/// file's entry, a running program's package, a database's root. One graph
/// serves the compile of every package of the build, each taking the part
/// its own edges lead to ([`Self::sparse`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullGraph<Id> {
    pub packages: BTreeMap<Id, FullPackage<Id>>,
}

impl<Id> Default for FullGraph<Id> {
    fn default() -> Self {
        Self {
            packages: BTreeMap::new(),
        }
    }
}

/// The part of a [`FullGraph`] a compile can read, in its one form: two
/// graphs a compile cannot tell apart are equal.
///
/// It is the table an artifact stores of its own dependencies
/// ([`Dependencies`]), before the compile: the compiled package's every edge,
/// where an artifact's holds the ones it used. A dependency's entry holds the
/// edges its interface passes on, and each leads to a package with the
/// interface that dependency was compiled against. The order is the one
/// every table has ([`Dependencies::arrange`]), and every entry is reached.
///
/// It does not decode on its own: the only one there is came from
/// [`FullGraph::sparse`].
#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize)]
pub struct SparseGraph {
    aliases: BTreeMap<String, LangPackage>,
    table: Dependencies,
    interfaces: Vec<Vec<u8>>,
}

/// Why a [`FullGraph`] holds no [`SparseGraph`]. A package is shown as its
/// identity prints.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidGraph {
    #[error("edge `{edge}` leads to package {target}, which the graph does not hold")]
    NoSuchPackage { edge: String, target: String },
    #[error("edge `{0}` has a name that every package already gives a meaning")]
    ShadowsLanguagePackage(String),
    #[error("the interface of package {package} is not a `.bmeta`: {reason}")]
    Interface { package: String, reason: String },
    #[error("package {package} was not compiled against these packages: {reason}")]
    Unbound { package: String, reason: String },
}

/// A package the walk of a [`FullGraph`] has met.
struct Met<'a, Id> {
    id: &'a Id,
    package: &'a FullPackage<Id>,
    meta: BcuMeta,
}

/// A breadth-first walk of a [`FullGraph`], so far.
struct Walk<'a, Id> {
    graph: &'a FullGraph<Id>,
    slot_of: BTreeMap<&'a Id, DepSlot>,
    /// Entry `k` of `table` is `met[k]`.
    met: Vec<Met<'a, Id>>,
    table: Dependencies,
}

impl<Id: Ord + Display> Walk<'_, Id> {
    /// The slot of the package `edge` leads to, met now if it was not.
    fn meet(&mut self, edge: &str, id: &Id) -> Result<DepSlot, InvalidGraph> {
        let Some((id, package)) = self.graph.packages.get_key_value(id) else {
            return Err(InvalidGraph::NoSuchPackage {
                edge: edge.to_owned(),
                target: id.to_string(),
            });
        };
        if let Some(&slot) = self.slot_of.get(id) {
            return Ok(slot);
        }
        let meta = BcuMeta::decode_artifact(&package.interface).map_err(|err| {
            InvalidGraph::Interface {
                package: id.to_string(),
                reason: err.to_string(),
            }
        })?;
        let slot = self.table.add_package(meta.payload_digest());
        self.slot_of.insert(id, slot);
        self.met.push(Met { id, package, meta });
        Ok(slot)
    }
}

impl<Id: Ord + Clone + Display> FullGraph<Id> {
    /// The part of this graph the compile of a package with `edges` can
    /// read, and the identity here of each of its packages, in the order of
    /// [`SparseGraph::interfaces`].
    ///
    /// # Errors
    ///
    /// [`InvalidGraph`] when the packages a compile would read are not all
    /// here, or are not the ones their dependents were compiled against.
    pub fn sparse(
        &self,
        edges: &BTreeMap<String, Target<Id>>,
    ) -> Result<(SparseGraph, Vec<Id>), InvalidGraph> {
        let mut walk = Walk {
            graph: self,
            slot_of: BTreeMap::new(),
            met: Vec::new(),
            table: Dependencies::default(),
        };

        // Every package reaches each of the language's packages under that
        // package's own name, so such an edge says nothing and is left out;
        // no other edge may take one of those names.
        let mut aliases: BTreeMap<String, LangPackage> = BTreeMap::new();
        for (edge, target) in edges {
            if matches!(target, Target::Language(lang) if lang.manifest_name() == edge) {
                continue;
            }
            if matches!(edge.as_str(), "root" | "env")
                || LangPackage::from_manifest_name(edge).is_some()
            {
                return Err(InvalidGraph::ShadowsLanguagePackage(edge.clone()));
            }
            match target {
                Target::Language(lang) => {
                    aliases.insert(edge.clone(), *lang);
                }
                Target::Package(id) => {
                    let to = walk.meet(edge, id)?;
                    walk.table.link(DepSlot::SELF, Name::new(edge.as_str()), to);
                }
            }
        }

        // A package's edges are the ones its own table left it by.
        let mut at = 0;
        while at < walk.met.len() {
            let package = walk.met[at].package;
            let passed_on: Vec<Name> = walk.met[at]
                .meta
                .dependencies
                .own
                .iter()
                .map(|edge| edge.name.clone())
                .collect();
            for edge in passed_on {
                // An edge that leads nowhere is left for the bind below.
                if let Some(Target::Package(to)) = package.edges.get(edge.as_str()) {
                    let to = walk.meet(edge.as_str(), to)?;
                    walk.table.link(DepSlot::of_dependency_index(at), edge, to);
                }
            }
            at += 1;
        }

        let Walk { met, mut table, .. } = walk;
        let new_index = table.arrange();
        let mut met: Vec<(usize, Met<'_, Id>)> = new_index.into_iter().zip(met).collect();
        met.sort_by_key(|(new, _)| *new);
        let graph = SparseGraph {
            aliases,
            table,
            interfaces: met
                .iter()
                .map(|(_, met)| met.package.interface.clone())
                .collect(),
        };

        // Each package was compiled against a set of packages, which its
        // table records: where its edges led, which of them met, and the
        // interface of each. These packages must be that set.
        for (index, met) in &met {
            let slot = Target::Package(DepSlot::of_dependency_index(*index));
            baml_type::wire::bind(&graph, slot, &met.meta.dependencies).map_err(|err| {
                InvalidGraph::Unbound {
                    package: met.id.to_string(),
                    reason: err.to_string(),
                }
            })?;
        }
        let ids = met.into_iter().map(|(_, met)| met.id.clone()).collect();
        Ok((graph, ids))
    }
}

impl baml_type::wire::PackageGraph for SparseGraph {
    type Package = Target<DepSlot>;

    fn language(&self, language: LangPackage) -> Option<Self::Package> {
        Some(Target::Language(language))
    }

    fn edge(&self, from: Self::Package, edge: &Name) -> Option<Self::Package> {
        match from {
            Target::Language(_) => None,
            Target::Package(slot) => self
                .table
                .edges_of(slot)
                .iter()
                .find(|held| &held.name == edge)
                .map(|held| Target::Package(held.to)),
        }
    }

    fn interface(&self, package: Self::Package) -> InterfaceCheck {
        match package {
            Target::Language(_) => InterfaceCheck::Unstored,
            Target::Package(slot) => self
                .table
                .get(slot)
                .and_then(Locator::digest)
                .map_or(InterfaceCheck::Missing, InterfaceCheck::Digest),
        }
    }
}

impl SparseGraph {
    /// The compiled package's edges that lead to a package of the language
    /// under another name than its own.
    #[must_use]
    pub fn aliases(&self) -> &BTreeMap<String, LangPackage> {
        &self.aliases
    }

    /// The compiled package's edges and the packages they lead to, as the
    /// table an artifact stores. It holds no language package.
    #[must_use]
    pub fn table(&self) -> &Dependencies {
        &self.table
    }

    /// The `.bmeta` of each entry of [`Self::table`], as stored.
    #[must_use]
    pub fn interfaces(&self) -> &[Vec<u8>] {
        &self.interfaces
    }

    /// The edges of `slot`'s package, each with the entry it leads to.
    pub fn edges_of(&self, slot: DepSlot) -> impl Iterator<Item = (&Name, usize)> {
        self.table.edges_of(slot).iter().map(|edge| {
            let to = edge
                .to
                .dependency_index()
                .unwrap_or_else(|| unreachable!("no edge leads to the compiled package"));
            (&edge.name, to)
        })
    }
}

/// The switches of a unit's compile. Each is part of the input, and so of
/// the key: the compile reads none from its process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct UnitFlags {
    /// Leave the package's `test` blocks out of the unit.
    pub exclude_tests: bool,
    /// Go on past MIR the verifier refuses. The unit can then be wrong, and
    /// its key is not the key of the unit compiled without this.
    pub unsafe_compilation: bool,
}

/// What [`UnitInput::new`] takes.
#[derive(Debug, Clone, Default)]
pub struct UnitParts {
    pub claim: PackageClaim,
    pub flags: UnitFlags,
    /// The package's files. An input holds each with its line breaks as the
    /// compiler reads them (`\n`), and a diagnostic's offsets are into that
    /// text ([`UnitInput::files`]).
    pub files: BTreeMap<SourcePath, String>,
    /// The `.bmeta` of every package of the language.
    pub language: BTreeMap<LangPackage, Vec<u8>>,
    pub graph: SparseGraph,
}

/// The whole input of one package's compile, in its one form: two inputs that
/// mean the same compile are equal and encode to the same bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitInput(Wire);

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize)]
struct Wire {
    claim: PackageClaim,
    flags: UnitFlags,
    files: BTreeMap<String, String>,
    language: BTreeMap<LangPackage, Vec<u8>>,
    graph: SparseGraph,
}

/// What bytes decode to, field for field a [`Wire`]: nothing about it is
/// checked yet.
#[derive(BorshDeserialize)]
struct UncheckedWire {
    claim: PackageClaim,
    flags: UnitFlags,
    files: BTreeMap<String, String>,
    language: BTreeMap<LangPackage, Vec<u8>>,
    graph: UncheckedGraph,
}

/// The fields of a [`SparseGraph`] as bytes spell them, which may be any
/// graph.
#[derive(BorshDeserialize)]
struct UncheckedGraph {
    aliases: BTreeMap<String, LangPackage>,
    table: Dependencies,
    interfaces: Vec<Vec<u8>>,
}

impl UncheckedGraph {
    /// The compiled package's own edges, each package named by its entry.
    fn own_edges(&self) -> BTreeMap<String, Target<u32>> {
        let aliases = self
            .aliases
            .iter()
            .map(|(edge, lang)| (edge.clone(), Target::Language(*lang)));
        let packages = self.table.own.iter().map(|edge| {
            let to = edge.to.0.wrapping_sub(1);
            (edge.name.to_string(), Target::Package(to))
        });
        aliases.chain(packages).collect()
    }

    /// This graph as a full one, each package named by its entry. Nothing
    /// here assumes the graph is well formed.
    fn full(&self) -> FullGraph<u32> {
        FullGraph {
            packages: (0u32..)
                .zip(&self.interfaces)
                .map(|(index, interface)| {
                    let edges = self
                        .table
                        .edges_of(DepSlot(index + 1))
                        .iter()
                        .map(|edge| {
                            let to = Target::Package(edge.to.0.wrapping_sub(1));
                            (edge.name.to_string(), to)
                        })
                        .collect();
                    let interface = interface.clone();
                    (index, FullPackage { interface, edges })
                })
                .collect(),
        }
    }
}

/// Why a value is not a [`UnitInput`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidUnitInput {
    #[error("the interface of language package `{0}` is missing")]
    MissingLanguagePackage(&'static str),
    #[error("edge `{edge}` names language package `{package}`, which the input does not hold")]
    UnknownLanguagePackage { edge: String, package: &'static str },
    #[error("{0}")]
    Graph(#[from] InvalidGraph),
    #[error("{0}")]
    Path(#[from] baml_base::InvalidSourcePath),
    #[error("the bytes are not an encoded unit input: {0}")]
    Encoding(String),
    #[error("the bytes are an input that is not in its one form")]
    NotCanonical,
}

impl UnitInput {
    /// The input of `parts`.
    ///
    /// # Errors
    ///
    /// [`InvalidUnitInput`] when `parts` lacks a package of the language.
    pub fn new(parts: UnitParts) -> Result<Self, InvalidUnitInput> {
        let UnitParts {
            claim,
            flags,
            files,
            language,
            graph,
        } = parts;
        for package in &crate::db::stdlib_layout().packages {
            let held = LangPackage::from_manifest_name(package.name)
                .is_some_and(|lang| language.contains_key(&lang));
            if !held {
                return Err(InvalidUnitInput::MissingLanguagePackage(package.name));
            }
        }
        for (edge, lang) in &graph.aliases {
            if !language.contains_key(lang) {
                return Err(InvalidUnitInput::UnknownLanguagePackage {
                    edge: edge.clone(),
                    package: lang.manifest_name(),
                });
            }
        }
        Ok(Self(Wire {
            claim,
            flags,
            files: files
                .into_iter()
                .map(|(path, text)| {
                    let text = crate::db::normalize_newlines(&text).into_owned();
                    (path.as_str().to_owned(), text)
                })
                .collect(),
            language,
            graph,
        }))
    }

    /// The input's one encoding.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        borsh::to_vec(&self.0).unwrap_or_else(|err| unreachable!("a Vec takes every write: {err}"))
    }

    /// The input `bytes` encode.
    ///
    /// # Errors
    ///
    /// [`InvalidUnitInput`] when `bytes` are not what [`Self::encode`] gives
    /// for a valid input.
    pub fn decode(bytes: &[u8]) -> Result<Self, InvalidUnitInput> {
        let UncheckedWire {
            claim,
            flags,
            files,
            language,
            graph,
        } = borsh::from_slice(bytes).map_err(|err| InvalidUnitInput::Encoding(err.to_string()))?;
        // The bytes may hold any graph; an input holds only what
        // `FullGraph::sparse` gives. Encoding the result again, below, shows
        // whether the bytes spelled that graph.
        let (sparse, _) = graph.full().sparse(&graph.own_edges())?;
        let input = Self::new(UnitParts {
            claim,
            flags,
            files: files
                .into_iter()
                .map(|(path, text)| Ok((SourcePath::new(path)?, text)))
                .collect::<Result<_, InvalidUnitInput>>()?,
            language,
            graph: sparse,
        })?;
        if input.encode() != bytes {
            return Err(InvalidUnitInput::NotCanonical);
        }
        Ok(input)
    }

    /// What names this compile: the hash of the input and of the compiler
    /// build that reads it.
    #[must_use]
    pub fn key(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(b"baml-unit-input-v1\0");
        let compiler = baml_artifact::BUILD_FINGERPRINT.as_bytes();
        hasher.update((compiler.len() as u64).to_le_bytes());
        hasher.update(compiler);
        hasher.update(self.encode());
        hasher.finalize().into()
    }

    #[must_use]
    pub fn flags(&self) -> UnitFlags {
        self.0.flags
    }

    #[must_use]
    pub fn claim(&self) -> &PackageClaim {
        &self.0.claim
    }

    /// Each file's path and its text as the compiler reads it, which is what
    /// the offsets of a diagnostic count in.
    pub fn files(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
    }

    /// The packages its compile can read.
    #[must_use]
    pub fn graph(&self) -> &SparseGraph {
        &self.0.graph
    }

    /// The `.bmeta` of every package of the language.
    #[must_use]
    pub fn language(&self) -> &BTreeMap<LangPackage, Vec<u8>> {
        &self.0.language
    }
}

/// An error of the input's dependencies, which no source location has.
pub(crate) fn mount_error(message: impl Into<String>) -> UnitDiagnostic {
    UnitDiagnostic::error("E_RUNTIME_MOUNT", message)
}

/// The `.bmeta` of every package of the language, made from its sources: what
/// a caller with no stored ones gives as [`UnitParts::language`].
#[must_use]
pub fn language_interfaces() -> BTreeMap<LangPackage, Vec<u8>> {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    crate::stdlib_prefix::stdlib_interfaces(&db)
        .into_iter()
        .map(|(name, raw)| {
            let lang = LangPackage::from_manifest_name(&name)
                .unwrap_or_else(|| unreachable!("`{name}` is a package of the language"));
            let meta: BcuMeta = borsh::from_slice(&raw)
                .unwrap_or_else(|err| unreachable!("the compiler wrote it: {err}"));
            let interface = meta
                .encode_artifact()
                .unwrap_or_else(|err| unreachable!("an interface encodes: {err}"));
            (lang, interface)
        })
        .collect()
}

/// A unit's two artifacts, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitOutput {
    pub bmeta: Vec<u8>,
    pub bcu: Vec<u8>,
    pub warnings: Vec<UnitDiagnostic>,
}

/// A database that holds one [`UnitInput`] and nothing else.
pub(crate) struct LoadedUnit {
    pub(crate) db: ProjectDatabase,
    /// The compiled package.
    pub(crate) root: SourceRoot,
    /// The interface of each of the language's packages.
    pub(crate) language: BTreeMap<LangPackage, BcuMeta>,
}

impl LoadedUnit {
    /// A new database holding `input`. `hot_swap` is not part of a unit's
    /// input, as it changes nothing before optimization; it is for a caller
    /// that goes on to optimize what it loaded.
    pub(crate) fn new(input: &UnitInput, hot_swap: bool) -> Result<Self, Vec<UnitDiagnostic>> {
        let wire = &input.0;
        let mut language = BTreeMap::new();
        let mut raw = BTreeMap::new();
        for (&lang, bytes) in &wire.language {
            let name = lang.manifest_name();
            let meta = BcuMeta::decode_artifact(bytes).map_err(|err| {
                vec![mount_error(format!(
                    "invalid interface for `{name}`: {err}"
                ))]
            })?;
            raw.insert(
                name.to_owned(),
                borsh::to_vec(&meta)
                    .unwrap_or_else(|err| unreachable!("a Vec takes every write: {err}")),
            );
            language.insert(lang, meta);
        }
        let mut db = ProjectDatabase::new();
        db.set_compiler_flags(baml_compiler2_mir::CompilerFlags {
            hot_swap,
            unsafe_compilation: wire.flags.unsafe_compilation,
        });
        db.try_ensure_precompiled_stdlib(&raw)
            .map_err(|error| vec![mount_error(error)])?;
        let language_root = |db: &ProjectDatabase, lang: LangPackage| {
            db.source_roots()
                .into_iter()
                .find(|root| {
                    root.kind(db) == SourceRootKind::Stdlib
                        && root.self_name(db).as_deref() == Some(lang.manifest_name())
                })
                .unwrap_or_else(|| unreachable!("the input holds every package of the language"))
        };

        let graph = &wire.graph;
        let mut roots: Vec<Option<SourceRoot>> = vec![None; graph.interfaces.len()];
        let dependencies = |roots: &[Option<SourceRoot>], slot: DepSlot| {
            graph
                .edges_of(slot)
                .map(|(edge, to)| Dependency {
                    name: edge.clone(),
                    root: roots[to]
                        .unwrap_or_else(|| unreachable!("a package is mounted after its edges")),
                })
                .collect::<Vec<_>>()
        };
        // A package is mounted after the ones its edges lead to. Each entry
        // records the digest of those, so no edge leads back and every pass
        // mounts one more.
        while let Some(slot) = (0..roots.len()).find(|&slot| {
            let mut edges = graph.edges_of(DepSlot::of_dependency_index(slot));
            roots[slot].is_none() && edges.all(|(_, to)| roots[to].is_some())
        }) {
            let interface = &graph.interfaces[slot];
            let meta = BcuMeta::decode_artifact(interface)
                .unwrap_or_else(|err| unreachable!("`FullGraph::sparse` decoded it: {err}"));
            let name = meta.claimed.name.unwrap_or_else(|| format!("pkg_{slot}"));
            let edges = dependencies(&roots, DepSlot::of_dependency_index(slot));
            let root = db
                .add_source_root(
                    SourceRootSpec::new(format!("{MOUNT_PREFIX}/{slot}"), SourceRootKind::Dynamic)
                        .named(Name::new(name.as_str()))
                        .depending_on(edges)
                        .served_from(interface.clone()),
                )
                .map_err(|err| vec![mount_error(format!("cannot mount `{name}`: {err}"))])?;
            roots[slot] = Some(root);
        }
        debug_assert!(roots.iter().all(Option::is_some), "every package mounts");
        let mut edges = dependencies(&roots, DepSlot::SELF);
        edges.extend(graph.aliases.iter().map(|(edge, lang)| Dependency {
            name: Name::new(edge.as_str()),
            root: language_root(&db, *lang),
        }));

        let mut spec = SourceRootSpec::new(UNIT_ROOT, SourceRootKind::Workspace)
            .claiming(wire.claim.clone())
            .depending_on(edges);
        if let Some(name) = &wire.claim.identity.name {
            spec = spec.named(Name::new(name.as_str()));
        }
        let root = db
            .add_source_root(spec)
            .map_err(|err| vec![mount_error(format!("cannot create the package: {err}"))])?;
        db.set_root_exclude_tests(root, wire.flags.exclude_tests);
        let files: Vec<(PathBuf, &str)> = wire
            .files
            .iter()
            .map(|(path, text)| (PathBuf::from(UNIT_ROOT).join(path), text.as_str()))
            .collect();
        db.add_or_update_files_in(
            root,
            files.iter().map(|(path, text)| (path.as_path(), *text)),
        )
        .unwrap_or_else(|err| unreachable!("`UnitInput::new` parsed the path: {err}"));
        Ok(Self { db, root, language })
    }

    /// The compiled package checked, with its diagnostics as data.
    pub(crate) fn check(
        &self,
    ) -> (
        Result<CheckedWorld<'_>, crate::WorldHasErrors>,
        Vec<UnitDiagnostic>,
    ) {
        let collected = ProjectDiagnostics::collect(&self.db);
        // A span as a file and a byte range within it. The file is spelled as
        // artifacts spell it, which is its place in its package: where the
        // database keeps it depends on the folder the process runs in.
        let place = |span: baml_base::Span| -> Option<(String, u32, u32)> {
            let file = self.db.get_file(self.db.file_id_to_path(span.file_id)?)?;
            let file = baml_compiler2_hir::file_package::artifact_source_path(&self.db, file);
            Some((file, span.range.start().into(), span.range.end().into()))
        };
        let diagnostics = collected
            .iter()
            .map(|diagnostic| {
                let (file, start, end) = match diagnostic.primary_span() {
                    Some(span) => match place(span) {
                        Some((file, start, end)) => (Some(file), Some(start), Some(end)),
                        None => (
                            None,
                            Some(span.range.start().into()),
                            Some(span.range.end().into()),
                        ),
                    },
                    None => (None, None, None),
                };
                let annotations = diagnostic
                    .annotations
                    .iter()
                    .filter_map(|annotation| {
                        let (file, start, end) = place(annotation.span)?;
                        let message = annotation.message.clone();
                        Some(DiagnosticAnnotation {
                            file: Some(file),
                            start,
                            end,
                            message_highlights: message.as_deref().map_or_else(Vec::new, |text| {
                                highlights(text, &annotation.message_highlights)
                            }),
                            message,
                            is_primary: annotation.is_primary,
                        })
                    })
                    .collect();
                let related_info = diagnostic
                    .related_info
                    .iter()
                    .filter_map(|related| {
                        let range = related.span.range;
                        let (file, start, end) = place(related.span).or_else(|| {
                            let file = related.file_path.clone()?;
                            Some((file, range.start().into(), range.end().into()))
                        })?;
                        Some(DiagnosticRelatedInfo {
                            file: Some(file),
                            start,
                            end,
                            message: related.message.clone(),
                            message_highlights: highlights(
                                &related.message,
                                &related.message_highlights,
                            ),
                            file_path: related.file_path.clone(),
                        })
                    })
                    .collect();
                UnitDiagnostic {
                    code: diagnostic.code().to_owned(),
                    message: diagnostic.message_with_primary_label().into_owned(),
                    title: Some(diagnostic.message.clone()),
                    phase: Some(
                        match diagnostic.phase {
                            baml_compiler_diagnostics::DiagnosticPhase::Parse => "parse",
                            baml_compiler_diagnostics::DiagnosticPhase::Hir => "hir",
                            baml_compiler_diagnostics::DiagnosticPhase::Validation => "validation",
                            baml_compiler_diagnostics::DiagnosticPhase::Type => "type",
                        }
                        .to_owned(),
                    ),
                    primary_label: diagnostic
                        .annotations
                        .iter()
                        .find(|annotation| annotation.is_primary)
                        .and_then(|annotation| annotation.message.clone()),
                    file,
                    start,
                    end,
                    severity: match diagnostic.severity {
                        baml_compiler_diagnostics::Severity::Error => DiagnosticSeverity::Error,
                        baml_compiler_diagnostics::Severity::Warning => DiagnosticSeverity::Warning,
                        baml_compiler_diagnostics::Severity::Info => DiagnosticSeverity::Info,
                    },
                    message_highlights: highlights(
                        &diagnostic.message,
                        &diagnostic.message_highlights,
                    ),
                    annotations,
                    related_info,
                }
            })
            .collect();
        (CheckedWorld::check(&collected, self.root), diagnostics)
    }
}

/// The styled ranges of `text`, as data. One that does not lie on character
/// boundaries of `text` is left out.
fn highlights(
    text: &str,
    highlights: &[baml_compiler_diagnostics::DiagnosticMessageHighlight],
) -> Vec<DiagnosticHighlight> {
    use baml_compiler_diagnostics::{DiagnosticIdentifierKind, DiagnosticMessageKind};
    highlights
        .iter()
        .filter(|highlight| {
            let (start, end) = (highlight.start as usize, highlight.end as usize);
            start <= end
                && end <= text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(end)
        })
        .map(|highlight| DiagnosticHighlight {
            start: highlight.start,
            end: highlight.end,
            kind: match highlight.kind {
                DiagnosticMessageKind::Identifier(kind) => match kind {
                    DiagnosticIdentifierKind::Type => "identifier.type",
                    DiagnosticIdentifierKind::Function => "identifier.function",
                    DiagnosticIdentifierKind::Field => "identifier.field",
                    DiagnosticIdentifierKind::Variable => "identifier.variable",
                    DiagnosticIdentifierKind::EnumVariant => "identifier.enum_variant",
                    DiagnosticIdentifierKind::Attribute => "identifier.attribute",
                },
                DiagnosticMessageKind::TypeExpression => "type_expression",
                DiagnosticMessageKind::Code => "code",
            }
            .to_owned(),
        })
        .collect()
}

/// Compile the package of `input` to its `.bmeta` and `.bcu`.
///
/// The output is a function of `input` and of the compiler build: the compile
/// runs in a database made for it and reads nothing else.
///
/// # Errors
///
/// The compile's diagnostics, when one is an error.
pub fn compile_unit(input: &UnitInput) -> Result<UnitOutput, Vec<UnitDiagnostic>> {
    let unit = LoadedUnit::new(input, false)?;
    let (world, diagnostics) = unit.check();
    let Ok(world) = world else {
        return Err(diagnostics);
    };
    let failed =
        |what: &str, err: &dyn std::fmt::Display| vec![mount_error(format!("{what}: {err}"))];
    let bmeta = world
        .export_interface()
        .encode_artifact()
        .map_err(|err| failed("cannot encode the interface", &err))?;
    let bcu = baml_compiler2_mir::lower_package_local(&unit.db, unit.root, OptLevel::Zero)
        .as_deref()
        .map_err(|err| failed("MIR lowering failed", err))?
        .encode_artifact()
        .map_err(|err| failed("cannot encode the unit", &err))?;
    Ok(UnitOutput {
        bmeta,
        bcu,
        warnings: diagnostics
            .into_iter()
            .filter(|diagnostic| !diagnostic.is_error())
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;

    fn language() -> BTreeMap<LangPackage, Vec<u8>> {
        static LANGUAGE: OnceLock<BTreeMap<LangPackage, Vec<u8>>> = OnceLock::new();
        LANGUAGE.get_or_init(language_interfaces).clone()
    }

    fn claim(name: &str, version: &str) -> PackageClaim {
        PackageClaim {
            identity: baml_base::ClaimedIdentity {
                name: Some(name.to_owned()),
                ..Default::default()
            },
            version: Some(version.to_owned()),
        }
    }

    fn files(files: &[(&str, &str)]) -> BTreeMap<SourcePath, String> {
        files
            .iter()
            .map(|(path, text)| (SourcePath::new(*path).unwrap(), (*text).to_owned()))
            .collect()
    }

    const LIB: &[(&str, &str)] = &[(
        "sub/point.baml",
        "class Point { x int }\nfunction make_point(x: int) -> Point { Point { x: x } }",
    )];
    const APP: &[(&str, &str)] = &[
        (
            "main.baml",
            "function run() -> int { helper(lib.sub.make_point(41)) }",
        ),
        (
            "helper.baml",
            "function helper(p: lib.sub.Point) -> int { p.x + 1 }",
        ),
    ];

    fn lib_input() -> UnitInput {
        UnitInput::new(UnitParts {
            claim: claim("lib", "1.0.0"),
            files: files(LIB),
            language: language(),
            ..UnitParts::default()
        })
        .unwrap()
    }

    fn package(interface: &[u8], edges: &[(&str, u32)]) -> FullPackage<u32> {
        FullPackage {
            interface: interface.to_vec(),
            edges: edges
                .iter()
                .map(|(edge, to)| ((*edge).to_owned(), Target::Package(*to)))
                .collect(),
        }
    }

    /// A package's own edges, and the graph they lead into.
    type Around = (BTreeMap<String, Target<u32>>, FullGraph<u32>);

    fn graph(edges: &[(&str, u32)], packages: &[(u32, FullPackage<u32>)]) -> Around {
        let edges = edges
            .iter()
            .map(|(edge, to)| ((*edge).to_owned(), Target::Package(*to)))
            .collect();
        let packages = packages.iter().cloned().collect();
        (edges, FullGraph { packages })
    }

    fn sparse((edges, graph): &Around) -> Result<(SparseGraph, Vec<u32>), InvalidGraph> {
        graph.sparse(edges)
    }

    fn alone() -> Around {
        (BTreeMap::new(), FullGraph::default())
    }

    fn unit(name: &str, sources: &[(&str, &str)], graph: &Around) -> UnitInput {
        UnitInput::new(UnitParts {
            claim: claim(name, "0.1.0"),
            files: files(sources),
            language: language(),
            graph: sparse(graph).expect("the graph is whole").0,
            ..UnitParts::default()
        })
        .unwrap()
    }

    fn compiled(name: &str, sources: &[(&str, &str)], graph: &Around) -> Vec<u8> {
        compile_unit(&unit(name, sources, graph))
            .unwrap_or_else(|errors| panic!("`{name}` does not compile: {errors:#?}"))
            .bmeta
    }

    fn app_graph(lib: &UnitOutput) -> Around {
        graph(&[("lib", 0)], &[(0, package(&lib.bmeta, &[]))])
    }

    /// A package of a project: its name, its files, and its edges, each to
    /// the place of another package of the project.
    type Package<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [(&'a str, u32)]);

    /// Checks that each of `packages` compiled as a unit, from the units
    /// before it, is byte for byte what one build of the project from source
    /// gives for it. The last is the project's own package, which alone has
    /// `aliases` and `exclude_tests`. Gives that package's `.bcu`.
    fn assert_units_are_the_build(
        packages: &[Package<'_>],
        aliases: &[(&str, LangPackage)],
        exclude_tests: bool,
    ) -> Vec<u8> {
        let last = packages.len() - 1;
        let version = "0.1.0";

        let mut units: Vec<UnitOutput> = Vec::new();
        for (at, (name, sources, edges)) in packages.iter().enumerate() {
            let full = FullGraph {
                packages: (0u32..)
                    .zip(&units)
                    .map(|(id, unit)| (id, package(&unit.bmeta, packages[id as usize].2)))
                    .collect(),
            };
            let mut own: BTreeMap<String, Target<u32>> = edges
                .iter()
                .map(|(edge, to)| ((*edge).to_owned(), Target::Package(*to)))
                .collect();
            if at == last {
                let aliases = aliases.iter().copied();
                own.extend(aliases.map(|(edge, lang)| (edge.to_owned(), Target::Language(lang))));
            }
            let input = UnitInput::new(UnitParts {
                claim: claim(name, version),
                flags: UnitFlags {
                    exclude_tests: at == last && exclude_tests,
                    ..UnitFlags::default()
                },
                files: files(sources),
                language: language(),
                graph: full.sparse(&own).expect("the graph is whole").0,
            })
            .unwrap();
            let unit = compile_unit(&input)
                .unwrap_or_else(|errors| panic!("`{name}` does not compile: {errors:#?}"));
            units.push(unit);
        }

        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut roots: Vec<SourceRoot> = Vec::new();
        for (at, (name, sources, edges)) in packages.iter().enumerate() {
            let place = format!("/project/{name}");
            let mut dependencies: Vec<Dependency> = edges
                .iter()
                .map(|(edge, to)| Dependency {
                    name: Name::new(*edge),
                    root: roots[*to as usize],
                })
                .collect();
            let spec = if at == last {
                dependencies.extend(aliases.iter().map(|(edge, lang)| {
                    Dependency {
                        name: Name::new(*edge),
                        root: db
                            .source_roots()
                            .into_iter()
                            .find(|root| {
                                root.kind(&db) == SourceRootKind::Stdlib
                                    && root.self_name(&db).as_deref() == Some(lang.manifest_name())
                            })
                            .unwrap(),
                    }
                }));
                // BUG: `baml build` leaves the project's own package unnamed, so
                // `__PACKAGE_NAME__` there is `user` where the same package
                // compiled as a dependency, or as a unit, gives its claimed
                // name. Named here so that both sides compile one package.
                SourceRootSpec::new(&place, SourceRootKind::Workspace).named(Name::new(*name))
            } else {
                SourceRootSpec::new(&place, SourceRootKind::Dependency).named(Name::new(*name))
            };
            let root = db
                .add_source_root(
                    spec.claiming(claim(name, version))
                        .depending_on(dependencies),
                )
                .unwrap();
            for (path, text) in *sources {
                db.add_or_update_file_in(root, &PathBuf::from(&place).join(path), text)
                    .unwrap();
            }
            roots.push(root);
        }
        db.set_root_exclude_tests(roots[last], exclude_tests);
        let built = CheckedWorld::collect(&db, roots[last])
            .expect("the project checks")
            .serialize()
            .expect("the project serializes");
        for (at, (name, ..)) in packages.iter().enumerate() {
            let artifacts = if at == last {
                &built.packages[built.root.as_usize()].artifacts
            } else {
                let named = built
                    .packages
                    .iter()
                    .find(|package| package.display_name.as_str() == *name);
                &named.unwrap().artifacts
            };
            assert!(
                units[at].bmeta == artifacts.bmeta,
                "`{name}`: `.bmeta` differs"
            );
            assert!(units[at].bcu == artifacts.bcu, "`{name}`: `.bcu` differs");
        }
        units.pop().unwrap().bcu
    }

    /// A unit compiled from its input alone is, byte for byte, what a build
    /// of the whole project from source gives for that package.
    #[test]
    fn a_unit_is_what_the_project_build_gives() {
        assert_units_are_the_build(
            &[("lib", LIB, &[]), ("app", APP, &[("lib", 0)])],
            &[],
            false,
        );
    }

    /// The same where a package reaches another through two others.
    #[test]
    fn a_unit_over_a_shared_package_is_what_the_build_gives() {
        assert_units_are_the_build(
            &[
                ("d", D, &[]),
                ("b", B, &[("d", 0)]),
                ("c", C, &[("d", 0)]),
                ("a", A, &[("b", 1), ("c", 2)]),
            ],
            &[],
            false,
        );
    }

    /// The same with the package's tests left out, which changes its unit.
    #[test]
    fn a_unit_without_its_tests_is_what_the_build_gives() {
        const TESTED: &[(&str, &str)] = &[(
            "app.baml",
            "function run() -> int { 42 }\ntest \"run gives 42\" { assert.equal(run(), 42); }",
        )];
        let with = assert_units_are_the_build(&[("app", TESTED, &[])], &[], false);
        let without = assert_units_are_the_build(&[("app", TESTED, &[])], &[], true);
        assert!(with != without, "leaving the tests out changes the unit");
    }

    /// The same where the package reaches a package of the language under a
    /// name of its own choosing.
    #[test]
    fn a_unit_with_an_aliased_language_package_is_what_the_build_gives() {
        const LOGS: &[(&str, &str)] = &[(
            "app.baml",
            "function run() -> int { logger.info(\"ran\"); 42 }",
        )];
        assert_units_are_the_build(
            &[("app", LOGS, &[])],
            &[("logger", LangPackage::Log)],
            false,
        );
    }

    const D: &[(&str, &str)] = &[("d.baml", "class Foo { x int }")];
    const B: &[(&str, &str)] = &[(
        "b.baml",
        "function make() -> d.Foo { d.Foo { x: 1 } }\nfunction quiet() -> int { 1 }",
    )];
    const C: &[(&str, &str)] = &[("c.baml", "function take(foo: d.Foo) -> int { foo.x }")];
    const P: &[(&str, &str)] = &[(
        "p.baml",
        "function mk() -> d.Foo { b.make() }\nfunction relay(f: d.Foo) -> int { c.take(f) }",
    )];
    const A: &[(&str, &str)] = &[("a.baml", "function run() -> int { c.take(b.make()) }")];

    /// `b` and `c` over `d`, as interfaces: `(d, b, c)`.
    fn diamond_sides() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let d = compiled("d", D, &alone());
        let over_d = graph(&[("d", 0)], &[(0, package(&d, &[]))]);
        let b = compiled("b", B, &over_d);
        let c = compiled("c", C, &over_d);
        (d, b, c)
    }

    /// Whether two edges lead to one package is the graph's to say, and no
    /// interface's: one `d` under `b` and `c` is a `Foo` both know, and two
    /// packages with `d`'s interface are two classes.
    #[test]
    fn two_packages_with_one_interface_are_two_packages() {
        let (d, b, c) = diamond_sides();
        let one = graph(
            &[("b", 1), ("c", 2)],
            &[
                (1, package(&b, &[("d", 3)])),
                (2, package(&c, &[("d", 3)])),
                (3, package(&d, &[])),
            ],
        );
        let two = graph(
            &[("b", 1), ("c", 2)],
            &[
                (1, package(&b, &[("d", 3)])),
                (2, package(&c, &[("d", 4)])),
                (3, package(&d, &[])),
                (4, package(&d, &[])),
            ],
        );
        assert_eq!(sparse(&one).unwrap().0.interfaces().len(), 3);
        assert_eq!(sparse(&two).unwrap().0.interfaces().len(), 4);
        assert_ne!(unit("a", A, &one).key(), unit("a", A, &two).key());
        compile_unit(&unit("a", A, &one)).expect("one `d` is one `Foo`");
        let errors = compile_unit(&unit("a", A, &two)).expect_err("two `d`s are two `Foo`s");
        assert!(errors.iter().any(UnitDiagnostic::is_error), "{errors:#?}");
    }

    /// The identities a resolver uses, packages nothing reaches, and edges no
    /// interface passes on change neither the graph nor the key.
    #[test]
    fn a_graph_has_one_sparse_form() {
        let (d, b, c) = diamond_sides();
        let one = graph(
            &[("b", 1), ("c", 2)],
            &[
                (1, package(&b, &[("d", 3)])),
                (2, package(&c, &[("d", 3)])),
                (3, package(&d, &[])),
            ],
        );
        // `d` declares an edge its interface does not pass on, `b` one more,
        // another package is in reach of nothing, and every identity differs.
        let other = graph(
            &[("b", 70), ("c", 20)],
            &[
                (5, package(&d, &[("unused", 9)])),
                (9, package(&d, &[])),
                (20, package(&c, &[("d", 5)])),
                (70, package(&b, &[("d", 5), ("inside", 9)])),
                (99, package(&c, &[("d", 9)])),
            ],
        );
        let (reached, ids) = sparse(&other).unwrap();
        assert_eq!(reached, sparse(&one).unwrap().0);
        assert_eq!(ids, vec![70, 20, 5]);
        let (one, other) = (unit("a", A, &one), unit("a", A, &other));
        assert_eq!(one, other);
        assert_eq!(one.key(), other.key());
        assert_eq!(UnitInput::decode(&one.encode()).unwrap(), one);
    }

    /// A package's dependents were compiled against one interface of it, and
    /// a graph that offers another, or none, is refused.
    #[test]
    fn a_graph_holds_what_its_interfaces_were_compiled_against() {
        let (d, b, _) = diamond_sides();
        let other_d = compiled("d", &[("d.baml", "class Foo { y string }")], &alone());
        assert!(matches!(
            sparse(&graph(
                &[("b", 1)],
                &[(1, package(&b, &[("d", 2)])), (2, package(&other_d, &[]))],
            )),
            Err(InvalidGraph::Unbound { package, .. }) if package == "1"
        ));
        assert!(matches!(
            sparse(&graph(&[("b", 1)], &[(1, package(&b, &[])), (2, package(&d, &[]))])),
            Err(InvalidGraph::Unbound { package, .. }) if package == "1"
        ));
        assert!(matches!(
            sparse(&graph(&[("b", 1)], &[(1, package(&b, &[("d", 2)]))])),
            Err(InvalidGraph::NoSuchPackage { edge, .. }) if edge == "d"
        ));
        assert!(matches!(
            sparse(&graph(
                &[("b", 1)],
                &[(1, package(b"not an interface", &[]))]
            )),
            Err(InvalidGraph::Interface { .. })
        ));
        assert_eq!(
            sparse(&graph(&[("ai", 1)], &[(1, package(&d, &[]))])),
            Err(InvalidGraph::ShadowsLanguagePackage("ai".to_owned()))
        );
        // The edge every package has anyway is not part of the graph.
        let mut implied = graph(&[("d", 1)], &[(1, package(&d, &[]))]);
        let plain = sparse(&implied).unwrap();
        implied
            .0
            .insert("ai".to_owned(), Target::Language(LangPackage::Ai));
        assert_eq!(sparse(&implied).unwrap(), plain);
    }

    /// Bytes that decode to a valid input but are not its encoding are
    /// refused, so a key names one byte string.
    #[test]
    fn a_second_spelling_of_an_input_does_not_decode() {
        let lib = compile_unit(&lib_input()).expect("lib compiles");
        let input = unit("app", APP, &app_graph(&lib));
        let mut graph = input.0.graph.clone();
        graph.interfaces.push(graph.interfaces[0].clone());
        graph.table.add_package([0; 32]);
        let unreached = borsh::to_vec(&Wire { graph, ..input.0 }).unwrap();
        assert_eq!(
            UnitInput::decode(&unreached),
            Err(InvalidUnitInput::NotCanonical)
        );
    }

    #[test]
    fn an_input_holds_every_package_of_the_language() {
        let mut missing = language();
        missing.remove(&LangPackage::Baml);
        assert_eq!(
            UnitInput::new(UnitParts {
                language: missing,
                ..UnitParts::default()
            }),
            Err(InvalidUnitInput::MissingLanguagePackage("baml"))
        );
    }

    /// A package compiled where two edges met at one package was compiled
    /// against that, and is refused where they lead to two, though every
    /// interface is the one it read.
    #[test]
    fn a_graph_keeps_the_packages_a_dependent_saw_as_one() {
        let (d, b, c) = diamond_sides();
        let p = compiled(
            "p",
            P,
            &graph(
                &[("b", 1), ("c", 2), ("d", 3)],
                &[
                    (1, package(&b, &[("d", 3)])),
                    (2, package(&c, &[("d", 3)])),
                    (3, package(&d, &[])),
                ],
            ),
        );
        let over = |c_d: u32| {
            graph(
                &[("p", 0)],
                &[
                    (0, package(&p, &[("b", 1), ("c", 2), ("d", 3)])),
                    (1, package(&b, &[("d", 3)])),
                    (2, package(&c, &[("d", c_d)])),
                    (3, package(&d, &[])),
                    (4, package(&d, &[])),
                ],
            )
        };
        sparse(&over(3)).expect("the packages `p` was compiled against");
        assert!(matches!(
            sparse(&over(4)),
            Err(InvalidGraph::Unbound { package, .. }) if package == "0"
        ));
    }

    /// A switch of the compile is part of what names it.
    #[test]
    fn a_flag_is_part_of_the_key() {
        let with = |flags| {
            UnitInput::new(UnitParts {
                flags,
                language: language(),
                ..UnitParts::default()
            })
            .unwrap()
            .key()
        };
        let plain = with(UnitFlags::default());
        let (exclude_tests, unsafe_compilation) = (true, true);
        assert_ne!(
            plain,
            with(UnitFlags {
                exclude_tests,
                ..UnitFlags::default()
            })
        );
        assert_ne!(
            plain,
            with(UnitFlags {
                unsafe_compilation,
                ..UnitFlags::default()
            })
        );
    }
    /// A language interface that decodes but does not bind is an error of the
    /// input, reported like any other.
    #[test]
    fn a_language_interface_that_does_not_bind_is_reported() {
        let mut language = language();
        let mut broken = 0;
        for bytes in language.values_mut() {
            let mut meta = BcuMeta::decode_artifact(bytes).unwrap();
            if meta.dependencies.entries.is_empty() {
                continue;
            }
            meta.dependencies = Dependencies::default();
            *bytes = meta.encode_artifact().unwrap();
            broken += 1;
        }
        assert!(broken > 0, "some language package uses another");
        let input = UnitInput::new(UnitParts {
            claim: claim("lib", "1.0.0"),
            files: files(LIB),
            language,
            graph: FullGraph::<u32>::default()
                .sparse(&BTreeMap::new())
                .unwrap()
                .0,
            ..UnitParts::default()
        })
        .unwrap();
        let Err(errors) = compile_unit(&input) else {
            panic!("the input is refused");
        };
        assert!(
            errors.iter().all(|error| error.code == "E_RUNTIME_MOUNT"),
            "{errors:?}"
        );
    }
    /// Line breaks are spelled one way in an input, so the same package
    /// checked out with another line ending is the same input, and a
    /// diagnostic's offsets are into the text the input holds.
    #[test]
    fn line_endings_are_not_part_of_an_input() {
        let unit = |source: &str| {
            UnitInput::new(UnitParts {
                claim: claim("lib", "1.0.0"),
                files: files(&[("lib.baml", source)]),
                language: language(),
                graph: FullGraph::<u32>::default()
                    .sparse(&BTreeMap::new())
                    .unwrap()
                    .0,
                ..UnitParts::default()
            })
            .unwrap()
        };
        let windows = unit("// one\r\n// two\rfunction broken() -> int { \"no\" }");
        let unix = unit("// one\n// two\nfunction broken() -> int { \"no\" }");
        assert_eq!(windows, unix);
        assert_eq!(windows.key(), unix.key());
        assert_eq!(UnitInput::decode(&windows.encode()).unwrap(), windows);

        let Err(errors) = compile_unit(&windows) else {
            panic!("the package does not compile");
        };
        let (_, text) = windows.files().next().unwrap();
        let error = &errors[0];
        let (start, end) = (error.start.unwrap() as usize, error.end.unwrap() as usize);
        assert_eq!(&text[start..end], "{ \"no\" }", "{error:?}");
    }
}
