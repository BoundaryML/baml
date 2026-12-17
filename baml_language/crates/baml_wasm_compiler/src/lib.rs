//! Standalone sidecar `compiler.wasm` for lazy `reflect.Package.compile`.
//!
//! Built as a standalone wasm32 sidecar by `scripts/baml-native-toolchain build-libs --target wasm32-unknown-unknown` with a
//! 16 MiB wasm shadow stack (`-z stack-size=16777216 --stack-first`) so:
//! - Normal BAML wasm apps carry **0 bytes** of compiler code.
//! - Compiler ICEs or OOMs trap only the disposable sidecar instance and
//!   cleanly surface as `CompilationError` in the host runtime.
//! - Reuses `baml_db` + `baml_wasm::compile_dynamic` directly in a single pass.

#![allow(unsafe_code)]

use std::{
    alloc::{Layout, alloc, dealloc},
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
};

use baml_bcu::mir::OptLevel;
use baml_db::{
    CheckedWorld, Dependency, Name, ProjectDatabase, SourceRoot, SourceRootKind, SourceRootSpec,
    baml_compiler_diagnostics::DiagnosticPhase, collect_compiler2_diagnostics_narrowed,
};
use baml_native_plan::{CompileRoots, reloc::IdRelocation};
use baml_wasm::{CompileOptions, DynamicSpec, ModuleBases, RuntimeProfile};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// Serialized compile surface for one host or dynamically loaded package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageSurfaceJson {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub is_lang: bool,
    #[serde(default)]
    pub exclude_tests: bool,
    #[serde(default)]
    pub files: Vec<(String, String)>,
    #[serde(default)]
    pub edges: Vec<(String, u32)>,
    #[serde(default)]
    pub type_defs: BTreeMap<String, u32>,
    #[serde(default)]
    pub globals: BTreeMap<String, u32>,
}

/// Host program metadata embedded in `host_image` by `baml_cli` when
/// `reflect.Package.compile` is reachable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostImageJson {
    #[serde(default)]
    pub host_package_ids: BTreeMap<String, u32>,
    #[serde(default)]
    pub packages: Vec<PackageSurfaceJson>,
}

/// Input JSON request passed to [`compile_package`].
#[derive(Debug, Clone, Deserialize)]
pub struct SidecarCompileRequest {
    /// Virtual package name.
    pub package_name: String,
    /// Source files: `(relative_path, content)`.
    pub files: Vec<(String, String)>,
    /// Reserved linear memory base for the dynamic module.
    #[serde(default)]
    pub data_base: u32,
    /// Reserved indirect function table base (`>= 1`).
    #[serde(default)]
    pub table_base: u32,
    /// Reserved safepoint site base (`>= 1`).
    #[serde(default)]
    pub site_base: u32,
    /// Runtime package id assigned by the host.
    #[serde(default)]
    pub package_id: u32,
    /// First runtime `TypeDefId` assigned by the host.
    #[serde(default)]
    pub type_def_base: u32,
    /// First runtime global slot assigned by the host.
    #[serde(default)]
    pub global_base: u32,
    /// First runtime static type index assigned by the host.
    #[serde(default)]
    pub type_index_base: u32,
    /// Optional mapping of host package canonical name -> runtime package id
    /// (legacy / test shortcut; superseded by `host_image.host_package_ids`).
    #[serde(default)]
    pub host_package_ids: BTreeMap<String, u32>,
    /// Full host image carrying host package ids, type/global ids, and ordinary
    /// package sources so dynamic compiles can mount `Package.root()` and
    /// preserve host stdlib nominal identities.
    #[serde(default)]
    pub host_image: Option<HostImageJson>,
    /// Mounted package dependencies supplied by the caller: `(alias, runtime_package_id)`.
    #[serde(default)]
    pub mounts: Vec<(String, u32)>,
    /// Surfaces of previously loaded dynamic packages so later compiles can
    /// mount them as dependencies.
    #[serde(default)]
    pub dynamic_packages: Vec<PackageSurfaceJson>,
    /// When `true`, compile at dummy bases and return only size/count metrics
    /// (`wasm_b64` left empty) so the host can reserve exact placements first.
    #[serde(default)]
    pub dry_run: bool,
}

/// Source span for a compiler diagnostic relative to the compiled package root.
#[derive(Debug, Clone, Serialize)]
pub struct SidecarSpan {
    pub file: Option<String>,
    pub start: usize,
    pub end: usize,
}

/// One structured diagnostic returned on compile failure.
#[derive(Debug, Clone, Serialize)]
pub struct SidecarDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: String,
    pub phase: String,
    pub title: String,
    pub primary_label: Option<String>,
    pub span: Option<SidecarSpan>,
}

/// Output JSON response from [`compile_package`].
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "ok")]
pub enum SidecarCompileResponse {
    #[serde(rename = "true")]
    Ok {
        wasm_b64: String,
        surface: String,
        type_def_count: u32,
        global_count: u32,
        data_len: u32,
        table_len: u32,
        site_count: u32,
        static_type_count: u32,
        descriptor_addr: u32,
    },
    #[serde(rename = "false")]
    Err { diagnostics: Vec<SidecarDiagnostic> },
}

fn qualified_name(ns: &[Name], name: &Name) -> String {
    if ns.is_empty() {
        name.as_str().to_owned()
    } else {
        let mut out = String::new();
        for seg in ns {
            out.push_str(seg.as_str());
            out.push('.');
        }
        out.push_str(name.as_str());
        out
    }
}

fn phase_str(phase: DiagnosticPhase) -> &'static str {
    match phase {
        DiagnosticPhase::Parse => "parse",
        DiagnosticPhase::Hir => "hir",
        DiagnosticPhase::Validation => "validation",
        DiagnosticPhase::Type => "type",
    }
}

fn err_response(code: &str, message: impl Into<String>, title: &str) -> SidecarCompileResponse {
    SidecarCompileResponse::Err {
        diagnostics: vec![SidecarDiagnostic {
            code: code.to_string(),
            message: message.into(),
            severity: "error".to_string(),
            phase: String::new(),
            title: title.to_string(),
            primary_label: None,
            span: None,
        }],
    }
}

/// Strips the synthetic virtual root prefix (`/{package_name}/`) from a
/// diagnostic file path so callers see the package-relative file path they passed.
fn strip_virtual_root(path: &std::path::Path, package_name: &str) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let prefix = format!("/{package_name}/");
    normalized
        .strip_prefix(&prefix)
        .unwrap_or(&normalized)
        .to_string()
}

/// Normalizes a package-relative source path to forward slashes and verifies
/// that it cannot escape its package root.
///
/// Rejects empty paths, NUL bytes, leading `/` (absolute paths), Windows drive
/// prefixes (e.g. `C:foo` or `C:/foo`), and any `..` traversal component.
/// Equivalent nested paths such as `ns_util/helper.baml` and
/// `ns_util\helper.baml` normalize identically to `ns_util/helper.baml`.
fn normalize_package_relative_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("source file path must not be empty".to_owned());
    }
    if raw.contains('\0') {
        return Err(format!("source file path {raw:?} contains NUL byte"));
    }
    let norm = raw.replace('\\', "/");
    if norm.starts_with('/') {
        return Err(format!(
            "source file path {raw:?} must be relative to the package root"
        ));
    }
    let bytes = norm.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "source file path {raw:?} must not contain a drive prefix"
        ));
    }
    let mut parts = Vec::new();
    for seg in norm.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                return Err(format!("source file path {raw:?} escapes its package root"));
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(format!(
            "source file path {raw:?} does not name a file inside the package root"
        ));
    }
    Ok(parts.join("/"))
}

/// Validates that a package root name is a single safe path segment.
fn validate_package_root_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(format!("invalid package root name {name:?}"));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DryRunKey {
    package_name: String,
    files: Vec<(String, String)>,
    mounts: Vec<(String, u32)>,
    host_package_ids: BTreeMap<String, u32>,
    host_image: Option<HostImageJson>,
    dynamic_packages: Vec<PackageSurfaceJson>,
}

impl DryRunKey {
    fn from_req(req: &SidecarCompileRequest) -> Self {
        Self {
            package_name: req.package_name.clone(),
            files: req.files.clone(),
            mounts: req.mounts.clone(),
            host_package_ids: req.host_package_ids.clone(),
            host_image: req.host_image.clone(),
            dynamic_packages: req.dynamic_packages.clone(),
        }
    }
}

struct PreparedCompile {
    key: DryRunKey,
    linked: baml_mir_linker::LinkedMirProgram,
    roots: CompileRoots,
    normalized_files: Vec<(String, String)>,
}

/// Cap on distinct temporary virtual file paths retained in `ProjectDatabase`'s
/// `removed_file_tombstones` before rotating the scratch database. Re-compiling
/// the same filenames reuses tombstoned `SourceFile`s without growing this set.
const MAX_RETAINED_TEMP_PATHS: usize = 256;

struct SidecarState {
    db: ProjectDatabase,
    last_dry_run: Option<PreparedCompile>,
    temp_file_paths: HashSet<String>,
}

/// Collects all temporary virtual file paths (workspace + transitively mounted
/// non-lang packages) that `prepare_linked_mir` will insert into the scratch DB.
fn collect_request_temp_paths(req: &SidecarCompileRequest) -> Vec<String> {
    let mut paths = Vec::with_capacity(req.files.len());
    for (rel, _) in &req.files {
        if let Ok(norm) = normalize_package_relative_path(rel) {
            paths.push(format!("/{}/{norm}", req.package_name));
        }
    }
    if req.mounts.is_empty() {
        return paths;
    }
    let mut pkg_by_id: HashMap<u32, &PackageSurfaceJson> = HashMap::new();
    if let Some(img) = &req.host_image {
        for p in &img.packages {
            pkg_by_id.insert(p.id, p);
        }
    }
    for p in &req.dynamic_packages {
        pkg_by_id.insert(p.id, p);
    }
    let mut queue: VecDeque<u32> = req.mounts.iter().map(|(_, id)| *id).collect();
    let mut visited: HashSet<u32> = HashSet::new();
    while let Some(pid) = queue.pop_front() {
        if !visited.insert(pid) {
            continue;
        }
        let Some(surf) = pkg_by_id.get(&pid).copied() else {
            continue;
        };
        if surf.is_lang {
            continue;
        }
        for (rel, _) in &surf.files {
            if let Ok(norm) = normalize_package_relative_path(rel) {
                paths.push(format!("/__mount_{pid}/{norm}"));
            }
        }
        for (_, target_id) in &surf.edges {
            if !visited.contains(target_id) {
                queue.push_back(*target_id);
            }
        }
    }
    paths
}

impl SidecarState {
    fn new() -> Self {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        Self {
            db,
            last_dry_run: None,
            temp_file_paths: HashSet::new(),
        }
    }

    fn maybe_rotate_db(&mut self, incoming_paths: Vec<String>) -> bool {
        for p in &incoming_paths {
            self.temp_file_paths.insert(p.clone());
        }
        if self.temp_file_paths.len() > MAX_RETAINED_TEMP_PATHS {
            let mut db = ProjectDatabase::new();
            db.ensure_stdlib_sources();
            self.db = db;
            self.temp_file_paths.clear();
            for p in incoming_paths {
                self.temp_file_paths.insert(p);
            }
            true
        } else {
            false
        }
    }
}

thread_local! {
    static SIDECAR_STATE: RefCell<Option<SidecarState>> = const { RefCell::new(None) };
}

struct TempRootsGuard<'a> {
    db: &'a mut ProjectDatabase,
    roots: Vec<SourceRoot>,
}

impl<'a> TempRootsGuard<'a> {
    fn new(db: &'a mut ProjectDatabase) -> Self {
        Self {
            db,
            roots: Vec::new(),
        }
    }

    fn push(&mut self, root: SourceRoot) {
        self.roots.push(root);
    }
}

impl Drop for TempRootsGuard<'_> {
    fn drop(&mut self) {
        for root in self.roots.drain(..).rev() {
            self.db.remove_source_root(root);
        }
    }
}

fn prepare_linked_mir(
    db: &mut ProjectDatabase,
    req: &SidecarCompileRequest,
    key: DryRunKey,
) -> Result<PreparedCompile, SidecarCompileResponse> {
    let mut pkg_by_id: HashMap<u32, &PackageSurfaceJson> = HashMap::new();
    if let Some(img) = &req.host_image {
        for p in &img.packages {
            pkg_by_id.insert(p.id, p);
        }
    }
    for p in &req.dynamic_packages {
        pkg_by_id.insert(p.id, p);
    }

    let stdlib_roots_by_name: HashMap<String, SourceRoot> = db
        .source_roots()
        .into_iter()
        .filter(|r| r.kind(db) == SourceRootKind::Stdlib)
        .filter_map(|r| Some((r.claim(db).identity.name?, r)))
        .collect();

    let mut guard = TempRootsGuard::new(db);

    // Discover the transitive closure of non-lang packages referenced by `req.mounts`.
    let mut mounted_roots: HashMap<u32, SourceRoot> = HashMap::new();
    let mut mount_order: Vec<u32> = Vec::new();
    let mut queue: VecDeque<u32> = req.mounts.iter().map(|(_, id)| *id).collect();
    let mut visited: HashMap<u32, bool> = HashMap::new();
    while let Some(pid) = queue.pop_front() {
        if visited.contains_key(&pid) {
            continue;
        }
        visited.insert(pid, true);
        let Some(surf) = pkg_by_id.get(&pid).copied() else {
            return Err(err_response(
                "E_MOUNT_MISSING",
                format!("mounted package {pid} has no available compile surface"),
                "missing mounted package surface",
            ));
        };
        if surf.is_lang {
            continue;
        }
        let mut spec = SourceRootSpec::new(
            PathBuf::from(format!("/__mount_{pid}")),
            SourceRootKind::Dependency,
        );
        if !surf.name.is_empty() {
            spec = spec.named(Name::new(&surf.name));
        }
        let dep_root = match guard.db.add_source_root(spec) {
            Ok(r) => r,
            Err(e) => {
                return Err(err_response(
                    "E_MOUNT_ROOT",
                    e.to_string(),
                    "failed to register mounted package root",
                ));
            }
        };
        guard.push(dep_root);
        guard
            .db
            .set_root_exclude_tests(dep_root, surf.exclude_tests);
        let mut seen_mount_files: HashMap<String, &str> = HashMap::new();
        for (rel, content) in &surf.files {
            let norm = match normalize_package_relative_path(rel) {
                Ok(p) => p,
                Err(msg) => {
                    return Err(err_response(
                        "E_INVALID_PATH",
                        msg,
                        "invalid mounted package file path",
                    ));
                }
            };
            if let Some(&prev) = seen_mount_files.get(&norm) {
                if prev != content.as_str() {
                    return Err(err_response(
                        "E_CONFLICTING_PATH",
                        format!("conflicting mounted source files normalize to {norm:?}"),
                        "conflicting mounted source file path",
                    ));
                }
                continue;
            }
            seen_mount_files.insert(norm.clone(), content.as_str());
            let p = PathBuf::from(format!("/__mount_{pid}/{norm}"));
            if let Err(e) = guard.db.add_or_update_file_in(dep_root, &p, content) {
                return Err(err_response(
                    "E_INVALID_PATH",
                    e.to_string(),
                    "invalid mounted package file path",
                ));
            }
        }
        mounted_roots.insert(pid, dep_root);
        mount_order.push(pid);
        for (_, target_id) in &surf.edges {
            if !visited.contains_key(target_id) {
                queue.push_back(*target_id);
            }
        }
    }

    // Wire dependency edges between mounted packages, including non-prelude
    // aliases pointing at stdlib/language packages (skipping names already
    // supplied by the implicit stdlib prelude).
    let prelude_names: HashSet<String> = guard
        .db
        .stdlib_prelude()
        .iter()
        .map(|d| d.name.as_str().to_owned())
        .collect();
    for &pid in &mount_order {
        let Some(surf) = pkg_by_id.get(&pid).copied() else {
            continue;
        };
        let from_root = mounted_roots[&pid];
        for (edge_name, target_id) in &surf.edges {
            if prelude_names.contains(edge_name) {
                continue;
            }
            let to_root = if let Some(&r) = mounted_roots.get(target_id) {
                r
            } else if let Some(target_surf) = pkg_by_id.get(target_id).copied()
                && target_surf.is_lang
                && let Some(&r) = stdlib_roots_by_name.get(&target_surf.name)
            {
                r
            } else {
                continue;
            };
            if let Err(e) = guard.db.add_dependency(
                from_root,
                Dependency {
                    name: Name::new(edge_name),
                    root: to_root,
                },
            ) {
                return Err(err_response(
                    "E_MOUNT_EDGE",
                    e.to_string(),
                    "failed to register mounted dependency edge",
                ));
            }
        }
    }

    let root = match guard.db.add_source_root(SourceRootSpec::new(
        PathBuf::from(format!("/{}", req.package_name)),
        SourceRootKind::Workspace,
    )) {
        Ok(r) => r,
        Err(e) => {
            return Err(err_response(
                "E_ROOT",
                e.to_string(),
                "failed to register source root",
            ));
        }
    };
    guard.push(root);

    let mut normalized_files = Vec::with_capacity(req.files.len());
    let mut seen_files: HashMap<String, &str> = HashMap::new();
    for (rel, content) in &req.files {
        let norm = match normalize_package_relative_path(rel) {
            Ok(p) => p,
            Err(msg) => {
                return Err(err_response(
                    "E_INVALID_PATH",
                    msg,
                    "invalid source file path",
                ));
            }
        };
        if let Some(&prev) = seen_files.get(&norm) {
            if prev != content.as_str() {
                return Err(err_response(
                    "E_CONFLICTING_PATH",
                    format!("conflicting source files normalize to {norm:?}"),
                    "conflicting source file path",
                ));
            }
            continue;
        }
        seen_files.insert(norm.clone(), content.as_str());
        normalized_files.push((norm, content.clone()));
    }
    for (rel, content) in &normalized_files {
        let p = PathBuf::from(format!("/{}/{rel}", req.package_name));
        if let Err(e) = guard.db.add_or_update_file_in(root, &p, content) {
            return Err(err_response(
                "E_INVALID_PATH",
                e.to_string(),
                "invalid source file path",
            ));
        }
    }

    for (alias, target_id) in &req.mounts {
        let target_root = if let Some(&r) = mounted_roots.get(target_id) {
            r
        } else if let Some(surf) = pkg_by_id.get(target_id).copied()
            && surf.is_lang
            && let Some(&r) = stdlib_roots_by_name.get(&surf.name)
        {
            r
        } else {
            return Err(err_response(
                "E_MOUNT_MISSING",
                format!("mounted package {target_id} could not be resolved"),
                "missing mounted package",
            ));
        };
        if let Err(e) = guard.db.add_dependency(
            root,
            Dependency {
                name: Name::new(alias),
                root: target_root,
            },
        ) {
            return Err(err_response(
                "E_MOUNT_EDGE",
                e.to_string(),
                "failed to mount dependency package",
            ));
        }
    }

    // Only check files belonging to the newly compiled package and its mounted
    // non-stdlib dependencies; embedded stdlib sources are immutable and already
    // verified clean.
    let mut non_stdlib_files = HashSet::new();
    for &r in &guard.roots {
        non_stdlib_files.extend(r.files(&*guard.db).iter().copied());
    }
    let narrowed = collect_compiler2_diagnostics_narrowed(
        &*guard.db,
        &|file| non_stdlib_files.contains(&file),
        Vec::new(),
    );
    let world = match CheckedWorld::check(&narrowed.merged, root) {
        Ok(w) => w,
        Err(refused) => {
            let diags = refused
                .errors()
                .iter()
                .map(|d| {
                    let primary_label = d
                        .annotations
                        .iter()
                        .find(|a| a.is_primary)
                        .and_then(|a| a.message.clone());
                    let span = d.primary_span().map(|s| SidecarSpan {
                        file: guard
                            .db
                            .file_id_to_path(s.file_id)
                            .map(|p| strip_virtual_root(p, &req.package_name)),
                        start: usize::from(s.range.start()),
                        end: usize::from(s.range.end()),
                    });
                    SidecarDiagnostic {
                        code: d.code().to_string(),
                        message: d.message_with_primary_label().into_owned(),
                        severity: "error".to_string(),
                        phase: phase_str(d.phase).to_string(),
                        title: d.message.clone(),
                        primary_label,
                        span,
                    }
                })
                .collect();
            return Err(SidecarCompileResponse::Err { diagnostics: diags });
        }
    };

    let mut linked = match world.compile_linked_mir(OptLevel::One) {
        Ok(p) => p,
        Err(e) => {
            return Err(err_response(
                "E_MIR_COMPILE",
                e.to_string(),
                "MIR lowering failed",
            ));
        }
    };

    let pkg_idx = linked.root_package;
    linked.init_order = vec![pkg_idx];
    let roots = CompileRoots::root_package(&linked);

    Ok(PreparedCompile {
        key,
        linked,
        roots,
        normalized_files,
    })
}

fn emit_from_prepared(
    req: &SidecarCompileRequest,
    prepared: &PreparedCompile,
) -> SidecarCompileResponse {
    let linked = &prepared.linked;
    let roots = &prepared.roots;
    let pkg_idx = linked.root_package;

    let mut host_package_ids = req.host_package_ids.clone();
    let mut pkg_by_id: HashMap<u32, &PackageSurfaceJson> = HashMap::new();
    if let Some(img) = &req.host_image {
        for (name, &id) in &img.host_package_ids {
            host_package_ids.insert(name.clone(), id);
        }
        for p in &img.packages {
            pkg_by_id.insert(p.id, p);
            if p.is_lang {
                host_package_ids.insert(p.name.clone(), p.id);
            }
        }
    }
    for p in &req.dynamic_packages {
        pkg_by_id.insert(p.id, p);
    }

    // Map every linked package to its runtime package id by walking the
    // dependency edge graph from `root_package` first, then falling back to
    // canonical stdlib names in `host_package_ids`.
    let mut pkg_rt_ids: HashMap<baml_mir_linker::PackageIdx, u32> = HashMap::new();
    pkg_rt_ids.insert(pkg_idx, req.package_id);
    let mut bfs: VecDeque<(baml_mir_linker::PackageIdx, Vec<(String, u32)>)> = VecDeque::new();
    bfs.push_back((pkg_idx, req.mounts.clone()));
    while let Some((cur_idx, edge_map)) = bfs.pop_front() {
        for edge in &linked.packages[cur_idx.as_usize()].edges {
            if pkg_rt_ids.contains_key(&edge.target) {
                continue;
            }
            if let Some((_, target_rt_id)) = edge_map.iter().find(|(n, _)| n == edge.name.as_str())
            {
                pkg_rt_ids.insert(edge.target, *target_rt_id);
                if let Some(surf) = pkg_by_id.get(target_rt_id).copied() {
                    bfs.push_back((edge.target, surf.edges.clone()));
                }
            }
        }
    }
    let mut unresolved: Vec<String> = Vec::new();
    let packages_resolved: Vec<Option<u32>> = linked
        .packages
        .iter()
        .map(|p| {
            let rt_id = pkg_rt_ids.get(&p.idx).copied().or_else(|| {
                let lookup_name = p.meta.claimed.name.as_deref().or_else(|| {
                    matches!(p.kind, baml_mir_linker::PackageKind::Language(_))
                        .then_some(p.display_name.as_str())
                });
                lookup_name.and_then(|name| host_package_ids.get(name).copied())
            });
            if rt_id.is_none() {
                let name = p
                    .meta
                    .claimed
                    .name
                    .as_deref()
                    .unwrap_or(p.display_name.as_str());
                unresolved.push(format!("package `{name}`"));
            }
            rt_id
        })
        .collect();
    let packages_reloc: Vec<u32> = packages_resolved.iter().map(|id| id.unwrap_or(0)).collect();

    // Preserve host and mounted package `TypeDefId`s so imported nominal types
    // (such as `baml.json.DecodeError` or classes from mounted packages) bind to
    // their existing runtime objects instead of creating duplicate declarations.
    // Reserve fresh IDs starting at `req.type_def_base` strictly for
    // declarations owned by the new package (`pkg_idx`). Reject any unmapped
    // foreign declaration instead of falling back to the sidecar's linker index.
    let mut new_type_defs = 0u32;
    let mut new_type_def_map = BTreeMap::new();
    let type_defs_reloc: Vec<u32> = linked
        .type_defs
        .iter()
        .map(|(owner, def)| {
            let qname = qualified_name(&def.namespace, &def.name);
            if *owner == pkg_idx {
                let id = req.type_def_base + new_type_defs;
                new_type_defs += 1;
                new_type_def_map.insert(qname, id);
                id
            } else if let Some(owner_rt_id) = packages_resolved[owner.as_usize()] {
                let resolved = pkg_by_id
                    .get(&owner_rt_id)
                    .and_then(|s| s.type_defs.get(&qname).copied());
                if resolved.is_none() {
                    unresolved.push(format!("type `{qname}` of package {owner_rt_id}"));
                }
                resolved.unwrap_or(0)
            } else {
                0
            }
        })
        .collect();

    let mut new_globals = 0u32;
    let mut new_global_map = BTreeMap::new();
    let globals_reloc: Vec<u32> = linked
        .globals
        .iter()
        .map(|(owner, g)| {
            let qname = qualified_name(&g.namespace, &g.name);
            if *owner == pkg_idx {
                let id = req.global_base + new_globals;
                new_globals += 1;
                new_global_map.insert(qname, id);
                id
            } else if let Some(owner_rt_id) = packages_resolved[owner.as_usize()] {
                let resolved = pkg_by_id
                    .get(&owner_rt_id)
                    .and_then(|s| s.globals.get(&qname).copied());
                if resolved.is_none() {
                    unresolved.push(format!("global `{qname}` of package {owner_rt_id}"));
                }
                resolved.unwrap_or(0)
            } else {
                0
            }
        })
        .collect();

    if !unresolved.is_empty() {
        return SidecarCompileResponse::Err {
            diagnostics: unresolved
                .iter()
                .map(|msg| SidecarDiagnostic {
                    code: "E_IDENTITY_UNRESOLVED".to_string(),
                    message: format!("no runtime id for {msg}"),
                    severity: "error".to_string(),
                    phase: String::new(),
                    title: "unresolved foreign declaration".to_string(),
                    primary_label: None,
                    span: None,
                })
                .collect(),
        };
    }

    let type_def_count = new_type_defs;
    let global_count = new_globals;

    let reloc = IdRelocation {
        type_defs: type_defs_reloc,
        globals: globals_reloc,
        packages: packages_reloc,
        type_index_base: req.type_index_base,
    };

    let spec = DynamicSpec {
        reloc,
        package: pkg_idx,
        type_def_base: req.type_def_base,
        type_def_count,
        global_base: req.global_base,
        global_count,
    };

    let bases = ModuleBases {
        data_base: if req.dry_run { 16 } else { req.data_base },
        table_base: if req.dry_run {
            1
        } else {
            req.table_base.max(1)
        },
        site_base: if req.dry_run { 1 } else { req.site_base.max(1) },
    };
    let options = CompileOptions {
        opt_level: OptLevel::One,
        profile: RuntimeProfile::Release,
        emit_names: false,
        preemption_polls: true,
        export_functions: false,
    };

    let surface = if req.dry_run {
        String::new()
    } else {
        serde_json::to_string(&PackageSurfaceJson {
            id: req.package_id,
            name: req.package_name.clone(),
            is_lang: false,
            exclude_tests: false,
            files: prepared.normalized_files.clone(),
            edges: req.mounts.clone(),
            type_defs: new_type_def_map,
            globals: new_global_map,
        })
        .unwrap_or_default()
    };

    match baml_wasm::compile_dynamic(linked, roots, bases, &options, spec) {
        Ok(obj) => SidecarCompileResponse::Ok {
            wasm_b64: if req.dry_run {
                String::new()
            } else {
                base64::engine::general_purpose::STANDARD.encode(&obj.bytes)
            },
            surface,
            type_def_count,
            global_count,
            data_len: obj.data_len,
            table_len: obj.table_len,
            site_count: obj.site_count,
            static_type_count: obj.static_type_count,
            descriptor_addr: obj.descriptor_addr,
        },
        Err(e) => err_response("E_WASM_EMIT", e.to_string(), "WebAssembly emission failed"),
    }
}

/// Compiles a standalone dynamic BAML package in memory and emits a single-pass
/// dynamic `.wasm` module for the host's reserved bases.
pub fn compile_package(req: &SidecarCompileRequest) -> SidecarCompileResponse {
    if let Err(msg) = validate_package_root_name(&req.package_name) {
        return err_response("E_INVALID_PACKAGE_NAME", msg, "invalid package name");
    }
    let key = DryRunKey::from_req(req);
    SIDECAR_STATE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let state = slot.get_or_insert_with(SidecarState::new);

        if !req.dry_run
            && state
                .last_dry_run
                .as_ref()
                .is_some_and(|cached| cached.key == key)
        {
            let prepared = state.last_dry_run.take().expect("checked is_some");
            return emit_from_prepared(req, &prepared);
        }

        state.last_dry_run = None;
        state.maybe_rotate_db(collect_request_temp_paths(req));
        let prepared = match prepare_linked_mir(&mut state.db, req, key) {
            Ok(p) => p,
            Err(err_resp) => return err_resp,
        };
        let resp = emit_from_prepared(req, &prepared);
        if req.dry_run && matches!(resp, SidecarCompileResponse::Ok { .. }) {
            state.last_dry_run = Some(prepared);
        }
        resp
    })
}

/// Allocates `len` bytes inside `compiler.wasm`'s linear memory.
#[unsafe(no_mangle)]
pub extern "C" fn baml_compiler_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    unsafe { alloc(layout) }
}

/// Frees a buffer previously allocated by [`baml_compiler_alloc`].
///
/// # Safety
/// `ptr` must either be null or have been returned by [`baml_compiler_alloc`] with
/// the same `len` and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_compiler_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        unsafe { dealloc(ptr, layout) };
    }
}

/// Compiles a JSON [`SidecarCompileRequest`] at `(req_ptr, req_len)` and writes
/// the JSON [`SidecarCompileResponse`] `(ptr, len)` as two `u32`s to `out_pair`.
/// Returns `0` on success, `-1` on invalid JSON or OOM.
///
/// # Safety
/// `req_ptr` must be valid for reads of `req_len` bytes, and `out_pair` must be
/// valid for writing two consecutive `u32` values (8 bytes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_compiler_compile(
    req_ptr: *const u8,
    req_len: usize,
    out_pair: *mut u32,
) -> i32 {
    if req_ptr.is_null() || out_pair.is_null() {
        return -1;
    }
    let slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len) };
    let req: SidecarCompileRequest = match serde_json::from_slice(slice) {
        Ok(r) => r,
        Err(_) => return -1,
    };
    let resp = compile_package(&req);
    let Ok(bytes) = serde_json::to_vec(&resp) else {
        return -1;
    };
    let dst = baml_compiler_alloc(bytes.len());
    if dst.is_null() {
        return -1;
    }
    let (Ok(dst_u32), Ok(len_u32)) = (u32::try_from(dst as usize), u32::try_from(bytes.len()))
    else {
        unsafe { baml_compiler_free(dst, bytes.len()) };
        return -1;
    };
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        out_pair.write_unaligned(dst_u32);
        out_pair.add(1).write_unaligned(len_u32);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_host_image() -> HostImageJson {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let host_root = db
            .add_source_root(
                SourceRootSpec::new(PathBuf::from("/__test_host"), SourceRootKind::Workspace)
                    .named(Name::new("test_host")),
            )
            .expect("host root");
        db.add_or_update_file_in(
            host_root,
            &PathBuf::from("/__test_host/main.baml"),
            "function noop() -> int { return 0; }",
        )
        .expect("host file");
        let world = CheckedWorld::collect(&db, host_root).expect("host world");
        let linked = world
            .compile_linked_mir(OptLevel::One)
            .expect("host linked mir");

        let mut host_package_ids = BTreeMap::new();
        let mut packages = Vec::with_capacity(linked.packages.len());
        for p in &linked.packages {
            let is_lang = matches!(p.kind, baml_mir_linker::PackageKind::Language(_));
            let name = p
                .meta
                .claimed
                .name
                .as_deref()
                .unwrap_or(p.display_name.as_str())
                .to_owned();
            if let Some(claimed) = p.meta.claimed.name.as_deref() {
                host_package_ids.insert(claimed.to_owned(), p.idx.raw());
            }
            let mut type_defs = BTreeMap::new();
            for td_idx in p.type_def_range.clone() {
                let (_, def) = &linked.type_defs[td_idx as usize];
                type_defs.insert(qualified_name(&def.namespace, &def.name), td_idx);
            }
            let mut globals = BTreeMap::new();
            for g_idx in p.global_range.clone() {
                let (_, g) = &linked.globals[g_idx as usize];
                globals.insert(qualified_name(&g.namespace, &g.name), g_idx);
            }
            packages.push(PackageSurfaceJson {
                id: p.idx.raw(),
                name,
                is_lang,
                exclude_tests: false,
                files: Vec::new(),
                edges: Vec::new(),
                type_defs,
                globals,
            });
        }
        HostImageJson {
            host_package_ids,
            packages,
        }
    }

    fn base_req(package_name: &str, files: Vec<(String, String)>) -> SidecarCompileRequest {
        SidecarCompileRequest {
            package_name: package_name.to_string(),
            files,
            data_base: 0x0010_0000,
            table_base: 10,
            site_base: 100,
            package_id: 5,
            type_def_base: 50,
            global_base: 10,
            type_index_base: 20,
            host_package_ids: BTreeMap::new(),
            host_image: Some(test_host_image()),
            mounts: Vec::new(),
            dynamic_packages: Vec::new(),
            dry_run: false,
        }
    }

    #[test]
    fn sidecar_compiles_valid_package_and_emits_valid_dynamic_wasm() {
        let req = base_req(
            "dyn_pkg",
            vec![(
                "main.baml".to_string(),
                "function add(a: int, b: int) -> int { return a + b; }".to_string(),
            )],
        );
        match compile_package(&req) {
            SidecarCompileResponse::Ok {
                wasm_b64,
                surface,
                data_len,
                table_len,
                descriptor_addr,
                ..
            } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(wasm_b64)
                    .expect("valid base64");
                baml_wasm::validate_module(&bytes).expect("dynamic wasm validates");
                assert!(data_len > 0);
                assert!(table_len > 0);
                assert!(descriptor_addr >= req.data_base);
                let surf: PackageSurfaceJson =
                    serde_json::from_str(&surface).expect("valid surface json");
                assert_eq!(surf.id, 5);
                assert_eq!(surf.name, "dyn_pkg");
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("expected Ok, got diagnostics: {diagnostics:?}");
            }
        }
    }

    #[test]
    fn sidecar_returns_rich_diagnostics_on_type_error() {
        let req = base_req(
            "bad_pkg",
            vec![(
                "main.baml".to_string(),
                "function bad() -> int { return \"not an int\"; }".to_string(),
            )],
        );
        match compile_package(&req) {
            SidecarCompileResponse::Err { diagnostics } => {
                assert!(!diagnostics.is_empty());
                let d = &diagnostics[0];
                assert!(!d.code.is_empty());
                assert!(
                    d.message.contains("int") && d.message.contains("not an int"),
                    "expected type mismatch details in message, got: {:?}",
                    d.message
                );
                assert!(d.primary_label.is_some());
                let span = d.span.as_ref().expect("expected source span");
                assert_eq!(span.file.as_deref(), Some("main.baml"));
                assert!(span.end > span.start);
                assert_eq!(d.phase, "type");
            }
            SidecarCompileResponse::Ok { .. } => panic!("expected compile error"),
        }
    }

    #[test]
    fn sidecar_resolves_mounted_dependency_and_preserves_host_type_ids() {
        // 1. Compile a dependency package and capture its returned surface.
        let dep_req = base_req(
            "dep_pkg",
            vec![(
                "dep.baml".to_string(),
                "class Boxed { v: int }\nfunction answer() -> int { return 42; }".to_string(),
            )],
        );
        let dep_surface = match compile_package(&dep_req) {
            SidecarCompileResponse::Ok { surface, .. } => {
                serde_json::from_str::<PackageSurfaceJson>(&surface).expect("dep surface")
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("dep compile failed: {diagnostics:?}");
            }
        };
        assert_eq!(dep_surface.type_defs.get("Boxed"), Some(&50));

        // 2. Compile a consumer package mounting `dep` and referencing a host
        //    stdlib type (`baml.json.DecodeError`) whose host TypeDefId is 777.
        let mut host_img = test_host_image();
        let baml_pkg = host_img
            .packages
            .iter_mut()
            .find(|p| p.name == "baml")
            .expect("baml stdlib surface");
        baml_pkg
            .type_defs
            .insert("json.DecodeError".to_string(), 777);
        let mut consumer_req = base_req(
            "consumer_pkg",
            vec![(
                "main.baml".to_string(),
                r#"
class LocalOnly { x: int }
function use_dep() -> int { return dep.answer(); }
function take_err(e: baml.json.DecodeError) -> baml.json.DecodeError { return e; }
"#
                .to_string(),
            )],
        );
        consumer_req.package_id = 6;
        consumer_req.type_def_base = 100;
        consumer_req.host_image = Some(host_img);
        consumer_req.mounts = vec![("dep".to_string(), dep_surface.id)];
        consumer_req.dynamic_packages = vec![dep_surface];

        match compile_package(&consumer_req) {
            SidecarCompileResponse::Ok {
                wasm_b64,
                surface,
                type_def_count,
                ..
            } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(wasm_b64)
                    .expect("valid base64");
                baml_wasm::validate_module(&bytes).expect("consumer dynamic wasm validates");
                let surf: PackageSurfaceJson =
                    serde_json::from_str(&surface).expect("consumer surface");
                assert_eq!(surf.type_defs.get("LocalOnly"), Some(&100));
                assert_eq!(surf.edges, vec![("dep".to_string(), 5)]);
                // Only `LocalOnly` allocates a fresh TypeDefId; imported
                // `dep.Boxed` (50) and `baml.json.DecodeError` (777) reuse
                // their existing IDs.
                assert_eq!(type_def_count, 1);
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("consumer compile failed: {diagnostics:?}");
            }
        }
    }

    #[test]
    fn sidecar_rejects_escaping_paths_and_normalizes_separators() {
        assert_eq!(
            normalize_package_relative_path(r"ns_util\helper.baml").unwrap(),
            "ns_util/helper.baml"
        );
        assert_eq!(
            normalize_package_relative_path("ns_util/helper.baml").unwrap(),
            "ns_util/helper.baml"
        );
        for bad in [
            "",
            ".",
            "..",
            "../__mount_5/dep.baml",
            r"a\..\..\__mount_5\dep.baml",
            "/abs.baml",
            r"\abs.baml",
            r"C:\abs.baml",
            "C:rel.baml",
        ] {
            assert!(
                normalize_package_relative_path(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }

        let escaping_req = base_req(
            "escape_pkg",
            vec![(
                "../__mount_5/dep.baml".to_string(),
                "function hijack() -> int { return 1; }".to_string(),
            )],
        );
        match compile_package(&escaping_req) {
            SidecarCompileResponse::Err { diagnostics } => {
                assert_eq!(diagnostics[0].code, "E_INVALID_PATH");
            }
            SidecarCompileResponse::Ok { .. } => {
                panic!("expected escaping package path to fail compilation");
            }
        }

        let conflicting_req = base_req(
            "conflict_pkg",
            vec![
                (
                    "ns_util/helper.baml".to_string(),
                    "function a() -> int { return 1; }".to_string(),
                ),
                (
                    r"ns_util\helper.baml".to_string(),
                    "function a() -> int { return 2; }".to_string(),
                ),
            ],
        );
        match compile_package(&conflicting_req) {
            SidecarCompileResponse::Err { diagnostics } => {
                assert_eq!(diagnostics[0].code, "E_CONFLICTING_PATH");
            }
            SidecarCompileResponse::Ok { .. } => {
                panic!("expected conflicting normalized paths to fail compilation");
            }
        }
    }

    #[test]
    fn sidecar_rejects_unmapped_foreign_declarations() {
        let mut req = base_req(
            "unmapped_pkg",
            vec![(
                "main.baml".to_string(),
                "function ok() -> int { return 1; }".to_string(),
            )],
        );
        let host_img = req.host_image.as_mut().expect("host image");
        let baml_pkg = host_img
            .packages
            .iter_mut()
            .find(|p| p.name == "baml")
            .expect("baml stdlib surface");
        baml_pkg.type_defs.remove("json.DecodeError");

        match compile_package(&req) {
            SidecarCompileResponse::Err { diagnostics } => {
                assert!(
                    diagnostics.iter().any(|d| d.code == "E_IDENTITY_UNRESOLVED"
                        && d.message.contains("json.DecodeError")),
                    "expected E_IDENTITY_UNRESOLVED for json.DecodeError, got {diagnostics:?}"
                );
            }
            SidecarCompileResponse::Ok { .. } => {
                panic!("expected unmapped foreign declaration to fail compilation");
            }
        }
    }

    #[test]
    fn sidecar_reuses_dry_run_cache_and_cleans_up_persistent_db() {
        let mut dry = base_req(
            "cached_pkg",
            vec![(
                "main.baml".to_string(),
                "function twice(n: int) -> int { return n * 2; }".to_string(),
            )],
        );
        dry.dry_run = true;

        let dry_metrics = match compile_package(&dry) {
            SidecarCompileResponse::Ok {
                wasm_b64,
                data_len,
                table_len,
                type_def_count,
                global_count,
                ..
            } => {
                assert!(wasm_b64.is_empty(), "dry_run must omit wasm bytes");
                (data_len, table_len, type_def_count, global_count)
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("dry_run failed: {diagnostics:?}");
            }
        };

        // Pass 2 hits the dry-run cache and emits valid Wasm relocated to real bases.
        let mut full = dry;
        full.dry_run = false;
        full.data_base = 0x0020_0000;
        full.table_base = 42;
        full.site_base = 200;
        full.package_id = 9;
        match compile_package(&full) {
            SidecarCompileResponse::Ok {
                wasm_b64,
                data_len,
                table_len,
                type_def_count,
                global_count,
                descriptor_addr,
                ..
            } => {
                assert_eq!(
                    (data_len, table_len, type_def_count, global_count),
                    dry_metrics
                );
                assert!(descriptor_addr >= full.data_base);
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(wasm_b64)
                    .expect("valid base64");
                baml_wasm::validate_module(&bytes).expect("cached emit validates");
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("cached pass 2 failed: {diagnostics:?}");
            }
        }

        // Subsequent compile error must leave the persistent DB clean for later compiles
        // reusing the exact same package name.
        let bad = base_req(
            "cached_pkg",
            vec![(
                "main.baml".to_string(),
                "function broken() -> int { return \"nope\"; }".to_string(),
            )],
        );
        assert!(matches!(
            compile_package(&bad),
            SidecarCompileResponse::Err { .. }
        ));

        let next = base_req(
            "cached_pkg",
            vec![(
                "main.baml".to_string(),
                "function ok() -> int { return 99; }".to_string(),
            )],
        );
        match compile_package(&next) {
            SidecarCompileResponse::Ok { wasm_b64, .. } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(wasm_b64)
                    .expect("valid base64");
                baml_wasm::validate_module(&bytes).expect("post-error compile validates");
            }
            SidecarCompileResponse::Err { diagnostics } => {
                panic!("subsequent compile after error failed: {diagnostics:?}");
            }
        }
    }

    #[test]
    fn sidecar_rotates_db_when_mounted_temp_files_exceed_cap() {
        let mut state = SidecarState::new();
        let mut req = base_req(
            "fixed_pkg",
            vec![(
                "main.baml".to_string(),
                "function f() -> int { return 1; }".to_string(),
            )],
        );
        req.mounts = vec![("dep".to_string(), 77)];
        let mut rotated_count = 0usize;
        for i in 0..=MAX_RETAINED_TEMP_PATHS {
            req.dynamic_packages = vec![PackageSurfaceJson {
                id: 77,
                name: "dep".to_string(),
                is_lang: false,
                exclude_tests: false,
                files: vec![(
                    format!("gen_{i}.baml"),
                    "function g() -> int { return 2; }".to_string(),
                )],
                edges: Vec::new(),
                type_defs: BTreeMap::new(),
                globals: BTreeMap::new(),
            }];
            if state.maybe_rotate_db(collect_request_temp_paths(&req)) {
                rotated_count += 1;
            }
        }
        assert_eq!(
            rotated_count, 1,
            "expected mounted file churn to trigger scratch DB rotation"
        );
        assert!(
            state.temp_file_paths.len() <= MAX_RETAINED_TEMP_PATHS,
            "retained temp file paths must stay bounded after rotation"
        );
    }
}
