//! Phase 1 input validation and dependency locator binding.

use baml_base::LangPackage;
use baml_type::wire::{Dependencies, Digest};
use rustc_hash::FxHashSet;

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

        debug_assert!(
            input
                .meta_digest
                .is_none_or(|known| known == input.meta.payload_digest()),
            "the caller's digest of package `{}`'s interface is of another one",
            input.display_name
        );
        let actual = input
            .meta_digest
            .unwrap_or_else(|| input.meta.payload_digest());
        if input.module.meta_digest != actual {
            return Err(MirLinkError::MetaDigestMismatch {
                package: input.display_name.clone(),
                expected: input.module.meta_digest,
                actual,
            });
        }
        meta_digests.push(actual);
    }

    // 2. Bind each package's dependency slots by the edges that lead to them.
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

/// A link's packages, as a dependency table is bound against them.
struct LinkGraph<'a, 'p> {
    inputs: &'a [MirPackageInput<'p>],
    meta_digests: &'a [Digest],
}

impl baml_type::wire::PackageGraph for LinkGraph<'_, '_> {
    type Package = PackageIdx;

    fn language(&self, language: LangPackage) -> Option<PackageIdx> {
        find_language_package(self.inputs, language)
    }

    /// A language package is bound by identity, never through an edge.
    fn edge(&self, from: PackageIdx, edge: &baml_base::Name) -> Option<PackageIdx> {
        self.inputs[from.as_usize()]
            .edges
            .iter()
            .find(|candidate| candidate.name == *edge)
            .map(|found| found.target)
            .filter(|target| matches!(self.inputs[target.as_usize()].kind, PackageKind::Ordinary))
    }

    fn interface(&self, package: PackageIdx) -> baml_type::wire::InterfaceCheck {
        baml_type::wire::InterfaceCheck::Digest(self.meta_digests[package.as_usize()])
    }
}

fn bind_package_deps(
    inputs: &[MirPackageInput<'_>],
    meta_digests: &[Digest],
    owner: PackageIdx,
    dependencies: &Dependencies,
) -> Result<Vec<PackageIdx>, MirLinkError> {
    let graph = LinkGraph {
        inputs,
        meta_digests,
    };
    baml_type::wire::bind(&graph, owner, dependencies).map_err(|source| {
        MirLinkError::DependencyTable {
            package: inputs[owner.as_usize()].display_name.clone(),
            source,
        }
    })
}
