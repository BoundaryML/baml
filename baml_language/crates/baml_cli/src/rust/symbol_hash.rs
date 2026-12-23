//! Tier 2 incremental Rust impact analysis: compiled symbol-closure hashing.
//!
//! When a package's Rust inputs change (Tier 1), this module inspects the
//! compiled staticlib (`libprogram_<id>.a`) and computes a deterministic,
//! relocation-normalized SHA-256 hash of the transitive machine-code/rodata/data
//! closure reachable from each generated `extern "C"` connector symbol.
//!
//! Soundness invariants:
//! 1. **Global constructors**: `.init_array*`, `.ctors*`, `.preinit_array*`,
//!    `__mod_init_func`, and `.CRT$XC*` / `.CRT$XI*` are hashed into
//!    `init_hash`. Any non-empty constructor mismatch falls back to
//!    [`PackageRustImpact::DirtyAll`].
//! 2. **Shared writable statics**: Any transitively reached symbol or section
//!    with writable section kind (`Data`, `UninitializedData`, `Tls`,
//!    `UninitializedTls`, `Common`) is recorded in `writable_statics`. If a
//!    connector's closure hash changes, dirtiness propagates to fixpoint across
//!    all connectors sharing any writable static (on either base or head).
//! 3. **Missing symbols or unreadable archives**: Any missing connector symbol,
//!    parse failure, or metadata mismatch conservatively falls back to
//!    [`PackageRustImpact::DirtyAll`].

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use baml_test_impact::PackageRustImpact;
use object::{
    Architecture, BinaryFormat, Object, ObjectSection, ObjectSymbol, RelocationFlags,
    RelocationTarget, SectionIndex, SectionKind, SymbolIndex, read::archive::ArchiveFile,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{RUST_VERSION, RustDirs};
use crate::native_link::ExtraLinkInputs;

/// Schema version for on-disk symbol-hash snapshots. Bump whenever the hashing
/// algorithm changes so stale snapshots are ignored safely.
const SCHEMA_VERSION: u32 = 10;

/// On-disk snapshot persisted at
/// `.baml/rust/target/<triple>/<profile>/symbol-hashes/<commit_sha>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SymbolHashSnapshot {
    pub(crate) schema_version: u32,
    pub(crate) baml_version: String,
    pub(crate) rust_version: String,
    pub(crate) target_triple: String,
    pub(crate) rust_profile: String,
    pub(crate) strict: bool,
    /// SHA-256 fingerprint of effective Cargo/Rust build configuration
    /// (`CARGO_*`/`RUST*` env overrides, workspace `Cargo.toml`, toolchain
    /// files, ancestor `.cargo/config*`, and `$CARGO_HOME/config*`) so Tier 2
    /// never compares baselines built under incompatible Cargo settings.
    pub(crate) cargo_config_fingerprint: String,
    /// Per-package connector hashes, keyed by the package's repo-relative path
    /// (with `/` separators; `""` when the package root is the repository root)
    /// and then by the logical `program_<id>` archive name that built it.
    /// Keeping entries per `program_name` prevents a multi-package unified build
    /// from clobbering a single-package baseline (and vice versa).
    pub(crate) packages: BTreeMap<String, BTreeMap<String, PackageSymbolHashes>>,
}

impl SymbolHashSnapshot {
    /// Whether this snapshot contains at least one baseline entry for `pkg_key`.
    pub(crate) fn has_package(&self, pkg_key: &str) -> bool {
        self.packages.get(pkg_key).is_some_and(|m| !m.is_empty())
    }

    /// Look up the best baseline hashes for `pkg_key`, preferring an exact
    /// `program_name` match (identical `link_fingerprint` and Linux ELF
    /// `.init_array` set) before falling back to another stored program.
    pub(crate) fn package_hashes_for(
        &self,
        pkg_key: &str,
        program_name: &str,
    ) -> Option<&PackageSymbolHashes> {
        let by_prog = self.packages.get(pkg_key)?;
        by_prog
            .get(program_name)
            .or_else(|| by_prog.values().next())
    }

    /// Find the smallest baseline `program_name` covering all `candidate_keys`
    /// and return every `pkg_key` in this snapshot that was built in that
    /// `program_name`, so Tier 2 discovery can reproduce the exact same logical
    /// `program_name` (and `link_fingerprint` / constructor set) as the baseline.
    pub(crate) fn matching_program_siblings(&self, candidate_keys: &[&str]) -> Option<Vec<String>> {
        let first = *candidate_keys.first()?;
        let first_progs = self.packages.get(first)?;
        let mut best: Option<Vec<String>> = None;
        for prog_name in first_progs.keys() {
            if !candidate_keys.iter().all(|k| {
                self.packages
                    .get(*k)
                    .is_some_and(|m| m.contains_key(prog_name))
            }) {
                continue;
            }
            let siblings: Vec<String> = self
                .packages
                .iter()
                .filter(|(_, by_prog)| by_prog.contains_key(prog_name))
                .map(|(pkg_key, _)| pkg_key.clone())
                .collect();
            if best.as_ref().is_none_or(|b| siblings.len() < b.len()) {
                best = Some(siblings);
            }
        }
        best
    }
}

/// Compiled symbol-closure hashes for one BAML package inside an archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PackageSymbolHashes {
    /// Name of the program archive (`program_<id>`) this snapshot was read from.
    pub(crate) program_name: String,
    /// Whether the archive was built with workspace-wide Cargo feature sharing.
    /// When `false`, two different `program_<id>` sets can resolve different
    /// features for a shared dependency, so comparisons require identical
    /// `program_name`s (and multi-package Tier 2 narrowing is skipped).
    pub(crate) shared_features: bool,
    /// SHA-256 fingerprint of all separately linked native inputs (`lib_dirs`,
    /// `framework_dirs`, `native_static_libs`, build-script `linked_libs`,
    /// extra archives, and resolved library files inside `lib_dirs`) so a
    /// `build.rs` change selecting a different external native library never
    /// slips past symbol-closure hashing.
    pub(crate) link_fingerprint: String,
    /// Whether the archive contained any non-empty global constructor sections.
    pub(crate) has_ctors: bool,
    /// SHA-256 hex digest of all global constructor closures in the archive.
    pub(crate) init_hash: String,
    /// Per-connector hashes, keyed by canonical BAML item path within the
    /// package (e.g. `"root.parse_uuid"`, `"root.Counter.inc"`).
    pub(crate) connectors: BTreeMap<String, ConnectorHash>,
}

impl PackageSymbolHashes {
    pub(crate) fn with_build_context(
        mut self,
        shared_features: bool,
        link_fingerprint: String,
    ) -> Self {
        self.shared_features = shared_features;
        self.link_fingerprint = link_fingerprint;
        self
    }
}

/// Compute a deterministic SHA-256 fingerprint of every separately linked
/// native input that accompanies `link.archives[0]` (`extra` archives,
/// `lib_dirs`, `framework_dirs`, `native_static_libs`, build-script
/// `linked_libs`, and any resolved library files inside `lib_dirs`).
pub(crate) fn compute_link_fingerprint(
    link: &ExtraLinkInputs,
    linked_libs: &[String],
    external_freshness: Option<(&Path, std::time::SystemTime)>,
) -> Result<String> {
    let canon_target_dir = external_freshness
        .map(|(dir, _)| dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    let check_external_fresh = |path: &Path| -> Result<()> {
        if let Some((_, started_at)) = external_freshness
            && let Some(target_dir) = canon_target_dir.as_deref()
        {
            let canon = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !canon.starts_with(target_dir) {
                let meta = std::fs::metadata(&canon).with_context(|| {
                    format!("cannot stat external native library {}", canon.display())
                })?;
                if !super::impact::meta_unmodified_since(&meta, started_at) {
                    bail!(
                        "external native library {} was modified during Cargo build",
                        canon.display()
                    );
                }
            }
        }
        Ok(())
    };
    let mut hasher = Sha256::new();
    for extra_archive in link.archives.iter().skip(1) {
        check_external_fresh(extra_archive)?;
        hasher.update(b"extra-archive:");
        hasher.update(extra_archive.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        let bytes = std::fs::read(extra_archive)
            .with_context(|| format!("cannot read extra archive {}", extra_archive.display()))?;
        hasher.update(Sha256::digest(&bytes));
    }
    let mut resolved_dirs = Vec::with_capacity(link.lib_dirs.len());
    for dir in &link.lib_dirs {
        let p = dunce::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        hasher.update(b"lib-dir:");
        hasher.update(p.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        resolved_dirs.push(p);
    }
    let mut resolved_framework_dirs = Vec::with_capacity(link.framework_dirs.len());
    for dir in &link.framework_dirs {
        let p = dunce::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        hasher.update(b"framework-dir:");
        hasher.update(p.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        resolved_framework_dirs.push(p);
    }
    let mut lib_names: Vec<String> = Vec::new();
    let mut framework_names: Vec<String> = Vec::new();
    let mut i = 0;
    while i < link.native_static_libs.len() {
        let flag = &link.native_static_libs[i];
        hasher.update(b"native-lib:");
        hasher.update(flag.as_bytes());
        hasher.update(b"\0");
        if flag == "-framework"
            && let Some(next) = link.native_static_libs.get(i + 1)
        {
            hasher.update(b"native-lib:");
            hasher.update(next.as_bytes());
            hasher.update(b"\0");
            if !next.is_empty() {
                framework_names.push(next.clone());
            }
            i += 2;
            continue;
        }
        if let Some(fw) = extract_native_framework_name(flag) {
            framework_names.push(fw);
        } else if let Some(name) = extract_native_lib_name(flag) {
            lib_names.push(name);
        } else {
            let candidate = Path::new(flag);
            if candidate.is_file() {
                check_external_fresh(candidate)?;
                let bytes = std::fs::read(candidate).with_context(|| {
                    format!("cannot read native library {}", candidate.display())
                })?;
                hasher.update(b"direct-file:");
                hasher.update(Sha256::digest(&bytes));
            }
        }
        i += 1;
    }
    for spec in linked_libs {
        hasher.update(b"bs-lib:");
        hasher.update(spec.as_bytes());
        hasher.update(b"\0");
        if let Some(fw) = extract_build_script_framework_name(spec) {
            framework_names.push(fw);
        } else if let Some(name) = extract_build_script_lib_name(spec) {
            lib_names.push(name);
        }
    }
    // Conservatively hash EVERY matching library candidate (`.a`, `.dylib`,
    // `.so`, `.lib`, `.dll.lib`) across all `link.lib_dirs` so rebuilding either
    // a static archive or a coexisting dynamic library always changes the
    // fingerprint regardless of linker static-vs-dynamic preference.
    let mut seen_names = BTreeSet::new();
    for name in lib_names {
        if !seen_names.insert(name.clone()) {
            continue;
        }
        let candidates = [
            format!("lib{name}.a"),
            format!("lib{name}.dylib"),
            format!("lib{name}.so"),
            format!("{name}.lib"),
            format!("{name}.dll.lib"),
        ];
        for dir in &resolved_dirs {
            for filename in &candidates {
                let path = dir.join(filename);
                if path.is_file() {
                    check_external_fresh(&path)?;
                    let bytes = std::fs::read(&path).with_context(|| {
                        format!("cannot read linked native library {}", path.display())
                    })?;
                    hasher.update(b"resolved-lib:");
                    hasher.update(name.as_bytes());
                    hasher.update(b"=");
                    hasher.update(path.to_string_lossy().as_bytes());
                    hasher.update(b"\0");
                    hasher.update(Sha256::digest(&bytes));
                }
            }
        }
    }
    // Resolve and hash any referenced framework binaries present in
    // `link.framework_dirs` (e.g. `Foo.framework/Foo`). If a matching
    // `.framework` directory exists in a search dir without a readable binary,
    // fail conservatively so the caller retains `DirtyAll`.
    let mut seen_frameworks = BTreeSet::new();
    for fw in framework_names {
        if !seen_frameworks.insert(fw.clone()) {
            continue;
        }
        for dir in &resolved_framework_dirs {
            let bundle = dir.join(format!("{fw}.framework"));
            if !bundle.exists() {
                continue;
            }
            let candidates = [bundle.join(&fw), bundle.join("Versions/Current").join(&fw)];
            let mut hashed_any = false;
            for bin_path in &candidates {
                if bin_path.is_file() {
                    check_external_fresh(bin_path)?;
                    let bytes = std::fs::read(bin_path).with_context(|| {
                        format!("cannot read framework binary {}", bin_path.display())
                    })?;
                    hasher.update(b"resolved-framework:");
                    hasher.update(fw.as_bytes());
                    hasher.update(b"=");
                    hasher.update(bin_path.to_string_lossy().as_bytes());
                    hasher.update(b"\0");
                    hasher.update(Sha256::digest(&bytes));
                    hashed_any = true;
                }
            }
            if !hashed_any {
                bail!(
                    "framework `{fw}` at {} has no readable binary",
                    bundle.display()
                );
            }
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn extract_native_framework_name(flag: &str) -> Option<String> {
    if let Some(rest) = flag.strip_prefix("-framework=") {
        return (!rest.is_empty()).then(|| rest.to_owned());
    }
    if let Some(rest) = flag.strip_prefix("-lframework=") {
        let name = rest.split(':').next().unwrap_or("");
        return (!name.is_empty()).then(|| name.to_owned());
    }
    None
}

fn extract_build_script_framework_name(spec: &str) -> Option<String> {
    let (kind, rest) = spec.split_once('=')?;
    if !kind.starts_with("framework") {
        return None;
    }
    let name = rest.split(':').next().unwrap_or("");
    (!name.is_empty()).then(|| name.to_owned())
}

fn extract_native_lib_name(flag: &str) -> Option<String> {
    if let Some(rest) = flag.strip_prefix("-l") {
        let name = rest
            .rsplit_once('=')
            .map(|(_, n)| n)
            .unwrap_or(rest)
            .split(':')
            .next()
            .unwrap_or("");
        return (!name.is_empty()).then(|| name.to_owned());
    }
    if let Some(stem) = flag.strip_suffix(".lib")
        && !stem.contains(['/', '\\'])
        && !stem.is_empty()
    {
        return Some(stem.to_owned());
    }
    None
}

fn extract_build_script_lib_name(spec: &str) -> Option<String> {
    if let Some((kind, rest)) = spec.split_once('=') {
        if kind.starts_with("framework") {
            return None;
        }
        let name = rest.split(':').next().unwrap_or("");
        return (!name.is_empty()).then(|| name.to_owned());
    }
    let name = spec.split(':').next().unwrap_or("");
    (!name.is_empty()).then(|| name.to_owned())
}

/// Deterministic closure fingerprint for one `extern "C"` BAML Rust connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConnectorHash {
    /// Unprefixed C symbol name emitted by `baml_rust_workspace`.
    pub(crate) symbol: String,
    /// SHA-256 hex digest of the transitive reachable symbol closure.
    pub(crate) closure_hash: String,
    /// Canonical keys of writable static symbols/sections transitively reached
    /// from this connector.
    pub(crate) writable_statics: BTreeSet<String>,
}

/// Path to the cached symbol-hash snapshot for `(home, triple, profile, commit_sha)`.
pub(crate) fn snapshot_path(home: &Path, triple: &str, profile: &str, commit_sha: &str) -> PathBuf {
    RustDirs::of(home)
        .target()
        .join(triple)
        .join(profile)
        .join("symbol-hashes")
        .join(format!("{commit_sha}.json"))
}

/// Load a cached snapshot if it exists and matches the current toolchain, target,
/// profile, strictness, and effective Cargo configuration. Returns `None` on
/// miss or any mismatch.
pub(crate) fn load_snapshot(
    home: &Path,
    triple: &str,
    profile: &str,
    strict: bool,
    cargo_config_fingerprint: &str,
    commit_sha: &str,
) -> Option<SymbolHashSnapshot> {
    let path = snapshot_path(home, triple, profile, commit_sha);
    let text = std::fs::read_to_string(path).ok()?;
    let snap: SymbolHashSnapshot = serde_json::from_str(&text).ok()?;
    if snap.schema_version != SCHEMA_VERSION
        || snap.baml_version != baml_version::CANONICAL_VERSION
        || snap.rust_version != RUST_VERSION
        || snap.target_triple != triple
        || snap.rust_profile != profile
        || snap.strict != strict
        || snap.cargo_config_fingerprint != cargo_config_fingerprint
    {
        return None;
    }
    Some(snap)
}

/// Atomically persist or merge `packages` into the snapshot file for `commit_sha`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn save_snapshot(
    home: &Path,
    triple: &str,
    profile: &str,
    strict: bool,
    cargo_config_fingerprint: &str,
    commit_sha: &str,
    packages: BTreeMap<String, PackageSymbolHashes>,
) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let path = snapshot_path(home, triple, profile, commit_sha);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    // Serialize concurrent snapshot read-modify-write updates for the same
    // commit so two programs saving in parallel never lose each other's entries.
    // Use bounded `try_lock` retries so a stalled writer never blocks linking,
    // and skip the optional cache write rather than writing unlocked.
    let lock_path = path.with_extension("lock");
    let lock_file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("cannot open {}", lock_path.display()))?;
    const MAX_LOCK_ATTEMPTS: usize = 50;
    let mut locked = false;
    for attempt in 0..MAX_LOCK_ATTEMPTS {
        match lock_file.try_lock() {
            Ok(()) => {
                locked = true;
                break;
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if attempt + 1 < MAX_LOCK_ATTEMPTS {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
            Err(std::fs::TryLockError::Error(err))
                if err.kind() == std::io::ErrorKind::Unsupported =>
            {
                // Proceed on lock-less network drives where atomic rename still
                // keeps the file well-formed.
                locked = true;
                break;
            }
            Err(std::fs::TryLockError::Error(err)) => {
                return Err(err).with_context(|| format!("cannot lock {}", lock_path.display()));
            }
        }
    }
    if !locked {
        return Ok(());
    }
    let mut snap = load_snapshot(
        home,
        triple,
        profile,
        strict,
        cargo_config_fingerprint,
        commit_sha,
    )
    .unwrap_or_else(|| SymbolHashSnapshot {
        schema_version: SCHEMA_VERSION,
        baml_version: baml_version::CANONICAL_VERSION.to_owned(),
        rust_version: RUST_VERSION.to_owned(),
        target_triple: triple.to_owned(),
        rust_profile: profile.to_owned(),
        strict,
        cargo_config_fingerprint: cargo_config_fingerprint.to_owned(),
        packages: BTreeMap::new(),
    });
    for (pkg_key, hashes) in packages {
        let prog_name = hashes.program_name.clone();
        snap.packages
            .entry(pkg_key)
            .or_default()
            .insert(prog_name, hashes);
    }
    let json = serde_json::to_string_pretty(&snap)?;
    baml_rust_workspace::write_file_if_changed_atomic(&path, &json)
        .with_context(|| format!("cannot write {}", path.display()))?;
    drop(lock_file);
    Ok(())
}

/// Compare base and head compiled hashes for one package.
///
/// Returns [`PackageRustImpact::Clean`] when nothing changed,
/// [`PackageRustImpact::DirtyItems`] with the exact BAML item paths whose
/// compiled closure (or shared writable statics) changed, or
/// [`PackageRustImpact::DirtyAll`] when global constructors changed.
pub(crate) fn diff_package_hashes(
    base: &PackageSymbolHashes,
    head: &PackageSymbolHashes,
) -> PackageRustImpact {
    // Feature-sharing mode and separately linked native library inputs must
    // match between baseline and head. When workspace-wide feature sharing is
    // disabled, a different `program_<id>` can unify different Cargo features
    // on a shared dependency, so require an exact program match.
    if base.shared_features != head.shared_features
        || (!base.shared_features && base.program_name != head.program_name)
        || base.link_fingerprint != head.link_fingerprint
    {
        return PackageRustImpact::DirtyAll;
    }

    // If either side has global constructors, require exact same archive
    // program and exact same constructor closure hash.
    if (base.has_ctors || head.has_ctors)
        && (base.program_name != head.program_name || base.init_hash != head.init_hash)
    {
        return PackageRustImpact::DirtyAll;
    }

    let mut dirty: BTreeSet<String> = BTreeSet::new();
    for (item, head_conn) in &head.connectors {
        match base.connectors.get(item) {
            Some(base_conn)
                if base_conn.closure_hash == head_conn.closure_hash
                    && base_conn.writable_statics == head_conn.writable_statics => {}
            _ => {
                dirty.insert(item.clone());
            }
        }
    }
    // Deleted connectors can stop writing a shared static that surviving
    // connectors read: mark them dirty during fixpoint propagation too.
    for item in base.connectors.keys() {
        if !head.connectors.contains_key(item) {
            dirty.insert(item.clone());
        }
    }
    if dirty.is_empty() {
        return PackageRustImpact::Clean;
    }

    // Fixpoint propagation across shared writable statics on BOTH base and head
    // (a connector that stopped touching a static or started touching one
    // remains coupled with other connectors touching that static).
    let mut dirty_statics_base: BTreeSet<&str> = BTreeSet::new();
    let mut dirty_statics_head: BTreeSet<&str> = BTreeSet::new();
    loop {
        let before = dirty.len();
        for item in &dirty {
            if let Some(conn) = base.connectors.get(item) {
                for s in &conn.writable_statics {
                    dirty_statics_base.insert(s.as_str());
                }
            }
            if let Some(conn) = head.connectors.get(item) {
                for s in &conn.writable_statics {
                    dirty_statics_head.insert(s.as_str());
                }
            }
        }
        let mut newly_dirty = Vec::new();
        for (item, conn) in &base.connectors {
            if !dirty.contains(item)
                && conn
                    .writable_statics
                    .iter()
                    .any(|s| dirty_statics_base.contains(s.as_str()))
            {
                newly_dirty.push(item.clone());
            }
        }
        for (item, conn) in &head.connectors {
            if !dirty.contains(item)
                && conn
                    .writable_statics
                    .iter()
                    .any(|s| dirty_statics_head.contains(s.as_str()))
            {
                newly_dirty.push(item.clone());
            }
        }
        for item in newly_dirty {
            dirty.insert(item);
        }
        if dirty.len() == before {
            break;
        }
    }

    // Only keep items that exist in head (or all dirty keys; baml_test_impact
    // matches against head nodes).
    PackageRustImpact::DirtyItems(dirty)
}

/// Parse a staticlib archive (`.a` / `.lib`) and compute symbol-closure hashes
/// for the requested `(baml_item_path, c_symbol_name)` connectors.
///
/// Returns `Err` if the archive cannot be parsed or any requested connector
/// symbol is missing from the archive.
#[cfg(test)]
pub(crate) fn hash_staticlib_connectors(
    archive_path: &Path,
    program_name: &str,
    connectors: &[(String, String)],
) -> Result<PackageSymbolHashes> {
    let bytes = std::fs::read(archive_path)
        .with_context(|| format!("cannot read archive {}", archive_path.display()))?;
    hash_archive_bytes(&bytes, program_name, connectors, &BTreeSet::new())
}

/// Collect exact `<crate>-<hash>` prefixes for verified Rust sysroot runtime
/// `.rlib`s in `target_libdir` plus verified BAML SDK `.rlib` stems.
///
/// Returns `None` if `target_libdir` cannot be read, yields no sysroot runtime
/// `.rlib`s, or collides with any non-SDK compiled `.rlib` stem so Tier 2
/// conservatively retains `DirtyAll` rather than excluding a user crate.
pub(crate) fn collect_verified_runtime_prefixes(
    target_libdir: &Path,
    sdk_rlib_stems: &BTreeSet<String>,
    non_sdk_rlib_stems: &BTreeSet<String>,
) -> Option<BTreeSet<String>> {
    let mut prefixes = BTreeSet::new();
    for entry in std::fs::read_dir(target_libdir).ok()? {
        let path = entry.ok()?.path();
        if path.extension().is_some_and(|ext| ext == "rlib")
            && let Some(stem) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix("lib"))
            && let Some((crate_name, hash)) = stem.split_once('-')
            && !hash.is_empty()
            && is_toolchain_runtime_crate_name(crate_name)
        {
            prefixes.insert(stem.to_owned());
        }
    }
    if prefixes.is_empty() {
        return None;
    }
    prefixes.extend(sdk_rlib_stems.iter().cloned());
    if !prefixes.is_disjoint(non_sdk_rlib_stems) {
        return None;
    }
    Some(prefixes)
}

/// Parse staticlib bytes in memory and hash the requested connectors.
///
/// `runtime_member_prefixes` must contain exact `<crate>-<hash>` stems from
/// verified sysroot/SDK `.rlib` provenance so user crates with colliding names
/// (e.g. `[lib] name = "unwind"`) are never excluded.
pub(crate) fn hash_archive_bytes(
    bytes: &[u8],
    program_name: &str,
    connectors: &[(String, String)],
    runtime_member_prefixes: &BTreeSet<String>,
) -> Result<PackageSymbolHashes> {
    let archive = ArchiveFile::parse(bytes).context("cannot parse staticlib archive")?;
    let mut members: Vec<ParsedMember<'_>> = Vec::new();
    for member_res in archive.members() {
        let member = member_res.context("invalid archive member")?;
        let data = member
            .data(bytes)
            .context("cannot slice archive member data")?;
        let Ok(file) = object::File::parse(data) else {
            // Skip archive symbol tables (`__.SYMDEF`, `/`, `//`, metadata).
            continue;
        };
        let name = String::from_utf8_lossy(member.name()).into_owned();
        members.push(ParsedMember::new(name, file));
    }
    if members.is_empty() {
        bail!("archive contains no object files");
    }

    let index = ArchiveIndex::build(&members, runtime_member_prefixes);
    let (has_ctors, init_hash) = index.hash_constructors()?;

    let mut hashed = BTreeMap::new();
    for (item_path, c_symbol) in connectors {
        let Some(&(member_idx, sym_idx)) = index.globals.get(c_symbol.as_str()) else {
            bail!("connector symbol `{c_symbol}` for `{item_path}` not found in archive");
        };
        let (closure_hash, writable_statics) =
            index.hash_root(GraphNode::Symbol(member_idx, sym_idx))?;
        hashed.insert(
            item_path.clone(),
            ConnectorHash {
                symbol: c_symbol.clone(),
                closure_hash,
                writable_statics,
            },
        );
    }

    Ok(PackageSymbolHashes {
        program_name: program_name.to_owned(),
        shared_features: true,
        link_fingerprint: String::new(),
        has_ctors,
        init_hash,
        connectors: hashed,
    })
}

// ── Archive graph & closure hashing ──────────────────────────────────────────

struct ParsedMember<'data> {
    name: String,
    file: object::File<'data>,
    format: BinaryFormat,
    arch: Architecture,
    /// For each section index: sorted list of `(section_relative_offset, SymbolIndex)`
    /// for all defined symbols in that section, used to derive symbol byte
    /// spans on Mach-O / COFF where `sym.size() == 0` and to resolve
    /// section-relative relocations.
    section_symbols: HashMap<SectionIndex, Vec<(u64, SymbolIndex)>>,
}

impl<'data> ParsedMember<'data> {
    fn new(name: String, file: object::File<'data>) -> Self {
        let format = file.format();
        let arch = file.architecture();
        let mut section_symbols: HashMap<SectionIndex, Vec<(u64, SymbolIndex)>> = HashMap::new();
        for sym in file.symbols() {
            if let Some(sec_idx) = sym.section_index()
                && let Ok(section) = file.section_by_index(sec_idx)
                && sym.kind() != object::SymbolKind::Section
                && sym.kind() != object::SymbolKind::File
            {
                let rel_off = sym.address().saturating_sub(section.address());
                section_symbols
                    .entry(sec_idx)
                    .or_default()
                    .push((rel_off, sym.index()));
            }
        }
        for syms in section_symbols.values_mut() {
            syms.sort_by_key(|&(off, idx)| (off, idx.0));
        }
        Self {
            name,
            file,
            format,
            arch,
            section_symbols,
        }
    }

    /// Byte range `[start, end)` within `section` owned by `sym_idx`.
    fn symbol_span(&self, sec_idx: SectionIndex, sym_idx: SymbolIndex) -> Option<(u64, u64)> {
        let sym = self.file.symbol_by_index(sym_idx).ok()?;
        let section = self.file.section_by_index(sec_idx).ok()?;
        let sec_size = section.size();
        let start = sym.address().saturating_sub(section.address());
        if start > sec_size {
            return None;
        }
        let explicit_size = sym.size();
        if explicit_size > 0 {
            let end = start.saturating_add(explicit_size).min(sec_size);
            return Some((start, end));
        }
        // Mach-O and COFF often report size 0; extend to the next strictly
        // greater symbol offset in the same section (or end of section).
        let end = self
            .section_symbols
            .get(&sec_idx)
            .and_then(|syms| {
                syms.iter()
                    .find(|&&(off, _)| off > start)
                    .map(|&(off, _)| off)
            })
            .unwrap_or(sec_size)
            .min(sec_size);
        Some((start, end))
    }

    /// Resolve a section-relative offset to the enclosing defined symbol, if any.
    fn symbol_at_offset(&self, sec_idx: SectionIndex, offset: u64) -> Option<SymbolIndex> {
        let syms = self.section_symbols.get(&sec_idx)?;
        let pos = syms.partition_point(|&(off, _)| off <= offset);
        let idx = pos.checked_sub(1)?;
        let (_, sym_idx) = syms[idx];
        let (start, end) = self.symbol_span(sec_idx, sym_idx)?;
        (offset >= start && (offset < end || (start == end && offset == start))).then_some(sym_idx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GraphNode {
    Symbol(usize, SymbolIndex),
    Section(usize, SectionIndex),
}

struct ArchiveIndex<'a, 'data> {
    members: &'a [ParsedMember<'data>],
    /// Global defined symbols, keyed by normalized C symbol name (leading `_`
    /// stripped on Mach-O). Strong definitions win over weak definitions.
    globals: HashMap<String, (usize, SymbolIndex)>,
}

impl<'a, 'data> ArchiveIndex<'a, 'data> {
    fn build(
        members: &'a [ParsedMember<'data>],
        runtime_member_prefixes: &BTreeSet<String>,
    ) -> Self {
        let mut globals: HashMap<String, (usize, SymbolIndex, bool)> = HashMap::new();
        for (m_idx, member) in members.iter().enumerate() {
            // Verified Rust sysroot crates (`std`, `core`, `alloc`, `unwind`, ...)
            // and BAML's own `baml_native_rt` runtime crate are pinned by
            // `(baml_version, rust_version)` and identified by exact
            // `<crate>-<hash>` `.rlib` provenance so user crates with colliding
            // names (such as `[lib] name = "unwind"`) remain included in symbol
            // hashing. Treating verified runtime members as opaque external
            // symbols avoids traversing libstd internals and prevents
            // `std::panicking::PANIC_COUNT` from falsely coupling unrelated user
            // functions via `writable_statics`.
            if is_verified_runtime_member(&member.name, runtime_member_prefixes) {
                continue;
            }
            for sym in member.file.symbols() {
                if !sym.is_definition() || sym.is_local() || sym.section_index().is_none() {
                    continue;
                }
                let Ok(raw_name) = sym.name() else {
                    continue;
                };
                if raw_name.is_empty() {
                    continue;
                }
                let norm = normalize_symbol_name(member.format, raw_name);
                let is_weak = sym.is_weak();
                match globals.get_mut(&norm) {
                    Some(existing) => {
                        // Prefer strong over weak; break ties deterministically
                        // by archive member name.
                        let replace = (existing.2 && !is_weak)
                            || (existing.2 == is_weak && member.name < members[existing.0].name);
                        if replace {
                            *existing = (m_idx, sym.index(), is_weak);
                        }
                    }
                    None => {
                        globals.insert(norm, (m_idx, sym.index(), is_weak));
                    }
                }
            }
        }
        Self {
            members,
            globals: globals
                .into_iter()
                .map(|(k, (m, s, _))| (k, (m, s)))
                .collect(),
        }
    }

    fn hash_constructors(&self) -> Result<(bool, String)> {
        let mut ctors: Vec<(String, String, BTreeSet<String>)> = Vec::new();
        for (m_idx, member) in self.members.iter().enumerate() {
            for section in member.file.sections() {
                let Ok(name) = section.name() else {
                    continue;
                };
                if is_constructor_section(name) && section.size() > 0 {
                    let (sec_hash, sec_statics) =
                        self.hash_root(GraphNode::Section(m_idx, section.index()))?;
                    // Hash `(section_name, closure_hash, writable_statics)` without
                    // `member.name` so recompiling an unrelated function does not
                    // perturb `init_hash`, while switching a ctor from storing into
                    // zero-initialized static `A` to identical static `B` DOES
                    // change `init_hash`.
                    ctors.push((name.to_owned(), sec_hash, sec_statics));
                }
            }
        }
        if ctors.is_empty() {
            return Ok((false, String::new()));
        }
        ctors.sort();
        let mut hasher = Sha256::new();
        hasher.update(b"baml-ctors-v2\0");
        for (sec_name, sec_hash, sec_statics) in ctors {
            hasher.update(sec_name.as_bytes());
            hasher.update([0]);
            hasher.update(sec_hash.as_bytes());
            hasher.update([0]);
            hasher.update((sec_statics.len() as u64).to_le_bytes());
            for stat in sec_statics {
                hasher.update(stat.as_bytes());
                hasher.update([0]);
            }
        }
        Ok((true, hex::encode(hasher.finalize())))
    }

    fn hash_root(&self, root: GraphNode) -> Result<(String, BTreeSet<String>)> {
        let mut hasher = Sha256::new();
        hasher.update(b"baml-sym-closure-v2\0");
        let mut visited: HashMap<GraphNode, u64> = HashMap::new();
        let mut writable_statics: BTreeSet<String> = BTreeSet::new();
        let mut stack: Vec<GraphNode> = Vec::new();

        let assign = |node: GraphNode,
                      visited: &mut HashMap<GraphNode, u64>,
                      stack: &mut Vec<GraphNode>|
         -> u64 {
            if let Some(&id) = visited.get(&node) {
                return id;
            }
            let id = visited.len() as u64;
            visited.insert(node, id);
            stack.push(node);
            id
        };

        assign(root, &mut visited, &mut stack);

        let mut cursor = 0;
        while cursor < stack.len() {
            let node = stack[cursor];
            cursor += 1;
            let node_id = visited[&node];
            hasher.update(b"NODE\0");
            hasher.update(node_id.to_le_bytes());

            match node {
                GraphNode::Symbol(m_idx, sym_idx) => {
                    let member = &self.members[m_idx];
                    let Ok(sym) = member.file.symbol_by_index(sym_idx) else {
                        hasher.update(b"MISSING-SYM\0");
                        continue;
                    };
                    let Some(sec_idx) = sym.section_index() else {
                        hasher.update(b"NO-SEC\0");
                        continue;
                    };
                    let Some((start, end)) = member.symbol_span(sec_idx, sym_idx) else {
                        hasher.update(b"NO-SPAN\0");
                        continue;
                    };
                    if let Ok(section) = member.file.section_by_index(sec_idx)
                        && is_writable_static(&section)
                    {
                        let key = writable_static_key(member, sec_idx, Some((sym_idx, start)));
                        // Bind stable writable-static identities into the node
                        // digest itself so permuting which zero-initialized
                        // static receives which store (e.g. `A=1, B=2` vs
                        // `B=1, A=2`) always changes the closure hash without
                        // perturbing hashes on CGU/offset shifts.
                        if key.starts_with("sym:") || key.starts_with("local_sym:") {
                            hasher.update(b"WSTATIC\0");
                            hasher.update(key.as_bytes());
                            hasher.update([0]);
                        }
                        writable_statics.insert(key);
                    }
                    self.hash_section_range(
                        member,
                        m_idx,
                        sec_idx,
                        start,
                        end,
                        &mut hasher,
                        &mut visited,
                        &mut stack,
                    )?;
                }
                GraphNode::Section(m_idx, sec_idx) => {
                    let member = &self.members[m_idx];
                    let Ok(section) = member.file.section_by_index(sec_idx) else {
                        hasher.update(b"MISSING-SEC\0");
                        continue;
                    };
                    if is_writable_static(&section) {
                        writable_statics.insert(writable_static_key(member, sec_idx, None));
                        // Also record every defined symbol living inside this
                        // writable section so a section-targeted reference (e.g.
                        // `movq $1, .bss(%rip)`) overlaps with symbol-targeted
                        // references (e.g. `movq A(%rip), %rax`) during fixpoint
                        // propagation.
                        if let Some(syms) = member.section_symbols.get(&sec_idx) {
                            for &(off, sym_idx) in syms {
                                writable_statics.insert(writable_static_key(
                                    member,
                                    sec_idx,
                                    Some((sym_idx, off)),
                                ));
                            }
                        }
                    }
                    self.hash_section_range(
                        member,
                        m_idx,
                        sec_idx,
                        0,
                        section.size(),
                        &mut hasher,
                        &mut visited,
                        &mut stack,
                    )?;
                }
            }
        }

        Ok((hex::encode(hasher.finalize()), writable_statics))
    }

    #[allow(clippy::too_many_arguments)]
    fn hash_section_range(
        &self,
        member: &ParsedMember<'data>,
        m_idx: usize,
        sec_idx: SectionIndex,
        start: u64,
        end: u64,
        hasher: &mut Sha256,
        visited: &mut HashMap<GraphNode, u64>,
        stack: &mut Vec<GraphNode>,
    ) -> Result<()> {
        let Ok(section) = member.file.section_by_index(sec_idx) else {
            hasher.update(b"ERR-SEC\0");
            return Ok(());
        };
        let kind = section.kind();
        hasher.update([section_kind_tag(kind)]);
        hasher.update((end.saturating_sub(start)).to_le_bytes());

        // Collect and sort relocations falling within `[start, end)`.
        let mut relocs: Vec<(u64, object::Relocation)> = section
            .relocations()
            .filter(|&(off, _)| off >= start && off < end)
            .collect();
        relocs.sort_by_key(|(off, _)| *off);

        // Slice raw section bytes (empty for NOBITS / `.bss`), masking out
        // relocation displacement bytes so shifting addresses in the same `.o`
        // do not perturb unchanged functions' hashes. Keep the unmasked raw
        // slice around so Mach-O/COFF implicit addends can be read accurately.
        let raw_bytes = section.data().ok();
        if let Some(raw) = raw_bytes {
            let s = usize::try_from(start).unwrap_or(raw.len()).min(raw.len());
            let e = usize::try_from(end).unwrap_or(raw.len()).min(raw.len());
            let mut slice = raw[s..e].to_vec();
            for (off, reloc) in &relocs {
                let rel_off = usize::try_from(off - start).unwrap_or(usize::MAX);
                mask_relocation_bytes(member.arch, reloc, rel_off, &mut slice);
            }
            hasher.update(b"BYTES\0");
            hasher.update((slice.len() as u64).to_le_bytes());
            hasher.update(&slice);
        } else {
            hasher.update(b"NOBITS\0");
        }

        hasher.update(b"RELOCS\0");
        hasher.update((relocs.len() as u64).to_le_bytes());
        for (off, reloc) in relocs {
            // Paired Mach-O `SUBTRACTOR` + `UNSIGNED` relocations encode a
            // two-symbol difference (`target - subtractor`). Conservatively
            // reject them so Tier 2 falls back to Tier 1 `DirtyAll` until both
            // operands are modeled.
            if reloc.subtractor().is_some() {
                bail!("unsupported paired subtractor relocation");
            }
            let rel_off = off - start;
            hasher.update(rel_off.to_le_bytes());
            hash_relocation_meta(&reloc, hasher);

            match reloc.target() {
                RelocationTarget::Symbol(target_sym_idx) => {
                    let Ok(target_sym) = member.file.symbol_by_index(target_sym_idx) else {
                        hasher.update(b"BAD-SYM\0");
                        continue;
                    };
                    if let Some(target_sec_idx) = target_sym.section_index() {
                        // Defined locally in this object file.
                        if target_sym.kind() == object::SymbolKind::Section {
                            let (target_node, eff_addend) = resolve_section_reloc(
                                member,
                                m_idx,
                                target_sec_idx,
                                raw_bytes,
                                off,
                                &reloc,
                            );
                            let id = intern_node(target_node, visited, stack);
                            hasher.update(b"INT\0");
                            hasher.update(id.to_le_bytes());
                            hasher.update(eff_addend.to_le_bytes());
                        } else {
                            let eff_addend =
                                effective_symbol_addend(member, raw_bytes, off, &reloc)?;
                            let target_node = GraphNode::Symbol(m_idx, target_sym_idx);
                            let id = intern_node(target_node, visited, stack);
                            hasher.update(b"INT\0");
                            hasher.update(id.to_le_bytes());
                            hasher.update(eff_addend.to_le_bytes());
                            if let Some(extra) = extra_symbol_span_target(
                                member,
                                m_idx,
                                target_sec_idx,
                                target_sym_idx,
                                &reloc,
                                eff_addend,
                            ) {
                                let extra_id = intern_node(extra, visited, stack);
                                hasher.update(b"INT-OFF\0");
                                hasher.update(extra_id.to_le_bytes());
                            }
                        }
                    } else if let Ok(raw_name) = target_sym.name() {
                        let eff_addend = effective_symbol_addend(member, raw_bytes, off, &reloc)?;
                        let norm = normalize_symbol_name(member.format, raw_name);
                        if let Some(&(other_m, other_s)) = self.globals.get(&norm) {
                            let id =
                                intern_node(GraphNode::Symbol(other_m, other_s), visited, stack);
                            hasher.update(b"ARC\0");
                            hasher.update(id.to_le_bytes());
                            hasher.update(eff_addend.to_le_bytes());
                            let other_member = &self.members[other_m];
                            if let Ok(other_sym) = other_member.file.symbol_by_index(other_s)
                                && let Some(other_sec) = other_sym.section_index()
                                && let Some(extra) = extra_symbol_span_target(
                                    other_member,
                                    other_m,
                                    other_sec,
                                    other_s,
                                    &reloc,
                                    eff_addend,
                                )
                            {
                                let extra_id = intern_node(extra, visited, stack);
                                hasher.update(b"ARC-OFF\0");
                                hasher.update(extra_id.to_le_bytes());
                            }
                        } else {
                            // External symbol (libc / BAML runtime / OS lib).
                            hasher.update(b"EXT\0");
                            hasher.update(norm.as_bytes());
                            hasher.update([0]);
                            hasher.update(eff_addend.to_le_bytes());
                        }
                    } else {
                        hasher.update(b"ANON-UNDEF\0");
                    }
                }
                RelocationTarget::Section(target_sec_idx) => {
                    let (target_node, eff_addend) = resolve_section_reloc(
                        member,
                        m_idx,
                        target_sec_idx,
                        raw_bytes,
                        off,
                        &reloc,
                    );
                    let id = intern_node(target_node, visited, stack);
                    hasher.update(b"SEC\0");
                    hasher.update(id.to_le_bytes());
                    hasher.update(eff_addend.to_le_bytes());
                }
                RelocationTarget::Absolute => {
                    let eff_addend = effective_symbol_addend(member, raw_bytes, off, &reloc)?;
                    hasher.update(b"ABS\0");
                    hasher.update(eff_addend.to_le_bytes());
                }
                _ => {
                    let eff_addend = effective_symbol_addend(member, raw_bytes, off, &reloc)?;
                    hasher.update(b"OTHER-TGT\0");
                    hasher.update(eff_addend.to_le_bytes());
                }
            }
        }
        Ok(())
    }
}

fn intern_node(
    node: GraphNode,
    visited: &mut HashMap<GraphNode, u64>,
    stack: &mut Vec<GraphNode>,
) -> u64 {
    if let Some(&id) = visited.get(&node) {
        return id;
    }
    let id = visited.len() as u64;
    visited.insert(node, id);
    stack.push(node);
    id
}

fn is_x86_64_elf_pcrel(arch: Architecture, reloc: &object::Relocation) -> bool {
    matches!(
        (arch, reloc.flags()),
        (
            Architecture::X86_64,
            RelocationFlags::Elf { r_type }
        ) if matches!(r_type.0, 2 | 4 | 9 | 24 | 41 | 42)
    )
}

fn is_masked_relocation(arch: Architecture, reloc: &object::Relocation) -> bool {
    match (arch, reloc.flags()) {
        (Architecture::Aarch64, RelocationFlags::MachO { r_type, .. }) => {
            matches!(r_type.0, 0 | 2 | 3 | 4 | 5 | 6 | 8 | 9)
        }
        (Architecture::Aarch64, RelocationFlags::Elf { r_type }) => r_type.0 == 257,
        (Architecture::X86_64 | Architecture::I386, _) => matches!(reloc.size(), 32 | 64),
        _ => false,
    }
}

/// Decode the effective signed addend for a symbol-targeted relocation BEFORE
/// `mask_relocation_bytes` zeroes the inline displacement slot.
///
/// Conservatively returns `Err` for any masked implicit-addend relocation form
/// whose inline encoding is not explicitly supported, causing Tier 2 to fall
/// back to Tier 1 `DirtyAll`.
fn effective_symbol_addend(
    member: &ParsedMember<'_>,
    raw_bytes: Option<&[u8]>,
    off: u64,
    reloc: &object::Relocation,
) -> Result<i64> {
    if !reloc.has_implicit_addend() || !is_masked_relocation(member.arch, reloc) {
        return Ok(reloc.addend());
    }
    let read_i32 = || -> Result<i64> {
        let raw = raw_bytes.context("missing section bytes for implicit addend")?;
        let off_usize = usize::try_from(off).context("relocation offset overflow")?;
        let end = off_usize
            .checked_add(4)
            .context("relocation offset overflow")?;
        if end > raw.len() {
            bail!("relocation offset out of section bounds");
        }
        Ok(i64::from(i32::from_le_bytes([
            raw[off_usize],
            raw[off_usize + 1],
            raw[off_usize + 2],
            raw[off_usize + 3],
        ])))
    };
    let read_i64 = || -> Result<i64> {
        let raw = raw_bytes.context("missing section bytes for implicit addend")?;
        let off_usize = usize::try_from(off).context("relocation offset overflow")?;
        let end = off_usize
            .checked_add(8)
            .context("relocation offset overflow")?;
        if end > raw.len() {
            bail!("relocation offset out of section bounds");
        }
        Ok(i64::from_le_bytes([
            raw[off_usize],
            raw[off_usize + 1],
            raw[off_usize + 2],
            raw[off_usize + 3],
            raw[off_usize + 4],
            raw[off_usize + 5],
            raw[off_usize + 6],
            raw[off_usize + 7],
        ]))
    };
    match (member.arch, reloc.flags()) {
        // x86-64 COFF stores the symbol offset inline in the 4- or 8-byte slot
        // (while `object` reports only the PC-relative bias in `reloc.addend()`).
        (Architecture::X86_64, RelocationFlags::Coff { typ }) => match typ.0 {
            // IMAGE_REL_AMD64_ADDR64
            1 if reloc.size() == 64 => read_i64(),
            // ADDR32 (2), ADDR32NB (3), REL32..REL32_5 (4..=9), SECREL (11)
            2..=9 | 11 if reloc.size() == 32 => read_i32(),
            other => bail!("unsupported x86_64 COFF implicit relocation type {other}"),
        },
        (Architecture::I386, RelocationFlags::Coff { typ }) => match typ.0 {
            // DIR32 (6), DIR32NB (7), SECREL (11), REL32 (20)
            6 | 7 | 11 | 20 if reloc.size() == 32 => read_i32(),
            other => bail!("unsupported i386 COFF implicit relocation type {other}"),
        },
        // x86-64 Mach-O: symbol-targeted (`r_extern == 1`) relocations store
        // the pure signed symbol offset inline in the 4- or 8-byte slot.
        (Architecture::X86_64, RelocationFlags::MachO { r_type, .. }) => match r_type.0 {
            // X86_64_RELOC_UNSIGNED
            0 if reloc.size() == 64 => read_i64(),
            0 if reloc.size() == 32 => read_i32(),
            // SIGNED (1), BRANCH (2), GOT_LOAD (3), GOT (4),
            // SIGNED_1 (6), SIGNED_2 (7), SIGNED_4 (8), TLV (9)
            1..=4 | 6..=9 if reloc.size() == 32 => read_i32(),
            other => bail!("unsupported x86_64 Mach-O implicit relocation type {other}"),
        },
        // AArch64 Mach-O: UNSIGNED pointer slots carry inline addends;
        // instruction relocations carry explicit `ARM64_RELOC_ADDEND` folded
        // into `reloc.addend()`.
        (Architecture::Aarch64, RelocationFlags::MachO { r_type, .. }) => match r_type.0 {
            0 if reloc.size() == 64 => read_i64(),
            0 if reloc.size() == 32 => read_i32(),
            2 | 3 | 4 | 5 | 6 | 8 | 9 => Ok(reloc.addend()),
            other => bail!("unsupported aarch64 Mach-O implicit relocation type {other}"),
        },
        (arch, flags) => {
            bail!("unsupported masked implicit-addend relocation: arch={arch:?}, flags={flags:?}")
        }
    }
}

/// If a symbol-targeted relocation's offset lands outside `target_sym`'s
/// inferred `[sym_start, sym_end)` span (e.g. Mach-O local symbol + positive
/// offset into a merged constant section), return the extra target node to
/// intern so we never miss referenced bytes.
fn extra_symbol_span_target(
    member: &ParsedMember<'_>,
    m_idx: usize,
    target_sec_idx: SectionIndex,
    target_sym_idx: SymbolIndex,
    reloc: &object::Relocation,
    eff_addend: i64,
) -> Option<GraphNode> {
    let (sym_start, sym_end) = member.symbol_span(target_sec_idx, target_sym_idx)?;
    if is_x86_64_elf_pcrel(member.arch, reloc) {
        // On ELF x86-64 PC-relative relocations (`R_X86_64_PC32`, etc.),
        // `eff_addend = sym_offset - K` where `K >= 4` is the distance from the
        // relocation slot to the next instruction. Negative/zero values (like
        // `-4` for offset 0) stay at `target_sym` and must NOT be treated as
        // stepping backward into a preceding symbol (e.g. an adjacent static).
        let min_sym_off = eff_addend.checked_add(4)?;
        if min_sym_off <= 0 {
            return None;
        }
        let span_len = i64::try_from(sym_end.saturating_sub(sym_start)).ok()?;
        if min_sym_off >= span_len {
            // Since `K` can be 4..=8 depending on trailing immediates,
            // conservatively intern the containing section when escaping the span.
            return Some(GraphNode::Section(m_idx, target_sec_idx));
        }
        return None;
    }
    if eff_addend == 0 {
        return None;
    }
    let effective = sym_start.checked_add_signed(eff_addend)?;
    if effective < sym_start || effective >= sym_end {
        return Some(resolve_section_target(
            member,
            m_idx,
            target_sec_idx,
            i64::try_from(effective).unwrap_or(i64::MAX),
        ));
    }
    None
}

/// Resolve a section-targeted relocation, handling both explicit addends (ELF
/// RELA) and implicit in-section pointer addends (Mach-O `__mod_init_func`,
/// vtables in `__DATA,__const`, and COFF).
///
/// Returns `(target_node, normalized_addend)` where `normalized_addend` is the
/// offset relative to the resolved symbol (0 when pointing at the symbol's
/// start, so shifting a symbol inside its section does not perturb the hash).
fn resolve_section_reloc(
    member: &ParsedMember<'_>,
    m_idx: usize,
    target_sec_idx: SectionIndex,
    raw_bytes: Option<&[u8]>,
    off: u64,
    reloc: &object::Relocation,
) -> (GraphNode, i64) {
    if !reloc.has_implicit_addend() {
        if is_x86_64_elf_pcrel(member.arch, reloc) {
            // For ELF x86-64 PC-relative relocations, `reloc.addend()` is
            // `sec_offset - K` where `K` depends on the x86-64 instruction
            // length after the displacement (4, 5, 6, or 8). If the target
            // section holds a single symbol covering the entire section (such
            // as rustc `-fdata-sections` `.bss._ZN...`), resolve that symbol
            // cleanly; otherwise hash the whole section so we never mis-index
            // into the wrong symbol (e.g. `.bss+0x4` landing on offset 0..8
            // instead of offset 8..16).
            if let Ok(sec) = member.file.section_by_index(target_sec_idx)
                && let Some(syms) = member.section_symbols.get(&target_sec_idx)
                && syms.len() == 1
                && let Some((0, end)) = member.symbol_span(target_sec_idx, syms[0].1)
                && end == sec.size()
            {
                return (GraphNode::Symbol(m_idx, syms[0].1), reloc.addend());
            }
            return (GraphNode::Section(m_idx, target_sec_idx), reloc.addend());
        }
        let node = resolve_section_target(member, m_idx, target_sec_idx, reloc.addend());
        return (
            node,
            normalized_target_addend(member, target_sec_idx, node, reloc.addend()),
        );
    }
    // Mach-O / COFF store the target address or section-relative offset inline
    // in the raw relocation slot bytes.
    let is_unsigned_ptr = matches!(
        reloc.flags(),
        RelocationFlags::MachO { r_type, .. } if r_type.0 == 0
    ) || matches!(reloc.flags(), RelocationFlags::Coff { .. });
    if is_unsigned_ptr
        && let Some(raw) = raw_bytes
        && let Ok(off_usize) = usize::try_from(off)
        && let Ok(target_sec) = member.file.section_by_index(target_sec_idx)
    {
        let raw_val = match reloc.size() {
            64 if off_usize.saturating_add(8) <= raw.len() => Some(u64::from_le_bytes([
                raw[off_usize],
                raw[off_usize + 1],
                raw[off_usize + 2],
                raw[off_usize + 3],
                raw[off_usize + 4],
                raw[off_usize + 5],
                raw[off_usize + 6],
                raw[off_usize + 7],
            ])),
            32 if off_usize.saturating_add(4) <= raw.len() => {
                Some(u64::from(u32::from_le_bytes([
                    raw[off_usize],
                    raw[off_usize + 1],
                    raw[off_usize + 2],
                    raw[off_usize + 3],
                ])))
            }
            _ => None,
        };
        if let Some(val) = raw_val {
            // Mach-O stores the VM address in the `.o` file; COFF stores the
            // section-relative offset directly.
            let sec_off = if member.format == BinaryFormat::MachO {
                val.checked_sub(target_sec.address())
            } else {
                Some(val)
            };
            if let Some(sec_off) = sec_off
                && sec_off <= target_sec.size()
            {
                let addend = i64::try_from(sec_off).unwrap_or(i64::MAX);
                let node = resolve_section_target(member, m_idx, target_sec_idx, addend);
                return (
                    node,
                    normalized_target_addend(member, target_sec_idx, node, addend),
                );
            }
        }
    }
    // Non-pointer implicit-addend section relocation: conservatively hash the
    // entire target section so we never pick the wrong symbol at offset 0.
    (GraphNode::Section(m_idx, target_sec_idx), reloc.addend())
}

fn normalized_target_addend(
    member: &ParsedMember<'_>,
    target_sec_idx: SectionIndex,
    node: GraphNode,
    sec_addend: i64,
) -> i64 {
    if let GraphNode::Symbol(_, sym_idx) = node
        && let Some((sym_start, _)) = member.symbol_span(target_sec_idx, sym_idx)
        && let Ok(sym_start_i64) = i64::try_from(sym_start)
    {
        return sec_addend.saturating_sub(sym_start_i64);
    }
    sec_addend
}

fn resolve_section_target(
    member: &ParsedMember<'_>,
    m_idx: usize,
    sec_idx: SectionIndex,
    addend: i64,
) -> GraphNode {
    if let Ok(off) = u64::try_from(addend)
        && let Some(sym_idx) = member.symbol_at_offset(sec_idx, off)
    {
        return GraphNode::Symbol(m_idx, sym_idx);
    }
    GraphNode::Section(m_idx, sec_idx)
}

fn normalize_symbol_name(format: BinaryFormat, name: &str) -> String {
    if format == BinaryFormat::MachO {
        name.strip_prefix('_').unwrap_or(name).to_owned()
    } else {
        name.to_owned()
    }
}

fn is_toolchain_runtime_crate_name(crate_name: &str) -> bool {
    matches!(
        crate_name,
        "std"
            | "core"
            | "alloc"
            | "panic_unwind"
            | "panic_abort"
            | "compiler_builtins"
            | "profiler_builtins"
            | "unwind"
            | "std_detect"
            | "rustc_std_workspace_core"
            | "rustc_std_workspace_alloc"
            | "rustc_std_workspace_std"
            | "baml_native_rt"
    )
}

fn is_verified_runtime_member(
    member_name: &str,
    runtime_member_prefixes: &BTreeSet<String>,
) -> bool {
    let Some((prefix, _)) = member_name.split_once('.') else {
        return false;
    };
    runtime_member_prefixes.contains(prefix)
}

fn is_constructor_section(name: &str) -> bool {
    name == ".init_array"
        || name.starts_with(".init_array.")
        || name == ".preinit_array"
        || name.starts_with(".preinit_array.")
        || name == ".ctors"
        || name.starts_with(".ctors.")
        || name == ".init"
        || name == "__mod_init_func"
        || name == "__mod_term_func"
        || name.starts_with(".CRT$XC")
        || name.starts_with(".CRT$XI")
}

fn is_writable_static(section: &object::Section<'_, '_>) -> bool {
    let seg = section.segment_name().ok().flatten().unwrap_or("");
    let name = section.name().ok().unwrap_or("");
    // Mach-O `__DATA_CONST,*` and `__DATA,__const` (and ELF `.data.rel.ro*`)
    // hold immutable constants, vtables, and `core::panic::Location` structs
    // that carry relocations — never writable mutable statics.
    if seg == "__DATA_CONST"
        || name == "__const"
        || name == "__got"
        || name == "__auth_got"
        || name == "__auth_ptr"
        || name == "__nl_symbol_ptr"
        || name == "__la_symbol_ptr"
        || name == ".data.rel.ro"
        || name.starts_with(".data.rel.ro.")
        || is_constructor_section(name)
    {
        return false;
    }
    matches!(
        section.kind(),
        SectionKind::Data
            | SectionKind::UninitializedData
            | SectionKind::Tls
            | SectionKind::UninitializedTls
            | SectionKind::TlsVariables
    )
}

fn writable_static_key(
    member: &ParsedMember<'_>,
    sec_idx: SectionIndex,
    sym_info: Option<(SymbolIndex, u64)>,
) -> String {
    if let Some((sym_idx, off)) = sym_info
        && let Ok(sym) = member.file.symbol_by_index(sym_idx)
    {
        if let Ok(raw) = sym.name()
            && !raw.is_empty()
        {
            let norm = normalize_symbol_name(member.format, raw);
            if !sym.is_local() {
                return format!("sym:{norm}");
            }
            // Private Rust `static` items still receive globally-unique Rust
            // mangled names (legacy `_ZN...` or v0 `_RN...`). Keying by that
            // stable mangled name distinguishes distinct zero-initialized
            // statics without perturbing unrelated functions when CGU names or
            // `.bss` offsets shift.
            if norm.starts_with("_ZN")
                || norm.starts_with("_RN")
                || norm.starts_with("ZN")
                || norm.starts_with("RN")
            {
                return format!("local_sym:{norm}");
            }
        }
        let sec_name = member
            .file
            .section_by_index(sec_idx)
            .ok()
            .and_then(|s| s.name().ok())
            .unwrap_or("?");
        return format!("local:{}:{sec_name}:{off}", member.name);
    }
    let sec_name = member
        .file
        .section_by_index(sec_idx)
        .ok()
        .and_then(|s| s.name().ok())
        .unwrap_or("?");
    // Per-item ELF sections (rustc `-fdata-sections`) carry the stable Rust
    // mangled symbol name in the section name itself (e.g. `.bss._ZN...`).
    for prefix in [".bss.", ".data.", ".tbss.", ".tdata."] {
        if let Some(rest) = sec_name.strip_prefix(prefix)
            && (rest.starts_with("_ZN") || rest.starts_with("_RN"))
        {
            return format!("local_sym:{rest}");
        }
    }
    format!("sec:{}:{sec_name}", member.name)
}

fn section_kind_tag(kind: SectionKind) -> u8 {
    match kind {
        SectionKind::Text => 1,
        SectionKind::Data => 2,
        SectionKind::ReadOnlyData => 3,
        SectionKind::ReadOnlyDataWithRel => 4,
        SectionKind::ReadOnlyString => 5,
        SectionKind::UninitializedData => 6,
        SectionKind::Tls => 8,
        SectionKind::UninitializedTls => 9,
        SectionKind::TlsVariables => 10,
        _ => 255,
    }
}

fn hash_relocation_meta(reloc: &object::Relocation, hasher: &mut Sha256) {
    hasher.update(reloc.size().to_le_bytes());
    match reloc.flags() {
        RelocationFlags::Generic {
            kind,
            encoding,
            size,
        } => {
            hasher.update([1]);
            hasher.update(format!("{kind:?}:{encoding:?}:{size}").as_bytes());
        }
        RelocationFlags::Elf { r_type } => {
            hasher.update([2]);
            hasher.update(r_type.0.to_le_bytes());
        }
        RelocationFlags::MachO {
            r_type,
            r_pcrel,
            r_length,
        } => {
            hasher.update([3, r_type.0, u8::from(r_pcrel), r_length]);
        }
        RelocationFlags::Coff { typ } => {
            hasher.update([4]);
            hasher.update(typ.0.to_le_bytes());
        }
        other => {
            hasher.update([5]);
            hasher.update(format!("{other:?}").as_bytes());
        }
    }
    hasher.update([0]);
}

/// Mask only the relocation displacement/immediate bits inside `buf` at `off`,
/// preserving instruction opcodes and registers while normalizing shifted
/// intra-section PC-relative displacements.
fn mask_relocation_bytes(
    arch: Architecture,
    reloc: &object::Relocation,
    off: usize,
    buf: &mut [u8],
) {
    match (arch, reloc.flags()) {
        (Architecture::Aarch64, RelocationFlags::MachO { r_type, .. }) => {
            if off.saturating_add(4) > buf.len() {
                return;
            }
            let word = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
            let masked = match r_type.0 {
                // ARM64_RELOC_BRANCH26: lower 26 bits are signed branch imm.
                2 => word & !0x03ff_ffff,
                // ARM64_RELOC_PAGE21 / GOT_LOAD_PAGE21 / TLVP_LOAD_PAGE21:
                // ADRP encodes immhi in [23:5] and immlo in [30:29].
                3 | 5 | 8 => word & !((0x3 << 29) | (0x7_ffff << 5)),
                // ARM64_RELOC_PAGEOFF12 / GOT_LOAD_PAGEOFF12 / TLVP_LOAD_PAGEOFF12:
                // ADD/LDR encodes imm12 in [21:10].
                4 | 6 | 9 => word & !(0xfff << 10),
                // ARM64_RELOC_UNSIGNED: full 32-bit or 64-bit pointer slot.
                0 => {
                    let len = usize::from(reloc.size() / 8);
                    if off.saturating_add(len) <= buf.len() {
                        buf[off..off + len].fill(0);
                    }
                    return;
                }
                _ => word,
            };
            buf[off..off + 4].copy_from_slice(&masked.to_le_bytes());
        }
        (Architecture::Aarch64, RelocationFlags::Elf { r_type }) => {
            // ELF uses explicit RELA addends, so instruction bits are already
            // canonical, except for full pointer slots (`R_AARCH64_ABS64` = 257).
            if r_type.0 == 257 && off.saturating_add(8) <= buf.len() {
                buf[off..off + 8].fill(0);
            }
        }
        (Architecture::X86_64 | Architecture::I386, _) => {
            let len = usize::from(reloc.size() / 8);
            if matches!(len, 4 | 8) && off.saturating_add(len) <= buf.len() {
                buf[off..off + len].fill(0);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn compile_rust_staticlib_with_opt(dir: &Path, name: &str, src: &str, opt: &str) -> PathBuf {
        let rs = dir.join(format!("{name}.rs"));
        let lib = dir.join(format!("lib{name}.a"));
        std::fs::write(&rs, src).unwrap();
        let out = Command::new("rustc")
            .args([
                "--crate-type=staticlib",
                "--edition=2024",
                "-C",
                &format!("opt-level={opt}"),
                "-C",
                "panic=abort",
                "-o",
            ])
            .arg(&lib)
            .arg(&rs)
            .output()
            .expect("rustc must be available in test environment");
        assert!(
            out.status.success(),
            "rustc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        lib
    }

    fn compile_rust_staticlib(dir: &Path, name: &str, src: &str) -> PathBuf {
        compile_rust_staticlib_with_opt(dir, name, src, "2")
    }

    #[test]
    fn unchanged_fn_keeps_same_hash_while_edited_fn_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let v1 = r#"
#[inline(never)]
fn helper_a(x: i64) -> i64 { x.wrapping_mul(3).wrapping_add(1) }
#[inline(never)]
fn helper_b(x: i64) -> i64 { x.wrapping_mul(7).wrapping_add(5) }

#[unsafe(no_mangle)]
pub extern "C" fn conn_a(x: i64) -> i64 { helper_a(x) }
#[unsafe(no_mangle)]
pub extern "C" fn conn_b(x: i64) -> i64 { helper_b(x) }
"#;
        let v2 = r#"
#[inline(never)]
fn helper_a(x: i64) -> i64 { x.wrapping_mul(3).wrapping_add(99) }
#[inline(never)]
fn helper_b(x: i64) -> i64 { x.wrapping_mul(7).wrapping_add(5) }

#[unsafe(no_mangle)]
pub extern "C" fn conn_a(x: i64) -> i64 { helper_a(x) }
#[unsafe(no_mangle)]
pub extern "C" fn conn_b(x: i64) -> i64 { helper_b(x) }
"#;
        let connectors = vec![
            ("root.fn_a".to_string(), "conn_a".to_string()),
            ("root.fn_b".to_string(), "conn_b".to_string()),
        ];
        let lib1 = compile_rust_staticlib(tmp.path(), "v1", v1);
        let lib2 = compile_rust_staticlib(tmp.path(), "v2", v2);
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();

        assert_eq!(
            diff_package_hashes(&h1, &h2),
            PackageRustImpact::DirtyItems(BTreeSet::from(["root.fn_a".to_string()]))
        );
        // Same archive compared against itself is Clean.
        assert_eq!(diff_package_hashes(&h1, &h1), PackageRustImpact::Clean);
    }

    #[test]
    fn shared_writable_static_propagates_dirtiness_to_fixpoint() {
        let tmp = tempfile::tempdir().unwrap();
        let v1 = r#"
use std::sync::atomic::{AtomicI64, Ordering};

static SHARED: AtomicI64 = AtomicI64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn writer(x: i64) -> i64 {
    SHARED.fetch_add(x, Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn reader() -> i64 {
    SHARED.load(Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn independent(x: i64) -> i64 {
    x.wrapping_add(42)
}
"#;
        let v2 = v1.replace(
            "SHARED.fetch_add(x, Ordering::SeqCst)",
            "SHARED.fetch_add(x.wrapping_mul(2), Ordering::SeqCst)",
        );
        let connectors = vec![
            ("root.writer".to_string(), "writer".to_string()),
            ("root.reader".to_string(), "reader".to_string()),
            ("root.independent".to_string(), "independent".to_string()),
        ];
        let lib1 = compile_rust_staticlib(tmp.path(), "s1", v1);
        let lib2 = compile_rust_staticlib(tmp.path(), "s2", &v2);
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();

        assert!(
            !h1.connectors["root.writer"].writable_statics.is_empty(),
            "writer should detect SHARED static"
        );
        assert!(
            !h1.connectors["root.reader"].writable_statics.is_empty(),
            "reader should detect SHARED static"
        );
        assert!(
            h1.connectors["root.independent"]
                .writable_statics
                .is_empty(),
            "independent should not touch writable statics"
        );
        assert_eq!(
            diff_package_hashes(&h1, &h2),
            PackageRustImpact::DirtyItems(BTreeSet::from([
                "root.reader".to_string(),
                "root.writer".to_string(),
            ]))
        );
    }

    #[test]
    fn ctor_mismatch_falls_back_to_dirty_all() {
        let base = PackageSymbolHashes {
            program_name: "prog".into(),
            shared_features: true,
            link_fingerprint: String::new(),
            has_ctors: true,
            init_hash: "aaa".into(),
            connectors: BTreeMap::from([(
                "root.a".into(),
                ConnectorHash {
                    symbol: "conn_a".into(),
                    closure_hash: "111".into(),
                    writable_statics: BTreeSet::new(),
                },
            )]),
        };
        let mut head = base.clone();
        head.init_hash = "bbb".into();
        assert_eq!(
            diff_package_hashes(&base, &head),
            PackageRustImpact::DirtyAll
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn real_compiled_ctor_section_change_triggers_dirty_all() {
        let tmp = tempfile::tempdir().unwrap();
        let section = if cfg!(target_os = "macos") {
            "__DATA,__mod_init_func"
        } else {
            ".init_array"
        };
        let make_src = |ctor_val: i64, fn_a_val: i64| {
            format!(
                r#"
use std::sync::atomic::{{AtomicI64, Ordering}};

#[unsafe(no_mangle)]
pub static BOOT: AtomicI64 = AtomicI64::new(0);

extern "C" fn my_ctor() {{
    BOOT.store({ctor_val}, Ordering::SeqCst);
}}

#[used]
#[unsafe(link_section = "{section}")]
static INIT_FN: extern "C" fn() = my_ctor;

#[unsafe(no_mangle)]
pub extern "C" fn conn_a(x: i64) -> i64 {{ x.wrapping_add({fn_a_val}) }}

#[unsafe(no_mangle)]
pub extern "C" fn conn_b(x: i64) -> i64 {{ x.wrapping_mul(5) }}
"#
            )
        };
        let connectors = vec![
            ("root.fn_a".to_string(), "conn_a".to_string()),
            ("root.fn_b".to_string(), "conn_b".to_string()),
        ];
        let lib1 = compile_rust_staticlib(tmp.path(), "ctor1", &make_src(1, 10));
        let lib2 = compile_rust_staticlib(tmp.path(), "ctor2", &make_src(2, 10));
        let lib3 = compile_rust_staticlib(tmp.path(), "ctor3", &make_src(1, 99));
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();
        let h3 = hash_staticlib_connectors(&lib3, "prog", &connectors).unwrap();

        assert!(h1.has_ctors, "expected real ctor section to be detected");
        assert!(h2.has_ctors, "expected real ctor section to be detected");
        assert_ne!(
            h1.init_hash, h2.init_hash,
            "editing ctor body must change init_hash"
        );
        // Editing the ctor body falls back conservatively to DirtyAll even though
        // neither conn_a nor conn_b changed.
        assert_eq!(diff_package_hashes(&h1, &h2), PackageRustImpact::DirtyAll);
        // Keeping the ctor identical while editing only conn_a still narrows cleanly.
        assert_eq!(h1.init_hash, h3.init_hash);
        assert_eq!(
            diff_package_hashes(&h1, &h3),
            PackageRustImpact::DirtyItems(BTreeSet::from(["root.fn_a".to_string()]))
        );
    }

    #[test]
    fn dev_opt0_function_growing_above_unchanged_fn_keeps_hash_identical() {
        let tmp = tempfile::tempdir().unwrap();
        // `helper_before` sits ABOVE `conn_a`, and `conn_b` sits BELOW `conn_a`
        // and calls `helper_before`. Growing `conn_a` by 100+ bytes of code in
        // `-C opt-level=0` shifts `conn_b`'s address and its PC-relative `BL`
        // displacement to `helper_before`; displacement masking must keep
        // `conn_b`'s closure hash 100% identical.
        let v1 = r#"
#[inline(never)]
fn helper_before(x: i64) -> i64 { x.wrapping_mul(7).wrapping_add(3) }

#[unsafe(no_mangle)]
pub extern "C" fn conn_a(x: i64) -> i64 { x.wrapping_add(1) }

#[unsafe(no_mangle)]
pub extern "C" fn conn_b(x: i64) -> i64 { helper_before(x).wrapping_add(9) }
"#;
        let v2 = r#"
#[inline(never)]
fn helper_before(x: i64) -> i64 { x.wrapping_mul(7).wrapping_add(3) }

#[unsafe(no_mangle)]
pub extern "C" fn conn_a(mut x: i64) -> i64 { x = x.wrapping_mul(3); x = x.wrapping_add(5); x = x.wrapping_mul(7); x = x.wrapping_add(11); x = x.wrapping_mul(13); x = x.wrapping_add(17); x = x.wrapping_mul(19); x = x.wrapping_add(23); x = x.wrapping_mul(29); x = x.wrapping_add(31); x = x.wrapping_mul(37); x = x.wrapping_add(41); x = x.wrapping_mul(43); x = x.wrapping_add(47); x }

#[unsafe(no_mangle)]
pub extern "C" fn conn_b(x: i64) -> i64 { helper_before(x).wrapping_add(9) }
"#;
        let connectors = vec![
            ("root.fn_a".to_string(), "conn_a".to_string()),
            ("root.fn_b".to_string(), "conn_b".to_string()),
        ];
        let lib1 = compile_rust_staticlib_with_opt(tmp.path(), "dev1", v1, "0");
        let lib2 = compile_rust_staticlib_with_opt(tmp.path(), "dev2", v2, "0");
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();

        assert_eq!(
            h1.connectors["root.fn_b"].closure_hash, h2.connectors["root.fn_b"].closure_hash,
            "unchanged conn_b must keep identical hash under -C opt-level=0 when conn_a grows above it"
        );
        assert_eq!(
            diff_package_hashes(&h1, &h2),
            PackageRustImpact::DirtyItems(BTreeSet::from(["root.fn_a".to_string()]))
        );
    }

    fn compile_named_rust_staticlib(
        dir: &Path,
        file_stem: &str,
        crate_name: &str,
        src: &str,
    ) -> PathBuf {
        let rs = dir.join(format!("{file_stem}.rs"));
        let lib = dir.join(format!("lib{file_stem}.a"));
        std::fs::write(&rs, src).unwrap();
        let out = Command::new("rustc")
            .args([
                "--crate-type=staticlib",
                "--edition=2024",
                "--crate-name",
                crate_name,
                "-C",
                "opt-level=2",
                "-C",
                "panic=abort",
                "-o",
            ])
            .arg(&lib)
            .arg(&rs)
            .output()
            .expect("rustc must be available in test environment");
        assert!(
            out.status.success(),
            "rustc failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        lib
    }

    #[test]
    fn switching_reader_between_identical_zero_init_statics_marks_dirty() {
        let tmp = tempfile::tempdir().unwrap();
        let v1 = r#"
use std::sync::atomic::{AtomicI64, Ordering};

static A: AtomicI64 = AtomicI64::new(0);
static B: AtomicI64 = AtomicI64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn writer(x: i64) -> i64 {
    A.fetch_add(x, Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn reader() -> i64 {
    A.load(Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn touch_b(x: i64) -> i64 {
    B.fetch_add(x, Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn independent(x: i64) -> i64 {
    x.wrapping_add(7)
}
"#;
        // Reader switches from loading zero-initialized `A` to loading zero-initialized `B`.
        let v2 = v1.replace("A.load(Ordering::SeqCst)", "B.load(Ordering::SeqCst)");
        let connectors = vec![
            ("root.writer".to_string(), "writer".to_string()),
            ("root.reader".to_string(), "reader".to_string()),
            ("root.touch_b".to_string(), "touch_b".to_string()),
            ("root.independent".to_string(), "independent".to_string()),
        ];
        let lib1 = compile_named_rust_staticlib(tmp.path(), "sw1", "switch_pkg", v1);
        let lib2 = compile_named_rust_staticlib(tmp.path(), "sw2", "switch_pkg", &v2);
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();

        // Even though A and B are both zero-initialized in `.bss` (so closure_hash
        // for `reader` may match), writable_statics membership changed!
        assert_ne!(
            h1.connectors["root.reader"].writable_statics,
            h2.connectors["root.reader"].writable_statics,
            "switching from static A to static B must change writable_statics"
        );
        assert_eq!(
            diff_package_hashes(&h1, &h2),
            PackageRustImpact::DirtyItems(BTreeSet::from([
                "root.reader".to_string(),
                "root.touch_b".to_string(),
                "root.writer".to_string(),
            ]))
        );
    }

    #[test]
    fn unchanged_fn_with_private_static_stays_clean_when_other_fn_edited() {
        let tmp = tempfile::tempdir().unwrap();
        let v1 = r#"
use std::sync::atomic::{AtomicI64, Ordering};

static A: AtomicI64 = AtomicI64::new(0);
static B: AtomicI64 = AtomicI64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn fn_a(x: i64) -> i64 {
    A.fetch_add(x, Ordering::SeqCst)
}

#[unsafe(no_mangle)]
pub extern "C" fn fn_b(x: i64) -> i64 {
    B.fetch_add(x, Ordering::SeqCst)
}
"#;
        let v2 = v1.replace(
            "A.fetch_add(x, Ordering::SeqCst)",
            "A.fetch_add(x.wrapping_mul(3), Ordering::SeqCst)",
        );
        let connectors = vec![
            ("root.fn_a".to_string(), "fn_a".to_string()),
            ("root.fn_b".to_string(), "fn_b".to_string()),
        ];
        let lib1 = compile_named_rust_staticlib(tmp.path(), "priv1", "priv_pkg", v1);
        let lib2 = compile_named_rust_staticlib(tmp.path(), "priv2", "priv_pkg", &v2);
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();

        assert_eq!(
            diff_package_hashes(&h1, &h2),
            PackageRustImpact::DirtyItems(BTreeSet::from(["root.fn_a".to_string()]))
        );
    }

    fn pack_ar_archive(dir: &Path, archive_name: &str, members: &[(&str, &[u8])]) -> PathBuf {
        let mut out = Vec::from(&b"!<arch>\n"[..]);
        for (name, bytes) in members {
            let mut header = format!(
                "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                format!("{name}/"),
                0,
                0,
                0,
                "100644",
                bytes.len(),
            );
            assert_eq!(header.len(), 60, "invalid ar header: {header:?}");
            out.extend_from_slice(header.as_bytes());
            header.clear();
            out.extend_from_slice(bytes);
            if !bytes.len().is_multiple_of(2) {
                out.push(b'\n');
            }
        }
        let lib_path = dir.join(archive_name);
        std::fs::write(&lib_path, out).unwrap();
        lib_path
    }

    fn build_clang_archive(
        dir: &Path,
        target: &str,
        archive_name: &str,
        units: &[(&str, &str)],
    ) -> Option<PathBuf> {
        let mut members: Vec<(String, Vec<u8>)> = Vec::new();
        for (stem, src) in units {
            let c_path = dir.join(format!("{stem}.c"));
            let o_path = dir.join(format!("{stem}.o"));
            std::fs::write(&c_path, src).unwrap();
            let out = Command::new("clang")
                .args(["-target", target, "-O2", "-c"])
                .arg(&c_path)
                .arg("-o")
                .arg(&o_path)
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let bytes = std::fs::read(&o_path).ok()?;
            members.push((format!("{stem}.o"), bytes));
        }
        let refs: Vec<(&str, &[u8])> = members
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        Some(pack_ar_archive(dir, archive_name, &refs))
    }

    #[test]
    fn cross_target_implicit_addends_detect_symbol_offset_changes() {
        let tmp = tempfile::tempdir().unwrap();
        for target in ["x86_64-pc-windows-msvc", "x86_64-apple-darwin"] {
            let sub = tmp.path().join(target);
            std::fs::create_dir_all(&sub).unwrap();
            // Local-symbol target (`TABLE` defined in the same `.o`) AND
            // archive-symbol target (`EXT_TABLE` defined in a separate `.o`).
            let data_unit = "long long EXT_TABLE[2] = { 100, 200 };\n";
            let v1 = r#"
long long LOCAL_TABLE[2] = { 11, 22 };
extern long long EXT_TABLE[2];
long long read_local(void) { return LOCAL_TABLE[0]; }
long long read_archive(void) { return EXT_TABLE[0]; }
long long unchanged(long long x) { return x + 7; }
"#;
            let v2_local = v1.replace("LOCAL_TABLE[0]", "LOCAL_TABLE[1]");
            let v2_archive = v1.replace("EXT_TABLE[0]", "EXT_TABLE[1]");

            let Some(lib1) = build_clang_archive(
                &sub,
                target,
                "libv1.a",
                &[("data1", data_unit), ("code1", v1)],
            ) else {
                // Skip if `clang` / `ar` cannot cross-compile for this target.
                continue;
            };
            let lib2_local = build_clang_archive(
                &sub,
                target,
                "libv2_local.a",
                &[("data2", data_unit), ("code2", &v2_local)],
            )
            .unwrap();
            let lib2_archive = build_clang_archive(
                &sub,
                target,
                "libv2_archive.a",
                &[("data3", data_unit), ("code3", &v2_archive)],
            )
            .unwrap();

            let connectors = vec![
                ("root.read_local".to_string(), "read_local".to_string()),
                ("root.read_archive".to_string(), "read_archive".to_string()),
                ("root.unchanged".to_string(), "unchanged".to_string()),
            ];
            let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
            let h2_local = hash_staticlib_connectors(&lib2_local, "prog", &connectors).unwrap();
            let h2_archive = hash_staticlib_connectors(&lib2_archive, "prog", &connectors).unwrap();

            assert_ne!(
                h1.connectors["root.read_local"].closure_hash,
                h2_local.connectors["root.read_local"].closure_hash,
                "{target}: switching LOCAL_TABLE[0] -> LOCAL_TABLE[1] must change closure_hash"
            );
            assert_eq!(
                diff_package_hashes(&h1, &h2_local),
                PackageRustImpact::DirtyItems(BTreeSet::from(["root.read_local".to_string()])),
                "{target}: local-symbol implicit addend edit must mark read_local dirty"
            );
            assert_ne!(
                h1.connectors["root.read_archive"].closure_hash,
                h2_archive.connectors["root.read_archive"].closure_hash,
                "{target}: switching EXT_TABLE[0] -> EXT_TABLE[1] must change closure_hash"
            );
            assert_eq!(
                diff_package_hashes(&h1, &h2_archive),
                PackageRustImpact::DirtyItems(BTreeSet::from(["root.read_archive".to_string()])),
                "{target}: archive-symbol implicit addend edit must mark read_archive dirty"
            );
        }
    }

    #[test]
    fn cross_target_elf_x86_64_pcrel_does_not_couple_adjacent_statics() {
        let tmp = tempfile::tempdir().unwrap();
        let v1 = r#"
long long A = 0;
long long B = 0;
long long fn_a(long long x) { A += x; return A; }
long long fn_b(long long x) { B += x; return B; }
"#;
        let v2 = v1.replace("A += x;", "A += x * 3;");
        let Some(lib1) = build_clang_archive(
            tmp.path(),
            "x86_64-unknown-linux-gnu",
            "libelf1.a",
            &[("e1", v1)],
        ) else {
            return;
        };
        let lib2 = build_clang_archive(
            tmp.path(),
            "x86_64-unknown-linux-gnu",
            "libelf2.a",
            &[("e2", &v2)],
        )
        .unwrap();

        let connectors = vec![
            ("root.fn_a".to_string(), "fn_a".to_string()),
            ("root.fn_b".to_string(), "fn_b".to_string()),
        ];
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();

        assert_eq!(
            h1.connectors["root.fn_b"].writable_statics,
            BTreeSet::from(["sym:B".to_string()]),
            "R_X86_64_PC32 B-0x4 must NOT pull preceding static A into fn_b's writable_statics"
        );
        assert_eq!(
            diff_package_hashes(&h1, &h2),
            PackageRustImpact::DirtyItems(BTreeSet::from(["root.fn_a".to_string()]))
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn ctor_switching_between_zero_init_statics_changes_init_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let section = if cfg!(target_os = "macos") {
            "__DATA,__mod_init_func"
        } else {
            ".init_array"
        };
        let make_src = |target_static: &str| {
            format!(
                r#"
use std::sync::atomic::{{AtomicI64, Ordering}};

#[unsafe(no_mangle)]
pub static A: AtomicI64 = AtomicI64::new(0);

#[unsafe(no_mangle)]
pub static B: AtomicI64 = AtomicI64::new(0);

extern "C" fn my_ctor() {{
    {target_static}.store(1, Ordering::SeqCst);
}}

#[used]
#[unsafe(link_section = "{section}")]
static INIT_FN: extern "C" fn() = my_ctor;

#[unsafe(no_mangle)]
pub extern "C" fn read_a() -> i64 {{ A.load(Ordering::SeqCst) }}
"#
            )
        };
        let connectors = vec![("root.read_a".to_string(), "read_a".to_string())];
        let lib1 = compile_named_rust_staticlib(tmp.path(), "cs1", "ctor_sw", &make_src("A"));
        let lib2 = compile_named_rust_staticlib(tmp.path(), "cs2", "ctor_sw", &make_src("B"));
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();
        assert_ne!(
            h1.init_hash, h2.init_hash,
            "switching ctor target from static A to identical static B must change init_hash"
        );
        assert_eq!(diff_package_hashes(&h1, &h2), PackageRustImpact::DirtyAll);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn ctor_permuting_stores_between_zero_init_statics_changes_init_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let section = if cfg!(target_os = "macos") {
            "__DATA,__mod_init_func"
        } else {
            ".init_array"
        };
        let make_src = |first_static: &str, second_static: &str| {
            format!(
                r#"
use std::sync::atomic::{{AtomicI64, Ordering}};

#[unsafe(no_mangle)]
pub static A: AtomicI64 = AtomicI64::new(0);

#[unsafe(no_mangle)]
pub static B: AtomicI64 = AtomicI64::new(0);

extern "C" fn my_ctor() {{
    {first_static}.store(1, Ordering::SeqCst);
    {second_static}.store(2, Ordering::SeqCst);
}}

#[used]
#[unsafe(link_section = "{section}")]
static INIT_FN: extern "C" fn() = my_ctor;

#[unsafe(no_mangle)]
pub extern "C" fn read_a() -> i64 {{ A.load(Ordering::SeqCst) }}
"#
            )
        };
        let connectors = vec![("root.read_a".to_string(), "read_a".to_string())];
        let lib1 =
            compile_named_rust_staticlib(tmp.path(), "cp1", "ctor_perm", &make_src("A", "B"));
        let lib2 =
            compile_named_rust_staticlib(tmp.path(), "cp2", "ctor_perm", &make_src("B", "A"));
        let h1 = hash_staticlib_connectors(&lib1, "prog", &connectors).unwrap();
        let h2 = hash_staticlib_connectors(&lib2, "prog", &connectors).unwrap();
        assert_ne!(
            h1.init_hash, h2.init_hash,
            "permuting ctor stores (A=1,B=2 vs B=1,A=2) must change init_hash even with identical writable_statics set"
        );
        assert_eq!(diff_package_hashes(&h1, &h2), PackageRustImpact::DirtyAll);
    }

    #[test]
    fn macho_subtractor_relocation_is_rejected() {
        // Minimal arm64 Mach-O object containing `_diff_slot: .quad _ext_end - _begin_sym`
        // (emits paired `ARM64_RELOC_SUBTRACTOR` + `ARM64_RELOC_UNSIGNED`). Embedded
        // directly so the test runs and asserts unconditionally on every OS.
        #[rustfmt::skip]
        const MACHO_SUBTRACTOR_OBJ: &[u8] = &[
            0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x04, 0x00, 0x00, 0x00, 0x68, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x19, 0x00, 0x00, 0x00, 0xe8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x88, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00,
            0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5f, 0x5f, 0x74, 0x65, 0x78, 0x74, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5f, 0x5f, 0x54, 0x45, 0x58, 0x54, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x88, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5f, 0x5f, 0x63, 0x6f, 0x6e, 0x73, 0x74, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5f, 0x5f, 0x44, 0x41, 0x54, 0x41, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x8c, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x98, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x32, 0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x00, 0x02, 0x1b, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x02, 0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00, 0xa8, 0x01, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00,
            0xf8, 0x01, 0x00, 0x00, 0x30, 0x00, 0x00, 0x00, 0x0b, 0x00, 0x00, 0x00, 0x50, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
            0x04, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc0, 0x03, 0x5f, 0xd6, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x1e,
            0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x0e, 0x26, 0x00, 0x00, 0x00, 0x0e, 0x01, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x0e, 0x02, 0x00, 0x00,
            0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x0f, 0x01, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x0f, 0x02, 0x00, 0x00,
            0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x17, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x5f, 0x64, 0x69, 0x66, 0x66, 0x5f, 0x73,
            0x6c, 0x6f, 0x74, 0x00, 0x5f, 0x62, 0x65, 0x67, 0x69, 0x6e, 0x5f, 0x73, 0x79, 0x6d, 0x00, 0x5f,
            0x65, 0x78, 0x74, 0x5f, 0x65, 0x6e, 0x64, 0x00, 0x6c, 0x74, 0x6d, 0x70, 0x31, 0x00, 0x6c, 0x74,
            0x6d, 0x70, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let tmp = tempfile::tempdir().unwrap();
        let lib = pack_ar_archive(tmp.path(), "libsub.a", &[("sub.o", MACHO_SUBTRACTOR_OBJ)]);
        let connectors = vec![("root.diff_slot".to_string(), "diff_slot".to_string())];
        let err = hash_staticlib_connectors(&lib, "prog", &connectors)
            .expect_err("paired Mach-O SUBTRACTOR relocation must be conservatively rejected");
        assert!(
            err.to_string().contains("subtractor"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn diff_package_hashes_rejects_mismatched_or_unshared_feature_programs() {
        let mut connectors = BTreeMap::new();
        connectors.insert(
            "root.f".to_string(),
            ConnectorHash {
                symbol: "f".to_string(),
                closure_hash: "abc".to_string(),
                writable_statics: BTreeSet::new(),
            },
        );
        let shared_a = PackageSymbolHashes {
            program_name: "program_a".to_string(),
            shared_features: true,
            link_fingerprint: "fp1".to_string(),
            has_ctors: false,
            init_hash: "0".to_string(),
            connectors: connectors.clone(),
        };
        let shared_b = PackageSymbolHashes {
            program_name: "program_b".to_string(),
            ..shared_a.clone()
        };
        assert_eq!(
            diff_package_hashes(&shared_a, &shared_b),
            PackageRustImpact::Clean
        );

        let diff_link = shared_a.clone().with_build_context(true, "fp2".to_string());
        assert_eq!(
            diff_package_hashes(&shared_a, &diff_link),
            PackageRustImpact::DirtyAll
        );

        let unshared_a = shared_a
            .clone()
            .with_build_context(false, "fp1".to_string());
        let unshared_b = shared_b
            .clone()
            .with_build_context(false, "fp1".to_string());
        // Mixing shared and unshared snapshots must fall back to DirtyAll.
        assert_eq!(
            diff_package_hashes(&shared_a, &unshared_a),
            PackageRustImpact::DirtyAll
        );
        // Unshared snapshots from different program sets must fall back to DirtyAll.
        assert_eq!(
            diff_package_hashes(&unshared_a, &unshared_b),
            PackageRustImpact::DirtyAll
        );
        // Identical unshared program set still compares cleanly.
        assert_eq!(
            diff_package_hashes(&unshared_a, &unshared_a),
            PackageRustImpact::Clean
        );

        // Changing a separately linked native library file inside `lib_dirs`
        // (including a coexisting `.so` alongside `.a`) OR a framework binary
        // inside `framework_dirs` must change `compute_link_fingerprint`.
        let tmp = tempfile::tempdir().unwrap();
        let lib_file = tmp.path().join("libext_native.a");
        let so_file = tmp.path().join("libext_native.so");
        let fw_dir = tmp.path().join("MyFw.framework");
        std::fs::create_dir_all(&fw_dir).unwrap();
        let fw_bin = fw_dir.join("MyFw");
        std::fs::write(&lib_file, b"v1-bytes").unwrap();
        std::fs::write(&so_file, b"so-v1").unwrap();
        std::fs::write(&fw_bin, b"fw-v1").unwrap();
        let link = ExtraLinkInputs {
            archives: vec![tmp.path().join("libprog.a")],
            lib_dirs: vec![tmp.path().to_path_buf()],
            framework_dirs: vec![tmp.path().to_path_buf()],
            native_static_libs: vec![
                "-lext_native".to_string(),
                "-framework".to_string(),
                "MyFw".to_string(),
            ],
        };
        let fp1 = compute_link_fingerprint(&link, &["dylib=ext_native".to_string()], None).unwrap();
        std::fs::write(&lib_file, b"v2-bytes").unwrap();
        let fp2 = compute_link_fingerprint(&link, &["dylib=ext_native".to_string()], None).unwrap();
        assert_ne!(fp1, fp2);
        // Editing only the `.so` while `.a` stays unchanged must still change the fingerprint.
        std::fs::write(&so_file, b"so-v2").unwrap();
        let fp3 = compute_link_fingerprint(&link, &["dylib=ext_native".to_string()], None).unwrap();
        assert_ne!(fp2, fp3);
        // Editing only the `.framework` binary must also change the fingerprint.
        std::fs::write(&fw_bin, b"fw-v2").unwrap();
        let fp4 = compute_link_fingerprint(&link, &["dylib=ext_native".to_string()], None).unwrap();
        assert_ne!(fp3, fp4);

        // An external library modified after `started_at` outside `target_dir`
        // must be rejected so concurrent external writes never poison Tier 2.
        let fake_target = tmp.path().join("target");
        std::fs::create_dir_all(&fake_target).unwrap();
        let cutoff = std::time::SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&lib_file, b"v3-bytes").unwrap();
        assert!(
            compute_link_fingerprint(
                &link,
                &["dylib=ext_native".to_string()],
                Some((&fake_target, cutoff)),
            )
            .is_err(),
            "external linked library modified after cutoff must reject link fingerprint"
        );
    }

    #[test]
    fn user_crate_named_unwind_is_hashed_while_verified_sysroot_prefix_is_excluded() {
        // 1. `collect_verified_runtime_prefixes` only trusts exact `<crate>-<hash>`
        //    stems from `target_libdir` + SDK, and rejects any collision with a
        //    non-SDK crate stem.
        let libdir = tempfile::tempdir().unwrap();
        std::fs::write(libdir.path().join("libunwind-aaaabbbbccccdddd.rlib"), b"").unwrap();
        std::fs::write(libdir.path().join("libstd-1111222233334444.rlib"), b"").unwrap();
        let sdk_stems = BTreeSet::from(["baml_native_rt-eeeeeeeeffffffff".to_string()]);
        let user_stems = BTreeSet::from(["unwind-9999888877776666".to_string()]);

        let prefixes =
            collect_verified_runtime_prefixes(libdir.path(), &sdk_stems, &user_stems).unwrap();
        assert!(prefixes.contains("unwind-aaaabbbbccccdddd"));
        assert!(prefixes.contains("baml_native_rt-eeeeeeeeffffffff"));
        assert!(!prefixes.contains("unwind-9999888877776666"));

        // Exact stem collision with a non-SDK crate must return None (`DirtyAll`).
        let colliding = BTreeSet::from(["unwind-aaaabbbbccccdddd".to_string()]);
        assert!(collect_verified_runtime_prefixes(libdir.path(), &sdk_stems, &colliding).is_none());

        // 2. Build two real archives where a connector calls a helper compiled
        //    into an archive member named `unwind-9999888877776666.unwind.cgu.0.rcgu.o`
        //    (matching a user crate with `[lib] name = "unwind"`).
        let tmp = tempfile::tempdir().unwrap();
        let compile_obj = |name: &str, src: &str| -> Vec<u8> {
            let rs = tmp.path().join(format!("{name}.rs"));
            let obj = tmp.path().join(format!("{name}.o"));
            std::fs::write(&rs, src).unwrap();
            let out = Command::new("rustc")
                .args([
                    "--crate-type=lib",
                    "--edition=2024",
                    "-C",
                    "opt-level=2",
                    "--emit=obj",
                    "-o",
                ])
                .arg(&obj)
                .arg(&rs)
                .output()
                .expect("rustc must run");
            assert!(
                out.status.success(),
                "rustc obj failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            std::fs::read(&obj).unwrap()
        };
        let build_ar = |members: &[(&str, &[u8])]| -> Vec<u8> {
            let mut ar = b"!<arch>\n".to_vec();
            for (name, data) in members {
                let name_bytes = name.as_bytes();
                let (header_name, payload_len, prefix) = if name_bytes.len() <= 16 {
                    let mut field = [b' '; 16];
                    field[..name_bytes.len()].copy_from_slice(name_bytes);
                    (field, data.len(), Vec::new())
                } else {
                    let tag = format!("#1/{}", name_bytes.len());
                    let mut field = [b' '; 16];
                    field[..tag.len()].copy_from_slice(tag.as_bytes());
                    (field, data.len() + name_bytes.len(), name_bytes.to_vec())
                };
                ar.extend_from_slice(&header_name);
                ar.extend_from_slice(format!("{:<12}", 0).as_bytes());
                ar.extend_from_slice(format!("{:<6}", 0).as_bytes());
                ar.extend_from_slice(format!("{:<6}", 0).as_bytes());
                ar.extend_from_slice(format!("{:<8}", 100644).as_bytes());
                ar.extend_from_slice(format!("{:<10}", payload_len).as_bytes());
                ar.extend_from_slice(b"`\n");
                ar.extend_from_slice(&prefix);
                ar.extend_from_slice(data);
                if payload_len % 2 == 1 {
                    ar.push(b'\n');
                }
            }
            ar
        };

        let conn_obj = compile_obj(
            "conn",
            r#"
            unsafe extern "C" { fn user_unwind_val() -> i64; }
            #[unsafe(no_mangle)]
            pub extern "C" fn conn_a() -> i64 { unsafe { user_unwind_val() } }
            "#,
        );
        let unwind_v1 = compile_obj(
            "u1",
            r#"#[unsafe(no_mangle)] pub extern "C" fn user_unwind_val() -> i64 { 11 }"#,
        );
        let unwind_v2 = compile_obj(
            "u2",
            r#"#[unsafe(no_mangle)] pub extern "C" fn user_unwind_val() -> i64 { 22 }"#,
        );

        let user_member = "unwind-9999888877776666.unwind.cgu.0.rcgu.o";
        let ar_v1 = build_ar(&[("conn.o", &conn_obj), (user_member, &unwind_v1)]);
        let ar_v2 = build_ar(&[("conn.o", &conn_obj), (user_member, &unwind_v2)]);
        let connectors = vec![("root.a".to_string(), "conn_a".to_string())];

        let h1 = hash_archive_bytes(&ar_v1, "prog", &connectors, &prefixes).unwrap();
        let h2 = hash_archive_bytes(&ar_v2, "prog", &connectors, &prefixes).unwrap();
        assert_ne!(
            h1.connectors["root.a"].closure_hash, h2.connectors["root.a"].closure_hash,
            "user crate named `unwind` must NOT be excluded by sysroot prefix filtering"
        );

        // Conversely, when the exact member prefix IS in `runtime_member_prefixes`,
        // it is treated as an opaque verified runtime member.
        let matching_prefixes = BTreeSet::from(["unwind-9999888877776666".to_string()]);
        let r1 = hash_archive_bytes(&ar_v1, "prog", &connectors, &matching_prefixes).unwrap();
        let r2 = hash_archive_bytes(&ar_v2, "prog", &connectors, &matching_prefixes).unwrap();
        assert_eq!(
            r1.connectors["root.a"].closure_hash, r2.connectors["root.a"].closure_hash,
            "verified sysroot member prefix must be excluded as opaque external symbol"
        );
    }

    #[test]
    fn save_snapshot_skips_cleanly_when_lock_is_held() {
        let tmp = tempfile::tempdir().unwrap();
        let path = snapshot_path(tmp.path(), "aarch64-apple-darwin", "release", "deadbeef");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lock_path = path.with_extension("lock");
        let holder = std::fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        if holder.try_lock().is_err() {
            return;
        }
        let mut pkgs = BTreeMap::new();
        pkgs.insert(
            "pkg".to_string(),
            PackageSymbolHashes {
                program_name: "program_a".to_string(),
                shared_features: true,
                link_fingerprint: "fp".to_string(),
                has_ctors: false,
                init_hash: String::new(),
                connectors: BTreeMap::new(),
            },
        );
        // Must return Ok(()) promptly without writing while another handle holds the lock.
        save_snapshot(
            tmp.path(),
            "aarch64-apple-darwin",
            "release",
            false,
            "cfg",
            "deadbeef",
            pkgs,
        )
        .unwrap();
        assert!(
            !path.exists(),
            "save_snapshot must not write unlocked when lock acquisition times out"
        );
        drop(holder);
    }
}
