#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
};
#[cfg(not(target_family = "wasm"))]
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use crate::bindings::{OwnedThrow, archive::Format, errors::Io};

pub struct Natives;

#[cfg(not(target_family = "wasm"))]
struct BlockingFuture<T> {
    state: Arc<Mutex<(Option<T>, Option<Waker>)>>,
}

#[cfg(not(target_family = "wasm"))]
impl<T: Send + 'static> BlockingFuture<T> {
    fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let state: Arc<Mutex<(Option<T>, Option<Waker>)>> = Arc::new(Mutex::new((None, None)));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            let result = work();
            let waker = {
                let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                guard.0 = Some(result);
                guard.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Self { state }
    }
}

#[cfg(not(target_family = "wasm"))]
impl<T> Future for BlockingFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(val) = guard.0.take() {
            Poll::Ready(val)
        } else {
            guard.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

fn io_err(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl crate::bindings::archive::Rust for Natives {
    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        #[cfg(not(target_family = "wasm"))]
        {
            BlockingFuture::spawn(move || {
                let suffix = format.as_str();
                let dest = PathBuf::from(destination);
                std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                if std::fs::symlink_metadata(&dest)
                    .map_err(|e| e.to_string())?
                    .file_type()
                    .is_symlink()
                    || std::fs::read_dir(&dest)
                        .map_err(|e| e.to_string())?
                        .next()
                        .is_some()
                {
                    return Err(
                        "Archive destination must be an empty directory, not a symlink".to_owned(),
                    );
                }
                extract_archive(&data, suffix, &dest)
            })
            .await
            .map_err(io_err)
        }
        #[cfg(target_family = "wasm")]
        {
            extract_archive_host(&data, format.as_str(), &destination).await
        }
    }

    #[cfg_attr(target_family = "wasm", allow(clippy::unused_async_trait_impl))]
    async fn read_file(
        data: Vec<u8>,
        format: Format,
        name: String,
    ) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        #[cfg(not(target_family = "wasm"))]
        {
            BlockingFuture::spawn(move || read_archive_file(&data, format.as_str(), &name))
                .await
                .map_err(io_err)
        }
        #[cfg(target_family = "wasm")]
        {
            read_archive_file(&data, format.as_str(), &name).map_err(io_err)
        }
    }

    #[cfg_attr(target_family = "wasm", allow(clippy::unused_async_trait_impl))]
    async fn entries(data: Vec<u8>, format: Format) -> Result<Vec<String>, OwnedThrow<Io::Owned>> {
        #[cfg(not(target_family = "wasm"))]
        {
            BlockingFuture::spawn(move || archive_entries(&data, format.as_str()))
                .await
                .map_err(io_err)
        }
        #[cfg(target_family = "wasm")]
        {
            archive_entries(&data, format.as_str()).map_err(io_err)
        }
    }
}

fn path_string(path: impl AsRef<Path>) -> Result<String, String> {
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

fn zip_is_regular(mode: Option<u32>) -> bool {
    matches!(mode.unwrap_or(0) & 0o170_000, 0 | 0o100_000)
}

/// Hard cap on cumulative path-bookkeeping memory in Wasm so archives with
/// deeply nested paths cannot exhaust linear memory during validation.
#[cfg(target_family = "wasm")]
const WASM_MAX_PATH_METADATA_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathNodeKind {
    ImplicitDir,
    ExplicitDir,
    File,
}

struct PathNode {
    kind: PathNodeKind,
    children: HashMap<String, usize>,
}

/// Shared component trie for archive path validation.
///
/// Storing each path component once at its tree level avoids quadratic
/// ancestor-prefix memory growth on deeply nested archives and lets Wasm
/// enforce a strict metadata byte budget across `extract`, `read_file`, and
/// `entries`.
struct ArchivePaths {
    nodes: Vec<PathNode>,
    #[cfg(target_family = "wasm")]
    metadata_bytes: usize,
}

impl Default for ArchivePaths {
    fn default() -> Self {
        Self {
            nodes: vec![PathNode {
                kind: PathNodeKind::ImplicitDir,
                children: HashMap::new(),
            }],
            #[cfg(target_family = "wasm")]
            metadata_bytes: 0,
        }
    }
}

/// Rejects duplicate names and file/directory conflicts, including implicit parents.
fn unique_archive_path(
    path: &Path,
    is_directory: bool,
    seen: &mut ArchivePaths,
) -> Result<PathBuf, String> {
    let normalized = archive_path(path)?;
    let mut parts: Vec<&str> = Vec::new();
    for comp in normalized.components() {
        if let Component::Normal(os) = comp {
            let s = os
                .to_str()
                .ok_or_else(|| "Path is not valid UTF-8".to_owned())?;
            parts.push(s);
        }
    }

    let mut cur = 0usize;
    let last_idx = parts.len().saturating_sub(1);
    for (idx, part) in parts.iter().enumerate() {
        if seen.nodes[cur].kind == PathNodeKind::File {
            return Err(format!("Conflicting archive path: {}", path.display()));
        }
        if let Some(&next) = seen.nodes[cur].children.get(*part) {
            cur = next;
        } else {
            #[cfg(target_family = "wasm")]
            {
                let added = part.len().saturating_add(64);
                let next_bytes = seen.metadata_bytes.saturating_add(added);
                if next_bytes > WASM_MAX_PATH_METADATA_BYTES {
                    return Err(format!(
                        "Archive path metadata exceeds the {WASM_MAX_PATH_METADATA_BYTES}-byte Wasm limit"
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
                kind: init_kind,
                children: HashMap::new(),
            });
            seen.nodes[cur].children.insert((*part).to_owned(), new_idx);
            if idx == last_idx {
                return Ok(normalized);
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
            Ok(normalized)
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn extract_archive(data: &[u8], format: &str, dest: &Path) -> Result<(), String> {
    let mut seen = ArchivePaths::default();
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let path = unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)?;
            let out = dest.join(path);
            if file.is_dir() {
                std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            } else if zip_is_regular(file.unix_mode()) {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut output = std::fs::File::create(&out).map_err(|e| e.to_string())?;
                std::io::copy(&mut file, &mut output).map_err(|e| e.to_string())?;
                #[cfg(unix)]
                if let Some(mode) = file.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))
                        .map_err(|e| e.to_string())?;
                }
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let path = unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )?;
            let out = dest.join(path);
            if entry.header().entry_type().is_dir() {
                std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                entry.unpack(out).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

#[cfg(target_family = "wasm")]
enum HostFsErr {
    NotFound(String),
    Other(OwnedThrow<Io::Owned>),
}

#[cfg(target_family = "wasm")]
async fn host_fs_call_classified(kind: u32, req: &[u8]) -> Result<Vec<u8>, HostFsErr> {
    use baml_native_rt::host::{self, Status, fs_proto};

    let Some(mut op) = host::fs_op(kind, req) else {
        return Err(HostFsErr::Other(OwnedThrow::Panic(
            crate::bindings::OwnedPanic::HostUnavailable(
                crate::bindings::panics::HostUnavailable::Owned {
                    resource: "filesystem".to_string(),
                    message:
                        "baml.archive.extract is not available without a host filesystem provider"
                            .to_string(),
                },
            ),
        )));
    };
    let Some(msg) = op.next_message().await else {
        return Err(HostFsErr::Other(io_err(
            "Archive extract: host closed operation".to_owned(),
        )));
    };
    match msg.status {
        Status::End => Ok(msg.data),
        Status::Error | Status::Timeout | Status::Data => {
            let (code, detail) = fs_proto::decode_error(&msg.data);
            if code == fs_proto::ERR_UNSUPPORTED {
                Err(HostFsErr::Other(OwnedThrow::Panic(
                    crate::bindings::OwnedPanic::HostUnavailable(
                        crate::bindings::panics::HostUnavailable::Owned {
                            resource: "filesystem".to_string(),
                            message: detail,
                        },
                    ),
                )))
            } else if code == fs_proto::ERR_NOT_FOUND {
                Err(HostFsErr::NotFound(detail))
            } else {
                Err(HostFsErr::Other(io_err(detail)))
            }
        }
    }
}

#[cfg(target_family = "wasm")]
async fn host_fs_call(kind: u32, req: &[u8]) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
    match host_fs_call_classified(kind, req).await {
        Ok(data) => Ok(data),
        Err(HostFsErr::NotFound(detail)) => Err(io_err(detail)),
        Err(HostFsErr::Other(err)) => Err(err),
    }
}

#[cfg(target_family = "wasm")]
fn is_windows_style_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.starts_with(b"\\\\") || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// Normalizes an extraction destination so preflight (`mkdir`/`lstat`/`readdir`)
/// and extraction writes target the exact same path, rejecting empty paths and
/// stripping trailing path separators (which would force `lstat` on Linux/POSIX
/// to traverse a trailing-slash symlink) without collapsing filesystem roots or
/// stripping literal trailing backslashes on POSIX paths.
#[cfg(target_family = "wasm")]
fn normalize_extract_dest(dest: &str) -> Result<String, OwnedThrow<Io::Owned>> {
    if dest.is_empty() {
        return Err(io_err(
            "Archive destination path cannot be empty".to_owned(),
        ));
    }
    if is_windows_style_path(dest) {
        let trimmed = dest.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            Ok("\\".to_owned())
        } else if trimmed.len() == 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && dest.len() > 2
        {
            Ok(format!("{trimmed}/"))
        } else {
            Ok(trimmed.to_owned())
        }
    } else {
        let trimmed = dest.trim_end_matches('/');
        if trimmed.is_empty() {
            Ok("/".to_owned())
        } else {
            Ok(trimmed.to_owned())
        }
    }
}

/// Writes an extracted file only if no host-equivalent entry already exists at
/// `path`, preventing case-insensitive filesystems from silently overwriting an
/// earlier member (e.g. `Report.txt` vs `report.txt`) while preserving distinct
/// entries on case-sensitive destinations.
#[cfg(target_family = "wasm")]
async fn host_write_extracted_file(path: &str, bytes: &[u8]) -> Result<(), OwnedThrow<Io::Owned>> {
    use baml_native_rt::host::fs_proto;

    let mut stat_req = Vec::with_capacity(5 + path.len());
    fs_proto::push_str(&mut stat_req, path);
    stat_req.push(0); // lstat
    match host_fs_call_classified(fs_proto::STAT, &stat_req).await {
        Ok(_) => {
            return Err(io_err(format!(
                "Archive member `{path}` conflicts with an already-extracted entry on this filesystem"
            )));
        }
        Err(HostFsErr::NotFound(_)) => {}
        Err(HostFsErr::Other(err)) => return Err(err),
    }

    let mut wreq = Vec::with_capacity(8 + path.len() + bytes.len());
    fs_proto::push_str(&mut wreq, path);
    fs_proto::push_bytes(&mut wreq, bytes);
    host_fs_call(fs_proto::WRITE_FILE, &wreq).await?;
    Ok(())
}

#[cfg(target_family = "wasm")]
async fn host_mkdir_all(path: &str) -> Result<(), OwnedThrow<Io::Owned>> {
    use baml_native_rt::host::fs_proto;
    let mut req = Vec::with_capacity(5 + path.len());
    fs_proto::push_str(&mut req, path);
    req.push(1); // recursive
    host_fs_call(fs_proto::MKDIR, &req).await?;
    Ok(())
}

#[cfg(target_family = "wasm")]
fn join_posix(dest: &str, rel: &Path) -> Result<String, String> {
    let rel_str = path_string(rel)?.replace('\\', "/");
    let base = if is_windows_style_path(dest) {
        dest.trim_end_matches(['/', '\\'])
    } else {
        dest.trim_end_matches('/')
    };
    if base.is_empty() {
        Ok(format!("/{rel_str}"))
    } else {
        Ok(format!("{base}/{rel_str}"))
    }
}

#[cfg(target_family = "wasm")]
enum WasmExtracted {
    Dir(String),
    File(String, Vec<u8>, Option<u32>),
}

/// Hard cap on total expanded archive bytes processed in Wasm linear memory
/// so zip/gzip bombs fail cleanly with an `Io` error instead of exhausting
/// Wasm memory.
#[cfg(target_family = "wasm")]
const WASM_MAX_EXPANDED_BYTES: usize = 64 * 1024 * 1024;

/// Erroring byte-limit wrapper placed between `GzDecoder` and `tar::Archive`
/// on Wasm so oversized TAR headers/extended metadata fail before `tar`
/// allocates unbounded memory.
#[cfg(target_family = "wasm")]
struct LimitedReader<R> {
    inner: R,
    remaining: usize,
}

#[cfg(target_family = "wasm")]
impl<R> LimitedReader<R> {
    const fn new(inner: R, limit: usize) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }
}

#[cfg(target_family = "wasm")]
impl<R: Read> Read for LimitedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let to_read = buf.len().min(self.remaining.saturating_add(1));
        let n = self.inner.read(&mut buf[..to_read])?;
        if n > self.remaining {
            self.remaining = 0;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Archive decoded size exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                ),
            ));
        }
        self.remaining -= n;
        Ok(n)
    }
}

#[cfg(target_family = "wasm")]
async fn extract_archive_host(
    data: &[u8],
    format: &str,
    dest: &str,
) -> Result<(), OwnedThrow<Io::Owned>> {
    use baml_native_rt::host::fs_proto;

    let dest = normalize_extract_dest(dest)?;
    let dest = dest.as_str();

    host_mkdir_all(dest).await?;

    // Reject non-directory destinations (including symlinks, regular files, or truncated stat).
    let mut stat_req = Vec::with_capacity(5 + dest.len());
    fs_proto::push_str(&mut stat_req, dest);
    stat_req.push(0); // lstat (do not follow symlinks)
    let stat_data = host_fs_call(fs_proto::STAT, &stat_req).await?;
    if stat_data.first().copied() != Some(fs_proto::KIND_DIR) {
        return Err(io_err(
            "Archive destination must be an empty directory, not a symlink".to_owned(),
        ));
    }

    // Reject non-empty destinations or truncated directory listings.
    let mut rd_req = Vec::with_capacity(4 + dest.len());
    fs_proto::push_str(&mut rd_req, dest);
    let rd_data = host_fs_call(fs_proto::READ_DIR, &rd_req).await?;
    let mut cur = rd_data.as_slice();
    if fs_proto::read_u32(&mut cur) != Some(0) {
        return Err(io_err(
            "Archive destination must be an empty directory, not a symlink".to_owned(),
        ));
    }

    // Pass 1: validate all archive entry paths (and declared sizes) before
    // writing anything to `dest`, so invalid paths fail atomically.
    let mut seen = ArchivePaths::default();
    let mut zip_archive: Option<zip::ZipArchive<Cursor<&[u8]>>> = None;
    let mut zip_entries: Vec<(usize, String, bool, Option<u32>)> = Vec::new();
    let mut plan: Vec<WasmExtracted> = Vec::new();

    if format == "zip" {
        let mut archive =
            zip::ZipArchive::new(Cursor::new(data)).map_err(|e| io_err(e.to_string()))?;
        let mut declared_total: u64 = 0;
        for i in 0..archive.len() {
            let file = archive.by_index(i).map_err(|e| io_err(e.to_string()))?;
            let rel = unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)
                .map_err(io_err)?;
            let out = join_posix(dest, &rel).map_err(io_err)?;
            if file.is_dir() {
                zip_entries.push((i, out, true, None));
            } else if zip_is_regular(file.unix_mode()) {
                declared_total = declared_total.saturating_add(file.size());
                if declared_total > WASM_MAX_EXPANDED_BYTES as u64 {
                    return Err(io_err(format!(
                        "Archive expanded size exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                    )));
                }
                zip_entries.push((i, out, false, file.unix_mode().map(|m| m & 0o777)));
            }
        }
        zip_archive = Some(archive);
    } else {
        let decoder = LimitedReader::new(
            flate2::read::GzDecoder::new(Cursor::new(data)),
            WASM_MAX_EXPANDED_BYTES,
        );
        let mut archive = tar::Archive::new(decoder);
        let mut total_expanded: usize = 0;
        for entry in archive.entries().map_err(|e| io_err(e.to_string()))? {
            let mut entry = entry.map_err(|e| io_err(e.to_string()))?;
            let rel = unique_archive_path(
                &entry.path().map_err(|e| io_err(e.to_string()))?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )
            .map_err(io_err)?;
            let out = join_posix(dest, &rel).map_err(io_err)?;
            if entry.header().entry_type().is_dir() {
                plan.push(WasmExtracted::Dir(out));
            } else if entry.header().entry_type().is_file() {
                let mode = entry.header().mode().ok().map(|m| m & 0o777);
                let remaining = WASM_MAX_EXPANDED_BYTES.saturating_sub(total_expanded);
                let mut bytes = Vec::new();
                entry
                    .by_ref()
                    .take(remaining as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| io_err(e.to_string()))?;
                if bytes.len() > remaining {
                    return Err(io_err(format!(
                        "Archive expanded size exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                    )));
                }
                total_expanded += bytes.len();
                plan.push(WasmExtracted::File(out, bytes, mode));
            }
        }
    }

    if let Some(mut archive) = zip_archive {
        // Reuse the parsed ZIP archive across both passes while still buffering
        // only one entry at a time (dropping the entry borrow before each await).
        let mut total_expanded: usize = 0;
        for (idx, path, is_dir, mode) in zip_entries {
            if is_dir {
                host_mkdir_all(&path).await?;
                continue;
            }
            let remaining = WASM_MAX_EXPANDED_BYTES.saturating_sub(total_expanded);
            let bytes = {
                let file = archive.by_index(idx).map_err(|e| io_err(e.to_string()))?;
                let mut buf = Vec::new();
                file.take(remaining as u64 + 1)
                    .read_to_end(&mut buf)
                    .map_err(|e| io_err(e.to_string()))?;
                if buf.len() > remaining {
                    return Err(io_err(format!(
                        "Archive expanded size exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                    )));
                }
                buf
            };
            total_expanded += bytes.len();
            if let Some((parent, _)) = path.rsplit_once('/') {
                if !parent.is_empty() {
                    host_mkdir_all(parent).await?;
                }
            }
            host_write_extracted_file(&path, &bytes).await?;
            if let Some(m) = mode {
                let mut creq = Vec::with_capacity(8 + path.len());
                fs_proto::push_str(&mut creq, &path);
                creq.extend_from_slice(&m.to_le_bytes());
                let _ = host_fs_call(fs_proto::CHMOD, &creq).await;
            }
        }
        return Ok(());
    }

    for item in plan {
        match item {
            WasmExtracted::Dir(path) => host_mkdir_all(&path).await?,
            WasmExtracted::File(path, bytes, mode) => {
                if let Some((parent, _)) = path.rsplit_once('/') {
                    if !parent.is_empty() {
                        host_mkdir_all(parent).await?;
                    }
                }
                host_write_extracted_file(&path, &bytes).await?;
                if let Some(m) = mode {
                    let mut creq = Vec::with_capacity(8 + path.len());
                    fs_proto::push_str(&mut creq, &path);
                    creq.extend_from_slice(&m.to_le_bytes());
                    let _ = host_fs_call(fs_proto::CHMOD, &creq).await;
                }
            }
        }
    }
    Ok(())
}

fn read_archive_file(data: &[u8], format: &str, name: &str) -> Result<Vec<u8>, String> {
    let wanted = archive_path(Path::new(name))?;
    let mut bytes = Vec::new();
    let mut seen = ArchivePaths::default();
    let mut found = false;
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            if unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)? == wanted
                && !file.is_dir()
                && zip_is_regular(file.unix_mode())
            {
                #[cfg(target_family = "wasm")]
                {
                    if file.size() > WASM_MAX_EXPANDED_BYTES as u64 {
                        return Err(format!(
                            "Archive file exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                        ));
                    }
                    file.by_ref()
                        .take(WASM_MAX_EXPANDED_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| e.to_string())?;
                    if bytes.len() > WASM_MAX_EXPANDED_BYTES {
                        return Err(format!(
                            "Archive file exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                        ));
                    }
                }
                #[cfg(not(target_family = "wasm"))]
                file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                found = true;
            }
        }
    } else {
        #[cfg(target_family = "wasm")]
        let mut archive = tar::Archive::new(LimitedReader::new(
            flate2::read::GzDecoder::new(Cursor::new(data)),
            WASM_MAX_EXPANDED_BYTES,
        ));
        #[cfg(not(target_family = "wasm"))]
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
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
    let mut seen = ArchivePaths::default();
    let mut paths = Vec::new();
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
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
        #[cfg(target_family = "wasm")]
        let mut archive = tar::Archive::new(LimitedReader::new(
            flate2::read::GzDecoder::new(Cursor::new(data)),
            WASM_MAX_EXPANDED_BYTES,
        ));
        #[cfg(not(target_family = "wasm"))]
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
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
