//! Shared `PackageInterface`-mounting dynamic compiler driver for both
//! Native (`baml_native_compiler`) and WebAssembly (`baml_wasm_compiler`).
//!
//! Zero source replay, zero stdlib source parsing (uses
//! [`crate::ProjectDatabase::ensure_precompiled_stdlib`] whenever stdlib surfaces are
//! provided), and zero mounted dependency MIR lowering: only the newly
//! compiled package is parsed, typechecked, and lowered to [`BcuModule`], then
//! linked against stub [`BcuModule`]s synthesized from mounted [`BcuMeta`]
//! interfaces via [`baml_mir_linker::link_dynamic`].

use std::collections::{BTreeMap, HashMap};

use baml_base::{ClaimedIdentity, LangPackage, Name, PackageClaim, SourcePath};
use baml_bcu::{BcuMeta, BcuModule, mir::OptLevel};
use baml_compiler2_mir::bcu::lower_package;
use baml_mir_linker::{
    LinkedDynamicProgram, MountedPackageInput, PackageEdge, PackageIdx, PackageKind, link_dynamic,
};
pub use baml_type::dynamic_compile::{DynamicCompileRequest, MountedPackageNode};
use baml_type::wire::DepSlot;

use crate::unit::{
    FullGraph, FullPackage, InvalidGraph, LoadedUnit, Target, UnitDiagnostic, UnitFlags, UnitInput,
    UnitParts, mount_error,
};

/// How an external `PackageIdx` in [`CompiledDynamicPackage::linked`] is
/// reached from the newly compiled package's direct mounts (or stdlib).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynamicPackageOrigin {
    /// Built-in language package (`baml`, `reflect`, etc.).
    Language(LangPackage),
    /// Direct mount edge on the newly compiled package (`alias`).
    Direct { edge: String },
    /// Transitive dependency reached by walking `edge` out of `parent_pkg`.
    Transitive {
        parent_pkg: PackageIdx,
        edge: String,
    },
}

/// Output of [`compile_dynamic_package`]: the linked dynamic MIR program
/// (root package MIR + interface-only stubs), the new package's own serialized
/// `PackageInterface` artifact, and the exact dependency-chain origin of every
/// external `PackageIdx`.
#[derive(Debug, Clone)]
pub struct CompiledDynamicPackage {
    pub linked: LinkedDynamicProgram,
    pub root_meta: BcuMeta,
    pub root_bcu: BcuModule,
    /// `root_meta.encode_artifact()` bytes to bake into `PackageObject::surface`.
    pub surface_bytes: Vec<u8>,
    /// Exact dependency origin for every mounted `PackageIdx` (`0..root_package`).
    pub origins: Vec<DynamicPackageOrigin>,
    /// Non-error diagnostics (warnings) collected during compilation.
    pub warnings: Vec<UnitDiagnostic>,
}

/// The language's packages as the nodes of a request, made from its sources
/// and numbered from `first_id`.
#[must_use]
pub fn language_nodes(first_id: u64) -> Vec<MountedPackageNode> {
    crate::unit::language_interfaces()
        .into_iter()
        .zip(first_id..)
        .map(|((lang, interface_bytes), id)| MountedPackageNode {
            id,
            name: lang.manifest_name().to_owned(),
            lang_name: Some(lang.manifest_name().to_owned()),
            interface_bytes,
            edges: Vec::new(),
        })
        .collect()
}

fn unit_input(
    input: &DynamicCompileRequest,
    process: baml_compiler2_mir::CompilerFlags,
) -> Result<UnitInput, Vec<UnitDiagnostic>> {
    let fail = |message: String| vec![mount_error(message)];
    let node_by_id: HashMap<u64, &MountedPackageNode> =
        input.nodes.iter().map(|node| (node.id, node)).collect();
    let language_of = |node: &MountedPackageNode| {
        node.lang_name
            .as_deref()
            .and_then(LangPackage::from_manifest_name)
    };
    let language: BTreeMap<LangPackage, Vec<u8>> = input
        .nodes
        .iter()
        .filter(|node| !node.interface_bytes.is_empty())
        .filter_map(|node| Some((language_of(node)?, node.interface_bytes.clone())))
        .collect();
    let target = |id: u64| -> Option<Target<u64>> {
        let node = node_by_id.get(&id)?;
        Some(language_of(node).map_or(Target::Package(id), Target::Language))
    };

    let mut edges: BTreeMap<String, Target<u64>> = BTreeMap::new();
    for (alias, id) in &input.direct_mounts {
        let to = target(*id)
            .ok_or_else(|| fail(format!("mounted package `{alias}` (id {id}) not found")))?;
        if edges.insert(alias.clone(), to).is_some_and(|was| was != to) {
            return Err(fail(format!("two packages are mounted as `{alias}`")));
        }
    }
    let packages = input
        .nodes
        .iter()
        .filter(|node| node.lang_name.is_none())
        .map(|node| {
            let edges = node
                .edges
                .iter()
                .filter_map(|(edge, id)| Some((edge.clone(), target(*id)?)))
                .collect();
            let interface = node.interface_bytes.clone();
            (node.id, FullPackage { interface, edges })
        })
        .collect();
    let (graph, _) = FullGraph { packages }
        .sparse(&edges)
        .map_err(|err| match err {
            InvalidGraph::ShadowsLanguagePackage(alias) => fail(format!(
                "mounted package alias `{alias}` cannot shadow built-in package `{alias}`"
            )),
            InvalidGraph::NoSuchPackage { .. }
            | InvalidGraph::Interface { .. }
            | InvalidGraph::Unbound { .. } => fail(err.to_string()),
        })?;

    let name = &input.package_name;
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(vec![UnitDiagnostic::error(
            "E_INVALID_PACKAGE_NAME",
            format!("invalid package name `{name}`"),
        )]);
    }
    let mut files: BTreeMap<SourcePath, String> = BTreeMap::new();
    for (path, content) in &input.files {
        let parsed = SourcePath::new(path.as_str()).map_err(|err| {
            vec![UnitDiagnostic::error(
                "E_INVALID_FILE_PATH",
                format!("invalid source file path `{path}`: {err}"),
            )]
        })?;
        if files.insert(parsed, content.clone()).is_some() {
            return Err(vec![UnitDiagnostic::error(
                "E_CONFLICTING_PATH",
                format!("source file path `{path}` is given twice"),
            )]);
        }
    }

    UnitInput::new(UnitParts {
        claim: PackageClaim {
            identity: ClaimedIdentity {
                name: Some(input.package_name.clone()),
                ..ClaimedIdentity::default()
            },
            version: None,
        },
        flags: UnitFlags {
            exclude_tests: false,
            unsafe_compilation: process.unsafe_compilation,
        },
        files,
        language,
        graph,
    })
    .map_err(|err| fail(err.to_string()))
}

/// Compiles a single dynamic package against the interfaces of the live
/// packages it mounts, and links it against stubs made from those interfaces.
///
/// The compile is [`crate::unit`]'s: the package is checked in a database that
/// holds `input` and nothing else.
pub fn compile_dynamic_package(
    input: &DynamicCompileRequest,
    opt: OptLevel,
) -> Result<CompiledDynamicPackage, Vec<UnitDiagnostic>> {
    let fail = |message: String| vec![mount_error(message)];
    // A running program compiles with the switches it was started with.
    let process = crate::db::process_compiler_flags();
    let input_unit = unit_input(input, process)?;
    let unit = LoadedUnit::new(&input_unit, process.hot_swap)?;
    let (world, diagnostics) = unit.check();
    let Ok(world) = world else {
        return Err(diagnostics);
    };

    let root_meta = world.export_interface();
    let surface_bytes = root_meta
        .encode_artifact()
        .map_err(|err| fail(format!("encode PackageInterface: {err}")))?;
    let root_bcu = lower_package(&unit.db, unit.root, opt)
        .as_ref()
        .map_err(|err| fail(format!("MIR lowering failed: {err}")))?
        .as_ref()
        .clone();

    // The link's packages: the language's in the order its manifests give,
    // then the mounted ones in the input's order.
    let index = |at: usize| PackageIdx::new(u32::try_from(at).expect("pkg count fits u32"));
    let layout = crate::db::stdlib_layout();
    let mut index_of_language: HashMap<LangPackage, PackageIdx> = HashMap::new();
    let mut mounted: Vec<MountedPackageInput<'_>> = Vec::new();
    let mut origins: Vec<DynamicPackageOrigin> = Vec::new();
    for package in &layout.packages {
        let Some(lang) = LangPackage::from_manifest_name(package.name) else {
            continue;
        };
        let edges = package
            .dependencies
            .iter()
            .filter_map(|(edge, to)| {
                Some(PackageEdge {
                    name: edge.clone(),
                    target: *index_of_language.get(&LangPackage::from_manifest_name(to)?)?,
                })
            })
            .collect();
        index_of_language.insert(lang, index(mounted.len()));
        mounted.push(MountedPackageInput {
            display_name: Name::new(package.name),
            kind: PackageKind::Language(lang),
            edges,
            meta: &unit.language[&lang],
        });
        origins.push(DynamicPackageOrigin::Language(lang));
    }
    // Then the packages the compile could read, in the order of its graph:
    // the link sees the packages and the edges the compile saw.
    let graph = input_unit.graph();
    let first = mounted.len();
    let link_edges = |slot: DepSlot| -> Vec<PackageEdge> {
        graph
            .edges_of(slot)
            .map(|(edge, to)| PackageEdge {
                name: edge.clone(),
                target: index(first + to),
            })
            .collect()
    };
    // How each was first reached. The graph numbers its packages
    // breadth-first, so walking the edge lists in that order finds each one
    // in turn.
    let mut reached: Vec<Option<DynamicPackageOrigin>> = vec![None; graph.interfaces().len()];
    for slot in graph.table().slots() {
        for (edge, to) in graph.edges_of(slot) {
            if reached[to].is_none() {
                let edge = edge.to_string();
                reached[to] = Some(match slot.dependency_index() {
                    None => DynamicPackageOrigin::Direct { edge },
                    Some(parent) => DynamicPackageOrigin::Transitive {
                        parent_pkg: index(first + parent),
                        edge,
                    },
                });
            }
        }
    }
    let metas = graph
        .interfaces()
        .iter()
        .map(|interface| {
            BcuMeta::decode_artifact(interface)
                .unwrap_or_else(|err| unreachable!("the graph decoded it: {err}"))
        })
        .collect::<Vec<_>>();
    for (at, (meta, origin)) in metas.iter().zip(reached).enumerate() {
        mounted.push(MountedPackageInput {
            display_name: Name::new(
                meta.claimed
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("pkg_{at}"))
                    .as_str(),
            ),
            kind: PackageKind::Ordinary,
            edges: link_edges(DepSlot::of_dependency_index(at)),
            meta,
        });
        origins.push(origin.unwrap_or_else(|| unreachable!("every package of a graph is reached")));
    }
    let mut root_edges = link_edges(DepSlot::SELF);
    root_edges.extend(graph.aliases().iter().map(|(edge, lang)| PackageEdge {
        name: Name::new(edge.as_str()),
        target: index_of_language[lang],
    }));

    let root_name = Name::new(
        input_unit
            .claim()
            .identity
            .name
            .as_deref()
            .unwrap_or("dynamic"),
    );
    let linked = link_dynamic(&mounted, root_name, root_edges, &root_meta, &root_bcu)
        .map_err(|err| fail(format!("dynamic MIR link failed: {err}")))?;

    Ok(CompiledDynamicPackage {
        linked,
        root_meta,
        root_bcu,
        surface_bytes,
        origins,
        warnings: diagnostics
            .into_iter()
            .filter(|diagnostic| !diagnostic.is_error())
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_dynamic_package_mounts_cross_namespace_and_transitive_interfaces() {
        // 1. Compile stdlib once to get precompiled stdlib interfaces (like host `PackageObject::surface`).
        let std_nodes = language_nodes(1);
        let mut next_id = 1 + std_nodes.len() as u64;

        // 2. Compile `leaf_a` with namespaced `sub/point.baml` (zero stdlib source parsing!).
        let leaf_a = compile_dynamic_package(
            &DynamicCompileRequest {
                package_name: "leaf".to_owned(),
                files: vec![(
                    "sub/point.baml".to_owned(),
                    "class Point { x: int }\nfunction make_point(x: int) -> Point { Point { x: x } }"
                        .to_owned(),
                )],
                nodes: std_nodes.clone(),
                direct_mounts: vec![],
            },
            OptLevel::One,
        )
        .expect("leaf_a compiles");
        let leaf_a_id = next_id;
        next_id += 1;

        // 3. Compile `mid` mounting `leaf_a` under edge `"inner"`.
        let mut nodes_mid = std_nodes;
        nodes_mid.push(MountedPackageNode {
            id: leaf_a_id,
            name: "leaf".to_owned(),
            lang_name: None,
            interface_bytes: leaf_a.surface_bytes,
            edges: vec![],
        });
        let mid = compile_dynamic_package(
            &DynamicCompileRequest {
                package_name: "mid".to_owned(),
                files: vec![(
                    "mid.baml".to_owned(),
                    "function wrap(n: int) -> inner.sub.Point { inner.sub.make_point(n + 1) }"
                        .to_owned(),
                )],
                nodes: nodes_mid.clone(),
                direct_mounts: vec![("inner".to_owned(), leaf_a_id)],
            },
            OptLevel::One,
        )
        .expect("mid compiles");
        let mid_id = next_id;

        // 4. Compile `consumer` mounting `mid` (accesses transitive `leaf_a.sub.Point`!).
        let mut nodes_consumer = nodes_mid;
        nodes_consumer.push(MountedPackageNode {
            id: mid_id,
            name: "mid".to_owned(),
            lang_name: None,
            interface_bytes: mid.surface_bytes,
            edges: vec![("inner".to_owned(), leaf_a_id)],
        });
        let consumer = compile_dynamic_package(
            &DynamicCompileRequest {
                package_name: "consumer".to_owned(),
                files: vec![(
                    "main.baml".to_owned(),
                    "function run() -> int { mid.wrap(41).x }".to_owned(),
                )],
                nodes: nodes_consumer,
                direct_mounts: vec![("mid".to_owned(), mid_id)],
            },
            OptLevel::One,
        )
        .expect("consumer compiles");

        // Verify `consumer`'s root package has ONLY its own functions (zero stdlib/dep MIR bodies!).
        let root_pkg = consumer
            .linked
            .program
            .package(consumer.linked.program.root_package);
        assert!(
            root_pkg.func_range.len() <= 2,
            "consumer should only compile its own functions, got {:?}",
            root_pkg.func_range
        );
        // Verify transitive origin recorded for `leaf_a`!
        assert!(
            consumer.origins.iter().any(
                |o| matches!(o, DynamicPackageOrigin::Transitive { edge, .. } if edge == "inner")
            ),
            "expected Transitive origin for `inner`, got {:?}",
            consumer.origins
        );
    }
}
