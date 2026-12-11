//! Dependency binding: each slot of a unit's or tail's dependency table
//! bound to a package of the set — direct dependencies through the owner's
//! edge table + interface fingerprint, language packages by identity, and
//! transitive dependencies purely by interface digest.

use std::collections::{HashMap, HashSet, VecDeque};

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
        PerPackage::try_from_set(self.set, |id, package| {
            let mut reachable = None;
            Ok(Tables {
                unit: self.bind(id, &package.unit.dependencies, &mut reachable)?,
                tail: match package.tail {
                    Some(tail) => self.bind(id, &tail.dependencies, &mut reachable)?,
                    None => Vec::new(),
                },
            })
        })
    }

    /// Index every ordinary package reachable in `owner`'s transitive dependency
    /// closure (excluding `owner` itself) by its `.bmeta` content digest.
    ///
    /// Maps each digest to `Some(id)` when unique among reachable packages, or
    /// `None` when two distinct reachable packages share the same digest.
    fn reachable_ordinary_by_digest(
        &self,
        owner: LinkPackageId,
    ) -> HashMap<Digest, Option<LinkPackageId>> {
        let mut by_digest: HashMap<Digest, Option<LinkPackageId>> = HashMap::new();
        let mut visited: HashSet<LinkPackageId> = HashSet::new();
        let mut queue: VecDeque<LinkPackageId> = VecDeque::new();
        visited.insert(owner);
        let dependencies = |id: LinkPackageId| {
            let edges = &self.set.package(id).edges;
            edges.iter().filter(|e| e.kind == EdgeKind::Dependency)
        };
        for edge in dependencies(owner) {
            if visited.insert(edge.target) {
                queue.push_back(edge.target);
            }
        }
        while let Some(id) = queue.pop_front() {
            let pkg = self.set.package(id);
            if matches!(pkg.kind, PackageKind::Ordinary)
                && let Ok(digest) = baml_artifact::payload_digest(
                    baml_artifact::ArtifactKind::PackageInterface,
                    &pkg.record.interface_blob,
                )
            {
                by_digest
                    .entry(digest)
                    .and_modify(|slot| {
                        if *slot != Some(id) {
                            *slot = None;
                        }
                    })
                    .or_insert(Some(id));
            }
            for edge in dependencies(id) {
                if visited.insert(edge.target) {
                    queue.push_back(edge.target);
                }
            }
        }
        by_digest
    }

    /// Bind one dependency table (a unit's or a tail's):
    /// - `Prelude(language)` binds the set's language package by identity.
    /// - `Direct { edge, digest }` locates `edge` in `owner`'s edge table and
    ///   verifies the bound ordinary package's interface payload has `digest`.
    /// - `Transitive { digest }` binds directly to the unique ordinary package
    ///   reachable from `owner` whose interface payload has `digest`, independent
    ///   of any intermediate route.
    fn bind(
        &self,
        owner: LinkPackageId,
        dependencies: &[Locator],
        reachable: &mut Option<HashMap<Digest, Option<LinkPackageId>>>,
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
                    let by_digest =
                        reachable.get_or_insert_with(|| self.reachable_ordinary_by_digest(owner));
                    match by_digest.get(digest) {
                        Some(Some(target)) => bound.push(*target),
                        Some(None) => {
                            return Err(LinkError::invalid(format!(
                                "package `{owner_name}` transitive dependency slot {} with digest \
                                 {digest:02x?} is ambiguous across multiple reachable packages",
                                index + 1,
                            )));
                        }
                        None => {
                            return Err(LinkError::invalid(format!(
                                "package `{owner_name}` transitive dependency slot {} with digest \
                                 {digest:02x?} was not found in its reachable dependency closure",
                                index + 1,
                            )));
                        }
                    }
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
