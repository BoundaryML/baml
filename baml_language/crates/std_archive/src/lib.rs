#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(any(target_family = "wasm", test))]
mod web;

#[cfg(not(target_family = "wasm"))]
type Platform = os::Os;
#[cfg(target_family = "wasm")]
type Platform = web::Web;

use std::{
    collections::HashMap,
    ffi::OsString,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
};

use crate::bindings::{OwnedThrow, archive::Format, errors::Io};

pub struct Natives;

trait ArchivePlatform {
    /// Optional cap on cumulative path-trie metadata memory.
    const MAX_PATH_METADATA_BYTES: Option<usize>;
    /// Optional cap on total expanded bytes read into memory.
    const MAX_EXPANDED_BYTES: Option<usize>;

    type TarReader<'a>: Read + 'a;

    fn tar_reader(data: &[u8]) -> Self::TarReader<'_>;

    async fn run_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T;

    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>>;
}

pub(crate) fn io_err(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl crate::bindings::archive::Rust for Natives {
    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        Platform::extract(data, format, destination).await
    }

    async fn read_file(
        data: Vec<u8>,
        format: Format,
        name: String,
    ) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        Platform::run_blocking(move || read_archive_file(&data, format.as_str(), &name))
            .await
            .map_err(io_err)
    }

    async fn entries(data: Vec<u8>, format: Format) -> Result<Vec<String>, OwnedThrow<Io::Owned>> {
        Platform::run_blocking(move || archive_entries(&data, format.as_str()))
            .await
            .map_err(io_err)
    }
}

pub(crate) fn path_string(path: impl AsRef<Path>) -> Result<String, String> {
    path.as_ref()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "Path is not valid UTF-8".to_owned())
}

fn archive_path(path: &Path) -> Result<PathBuf, String> {
    let text = path.to_string_lossy();
    if text.contains('\\') || text.as_bytes().get(1) == Some(&b':') {
        return Err(format!("Unsafe archive path: {}", path.display()));
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => result.push(part),
            Component::CurDir => {}
            _ => return Err(format!("Unsafe archive path: {}", path.display())),
        }
    }
    Ok(result)
}

pub(crate) fn zip_is_regular(mode: Option<u32>) -> bool {
    matches!(mode.unwrap_or(0) & 0o170_000, 0 | 0o100_000)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathNodeKind {
    ImplicitDir,
    ExplicitDir,
    File,
}

struct PathNode {
    parent: Option<usize>,
    name: OsString,
    kind: PathNodeKind,
    children: HashMap<OsString, usize>,
}

/// Shared component trie for archive path validation.
///
/// Storing each path component once at its tree level avoids quadratic
/// ancestor-prefix memory growth on deeply nested archives, preserves lossless
/// `OsString` keys for native TAR paths, and enforces an optional metadata byte
/// budget across `extract`, `read_file`, and `entries` while reconstructing
/// joined output paths lazily from node IDs.
pub(crate) struct ArchivePaths {
    nodes: Vec<PathNode>,
    metadata_bytes: usize,
    metadata_limit: Option<usize>,
}

impl ArchivePaths {
    pub(crate) fn new(metadata_limit: Option<usize>) -> Self {
        Self {
            nodes: vec![PathNode {
                parent: None,
                name: OsString::new(),
                kind: PathNodeKind::ImplicitDir,
                children: HashMap::new(),
            }],
            metadata_bytes: 0,
            metadata_limit,
        }
    }

    #[cfg_attr(not(any(target_family = "wasm", test)), allow(dead_code))]
    pub(crate) fn components_of(&self, node_id: usize) -> Result<Vec<&str>, String> {
        let mut parts: Vec<&str> = Vec::new();
        let mut cur = node_id;
        while let Some(parent) = self.nodes[cur].parent {
            let s = self.nodes[cur]
                .name
                .to_str()
                .ok_or_else(|| "Path is not valid UTF-8".to_owned())?;
            parts.push(s);
            cur = parent;
        }
        parts.reverse();
        Ok(parts)
    }
}

/// Rejects duplicate names and file/directory conflicts, including implicit parents.
/// Returns `(normalized_path, trie_node_id)`.
pub(crate) fn unique_archive_path_with_node(
    path: &Path,
    is_directory: bool,
    seen: &mut ArchivePaths,
) -> Result<(PathBuf, usize), String> {
    let normalized = archive_path(path)?;
    let mut parts: Vec<OsString> = Vec::new();
    for comp in normalized.components() {
        if let Component::Normal(os) = comp {
            parts.push(os.to_os_string());
        }
    }

    let mut cur = 0usize;
    let last_idx = parts.len().saturating_sub(1);
    for (idx, part) in parts.into_iter().enumerate() {
        if seen.nodes[cur].kind == PathNodeKind::File {
            return Err(format!("Conflicting archive path: {}", path.display()));
        }
        if let Some(&next) = seen.nodes[cur].children.get(&part) {
            cur = next;
        } else {
            if let Some(limit) = seen.metadata_limit {
                let added = part.as_encoded_bytes().len().saturating_add(64);
                let next_bytes = seen.metadata_bytes.saturating_add(added);
                if next_bytes > limit {
                    return Err(format!(
                        "Archive path metadata exceeds the {limit}-byte Wasm limit"
                    ));
                }
                seen.metadata_bytes = next_bytes;
            }
            let new_idx = seen.nodes.len();
            let init_kind = if idx == last_idx {
                if is_directory {
                    PathNodeKind::ExplicitDir
                } else {
                    PathNodeKind::File
                }
            } else {
                PathNodeKind::ImplicitDir
            };
            seen.nodes.push(PathNode {
                parent: Some(cur),
                name: part.clone(),
                kind: init_kind,
                children: HashMap::new(),
            });
            seen.nodes[cur].children.insert(part, new_idx);
            if idx == last_idx {
                return Ok((normalized, new_idx));
            }
            cur = new_idx;
        }
    }

    // Reached an existing node (including root node `0` when `parts.is_empty()`).
    match seen.nodes[cur].kind {
        PathNodeKind::ExplicitDir | PathNodeKind::File => {
            Err(format!("Duplicate archive path: {}", path.display()))
        }
        PathNodeKind::ImplicitDir => {
            if !is_directory {
                return Err(format!("Conflicting archive path: {}", path.display()));
            }
            seen.nodes[cur].kind = PathNodeKind::ExplicitDir;
            Ok((normalized, cur))
        }
    }
}

/// Rejects duplicate names and file/directory conflicts, including implicit parents.
pub(crate) fn unique_archive_path(
    path: &Path,
    is_directory: bool,
    seen: &mut ArchivePaths,
) -> Result<PathBuf, String> {
    unique_archive_path_with_node(path, is_directory, seen).map(|(p, _)| p)
}

/// Opens a ZIP archive and rejects archives where `zip::ZipArchive` silently
/// dropped one or more colliding central-directory records (including Unicode
/// Path `0x7075` overrides, prepended-stub archives, trailing-byte archives,
/// and archives with trailing decoy EOCD records).
///
/// `zip::ZipArchive::new` reads `M` contiguous central-directory file headers
/// starting at `archive.central_directory_start()` and inserts them into an
/// insertion-ordered `IndexMap` keyed by name (`archive.len() == N <= M`).
/// When `M == N`, entry `i` sits at the exact offset of the `i`-th contiguous
/// CDFH record. When `M > N`, the last record `R_{M-1}` survives at some index
/// `j < N < M` with `central_header_start() > expected_pos_j`, so verifying
/// every entry's `central_header_start()` against the contiguous CDFH offsets
/// directly from `archive.central_directory_start()` is exact and always agrees
/// with whichever EOCD (ZIP32 or ZIP64) `zip` itself accepted.
pub(crate) fn open_zip_without_duplicates(
    data: &[u8],
) -> Result<zip::ZipArchive<Cursor<&[u8]>>, String> {
    const CDFH_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
    const CDFH_FIXED_LEN: usize = 46;

    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    let mut expected_pos = usize::try_from(archive.central_directory_start())
        .map_err(|_| "Archive central directory offset out of range".to_owned())?;

    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|e| e.to_string())?;
        if entry.central_header_start() != expected_pos as u64 {
            return Err("Archive contains duplicate entries".to_owned());
        }
        let sig_end = expected_pos
            .checked_add(4)
            .ok_or_else(|| "Archive central directory header overflow".to_owned())?;
        if data.get(expected_pos..sig_end) != Some(&CDFH_SIG) {
            return Err("Archive central directory header could not be verified".to_owned());
        }
        let read_u16 = |off: usize| -> Result<usize, String> {
            let start = expected_pos
                .checked_add(off)
                .ok_or_else(|| "Archive central directory header overflow".to_owned())?;
            let end = start
                .checked_add(2)
                .ok_or_else(|| "Archive central directory header overflow".to_owned())?;
            let bytes: [u8; 2] = data
                .get(start..end)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| "Archive central directory header truncated".to_owned())?;
            Ok(usize::from(u16::from_le_bytes(bytes)))
        };
        let name_len = read_u16(28)?;
        let extra_len = read_u16(30)?;
        let comment_len = read_u16(32)?;
        expected_pos = expected_pos
            .checked_add(CDFH_FIXED_LEN)
            .and_then(|n| n.checked_add(name_len))
            .and_then(|n| n.checked_add(extra_len))
            .and_then(|n| n.checked_add(comment_len))
            .ok_or_else(|| "Archive central directory header overflow".to_owned())?;
    }
    Ok(archive)
}

fn read_zip_entry_bounded(
    file: &mut zip::read::ZipFile<'_>,
    limit: Option<usize>,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if let Some(max_bytes) = limit {
        if file.size() > max_bytes as u64 {
            return Err(format!(
                "Archive file exceeds the {max_bytes}-byte Wasm limit"
            ));
        }
        file.by_ref()
            .take(max_bytes as u64 + 1)
            .read_to_end(out)
            .map_err(|e| e.to_string())?;
        if out.len() > max_bytes {
            return Err(format!(
                "Archive file exceeds the {max_bytes}-byte Wasm limit"
            ));
        }
    } else {
        file.read_to_end(out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_archive_file(data: &[u8], format: &str, name: &str) -> Result<Vec<u8>, String> {
    let wanted = archive_path(Path::new(name))?;
    let mut bytes = Vec::new();
    let mut seen = ArchivePaths::new(Platform::MAX_PATH_METADATA_BYTES);
    let mut found = false;
    if format == "zip" {
        let mut archive = open_zip_without_duplicates(data)?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            if unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)? == wanted
                && !file.is_dir()
                && zip_is_regular(file.unix_mode())
            {
                read_zip_entry_bounded(&mut file, Platform::MAX_EXPANDED_BYTES, &mut bytes)?;
                found = true;
            }
        }
    } else {
        let mut archive = tar::Archive::new(Platform::tar_reader(data));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            if unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )? == wanted
                && entry.header().entry_type().is_file()
            {
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                found = true;
            }
        }
    }
    if found {
        Ok(bytes)
    } else {
        Err(format!("Archive does not contain file {name}"))
    }
}

fn archive_entries(data: &[u8], format: &str) -> Result<Vec<String>, String> {
    let mut seen = ArchivePaths::new(Platform::MAX_PATH_METADATA_BYTES);
    let mut paths = Vec::new();
    if format == "zip" {
        let mut archive = open_zip_without_duplicates(data)?;
        for i in 0..archive.len() {
            let entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let path = unique_archive_path(Path::new(entry.name()), entry.is_dir(), &mut seen)?;
            if !entry.is_dir() {
                if !zip_is_regular(entry.unix_mode()) {
                    return Err("Unsafe archive link".to_owned());
                }
                paths.push(path_string(path)?.replace('\\', "/"));
            }
        }
    } else {
        let mut archive = tar::Archive::new(Platform::tar_reader(data));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )?;
            let kind = entry.header().entry_type();
            if kind.is_symlink() || kind.is_hard_link() {
                return Err("Unsafe archive link".to_owned());
            }
            if kind.is_file() {
                paths.push(path_string(path)?.replace('\\', "/"));
            }
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, body) in entries {
                w.start_file(*name, opts).unwrap();
                w.write_all(body).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn rejects_duplicate_zip_even_with_trailing_decoy_eocd() {
        let valid = make_zip(&[("a.txt", b"one"), ("b.txt", b"two")]);
        assert!(open_zip_without_duplicates(&valid).is_ok());

        // Craft a valid-looking ZIP with two identical "a.txt" central directory
        // entries by patching the second entry's filename from "b.txt" to "a.txt"
        // (both local header and central directory).
        let mut dup = valid;
        for i in 0..dup.len().saturating_sub(5) {
            if &dup[i..i + 5] == b"b.txt" {
                dup[i..i + 5].copy_from_slice(b"a.txt");
            }
        }
        // Append a trailing decoy EOCD claiming 0 entries on mismatched disk
        // (disk_number=1, disk_with_cd=0) so `zip` rejects it and falls back
        // to the real EOCD containing the duplicate.
        let mut decoy = [0u8; 22];
        decoy[0..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        decoy[4..6].copy_from_slice(&1u16.to_le_bytes());
        decoy[6..8].copy_from_slice(&0u16.to_le_bytes());
        dup.extend_from_slice(&decoy);

        let err = open_zip_without_duplicates(&dup).unwrap_err();
        assert!(
            err.contains("duplicate"),
            "expected duplicate error, got: {err}"
        );
    }
}
