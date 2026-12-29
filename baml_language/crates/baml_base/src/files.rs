//! File management with Salsa 2022 API.
//!
//! Defines the core structures for accessing file contents and paths, and the
//! source-root model that partitions those files into packages
//! (rust-analyzer's `SourceRoot` shape).

#[cfg(feature = "salsa")]
use std::sync::Arc;

#[cfg(feature = "salsa")]
use text_size::TextRange;

#[cfg(feature = "salsa")]
use crate::{Expansion, FileId, Name, SourcePath};

/// What kind of package a [`SourceRoot`] holds. Drives editability,
/// diagnostics publication, dependency resolution policy, and the position
/// of the root's files in every whole-program index space.
///
/// Variants are declared in table order (see [`SourceRootTable`]):
/// `Stdlib` < `Dependency` < `Workspace` < `Dynamic`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceRootKind {
    /// Embedded stdlib source (`baml_builtins2`). Read-only, never published
    /// to editors as diagnostics, and always first in every index space.
    Stdlib,
    /// A read-only source-bearing dependency package resolved at build time
    /// (a `[dependencies]` entry — path, registry, ...).
    Dependency,
    /// A user project: editable, diagnosed, watched, emitted.
    Workspace,
    /// A package loaded at run time (a runtime mount's stub units).
    /// Always last, so runtime-loaded code never
    /// shifts the indices of the statically compiled prefix.
    Dynamic,
}

/// One dependency edge: the name `root` is spelled by in the depending
/// package, and the package it reaches.
///
/// Names live on edges, never on packages (rust-analyzer's `Dependency {
/// crate_id, name }`): two packages may reach one root under different names,
/// and a root needs no name of its own to be depended on. A package's
/// [`SourceRoot::self_name`] is display metadata and the default edge name a
/// manifest offers; it is never an identity.
#[cfg(feature = "salsa")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Dependency {
    /// The spelling `root`'s items are qualified by inside the depending
    /// package (`baml` in `baml.Array`).
    pub name: Name,
    pub root: SourceRoot,
}

/// Which package a manifest claims to be: a name, and where and by whom it is
/// published (BEP-085).
///
/// A claim is an assertion, not an identity: the compiler and runtime never
/// compare or index packages by it, and two packages may make the same
/// claim. It is hashed into the package's interface and so into its
/// compilation unit, and tooling decides what the claim is worth.
///
/// The version is not here but beside it, in [`PackageClaim`]: this is in the
/// interface that dependents compile against, and a release that leaves the
/// interface alone must leave their builds alone.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
pub struct ClaimedIdentity {
    /// URL of the package repository. `None` is the default repository.
    pub registry: Option<String>,
    /// The publishing organization. `None` for a local, dynamically loaded,
    /// or builtin package.
    pub organization: Option<String>,
    pub name: Option<String>,
}

/// All that a package's manifest claims (BEP-085): which package it is, which
/// its interface states, and which version, which only its compiled unit does.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
pub struct PackageClaim {
    pub identity: ClaimedIdentity,
    pub version: Option<String>,
}

/// Input: one source root — the files of exactly one package. The root IS
/// the package: package identity is this input's id, and every package-level
/// query is keyed on it.
///
/// A root has no location. Each file's path is relative to it, namespaces are
/// named by the folders in that path ([`crate::namespace`]), and whoever loaded
/// the package knows which directory it came from. Per-root inputs
/// (rather than one big table payload) keep invalidation scoped: adding or
/// removing a file in one root bumps only that root's `files`, so another
/// package's file-set-derived queries are untouched.
// NOT `(debug)`: `SourceRoot::files` and `SourceFile::source_root` point at
// each other, so field-printing Debug impls on both sides would recurse
// until stack overflow the first time anyone logs a file. The root prints
// id-only (impl below); `SourceFile`'s field-level Debug prints the root as
// that id and terminates.
#[cfg(feature = "salsa")]
#[salsa::input]
pub struct SourceRoot {
    #[returns(clone)]
    pub kind: SourceRootKind,

    /// The package's own name: `[package].name` from its manifest, or the
    /// language-fixed name of a stdlib package. `None` for an unnamed package
    /// (a project with no manifest, a runtime-compiled package).
    ///
    /// Display metadata and the default name a dependent spells this package
    /// by; never compared for identity — the root id is the identity, and the
    /// name a package is reached by lives on the depending package's edge
    /// ([`Dependency::name`]).
    #[returns(clone)]
    pub self_name: Option<Name>,

    /// Files in this root. A `ProjectDatabase` keeps them in path order, so a
    /// package's artifacts do not depend on the order its files were loaded in.
    #[returns(ref)]
    pub files: Vec<SourceFile>,

    /// Omit test/testset registrars from the compiler's semantic input. Used
    /// by SDK generation so test bodies, closures, constants, and interface
    /// rows never enter the persisted program. Normal compilation includes
    /// tests by default.
    #[default]
    #[returns(clone)]
    pub exclude_tests: bool,

    /// The file that a test runner has added to run the package's tests. It is
    /// one of [`Self::files`], and nothing that it declares is the user's.
    #[default]
    #[returns(clone)]
    pub test_driver: Option<SourceFile>,

    /// What the package's manifest claims it is. Empty for a package with
    /// no manifest. Unlike [`Self::self_name`] it names nothing the compiler
    /// resolves or renders: it is metadata the package's hashes cover. A
    /// package served from its interface has no version here.
    #[default]
    #[returns(clone)]
    pub claim: PackageClaim,

    /// The package's serialized compiler interface (`borsh(PackageInterface)`,
    /// versioned as a `baml_artifact`), when the package is served from one
    /// instead of from source: a runtime mount, or a precompiled stdlib
    /// package in a runtime compile. When present it is the semantic
    /// authority for the package: consumers resolve the package's items
    /// from it alone, and the root has no files.
    #[returns(ref)]
    pub interface: Option<Vec<u8>>,

    /// The packages this package may reach, each under the name it spells
    /// them by. The whole dependency graph is the union of these per-root
    /// edge lists; a root reaches nothing it does not list.
    #[returns(ref)]
    pub dependencies: Vec<Dependency>,
}

#[cfg(feature = "salsa")]
impl std::fmt::Debug for SourceRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Id-only by design: printing `files` would recurse through
        // `SourceFile::source_root` — see the comment on the struct.
        f.debug_tuple("SourceRoot")
            .field(&salsa::plumbing::AsId::as_id(self))
            .finish()
    }
}

/// Session-local order: by salsa id, i.e. creation order.
///
/// The type algebra requires `Ord` on a nominal head (`baml_type::Head`) to
/// keep its working forms sorted, and a package IS a root, so the root must
/// be orderable. This order is a fact about the session and nothing else: a
/// loader may create the same roots in another order. Nothing written or
/// rendered may follow it. A type the checker normalizes is written in the
/// order of the package it is compiled for
/// (`baml_compiler2_hir::package::written_package_order`), and every
/// artifact boundary spells a root by how it is reached.
#[cfg(feature = "salsa")]
impl PartialOrd for SourceRoot {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(feature = "salsa")]
impl Ord for SourceRoot {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        salsa::plumbing::AsId::as_id(self).cmp(&salsa::plumbing::AsId::as_id(other))
    }
}

/// Input: the ordered set of source roots in the database.
///
/// Order invariant (enforced by the concrete database): all `Stdlib` roots,
/// then `Dependency`, then `Workspace`, then `Dynamic` roots — i.e. sorted by
/// [`SourceRootKind`]'s declaration order. Whole-program iteration
/// (emit's index spaces, MIR's type tags) follows this order, which is what
/// keeps the stdlib a stable prefix of every index space independent of user
/// code — the precondition for splicing a precompiled stdlib `Program` slice
/// into any project's compile.
#[cfg(feature = "salsa")]
#[salsa::input(debug)]
pub struct SourceRootTable {
    #[returns(ref)]
    pub roots: Vec<SourceRoot>,
}

/// Input structure representing a source file in the compilation.
///
/// This is a salsa input, which means it's the primary way to provide
/// source text to the compiler. The struct itself just stores an ID,
/// with the actual data stored in the salsa database.
#[cfg(feature = "salsa")]
#[salsa::input(debug)]
pub struct SourceFile {
    /// Source text for the file
    #[returns(ref)]
    pub text: String,

    /// Where the file is within its package. Where it is on disk is not an
    /// input of the compiler.
    #[returns(ref)]
    pub path: SourcePath,

    /// The FileId associated with this source file.
    ///
    /// Used to create lightweight Span values that can be embedded in tokens.
    /// This allows spans to identify their source file without carrying
    /// the full SourceFile reference (which is a Salsa-tracked entity).
    #[returns(clone)]
    pub file_id: FileId,

    /// The source root this file belongs to.
    ///
    /// An input *fact* set at creation by the database owner, not a tracked
    /// derivation: reading it records a dependency on this field only, so
    /// adding or removing an unrelated root never invalidates a file's
    /// package identity. A file revived from a remove/re-add cycle must have
    /// this field re-set — the owning root may have changed.
    #[returns(clone)]
    pub source_root: SourceRoot,

    /// How [`Self::text`] was made from the file on disk, when the file uses
    /// macros. Compiler phases read `text` alone. Whatever shows a place in the
    /// file to a person reads [`Self::written_text`] and [`Self::written_range`].
    #[default]
    #[returns(ref)]
    pub expansion: Option<Arc<Expansion>>,
}

#[cfg(feature = "salsa")]
impl SourceFile {
    /// The text the user wrote: [`Self::text`] before its macros were run.
    pub fn written_text(self, db: &dyn salsa::Database) -> &str {
        match self.expansion(db) {
            Some(expansion) => &expansion.written,
            None => self.text(db),
        }
    }

    /// The code at `range` of [`Self::text`] as a person should see it: a text and
    /// the range in it. That is the text of the user if `comptime` code was there,
    /// and otherwise what macros made of it.
    pub fn shown(self, db: &dyn salsa::Database, range: TextRange) -> (&str, TextRange) {
        match self.expansion(db) {
            Some(expansion) if let Some(range) = expansion.with_comptime(range) => {
                (&expansion.written, range)
            }
            _ => (self.text(db), range),
        }
    }

    /// Where the code at `range` of [`Self::text`] is in [`Self::written_text`].
    /// For code that a macro wrote, that is the `#[...]`.
    pub fn written_range(self, db: &dyn salsa::Database, range: TextRange) -> TextRange {
        match self.expansion(db) {
            Some(expansion) => expansion.written_range(range),
            None => range,
        }
    }
}
