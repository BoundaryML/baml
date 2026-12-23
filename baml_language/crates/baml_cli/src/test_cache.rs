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
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use baml_bcu::mir::OptLevel;
use baml_db::{
    ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::package::{
        edge_table, is_served_from_interface, program_order, world_roots,
    },
    baml_compiler2_hir_ty::effects::{mounted_package_is_pure, source_package_is_pure},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::test_command::FlatReport;

const CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct CachedEntry {
    schema_version: u32,
    report: FlatReport,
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

pub(crate) type RetainSitesInput<'a> = (
    &'a [String],
    &'a BTreeMap<String, Vec<String>>,
    Option<&'a [String]>,
);

/// Inputs that uniquely determine the result of a pure native test run.
pub(crate) struct CacheKeyInputs<'a> {
    pub(crate) target_triple: &'a str,
    pub(crate) opt_level: OptLevel,
    pub(crate) runtime_lib: Option<&'a Path>,
    pub(crate) std_lib_dir: Option<&'a Path>,
    pub(crate) profile_include: &'a [String],
    pub(crate) profile_exclude: &'a [String],
    pub(crate) cli_include: &'a [String],
    pub(crate) cli_exclude: &'a [String],
    pub(crate) retain_sites: Option<RetainSitesInput<'a>>,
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

/// Fingerprint the contents of all static archive files (`*.a` / `*.lib`) in
/// `dir` in sorted filename order so changes to any linked stdlib archive
/// invalidate the cache even when size and mtime are unchanged. Returns `false`
/// if an existing archive cannot be read.
fn hash_archive_dir(h: &mut Sha256, dir: &Path) -> bool {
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
            (is_archive && path.is_file()).then_some((name, path))
        })
        .collect();
    archives.sort_by(|a, b| a.0.cmp(&b.0));
    h.update([1u8]);
    h.update((archives.len() as u64).to_le_bytes());
    for (name, path) in archives {
        hash_str(h, &name);
        if !hash_file_contents(h, &path) {
            return false;
        }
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
    hash_str(&mut h, inputs.target_triple);
    h.update([opt_level_tag(inputs.opt_level)]);
    let resolved_runtime_lib =
        crate::native_link::resolve_runtime_lib(inputs.runtime_lib, inputs.target_triple).ok();
    match &resolved_runtime_lib {
        Some(path) => {
            h.update([1u8]);
            if !hash_file_contents(&mut h, path) {
                return None;
            }
        }
        None => {
            h.update([0u8]);
            if let Some(raw) = inputs.runtime_lib.map(Path::to_path_buf).or_else(|| {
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
        inputs.std_lib_dir,
        resolved_runtime_lib.as_deref().and_then(Path::parent),
        inputs.target_triple,
    );
    h.update((std_lib_dirs.len() as u64).to_le_bytes());
    for dir in &std_lib_dirs {
        if !hash_archive_dir(&mut h, dir) {
            return None;
        }
    }

    // 3. All reachable non-stdlib packages in deterministic `program_order`,
    //    including each package's dependency edge graph so rewiring a named
    //    edge between identically-ordered packages invalidates the cache.
    let roots = program_order(db, package, world_roots(db, package));
    let root_indices: std::collections::HashMap<SourceRoot, u64> = roots
        .iter()
        .enumerate()
        .map(|(i, &r)| (r, i as u64))
        .collect();
    for &root in &roots {
        if root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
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
            hash_str(&mut h, &edge_name);
            h.update(target_idx.to_le_bytes());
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
                hash_str(&mut h, file.path(db).as_str());
                hash_str(&mut h, file.text(db));
            }
        }
    }

    // 4. Test selection and runner options.
    hash_str_slice(&mut h, inputs.profile_include);
    hash_str_slice(&mut h, inputs.profile_exclude);
    hash_str_slice(&mut h, inputs.cli_include);
    hash_str_slice(&mut h, inputs.cli_exclude);
    match inputs.retain_sites {
        Some((sites, nested_only, known)) => {
            h.update([1u8]);
            hash_str_slice(&mut h, sites);
            h.update((nested_only.len() as u64).to_le_bytes());
            for (parent_site, kept_children) in nested_only {
                hash_str(&mut h, parent_site);
                hash_str_slice(&mut h, kept_children);
            }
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
}
