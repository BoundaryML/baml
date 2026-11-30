//! What a class or enum declaration belongs to.

use std::sync::OnceLock;

use crate::HeapPtr;

/// What a class or enum declaration belongs to. Interfaces and type aliases
/// always belong to a package (nothing mints them anonymously), so they
/// carry the package pointer directly.
#[derive(Clone, Debug)]
pub enum Owner {
    /// The package that declared it: a static package (assigned at load), or
    /// the runtime package that compiled it. A GC edge: reaching the
    /// declaration keeps its package — and so its globals and dependencies
    /// — alive.
    Package(HeapPtr),
    /// No package: a declaration minted through `reflect`, reachable only by
    /// reference (its name is display). It holds what a package would hold
    /// for it — the `Object::ImplRule`s witnessing the interfaces it
    /// implements, alive exactly as long as it is. A `with_types` view
    /// exports such a declaration through an edge whose target is the
    /// declaration itself ([`Edge`](super::Edge)), and the compile seam gives
    /// it a root of its own. The witnesses are set once, when they are
    /// registered, through a `OnceLock`: readers see none or all of them,
    /// never a declaration's witnesses changing.
    Anonymous { witnesses: OnceLock<Box<[HeapPtr]>> },
}

impl Owner {
    /// A declaration no package has claimed: every minted declaration's
    /// state, and a decoded compiled declaration's until the loader assigns
    /// its package.
    #[must_use]
    pub const fn anonymous() -> Self {
        Self::Anonymous {
            witnesses: OnceLock::new(),
        }
    }

    /// Register an anonymous declaration's witness rules. Once: a second
    /// registration is a protocol error, and a package-owned declaration has
    /// no witnesses of its own.
    pub fn set_witnesses(&self, rules: Box<[HeapPtr]>) {
        match self {
            Self::Anonymous { witnesses } => witnesses
                .set(rules)
                .unwrap_or_else(|_| unreachable!("a class's witnesses are registered once")),
            Self::Package(_) => unreachable!("a package-owned declaration holds no witnesses"),
        }
    }

    /// The package, if the declaration belongs to one.
    #[must_use]
    pub fn package(&self) -> Option<HeapPtr> {
        match self {
            Self::Package(package) => Some(*package),
            Self::Anonymous { .. } => None,
        }
    }

    /// The rules witnessing interfaces for an anonymous declaration. Empty
    /// for a package-owned one: its rules are its package's.
    #[must_use]
    pub fn witnesses(&self) -> &[HeapPtr] {
        match self {
            Self::Package(_) => &[],
            Self::Anonymous { witnesses } => witnesses.get().map_or(&[], |rules| &rules[..]),
        }
    }

    /// Every heap edge the owner carries, for the collector to repoint.
    pub fn edges_mut(&mut self) -> &mut [HeapPtr] {
        match self {
            Self::Package(package) => std::slice::from_mut(package),
            Self::Anonymous { witnesses } => {
                witnesses.get_mut().map_or(&mut [], |rules| &mut rules[..])
            }
        }
    }
}

impl Owner {
    /// How the declaration this owns is named, given its path — see
    /// [`declaration_name`].
    #[must_use]
    pub fn name_of(&self, path: &super::LocalName) -> crate::DeclarationName {
        declaration_name(self.package(), path)
    }
}

/// How the declaration at `path` is named, given the package that owns it.
///
/// A declaration carries only its own coordinates — its path inside its
/// package. The package half of its name is not the declaration's to state:
/// it is its package's display label
/// ([`Package::name`](super::Package::name)), read here off the package at
/// the moment a name is wanted. So no declaration stores a qualified name.
///
/// The result is for display, and no more identifying than the label is:
/// two declarations in two packages labelled alike render alike. A
/// declaration's identity is its tag, and its object.
///
/// With no package (`None`: a declaration minted through `reflect`, or a
/// compiled one the loader has not yet placed), the name is the path alone.
#[must_use]
pub fn declaration_name(
    package: Option<HeapPtr>,
    path: &super::LocalName,
) -> crate::DeclarationName {
    match package.and_then(package_label) {
        Some(label) => crate::DeclarationName::Declared(path.under(&label)),
        None => crate::DeclarationName::Anonymous(baml_base::Name::new(path.to_string())),
    }
}

/// The display label of the package at `package` ([`super::Package::name`]),
/// or `None` for a null pointer — a declaration or function no package has
/// placed yet. Lossy display only, as the label is.
#[must_use]
pub fn package_label(package: HeapPtr) -> Option<baml_base::Name> {
    if package.is_null() {
        return None;
    }
    // SAFETY: a declaration's package is a GC edge of the declaration —
    // traced and forwarded with it — so it is live wherever the declaration
    // is, which the caller's heap permit (or the compile-time region) holds.
    // Read-only: a package's display name does not change after it is
    // allocated.
    #[expect(
        unsafe_code,
        reason = "a declaration's name reads its package's display name"
    )]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a declaration's owner edge points at a package")
    };
    Some(package.name.clone())
}

/// The compilation unit hash of the package at `package`
/// ([`super::Package::metadata`]), or `None` for a null pointer and for a
/// package no compile produced.
#[must_use]
pub fn package_compilation_unit_hash(
    package: HeapPtr,
) -> Option<crate::identity::CompilationUnitHash> {
    if package.is_null() {
        return None;
    }
    // SAFETY: as in `package_label`: the owner edge keeps the package live
    // wherever the function is. Read-only. A session package's metadata is
    // rewritten by each submission under the session's lease, so this reads
    // the latest submission's.
    #[expect(
        unsafe_code,
        reason = "a function's telemetry metadata reads its package's hash"
    )]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a function's owner edge points at a package")
    };
    package
        .metadata
        .as_ref()
        .map(|metadata| metadata.compilation_unit_hash)
}

/// Whether the package at `package` is one of the language's own
/// ([`super::PackageKind::Language`]); `false` for a null pointer.
#[must_use]
pub fn package_is_language(package: HeapPtr) -> bool {
    if package.is_null() {
        return false;
    }
    // SAFETY: as in `package_label`. Read-only: a package's kind is set when
    // it is allocated and never changes.
    #[expect(unsafe_code, reason = "a function's owner is read for its kind")]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a function's owner edge points at a package")
    };
    matches!(package.kind, super::PackageKind::Language(_))
}

/// The build of the package at `package` ([`super::Package::build_id`]), or
/// `None` for a null pointer and for a package that carries none.
#[must_use]
pub fn package_build_id(package: HeapPtr) -> Option<[u8; 16]> {
    if package.is_null() {
        return None;
    }
    // SAFETY: as in `package_label`: the owner edge keeps the package live
    // wherever the function is. Read-only: a package's build is set when it
    // is allocated and never changes.
    #[expect(
        unsafe_code,
        reason = "a function's telemetry metadata reads its package's build"
    )]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a function's owner edge points at a package")
    };
    package.build_id
}

impl Default for Owner {
    fn default() -> Self {
        Self::anonymous()
    }
}
