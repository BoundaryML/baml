//! Package interface types and resolution context.
//!
//! `PackageInterface` is a fully-resolved typed summary of everything a package
//! exports — classes, enums, type aliases, functions, and throw sets.
//! Dependent packages consume this instead of reaching into raw `ItemTree` /
//! `TypeExpr` data.
//!
//! `PackageResolutionContext` bundles a package's own `PackageItems` with its
//! dependencies' `PackageInterface`s, providing unified lookup methods.

use std::collections::{BTreeMap, BTreeSet};

use baml_base::{Name, SourceFile};
// ── Data types (re-exported from `baml_bcu`) ───────────────────────────────
pub use baml_bcu::{
    BcuMeta, COMPILER_VERSION, ExportedAssociatedType, ExportedClassBody, ExportedEnumVariantAttrs,
    ExportedFieldAttrs, ExportedFunction, ExportedImpl, ExportedImplOrigin, ExportedType,
    ExportedValue, FunctionThrowSets, InlineMirSection, PackageInterface, QuoteFile, ReExport,
    ThrowFact, throw_set_key,
};
use baml_compiler2_ast::BuiltinKind;
use baml_compiler2_hir::{
    contributions::Definition,
    file_package,
    loc::{ClassLoc, EnumLoc, FunctionLoc, InterfaceLoc, TypeAliasLoc},
    package::{
        DependencyTable, PackageItems, PathHead, edge_table, is_precompiled_stdlib,
        is_served_from_interface,
    },
};
use baml_type::{
    DeclName, FunctionParamMode, FunctionParamTy, Head, ParamTy, Ty, WireName,
    wire::{Dependencies, Digest},
};
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    callable::{ExternalCallTarget, ExternalLinkability},
    extern_loc::{ExternFunctionLoc, ExternLetLoc, extern_function_named, mounted_let_named},
    lower::qualify_def,
    render::{Spell, Viewpoint},
};

/// The typed export surface a single file contributes to its package.
///
/// Structural entries are keyed by `Name` with keep-first semantics, exactly
/// mirroring `namespace_items`' `contribs[0]` winner selection *within a file*,
/// so folding these fragments (driven by the resolved `namespace_items`)
/// reproduces the whole-package derivation byte-for-byte.
#[derive(Debug, Clone, PartialEq)]
pub struct FileInterfaceFragment {
    /// The file's namespace path (`file_package(file).namespace_path`).
    pub ns_path: Vec<Name>,
    /// Types this file exports: name -> `ExportedType` (first contribution wins).
    pub types: IndexMap<Name, ExportedType>,
    /// Free functions this file exports: name -> `ExportedFunction` (first wins).
    pub functions: IndexMap<Name, ExportedFunction>,
    /// Top-level bindings this file exports: name -> `ExportedValue` (first
    /// wins).
    pub values: IndexMap<Name, ExportedValue>,
}

/// The only per-file interface data consumed across CLI process boundaries.
/// Exported types and function signatures are derived through the normal Salsa
/// package-interface queries; persisting them in each bytecode unit duplicated
/// work without seeding those queries.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct CallableThrowsFragment<N: Head = DeclName> {
    pub by_id: BTreeMap<u32, Ty<N>>,
}

impl<N: Head> CallableThrowsFragment<N> {
    /// This fragment with every head replaced by what `f` resolves it to —
    /// the persistence boundary's conversion.
    pub fn map_heads<M: Head>(&self, f: &mut impl FnMut(&N) -> M) -> CallableThrowsFragment<M> {
        CallableThrowsFragment {
            by_id: self
                .by_id
                .iter()
                .map(|(id, ty)| (*id, ty.map_heads(f)))
                .collect(),
        }
    }
}

/// Distinguishes own-package results from dependency results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedSource {
    /// Found in the current package's own `PackageItems`.
    Item,
    /// Found in a dependency's `PackageInterface`.
    Builtin,
}

/// A value lookup never lies about source ownership: a source-backed result
/// is its real definition; a served package's result is the identity of its
/// exported row, whose facts every consumer reads through
/// [`crate::extern_loc::extern_function_row`] for a function and
/// [`crate::extern_loc::extern_let_row`] for a top-level binding.
pub enum ResolvedValue<'db> {
    Source(Definition<'db>),
    External(ExternFunctionLoc<'db>),
    ExternalLet(ExternLetLoc<'db>),
}

/// Whether an exported function declares a `self` receiver, and is therefore
/// an instance method rather than a static one.
///
/// The receiver is an ordinary first parameter named `self` (there is no
/// separate receiver slot), so this is the whole test — the row-side twin of
/// [`crate::callable::callable_takes_self`], for readers holding a row.
pub fn exported_takes_self(function: &ExportedFunction) -> bool {
    function
        .params
        .first()
        .and_then(|param| param.name.as_ref())
        .is_some_and(|name| name.as_str() == "self")
}

/// Bundles a package's own items with its dependencies' pre-resolved interfaces.
/// All cross-package lookups go through this context's methods.
///
/// This query result intentionally owns its contents. Storing borrowed refs to
/// other `returns(ref)` queries here made incremental invalidation unsound
/// under rapid edits, because the cached context could outlive the referenced
/// query storage across revisions.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageResolutionContext<'db> {
    pub own_items: PackageItems<'db>,
    /// The package's dependencies: each edge's name, the package it reaches,
    /// and that package's interface.
    pub dep_interfaces: Vec<(Name, baml_base::SourceRoot, PackageInterface)>,
    pub own: baml_base::SourceRoot,
}

// ── Salsa retention safety ─────────────────────────────────────────────────────

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for PackageResolutionContext<'_> {}

/// The type row `root` exports at `namespace.item`: its own row, or — for
/// a re-export — the defining package's, followed to the end of the chain
/// (rustc resolves `pub use` to the original `DefId`). The row's own head
/// is the declaration's identity, so a consumer that reads the row through a
/// re-export names the same type as one that reads it directly.
pub fn exported_type_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    namespace: &[Name],
    item: &Name,
) -> Option<&'db ExportedType> {
    let interface = package_interface(db, root);
    if let Some(row) = interface.lookup_type(namespace, item) {
        return Some(row);
    }
    match interface.lookup_reexport(namespace, item)? {
        ReExport::Type(of) => exported_type_row(db, of.root(), of.namespace(), of.name()),
        ReExport::Function(_) => None,
    }
}

/// The free function `root` exports at `namespace.item`, by the identity of
/// its defining row: `root`'s own, or the package a re-export names,
/// followed to the end of the chain.
pub fn exported_function_head(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    namespace: &[Name],
    item: &Name,
) -> Option<DeclName> {
    let interface = package_interface(db, root);
    if interface.lookup_function(namespace, item).is_some() {
        return Some(DeclName::in_root(root, namespace.to_vec(), item.clone()));
    }
    match interface.lookup_reexport(namespace, item)? {
        ReExport::Function(of) => exported_function_head(db, of.root(), of.namespace(), of.name()),
        ReExport::Type(_) => None,
    }
}

/// The row of the free function `root` exports at `namespace.item`: its own, or the
/// defining package's for a re-export.
pub fn exported_function_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    namespace: &[Name],
    item: &Name,
) -> Option<&'db ExportedFunction> {
    let of = exported_function_head(db, root, namespace, item)?;
    package_interface(db, of.root()).lookup_function(of.namespace(), of.name())
}

/// Whether `root` exports a value at `namespace.item`: a function or a top-level
/// binding.
pub fn exports_value(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    namespace: &[Name],
    item: &Name,
) -> bool {
    exported_function_row(db, root, namespace, item).is_some()
        || package_interface(db, root)
            .lookup_value(namespace, item)
            .is_some()
}

/// The names of the parameters of the function that `function` takes first: what
/// the tag of a template gives to the code in it, like `role` and `ctx` of `prompt`.
pub fn callback_param_names(function: &ExportedFunction) -> Vec<Name> {
    match function.params.first().map(|param| &param.ty) {
        Some(Ty::Function { params, .. }) => params
            .iter()
            .filter_map(|param| param.name.clone())
            .collect(),
        _ => Vec::new(),
    }
}

/// `head` followed through re-exports to the declaration it names: `head`
/// itself unless it is a path a package served from its interface
/// re-exports under. What a wire head resolves to before anything interns
/// it, so an identity is always the defining pair.
pub fn defining_head(db: &dyn baml_compiler2_hir::Db, head: DeclName) -> DeclName {
    let mut head = head;
    while is_served_from_interface(db, head.root())
        && let Some(reexport) =
            package_interface(db, head.root()).lookup_reexport(head.namespace(), head.name())
    {
        head = reexport.of().clone();
    }
    head
}

/// Every declaration `root` re-exports, by its defining identity, to the
/// path `root` exports it under — what a viewpoint reaching `root` by an
/// edge spells that declaration by. Empty for a package with no re-exports.
#[salsa::tracked(returns(ref))]
pub fn reexport_paths(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> IndexMap<DeclName, (Vec<Name>, Name)> {
    let mut paths = IndexMap::new();
    for (namespace, items) in &package_interface(db, root).reexports {
        for (name, reexport) in items {
            let of = defining_head(db, reexport.of().clone());
            paths
                .entry(of)
                .or_insert_with(|| (namespace.clone(), name.clone()));
        }
    }
    paths
}

/// Why [`import_interface`] refused a wire interface: it is not a faithful
/// export of the root it is being mounted as. Every spelling is canonical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// The blob's dependency table does not bind against the database's
    /// packages.
    Bind(baml_type::wire::BindError),
    /// A row's head names a slot the blob's dependency table does not have.
    SlotOutOfRange { slot: u32, name: Name },
    /// A row claims an identity other than the key it is exported under
    /// (a type row's `qtn`, a callable row's `target`), so a consumer
    /// minting from the key and one reading the row would disagree about
    /// what the row names.
    RowIdentity {
        kind: &'static str,
        key: String,
        claimed: String,
    },
    /// Two rows of one family share a key, so the key names no single row.
    DuplicateRow { kind: &'static str, key: String },
    /// A row's per-parameter bound lists do not pair with its parameters.
    UnpairedBounds {
        kind: &'static str,
        key: String,
        params: usize,
        bound_lists: usize,
    },
    /// An impl claims to be declared in the body of a class this package
    /// does not export.
    DanglingImplOrigin { interface: String, class: String },
    /// An interface row frames `Self` as something other than slot 0 named
    /// `Self` — the one convention every reader of a frame assumes (the
    /// one-`Self` test, the projection tier, the owner frame).
    InterfaceSelfParam { interface: String, claimed: String },
    /// Two impl rows have one identity — the degenerate overlap coherence
    /// rejects at the source compile, so the blob is not the export of a
    /// checked package; served, the identity would name no single row.
    DuplicateImpl { identity: String },
    /// An impl row's header pins associated types. A header names the
    /// interface and its arguments only (E0001 at the source compile); the
    /// row's bindings are its `associated_types`, and the identity is built
    /// from a header that carries none.
    ImplHeaderPins { interface: String },
    /// An impl row implements a name that is not an interface: its own
    /// package exports no such interface (the blob contradicts itself), or a
    /// package this world can see exports it as something else.
    UnexportedImplInterface { interface: String },
    /// An impl row provides a method its interface does not declare (E0115
    /// at the source compile): the row's dispatch slot would name a member
    /// the interface does not have.
    UndeclaredImplMethod { interface: String, method: String },
    /// An impl row omits a method its interface requires (E0113 at the
    /// source compile): dispatch through the row would reach nothing.
    MissingImplMethod { interface: String, method: String },
    /// A row is exported under a namespace the interface does not list, so a
    /// source-less resolver walking `namespaces` would never find it.
    UnlistedNamespace { kind: &'static str, key: String },
    /// A name is exported both as a row and as a re-export, so it names no
    /// single declaration.
    RowAndReExport { key: String },
    /// A re-export names a declaration of the package itself: a name that
    /// resolves to itself.
    SelfReExport { key: String },
    /// A re-export names a declaration its defining package does not export
    /// as that kind.
    DanglingReExport { key: String, of: String },
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bind(error) => write!(f, "{error}"),
            Self::SlotOutOfRange { slot, name } => write!(
                f,
                "the interface names `{name}` in dependency slot {slot}, which its dependency table \
                 does not have"
            ),
            Self::RowIdentity { kind, key, claimed } => {
                write!(
                    f,
                    "the {kind} row exported as `{key}` claims to be `{claimed}`"
                )
            }
            Self::DuplicateRow { kind, key } => {
                write!(f, "the interface exports two {kind} rows as `{key}`")
            }
            Self::UnpairedBounds {
                kind,
                key,
                params,
                bound_lists,
            } => write!(
                f,
                "the {kind} row `{key}` declares {params} generic parameter(s) but {bound_lists} bound list(s)"
            ),
            Self::DuplicateImpl { identity } => {
                write!(f, "the interface exports two impl rows for {identity}")
            }
            Self::ImplHeaderPins { interface } => write!(
                f,
                "an impl of `{interface}` pins associated types in its header; a header names the \
                 interface and its arguments only"
            ),
            Self::UnexportedImplInterface { interface } => write!(
                f,
                "an impl row implements `{interface}`, which its package does not export as an interface"
            ),
            Self::UndeclaredImplMethod { interface, method } => write!(
                f,
                "an impl of `{interface}` provides `{method}`, which the interface does not declare"
            ),
            Self::MissingImplMethod { interface, method } => write!(
                f,
                "an impl of `{interface}` does not provide `{method}`, which the interface requires"
            ),
            Self::UnlistedNamespace { kind, key } => write!(
                f,
                "the {kind} row `{key}` is exported under a namespace the interface does not list"
            ),
            Self::InterfaceSelfParam { interface, claimed } => write!(
                f,
                "the interface row exported as `{interface}` frames `Self` as `{claimed}`; `Self` is \
                 frame slot 0 in every lane"
            ),
            Self::DanglingImplOrigin { interface, class } => write!(
                f,
                "an impl of `{interface}` claims the body of `{class}`, which this package does not export as a class"
            ),
            Self::RowAndReExport { key } => {
                write!(
                    f,
                    "the interface exports `{key}` both as a row and as a re-export"
                )
            }
            Self::SelfReExport { key } => {
                write!(
                    f,
                    "the re-export `{key}` names a declaration of the package itself"
                )
            }
            Self::DanglingReExport { key, of } => write!(
                f,
                "the re-export `{key}` names `{of}`, which its package does not export as that kind"
            ),
        }
    }
}

/// A wire interface as seen from `root`: the artifact's own declarations
/// are `root`'s, its dependencies resolve through `root`'s edges, and every
/// row is the row its key says it is (`validate_row_identities`).
///
/// Coherence AMONG the rows is NOT judged here, beyond the degenerate case
/// of two rows with ONE identity, which needs no oracle
/// ([`ImportError::DuplicateImpl`]). Deciding whether two DISTINCT
/// identities overlap needs the normalization oracle — enum variants,
/// alias bodies, bound witnesses — and that oracle reads the very root
/// being imported, which is already installed when its interface is
/// validated, so consulting it from here is a query cycle rather than an
/// answer. Until the source lane and the mount lane share one overlap
/// engine over one fact environment, a served root's own rows are trusted
/// to be what its compile checked.
pub fn import_interface(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    wire: &BcuMeta,
) -> Result<PackageInterface, ImportError> {
    let bound =
        baml_type::wire::bind(&Roots(db), root, &wire.dependencies).map_err(ImportError::Bind)?;
    let interface = wire.rows.try_map_heads(&mut |name: &WireName| {
        let Some(&declaring) = bound.get(name.slot().0 as usize) else {
            return Err(ImportError::SlotOutOfRange {
                slot: name.slot().0,
                name: name.name().clone(),
            });
        };
        let head = DeclName::in_root(declaring, name.namespace().clone(), name.name().clone());
        // A head of `root` itself is never followed: a package's own name is
        // its own declaration (a re-export of itself is refused below), and
        // `root`'s interface may be the one under construction.
        Ok(if declaring == root {
            head
        } else {
            defining_head(db, head)
        })
    })?;
    validate_row_identities(db, root, &interface)?;
    Ok(interface)
}

/// A database's packages, as a dependency table is bound against them.
pub struct Roots<'db>(pub &'db dyn baml_compiler2_hir::Db);

impl baml_type::wire::PackageGraph for Roots<'_> {
    type Package = baml_base::SourceRoot;

    fn language(&self, language: baml_base::LangPackage) -> Option<Self::Package> {
        baml_compiler2_hir::package::lang_roots(self.0).get(language)
    }

    /// A language package is bound by identity, never through an edge.
    fn edge(&self, from: Self::Package, edge: &Name) -> Option<Self::Package> {
        let lang = baml_compiler2_hir::package::lang_roots(self.0);
        edge_table(self.0, from)
            .iter()
            .find_map(|(name, target)| (name == edge).then_some(*target))
            .filter(|target| lang.package_of(*target).is_none())
    }

    fn interface(&self, package: Self::Package) -> baml_type::wire::InterfaceCheck {
        baml_type::wire::InterfaceCheck::Digest(interface_digest(self.0, package))
    }
}

/// A dependency table as an artifact of this database stores it
/// ([`DependencyTable::locators`]): each package by its interface digest,
/// with the edges its packages pass on.
pub fn dependencies_of(db: &dyn baml_compiler2_hir::Db, table: &DependencyTable) -> Dependencies {
    table.locators(
        db,
        |root| interface_digest(db, root),
        |root| passed_on(db, root).clone(),
    )
}

/// What `root` passes on to its dependents through its interface: each
/// edge its interface table holds.
/// An edge `root` uses only inside itself is not here.
///
/// The table of a package served from its interface is the one in the blob.
/// Its rows are not read, so a blob that has gone stale is the concern of who
/// uses the package, and not of everyone who can reach it.
#[salsa::tracked(returns(ref))]
pub fn passed_on(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Vec<baml_compiler2_hir::package::PassedOn> {
    match root.interface(db) {
        Some(bytes) if root.kind(db) != baml_base::SourceRootKind::Stdlib => {
            // The database validated the blob when it added the root.
            let wire = BcuMeta::decode_artifact(bytes).unwrap_or_else(|error| {
                unreachable!("a served root's interface is a valid artifact: {error}")
            });
            edges_of_table(db, root, &wire.dependencies)
        }
        Some(_) | None => edges_of_table(db, root, &export_interface_ref(db, root).dependencies),
    }
}

/// [`Roots`], for following a table's edges without judging what they lead to:
/// whether a package is still the interface a table records is for the bind
/// that uses the package.
struct Edges<'db>(Roots<'db>);

impl baml_type::wire::PackageGraph for Edges<'_> {
    type Package = baml_base::SourceRoot;

    fn language(&self, language: baml_base::LangPackage) -> Option<Self::Package> {
        self.0.language(language)
    }

    fn edge(&self, from: Self::Package, edge: &Name) -> Option<Self::Package> {
        self.0.edge(from, edge)
    }

    fn interface(&self, _package: Self::Package) -> baml_type::wire::InterfaceCheck {
        baml_type::wire::InterfaceCheck::Unstored
    }
}

/// The edges of a table of `root`'s, with every slot as the package it binds.
pub fn edges_of_table(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    table: &Dependencies,
) -> Vec<baml_compiler2_hir::package::PassedOn> {
    // A table this database built, or took with a root, leads along its edges.
    let bound = baml_type::wire::bind(&Edges(Roots(db)), root, table);
    debug_assert!(bound.is_ok(), "a table of this database's binds: {bound:?}");
    let Ok(bound) = &bound else {
        return Vec::new();
    };
    table
        .slots()
        .flat_map(|from| {
            table
                .edges_of(from)
                .iter()
                .map(move |edge| baml_compiler2_hir::package::PassedOn {
                    from: bound[from.0 as usize],
                    edge: edge.name.clone(),
                    to: bound[edge.to.0 as usize],
                })
        })
        .collect()
}

/// Every row's claimed identity must be the key it is exported under: a
/// type row's `qtn`; a callable row's `target` (a free function's item, a
/// class method's class, an interface method's interface, an impl-provided
/// method's slot on the impl's own interface); an in-body impl's class. One
/// key names one row. Export builds key and claim from one definition, so a
/// faithful blob always passes; a blob that disagrees is refused at the
/// mount boundary, and after import the key and the row are one fact that
/// a consumer may read from either side.
///
/// A row is also well-formed the way a consumer presumes without looking:
/// its bound lists pair with its parameters, its members are named once,
/// its namespace is listed, and an impl row's header is pin-free and its
/// methods are exactly a subset of its interface's that covers the required
/// ones — judged wherever that interface's declaration is visible here. Each
/// is an error at the source compile, so a faithful export of a checked
/// package has none.
fn validate_row_identities(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    interface: &PackageInterface,
) -> Result<(), ImportError> {
    let viewpoint = Viewpoint::canonical(db);
    let spell = |head: &DeclName| head.spell(&viewpoint);
    let spell_target = |target: &ExternalCallTarget| match target {
        ExternalCallTarget::Free { function } => spell(function),
        ExternalCallTarget::Method { class, name } => format!("{}.{}", spell(class), name.as_str()),
        ExternalCallTarget::Interface { interface, method } => {
            format!("{}.{}", spell(interface), method.as_str())
        }
    };
    // One callable row against the target its key gives it. Every callable
    // family — free functions included — goes through this, so a row's
    // bound lists pair with its parameters wherever the row lives: readers
    // zip the two and would silently drop the unpaired bounds.
    let check_callable = |kind: &'static str,
                          row: &ExportedFunction,
                          expected: &ExternalCallTarget|
     -> Result<(), ImportError> {
        if row.generic_params.len() != row.generic_param_bounds.len() {
            return Err(ImportError::UnpairedBounds {
                kind,
                key: spell_target(expected),
                params: row.generic_params.len(),
                bound_lists: row.generic_param_bounds.len(),
            });
        }
        if row.target != *expected {
            return Err(ImportError::RowIdentity {
                kind,
                key: spell_target(expected),
                claimed: spell_target(&row.target),
            });
        }
        Ok(())
    };
    // The callable rows of one owner; two rows of one owner may not share a
    // name.
    let check_callables = |kind: &'static str,
                           rows: &mut dyn Iterator<Item = &ExportedFunction>,
                           expected: &dyn Fn(&Name) -> ExternalCallTarget|
     -> Result<(), ImportError> {
        let mut seen = FxHashSet::default();
        for row in rows {
            let expected = expected(&row.name);
            check_callable(kind, row, &expected)?;
            if !seen.insert(&row.name) {
                return Err(ImportError::DuplicateRow {
                    kind,
                    key: spell_target(&expected),
                });
            }
        }
        Ok(())
    };
    // The members of one row, by name: readers address a member by its
    // position in the row, so a repeated name makes the index mean a member
    // the name does not (E0012 at the source compile).
    let unique_members = |kind: &'static str,
                          owner: &DeclName,
                          names: &mut dyn Iterator<Item = &Name>|
     -> Result<(), ImportError> {
        let mut seen = FxHashSet::default();
        for member in names {
            if !seen.insert(member) {
                return Err(ImportError::DuplicateRow {
                    kind,
                    key: format!("{}.{}", spell(owner), member.as_str()),
                });
            }
        }
        Ok(())
    };
    let listed = |kind: &'static str, namespace: &[Name], key: &DeclName| {
        if interface.namespaces.contains(namespace) {
            Ok(())
        } else {
            Err(ImportError::UnlistedNamespace {
                kind,
                key: spell(key),
            })
        }
    };
    for (namespace, types) in &interface.types {
        for (name, row) in types {
            let key = DeclName::in_root(root, namespace.clone(), name.clone());
            let (kind, claimed) = match row {
                ExportedType::Class { qtn, .. } => ("class", qtn),
                ExportedType::Enum { qtn, .. } => ("enum", qtn),
                ExportedType::TypeAlias { qtn, .. } => ("type alias", qtn),
                ExportedType::Interface { qtn, .. } => ("interface", qtn),
            };
            if *claimed != key {
                return Err(ImportError::RowIdentity {
                    kind,
                    key: spell(&key),
                    claimed: spell(claimed),
                });
            }
            listed(kind, namespace, &key)?;
            match row {
                ExportedType::Class { body, .. } => {
                    unique_members(
                        "class field",
                        &key,
                        &mut body.fields().iter().map(|(field, ..)| field),
                    )?;
                }
                ExportedType::Enum { variants, .. } => {
                    unique_members("enum variant", &key, &mut variants.iter())?;
                }
                ExportedType::Interface {
                    associated_types,
                    fields,
                    ..
                } => {
                    unique_members(
                        "associated type",
                        &key,
                        &mut associated_types.iter().map(|associated| &associated.name),
                    )?;
                    unique_members(
                        "interface field",
                        &key,
                        &mut fields.iter().map(|(field, ..)| field),
                    )?;
                }
                ExportedType::TypeAlias { .. } => {}
            }
            let (params, bound_lists) = match row {
                ExportedType::Class {
                    generic_params,
                    generic_param_bounds,
                    ..
                } => (generic_params.len(), generic_param_bounds.len()),
                ExportedType::Interface {
                    generic_params,
                    param_bounds,
                    ..
                } => (generic_params.len(), param_bounds.len()),
                ExportedType::TypeAlias {
                    generic_params,
                    generic_param_bounds,
                    ..
                } => (generic_params.len(), generic_param_bounds.len()),
                ExportedType::Enum { .. } => (0, 0),
            };
            if params != bound_lists {
                return Err(ImportError::UnpairedBounds {
                    kind,
                    key: spell(&key),
                    params,
                    bound_lists,
                });
            }
            if let ExportedType::Interface { self_param, .. } = row
                && *self_param != ParamTy::new(0, Name::new("Self"))
            {
                return Err(ImportError::InterfaceSelfParam {
                    interface: spell(&key),
                    claimed: format!("`{}` at slot {}", self_param.as_str(), self_param.index()),
                });
            }
            match row {
                ExportedType::Class { methods, .. } => {
                    check_callables("class method", &mut methods.iter(), &|name| {
                        ExternalCallTarget::Method {
                            class: key.clone(),
                            name: name.clone(),
                        }
                    })?;
                }
                ExportedType::Interface {
                    required_methods,
                    default_methods,
                    default_impl,
                    ..
                } => {
                    check_callables(
                        "interface method",
                        &mut required_methods.iter().chain(default_methods),
                        &|name| ExternalCallTarget::Interface {
                            interface: key.clone(),
                            method: name.clone(),
                        },
                    )?;
                    if let Some(default_impl) = default_impl {
                        check_callables(
                            "default impl method",
                            &mut default_impl.methods.iter(),
                            &|name| ExternalCallTarget::Interface {
                                interface: key.clone(),
                                method: name.clone(),
                            },
                        )?;
                        if let Some(undeclared) = default_impl.methods.iter().find(|provided| {
                            !required_methods
                                .iter()
                                .chain(default_methods)
                                .any(|declared| declared.name == provided.name)
                        }) {
                            return Err(ImportError::UndeclaredImplMethod {
                                interface: spell(&key),
                                method: undeclared.name.to_string(),
                            });
                        }
                        if let Some(missing) = required_methods.iter().find(|required| {
                            !default_impl
                                .methods
                                .iter()
                                .any(|provided| provided.name == required.name)
                        }) {
                            return Err(ImportError::MissingImplMethod {
                                interface: spell(&key),
                                method: missing.name.to_string(),
                            });
                        }
                    }
                }
                ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
            }
        }
    }
    for (namespace, reexports) in &interface.reexports {
        for (name, reexport) in reexports {
            let key = DeclName::in_root(root, namespace.clone(), name.clone());
            listed("re-export", namespace, &key)?;
            if interface.lookup_type(namespace, name).is_some()
                || interface.lookup_function(namespace, name).is_some()
            {
                return Err(ImportError::RowAndReExport { key: spell(&key) });
            }
            let of = reexport.of();
            if of.root() == root {
                return Err(ImportError::SelfReExport { key: spell(&key) });
            }
            // The defining package is a dependency (the head resolved through
            // this root's edges), so its interface is readable here without
            // a cycle; a re-export of a re-export follows to the end.
            let defined = match reexport {
                ReExport::Type(of) => {
                    exported_type_row(db, of.root(), of.namespace(), of.name()).is_some()
                }
                ReExport::Function(of) => {
                    exported_function_head(db, of.root(), of.namespace(), of.name()).is_some()
                }
            };
            if !defined {
                return Err(ImportError::DanglingReExport {
                    key: spell(&key),
                    of: spell(of),
                });
            }
        }
    }
    for (namespace, functions) in &interface.functions {
        for (name, row) in functions {
            let key = DeclName::in_root(root, namespace.clone(), name.clone());
            listed("function", namespace, &key)?;
            if row.name != *name {
                return Err(ImportError::RowIdentity {
                    kind: "function",
                    key: spell(&key),
                    claimed: spell(&DeclName::in_root(
                        root,
                        namespace.clone(),
                        row.name.clone(),
                    )),
                });
            }
            check_callable("function", row, &ExternalCallTarget::Free { function: key })?;
        }
    }
    let mut impl_identities = FxHashSet::default();
    for exported in &interface.impls {
        let slot_owner = &exported.interface.name;
        if exported.generic_params.len() != exported.param_bounds.len() {
            return Err(ImportError::UnpairedBounds {
                kind: "impl",
                key: spell(slot_owner),
                params: exported.generic_params.len(),
                bound_lists: exported.param_bounds.len(),
            });
        }
        check_callables("impl method", &mut exported.methods.iter(), &|name| {
            ExternalCallTarget::Interface {
                interface: slot_owner.clone(),
                method: name.clone(),
            }
        })?;
        if !exported.interface.associated_types.is_empty() {
            return Err(ImportError::ImplHeaderPins {
                interface: spell(slot_owner),
            });
        }
        // The provided methods against the interface's own declaration,
        // wherever this world can see one. This package's own interface is
        // the value in hand, and a row naming one it does not export
        // contradicts the blob itself. A dependency's is read from that
        // dependency (the graph is acyclic, so this never reads the root under
        // import); a package the mount names but this world did not mount is
        // an opaque root with no declarations, which leaves nothing to judge
        // against — and nothing here can name that interface to dispatch
        // through the row.
        let own = slot_owner.root() == root;
        let declaring = if own {
            interface.lookup_type(slot_owner.namespace(), slot_owner.name())
        } else {
            package_interface(db, slot_owner.root())
                .lookup_type(slot_owner.namespace(), slot_owner.name())
        };
        let declared = match declaring {
            Some(ExportedType::Interface {
                required_methods,
                default_methods,
                ..
            }) => Some((required_methods, default_methods)),
            Some(
                ExportedType::Class { .. }
                | ExportedType::Enum { .. }
                | ExportedType::TypeAlias { .. },
            ) => {
                return Err(ImportError::UnexportedImplInterface {
                    interface: spell(slot_owner),
                });
            }
            None if own => {
                return Err(ImportError::UnexportedImplInterface {
                    interface: spell(slot_owner),
                });
            }
            None => None,
        };
        if let Some((required_methods, default_methods)) = declared {
            if let Some(undeclared) = exported.methods.iter().find(|provided| {
                !required_methods
                    .iter()
                    .chain(default_methods)
                    .any(|declared| declared.name == provided.name)
            }) {
                return Err(ImportError::UndeclaredImplMethod {
                    interface: spell(slot_owner),
                    method: undeclared.name.to_string(),
                });
            }
            if let Some(missing) = required_methods.iter().find(|required| {
                !exported
                    .methods
                    .iter()
                    .any(|provided| provided.name == required.name)
            }) {
                return Err(ImportError::MissingImplMethod {
                    interface: spell(slot_owner),
                    method: missing.name.to_string(),
                });
            }
        }
        if let ExportedImplOrigin::InBodyClass { class_qtn } = &exported.origin
            && !(class_qtn.root() == root
                && matches!(
                    interface.lookup_type(class_qtn.namespace(), class_qtn.name()),
                    Some(ExportedType::Class { .. })
                ))
        {
            return Err(ImportError::DanglingImplOrigin {
                interface: spell(slot_owner),
                class: spell(class_qtn),
            });
        }
        // The bound-list pairing and the pin-free header above are what
        // `exported_impl_facts` — and so the identity — presumes; they are
        // checked first for that reason.
        let identity = crate::extern_loc::exported_impl_identity(exported);
        if !impl_identities.insert(identity.clone()) {
            return Err(ImportError::DuplicateImpl {
                identity: crate::extern_loc::spell_impl_identity(&identity, &viewpoint),
            });
        }
    }
    Ok(())
}

/// `root`'s interface as an artifact carries it ([`BcuMeta`]): every
/// head a slot of a dependency table built from `root`'s own edges, so an
/// importer binds each through `root`'s edges and never through a spelling.
/// The table lists every direct non-prelude edge and each further package a
/// row names, in the artifact's deterministic order
/// ([`BcuMeta::in_deterministic_form`]) — so the bytes are a function of
/// `root`'s sources and its edge table alone: the same whether `root`
/// compiles as a program's root or as a dependency, under whatever alias a
/// consumer mounts it, and in whatever order a session walks its rows.
/// Memoized reference to `root`'s exported [`BcuMeta`] interface.
///
/// Preferred over [`export_interface`] when the caller only needs to borrow
/// the interface (e.g. `interface_digest`, `compile_program_bcu`), avoiding
/// duplicate dependency-table assembly and cloning.
#[salsa::tracked(returns(ref))]
pub fn export_interface_ref(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> BcuMeta {
    if root.kind(db) == baml_base::SourceRootKind::Stdlib
        && let Some(name) = root.self_name(db)
        && let Some(seeds) = db.seeded_stdlib_interface()
        && let Some(bytes) = seeds.by_package(db).get(name.as_str())
    {
        return borsh::from_slice::<BcuMeta>(bytes).unwrap_or_else(|error| {
            panic!(
                "seeded interface for stdlib package `{}` does not decode: {error}",
                name.as_str()
            )
        });
    }
    if let Some(bytes) = root.interface(db) {
        let precompiled = is_precompiled_stdlib(db, root);
        let spelled = crate::render::Viewpoint::canonical(db).display_label(root);
        return if precompiled {
            borsh::from_slice::<BcuMeta>(bytes).unwrap_or_else(|error| {
                panic!("compiler-built package `{spelled}` has an invalid interface: {error}")
            })
        } else {
            BcuMeta::decode_artifact(bytes).unwrap_or_else(|error| {
                panic!("mounted package `{spelled}` has an invalid interface artifact: {error}")
            })
        };
    }
    export(db, root, package_interface(db, root), true, |dependency| {
        interface_digest(db, dependency)
    })
}

/// `interface`, which is of `root`, for an artifact, with each dependency by
/// its `digest`. `include_bodies` adds what a dependent needs of the bodies: the
/// code of `inline` functions, and the files that quotes are in.
fn export(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    interface: &PackageInterface,
    include_bodies: bool,
    digest: impl Fn(baml_base::SourceRoot) -> Digest,
) -> BcuMeta {
    let mut table = DependencyTable::new(root);
    // Every direct non-prelude edge, in edge order, named by a row or not:
    // the digest of each is what makes this blob's digest cover its closure.
    for &(_, dependency) in edge_table(db, root) {
        if dependency.kind(db) != baml_base::SourceRootKind::Stdlib {
            table.slot(db, dependency);
        }
    }
    let mut rows = interface
        .try_map_heads::<_, std::convert::Infallible>(&mut |decl| {
            Ok(decl.map_key(|declaring| table.slot(db, *declaring)))
        })
        .unwrap_or_else(|never| match never {});
    let mut inline_mir = baml_bcu::InlineMirSection::default();
    if include_bodies
        && interface_has_inline_functions(&rows)
        && let Some((inline_dep_roots, inline_mir_bytes)) = db.export_inline_mir_bytes(root)
    {
        let mut decoded: baml_bcu::InlineMirSection = borsh::from_slice(&inline_mir_bytes)
            .expect("export_inline_mir_bytes always produces a valid InlineMirSection");
        let slot_remap: Vec<baml_type::wire::DepSlot> = inline_dep_roots
            .into_iter()
            .map(|dep_root| table.slot(db, dep_root))
            .collect();
        remap_inline_mir_dep_slots(&mut decoded, &slot_remap);
        assign_exported_inline_body_ids(&mut rows, decoded.bodies.len());
        inline_mir = decoded;
    }
    let quote_files = if include_bodies {
        quote_files(db, root)
    } else {
        Vec::new()
    };
    let dependencies = table.locators(db, digest, |root| passed_on(db, root).clone());
    BcuMeta {
        claimed: root.claim(db).identity,
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies,
        rows,
        inline_mir,
        quote_files,
    }
    // Slots were issued as the rows were walked. Their final order is the
    // table's own.
    .in_deterministic_form()
}

fn quote_files(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> Vec<QuoteFile> {
    let mut files: Vec<QuoteFile> = (root.files(db).iter())
        .filter_map(|&file| {
            Some(QuoteFile {
                text_hash: baml_compiler2_hir::quote_text_hash(db, file)?,
                path: file_package::artifact_source_path(db, file),
                namespace: file_package::file_package(db, file).namespace_path,
            })
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

fn interface_has_inline_functions(rows: &PackageInterface<WireName>) -> bool {
    rows.functions
        .values()
        .flat_map(|ns| ns.values())
        .any(|f| f.inline.is_some())
        || rows.types.values().flat_map(|ns| ns.values()).any(|ty| {
            matches!(ty, ExportedType::Class { methods, .. } if methods.iter().any(|m| m.inline.is_some()))
        })
}

fn assign_exported_inline_body_ids(rows: &mut PackageInterface<WireName>, body_count: usize) {
    let mut next: u32 = 0;
    for funcs in rows.functions.values_mut() {
        for f in funcs.values_mut() {
            if let Some(inline) = &mut f.inline
                && (next as usize) < body_count
            {
                inline.body = baml_bcu::InlineBodyId::new(next);
                next += 1;
            }
        }
    }
    for types in rows.types.values_mut() {
        for ty in types.values_mut() {
            if let ExportedType::Class { methods, .. } = ty {
                for m in methods {
                    if let Some(inline) = &mut m.inline
                        && (next as usize) < body_count
                    {
                        inline.body = baml_bcu::InlineBodyId::new(next);
                        next += 1;
                    }
                }
            }
        }
    }
    debug_assert_eq!(
        next as usize, body_count,
        "exported inline function count must match InlineMirSection::bodies len"
    );
}

fn remap_inline_mir_dep_slots(
    section: &mut baml_bcu::InlineMirSection,
    slot_remap: &[baml_type::wire::DepSlot],
) {
    use baml_bcu::mir::visit::MirVisitorMut;

    struct DepSlotRemapper<'a>(&'a [baml_type::wire::DepSlot]);
    impl DepSlotRemapper<'_> {
        fn remap(&self, slot: baml_type::wire::DepSlot) -> baml_type::wire::DepSlot {
            self.0[slot.0 as usize]
        }
    }
    impl MirVisitorMut for DepSlotRemapper<'_> {
        fn visit_rvalue(&mut self, rvalue: &mut baml_bcu::mir::Rvalue) {
            if let baml_bcu::mir::Rvalue::PackageConst(slot) = rvalue {
                *slot = self.remap(*slot);
            }
            self.super_rvalue(rvalue);
        }

        fn visit_func_key(&mut self, key: &mut baml_bcu::FuncKey) {
            match key {
                baml_bcu::FuncKey::Free(name) => *name = name.map_key(|s| self.remap(*s)),
                baml_bcu::FuncKey::ImplMethod { slot, .. } => *slot = self.remap(*slot),
                _ => {}
            }
            self.super_func_key(key);
        }
    }

    let mut remapper = DepSlotRemapper(slot_remap);
    for (_, slot) in &mut section.foreign_file_owners {
        *slot = remapper.remap(*slot);
    }
    for td in &mut section.type_defs {
        td.0 = td.0.map_key(|s| remapper.remap(*s));
    }
    for g in &mut section.globals {
        g.0 = g.0.map_key(|s| remapper.remap(*s));
    }
    for key in &mut section.funcs {
        remapper.visit_func_key(key);
    }
    for body in &mut section.bodies {
        remapper.visit_function(body);
    }
}

pub fn export_interface(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> BcuMeta {
    export_interface_ref(db, root).clone()
}

/// The digest of the interface a dependent of `root` compiles against:
/// SHA-256 over the serialized [`BcuMeta`] — the blob's payload when
/// `root` is served from a mount's artifact; the bytes themselves when it is
/// served from the precompiled stdlib (raw Borsh, no envelope: the
/// distinction the database decodes by); else the interface as
/// [`export_interface`] spells it, which is exactly the payload the emitter
/// writes into `root`'s package record. Consumer, linker, and grafter
/// therefore hash the same bytes. A `BcuMeta` embeds the digest of
/// every direct dependency, so this digest covers `root`'s whole dependency
/// closure: a change anywhere in it that alters what `root`'s dependents
/// compile against changes this value, and a change that leaves it alone
/// cannot change what they compile to.
#[salsa::tracked(returns(clone))]
pub fn interface_digest(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> Digest {
    use sha2::Digest as _;
    if let Some(bytes) = root.interface(db) {
        if root.kind(db) == baml_base::SourceRootKind::Stdlib {
            return sha2::Sha256::digest(bytes).into();
        }
        // The database validated the envelope when it added the root.
        return baml_artifact::payload_digest(baml_artifact::ArtifactKind::PackageInterface, bytes)
            .unwrap_or_else(|error| {
                unreachable!("a served root's interface is a valid artifact: {error}")
            });
    }
    export_interface_ref(db, root).payload_digest()
}

/// What the Rust code of `root` and of its dependents is compiled against: the
/// names of its symbols contain this digest, so Rust that was compiled against
/// another interface does not link.
///
/// It covers everything that [`interface_digest`] does, for the dependencies
/// too, except the declarations that only run tests. Rust never sees those, and
/// each command has others: a dependency has none, and `baml test` adds a
/// driver. With them, Cargo would compile the same Rust again for each command.
///
/// Only for those names. [`interface_digest`] says whether a package is the one
/// that something was compiled with.
#[salsa::tracked(returns(clone))]
pub fn rust_interface_digest(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Digest {
    let mut interface = package_interface(db, root).clone();
    let tests = TestDeclarations::of(db, root);
    for (namespace, name) in tests.names {
        // The order of what is left is a part of the digest.
        if let Some(functions) = interface.functions.get_mut(&namespace) {
            functions.shift_remove(&name);
        }
        if let Some(values) = interface.values.get_mut(&namespace) {
            values.shift_remove(&name);
        }
        let key = throw_set_key(&namespace, &name);
        interface.throw_sets.direct.remove(&key);
        interface.throw_sets.transitive.remove(&key);
    }
    interface.functions.retain(|_, names| !names.is_empty());
    interface.values.retain(|_, names| !names.is_empty());
    // They are in the order of the first file of each namespace, and that file
    // can have only tests.
    interface.types.sort_unstable_keys();
    interface.functions.sort_unstable_keys();
    interface.values.sort_unstable_keys();
    interface
        .namespaces
        .retain(|namespace| !tests.namespaces.contains(namespace));
    export(db, root, &interface, false, |dependency| {
        rust_interface_digest(db, dependency)
    })
    .payload_digest()
}

/// What a package declares only to run its tests.
struct TestDeclarations {
    /// The functions and globals, with their namespaces.
    names: Vec<(Vec<Name>, Name)>,
    /// The namespaces with no other declaration.
    namespaces: BTreeSet<Vec<Name>>,
}

impl TestDeclarations {
    fn of(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> Self {
        use baml_compiler2_ast::{FunctionOrigin, LetOrigin};
        use baml_compiler2_hir::item_data::{function_data, let_data};
        let driver = root.test_driver(db);
        let mut names = Vec::new();
        let mut namespaces = BTreeSet::new();
        let mut others = BTreeSet::new();
        for &file in root.files(db) {
            let namespace = file_package::file_package(db, file).namespace_path;
            let symbols = baml_compiler2_hir::file_symbol_contributions(db, file);
            let mut has_others = !symbols.types.is_empty();
            for (name, contribution) in &symbols.values {
                let is_for_tests = match contribution.definition {
                    _ if driver == Some(file) => true,
                    Definition::Function(function) => {
                        function_data(db, function).metadata.origin
                            == FunctionOrigin::TestInitializer
                    }
                    Definition::Let(binding) => matches!(
                        let_data(db, binding).origin,
                        LetOrigin::TestFile | LetOrigin::TestList
                    ),
                    _ => false,
                };
                if is_for_tests {
                    names.push((namespace.clone(), name.clone()));
                } else {
                    has_others = true;
                }
            }
            if has_others {
                others.insert(namespace);
            } else {
                namespaces.insert(namespace);
            }
        }
        namespaces.retain(|namespace| !others.contains(namespace));
        Self { names, namespaces }
    }
}

/// A file's callable-throws fragment as the incremental cache persists it:
/// every head located by edge path from the file's own package.
pub fn export_callable_throws_fragment(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> CallableThrowsFragment<baml_type::PathName> {
    let root = baml_compiler2_hir::file_package::file_package(db, file).root;
    file_callable_throws_fragment(db, file)
        .map_heads(&mut |decl| baml_compiler2_hir::package::located_head(db, root, decl))
}

/// The serialized compiler interface of a mounted (source-less) package.
pub fn mounted_interface(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> Option<&'_ PackageInterface> {
    is_served_from_interface(db, package).then(|| package_interface(db, package))
}

/// The files of a mounted package that have a `quote`; none for a package with its
/// source.
pub fn mounted_quote_files(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> &'_ [QuoteFile] {
    if is_served_from_interface(db, package) {
        &export_interface_ref(db, package).quote_files
    } else {
        &[]
    }
}

/// The namespace and the name of each macro of a mounted package, those that it
/// re-exports too. `None` for a package with its source.
pub fn mounted_macros(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> Option<Vec<(Vec<Name>, Name)>> {
    let interface = mounted_interface(db, package)?;
    let own = (interface.functions.iter())
        .flat_map(|(namespace, functions)| functions.keys().map(move |name| (namespace, name)));
    let reexports = (interface.reexports.iter())
        .flat_map(|(namespace, names)| names.keys().map(move |name| (namespace, name)));
    Some(
        own.chain(reexports)
            .filter(|(namespace, name)| {
                exported_function_row(db, package, namespace, name)
                    .is_some_and(ExportedFunction::is_macro)
            })
            .map(|(namespace, name)| (namespace.clone(), name.clone()))
            .collect(),
    )
}

/// A mounted package's structural type row, addressed without source locs.
pub fn mounted_type_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<&'db ExportedType> {
    mounted_interface(db, qtn.root())?.lookup_type(qtn.namespace(), qtn.name())
}

pub(crate) fn plain_bounds(
    params: &[ParamTy],
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> Vec<Vec<baml_type::Interface>> {
    params
        .iter()
        .map(|param| bounds.get(param).into_iter().flatten().cloned().collect())
        .collect()
}

fn external_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    frame: &[ParamTy],
) -> ExternalCallTarget {
    use baml_compiler2_hir::item_data::MethodOwner;

    let package = file_package::file_package(db, function.file(db));
    let name = baml_compiler2_hir::item_data::function_data(db, function)
        .name
        .clone();
    let free = || ExternalCallTarget::Free {
        function: DeclName::in_root(package.root, package.namespace_path.clone(), name.clone()),
    };
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        // A class-owned method is inherent: post-erasure an `implements`
        // block's method is owned by the block (`MethodOwner::Impl`), never by
        // the class, so no class method carries an impl target.
        Some(MethodOwner::Class(class)) => ExternalCallTarget::Method {
            class: DeclName::in_root(
                package.root,
                package.namespace_path.clone(),
                baml_compiler2_hir::item_data::class_data(db, class)
                    .name
                    .clone(),
            ),
            name,
        },
        Some(MethodOwner::Interface(interface)) => ExternalCallTarget::Interface {
            interface: crate::lower::interface_qualified_name(db, interface),
            method: name,
        },
        Some(MethodOwner::Impl(_)) => crate::lower::owner_impl_target(db, function, frame)
            .map(|target| ExternalCallTarget::Interface {
                interface: target.name,
                method: name.clone(),
            })
            .unwrap_or_else(free),
        None => free(),
    }
}

pub(crate) fn exported_field_attrs(
    tags: &crate::tags::StdlibFieldTags,
    docstring: Option<&str>,
) -> ExportedFieldAttrs {
    ExportedFieldAttrs {
        alias: tags.alias.clone(),
        description: tags.description.clone(),
        docstring: docstring.map(str::to_owned),
        json_rename: tags.json_rename.clone(),
        json_flatten: tags.json_flatten,
        json_fallback: tags.json_fallback,
        skip: tags.skip,
    }
}

/// Reduce GROUND associated-type projections for an exported surface:
/// `(IntDecoder as Decoder<..>).Output` IS `int` once the impl is known,
/// and the export (describe, codegen schemas) should say so. Symbolic
/// bases (rigid vars) stay - a signature over `T` keeps `T.Item`.
pub fn reduce_ground_projections(db: &dyn baml_compiler2_hir::Db, ty: &Ty, fuel: u32) -> Ty {
    use baml_type::normalize::{ProjectionStep, TypeContext as _};
    let recurse = |t: &Ty| reduce_ground_projections(db, t, fuel);
    match ty {
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            let base_reduced = recurse(base);
            if fuel > 0 && !baml_type_runtime::contains_typevar(&base_reduced) {
                let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
                if let ProjectionStep::Reduced(reduced) =
                    facts.project(&base_reduced, interface, member, fuel)
                {
                    return reduce_ground_projections(db, &reduced, fuel - 1);
                }
            }
            Ty::AssociatedTypeProjection {
                base: Box::new(base_reduced),
                interface: Box::new(interface.map_tys(|t| recurse(t))),
                member: member.clone(),
            }
        }
        Ty::List(inner) => Ty::List(Box::new(recurse(inner))),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(recurse(key)),
            value: Box::new(recurse(value)),
        },
        Ty::Future(value, error) => Ty::Future(Box::new(recurse(value)), Box::new(recurse(error))),
        Ty::Union(members) => Ty::Union(members.iter().map(recurse).collect()),
        Ty::Tuple(elements) => Ty::Tuple(elements.iter().map(recurse).collect()),
        Ty::Class(name, args) => Ty::Class(name.clone(), args.iter().map(recurse).collect()),
        Ty::Interface(name, args, pins) => Ty::Interface(
            name.clone(),
            args.iter().map(recurse).collect(),
            pins.iter()
                .map(|(pin, t)| (pin.clone(), recurse(t)))
                .collect(),
        ),
        Ty::Function {
            params,
            ret,
            throws,
        } => Ty::Function {
            params: params
                .iter()
                .map(|param| FunctionParamTy {
                    name: param.name.clone(),
                    ty: recurse(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(recurse(ret)),
            throws: Box::new(recurse(throws)),
        },
        other => other.clone(),
    }
}

fn exported_function_param(name: Name, ty: Ty, has_default: bool) -> FunctionParamTy {
    FunctionParamTy {
        name: Some(name),
        ty,
        mode: if has_default {
            FunctionParamMode::Optional
        } else {
            FunctionParamMode::Required
        },
    }
}

fn map_function_origin(
    origin: baml_compiler2_ast::FunctionOrigin,
) -> baml_bcu::mir::FunctionOrigin {
    match origin {
        baml_compiler2_ast::FunctionOrigin::UserDefined => {
            baml_bcu::mir::FunctionOrigin::UserDefined
        }
        baml_compiler2_ast::FunctionOrigin::Internal
        | baml_compiler2_ast::FunctionOrigin::TestInitializer => {
            baml_bcu::mir::FunctionOrigin::Internal
        }
        baml_compiler2_ast::FunctionOrigin::AutoDerive => baml_bcu::mir::FunctionOrigin::AutoDerive,
        baml_compiler2_ast::FunctionOrigin::Macro => baml_bcu::mir::FunctionOrigin::Macro,
    }
}

/// Assemble an [`ExportedFunction`] from `function_signature` (the one
/// signature road; `Self`, projections, and bounds resolve exactly as the
/// type provider sees them) plus the effective-throws oracle
/// (`callable_throws`). The one place the two facts are paired. Exported
/// generics are the function's OWN params: the frame minus the enclosing
/// type's prefix (`enclosing_param_count`, 0 for a free function).
fn exported_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    name: &Name,
    enclosing_param_count: usize,
) -> ExportedFunction {
    let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
    let sig = crate::lower::function_signature(db, func_loc);
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let params = sig
        .params
        .iter()
        .map(|param| {
            exported_function_param(
                param.name.clone(),
                crate::impls::reduce_ground_projections_plain(db, &param.ty, 8),
                param.has_default,
            )
        })
        .collect();
    let is_required_iface_method =
        baml_compiler2_hir::item_data::is_required_interface_method(db, func_loc);
    let callable_throws = if is_required_iface_method {
        // Total: an interface contract is written or REJECTED to the
        // error sentinel (already diagnosed as E0170) - never inferred,
        // so no body run and no Unknown stand-in.
        sig.throws.clone()
    } else {
        crate::callable::callable_throws(db, func_loc).0
    };
    let builtin_kind = match body.as_ref() {
        baml_compiler2_hir::body::FunctionBody::Builtin(kind) => Some(*kind),
        _ => None,
    };
    let own_generic_params =
        sig.generic_params[enclosing_param_count.min(sig.generic_params.len())..].to_vec();
    let all_bounds = crate::lower::function_generic_bounds(db, func_loc);
    let inline = if func_data.is_inline
        && crate::inline_analysis::inline_target_violation(db, func_loc).is_none()
    {
        Some(baml_bcu::ExportedInline {
            body: baml_bcu::InlineBodyId::new(0),
            uses_call_site: crate::inline_analysis::function_uses_call_site(
                db,
                baml_compiler2_hir::loc::DeclRef::Source(func_loc),
            ),
        })
    } else {
        None
    };
    let callable = baml_compiler2_hir::loc::DeclRef::Source(func_loc);
    ExportedFunction {
        name: name.clone(),
        docstring: func_data.docstring.clone(),
        params,
        return_type: crate::impls::reduce_ground_projections_plain(db, &sig.ret, 8),
        callable_throws,
        default_throws: crate::callable::callable_default_throws(db, callable).clone(),
        generic_param_bounds: plain_bounds(&own_generic_params, &all_bounds),
        generic_params: own_generic_params,
        builtin_kind,
        target: external_target(db, func_loc, &sig.generic_params),
        linkability: if builtin_kind.is_some() {
            ExternalLinkability::ReservedBuiltin
        } else {
            ExternalLinkability::Linkable
        },
        is_language_internal: func_data.metadata.is_language_internal,
        is_tagged_template_tag: func_data.is_tagged_template_tag,
        unknown_throws_param: crate::callable::callable_unknown_throws_param(db, callable).cloned(),
        origin: map_function_origin(func_data.metadata.origin),
        inline,
    }
}

// ── Per-item lowering helpers ──────────────────────────────────────────────
//
// Shared by the per-file fragments folded into `package_interface`.

/// Lower a class definition into its `ExportedType::Class`.
fn lower_class_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _pkg_items: &PackageItems<'db>,
    class_loc: ClassLoc<'db>,
    name: &Name,
) -> ExportedType {
    let class_data = baml_compiler2_hir::item_data::class_data(db, class_loc);
    let class_frame = crate::lower::class_generic_frame(db, class_loc);

    // The checker's own resolution of the fields (in the class's frame and
    // bounds), so an exported row carries exactly the types the package
    // checked against.
    let checked_tags = crate::tags::checked_class_tags(db, class_loc);
    let fields = class_data
        .fields
        .iter()
        .enumerate()
        .zip(crate::lower::resolve_class_fields(db, class_loc))
        .map(|((idx, field), (name, field_ty))| {
            let st = checked_tags
                .field_tags
                .get(idx)
                .map(|tags| crate::tags::stdlib_field_tags(db, tags))
                .unwrap_or_default();
            (
                name.clone(),
                field_ty.clone(),
                exported_field_attrs(&st, field.docstring.as_deref()),
            )
        })
        .collect();

    // Lower methods
    let mut methods = Vec::new();
    for &method_loc in &class_data.methods {
        let method_data = baml_compiler2_hir::item_data::function_data(db, method_loc);
        methods.push(exported_function(
            db,
            method_loc,
            &method_data.name,
            class_frame.len(),
        ));
    }

    let qtn = qualify_def(db, Definition::Class(class_loc), name);
    // A `rust class` exports no fields: a field written on one is
    // already an error, and its state lives in Rust.
    let body = match class_data.rust_type {
        Some(kind) => ExportedClassBody::RustType(kind),
        None => ExportedClassBody::Fields(fields),
    };
    let class_st = crate::tags::stdlib_class_tags(db, &checked_tags.class_tags);
    let crossing =
        crate::layout::class_crossing(db, baml_compiler2_hir::loc::DeclRef::Source(class_loc));
    ExportedType::Class {
        qtn,
        docstring: class_data.docstring.clone(),
        body,
        methods,
        generic_param_bounds: plain_bounds(
            &class_frame,
            &crate::lower::class_generic_bounds(db, class_loc),
        ),
        generic_params: class_frame,
        is_panic: crate::layout::class_is_panic(db, crate::extern_loc::ClassRef::Source(class_loc)),
        crossing,
        json_omit_nulls: class_st.json_omit_nulls,
    }
}

/// Lower an enum definition into its `ExportedType::Enum`.
fn lower_enum_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: EnumLoc<'db>,
    name: &Name,
) -> ExportedType {
    let enum_data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
    let checked_enum = crate::tags::checked_enum_tags(db, enum_loc);
    let qtn = qualify_def(db, Definition::Enum(enum_loc), name);
    let variant_attrs = enum_data
        .variants
        .iter()
        .enumerate()
        .map(|(idx, variant)| {
            let var_st = checked_enum
                .variant_tags
                .get(idx)
                .map(|tags| crate::tags::stdlib_variant_tags(db, tags))
                .unwrap_or_default();
            baml_bcu::ExportedEnumVariantAttrs {
                docstring: variant.docstring.clone(),
                json_rename: var_st.json_rename,
            }
        })
        .collect();
    ExportedType::Enum {
        qtn,
        docstring: enum_data.docstring.clone(),
        variants: enum_data.variants.iter().map(|v| v.name.clone()).collect(),
        variant_attrs,
    }
}

/// Lower a type-alias definition into its `ExportedType::TypeAlias`.
fn lower_alias_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ta_loc: TypeAliasLoc<'db>,
    name: &Name,
) -> ExportedType {
    let _ = pkg_items;
    let generic_params = crate::lower::type_alias_generic_frame(db, ta_loc);
    let generic_param_bounds = plain_bounds(
        &generic_params,
        &crate::lower::type_alias_generic_bounds(db, ta_loc),
    );
    // As it is written: a use in another package is replaced by this where
    // the use is, and a bound must not gain the defaults a type has
    // (`crate::facts::uncached_alias_def` adds those for a reference by name).
    let resolved =
        crate::lower::type_alias_body(db, ta_loc, crate::lower::ConcreteProjections::Resolve)
            .clone();
    let qtn = qualify_def(db, Definition::TypeAlias(ta_loc), name);
    ExportedType::TypeAlias {
        qtn,
        generic_params,
        generic_param_bounds,
        resolved,
    }
}

/// Lower an interface at its declaration scope. Every row is span-free and
/// remains symbolic over `Self` and the interface's declared parameters.
fn lower_interface_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface_loc: InterfaceLoc<'db>,
    name: &Name,
) -> ExportedType {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface_loc);
    let qtn = qualify_def(db, Definition::Interface(interface_loc), name);
    let frame = crate::lower::interface_frame(db, interface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    // The one-`Self` test over an exported signature
    // (`callable_breaks_one_self`) recognizes `Self` as frame slot 0 by
    // this exact identity; a rename of the slot must be loud here, and
    // `import_interface` refuses a row that frames it otherwise
    // (`ImportError::InterfaceSelfParam`), so a blob cannot smuggle one in.
    debug_assert_eq!(self_param, ParamTy::new(0, Name::new("Self")));
    let generic_params = crate::lower::interface_declared_params(db, interface_loc);
    let bounds = crate::lower::interface_scope_bounds(db, interface_loc);
    let ctx = crate::lower::lower_ctx_for_file(db, interface_loc.file(db))
        .with_frame(frame.clone())
        .with_bounds(bounds.clone());

    let self_ty = baml_type::Ty::TypeVar(self_param.clone());
    let mut requires: Vec<baml_type::Interface> = Vec::new();
    let mut listed: FxHashSet<baml_type::Interface> = FxHashSet::default();
    for &required in &data.requires {
        let Some(root) = crate::lower::reject_holes(&ctx.lower_type_ref_at(
            &data.type_refs,
            required,
            crate::lower::TypePosition::ConstraintHead,
        ))
        .as_interface() else {
            continue;
        };
        let inherited = crate::impls::direct_requires_closure_plain(db, &root, &self_ty);
        for interface in std::iter::once(root).chain(inherited) {
            if listed.insert(interface.clone()) {
                requires.push(interface);
            }
        }
    }

    let associated_types = data
        .associated_types
        .iter()
        .map(|assoc| ExportedAssociatedType {
            name: assoc.name.clone(),
            bound: assoc.bound.and_then(|bound| {
                crate::lower::reject_holes(&ctx.lower_type_ref_at(
                    &data.type_refs,
                    bound,
                    crate::lower::TypePosition::ConstraintHead,
                ))
                .as_interface()
            }),
            default: crate::interfaces::interface_associated_type_default(
                db,
                interface_loc,
                assoc.name.clone(),
            )
            .map(|(ty, _)| ty),
        })
        .collect();

    let fields = crate::interfaces::resolve_interface_fields(db, interface_loc)
        .fields
        .iter()
        .zip(&data.fields)
        .map(|((field, ty), field_data)| {
            // An interface field carries no attributes; only its docstring
            // travels.
            let exported = ExportedFieldAttrs {
                docstring: field_data.docstring.clone(),
                ..Default::default()
            };
            (field.clone(), ty.clone(), exported)
        })
        .collect();

    let mut required_methods = Vec::new();
    let mut default_methods = Vec::new();
    for &method in &data.methods {
        let method_data = baml_compiler2_hir::item_data::function_data(db, method);
        let exported = exported_function(db, method, &method_data.name, frame.len());
        if baml_compiler2_hir::item_data::is_required_interface_method(db, method) {
            required_methods.push(exported);
        } else {
            default_methods.push(exported);
        }
    }

    ExportedType::Interface {
        qtn,
        docstring: data.docstring.clone(),
        self_param,
        generic_params,
        param_bounds: plain_bounds(
            &crate::lower::interface_declared_params(db, interface_loc),
            &bounds,
        ),
        requires,
        associated_types,
        fields,
        required_methods,
        default_methods,
        in_class_only: data.in_class_only,
        default_impl: None,
    }
}

/// Lower a free-function definition into its `ExportedFunction`, read off
/// `function_signature` (the one signature road).
fn lower_function_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func_loc: FunctionLoc<'db>,
    name: &Name,
) -> ExportedFunction {
    exported_function(db, func_loc, name, 0)
}

// ── file_interface_fragment Salsa query ────────────────────────────────────

#[salsa::tracked(returns(ref))]
pub fn file_callable_throws_fragment(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> CallableThrowsFragment {
    let by_id = baml_compiler2_hir::item_data::file_functions(db, file)
        .iter()
        // Required interface methods are signature-only items: their
        // throws is the declared clause read at the DECLARATION scope
        // (the interface driver), never a callable fixpoint entry.
        .filter(|&&func_loc| {
            !baml_compiler2_hir::item_data::is_required_interface_method(db, func_loc)
        })
        .map(|&func_loc| {
            (
                func_loc.id(db).as_u32(),
                crate::callable::callable_throws(db, func_loc).0,
            )
        })
        .collect();
    CallableThrowsFragment { by_id }
}

#[salsa::tracked(returns(ref))]
pub fn file_interface_fragment(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> FileInterfaceFragment {
    let pkg_info = file_package::file_package(db, file);
    let ns_path = pkg_info.namespace_path.clone();
    let pkg_id = pkg_info.root;
    // Lower against the package's resolved items so a per-file fragment matches
    // the whole-package fold.
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    let contributions = baml_compiler2_hir::file_symbol_contributions(db, file);

    // Structural exports, keyed by `Name` with keep-first semantics. A file's
    // *first* contribution of a name is the one `namespace_items` would elect as
    // `contribs[0]` when this is the winning file, so this reproduces the
    // resolver's within-file choice exactly. A first contribution that is not a
    // Class/Enum/TypeAlias (e.g. an interface) still *claims* the name — leaving
    // no structural export — matching the reference derivation's `_ => continue`.
    let mut types: IndexMap<Name, ExportedType> = IndexMap::new();
    let mut claimed_types: FxHashSet<Name> = FxHashSet::default();
    for (name, contrib) in &contributions.types {
        if !claimed_types.insert(name.clone()) {
            continue;
        }
        let exported = match contrib.definition {
            Definition::Class(class_loc) => lower_class_export(db, pkg_items, class_loc, name),
            Definition::Enum(enum_loc) => lower_enum_export(db, enum_loc, name),
            Definition::TypeAlias(ta_loc) => lower_alias_export(db, pkg_items, ta_loc, name),
            Definition::Interface(interface_loc) => lower_interface_export(db, interface_loc, name),
            _ => continue,
        };
        types.insert(name.clone(), exported);
    }

    let mut functions: IndexMap<Name, ExportedFunction> = IndexMap::new();
    let mut values: IndexMap<Name, ExportedValue> = IndexMap::new();
    let mut claimed_values: FxHashSet<Name> = FxHashSet::default();
    for (name, contrib) in &contributions.values {
        if !claimed_values.insert(name.clone()) {
            continue;
        }
        match contrib.definition {
            Definition::Function(func_loc) => {
                functions.insert(name.clone(), lower_function_export(db, func_loc, name));
            }
            Definition::Let(let_loc) => {
                values.insert(
                    name.clone(),
                    ExportedValue {
                        name: name.clone(),
                        ty: crate::globals::global_value_type(db, let_loc).unwrap_or(Ty::Unknown),
                    },
                );
            }
            _ => {}
        }
    }

    FileInterfaceFragment {
        ns_path,
        types,
        functions,
        values,
    }
}

// ── package_interface Salsa query ──────────────────────────────────────────

#[salsa::tracked(returns(ref))]
pub fn package_interface(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageInterface {
    let is_stdlib = pkg_id.kind(db) == baml_base::SourceRootKind::Stdlib;

    // Seed short-circuit (B-694). `seeds.by_package(db)` is a *tracked* read of
    // the `SeededStdlibInterface` input: databases that seed hold the input
    // from construction (empty until seeded), so this memo records
    // a dependency on the seed map and a later `set_seeded_stdlib_interface`
    // reliably invalidates it. Only stdlib packages are seeded, keyed by their
    // language-fixed names, so a user package never hits the seed and derives
    // normally. Because the entire stdlib derivation cluster (signature
    // lowering, `callable_throws` / body inference, throw-set solving) is
    // reachable only through this query, short-circuiting here skips all of
    // it. This stays ABOVE the fragment fold.
    if is_stdlib
        && let Some(name) = pkg_id.self_name(db)
        && let Some(seeds) = db.seeded_stdlib_interface()
        && let Some(bytes) = seeds.by_package(db).get(name.as_str())
    {
        // The seed is keyed by this compiler's fingerprint, so a blob that
        // does not decode or is not a faithful export is a compiler bug,
        // never a stale cache: fail loud rather than silently deriving the
        // package from source.
        let wire = borsh::from_slice::<BcuMeta>(bytes).unwrap_or_else(|error| {
            panic!(
                "seeded interface for stdlib package `{}` does not decode: {error}",
                name.as_str()
            )
        });
        return import_interface(db, pkg_id, &wire).unwrap_or_else(|error| {
            panic!(
                "seeded interface for stdlib package `{}` is not a faithful export of its root: {error}",
                name.as_str()
            )
        });
    }

    // A package served from its interface has no source rows. Its serialized
    // interface is the authoritative compiler surface, so a stale/corrupt blob
    // must never fall through to an empty interface. ProjectDatabase validates
    // ordinary mounts before installation; the panic is a last-resort
    // invariant failure for custom Db implementations that bypass that
    // boundary.
    if let Some(bytes) = pkg_id.interface(db) {
        let precompiled = is_precompiled_stdlib(db, pkg_id);
        let spelled = crate::render::Viewpoint::canonical(db).display_label(pkg_id);
        let wire = if precompiled {
            borsh::from_slice::<BcuMeta>(bytes).unwrap_or_else(|error| {
                panic!("compiler-built package `{spelled}` has an invalid interface: {error}")
            })
        } else {
            BcuMeta::decode_artifact(bytes).unwrap_or_else(|error| {
                panic!("mounted package `{spelled}` has an invalid interface artifact: {error}")
            })
        };
        let mut interface = import_interface(db, pkg_id, &wire).unwrap_or_else(|error| {
            panic!("package `{spelled}`'s interface does not resolve from its root: {error}")
        });
        if precompiled {
            mark_precompiled_callables_linkable(&mut interface);
        }
        return interface;
    }

    fold_package_interface(db, pkg_id)
}

/// Builtin functions are unsafe to expose from an arbitrary mounted blob, but
/// a compiler-built stdlib row links to the exact function already present in
/// the immutable prefix. Upgrade only that trusted transport to the ordinary
/// symbolic-link contract.
fn mark_precompiled_callables_linkable(interface: &mut PackageInterface) {
    let mark = |function: &mut ExportedFunction| {
        if matches!(
            function.builtin_kind,
            Some(BuiltinKind::Vm | BuiltinKind::Io)
        ) {
            function.linkability = ExternalLinkability::Linkable;
        }
    };
    for function in interface
        .functions
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
    {
        mark(function);
    }
    for exported in interface
        .types
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
    {
        match exported {
            ExportedType::Class { methods, .. } => {
                for function in methods {
                    mark(function);
                }
            }
            ExportedType::Interface {
                required_methods,
                default_methods,
                default_impl,
                ..
            } => {
                for function in required_methods.iter_mut().chain(default_methods) {
                    mark(function);
                }
                if let Some(default_impl) = default_impl {
                    for function in &mut default_impl.methods {
                        mark(function);
                    }
                }
            }
            ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
        }
    }
    for implementation in &mut interface.impls {
        for function in &mut implementation.methods {
            mark(function);
        }
    }
}

/// Lower the package's implementation registry into a canonical, loc-free
/// export. Malformed headers have no `ImplFacts` row and are skipped; their
/// source diagnostics remain owned by the declaration checker. Coherence is
/// not judged here either: every resolved row is exported, and a blob built
/// from an incoherent package is refused where it is mounted
/// ([`ImportError::DuplicateImpl`]) rather than quietly thinned to a
/// coherent subset here.
/// Every resolved impl block in `pkg_id`, sorted in the exact canonical order
/// used by [`PackageInterface::impls`] (`BcuMeta::rows.impls`).
///
/// MIR lowering uses this order so `BcuModule::impl_rules` indices match
/// `BcuMeta::rows.impls` 1-for-1 across static and dynamically grafted packages.
pub fn sorted_package_impl_locs(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<baml_compiler2_hir::loc::ImplLoc<'_>> {
    exported_impl_pairs(db, pkg_id)
        .into_iter()
        .map(|(block, _)| block)
        .collect()
}

fn exported_impls(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<ExportedImpl> {
    exported_impl_pairs(db, pkg_id)
        .into_iter()
        .map(|(_, row)| row)
        .collect()
}

fn exported_impl_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Option<ExportedImpl> {
    let facts = crate::impls::impl_facts(db, block).resolved()?;
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let generic_params: Vec<ParamTy> = facts
        .generic_params
        .iter()
        .map(|(param, _)| param.clone())
        .collect();
    let param_bounds = facts
        .generic_params
        .iter()
        .map(|(_, bounds)| {
            bounds
                .iter()
                .map(baml_type::interned::ClosedInterface::to_plain)
                .collect()
        })
        .collect();
    let methods = facts
        .methods
        .iter()
        .map(|&method| {
            let name = baml_compiler2_hir::item_data::function_data(db, method)
                .name
                .clone();
            exported_function(db, method, &name, generic_params.len())
        })
        .collect();
    let origin = match (
        data.origin,
        baml_compiler2_hir::item_data::impl_enclosing_class(db, block),
    ) {
        (baml_compiler2_ast::ImplOrigin::InBody, Some(class)) => ExportedImplOrigin::InBodyClass {
            class_qtn: crate::lower::class_qualified_name(db, class),
        },
        (baml_compiler2_ast::ImplOrigin::InBody, None)
        | (baml_compiler2_ast::ImplOrigin::OutOfBody, _) => ExportedImplOrigin::OutOfBody,
    };
    Some(ExportedImpl {
        interface: facts.interface.to_plain(),
        for_ty_pattern: facts.for_ty_pattern.to_plain(),
        generic_params,
        param_bounds,
        associated_types: facts
            .associated_types(db)
            .iter()
            .map(|(name, ty)| (name.clone(), ty.to_plain()))
            .collect(),
        field_links: data
            .field_links
            .iter()
            .map(|link| (link.interface_field.clone(), link.class_field.clone()))
            .collect(),
        origin,
        methods,
    })
}

fn exported_impl_pairs(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<(baml_compiler2_hir::loc::ImplLoc<'_>, ExportedImpl)> {
    let mut rows = Vec::new();
    for &block in crate::impls::source_impl_locs(db, pkg_id) {
        if baml_compiler2_hir::item_data::impl_block_data(db, block).is_default {
            continue;
        }
        let Some(row) = exported_impl_row(db, block) else {
            continue;
        };
        rows.push((block, row));
    }
    // Order by the located form: a root-headed row has no bytes of its own,
    // and a head located by edge path from this package is fixed by the
    // packages' manifests alone — never by what a program calls them.
    rows.sort_by_cached_key(|(_, row)| {
        let located = row
            .try_map_heads::<_, std::convert::Infallible>(&mut |decl| {
                Ok(baml_compiler2_hir::package::located_head(db, pkg_id, decl))
            })
            .unwrap_or_else(|never| match never {});
        borsh::to_vec(&located).expect("ExportedImpl serializes")
    });
    rows
}

/// Fold each file's `file_interface_fragment` into the whole-package interface.
///
/// Winner selection is driven by the resolved `pkg_items.namespaces` (the
/// deterministic `contribs[0]` pick); per-item *lowering* lives in
/// `file_interface_fragment`.
fn fold_package_interface(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageInterface {
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);

    let mut types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType>> = IndexMap::new();
    let mut functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction>> = IndexMap::new();
    let mut values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue>> = IndexMap::new();

    for (ns_path, ns_items) in &pkg_items.namespaces {
        for (name, def) in &ns_items.types {
            let frag = file_interface_fragment(db, def.file(db));
            if let Some(exported) = frag.types.get(name) {
                types
                    .entry(ns_path.clone())
                    .or_default()
                    .insert(name.clone(), exported.clone());
            }
        }
        for (name, def) in &ns_items.values {
            match def {
                Definition::Function(func_loc) => {
                    let frag = file_interface_fragment(db, func_loc.file(db));
                    if let Some(exported) = frag.functions.get(name) {
                        functions
                            .entry(ns_path.clone())
                            .or_default()
                            .insert(name.clone(), exported.clone());
                    }
                }
                Definition::Let(let_loc) => {
                    let frag = file_interface_fragment(db, let_loc.file(db));
                    if let Some(exported) = frag.values.get(name) {
                        values
                            .entry(ns_path.clone())
                            .or_default()
                            .insert(name.clone(), exported.clone());
                    }
                }
                _ => {}
            }
        }
    }

    // Attach each valid `default implements<T> I for T` to its owning
    // `ExportedType::Interface` (BEP-104).
    for (iface_qtn, default_ref) in &crate::impls::package_default_impls(db, pkg_id).0 {
        if let crate::impls::DefaultImplRef::Source(block) = default_ref
            && let Some(row) = exported_impl_row(db, *block)
            && let Some(ns_types) = types.get_mut(iface_qtn.namespace())
            && let Some(ExportedType::Interface { default_impl, .. }) =
                ns_types.get_mut(iface_qtn.name())
        {
            *default_impl = Some(Box::new(row));
        }
    }

    let throw_sets = function_throw_sets(db, pkg_id).clone();
    PackageInterface {
        types,
        functions,
        values,
        throw_sets,
        namespaces: pkg_items.namespaces.keys().cloned().collect(),
        impls: exported_impls(db, pkg_id),
        reexports: IndexMap::new(),
    }
}

// ── Throw sets (the runtime's per-function throw metadata) ─────────────────

/// Decompose a throws surface into its leaf facts (union members flattened,
/// `never` dropped - the empty set IS `never`).
pub fn flatten_ty_to_facts(ty: &Ty) -> BTreeSet<ThrowFact> {
    let mut out = BTreeSet::new();
    collect_leaf_types(ty, &mut out);
    out
}

fn collect_leaf_types(ty: &Ty, out: &mut BTreeSet<Ty>) {
    match ty {
        Ty::Union(members) => {
            for member in members {
                collect_leaf_types(member, out);
            }
        }
        Ty::Never => {}
        other => {
            out.insert(other.clone());
        }
    }
}

/// The package's per-function throw sets, each function's set flattened
/// from its `callable_throws` surface (already transitive: the salsa
/// fixpoint crosses call and package boundaries).
#[salsa::tracked(returns(ref))]
pub fn function_throw_sets(
    db: &dyn baml_compiler2_hir::Db,
    package_id: baml_base::SourceRoot,
) -> FunctionThrowSets {
    let pkg_items = baml_compiler2_hir::package::package_items(db, package_id);
    let mut sets = FunctionThrowSets::default();
    for (ns_path, ns_items) in &pkg_items.namespaces {
        for def in ns_items.values.values() {
            let Definition::Function(func_loc) = def else {
                continue;
            };
            if baml_compiler2_hir::item_data::is_required_interface_method(db, *func_loc) {
                continue;
            }
            let data = baml_compiler2_hir::item_data::function_data(db, *func_loc);
            let key = throw_set_key(ns_path, &data.name);
            let facts = runtime_throw_facts(db, *func_loc);
            sets.direct.insert(key.clone(), facts.clone());
            sets.transitive.insert(key, facts);
        }
    }
    sets
}

/// The types a function may throw, in the runtime boundary's shape: literals
/// widen to their primitives and `void` drops. The same answer for a free
/// function and a method.
pub fn runtime_throw_facts(
    db: &dyn baml_compiler2_hir::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'_>,
) -> BTreeSet<ThrowFact> {
    crate::throw_facts::flatten_declared_ty_to_facts(
        &crate::callable::callable_throws(db, func_loc).0,
    )
    .into_iter()
    // A bare synthetic effect param (`__effect_param_N`, minted for a
    // callback's omitted `throws` clause in `throws int | E`) has no runtime
    // representation and DROPS from the runtime set - the SDK recovers the
    // host-error arm through its untagged decode fallback (TIR's runtime sets
    // never carried the var either). Tagging it as the top type instead would
    // mis-tag the thrown value's wire envelope and break that fallback.
    // Declared generic type parameters (e.g. `function fail<T>(x: T) -> int
    // throws T`) are real runtime frame slots and stay in the set so `.bmeta`
    // (`PackageInterface`) and MIR `RuntimeSignature::throws_type` preserve
    // `throws T`.
    .filter(|fact| {
        !matches!(
            fact,
            Ty::TypeVar(param)
                if !param.is_scoped() && baml_type::is_synthetic_effect_param(param.name())
        )
    })
    .collect()
}

// ── package_resolution_context Salsa query ─────────────────────────────────

#[salsa::tracked(returns(ref))]
pub fn package_resolution_context(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageResolutionContext<'_> {
    let own_items = baml_compiler2_hir::package::package_items(db, pkg_id).clone();
    let dep_interfaces: Vec<(Name, baml_base::SourceRoot, PackageInterface)> = pkg_id
        .dependencies(db)
        .iter()
        .map(|dependency| {
            let iface = package_interface(db, dependency.root).clone();
            (dependency.name.clone(), dependency.root, iface)
        })
        .collect();
    PackageResolutionContext {
        own_items,
        dep_interfaces,
        own: pkg_id,
    }
}

// ── PackageResolutionContext lookup methods ─────────────────────────────────

impl<'db> PackageResolutionContext<'db> {
    /// Resolve a type by path: a bare name in the namespace `ns_context`, or
    /// a fully qualified path (`root.…` in this package, `<edge>.…` in a
    /// dependency), read from the head HIR gives it
    /// ([`baml_compiler2_hir::package::path_head`]). A qualified path is
    /// never read relative to `ns_context`, and a bare name never falls
    /// through into a dependency.
    pub fn resolve_type(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        path: &[Name],
        ns_context: &[Name],
    ) -> Option<(ResolvedSource, Ty)> {
        match baml_compiler2_hir::package::path_head(db, self.own, ns_context, path) {
            PathHead::Package(package) | PathHead::Lang(package) => {
                let (item, namespace) = path[1..].split_last()?;
                if package == self.own {
                    let def = self.own_items.lookup_type(namespace, item)?;
                    return def_to_ty(db, def).map(|ty| (ResolvedSource::Item, ty));
                }
                let dependency = self
                    .dep_interfaces
                    .iter()
                    .any(|(_, dependency, _)| *dependency == package);
                let exported = dependency
                    .then(|| exported_type_row(db, package, namespace, item))
                    .flatten()?;
                let ty = match exported {
                    ExportedType::Class {
                        qtn,
                        generic_params,
                        ..
                    } => crate::lower::reject_holes(&crate::lower::class_lowering_ty(
                        baml_compiler2_hir::package::lang_roots(db),
                        qtn.clone(),
                        generic_params
                            .iter()
                            .cloned()
                            .map(baml_type::LoweringTy::TypeVar)
                            .collect(),
                    )),
                    _ => exported.to_ty(),
                };
                Some((ResolvedSource::Builtin, ty))
            }
            PathHead::Plain => {
                let [item] = path else {
                    return None;
                };
                let def = self.own_items.lookup_type(ns_context, item)?;
                def_to_ty(db, def).map(|ty| (ResolvedSource::Item, ty))
            }
        }
    }

    /// Resolve a function/value by path, preserving source versus source-less
    /// ownership in the result: a bare name in the namespace `ns_context`,
    /// or a fully qualified path, as in [`Self::resolve_type`].
    pub fn resolve_value(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        path: &[Name],
        ns_context: &[Name],
    ) -> Option<ResolvedValue<'db>> {
        match baml_compiler2_hir::package::path_head(db, self.own, ns_context, path) {
            PathHead::Package(package) | PathHead::Lang(package) => {
                let (item, namespace) = path[1..].split_last()?;
                if package == self.own {
                    return self
                        .own_items
                        .lookup_value(namespace, item)
                        .map(ResolvedValue::Source);
                }
                if !self
                    .dep_interfaces
                    .iter()
                    .any(|(_, dependency, _)| *dependency == package)
                {
                    return None;
                }
                if is_served_from_interface(db, package) {
                    return extern_function_named(db, package, namespace, item)
                        .map(ResolvedValue::External)
                        .or_else(|| {
                            mounted_let_named(db, package, namespace, item)
                                .map(ResolvedValue::ExternalLet)
                        });
                }
                baml_compiler2_hir::package::package_items(db, package)
                    .lookup_value(namespace, item)
                    .map(ResolvedValue::Source)
            }
            PathHead::Plain => {
                let [item] = path else {
                    return None;
                };
                self.own_items
                    .lookup_value(ns_context, item)
                    .map(ResolvedValue::Source)
            }
        }
    }
}

/// Convert a Definition to Ty (own-package path), or `None` when `def` is not
/// a type definition — `lookup_type` searches the type namespace, so the
/// non-type arms are unreachable for its results, but a caller that resolved
/// `def` some other way gets a resolution failure rather than a stand-in type.
fn def_to_ty<'db>(db: &'db dyn baml_compiler2_hir::Db, def: Definition<'db>) -> Option<Ty> {
    use baml_compiler2_hir::item_data::{enum_data, interface_data, type_alias_data};
    let qtn = |name: &Name| qualify_def(db, def, name);
    match def {
        // The class at its own generic params, a builtin's carrier bridged
        // to the builtin, as for a dependency's row in `resolve_type`.
        Definition::Class(loc) => Some(crate::lower::class_self_ty(db, loc)),
        Definition::Interface(loc) => Some(Ty::Interface(
            qtn(&interface_data(db, loc).name),
            Box::new([]),
            Box::new([]),
        )),
        Definition::Enum(loc) => Some(Ty::Enum(qtn(&enum_data(db, loc).name))),
        Definition::TypeAlias(loc) => Some(Ty::TypeAlias(qtn(&type_alias_data(db, loc).name))),
        Definition::Function(_) | Definition::Let(_) => None,
    }
}
