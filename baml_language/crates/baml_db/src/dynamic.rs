//! Shared `PackageInterface`-mounting dynamic compiler driver for both
//! Native (`baml_native_compiler`) and WebAssembly (`baml_wasm_compiler`).
//!
//! Zero source replay, zero stdlib source parsing (uses
//! [`ProjectDatabase::ensure_precompiled_stdlib`] whenever stdlib surfaces are
//! provided), and zero mounted dependency MIR lowering: only the newly
//! compiled package is parsed, typechecked, and lowered to [`BcuModule`], then
//! linked against stub [`BcuModule`]s synthesized from mounted [`BcuMeta`]
//! interfaces via [`baml_mir_linker::link_dynamic`].

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
};

use baml_base::{Dependency, LangPackage, Name, SourceRoot, SourceRootKind};
use baml_bcu::{BcuMeta, BcuModule, mir::OptLevel};
use baml_compiler2_mir::bcu::lower_package;
use baml_mir_linker::{
    LinkedDynamicProgram, MountedPackageInput, PackageEdge, PackageIdx, PackageKind, link_dynamic,
};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRootSpec};

const VIRTUAL_WORKSPACE_ROOT: &str = "<runtime>";
const VIRTUAL_MOUNT_PREFIX: &str = "<builtin>/mounts";

/// One live package node in the mounted dependency graph passed from the
/// runtime to the compiler (`baml_wasm_compiler` or `baml_native_compiler`).
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct MountedPackageNode {
    /// Opaque unique package identity (e.g. live `ThinPtr<PackageObject>` address).
    pub id: u64,
    /// Display / claimed name of the package.
    pub name: String,
    /// `Some(lang_name)` if this is a built-in language package (`"baml"`, `"reflect"`, ...).
    pub lang_name: Option<String>,
    /// Serialized `baml_artifact::ArtifactKind::PackageInterface` bytes from
    /// `PackageObject::surface`.
    pub interface_bytes: Vec<u8>,
    /// Declared outgoing dependency edges `(edge_name, target_id)`.
    pub edges: Vec<(String, u64)>,
}

/// Complete input to [`compile_dynamic_package`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicCompileInput {
    /// Package name for the newly compiled package.
    pub package_name: String,
    /// Source files: `(package_relative_path, content)`.
    pub files: Vec<(String, String)>,
    /// All reachable live packages (built-in stdlib packages + user/dynamic
    /// packages reachable from `direct_mounts`).
    pub nodes: Vec<MountedPackageNode>,
    /// Caller's direct mount edges `(alias, node_id)`.
    pub direct_mounts: Vec<(String, u64)>,
}

/// Severity of a [`DynamicCompileDiagnostic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum DynamicDiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// Styled byte range within a diagnostic headline, annotation label, or related info message.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicDiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: String,
}

/// Primary or secondary source annotation on a [`DynamicCompileDiagnostic`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicDiagnosticAnnotation {
    pub file: Option<String>,
    pub start: u32,
    pub end: u32,
    pub message: Option<String>,
    pub message_highlights: Vec<DynamicDiagnosticHighlight>,
    pub is_primary: bool,
}

/// Related source location attached to a [`DynamicCompileDiagnostic`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicDiagnosticRelatedInfo {
    pub file: Option<String>,
    pub start: u32,
    pub end: u32,
    pub message: String,
    pub message_highlights: Vec<DynamicDiagnosticHighlight>,
    pub file_path: Option<String>,
}

/// Structured compilation diagnostic emitted during [`compile_dynamic_package`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicCompileDiagnostic {
    pub code: String,
    pub message: String,
    pub title: Option<String>,
    pub phase: Option<String>,
    pub primary_label: Option<String>,
    pub file: Option<String>,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub severity: DynamicDiagnosticSeverity,
    pub message_highlights: Vec<DynamicDiagnosticHighlight>,
    pub annotations: Vec<DynamicDiagnosticAnnotation>,
    pub related_info: Vec<DynamicDiagnosticRelatedInfo>,
}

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
    pub warnings: Vec<DynamicCompileDiagnostic>,
}

fn lang_package_from_name(name: &str) -> Option<LangPackage> {
    LangPackage::from_manifest_name(name)
}

fn normalize_virtual_rel_path(rel_path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let replaced = rel_path.replace('\\', "/");
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn mount_error(msg: impl Into<String>) -> Vec<DynamicCompileDiagnostic> {
    vec![DynamicCompileDiagnostic {
        code: "E_RUNTIME_MOUNT".to_owned(),
        message: msg.into(),
        title: None,
        phase: None,
        primary_label: None,
        file: None,
        start: None,
        end: None,
        severity: DynamicDiagnosticSeverity::Error,
        message_highlights: Vec::new(),
        annotations: Vec::new(),
        related_info: Vec::new(),
    }]
}

fn highlight_kind_str(kind: baml_compiler_diagnostics::DiagnosticMessageKind) -> &'static str {
    use baml_compiler_diagnostics::{DiagnosticIdentifierKind, DiagnosticMessageKind};
    match kind {
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Type) => "identifier.type",
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Function) => {
            "identifier.function"
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Field) => "identifier.field",
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Variable) => {
            "identifier.variable"
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::EnumVariant) => {
            "identifier.enum_variant"
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Attribute) => {
            "identifier.attribute"
        }
        DiagnosticMessageKind::TypeExpression => "type_expression",
        DiagnosticMessageKind::Code => "code",
    }
}

fn collect_highlights(
    text: &str,
    highlights: &[baml_compiler_diagnostics::DiagnosticMessageHighlight],
) -> Vec<DynamicDiagnosticHighlight> {
    highlights
        .iter()
        .filter_map(|highlight| {
            let start = usize::try_from(highlight.start).ok()?;
            let end = usize::try_from(highlight.end).ok()?;
            if start > end
                || end > text.len()
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(end)
            {
                return None;
            }
            Some(DynamicDiagnosticHighlight {
                start: highlight.start,
                end: highlight.end,
                kind: highlight_kind_str(highlight.kind).to_owned(),
            })
        })
        .collect()
}

/// Compiles a single dynamic package against mounted `PackageInterface` blobs
/// using `ProjectDatabase::ensure_precompiled_stdlib` (when stdlib surfaces are
/// provided) + `SourceRootSpec::served_from` + `lower_package` +
/// `baml_mir_linker::link_dynamic`.
#[allow(clippy::too_many_lines)]
pub fn compile_dynamic_package(
    input: &DynamicCompileInput,
    opt: OptLevel,
) -> Result<CompiledDynamicPackage, Vec<DynamicCompileDiagnostic>> {
    let node_by_id: HashMap<u64, &MountedPackageNode> =
        input.nodes.iter().map(|n| (n.id, n)).collect();

    // 1. Collect precompiled stdlib interfaces (decoding artifact envelope -> raw borsh(BcuMeta)).
    let mut stdlib_raw: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut stdlib_metas: BTreeMap<String, (LangPackage, BcuMeta)> = BTreeMap::new();
    for node in &input.nodes {
        let Some(lang_name) = node.lang_name.as_deref() else {
            continue;
        };
        let Some(lang) = lang_package_from_name(lang_name) else {
            continue;
        };
        if node.interface_bytes.is_empty() {
            continue;
        }
        let meta = BcuMeta::decode_artifact(&node.interface_bytes).map_err(|err| {
            mount_error(format!("invalid stdlib interface for `{lang_name}`: {err}"))
        })?;
        let raw = borsh::to_vec(&meta)
            .map_err(|err| mount_error(format!("re-encode stdlib `{lang_name}`: {err}")))?;
        stdlib_raw.insert(lang_name.to_owned(), raw);
        stdlib_metas.insert(lang_name.to_owned(), (lang, meta));
    }

    let mut db = ProjectDatabase::new();
    let stdlib_layout = crate::db::stdlib_layout();
    let have_all_stdlib = stdlib_layout
        .packages
        .iter()
        .all(|pkg| stdlib_raw.contains_key(pkg.name));

    if have_all_stdlib {
        db.ensure_precompiled_stdlib(&stdlib_raw);
    } else {
        // Fallback when a caller/unit test did not pass precompiled stdlib surfaces.
        db.ensure_stdlib_sources();
        for (name, raw) in crate::stdlib_prefix::stdlib_interfaces(&db) {
            if let Some(lang) = lang_package_from_name(&name)
                && let Ok(meta) = borsh::from_slice::<BcuMeta>(&raw)
            {
                stdlib_metas.entry(name).or_insert((lang, meta));
            }
        }
    }

    // 2. Validate & sort direct mounts (order-independent, cannot shadow stdlib or `root`),
    //    then collect reachable non-stdlib mounted nodes via BFS from `direct_mounts`,
    //    recording the shortest `(parent_id, edge_name)` discovery path for each.
    let mut direct_mounts = input.direct_mounts.clone();
    direct_mounts.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (alias, _) in &direct_mounts {
        if alias == "root"
            || stdlib_layout.packages.iter().any(|p| p.name == alias)
            || lang_package_from_name(alias).is_some()
        {
            return Err(mount_error(format!(
                "mounted package alias `{alias}` cannot shadow built-in package `{alias}`"
            )));
        }
    }

    let mut reachable_order: Vec<u64> = Vec::new();
    let mut discovery: HashMap<u64, (Option<u64>, String)> = HashMap::new();
    let mut queue: VecDeque<u64> = VecDeque::new();

    for (alias, id) in &direct_mounts {
        let node = node_by_id
            .get(id)
            .ok_or_else(|| mount_error(format!("mounted package `{alias}` (id {id}) not found")))?;
        if node.lang_name.is_some() {
            continue;
        }
        if !discovery.contains_key(id) {
            discovery.insert(*id, (None, alias.clone()));
            queue.push_back(*id);
        }
    }
    while let Some(id) = queue.pop_front() {
        reachable_order.push(id);
        let node = node_by_id[&id];
        for (edge_name, target_id) in &node.edges {
            let Some(target) = node_by_id.get(target_id) else {
                continue;
            };
            if target.lang_name.is_some() {
                continue;
            }
            if !discovery.contains_key(target_id) {
                discovery.insert(*target_id, (Some(id), edge_name.clone()));
                queue.push_back(*target_id);
            }
        }
    }

    // Topological sort of reachable non-stdlib nodes (dependencies before dependents).
    let topo_ordinary = topo_sort_nodes(&reachable_order, &node_by_id)?;

    // 3. Mount each reachable ordinary package into `db` via `SourceRootSpec::served_from`.
    let mut mount_roots: HashMap<u64, SourceRoot> = HashMap::new();
    let mut ordinary_metas: HashMap<u64, BcuMeta> = HashMap::new();

    for &id in &topo_ordinary {
        let node = node_by_id[&id];
        let meta = BcuMeta::decode_artifact(&node.interface_bytes).map_err(|err| {
            mount_error(format!(
                "invalid PackageInterface for `{}`: {err}",
                node.name
            ))
        })?;
        let mut edges = Vec::new();
        for (edge_name, target_id) in &node.edges {
            if let Some(&target_root) = mount_roots.get(target_id) {
                edges.push(Dependency {
                    name: Name::new(edge_name.as_str()),
                    root: target_root,
                });
            }
        }
        let root_name = if node.name.is_empty() {
            format!("pkg_{}", mount_roots.len())
        } else {
            node.name.clone()
        };
        let root = db
            .add_source_root(
                SourceRootSpec::new(
                    format!("{VIRTUAL_MOUNT_PREFIX}/{}", mount_roots.len()),
                    SourceRootKind::Dynamic,
                )
                .named(Name::new(root_name.as_str()))
                .depending_on(edges)
                .served_from(node.interface_bytes.clone()),
            )
            .map_err(|err| mount_error(format!("cannot mount `{}`: {err}", node.name)))?;
        mount_roots.insert(id, root);
        ordinary_metas.insert(id, meta);
    }

    // 4. Create the new Workspace root with direct mount edges and ONLY the new package's files.
    let mut workspace_spec = SourceRootSpec::new(VIRTUAL_WORKSPACE_ROOT, SourceRootKind::Workspace);
    if !input.package_name.is_empty() {
        workspace_spec = workspace_spec.named(Name::new(input.package_name.as_str()));
    }
    let workspace = db
        .add_source_root(workspace_spec)
        .map_err(|err| mount_error(format!("cannot create workspace root: {err}")))?;

    for (alias, target_id) in &direct_mounts {
        let node = node_by_id[target_id];
        let target_root = if let Some(lang_name) = node.lang_name.as_deref() {
            // Mounting a stdlib package under a custom alias (e.g. `packages = { "std": baml_pkg }`).
            db.source_roots()
                .into_iter()
                .find(|r| {
                    r.kind(&db) == SourceRootKind::Stdlib
                        && r.self_name(&db).as_deref() == Some(lang_name)
                })
                .ok_or_else(|| mount_error(format!("stdlib `{lang_name}` not installed")))?
        } else {
            mount_roots[target_id]
        };
        db.add_dependency(
            workspace,
            Dependency {
                name: Name::new(alias.as_str()),
                root: target_root,
            },
        )
        .map_err(|err| mount_error(format!("cannot mount `{alias}`: {err}")))?;
    }

    let mut seen_files: HashMap<String, &str> = HashMap::new();
    for (rel_path, content) in &input.files {
        let normalized = normalize_virtual_rel_path(rel_path);
        if let Some(&prev) = seen_files.get(&normalized) {
            if prev != content.as_str() {
                return Err(vec![DynamicCompileDiagnostic {
                    code: "E_CONFLICTING_PATH".to_owned(),
                    message: format!(
                        "conflicting contents for normalized source file path `{normalized}`"
                    ),
                    title: Some("conflicting source file path".to_owned()),
                    phase: Some("input".to_owned()),
                    primary_label: Some(
                        "duplicate normalized path with different contents".to_owned(),
                    ),
                    file: Some(normalized),
                    start: None,
                    end: None,
                    severity: DynamicDiagnosticSeverity::Error,
                    message_highlights: Vec::new(),
                    annotations: Vec::new(),
                    related_info: Vec::new(),
                }]);
            }
            continue;
        }
        seen_files.insert(normalized.clone(), content.as_str());
        let vpath = PathBuf::from(VIRTUAL_WORKSPACE_ROOT).join(&normalized);
        db.add_or_update_file_in(workspace, &vpath, content)
            .map_err(|err| mount_error(format!("invalid source file path `{rel_path}`: {err}")))?;
    }

    // 5. Typecheck ONLY the new package against mounted interfaces.
    let collected = ProjectDiagnostics::collect(&db);
    let owned_span = |span: baml_base::Span| -> Option<(String, u32, u32)> {
        let file = db.file_id_to_path(span.file_id).map(|p| {
            let s = p.to_string_lossy().replace('\\', "/");
            s.strip_prefix(&format!("{VIRTUAL_WORKSPACE_ROOT}/"))
                .unwrap_or(&s)
                .to_owned()
        })?;
        Some((
            file,
            u32::from(span.range.start()),
            u32::from(span.range.end()),
        ))
    };
    let mut diagnostics: Vec<DynamicCompileDiagnostic> = Vec::new();
    for diag in collected.iter() {
        let severity = match diag.severity {
            baml_compiler_diagnostics::Severity::Error => DynamicDiagnosticSeverity::Error,
            baml_compiler_diagnostics::Severity::Warning => DynamicDiagnosticSeverity::Warning,
            baml_compiler_diagnostics::Severity::Info => DynamicDiagnosticSeverity::Info,
        };
        let (file, start, end) = match diag.primary_span() {
            Some(span) => match owned_span(span) {
                Some((f, s, e)) => (Some(f), Some(s), Some(e)),
                None => (
                    None,
                    Some(u32::from(span.range.start())),
                    Some(u32::from(span.range.end())),
                ),
            },
            None => (None, None, None),
        };
        let phase = Some(
            match diag.phase {
                baml_compiler_diagnostics::DiagnosticPhase::Parse => "parse",
                baml_compiler_diagnostics::DiagnosticPhase::Hir => "hir",
                baml_compiler_diagnostics::DiagnosticPhase::Validation => "validation",
                baml_compiler_diagnostics::DiagnosticPhase::Type => "type",
            }
            .to_owned(),
        );
        let primary_label = diag
            .annotations
            .iter()
            .find(|a| a.is_primary)
            .and_then(|a| a.message.clone());
        let message_highlights = collect_highlights(&diag.message, &diag.message_highlights);
        let annotations = diag
            .annotations
            .iter()
            .filter_map(|annotation| {
                let (ann_file, ann_start, ann_end) = owned_span(annotation.span)?;
                let (ann_msg, ann_highlights) = match annotation.message.as_deref() {
                    None => (None, Vec::new()),
                    Some(msg) => (
                        Some(msg.to_owned()),
                        collect_highlights(msg, &annotation.message_highlights),
                    ),
                };
                Some(DynamicDiagnosticAnnotation {
                    file: Some(ann_file),
                    start: ann_start,
                    end: ann_end,
                    message: ann_msg,
                    message_highlights: ann_highlights,
                    is_primary: annotation.is_primary,
                })
            })
            .collect();
        let related_info = diag
            .related_info
            .iter()
            .filter_map(|related| {
                let (rel_file, rel_start, rel_end) = owned_span(related.span).or_else(|| {
                    related.file_path.as_ref().map(|fp| {
                        (
                            fp.clone(),
                            u32::from(related.span.range.start()),
                            u32::from(related.span.range.end()),
                        )
                    })
                })?;
                let rel_highlights =
                    collect_highlights(&related.message, &related.message_highlights);
                Some(DynamicDiagnosticRelatedInfo {
                    file: Some(rel_file),
                    start: rel_start,
                    end: rel_end,
                    message: related.message.clone(),
                    message_highlights: rel_highlights,
                    file_path: related.file_path.clone(),
                })
            })
            .collect();
        diagnostics.push(DynamicCompileDiagnostic {
            code: diag.code().to_owned(),
            message: diag.message_with_primary_label().into_owned(),
            title: Some(diag.message.clone()),
            phase,
            primary_label,
            file,
            start,
            end,
            severity,
            message_highlights,
            annotations,
            related_info,
        });
    }

    let Ok(world) = CheckedWorld::check(&collected, workspace) else {
        return Err(diagnostics);
    };

    // 6. Export the new package's `PackageInterface` and lower ONLY the new package to `BcuModule`.
    let root_meta = world.export_interface();
    let surface_bytes = root_meta
        .encode_artifact()
        .map_err(|err| mount_error(format!("encode PackageInterface: {err}")))?;
    let root_bcu = lower_package(&db, workspace, opt)
        .as_ref()
        .map_err(|err| mount_error(format!("MIR lowering failed: {err}")))?
        .as_ref()
        .clone();

    // 7. Build mounted package table (stdlib in layout order, then ordinary in topological order)
    //    and link against stub `BcuModule`s via `baml_mir_linker::link_dynamic`.
    let mut pkg_idx_by_lang: HashMap<LangPackage, PackageIdx> = HashMap::new();
    let mut pkg_idx_by_node: HashMap<u64, PackageIdx> = HashMap::new();
    let mut mounted_owned: Vec<(
        Name,
        PackageKind,
        Vec<PackageEdge>,
        BcuMeta,
        DynamicPackageOrigin,
    )> = Vec::new();

    for std_pkg in &stdlib_layout.packages {
        let Some((lang, meta)) = stdlib_metas.get(std_pkg.name) else {
            continue;
        };
        let idx = PackageIdx::new(u32::try_from(mounted_owned.len()).expect("pkg count fits u32"));
        let edges = std_pkg
            .dependencies
            .iter()
            .filter_map(|(edge_name, target_name)| {
                let target_lang = lang_package_from_name(target_name)?;
                let &target_idx = pkg_idx_by_lang.get(&target_lang)?;
                Some(PackageEdge {
                    name: edge_name.clone(),
                    target: target_idx,
                })
            })
            .collect();
        pkg_idx_by_lang.insert(*lang, idx);
        mounted_owned.push((
            Name::new(std_pkg.name),
            PackageKind::Language(*lang),
            edges,
            meta.clone(),
            DynamicPackageOrigin::Language(*lang),
        ));
    }

    // Add ordinary mounted packages in BFS discovery order? Wait: `link_dynamic` allows
    // any index order for `edges`, and `origins` requires parent `Transitive` indices to
    // precede children — BFS `reachable_order` guarantees every parent appears BEFORE
    // every child discovered through it!
    for &id in &reachable_order {
        let idx = PackageIdx::new(u32::try_from(mounted_owned.len()).expect("pkg count fits u32"));
        pkg_idx_by_node.insert(id, idx);
        // Placeholder pushed; edges filled right after all indices are assigned.
        let node = node_by_id[&id];
        let meta = ordinary_metas.remove(&id).expect("meta decoded");
        let origin = match &discovery[&id] {
            (None, alias) => DynamicPackageOrigin::Direct {
                edge: alias.clone(),
            },
            (Some(parent_id), edge) => DynamicPackageOrigin::Transitive {
                parent_pkg: pkg_idx_by_node[parent_id],
                edge: edge.clone(),
            },
        };
        mounted_owned.push((
            Name::new(node.name.as_str()),
            PackageKind::Ordinary,
            Vec::new(),
            meta,
            origin,
        ));
    }
    // Populate outgoing edges for ordinary mounted packages.
    for &id in &reachable_order {
        let pkg_idx = pkg_idx_by_node[&id];
        let node = node_by_id[&id];
        let mut edges = Vec::new();
        for (edge_name, target_id) in &node.edges {
            if let Some(&target_idx) = pkg_idx_by_node.get(target_id) {
                edges.push(PackageEdge {
                    name: Name::new(edge_name.as_str()),
                    target: target_idx,
                });
            } else if let Some(target_node) = node_by_id.get(target_id)
                && let Some(lang_name) = target_node.lang_name.as_deref()
                && let Some(lang) = lang_package_from_name(lang_name)
                && let Some(&target_idx) = pkg_idx_by_lang.get(&lang)
            {
                edges.push(PackageEdge {
                    name: Name::new(edge_name.as_str()),
                    target: target_idx,
                });
            }
        }
        mounted_owned[pkg_idx.as_usize()].2 = edges;
    }

    let mut root_edges = Vec::new();
    for (alias, target_id) in &direct_mounts {
        let node = node_by_id[target_id];
        let target_idx = if let Some(lang_name) = node.lang_name.as_deref()
            && let Some(lang) = lang_package_from_name(lang_name)
        {
            pkg_idx_by_lang[&lang]
        } else {
            pkg_idx_by_node[target_id]
        };
        root_edges.push(PackageEdge {
            name: Name::new(alias.as_str()),
            target: target_idx,
        });
    }

    let mounted_inputs: Vec<MountedPackageInput<'_>> = mounted_owned
        .iter()
        .map(|(name, kind, edges, meta, _)| MountedPackageInput {
            display_name: name.clone(),
            kind: *kind,
            edges: edges.clone(),
            meta,
        })
        .collect();

    let root_name = if input.package_name.is_empty() {
        Name::new("dynamic")
    } else {
        Name::new(input.package_name.as_str())
    };
    let linked = link_dynamic(
        &mounted_inputs,
        root_name,
        root_edges,
        &root_meta,
        &root_bcu,
    )
    .map_err(|err| mount_error(format!("dynamic MIR link failed: {err}")))?;

    let origins = mounted_owned.into_iter().map(|(_, _, _, _, o)| o).collect();
    let warnings = diagnostics
        .into_iter()
        .filter(|d| d.severity != DynamicDiagnosticSeverity::Error)
        .collect();

    Ok(CompiledDynamicPackage {
        linked,
        root_meta,
        root_bcu,
        surface_bytes,
        origins,
        warnings,
    })
}

fn visit_topo_node(
    id: u64,
    reachable_set: &HashSet<u64>,
    node_by_id: &HashMap<u64, &MountedPackageNode>,
    visited: &mut HashSet<u64>,
    visiting: &mut HashSet<u64>,
    order: &mut Vec<u64>,
) -> Result<(), Vec<DynamicCompileDiagnostic>> {
    if visited.contains(&id) {
        return Ok(());
    }
    if !visiting.insert(id) {
        return Err(mount_error(format!(
            "cycle in mounted package graph at package id {id}"
        )));
    }
    if let Some(node) = node_by_id.get(&id) {
        for (_, target_id) in &node.edges {
            if reachable_set.contains(target_id) {
                visit_topo_node(
                    *target_id,
                    reachable_set,
                    node_by_id,
                    visited,
                    visiting,
                    order,
                )?;
            }
        }
    }
    visiting.remove(&id);
    visited.insert(id);
    order.push(id);
    Ok(())
}

fn topo_sort_nodes(
    reachable: &[u64],
    node_by_id: &HashMap<u64, &MountedPackageNode>,
) -> Result<Vec<u64>, Vec<DynamicCompileDiagnostic>> {
    let reachable_set: HashSet<u64> = reachable.iter().copied().collect();
    let mut visited: HashSet<u64> = HashSet::new();
    let mut visiting: HashSet<u64> = HashSet::new();
    let mut order: Vec<u64> = Vec::with_capacity(reachable.len());

    for &id in reachable {
        visit_topo_node(
            id,
            &reachable_set,
            node_by_id,
            &mut visited,
            &mut visiting,
            &mut order,
        )?;
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_dynamic_package_mounts_cross_namespace_and_transitive_interfaces() {
        // 1. Compile stdlib once to get precompiled stdlib interfaces (like host `PackageObject::surface`).
        let mut std_db = ProjectDatabase::new();
        std_db.ensure_stdlib_sources();
        let mut std_nodes = Vec::new();
        let mut next_id = 1u64;
        for (name, raw) in crate::stdlib_prefix::stdlib_interfaces(&std_db) {
            let meta: BcuMeta = borsh::from_slice(&raw).unwrap();
            std_nodes.push(MountedPackageNode {
                id: next_id,
                name: name.clone(),
                lang_name: Some(name),
                interface_bytes: meta.encode_artifact().unwrap(),
                edges: vec![],
            });
            next_id += 1;
        }

        // 2. Compile `leaf_a` with namespaced `sub/point.baml` (zero stdlib source parsing!).
        let leaf_a = compile_dynamic_package(
            &DynamicCompileInput {
                package_name: "leaf".to_owned(),
                files: vec![(
                    "sub/point.baml".to_owned(),
                    "class Point { x int }\nfunction make_point(x: int) -> Point { Point { x: x } }"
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
        let mut nodes_mid = std_nodes.clone();
        nodes_mid.push(MountedPackageNode {
            id: leaf_a_id,
            name: "leaf".to_owned(),
            lang_name: None,
            interface_bytes: leaf_a.surface_bytes,
            edges: vec![],
        });
        let mid = compile_dynamic_package(
            &DynamicCompileInput {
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
            &DynamicCompileInput {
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
