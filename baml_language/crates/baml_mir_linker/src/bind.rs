//! Phase 1 input validation and dependency locator binding.

use std::collections::VecDeque;

use baml_base::LangPackage;
use baml_type::wire::{DepSlot, Digest, Locator};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::types::{MirLinkError, MirPackageInput, PackageIdx, PackageKind};

/// Validate package-graph structural invariants, module integrity, and
/// `meta_digest` equality, then bind every package's `dependencies: Vec<Locator>`
/// into a `DepSlot`-indexed `Vec<PackageIdx>` (`bound[0] = self`).
pub(crate) fn validate_and_bind(
    inputs: &[MirPackageInput<'_>],
    root_package: PackageIdx,
) -> Result<(Vec<Digest>, Vec<Vec<PackageIdx>>), MirLinkError> {
    if root_package.as_usize() >= inputs.len() {
        return Err(MirLinkError::InvalidRootPackage {
            index: root_package.raw(),
            count: inputs.len(),
        });
    }

    if u32::try_from(inputs.len()).is_err() {
        return Err(MirLinkError::ValidationFailed(
            "package count exceeds u32::MAX".to_owned(),
        ));
    }

    // 1. Validate language-package uniqueness, edges, modules, and meta digests.
    let mut seen_languages = FxHashSet::default();
    let mut meta_digests = Vec::with_capacity(inputs.len());

    for input in inputs {
        if let PackageKind::Language(lang) = input.kind
            && !seen_languages.insert(lang)
        {
            return Err(MirLinkError::ValidationFailed(format!(
                "duplicate language package `{lang:?}` (`{}`)",
                input.display_name
            )));
        }

        let mut seen_edges = FxHashSet::default();
        for edge in &input.edges {
            if !seen_edges.insert(&edge.name) {
                return Err(MirLinkError::ValidationFailed(format!(
                    "package `{}` has duplicate edge `{}`",
                    input.display_name, edge.name
                )));
            }
            if edge.target.as_usize() >= inputs.len() {
                return Err(MirLinkError::ValidationFailed(format!(
                    "package `{}` edge `{}` targets out-of-bounds package {}",
                    input.display_name,
                    edge.name,
                    edge.target.raw()
                )));
            }
        }

        input
            .module
            .validate(false)
            .map_err(|source| MirLinkError::InvalidModule {
                package: input.display_name.clone(),
                source,
            })?;

        let actual = input.meta.payload_digest();
        if input.module.meta_digest != actual {
            return Err(MirLinkError::MetaDigestMismatch {
                package: input.display_name.clone(),
                expected: input.module.meta_digest,
                actual,
            });
        }
        meta_digests.push(actual);
    }

    // 2. Bind each package's dependency slots (scoping `Locator::Transitive` to
    //    each owner's reachable dependency closure and rejecting ambiguous digests).
    let mut bound_all = Vec::with_capacity(inputs.len());
    for (pkg_index, input) in inputs.iter().enumerate() {
        let owner = PackageIdx::of(pkg_index);
        let bound = bind_package_deps(inputs, &meta_digests, owner, &input.module.dependencies)?;
        bound_all.push(bound);
    }

    Ok((meta_digests, bound_all))
}

fn find_language_package(inputs: &[MirPackageInput<'_>], lang: LangPackage) -> Option<PackageIdx> {
    inputs
        .iter()
        .enumerate()
        .find_map(|(i, pkg)| (pkg.kind == PackageKind::Language(lang)).then(|| PackageIdx::of(i)))
}

/// Index every ordinary package reachable in `owner`'s transitive dependency
/// closure (excluding `owner` itself) by `.bmeta` digest, mapping each digest
/// to `Some(idx)` when unique or `None` when ambiguous across distinct packages.
fn reachable_ordinary_by_digest(
    inputs: &[MirPackageInput<'_>],
    meta_digests: &[Digest],
    owner: PackageIdx,
) -> FxHashMap<Digest, Option<PackageIdx>> {
    let mut by_digest: FxHashMap<Digest, Option<PackageIdx>> = FxHashMap::default();
    let mut visited: FxHashSet<PackageIdx> = FxHashSet::default();
    let mut queue: VecDeque<PackageIdx> = VecDeque::new();
    visited.insert(owner);
    for edge in &inputs[owner.as_usize()].edges {
        if visited.insert(edge.target) {
            queue.push_back(edge.target);
        }
    }
    while let Some(idx) = queue.pop_front() {
        let input = &inputs[idx.as_usize()];
        if matches!(input.kind, PackageKind::Ordinary) {
            let digest = meta_digests[idx.as_usize()];
            by_digest
                .entry(digest)
                .and_modify(|slot| {
                    if *slot != Some(idx) {
                        *slot = None;
                    }
                })
                .or_insert(Some(idx));
        }
        for edge in &input.edges {
            if visited.insert(edge.target) {
                queue.push_back(edge.target);
            }
        }
    }
    by_digest
}

fn bind_package_deps(
    inputs: &[MirPackageInput<'_>],
    meta_digests: &[Digest],
    owner: PackageIdx,
    dependencies: &[Locator],
) -> Result<Vec<PackageIdx>, MirLinkError> {
    let owner_input = &inputs[owner.as_usize()];
    let mut reachable: Option<FxHashMap<Digest, Option<PackageIdx>>> = None;
    let mut bound = Vec::with_capacity(dependencies.len() + 1);
    // DepSlot(0) = SELF.
    bound.push(owner);

    for (index, locator) in dependencies.iter().enumerate() {
        let current_slot = DepSlot::of_dependency_index(index);
        match locator {
            Locator::Prelude(lang) => {
                let target = find_language_package(inputs, *lang).ok_or_else(|| {
                    MirLinkError::MissingLanguagePackage {
                        package: owner_input.display_name.clone(),
                        language: *lang,
                    }
                })?;
                bound.push(target);
            }
            Locator::Direct { edge, digest } => {
                let target_edge = owner_input
                    .edges
                    .iter()
                    .find(|e| e.name == *edge)
                    .ok_or_else(|| MirLinkError::UnknownDependency {
                        package: owner_input.display_name.clone(),
                        edge: edge.clone(),
                    })?;
                let target_idx = target_edge.target;
                let target_input = &inputs[target_idx.as_usize()];
                if !matches!(target_input.kind, PackageKind::Ordinary) {
                    return Err(MirLinkError::ValidationFailed(format!(
                        "package `{}` direct dependency `{edge}` targets language package `{}`",
                        owner_input.display_name, target_input.display_name
                    )));
                }
                let actual = meta_digests[target_idx.as_usize()];
                if actual != *digest {
                    return Err(MirLinkError::DependencyDigestMismatch {
                        package: owner_input.display_name.clone(),
                        edge: edge.clone(),
                        expected: *digest,
                        actual,
                    });
                }
                bound.push(target_idx);
            }
            Locator::Transitive { digest } => {
                let by_digest = reachable.get_or_insert_with(|| {
                    reachable_ordinary_by_digest(inputs, meta_digests, owner)
                });
                match by_digest.get(digest) {
                    Some(Some(target_idx)) => bound.push(*target_idx),
                    Some(None) => {
                        return Err(MirLinkError::AmbiguousTransitiveDependency {
                            package: owner_input.display_name.clone(),
                            slot: current_slot.0,
                            digest: *digest,
                        });
                    }
                    None => {
                        return Err(MirLinkError::MissingTransitiveDependency {
                            package: owner_input.display_name.clone(),
                            slot: current_slot.0,
                            digest: *digest,
                        });
                    }
                }
            }
        }
    }

    Ok(bound)
}
