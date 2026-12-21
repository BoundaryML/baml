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

/// Schema version for on-disk symbol-hash snapshots. Bump whenever the hashing
/// algorithm changes so stale snapshots are ignored safely.
const SCHEMA_VERSION: u32 = 2;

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
    /// Per-package connector hashes, keyed by the package's repo-relative path
    /// (with `/` separators; `""` when the package root is the repository root).
    pub(crate) packages: BTreeMap<String, PackageSymbolHashes>,
}

/// Compiled symbol-closure hashes for one BAML package inside an archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PackageSymbolHashes {
    /// Name of the program archive (`program_<id>`) this snapshot was read from.
    pub(crate) program_name: String,
    /// Whether the archive contained any non-empty global constructor sections.
    pub(crate) has_ctors: bool,
    /// SHA-256 hex digest of all global constructor closures in the archive.
    pub(crate) init_hash: String,
    /// Per-connector hashes, keyed by canonical BAML item path within the
    /// package (e.g. `"root.parse_uuid"`, `"root.Counter.inc"`).
    pub(crate) connectors: BTreeMap<String, ConnectorHash>,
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
/// profile, and strictness. Returns `None` on miss or any mismatch.
pub(crate) fn load_snapshot(
    home: &Path,
    triple: &str,
    profile: &str,
    strict: bool,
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
    {
        return None;
    }
    Some(snap)
}

/// Atomically persist or merge `packages` into the snapshot file for `commit_sha`.
pub(crate) fn save_snapshot(
    home: &Path,
    triple: &str,
    profile: &str,
    strict: bool,
    commit_sha: &str,
    packages: BTreeMap<String, PackageSymbolHashes>,
) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let path = snapshot_path(home, triple, profile, commit_sha);
    let mut snap = load_snapshot(home, triple, profile, strict, commit_sha).unwrap_or_else(|| {
        SymbolHashSnapshot {
            schema_version: SCHEMA_VERSION,
            baml_version: baml_version::CANONICAL_VERSION.to_owned(),
            rust_version: RUST_VERSION.to_owned(),
            target_triple: triple.to_owned(),
            rust_profile: profile.to_owned(),
            strict,
            packages: BTreeMap::new(),
        }
    });
    for (pkg_key, hashes) in packages {
        snap.packages.insert(pkg_key, hashes);
    }
    let json = serde_json::to_string_pretty(&snap)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    baml_rust_workspace::write_file_if_changed_atomic(&path, &json)
        .with_context(|| format!("cannot write {}", path.display()))?;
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
pub(crate) fn hash_staticlib_connectors(
    archive_path: &Path,
    program_name: &str,
    connectors: &[(String, String)],
) -> Result<PackageSymbolHashes> {
    let bytes = std::fs::read(archive_path)
        .with_context(|| format!("cannot read archive {}", archive_path.display()))?;
    hash_archive_bytes(&bytes, program_name, connectors)
}

/// Parse staticlib bytes in memory and hash the requested connectors.
pub(crate) fn hash_archive_bytes(
    bytes: &[u8],
    program_name: &str,
    connectors: &[(String, String)],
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

    let index = ArchiveIndex::build(&members);
    let (has_ctors, init_hash) = index.hash_constructors();

    let mut hashed = BTreeMap::new();
    for (item_path, c_symbol) in connectors {
        let Some(&(member_idx, sym_idx)) = index.globals.get(c_symbol.as_str()) else {
            bail!("connector symbol `{c_symbol}` for `{item_path}` not found in archive");
        };
        let (closure_hash, writable_statics) =
            index.hash_root(GraphNode::Symbol(member_idx, sym_idx));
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
    fn build(members: &'a [ParsedMember<'data>]) -> Self {
        let mut globals: HashMap<String, (usize, SymbolIndex, bool)> = HashMap::new();
        for (m_idx, member) in members.iter().enumerate() {
            // Rust sysroot crates (`std`, `core`, `alloc`, `panic_unwind`, ...)
            // and BAML's own `baml_native_rt` runtime crate are pinned by
            // `(baml_version, rust_version)` and are never edited by users.
            // Treating them as opaque external symbols avoids traversing libstd
            // internals and prevents `std::panicking::PANIC_COUNT` (reached by
            // every connector's `catch_unwind` wrapper) from falsely coupling
            // unrelated user functions via `writable_statics`.
            if is_toolchain_runtime_member(&member.name) {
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

    fn hash_constructors(&self) -> (bool, String) {
        let mut ctors: Vec<(String, String)> = Vec::new();
        for (m_idx, member) in self.members.iter().enumerate() {
            for section in member.file.sections() {
                let Ok(name) = section.name() else {
                    continue;
                };
                if is_constructor_section(name) && section.size() > 0 {
                    let (sec_hash, _) = self.hash_root(GraphNode::Section(m_idx, section.index()));
                    // Hash `(section_name, closure_hash)` without `member.name`
                    // so recompiling an unrelated function in the same crate
                    // (which changes the CGU filename hash) does not perturb
                    // `init_hash` when the constructor itself did not change.
                    ctors.push((name.to_owned(), sec_hash));
                }
            }
        }
        if ctors.is_empty() {
            return (false, String::new());
        }
        ctors.sort();
        let mut hasher = Sha256::new();
        hasher.update(b"baml-ctors-v1\0");
        for (sec_name, sec_hash) in ctors {
            hasher.update(sec_name.as_bytes());
            hasher.update([0]);
            hasher.update(sec_hash.as_bytes());
            hasher.update([0]);
        }
        (true, hex::encode(hasher.finalize()))
    }

    fn hash_root(&self, root: GraphNode) -> (String, BTreeSet<String>) {
        let mut hasher = Sha256::new();
        hasher.update(b"baml-sym-closure-v1\0");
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
                        writable_statics.insert(writable_static_key(
                            member,
                            sec_idx,
                            Some((sym_idx, start)),
                        ));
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
                    );
                }
                GraphNode::Section(m_idx, sec_idx) => {
                    let member = &self.members[m_idx];
                    let Ok(section) = member.file.section_by_index(sec_idx) else {
                        hasher.update(b"MISSING-SEC\0");
                        continue;
                    };
                    if is_writable_static(&section) {
                        writable_statics.insert(writable_static_key(member, sec_idx, None));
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
                    );
                }
            }
        }

        (hex::encode(hasher.finalize()), writable_statics)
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
    ) {
        let Ok(section) = member.file.section_by_index(sec_idx) else {
            hasher.update(b"ERR-SEC\0");
            return;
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
                            let target_node = GraphNode::Symbol(m_idx, target_sym_idx);
                            let id = intern_node(target_node, visited, stack);
                            hasher.update(b"INT\0");
                            hasher.update(id.to_le_bytes());
                            hasher.update(reloc.addend().to_le_bytes());
                            // If a non-zero addend lands outside `target_sym`'s
                            // inferred span (e.g. Mach-O local symbol + offset
                            // into a merged constant section), also resolve the
                            // target at the effective section offset.
                            if reloc.addend() != 0
                                && let Some((sym_start, sym_end)) =
                                    member.symbol_span(target_sec_idx, target_sym_idx)
                                && let Some(effective) =
                                    sym_start.checked_add_signed(reloc.addend())
                                && (effective < sym_start || effective >= sym_end)
                            {
                                let extra = resolve_section_target(
                                    member,
                                    m_idx,
                                    target_sec_idx,
                                    i64::try_from(effective).unwrap_or(i64::MAX),
                                );
                                let extra_id = intern_node(extra, visited, stack);
                                hasher.update(b"INT-OFF\0");
                                hasher.update(extra_id.to_le_bytes());
                            }
                        }
                    } else if let Ok(raw_name) = target_sym.name() {
                        let norm = normalize_symbol_name(member.format, raw_name);
                        if let Some(&(other_m, other_s)) = self.globals.get(&norm) {
                            let id =
                                intern_node(GraphNode::Symbol(other_m, other_s), visited, stack);
                            hasher.update(b"ARC\0");
                            hasher.update(id.to_le_bytes());
                            hasher.update(reloc.addend().to_le_bytes());
                            if reloc.addend() != 0 {
                                let other_member = &self.members[other_m];
                                if let Ok(other_sym) = other_member.file.symbol_by_index(other_s)
                                    && let Some(other_sec) = other_sym.section_index()
                                    && let Some((sym_start, sym_end)) =
                                        other_member.symbol_span(other_sec, other_s)
                                    && let Some(effective) =
                                        sym_start.checked_add_signed(reloc.addend())
                                    && (effective < sym_start || effective >= sym_end)
                                {
                                    let extra = resolve_section_target(
                                        other_member,
                                        other_m,
                                        other_sec,
                                        i64::try_from(effective).unwrap_or(i64::MAX),
                                    );
                                    let extra_id = intern_node(extra, visited, stack);
                                    hasher.update(b"ARC-OFF\0");
                                    hasher.update(extra_id.to_le_bytes());
                                }
                            }
                        } else {
                            // External symbol (libc / BAML runtime / OS lib).
                            hasher.update(b"EXT\0");
                            hasher.update(norm.as_bytes());
                            hasher.update([0]);
                            hasher.update(reloc.addend().to_le_bytes());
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
                    hasher.update(b"ABS\0");
                    hasher.update(reloc.addend().to_le_bytes());
                }
                _ => {
                    hasher.update(b"OTHER-TGT\0");
                    hasher.update(reloc.addend().to_le_bytes());
                }
            }
        }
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

fn is_toolchain_runtime_member(member_name: &str) -> bool {
    let Some((crate_name, _)) = member_name.split_once('-') else {
        return false;
    };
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
}
