//! Interned locations: the stable identity of each item, one struct per kind.

use baml_base::SourceFile;

use crate::ids::LocalItemId;

macro_rules! item_locs {
    ($($(#[$doc:meta])* $loc:ident,)*) => {$(
        $(#[$doc])*
        #[salsa::interned(debug)]
        pub struct $loc<'db> {
            #[returns(clone)]
            pub file: SourceFile,
            #[returns(clone)]
            pub id: LocalItemId,
        }
    )*};
}

item_locs! {
    FunctionLoc,
    ClassLoc,
    EnumLoc,
    InterfaceLoc,
    TypeAliasLoc,
    LetLoc,
    /// An `implements` block, in-body or out-of-body. Impls are not
    /// name-addressable, so this is intentionally absent from `Definition`.
    ImplLoc,
}

// ── Provenance ───────────────────────────────────────────────────────────────

/// A reference to a possibly-external declaration, algebraic over PROVENANCE.
///
/// Every entity kind that can arrive from outside the compiling database's
/// sources (functions, classes, enums, interfaces, impls, type aliases, lets) is
/// referenced through this ONE shape rather than through partial
/// `*Loc`-keyed maps whose live-only domain a reader cannot see. The variant
/// determines which questions are even answerable:
///
/// - [`DeclRef::Source`] — source available: type-checked by this database,
///   every salsa query answers. Where its compiled artifact comes from
///   (emitted here, spliced from the precompiled stdlib, reused clean) is
///   PLACEMENT, a separate axis that emit's placement registry owns —
///   resolution never depends on cache state, so provenance is two-valued.
/// - [`DeclRef::External`] — no source: the declaration is known only
///   through a package interface (a mounted blob, the precompiled stdlib in
///   a runtime compile). Only its exported shape is askable; it has no
///   slot, no pooled object, no body. `E` is a kind-specific interned extern
///   identity, minted ONCE at the interface boundary from the lookup key —
///   downstream code compares ids and reads rows through memoized queries,
///   never by re-resolving name bundles.
///
/// `L` is the kind's `*Loc` type (salsa's macros take no generics, so the
/// seven loc structs stay concrete and this enum is generic over them); `E`
/// is the kind's extern-loc type, defined where the exported rows live.
/// Equality is declaration identity: two refs are equal iff they name the
/// same source item or the same exported row.
///
/// There are deliberately no one-sided projections (`source_loc()` /
/// `external()`): every consumer matches both arms, so handling one lane
/// and dropping the other is a compile error, never a silent `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeclRef<L, E> {
    /// Source available: type-checked by this database.
    Source(L),
    /// Source unavailable: shape known only through a package interface.
    External(E),
}
