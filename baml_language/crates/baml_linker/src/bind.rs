//! Dependency binding: each slot of a unit's or tail's dependency table
//! bound to a package of the set: a language package by identity, any other by
//! the edges that lead to it, checked against its interface fingerprint.

use baml_linker_types::{Dependencies, PackageRecord};
use baml_type::wire::InterfaceCheck;
use bex_vm_types::types::{EdgeKind, PackageKind};

use super::{LinkError, LinkPackageId, Linker, PerPackage};

/// A package's bound dependency tables: its unit's and its tail's, each
/// indexed by [`DepSlot`](baml_linker_types::DepSlot) (slot 0 is the package
/// itself).
pub(super) struct Tables {
    pub(super) unit: Vec<LinkPackageId>,
    pub(super) tail: Vec<LinkPackageId>,
}

impl Linker<'_, '_> {
    pub(super) fn bind_all(&self) -> Result<PerPackage<Tables>, LinkError> {
        PerPackage::try_from_set(self.set, |id, package| {
            Ok(Tables {
                unit: self.bind(id, &package.unit.dependencies)?,
                tail: match package.tail {
                    Some(tail) => self.bind(id, &tail.dependencies)?,
                    None => Vec::new(),
                },
            })
        })
    }

    /// Bind one dependency table (a unit's or a tail's) against the set
    /// ([`baml_type::wire::bind`]): a language package by identity, any other
    /// by the edges that lead to it, checked against the interface digest the table records.
    fn bind(
        &self,
        owner: LinkPackageId,
        dependencies: &Dependencies,
    ) -> Result<Vec<LinkPackageId>, LinkError> {
        use baml_type::wire::BindError;
        let package = self.set.name(owner);
        // The first edge of the owner's that reaches a slot, as errors name it.
        let edge_of = |slot: baml_linker_types::DepSlot| dependencies.direct_edge(slot).cloned();
        baml_type::wire::bind(self, owner, dependencies).map_err(|error| match &error {
            BindError::MissingLanguage { language, .. } => LinkError::MissingLanguagePackage {
                package: package.clone(),
                language: *language,
            },
            // An edge of the owner's that locates nothing: say which of the
            // three reasons it is.
            BindError::UnknownEdge { from, edge, .. } if from.is_self() => {
                let found = self
                    .set
                    .package(owner)
                    .edges
                    .iter()
                    .find(|e| e.name == *edge);
                match found {
                    None => LinkError::UnknownDependency {
                        package: package.clone(),
                        edge: edge.clone(),
                    },
                    Some(found) if found.kind == EdgeKind::ReExported => {
                        LinkError::invalid(format!(
                            "package `{package}` reaches `{edge}` through a runtime-only \
                             re-export edge"
                        ))
                    }
                    Some(_) => LinkError::invalid(format!(
                        "package `{package}` records an interface fingerprint for the prelude \
                         package `{edge}`"
                    )),
                }
            }
            BindError::MissingInterface { slot } => match edge_of(*slot) {
                Some(edge) => LinkError::MissingInterface {
                    package: package.clone(),
                    edge,
                },
                None => LinkError::invalid(format!("package `{package}`: {error}")),
            },
            BindError::DigestMismatch {
                slot,
                expected,
                actual,
            } => match edge_of(*slot) {
                Some(edge) => LinkError::InterfaceMismatch {
                    package: package.clone(),
                    edge,
                    expected: *expected,
                    found: *actual,
                },
                None => LinkError::invalid(format!("package `{package}`: {error}")),
            },
            BindError::UnknownEdge { .. }
            | BindError::Diverges { .. }
            | BindError::Malformed { .. } => {
                LinkError::invalid(format!("package `{package}`: {error}"))
            }
        })
    }
}

impl baml_type::wire::PackageGraph for Linker<'_, '_> {
    type Package = LinkPackageId;

    fn language(&self, language: baml_base::LangPackage) -> Option<LinkPackageId> {
        self.set.language_package(language)
    }

    /// Only a dependency edge to an ordinary package locates one: a language
    /// package is bound by identity, and a re-export edge exists at run time
    /// alone.
    fn edge(&self, from: LinkPackageId, edge: &baml_base::Name) -> Option<LinkPackageId> {
        self.set
            .package(from)
            .edges
            .iter()
            .find(|candidate| candidate.name == *edge && candidate.kind == EdgeKind::Dependency)
            .map(|found| found.target)
            .filter(|target| matches!(self.set.package(*target).kind, PackageKind::Ordinary))
    }

    fn interface(&self, package: LinkPackageId) -> InterfaceCheck {
        let record: &PackageRecord = self.set.package(package).record;
        baml_artifact::payload_digest(
            baml_artifact::ArtifactKind::PackageInterface,
            &record.interface_blob,
        )
        .map_or(InterfaceCheck::Missing, InterfaceCheck::Digest)
    }
}
