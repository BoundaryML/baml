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

use baml_base::{ClaimedIdentity, LangPackage, Name, PackageClaim, SourcePath, SourceRoot};
use baml_bcu::{BcuMeta, BcuModule, mir::OptLevel};
use baml_compiler2_mir::bcu::lower_package;
use baml_mir_linker::{
    DynamicPackageOrigin, LinkedDynamicProgram, MountedPackageInput, PackageEdge, PackageIdx,
    PackageKind, link_dynamic,
};
pub use baml_type::dynamic_compile::{DynamicCompileRequest, MacroRuns, MountedPackageNode};
use baml_type::wire::DepSlot;

use crate::{
    CheckedWorld, ProjectDatabase,
    unit::{
        FullGraph, FullPackage, InvalidGraph, LoadedUnit, Target, UnitDiagnostic, UnitFlags,
        UnitInput, UnitParts, mount_error,
    },
};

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

/// A package of a running program, in a database that holds it and the interfaces
/// of the live packages it mounts, and nothing else. The compile is
/// [`crate::unit`]'s.
pub struct DynamicPackage {
    unit: LoadedUnit,
    input: UnitInput,
}

impl DynamicPackage {
    pub fn load(input: &DynamicCompileRequest) -> Result<Self, Vec<UnitDiagnostic>> {
        // A running program compiles with the switches it was started with.
        let process = crate::db::process_compiler_flags();
        let input = unit_input(input, process)?;
        let unit = LoadedUnit::new(&input, process.hot_swap)?;
        Ok(Self { unit, input })
    }

    /// The database, and what links a package of it that has the mounts of this
    /// one.
    pub fn parts(&mut self) -> (&mut ProjectDatabase, DynamicLinker<'_>) {
        let linker = DynamicLinker {
            input: &self.input,
            language: &self.unit.language,
        };
        (&mut self.unit.db, linker)
    }

    /// Checks the package and links it against stubs made from the interfaces.
    pub fn compile(&self, opt: OptLevel) -> Result<CompiledDynamicPackage, Vec<UnitDiagnostic>> {
        let (world, diagnostics) = self.unit.check();
        let Ok(world) = world else {
            return Err(diagnostics);
        };
        let linker = DynamicLinker {
            input: &self.input,
            language: &self.unit.language,
        };
        let mut compiled = linker.link(&self.unit.db, self.unit.root, &world, opt)?;
        compiled.warnings = diagnostics
            .into_iter()
            .filter(|diagnostic| !diagnostic.is_error())
            .collect();
        Ok(compiled)
    }
}

/// [`DynamicPackage::load`] and [`DynamicPackage::compile`], for a package without
/// macros.
pub fn compile_dynamic_package(
    input: &DynamicCompileRequest,
    opt: OptLevel,
) -> Result<CompiledDynamicPackage, Vec<UnitDiagnostic>> {
    DynamicPackage::load(input)?.compile(opt)
}

/// Links checked packages against stubs made from the interfaces they mount.
#[derive(Clone, Copy)]
pub struct DynamicLinker<'a> {
    input: &'a UnitInput,
    language: &'a BTreeMap<LangPackage, BcuMeta>,
}

impl DynamicLinker<'_> {
    /// Links the package `root`, which has the mounts of the [`DynamicPackage`].
    pub fn link(
        self,
        db: &ProjectDatabase,
        root: SourceRoot,
        world: &CheckedWorld<'_>,
        opt: OptLevel,
    ) -> Result<CompiledDynamicPackage, Vec<UnitDiagnostic>> {
        let fail = |message: String| vec![mount_error(message)];
        let root_meta = world.export_interface();
        let surface_bytes = root_meta
            .encode_artifact()
            .map_err(|err| fail(format!("encode PackageInterface: {err}")))?;
        let root_bcu = lower_package(db, root, opt)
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
                meta: &self.language[&lang],
            });
            origins.push(DynamicPackageOrigin::Language(lang));
        }
        // Then the packages the compile could read, in the order of its graph:
        // the link sees the packages and the edges the compile saw.
        let graph = self.input.graph();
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
                            parent: index(first + parent),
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
            origins.push(
                origin.unwrap_or_else(|| unreachable!("every package of a graph is reached")),
            );
        }
        let mut root_edges = link_edges(DepSlot::SELF);
        root_edges.extend(graph.aliases().iter().map(|(edge, lang)| PackageEdge {
            name: Name::new(edge.as_str()),
            target: index_of_language[lang],
        }));

        let root_name = Name::new(
            self.input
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
            warnings: Vec::new(),
        })
    }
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
                macros: MacroRuns::default(),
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
                macros: MacroRuns::default(),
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
                macros: MacroRuns::default(),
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

    #[test]
    fn a_mounted_package_has_its_macros_and_the_files_of_its_quotes() {
        use baml_compiler2_hir_ty::package_interface::{
            callback_param_names, exported_function_row, exported_type_row, exports_value,
            mounted_quote_files,
        };

        let macros = "\
macro function logged(f: baml.ast.Function) -> baml.ast.Item[] { [f] }
inline function snippet() -> baml.ast.Block { quote { 1 } }
function tag(body: (role: string, ctx: int) -> string) -> string { body(\"\", 1) }
class Tag { x: int }";
        let std_nodes = language_nodes(1);
        let tools_id = 1 + std_nodes.len() as u64;
        let tools = compile_dynamic_package(
            &DynamicCompileRequest {
                package_name: "tools".to_owned(),
                files: vec![
                    ("sub/m.baml".to_owned(), macros.to_owned()),
                    ("plain.baml".to_owned(), "const LIMIT = 1;".to_owned()),
                ],
                nodes: std_nodes.clone(),
                direct_mounts: vec![],
                macros: MacroRuns::default(),
            },
            OptLevel::One,
        )
        .expect("tools compiles");

        let mut nodes = std_nodes;
        nodes.push(MountedPackageNode {
            id: tools_id,
            name: "tools".to_owned(),
            lang_name: None,
            interface_bytes: tools.surface_bytes,
            edges: vec![],
        });
        let request = DynamicCompileRequest {
            package_name: "app".to_owned(),
            files: vec![(
                "main.baml".to_owned(),
                "function run() -> baml.ast.Block { tools.sub.snippet() }".to_owned(),
            )],
            nodes,
            direct_mounts: vec![("tools".to_owned(), tools_id)],
            macros: MacroRuns::default(),
        };
        let package = DynamicPackage::load(&request).expect("app loads");
        let db = &package.unit.db;
        let edges = package.unit.root.dependencies(db);
        let tools = (edges.iter())
            .find(|edge| edge.name.as_str() == "tools")
            .expect("tools is mounted")
            .root;

        let files = mounted_quote_files(db, tools);
        let sub = [Name::new("sub")];
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "sub/m.baml");
        assert_eq!(files[0].text_hash, baml_base::expansion::text_hash(macros));
        assert_eq!(files[0].namespace, sub);

        let function = |name: &str| exported_function_row(db, tools, &sub, &Name::new(name));
        assert!(function("logged").is_some_and(baml_bcu::ExportedFunction::is_macro));
        let tag = function("tag").expect("tag is a function");
        assert!(!tag.is_macro());
        assert_eq!(callback_param_names(tag), ["role", "ctx"].map(Name::new));
        assert!(exported_type_row(db, tools, &sub, &Name::new("Tag")).is_some());
        assert!(exports_value(db, tools, &[], &Name::new("LIMIT")));
        assert!(!exports_value(db, tools, &sub, &Name::new("LIMIT")));

        // The quote of an inline function is in the file of the function.
        let app = package.compile(OptLevel::One).expect("app compiles");
        let code = app.root_bcu.to_string();
        let (_, run) = code.split_once("  fn root.run()").expect("run is emitted");
        assert!(run.contains("\"sub/m.baml\""), "{code}");
        assert!(!run.contains("\"main.baml\""), "{code}");
    }
}
