//! The wire's dependency table: how an artifact — a package interface blob,
//! a compilation unit — locates the packages its rows and imports name.
//!
//! Packages have no global identity: a package is named only by the edges
//! that reach it, and two consumers may reach one package under different
//! names. So an artifact never names a foreign declaration by a spelling a
//! reader would have to look up; it names the declaration's package by a SLOT
//! in its own [`Locator`] table:
//! - a direct dependency by the edge the artifact's package reaches it under
//!   plus the interface digest the compile assumed (`Direct { edge, digest }`),
//! - a language prelude package by toolchain identity (`Prelude(LangPackage)`),
//! - a transitive dependency purely by its content digest
//!   (`Transitive { digest }`), independent of which intermediate route
//!   discovered it so diamond dependencies unify cleanly on one hash.

use baml_base::Name;
use borsh::{BorshDeserialize, BorshSerialize};

/// SHA-256 over a package interface's payload: the surface a compile assumed
/// of a dependency, checked wherever the artifact is bound to a package.
pub type Digest = [u8; 32];

/// A slot in an artifact's dependency table. Slot `0` is the artifact's own
/// package and is never stored; slot `k >= 1` is `dependencies[k - 1]`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub struct DepSlot(pub u32);

impl DepSlot {
    /// The artifact's own package. As an IMPORT's slot it is used by a
    /// package's init tail, which reaches the package's declarations through
    /// it; a unit's own declarations are locals.
    pub const SELF: Self = Self(0);

    #[must_use]
    pub fn is_self(self) -> bool {
        self == Self::SELF
    }

    /// The slot for entry `index` of a dependency table.
    #[must_use]
    pub fn of_dependency_index(index: usize) -> Self {
        Self(u32::try_from(index + 1).expect("dependency tables fit u32"))
    }

    /// The dependency-table entry this slot names, or `None` for
    /// [`Self::SELF`].
    #[must_use]
    pub fn dependency_index(self) -> Option<usize> {
        self.0.checked_sub(1).map(|k| k as usize)
    }
}

/// One entry of an artifact's dependency table: how the artifact's own
/// package binds the package assigned to the slot.
///
/// One entry per package ROOT — a package reached through multiple paths in a
/// diamond dependency is one content-addressed entry.
#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Locator {
    /// A direct dependency: `edge` in the artifact's own edge table, bound
    /// only to a package whose interface payload has `digest` — the surface
    /// this compile read of it. The digest is Merkle over the dependency's
    /// own table, so it covers everything the dependency's interface names.
    Direct { edge: Name, digest: Digest },
    /// A language package, by identity: bound to the installed package of
    /// that kind, not located through any edge table. It has no payload by
    /// design: the toolchain pairing is the build fingerprint's.
    Prelude(baml_base::LangPackage),
    /// A transitive dependency, identified purely by the SHA-256 content
    /// `digest` of its interface payload (`BcuMeta::payload_digest`).
    ///
    /// Carrying only `digest` (no discovery route) makes transitive dependency
    /// identity invariant across diamond graphs (`A -> {B, C} -> D`) and
    /// intermediate edge renames.
    Transitive { digest: Digest },
}

impl Locator {
    /// The edge name in the artifact's own edge table for a direct dependency,
    /// or `None` for a prelude or content-addressed transitive entry.
    #[must_use]
    pub fn edge(&self) -> Option<&Name> {
        match self {
            Self::Direct { edge, .. } => Some(edge),
            Self::Prelude(_) | Self::Transitive { .. } => None,
        }
    }

    /// The interface payload digest binding this dependency, or `None` for a
    /// language prelude entry (bound by toolchain identity).
    #[must_use]
    pub fn digest(&self) -> Option<Digest> {
        match self {
            Self::Direct { digest, .. } | Self::Transitive { digest } => Some(*digest),
            Self::Prelude(_) => None,
        }
    }
}

/// A package located by the edges that reach it from an artifact's owning
/// package: the edge names hop by hop, empty for the owning package itself.
///
/// Unlike a [`DepSlot`], which indexes ONE artifact's table, a path means the
/// same package in every artifact of the owning package — its unit and its
/// tail — because an edge table is fixed by its
/// package's manifest. An identity component that several artifacts must
/// agree on (an impl-provided body's key), and a seed a later compile reads
/// back (a cached throw fact), is therefore spelled by path, never by slot
/// and never by a name the program happens to give the package.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub struct EdgePath(pub Vec<Name>);

impl EdgePath {
    /// The owning package itself.
    #[must_use]
    pub const fn own() -> Self {
        Self(Vec::new())
    }

    /// Whether this is the owning package itself.
    #[must_use]
    pub fn is_own(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Display for EdgePath {
    /// The path as source would write it from the owning package: `root` for
    /// the package itself, the edge names dotted otherwise.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_own() {
            return f.write_str("root");
        }
        for (index, edge) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(".")?;
            }
            f.write_str(edge.as_str())?;
        }
        Ok(())
    }
}
