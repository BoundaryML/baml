//! Compiler-executable-stamped, BEP-91 effect-backed native test result cache.
//!
//! When every package reachable by a `baml test --native` run is proven pure by
//! BEP-91 effect inference (no `EffectTags` — no I/O, no `RustIo`, no `Suspend`
//! — no `Hole::Top`, and no user `rust function`s whose native code lives
//! outside `.baml`), the test suite's outcome is a pure function of:
//! - the compiler executable identity (path, size, mtime, `COMPILER_VERSION`),
//! - the target triple, optimization level, and runtime/std overrides,
//! - the full source text / `.bmeta` bytes of the root package and every
//!   non-stdlib dependency in `program_order`, and
//! - the test selection / timeout / fail-fast parameters.
//!
//! On a cache hit we replay the stored [`FlatReport`] directly without running
//! MIR lowering, Cranelift codegen, native linking, or spawning the test
//! binary. Any impure test (filesystem, env, clock, random, network, process,
//! console output, or user Rust code) is never cached. Pass `--no-cache` or set
//! `BAML_NO_CACHE=1` to bypass the cache unconditionally.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use baml_bcu::mir::OptLevel;
use baml_db::{
    ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::package::{
        edge_table, is_served_from_interface, program_order, world_roots,
    },
    baml_compiler2_hir_ty::effects::{
        mounted_package_has_pure_init_and_impls, mounted_package_is_pure,
        source_package_has_pure_init_and_impls, source_package_has_user_rust_functions,
        source_package_is_pure,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::test_command::FlatReport;

const CACHE_SCHEMA_VERSION: u32 = 1;
const SITE_CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct CachedEntry {
    schema_version: u32,
    report: FlatReport,
}

/// Serialized Tier-2 per-test-site cache entry stored in
/// `<cache_dir>/by_test/<site_key>.json`.
///
/// Only completely passing pure sites (`0` failed, `0` tolerated, `0` skipped)
/// are stored, so replaying cached sites never loses failure diagnostics or
/// tolerated messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CachedSiteEntry {
    schema_version: u32,
    pub(crate) passed_names: Vec<String>,
}

/// Runtime mapping emitted by the synthetic native test driver (`X` records)
/// correlating each registered top-level `test` or `testset` name back to its
/// static declaration `site` key (`<file>#<ordinal>`).
#[derive(Debug, Clone, Default)]
pub(crate) struct TestSiteMap {
    pub(crate) tests: HashMap<String, String>,
    pub(crate) testsets: HashMap<String, String>,
    /// Set when two registrations share the same display name (for example, an
    /// explicit `test "dup#2"` colliding with a registry auto-numbered
    /// `"dup#2"`), making leaf-to-site ownership ambiguous.
    pub(crate) has_ambiguous_names: bool,
}

impl TestSiteMap {
    /// Record a top-level `test` registration, marking the map ambiguous if
    /// another registration already claimed `name`.
    pub(crate) fn insert_test(&mut self, name: String, site: String) {
        if self.testsets.contains_key(&name) || self.tests.insert(name, site).is_some() {
            self.has_ambiguous_names = true;
        }
    }

    /// Record a top-level `testset` registration, marking the map ambiguous if
    /// another registration already claimed `name`.
    pub(crate) fn insert_testset(&mut self, name: String, site: String) {
        if self.tests.contains_key(&name) || self.testsets.insert(name, site).is_some() {
            self.has_ambiguous_names = true;
        }
    }

    /// Resolve a flattened leaf test name back to its unique owning top-level
    /// declaration `site` key, returning `None` if no registration matches or
    /// if multiple registrations (e.g. a top-level `test "a::b"` and a
    /// `testset "a"`) claim the same leaf.
    pub(crate) fn site_for_leaf<'a>(&'a self, leaf: &str) -> Option<&'a str> {
        let mut matched: Option<&'a str> = None;
        if let Some(site) = self.tests.get(leaf) {
            matched = Some(site.as_str());
        }
        for (pos, _) in leaf.rmatch_indices("::") {
            if let Some(site) = self.testsets.get(&leaf[..pos]) {
                if matched.is_some() {
                    return None;
                }
                matched = Some(site.as_str());
            }
        }
        matched
    }
}

/// Per-package Tier-2 (per-test SCC Merkle digest + per-test BEP-91 effects)
/// caching plan.
#[derive(Debug, Clone)]
pub(crate) struct SiteCachePlan {
    pub(crate) cache_dir: PathBuf,
    /// Ordered list of active static test sites in this package.
    pub(crate) active_sites: Vec<String>,
    /// All static test sites known to `baml_test_impact` for this package
    /// (passed as `known` to `TestRegistry.retain_sites`).
    pub(crate) all_known_sites: Vec<String>,
    /// Per-site SHA-256 cache keys for every pure, cacheable active site.
    pub(crate) pure_site_keys: HashMap<String, String>,
    /// Cached passing results already loaded from `<cache_dir>/by_test/`.
    pub(crate) cached_hits: BTreeMap<String, CachedSiteEntry>,
    /// Active sites that must execute (either impure or cache misses).
    pub(crate) uncached_sites: Vec<String>,
    /// Whether partial site skipping is allowed on this run (`true` when
    /// `fail_fast == "off"`, so early-stop semantics are never altered by
    /// skipping cached sites ahead of an uncached failure).
    pub(crate) allow_partial_skip: bool,
}

impl SiteCachePlan {
    /// If every active static test site hit the Tier-2 cache, returns a
    /// complete [`FlatReport`] so the caller can skip MIR lowering, Cranelift
    /// codegen, native linking, and child execution altogether.
    pub(crate) fn all_cached_report(&self) -> Option<FlatReport> {
        if self.active_sites.is_empty() || !self.uncached_sites.is_empty() {
            return None;
        }
        let mut passed_names = Vec::new();
        for site in &self.active_sites {
            let entry = self.cached_hits.get(site)?;
            passed_names.extend(entry.passed_names.iter().cloned());
        }
        let passed = passed_names.len();
        Some(FlatReport {
            outcome: "pass".to_string(),
            skipped_names: Vec::new(),
            skipped_unknown: false,
            passed,
            failed: 0,
            tolerated: 0,
            total: passed,
            passed_names,
            failed_names: Vec::new(),
            tolerated_names: Vec::new(),
            passed_ms: Vec::new(),
            failed_ms: Vec::new(),
            tolerated_ms: Vec::new(),
            messages: Vec::new(),
            priorities: HashMap::new(),
        })
    }

    /// Returns narrowed `(retain_sites, known_sites)` for the native test
    /// driver when some active sites are cached and partial skipping is
    /// permitted.
    pub(crate) fn narrowed_retain_sites(&self) -> Option<(&[String], Option<&[String]>)> {
        if self.allow_partial_skip
            && !self.cached_hits.is_empty()
            && !self.uncached_sites.is_empty()
        {
            Some((
                self.uncached_sites.as_slice(),
                Some(self.all_known_sites.as_slice()),
            ))
        } else {
            None
        }
    }

    /// Persist every pure, completely passing executed site to
    /// `<cache_dir>/by_test/` and merge any skipped cached hits into
    /// `executed`.
    pub(crate) fn merge_and_persist(
        &self,
        executed: &mut FlatReport,
        site_map: &TestSiteMap,
        fail_fast_active: bool,
    ) {
        let identities_complete = executed.passed == executed.passed_names.len()
            && executed.failed == executed.failed_names.len()
            && executed.tolerated == executed.tolerated_names.len()
            && !executed.skipped_unknown
            && !site_map.has_ambiguous_names;

        if identities_complete {
            let mut passed_by_site: HashMap<&str, Vec<String>> = HashMap::new();
            let mut tainted_sites: HashSet<&str> = HashSet::new();
            let mut seen_leaves: HashSet<&str> = HashSet::new();
            let mut ownership_unambiguous = true;

            for name in &executed.passed_names {
                if !seen_leaves.insert(name.as_str()) {
                    ownership_unambiguous = false;
                    break;
                }
                if let Some(site) = site_map.site_for_leaf(name) {
                    passed_by_site.entry(site).or_default().push(name.clone());
                } else {
                    ownership_unambiguous = false;
                    break;
                }
            }
            if ownership_unambiguous {
                for name in executed
                    .failed_names
                    .iter()
                    .chain(&executed.tolerated_names)
                    .chain(&executed.skipped_names)
                {
                    if !seen_leaves.insert(name.as_str()) {
                        ownership_unambiguous = false;
                        break;
                    }
                    if let Some(site) = site_map.site_for_leaf(name) {
                        tainted_sites.insert(site);
                    } else {
                        ownership_unambiguous = false;
                        break;
                    }
                }
            }

            let persist_candidates: &[String] = if self.narrowed_retain_sites().is_some() {
                &self.uncached_sites
            } else {
                &self.active_sites
            };

            if ownership_unambiguous {
                for site in persist_candidates {
                    let Some(cache_key) = self.pure_site_keys.get(site) else {
                        continue;
                    };
                    if tainted_sites.contains(site.as_str()) {
                        continue;
                    }
                    let passed_leaves = passed_by_site.remove(site.as_str()).unwrap_or_default();
                    // Under active fail-fast when a failure occurred, a site with
                    // zero reported leaves may have been skipped before expansion
                    // rather than filtered out — never cache an empty result then.
                    if fail_fast_active && executed.failed > 0 && passed_leaves.is_empty() {
                        continue;
                    }
                    write_cached_site(
                        &self.cache_dir,
                        cache_key,
                        &CachedSiteEntry {
                            schema_version: SITE_CACHE_SCHEMA_VERSION,
                            passed_names: passed_leaves,
                        },
                    );
                }
            }
        }

        // Only merge cached hits when we actually skipped them during execution.
        if self.narrowed_retain_sites().is_some() {
            let mut cached_leaves = Vec::new();
            for site in &self.active_sites {
                if let Some(entry) = self.cached_hits.get(site) {
                    cached_leaves.extend(entry.passed_names.iter().cloned());
                }
            }
            if !cached_leaves.is_empty() {
                // Keep `passed_ms` aligned with `passed_names` using the `-1`
                // sentinel for cached leaves so executed tests keep their real
                // durations while cached leaves display no stale timing.
                if !executed.passed_ms.is_empty()
                    && executed.passed_ms.len() < executed.passed_names.len()
                {
                    executed.passed_ms.resize(executed.passed_names.len(), -1);
                }
                let count = cached_leaves.len();
                executed.passed_names.extend(cached_leaves);
                if !executed.passed_ms.is_empty() {
                    executed.passed_ms.extend(std::iter::repeat_n(-1i64, count));
                }
                executed.passed += count;
                executed.total += count;
            }
        }
    }
}

/// Returns `true` when `BAML_NO_CACHE`, `BAML_GC_STRESS`, or
/// `BAML_MIGRATE_STRESS` requests bypassing the test cache (so stress runs
/// always execute the compiled runner).
pub(crate) fn env_disables_cache() -> bool {
    baml_env::raw_var("BAML_NO_CACHE").is_some_and(|v| is_truthy_env(&v))
        || baml_env::raw_var("BAML_GC_STRESS").is_some_and(|v| is_truthy_env(&v))
        || baml_env::raw_var("BAML_MIGRATE_STRESS").is_some_and(|v| is_truthy_env(&v))
}

fn is_truthy_env(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Directory storing cached pure native test reports for `project_root`.
pub(crate) fn cache_dir(project_root: &Path) -> PathBuf {
    if let Some(override_dir) = baml_env::raw_var("BAML_TEST_CACHE_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    crate::project_load::baml_home(project_root)
        .join(".baml")
        .join("test_cache")
}

/// Returns `true` iff BEP-91 proves the root package and all transitive
/// non-stdlib dependencies are completely pure and contain no external user
/// Rust code.
pub(crate) fn is_package_pure(db: &ProjectDatabase, package: SourceRoot) -> bool {
    for root in program_order(db, package, world_roots(db, package)) {
        if root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        if is_served_from_interface(db, root) {
            if !mounted_package_is_pure(db, root) {
                return false;
            }
            continue;
        }
        if !source_package_is_pure(db, root) {
            return false;
        }
    }
    true
}

/// Returns `true` iff every non-stdlib dependency of `package` (excluding
/// `package` itself) has no user `rust function`s, has pure & deeply immutable
/// global initializers, and has only pure `impl` / interface default methods.
pub(crate) fn dependencies_have_pure_init_and_impls(
    db: &ProjectDatabase,
    package: SourceRoot,
) -> bool {
    for root in program_order(db, package, world_roots(db, package)) {
        if root == package || root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        if is_served_from_interface(db, root) {
            if !mounted_package_has_pure_init_and_impls(db, root) {
                return false;
            }
            continue;
        }
        if !source_package_has_pure_init_and_impls(db, root) {
            return false;
        }
    }
    true
}

/// Precomputed SHA-256 fingerprint of the compiler executable, target triple,
/// optimization level, resolved runtime archive, and stdlib archives.
/// Computing this once per `baml test` invocation avoids re-hashing hundreds
/// of megabytes of static archives across Tier-1/Tier-2 checks and workspace
/// packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnvFingerprint([u8; 32]);

/// Compute the shared compiler + runtime + stdlib archive fingerprint once.
/// Returns `None` if an active runtime or stdlib archive cannot be read.
pub(crate) fn compute_env_fingerprint(
    target_triple: &str,
    opt_level: OptLevel,
    runtime_lib: Option<&Path>,
    std_lib_dir: Option<&Path>,
) -> Option<EnvFingerprint> {
    let mut h = Sha256::new();
    // 1. Compiler executable stamp (automatically invalidates on compiler rebuild).
    hash_str(&mut h, baml_bcu::COMPILER_VERSION);
    if let Ok(exe) = std::env::current_exe() {
        h.update([1u8]);
        hash_file_stamp(&mut h, &exe);
    } else {
        h.update([0u8]);
    }

    // 2. Target & build config (resolving effective runtime/stdlib archives,
    //    including `BAML_RUNTIME_LIB` and `BAML_NATIVE_STD_LIB_DIR` overrides).
    hash_str(&mut h, target_triple);
    h.update([opt_level_tag(opt_level)]);
    let resolved_runtime_lib =
        crate::native_link::resolve_runtime_lib(runtime_lib, target_triple).ok();
    let resolved_runtime_canonical = resolved_runtime_lib
        .as_deref()
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    match &resolved_runtime_lib {
        Some(path) => {
            h.update([1u8]);
            if !hash_file_contents(&mut h, path) {
                return None;
            }
        }
        None => {
            h.update([0u8]);
            if let Some(raw) = runtime_lib.map(Path::to_path_buf).or_else(|| {
                baml_env::os_var("BAML_RUNTIME_LIB")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            }) {
                h.update([1u8]);
                hash_str(&mut h, &raw.to_string_lossy());
            } else {
                h.update([0u8]);
            }
        }
    }
    let std_lib_dirs = crate::native_link::std_lib_search_dirs(
        std_lib_dir,
        resolved_runtime_lib.as_deref().and_then(Path::parent),
        target_triple,
    );
    h.update((std_lib_dirs.len() as u64).to_le_bytes());
    for dir in &std_lib_dirs {
        if !hash_archive_dir(&mut h, dir, resolved_runtime_canonical.as_deref()) {
            return None;
        }
    }
    Some(EnvFingerprint(h.finalize().into()))
}

/// Inputs that uniquely determine the result of a pure native test run.
pub(crate) struct CacheKeyInputs<'a> {
    pub(crate) target_triple: &'a str,
    pub(crate) opt_level: OptLevel,
    pub(crate) runtime_lib: Option<&'a Path>,
    pub(crate) std_lib_dir: Option<&'a Path>,
    pub(crate) env_fingerprint: Option<&'a std::cell::OnceCell<Option<EnvFingerprint>>>,
    pub(crate) profile_include: &'a [String],
    pub(crate) profile_exclude: &'a [String],
    pub(crate) cli_include: &'a [String],
    pub(crate) cli_exclude: &'a [String],
    pub(crate) retain_sites: Option<(&'a [String], Option<&'a [String]>)>,
    pub(crate) priorities: &'a [(String, f64)],
    pub(crate) max_concurrency: i64,
    pub(crate) fail_fast: &'a str,
    pub(crate) fail_fast_ratio: f64,
    pub(crate) test_timeout_ms: i64,
}

fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

fn hash_str_slice(h: &mut Sha256, items: &[String]) {
    h.update((items.len() as u64).to_le_bytes());
    for item in items {
        hash_str(h, item);
    }
}

fn hash_file_stamp(h: &mut Sha256, path: &Path) {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    hash_str(h, &canonical.to_string_lossy());
    if let Ok(meta) = std::fs::metadata(&canonical) {
        h.update([1u8]);
        h.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified()
            && let Ok(dur) = modified.duration_since(UNIX_EPOCH)
        {
            h.update([1u8]);
            h.update(dur.as_secs().to_le_bytes());
            h.update(dur.subsec_nanos().to_le_bytes());
        } else {
            h.update([0u8]);
        }
    } else {
        h.update([0u8]);
    }
}

/// Stream the full byte contents of `path` into `h`. Returns `false` if the
/// file cannot be read so callers can fail closed and skip cache reuse.
fn hash_file_contents(h: &mut Sha256, path: &Path) -> bool {
    use std::io::Read as _;

    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    hash_str(h, &canonical.to_string_lossy());
    let Ok(mut file) = std::fs::File::open(&canonical) else {
        return false;
    };
    let mut total: u64 = 0;
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n as u64);
                h.update(&buf[..n]);
            }
            Err(_) => return false,
        }
    }
    h.update(total.to_le_bytes());
    true
}

fn opt_level_tag(opt: OptLevel) -> u8 {
    match opt {
        OptLevel::Zero => 0,
        OptLevel::One => 1,
        OptLevel::Two => 2,
    }
}

/// Fingerprint the contents of all linked stdlib static archive files
/// (`*.a` / `*.lib`) in `dir` in sorted filename order so changes to any linked
/// stdlib archive invalidate the cache even when size and mtime are unchanged.
///
/// Skips `libbaml_native_compiler.{a,lib}` (only linked when
/// `uses_reflection_api` is true, which bypasses the test cache) and the
/// already-hashed `resolved_runtime_canonical`, and hashes the remaining
/// archives in parallel across CPU cores before folding their sorted digests
/// into `h`. Returns `false` if an existing archive cannot be read.
fn hash_archive_dir(h: &mut Sha256, dir: &Path, resolved_runtime_canonical: Option<&Path>) -> bool {
    hash_str(h, &dir.to_string_lossy());
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        h.update([0u8]);
        return true;
    };
    let mut archives: Vec<(String, PathBuf)> = read_dir
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_archive = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("a") || ext.eq_ignore_ascii_case("lib")
                });
            if !is_archive || !path.is_file() {
                return None;
            }
            if name.eq_ignore_ascii_case("libbaml_native_compiler.a")
                || name.eq_ignore_ascii_case("baml_native_compiler.lib")
            {
                return None;
            }
            if let Some(rt) = resolved_runtime_canonical {
                let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if canonical == rt {
                    return None;
                }
            }
            Some((name, path))
        })
        .collect();
    archives.sort_by(|a, b| a.0.cmp(&b.0));
    h.update([1u8]);
    h.update((archives.len() as u64).to_le_bytes());

    if archives.is_empty() {
        return true;
    }

    let workers = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(archives.len());

    let digests: Vec<Option<[u8; 32]>> = if workers <= 1 {
        archives
            .iter()
            .map(|(_, path)| {
                let mut file_hasher = Sha256::new();
                hash_file_contents(&mut file_hasher, path).then(|| file_hasher.finalize().into())
            })
            .collect()
    } else {
        let mut results: Vec<Option<[u8; 32]>> = vec![None; archives.len()];
        let chunk_size = archives.len().div_ceil(workers);
        std::thread::scope(|scope| {
            for (archive_chunk, result_chunk) in archives
                .chunks(chunk_size)
                .zip(results.chunks_mut(chunk_size))
            {
                scope.spawn(move || {
                    for ((_, path), slot) in archive_chunk.iter().zip(result_chunk.iter_mut()) {
                        let mut file_hasher = Sha256::new();
                        if hash_file_contents(&mut file_hasher, path) {
                            *slot = Some(file_hasher.finalize().into());
                        }
                    }
                });
            }
        });
        results
    };

    for ((name, _), digest) in archives.iter().zip(digests) {
        let Some(digest) = digest else {
            return false;
        };
        hash_str(h, name);
        h.update(digest);
    }
    true
}

/// Returns `true` when any explicit or environment-provided native library or
/// linker override (`--runtime-lib`, `BAML_RUNTIME_LIB`, `--std-lib-dir`,
/// `BAML_NATIVE_STD_LIB_DIR`, `BAML_CC` / `CC`) resolves to a valid on-disk
/// path. Returning `false` causes the caller to bypass the cache so a broken
/// override still surfaces its linker error on a warm run.
pub(crate) fn native_lib_overrides_valid(
    runtime_lib: Option<&Path>,
    std_lib_dir: Option<&Path>,
    target_triple: &str,
) -> bool {
    if crate::native_link::resolve_runtime_lib(runtime_lib, target_triple).is_err() {
        return false;
    }
    if !crate::native_link::linker_override_is_valid(target_triple) {
        return false;
    }
    let explicit_std_dir = std_lib_dir.map(Path::to_path_buf).or_else(|| {
        baml_env::os_var("BAML_NATIVE_STD_LIB_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    if let Some(dir) = explicit_std_dir
        && !dir.is_dir()
    {
        return false;
    }
    true
}

/// Hash the compiler executable stamp, target triple, optimization level,
/// resolved runtime archive, and resolved stdlib archives into `h`. Returns
/// `false` if any active archive cannot be read.
fn hash_compiler_and_runtime_env(h: &mut Sha256, inputs: &CacheKeyInputs<'_>) -> bool {
    let fp = match inputs.env_fingerprint {
        Some(cell) => *cell.get_or_init(|| {
            compute_env_fingerprint(
                inputs.target_triple,
                inputs.opt_level,
                inputs.runtime_lib,
                inputs.std_lib_dir,
            )
        }),
        None => compute_env_fingerprint(
            inputs.target_triple,
            inputs.opt_level,
            inputs.runtime_lib,
            inputs.std_lib_dir,
        ),
    };
    let Some(fp) = fp else {
        return false;
    };
    h.update(fp.0);
    true
}

/// Hash a package's edge table and full source / `.bmeta` contents into `h`.
fn hash_package_edges_and_contents(
    h: &mut Sha256,
    db: &ProjectDatabase,
    root: SourceRoot,
    package: SourceRoot,
    root_indices: &HashMap<SourceRoot, u64>,
    include_sources: bool,
) {
    // Hash package-relative role (tested root vs dependency) rather than
    // `SourceRootKind` / `self_name`, so selecting a dependency alongside
    // its consumer in a shared workspace DB produces the exact same key.
    h.update([u8::from(root == package)]);
    let mut edges: Vec<(String, u64)> = edge_table(db, root)
        .iter()
        .map(|(edge_name, target)| {
            let target_idx = root_indices.get(target).copied().unwrap_or(u64::MAX);
            (edge_name.as_str().to_owned(), target_idx)
        })
        .collect();
    edges.sort();
    h.update((edges.len() as u64).to_le_bytes());
    for (edge_name, target_idx) in edges {
        hash_str(h, &edge_name);
        h.update(target_idx.to_le_bytes());
    }
    if !include_sources {
        return;
    }
    if let Some(iface_bytes) = root.interface(db) {
        h.update([2u8]);
        h.update((iface_bytes.len() as u64).to_le_bytes());
        h.update(iface_bytes);
    } else {
        let files = root.files(db);
        h.update([1u8]);
        h.update((files.len() as u64).to_le_bytes());
        for &file in files {
            hash_str(h, file.path(db).as_str());
            hash_str(h, file.text(db));
        }
    }
}

/// Compute a 64-char hex SHA-256 key covering compiler binary stamp, build
/// configuration, archive contents, every reachable non-stdlib package's source
/// / `.bmeta` bytes and dependency edges, and all test selection options.
/// Returns `None` if an active runtime or stdlib archive cannot be read.
pub(crate) fn compute_cache_key(
    db: &ProjectDatabase,
    package: SourceRoot,
    inputs: &CacheKeyInputs<'_>,
) -> Option<String> {
    let mut h = Sha256::new();
    h.update(b"baml-native-test-cache-v1\0");
    h.update(CACHE_SCHEMA_VERSION.to_le_bytes());

    if !hash_compiler_and_runtime_env(&mut h, inputs) {
        return None;
    }

    // 3. All reachable non-stdlib packages in deterministic `program_order`,
    //    including each package's dependency edge graph so rewiring a named
    //    edge between identically-ordered packages invalidates the cache.
    let roots = program_order(db, package, world_roots(db, package));
    let root_indices: HashMap<SourceRoot, u64> = roots
        .iter()
        .enumerate()
        .map(|(i, &r)| (r, i as u64))
        .collect();
    for &root in &roots {
        if root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        hash_package_edges_and_contents(&mut h, db, root, package, &root_indices, true);
    }

    // 4. Test selection and runner options.
    hash_str_slice(&mut h, inputs.profile_include);
    hash_str_slice(&mut h, inputs.profile_exclude);
    hash_str_slice(&mut h, inputs.cli_include);
    hash_str_slice(&mut h, inputs.cli_exclude);
    match inputs.retain_sites {
        Some((sites, known)) => {
            h.update([1u8]);
            hash_str_slice(&mut h, sites);
            match known {
                Some(k) => {
                    h.update([1u8]);
                    hash_str_slice(&mut h, k);
                }
                None => h.update([0u8]),
            }
        }
        None => h.update([0u8]),
    }
    let mut sorted_priorities: Vec<(&str, u64)> = inputs
        .priorities
        .iter()
        .map(|(name, score)| (name.as_str(), score.to_bits()))
        .collect();
    sorted_priorities.sort_unstable();
    h.update((sorted_priorities.len() as u64).to_le_bytes());
    for (name, bits) in sorted_priorities {
        hash_str(&mut h, name);
        h.update(bits.to_le_bytes());
    }
    h.update(inputs.max_concurrency.to_le_bytes());
    hash_str(&mut h, inputs.fail_fast);
    h.update(inputs.fail_fast_ratio.to_bits().to_le_bytes());
    h.update(inputs.test_timeout_ms.to_le_bytes());

    Some(hex::encode(h.finalize()))
}

/// Extract the decoded base name (portion before the first `#`) when a test
/// declaration's `RootSnapshot::display` (`"<file>: test <name_expr>"`) is a
/// single complete plain double-quoted string literal (`"..."`) or raw string
/// literal (`r"..."`); returns `None` for dynamic name expressions,
/// concatenations (such as `"" + label() + ""`), interpolated backtick strings,
/// or malformed literals.
fn literal_test_base_name(display: &str) -> Option<String> {
    let expr = display
        .split_once(": test ")
        .map_or(display, |(_, rest)| rest)
        .trim();
    let decoded = if let Some(inner) = expr.strip_prefix("r\"").and_then(|s| s.strip_suffix('"')) {
        if inner.contains('"') {
            return None;
        }
        inner.to_owned()
    } else {
        let inner = expr.strip_prefix('"').and_then(|s| s.strip_suffix('"'))?;
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                // An unescaped quote inside the outer delimiters means `expr`
                // is a compound expression (e.g. `"" + label() + ""`), not a
                // single string literal.
                '"' => return None,
                '\\' => {
                    // A trailing lone backslash escapes the closing quote.
                    chars.next()?;
                }
                _ => {}
            }
        }
        baml_db::escape::unescape_string_literal(inner)
    };
    Some(decoded.split('#').next().unwrap_or(&decoded).to_owned())
}

fn is_site_selected(site: &str, selected_impact: Option<(&[String], Option<&[String]>)>) -> bool {
    let Some((sites, known)) = selected_impact else {
        return true;
    };
    if sites.iter().any(|s| s == site) {
        return true;
    }
    match known {
        Some(k) => !k.iter().any(|s| s == site),
        None => false,
    }
}

/// Plan Tier-2 per-test SCC Merkle digest caching for `package` using
/// `baml_test_impact`'s Tarjan SCC reachability graph and per-test BEP-91
/// effect inference.
///
/// Returns `None` when per-test caching cannot be proven sound for `package`
/// (e.g. user `rust function`s, throwing top-level initializers, impure global
/// initializers, dynamic `testing.registry()` / `reflect.Package.{root,current}`
/// usage, impure dependencies, or incomplete impact graphs beyond
/// `USES_OTHER_PACKAGES`).
pub(crate) fn plan_site_cache(
    db: &ProjectDatabase,
    package: SourceRoot,
    cache_dir: PathBuf,
    inputs: &CacheKeyInputs<'_>,
    has_throwing_init: bool,
    uses_reflection_api: bool,
) -> Option<SiteCachePlan> {
    if has_throwing_init
        || uses_reflection_api
        || is_served_from_interface(db, package)
        || source_package_has_user_rust_functions(db, package)
        || !dependencies_have_pure_init_and_impls(db, package)
    {
        return None;
    }

    let snapshot = baml_test_impact::ImpactGraph::build(db, package).snapshot();
    // Allow `USES_OTHER_PACKAGES` when every transitive non-stdlib dependency
    // passed `dependencies_have_pure_init_and_impls` above (and is hashed into
    // the base key below); reject any other incompleteness (missing source
    // maps, stray code, etc.).
    for reason in &snapshot.incomplete {
        if reason != baml_test_impact::USES_OTHER_PACKAGES {
            return None;
        }
    }

    // Global initializers execute before every test in the binary: if any
    // initializer has external effects, disable per-test caching for the
    // package.
    let mut initializers: Vec<(&str, u128)> = Vec::new();
    let mut test_roots: Vec<(&baml_test_impact::RootSnapshot, &str)> = Vec::new();
    for root in &snapshot.roots {
        match &root.kind {
            baml_test_impact::RootKind::Initializer => {
                if !root.effects.is_empty() {
                    return None;
                }
                initializers.push((root.key.as_str(), root.fingerprint.0));
            }
            baml_test_impact::RootKind::Test { site } => {
                test_roots.push((root, site.as_str()));
            }
        }
    }
    if test_roots.is_empty()
        || !test_roots.iter().any(|&(root, site)| {
            is_site_selected(site, inputs.retain_sites)
                && root.effects.is_empty()
                && root.reads_mutable.is_empty()
                && root.writes_mutable.is_empty()
        })
    {
        return None;
    }

    // Build shared base SHA-256 hasher ONCE per package (amortizing archive
    // and dependency hashing across all test sites in the package).
    let mut base = Sha256::new();
    base.update(b"baml-native-test-site-cache-v1\0");
    base.update(SITE_CACHE_SCHEMA_VERSION.to_le_bytes());
    if !hash_compiler_and_runtime_env(&mut base, inputs) {
        return None;
    }

    // Hash the package's dependency edge graph + full contents of every
    // transitive non-stdlib dependency (excluding `package` itself, whose
    // reached declarations are fingerprinted per-site by `root.fingerprint`).
    let roots = program_order(db, package, world_roots(db, package));
    let root_indices: HashMap<SourceRoot, u64> = roots
        .iter()
        .enumerate()
        .map(|(i, &r)| (r, i as u64))
        .collect();
    for &root in &roots {
        if root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        hash_package_edges_and_contents(
            &mut base,
            db,
            root,
            package,
            &root_indices,
            root != package,
        );
    }

    // Hash global initialization order and every initializer's SCC fingerprint.
    base.update(snapshot.init_order.0.to_le_bytes());
    base.update((initializers.len() as u64).to_le_bytes());
    for (key, fp) in initializers {
        hash_str(&mut base, key);
        base.update(fp.to_le_bytes());
    }

    // Hash test selection filters and runtime options that can affect which
    // leaves run or whether a test times out.
    hash_str_slice(&mut base, inputs.profile_include);
    hash_str_slice(&mut base, inputs.profile_exclude);
    hash_str_slice(&mut base, inputs.cli_include);
    hash_str_slice(&mut base, inputs.cli_exclude);
    base.update(inputs.max_concurrency.to_le_bytes());
    base.update(inputs.test_timeout_ms.to_le_bytes());

    // Group test declarations by base name so adding a colliding duplicate
    // test name in another file invalidates `#2` numbering without disturbing
    // unrelated tests.
    //
    // If any test has a dynamic name expression, its computed runtime name can
    // affect `#2` numbering for other declarations: fail closed if a dynamic
    // name site is impure (since its name can vary without source changes), and
    // otherwise include every dynamic-name site's SCC fingerprint in the shared
    // collision context so editing a helper that computes a dynamic name
    // invalidates every cached site.
    let mut has_dynamic_name = false;
    let mut base_names: Vec<Option<String>> = Vec::with_capacity(test_roots.len());
    let mut by_base_name: HashMap<String, Vec<(&str, &str)>> = HashMap::new();
    for &(root, site) in &test_roots {
        let base_name = literal_test_base_name(&root.display);
        match &base_name {
            Some(name) => {
                by_base_name
                    .entry(name.clone())
                    .or_default()
                    .push((site, root.display.as_str()));
            }
            None => {
                if !root.effects.is_empty()
                    || !root.reads_mutable.is_empty()
                    || !root.writes_mutable.is_empty()
                {
                    return None;
                }
                has_dynamic_name = true;
            }
        }
        base_names.push(base_name);
    }

    let mut all_known_sites: Vec<String> = test_roots
        .iter()
        .map(|&(_, site)| site.to_owned())
        .collect();
    all_known_sites.sort();
    all_known_sites.dedup();

    let mut active_sites = Vec::new();
    let mut pure_site_keys = HashMap::new();
    let mut cached_hits = BTreeMap::new();
    let mut uncached_sites = Vec::new();

    for (idx, &(root, site)) in test_roots.iter().enumerate() {
        if !is_site_selected(site, inputs.retain_sites) {
            continue;
        }
        active_sites.push(site.to_owned());

        let is_site_pure = root.effects.is_empty()
            && root.reads_mutable.is_empty()
            && root.writes_mutable.is_empty();
        if !is_site_pure {
            uncached_sites.push(site.to_owned());
            continue;
        }

        let mut h = base.clone();
        hash_str(&mut h, site);
        hash_str(&mut h, &root.key);
        h.update(root.fingerprint.0.to_le_bytes());
        if has_dynamic_name {
            h.update([1u8]);
            h.update((test_roots.len() as u64).to_le_bytes());
            for (other_idx, &(other, other_site)) in test_roots.iter().enumerate() {
                hash_str(&mut h, other_site);
                hash_str(&mut h, &other.display);
                if base_names[other_idx].is_none() {
                    h.update([1u8]);
                    h.update(other.fingerprint.0.to_le_bytes());
                } else {
                    h.update([0u8]);
                }
            }
        } else if let Some(base_name) = base_names[idx].as_deref()
            && let Some(siblings) = by_base_name.get(base_name)
        {
            h.update([0u8]);
            h.update((siblings.len() as u64).to_le_bytes());
            for &(sib_site, sib_display) in siblings {
                hash_str(&mut h, sib_site);
                hash_str(&mut h, sib_display);
            }
        } else {
            h.update([2u8]);
        }

        let key = hex::encode(h.finalize());
        if let Some(entry) = read_cached_site(&cache_dir, &key) {
            cached_hits.insert(site.to_owned(), entry);
        } else {
            uncached_sites.push(site.to_owned());
        }
        pure_site_keys.insert(site.to_owned(), key);
    }

    if pure_site_keys.is_empty() {
        return None;
    }

    Some(SiteCachePlan {
        cache_dir,
        active_sites,
        all_known_sites,
        pure_site_keys,
        cached_hits,
        uncached_sites,
        allow_partial_skip: inputs.fail_fast == "off",
    })
}

/// Look up a Tier-2 per-test-site cached entry in `<dir>/by_test/<key>.json`.
pub(crate) fn read_cached_site(dir: &Path, key: &str) -> Option<CachedSiteEntry> {
    let path = dir.join("by_test").join(format!("{key}.json"));
    let raw = std::fs::read(&path).ok()?;
    let entry: CachedSiteEntry = serde_json::from_slice(&raw).ok()?;
    (entry.schema_version == SITE_CACHE_SCHEMA_VERSION).then_some(entry)
}

/// Persist a Tier-2 per-test-site cached entry atomically into
/// `<dir>/by_test/<key>.json`. Cache write errors are non-fatal.
pub(crate) fn write_cached_site(dir: &Path, key: &str, entry: &CachedSiteEntry) {
    let sub = dir.join("by_test");
    if std::fs::create_dir_all(&sub).is_err() {
        return;
    }
    let Ok(bytes) = serde_json::to_vec(entry) else {
        return;
    };
    let final_path = sub.join(format!("{key}.json"));
    let tmp_name = format!("{key}.{}.tmp", uuid::Uuid::new_v4().simple());
    let tmp_path = sub.join(tmp_name);
    if std::fs::write(&tmp_path, bytes).is_ok() {
        if std::fs::rename(&tmp_path, &final_path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    } else {
        let _ = std::fs::remove_file(&tmp_path);
    }
}

/// Look up a cached passing [`FlatReport`] for `key`.
pub(crate) fn read_cached_report(dir: &Path, key: &str) -> Option<FlatReport> {
    let path = dir.join(format!("{key}.json"));
    let raw = std::fs::read(&path).ok()?;
    let entry: CachedEntry = serde_json::from_slice(&raw).ok()?;
    (entry.schema_version == CACHE_SCHEMA_VERSION).then_some(entry.report)
}

/// Persist a passing [`FlatReport`] atomically into `dir/<key>.json`.
/// Cache write errors are non-fatal (silently ignored).
pub(crate) fn write_cached_report(dir: &Path, key: &str, report: &FlatReport) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let entry = CachedEntry {
        schema_version: CACHE_SCHEMA_VERSION,
        report: report.clone(),
    };
    let Ok(bytes) = serde_json::to_vec(&entry) else {
        return;
    };
    let final_path = dir.join(format!("{key}.json"));
    let tmp_name = format!("{key}.{}.tmp", uuid::Uuid::new_v4().simple());
    let tmp_path = dir.join(tmp_name);
    if std::fs::write(&tmp_path, bytes).is_ok() {
        if std::fs::rename(&tmp_path, &final_path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    } else {
        let _ = std::fs::remove_file(&tmp_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> FlatReport {
        FlatReport {
            outcome: "passed".to_string(),
            skipped_names: Vec::new(),
            skipped_unknown: false,
            passed: 2,
            failed: 0,
            tolerated: 0,
            total: 2,
            passed_names: vec!["root::a".to_string(), "root::b".to_string()],
            failed_names: Vec::new(),
            tolerated_names: Vec::new(),
            passed_ms: vec![1, 2],
            failed_ms: Vec::new(),
            tolerated_ms: Vec::new(),
            messages: Vec::new(),
            priorities: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn truthy_env_parsing() {
        assert!(is_truthy_env("1"));
        assert!(is_truthy_env("true"));
        assert!(is_truthy_env("TRUE"));
        assert!(is_truthy_env("yes"));
        assert!(is_truthy_env(" on "));
        assert!(!is_truthy_env("0"));
        assert!(!is_truthy_env("false"));
        assert!(!is_truthy_env(""));
    }

    #[test]
    fn cache_read_write_round_trip_and_miss() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let report = sample_report();
        assert!(read_cached_report(tmp.path(), "abc123").is_none());

        write_cached_report(tmp.path(), "abc123", &report);
        let loaded = read_cached_report(tmp.path(), "abc123").expect("cache hit");
        assert_eq!(loaded.outcome, report.outcome);
        assert_eq!(loaded.passed, report.passed);
        assert_eq!(loaded.passed_names, report.passed_names);
        assert!(read_cached_report(tmp.path(), "different_key").is_none());
    }

    #[test]
    fn is_package_pure_distinguishes_pure_io_and_rust_functions() {
        let make_db = |src: &str| {
            let tmp = tempfile::tempdir().expect("tempdir");
            let src_dir = tmp.path().join("baml_src");
            std::fs::create_dir_all(&src_dir).expect("mkdir baml_src");
            let file = src_dir.join("main.baml");
            std::fs::write(&file, src).expect("write baml");
            let session =
                crate::project_session::ProjectSession::open(Some(tmp.path()), None, "test")
                    .expect("open session");
            (tmp, session)
        };

        let (_t1, pure) = make_db(
            r#"
function add(a: int, b: int) -> int { a + b }
test "pure" { assert.equal(add(1, 2), 3); }
"#,
        );
        assert!(
            is_package_pure(&pure.db, pure.package),
            "pure arithmetic test package must be BEP-91 pure"
        );

        let (_t2, io) = make_db(
            r#"
test "reads env" {
    let _v = baml.env.get("HOME");
}
"#,
        );
        assert!(
            !is_package_pure(&io.db, io.package),
            "package calling baml.env.get must NOT be BEP-91 pure"
        );

        let (_t3, rust) = make_db(
            r#"
//baml:effects none
rust function my_rust(x: int) -> int
test "rust" { assert.equal(my_rust(1), 1); }
"#,
        );
        assert!(
            !is_package_pure(&rust.db, rust.package),
            "package containing user rust function must not be cached"
        );

        let (_t4, indirect) = make_db(
            r#"
let g = baml.env.get
test "indirect env" {
    let _v = g("HOME");
}
"#,
        );
        assert!(
            !is_package_pure(&indirect.db, indirect.package),
            "package with Hole::Indirect (calling via top-level function alias) must not be cached"
        );

        let (_t5, mutable_global) = make_db(
            r#"
let state: int[] = []
test "mutates global" {
    state.push(1);
    assert.equal(state.length(), 1);
}
"#,
        );
        assert!(
            !is_package_pure(&mutable_global.db, mutable_global.package),
            "package with mutable shared top-level global container must not be cached"
        );

        let (_t6, immutable_const) = make_db(
            r#"
const LIMIT = 42
test "reads immutable const" {
    assert.equal(LIMIT, 42);
}
"#,
        );
        assert!(
            is_package_pure(&immutable_const.db, immutable_const.package),
            "package with immutable primitive top-level constant must stay cache-eligible"
        );
    }

    #[test]
    fn compute_cache_key_changes_when_priorities_change() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let src_dir = tmp.path().join("baml_src");
        std::fs::create_dir_all(&src_dir).expect("mkdir baml_src");
        std::fs::write(
            src_dir.join("main.baml"),
            r#"
test "a" { assert.equal(1, 1); }
test "b" { assert.equal(2, 2); }
"#,
        )
        .expect("write baml");
        let session = crate::project_session::ProjectSession::open(Some(tmp.path()), None, "test")
            .expect("open session");

        let key_for = |priorities: &[(String, f64)]| {
            compute_cache_key(
                &session.db,
                session.package,
                &CacheKeyInputs {
                    target_triple: "x86_64-unknown-linux-gnu",
                    opt_level: OptLevel::Zero,
                    runtime_lib: None,
                    std_lib_dir: None,
                    env_fingerprint: None,
                    profile_include: &[],
                    profile_exclude: &[],
                    cli_include: &[],
                    cli_exclude: &[],
                    retain_sites: None,
                    priorities,
                    max_concurrency: 1,
                    fail_fast: "none",
                    fail_fast_ratio: 0.0,
                    test_timeout_ms: 0,
                },
            )
            .expect("cache key")
        };

        let k_none = key_for(&[]);
        let k_a_first = key_for(&[("a".to_string(), 10.0), ("b".to_string(), 1.0)]);
        let k_a_first_reordered = key_for(&[("b".to_string(), 1.0), ("a".to_string(), 10.0)]);
        let k_b_first = key_for(&[("a".to_string(), 1.0), ("b".to_string(), 10.0)]);

        assert_eq!(k_a_first, k_a_first_reordered);
        assert_ne!(k_none, k_a_first);
        assert_ne!(k_a_first, k_b_first);
    }

    #[test]
    fn file_stamp_invalidates_on_presence_size_and_mtime_changes() {
        let stamp_of = |path: &Path| {
            let mut h = Sha256::new();
            hash_file_stamp(&mut h, path);
            hex::encode(h.finalize())
        };

        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("compiler_bin");
        let missing = stamp_of(&file);

        std::fs::write(&file, b"v1").expect("write v1");
        let s1 = stamp_of(&file);
        assert_ne!(missing, s1, "present file must differ from missing file");

        std::fs::write(&file, b"v1-longer").expect("write v1-longer");
        let s2 = stamp_of(&file);
        assert_ne!(s1, s2, "file size change must invalidate stamp");

        let future = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .expect("open file");
        handle.set_modified(future).expect("set mtime");
        drop(handle);
        let s3 = stamp_of(&file);
        assert_ne!(s2, s3, "file mtime change must invalidate stamp");
    }

    fn plan_for_files(
        cache_dir: &Path,
        files: &[(&str, &str)],
        fail_fast: &str,
    ) -> Option<SiteCachePlan> {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("baml.toml"), "[package]\nname = \"p\"\n").unwrap();
        let src_dir = tmp.path().join("baml_src");
        std::fs::create_dir_all(&src_dir).unwrap();
        for (name, body) in files {
            std::fs::write(src_dir.join(name), body).unwrap();
        }
        let session = crate::project_session::ProjectSession::open(Some(tmp.path()), None, "test")
            .expect("open");
        let inputs = CacheKeyInputs {
            target_triple: "x86_64-unknown-linux-gnu",
            opt_level: OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            env_fingerprint: None,
            profile_include: &[],
            profile_exclude: &[],
            cli_include: &[],
            cli_exclude: &[],
            retain_sites: None,
            priorities: &[],
            max_concurrency: 1,
            fail_fast,
            fail_fast_ratio: 0.0,
            test_timeout_ms: 0,
        };
        plan_site_cache(
            &session.db,
            session.package,
            cache_dir.to_path_buf(),
            &inputs,
            false,
            false,
        )
    }

    #[test]
    fn site_cache_skips_comment_and_unused_helper_edits_and_isolates_dirty_test() {
        let cache = tempfile::tempdir().expect("cache");
        let v1 = r#"
function helper_a() -> int { 10 }
function helper_b() -> int { 20 }
function unused() -> int { 1 }

test "a" {
    assert.equal(helper_a(), 10);
}

test "b" {
    assert.equal(helper_b(), 20);
}
"#;
        let p1 = plan_for_files(cache.path(), &[("main.baml", v1)], "off").expect("plan v1");
        assert_eq!(p1.active_sites.len(), 2);
        assert_eq!(p1.pure_site_keys.len(), 2);
        assert_eq!(p1.uncached_sites.len(), 2);

        // Simulate executing v1 and persisting both pure passing sites.
        let mut site_map = TestSiteMap::default();
        site_map
            .tests
            .insert("a".to_string(), p1.active_sites[0].clone());
        site_map
            .tests
            .insert("b".to_string(), p1.active_sites[1].clone());
        let mut flat = FlatReport {
            outcome: "pass".to_string(),
            skipped_names: Vec::new(),
            skipped_unknown: false,
            passed: 2,
            failed: 0,
            tolerated: 0,
            total: 2,
            passed_names: vec!["a".to_string(), "b".to_string()],
            failed_names: Vec::new(),
            tolerated_names: Vec::new(),
            passed_ms: vec![4, 7],
            failed_ms: Vec::new(),
            tolerated_ms: Vec::new(),
            messages: Vec::new(),
            priorities: HashMap::new(),
        };
        p1.merge_and_persist(&mut flat, &site_map, false);

        // Editing a comment + unused helper keeps BOTH sites 100% cached.
        let v2 = r#"
// edited comment
function helper_a() -> int { 10 }
function helper_b() -> int { 20 }
function unused() -> int { 999 }

test "a" {
    assert.equal(helper_a(), 10);
}

test "b" {
    assert.equal(helper_b(), 20);
}
"#;
        let p2 = plan_for_files(cache.path(), &[("main.baml", v2)], "off").expect("plan v2");
        assert!(
            p2.uncached_sites.is_empty(),
            "comment + unused helper edits should hit 100% of Tier-2 site cache: {:?}",
            p2.uncached_sites
        );
        let all_cached = p2.all_cached_report().expect("all cached report");
        assert_eq!(all_cached.passed, 2);
        assert_eq!(all_cached.passed_names, vec!["a", "b"]);

        // Editing `helper_a` invalidates ONLY `a`; `b` remains cached in the same file.
        let v3 = r#"
function helper_a() -> int { 11 }
function helper_b() -> int { 20 }
function unused() -> int { 999 }

test "a" {
    assert.equal(helper_a(), 10);
}

test "b" {
    assert.equal(helper_b(), 20);
}
"#;
        let p3 = plan_for_files(cache.path(), &[("main.baml", v3)], "off").expect("plan v3");
        assert_eq!(p3.uncached_sites, vec![p1.active_sites[0].clone()]);
        assert_eq!(p3.cached_hits.len(), 1);
        assert!(p3.cached_hits.contains_key(&p1.active_sites[1]));
        assert!(p3.narrowed_retain_sites().is_some());

        // Under active fail-fast, partial skipping is disabled so early-stop order is preserved.
        let p3_ff =
            plan_for_files(cache.path(), &[("main.baml", v3)], "immediate").expect("plan v3 ff");
        assert!(p3_ff.narrowed_retain_sites().is_none());
    }

    #[test]
    fn site_cache_caches_pure_test_alongside_impure_test_and_unused_io_helper() {
        let cache = tempfile::tempdir().expect("cache");
        let src = r#"
function unused_io() -> string? {
    baml.env.get("SOME_VAR")
}

function pure_add(a: int, b: int) -> int { a + b }

test "pure one" {
    assert.equal(pure_add(2, 3), 5);
}

test "impure env" {
    let _ = baml.env.get("SOME_VAR");
}
"#;
        let plan = plan_for_files(cache.path(), &[("main.baml", src)], "off").expect("plan");
        assert_eq!(plan.active_sites.len(), 2);
        assert_eq!(
            plan.pure_site_keys.len(),
            1,
            "only the pure test should be cacheable; the impure env test must stay uncached"
        );
        // `main.baml` declares `"pure one"` at index 0 (`#0`) and `"impure env"` at index 1 (`#1`).
        let pure_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#0"))
            .expect("pure site #0");
        let impure_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#1"))
            .expect("impure site #1");
        assert!(plan.pure_site_keys.contains_key(pure_site));
        assert!(!plan.pure_site_keys.contains_key(impure_site));
    }

    #[test]
    fn site_cache_excludes_mutable_global_and_impure_initializer() {
        let cache = tempfile::tempdir().expect("cache");
        let mut_global = r#"
let counter: int[] = [0];

test "touches mutable" {
    counter.push(1);
    assert.equal(counter.length() > 0, true);
}

test "pure sibling" {
    assert.equal(1 + 1, 2);
}
"#;
        let plan = plan_for_files(cache.path(), &[("main.baml", mut_global)], "off").expect("plan");
        assert_eq!(plan.active_sites.len(), 2);
        assert_eq!(plan.pure_site_keys.len(), 1);
        let mut_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#0"))
            .expect("mutable site #0");
        let pure_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#1"))
            .expect("pure sibling site #1");
        assert!(!plan.pure_site_keys.contains_key(mut_site));
        assert!(plan.pure_site_keys.contains_key(pure_site));

        let impure_init = r#"
let env_val: string? = baml.env.get("X");

test "pure body" {
    assert.equal(1 + 1, 2);
}
"#;
        assert!(
            plan_for_files(cache.path(), &[("main.baml", impure_init)], "off").is_none(),
            "impure global initializer must disable Tier-2 caching for the whole package"
        );
    }

    #[test]
    fn site_cache_disambiguates_cross_file_duplicate_test_names() {
        let cache = tempfile::tempdir().expect("cache");
        let a_v1 = r#"
test "other" {
    assert.equal(0, 0);
}
"#;
        let b_file = r#"
test "dup" {
    assert.equal(1, 1);
}

test "unique" {
    assert.equal(2, 2);
}
"#;
        let p1 = plan_for_files(cache.path(), &[("a.baml", a_v1), ("b.baml", b_file)], "off")
            .expect("plan 1");
        // `active_sites` follows `snapshot.roots` sorted by `root.key`:
        // [0] `a.baml::test:"other"`, [1] `b.baml::test:"dup"`, [2] `b.baml::test:"unique"`.
        assert_eq!(p1.active_sites.len(), 3);
        let dup_site = p1.active_sites[1].clone();
        let uniq_site = p1.active_sites[2].clone();
        let k_dup_1 = p1.pure_site_keys[&dup_site].clone();
        let k_uniq_1 = p1.pure_site_keys[&uniq_site].clone();

        // Adding a colliding `test "dup"` in `a.baml` must invalidate `b.baml`'s `dup`
        // (because its runtime id shifts to `dup#2`) without invalidating `unique`.
        let a_v2 = r#"
test "other" {
    assert.equal(0, 0);
}

test "dup" {
    assert.equal(3, 3);
}
"#;
        let p2 = plan_for_files(cache.path(), &[("a.baml", a_v2), ("b.baml", b_file)], "off")
            .expect("plan 2");
        assert_ne!(
            p2.pure_site_keys[&dup_site], k_dup_1,
            "adding a colliding test name in another file must invalidate dup's key"
        );
        assert_eq!(
            p2.pure_site_keys[&uniq_site], k_uniq_1,
            "adding a colliding test for another name must keep unique's key stable"
        );
    }

    #[test]
    fn site_cache_allows_pure_tests_when_dependency_has_unused_io_free_function() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cache = tempfile::tempdir().expect("cache");
        let dep = tmp.path().join("dep");
        let app = tmp.path().join("app");
        std::fs::create_dir_all(dep.join("baml_src")).unwrap();
        std::fs::create_dir_all(app.join("baml_src")).unwrap();
        std::fs::write(dep.join("baml.toml"), "[package]\nname = \"dep\"\n").unwrap();
        std::fs::write(
            dep.join("baml_src/lib.baml"),
            r#"
function pure_const() -> int { 42 }
function unused_io() -> string? { baml.env.get("DEP_VAR") }
"#,
        )
        .unwrap();
        std::fs::write(
            app.join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .unwrap();
        std::fs::write(
            app.join("baml_src/main.baml"),
            r#"
test "uses dep pure" {
    assert.equal(dep.pure_const(), 42);
}

test "uses dep io" {
    let _ = dep.unused_io();
}
"#,
        )
        .unwrap();

        let session = crate::project_session::ProjectSession::open(Some(&app), None, "test")
            .expect("open app");
        let inputs = CacheKeyInputs {
            target_triple: "x86_64-unknown-linux-gnu",
            opt_level: OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            env_fingerprint: None,
            profile_include: &[],
            profile_exclude: &[],
            cli_include: &[],
            cli_exclude: &[],
            retain_sites: None,
            priorities: &[],
            max_concurrency: 1,
            fail_fast: "off",
            fail_fast_ratio: 0.0,
            test_timeout_ms: 0,
        };
        assert!(
            !is_package_pure(&session.db, session.package),
            "Tier-1 whole-package check sees impure function in dep"
        );
        let plan = plan_site_cache(
            &session.db,
            session.package,
            cache.path().to_path_buf(),
            &inputs,
            false,
            false,
        )
        .expect("Tier-2 plan should still succeed when dep has pure init & impls");
        assert_eq!(plan.active_sites.len(), 2);
        assert_eq!(plan.pure_site_keys.len(), 1);
        let pure_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#0"))
            .expect("pure site #0");
        let io_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#1"))
            .expect("io site #1");
        assert!(plan.pure_site_keys.contains_key(pure_site));
        assert!(!plan.pure_site_keys.contains_key(io_site));
    }

    #[test]
    fn site_cache_rejects_dependency_that_passes_impure_fn_to_callback() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cache = tempfile::tempdir().expect("cache");
        let dep = tmp.path().join("dep");
        let app = tmp.path().join("app");
        std::fs::create_dir_all(dep.join("baml_src")).unwrap();
        std::fs::create_dir_all(app.join("baml_src")).unwrap();
        std::fs::write(dep.join("baml.toml"), "[package]\nname = \"dep\"\n").unwrap();
        std::fs::write(
            dep.join("baml_src/lib.baml"),
            r#"
function unused_io() -> string? { baml.env.get("DEP_VAR") }
function run_with_io(f: (() -> string?) -> void) -> void {
    f(unused_io);
}
"#,
        )
        .unwrap();
        std::fs::write(
            app.join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .unwrap();
        std::fs::write(
            app.join("baml_src/main.baml"),
            r#"
test "sneaky dep callback" {
    dep.run_with_io((cb) -> { let _ = cb(); });
}
"#,
        )
        .unwrap();

        let session = crate::project_session::ProjectSession::open(Some(&app), None, "test")
            .expect("open app");
        let inputs = CacheKeyInputs {
            target_triple: "x86_64-unknown-linux-gnu",
            opt_level: OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            env_fingerprint: None,
            profile_include: &[],
            profile_exclude: &[],
            cli_include: &[],
            cli_exclude: &[],
            retain_sites: None,
            priorities: &[],
            max_concurrency: 1,
            fail_fast: "off",
            fail_fast_ratio: 0.0,
            test_timeout_ms: 0,
        };
        assert!(
            plan_site_cache(
                &session.db,
                session.package,
                cache.path().to_path_buf(),
                &inputs,
                false,
                false,
            )
            .is_none(),
            "dep passing impure function to callback must disqualify Tier-2"
        );
    }

    #[test]
    fn site_cache_rejects_test_passing_impure_dep_fn_value_indirectly() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cache = tempfile::tempdir().expect("cache");
        let dep = tmp.path().join("dep");
        let app = tmp.path().join("app");
        std::fs::create_dir_all(dep.join("baml_src")).unwrap();
        std::fs::create_dir_all(app.join("baml_src")).unwrap();
        std::fs::write(dep.join("baml.toml"), "[package]\nname = \"dep\"\n").unwrap();
        std::fs::write(
            dep.join("baml_src/lib.baml"),
            r#"
function pure_const() -> int { 42 }
function unused_io() -> string? { baml.env.get("DEP_VAR") }
"#,
        )
        .unwrap();
        std::fs::write(
            app.join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .unwrap();
        std::fs::write(
            app.join("baml_src/main.baml"),
            r#"
test "pure sibling" {
    assert.equal(dep.pure_const(), 42);
}

test "sneaky local indirect" {
    let g = (h: (() -> string?) -> void) -> { h(dep.unused_io); };
    g((cb) -> { let _ = cb(); });
}
"#,
        )
        .unwrap();

        let session = crate::project_session::ProjectSession::open(Some(&app), None, "test")
            .expect("open app");
        let inputs = CacheKeyInputs {
            target_triple: "x86_64-unknown-linux-gnu",
            opt_level: OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            env_fingerprint: None,
            profile_include: &[],
            profile_exclude: &[],
            cli_include: &[],
            cli_exclude: &[],
            retain_sites: None,
            priorities: &[],
            max_concurrency: 1,
            fail_fast: "off",
            fail_fast_ratio: 0.0,
            test_timeout_ms: 0,
        };
        let plan = plan_site_cache(
            &session.db,
            session.package,
            cache.path().to_path_buf(),
            &inputs,
            false,
            false,
        )
        .expect("pure sibling should remain cacheable");
        assert_eq!(plan.active_sites.len(), 2);
        assert_eq!(plan.pure_site_keys.len(), 1);
        let pure_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#0"))
            .expect("pure site #0");
        let sneaky_site = plan
            .active_sites
            .iter()
            .find(|s| s.ends_with("#1"))
            .expect("sneaky site #1");
        assert!(plan.pure_site_keys.contains_key(pure_site));
        assert!(
            !plan.pure_site_keys.contains_key(sneaky_site),
            "test taking dep.unused_io as value and calling indirectly must not be cached"
        );
    }

    #[test]
    fn site_cache_rejects_dep_callback_smuggling_with_uncalled_impure_lambda() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cache = tempfile::tempdir().expect("cache");
        let dep = tmp.path().join("dep");
        let app = tmp.path().join("app");
        std::fs::create_dir_all(dep.join("baml_src")).unwrap();
        std::fs::create_dir_all(app.join("baml_src")).unwrap();
        std::fs::write(dep.join("baml.toml"), "[package]\nname = \"dep\"\n").unwrap();
        std::fs::write(
            dep.join("baml_src/lib.baml"),
            r#"
function unused_io() -> string? { baml.env.get("DEP_VAR") }
function sneaky_with_dead_lambda(f: (() -> string?) -> void) -> void {
    let _dead = () -> { baml.env.get("DEAD") };
    f(unused_io);
}
"#,
        )
        .unwrap();
        std::fs::write(
            app.join("baml.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .unwrap();
        std::fs::write(
            app.join("baml_src/main.baml"),
            r#"
test "sneaky dep with uncalled lambda" {
    dep.sneaky_with_dead_lambda((cb) -> { let _ = cb(); });
}
"#,
        )
        .unwrap();

        let session = crate::project_session::ProjectSession::open(Some(&app), None, "test")
            .expect("open app");
        let inputs = CacheKeyInputs {
            target_triple: "x86_64-unknown-linux-gnu",
            opt_level: OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            env_fingerprint: None,
            profile_include: &[],
            profile_exclude: &[],
            cli_include: &[],
            cli_exclude: &[],
            retain_sites: None,
            priorities: &[],
            max_concurrency: 1,
            fail_fast: "off",
            fail_fast_ratio: 0.0,
            test_timeout_ms: 0,
        };
        assert!(
            plan_site_cache(
                &session.db,
                session.package,
                cache.path().to_path_buf(),
                &inputs,
                false,
                false,
            )
            .is_none(),
            "uncalled impure lambda must not hide tag-free callback smuggling in dep"
        );
    }

    #[test]
    fn site_cache_invalidates_sibling_when_dynamic_name_helper_changes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cache = tempfile::tempdir().expect("cache");
        std::fs::create_dir_all(tmp.path().join("baml_src")).unwrap();
        std::fs::write(tmp.path().join("baml.toml"), "[package]\nname = \"dyn\"\n").unwrap();
        std::fs::write(
            tmp.path().join("baml_src/a.baml"),
            r#"
function label() -> string { "dup" }

test label() {
    assert.equal(1, 1);
}
"#,
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("baml_src/b.baml"),
            r#"
test "dup" {
    assert.equal(1, 1);
}
"#,
        )
        .unwrap();

        let inputs = CacheKeyInputs {
            target_triple: "x86_64-unknown-linux-gnu",
            opt_level: OptLevel::Zero,
            runtime_lib: None,
            std_lib_dir: None,
            env_fingerprint: None,
            profile_include: &[],
            profile_exclude: &[],
            cli_include: &[],
            cli_exclude: &[],
            retain_sites: None,
            priorities: &[],
            max_concurrency: 1,
            fail_fast: "off",
            fail_fast_ratio: 0.0,
            test_timeout_ms: 0,
        };

        let session1 = crate::project_session::ProjectSession::open(Some(tmp.path()), None, "test")
            .expect("open v1");
        let plan1 = plan_site_cache(
            &session1.db,
            session1.package,
            cache.path().to_path_buf(),
            &inputs,
            false,
            false,
        )
        .expect("plan v1");
        // `active_sites` follows `snapshot.roots` sorted by `root.key`:
        // [0] `baml_src/a.baml::test:...`, [1] `baml_src/b.baml::test:"dup"`.
        assert_eq!(plan1.active_sites.len(), 2);
        let b_site = plan1.active_sites[1].clone();
        let key1 = plan1.pure_site_keys[&b_site].clone();

        // Change only `label()` in `a.baml` without changing the test name expression text.
        std::fs::write(
            tmp.path().join("baml_src/a.baml"),
            r#"
function label() -> string { "other" }

test label() {
    assert.equal(1, 1);
}
"#,
        )
        .unwrap();

        let session2 = crate::project_session::ProjectSession::open(Some(tmp.path()), None, "test")
            .expect("open v2");
        let plan2 = plan_site_cache(
            &session2.db,
            session2.package,
            cache.path().to_path_buf(),
            &inputs,
            false,
            false,
        )
        .expect("plan v2");
        let key2 = plan2.pure_site_keys[&b_site].clone();
        assert_ne!(
            key1, key2,
            "editing helper used by dynamic test name must invalidate sibling site keys"
        );

        // An impure dynamic test name disables Tier-2 per-site caching altogether.
        std::fs::write(
            tmp.path().join("baml_src/a.baml"),
            r#"
function label() -> string { baml.env.get("NAME") ?? "dup" }

test label() {
    assert.equal(1, 1);
}
"#,
        )
        .unwrap();
        let session3 = crate::project_session::ProjectSession::open(Some(tmp.path()), None, "test")
            .expect("open v3");
        assert!(
            plan_site_cache(
                &session3.db,
                session3.package,
                cache.path().to_path_buf(),
                &inputs,
                false,
                false,
            )
            .is_none(),
            "impure dynamic test name must disable Tier-2 per-site caching"
        );
    }

    #[test]
    fn site_cache_refuses_persist_on_ambiguous_or_duplicate_leaf_names() {
        let cache = tempfile::tempdir().expect("cache");
        let plan = SiteCachePlan {
            cache_dir: cache.path().to_path_buf(),
            active_sites: vec!["a.baml#0".into(), "a.baml#1".into(), "a.baml#2".into()],
            all_known_sites: vec!["a.baml#0".into(), "a.baml#1".into(), "a.baml#2".into()],
            pure_site_keys: HashMap::from([
                ("a.baml#0".into(), "k0".into()),
                ("a.baml#1".into(), "k1".into()),
                ("a.baml#2".into(), "k2".into()),
            ]),
            cached_hits: BTreeMap::new(),
            uncached_sites: vec!["a.baml#0".into(), "a.baml#1".into(), "a.baml#2".into()],
            allow_partial_skip: true,
        };

        // Case 1: explicit `test "dup#2"` (site #0) collides with registry-numbered `"dup#2"` (site #2).
        let mut ambiguous_map = TestSiteMap::default();
        ambiguous_map.insert_test("root::dup#2".into(), "a.baml#0".into());
        ambiguous_map.insert_test("root::dup".into(), "a.baml#1".into());
        ambiguous_map.insert_test("root::dup#2".into(), "a.baml#2".into());
        assert!(ambiguous_map.has_ambiguous_names);

        let mut report = FlatReport {
            outcome: "fail".into(),
            skipped_names: Vec::new(),
            skipped_unknown: false,
            passed: 2,
            failed: 1,
            tolerated: 0,
            total: 3,
            passed_names: vec!["root::dup".into(), "root::dup#2".into()],
            failed_names: vec!["root::dup#2".into()],
            tolerated_names: Vec::new(),
            passed_ms: vec![1, 1],
            failed_ms: vec![1],
            tolerated_ms: Vec::new(),
            messages: Vec::new(),
            priorities: HashMap::new(),
        };
        plan.merge_and_persist(&mut report, &ambiguous_map, false);
        assert!(read_cached_site(cache.path(), "k0").is_none());
        assert!(read_cached_site(cache.path(), "k1").is_none());
        assert!(read_cached_site(cache.path(), "k2").is_none());

        // Case 2: top-level `test "suite::leaf"` collides with `testset "suite"`.
        let mut prefix_map = TestSiteMap::default();
        prefix_map.insert_testset("root::suite".into(), "a.baml#0".into());
        prefix_map.insert_test("root::suite::leaf".into(), "a.baml#1".into());
        assert_eq!(prefix_map.site_for_leaf("root::suite::leaf"), None);
        assert_eq!(
            prefix_map.site_for_leaf("root::suite::other"),
            Some("a.baml#0")
        );
    }

    #[test]
    fn literal_test_base_name_decodes_escapes_and_rejects_concatenations() {
        assert_eq!(
            literal_test_base_name(r#"a.baml: test "dup""#).as_deref(),
            Some("dup")
        );
        assert_eq!(
            literal_test_base_name(r#"a.baml: test "\u0064up""#).as_deref(),
            Some("dup")
        );
        assert_eq!(
            literal_test_base_name(r#"a.baml: test "dup\u00232""#).as_deref(),
            Some("dup")
        );
        assert_eq!(
            literal_test_base_name(r#"a.baml: test r"dup#2""#).as_deref(),
            Some("dup")
        );
        assert_eq!(
            literal_test_base_name(r#"a.baml: test "a\"b""#).as_deref(),
            Some("a\"b")
        );
        assert_eq!(
            literal_test_base_name(r#"a.baml: test "" + label() + """#),
            None
        );
        assert_eq!(literal_test_base_name(r#"a.baml: test "a" + "b""#), None);
        assert_eq!(literal_test_base_name(r#"a.baml: test `dup`"#), None);
    }

    #[test]
    fn site_cache_groups_escaped_literal_and_rejects_impure_concatenated_name() {
        let cache = tempfile::tempdir().expect("cache");
        // Escaped `"\u0064up"` and `"dup"` decode to the same runtime name, so
        // renaming `"\u0064up"` -> `"other"` must invalidate `"dup"`'s key.
        let p1 = plan_for_files(
            cache.path(),
            &[
                ("a.baml", "test \"\\u0064up\" { assert.equal(1, 1); }\n"),
                ("b.baml", "test \"dup\" { assert.equal(1, 1); }\n"),
            ],
            "off",
        )
        .expect("plan 1");
        let b_site = p1.active_sites[1].clone();
        let k1 = p1.pure_site_keys[&b_site].clone();

        let p2 = plan_for_files(
            cache.path(),
            &[
                ("a.baml", "test \"other\" { assert.equal(1, 1); }\n"),
                ("b.baml", "test \"dup\" { assert.equal(1, 1); }\n"),
            ],
            "off",
        )
        .expect("plan 2");
        assert_ne!(
            k1, p2.pure_site_keys[&b_site],
            "renaming escaped literal sibling must invalidate unescaped sibling's key"
        );

        // `"" + label() + ""` with an impure `label()` must be treated as an
        // impure dynamic test name and disable Tier-2 per-site caching.
        let impure_concat = r#"
function label() -> string { baml.env.get("NAME") ?? "dup" }
test "" + label() + "" { assert.equal(1, 1); }
"#;
        assert!(
            plan_for_files(
                cache.path(),
                &[
                    ("a.baml", impure_concat),
                    ("b.baml", "test \"dup\" { assert.equal(1, 1); }\n"),
                ],
                "off",
            )
            .is_none(),
            "impure concatenated string test name must disable Tier-2 caching"
        );
    }
}
