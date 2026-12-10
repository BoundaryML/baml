//! Dependency binding: each slot of a unit's or tail's dependency table
//! bound to a package of the set — direct dependencies through the owner's
//! edge table + interface fingerprint, language packages by identity, and
//! transitive dependencies purely by interface digest.

use std::collections::HashMap;

use baml_linker_types::{Digest, Locator, PackageRecord};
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
        let ordinary_by_digest = self.index_ordinary_by_digest();
        PerPackage::try_from_set(self.set, |id, package| {
            Ok(Tables {
                unit: self.bind(id, &package.unit.dependencies, &ordinary_by_digest)?,
                tail: match package.tail {
                    Some(tail) => self.bind(id, &tail.dependencies, &ordinary_by_digest)?,
                    None => Vec::new(),
                },
            })
        })
    }

    fn index_ordinary_by_digest(&self) -> HashMap<Digest, LinkPackageId> {
        let mut by_digest = HashMap::new();
        for id in self.set.ids() {
            let pkg = self.set.package(id);
            if matches!(pkg.kind, PackageKind::Ordinary)
                && let Ok(digest) = baml_artifact::payload_digest(
                    baml_artifact::ArtifactKind::PackageInterface,
                    &pkg.record.interface_blob,
                )
            {
                by_digest.entry(digest).or_insert(id);
            }
        }
        by_digest
    }

    /// Bind one dependency table (a unit's or a tail's):
    /// - `Prelude(language)` binds the set's language package by identity.
    /// - `Direct { edge, digest }` locates `edge` in `owner`'s edge table and
    ///   verifies the bound ordinary package's interface payload has `digest`.
    /// - `Transitive { digest }` binds directly to the ordinary package in the
    ///   set whose interface payload has `digest`, independent of any route.
    fn bind(
        &self,
        owner: LinkPackageId,
        dependencies: &[Locator],
        ordinary_by_digest: &HashMap<Digest, LinkPackageId>,
    ) -> Result<Vec<LinkPackageId>, LinkError> {
        let owner_name = self.set.name(owner);
        let mut bound = Vec::with_capacity(dependencies.len() + 1);
        bound.push(owner);
        for (index, locator) in dependencies.iter().enumerate() {
            match locator {
                Locator::Prelude(language) => {
                    let Some(target) = self.set.language_package(*language) else {
                        return Err(LinkError::MissingLanguagePackage {
                            package: owner_name.clone(),
                            language: *language,
                        });
                    };
                    bound.push(target);
                }
                Locator::Direct { edge, digest } => {
                    let Some(edge_entry) = self
                        .set
                        .package(owner)
                        .edges
                        .iter()
                        .find(|e| e.name == *edge)
                    else {
                        return Err(LinkError::UnknownDependency {
                            package: owner_name.clone(),
                            edge: edge.clone(),
                        });
                    };
                    if edge_entry.kind == EdgeKind::ReExported {
                        return Err(LinkError::invalid(format!(
                            "package `{owner_name}` reaches `{edge}` through a runtime-only \
                             re-export edge"
                        )));
                    }
                    let target = self.set.package(edge_entry.target);
                    match target.kind {
                        PackageKind::Ordinary => {
                            Self::verify_digest(owner_name, edge, *digest, target.record)?;
                        }
                        PackageKind::Language(_) => {
                            return Err(LinkError::invalid(format!(
                                "package `{owner_name}` records an interface fingerprint for the \
                                 prelude package `{edge}`"
                            )));
                        }
                    }
                    bound.push(edge_entry.target);
                }
                Locator::Transitive { digest } => {
                    let Some(&target) = ordinary_by_digest.get(digest) else {
                        return Err(LinkError::invalid(format!(
                            "package `{owner_name}` transitive dependency slot {} with digest \
                             {digest:02x?} was not found in the link set",
                            index + 1,
                        )));
                    };
                    bound.push(target);
                }
            }
        }
        Ok(bound)
    }

    /// The fingerprint law for a direct dependency: the bound package's
    /// interface payload must have the digest the unit was compiled against
    /// (rustc's `(name, crate hash)`) — the edge locates, the digest binds.
    fn verify_digest(
        owner_name: &baml_base::Name,
        edge: &baml_base::Name,
        expected: baml_linker_types::Digest,
        record: &PackageRecord,
    ) -> Result<(), LinkError> {
        let found = baml_artifact::payload_digest(
            baml_artifact::ArtifactKind::PackageInterface,
            &record.interface_blob,
        )
        .map_err(|_| LinkError::MissingInterface {
            package: owner_name.clone(),
            edge: edge.clone(),
        })?;
        if found != expected {
            return Err(LinkError::InterfaceMismatch {
                package: owner_name.clone(),
                edge: edge.clone(),
                expected,
                found,
            });
        }
        Ok(())
    }
}
