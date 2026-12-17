#![cfg_attr(not(target_family = "wasm"), allow(dead_code))]

use std::{
    io::{Cursor, Read},
    path::Path,
    task::{Context, Poll, Waker},
};

use baml_native_rt::host::{self, FsHandle, HostOp, Message, Status, fs_proto};

use crate::{
    ArchivePaths, ArchivePlatform,
    bindings::{OwnedThrow, archive::Format, errors::Io},
    io_err, open_zip_without_duplicates, path_string, unique_archive_path_with_node,
    zip_is_regular,
};

/// Hard cap on cumulative path-bookkeeping memory in Wasm so archives with
/// deeply nested paths cannot exhaust linear memory during validation.
const WASM_MAX_PATH_METADATA_BYTES: usize = 4 * 1024 * 1024;

/// Hard cap on total expanded archive bytes processed in Wasm linear memory
/// so zip/gzip bombs fail cleanly with an `Io` error instead of exhausting
/// Wasm memory.
const WASM_MAX_EXPANDED_BYTES: usize = 64 * 1024 * 1024;

pub(crate) struct Web;

impl ArchivePlatform for Web {
    const MAX_PATH_METADATA_BYTES: Option<usize> = Some(WASM_MAX_PATH_METADATA_BYTES);
    const MAX_EXPANDED_BYTES: Option<usize> = Some(WASM_MAX_EXPANDED_BYTES);
    type TarReader<'a> = LimitedReader<flate2::read::GzDecoder<Cursor<&'a [u8]>>>;

    fn tar_reader(data: &[u8]) -> Self::TarReader<'_> {
        LimitedReader::new(
            flate2::read::GzDecoder::new(Cursor::new(data)),
            WASM_MAX_EXPANDED_BYTES,
        )
    }

    fn run_blocking<T: Send + 'static>(
        work: impl FnOnce() -> T + Send + 'static,
    ) -> impl std::future::Future<Output = T> {
        std::future::ready(work())
    }

    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        extract_archive_host(&data, format.as_str(), &destination).await
    }
}

/// Erroring byte-limit wrapper placed between `GzDecoder` and `tar::Archive`
/// on Wasm so oversized TAR headers/extended metadata fail before `tar`
/// allocates unbounded memory.
pub(crate) struct LimitedReader<R> {
    inner: R,
    remaining: usize,
}

impl<R> LimitedReader<R> {
    const fn new(inner: R, limit: usize) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }
}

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

enum HostFsErr {
    NotFound(String),
    Other(OwnedThrow<Io::Owned>),
}

async fn host_fs_call_classified(kind: u32, req: &[u8]) -> Result<Vec<u8>, HostFsErr> {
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

async fn host_fs_call(kind: u32, req: &[u8]) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
    match host_fs_call_classified(kind, req).await {
        Ok(data) => Ok(data),
        Err(HostFsErr::NotFound(detail)) => Err(io_err(detail)),
        Err(HostFsErr::Other(err)) => Err(err),
    }
}

fn is_windows_style_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.starts_with(b"\\\\") || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// Normalizes an extraction destination so preflight (`mkdir`/`lstat`/`readdir`)
/// and extraction writes target the exact same path, rejecting empty paths and
/// stripping trailing path separators (which would force `lstat` on Linux/POSIX
/// to traverse a trailing-slash symlink) without collapsing filesystem roots or
/// stripping literal trailing backslashes on POSIX paths.
fn normalize_extract_dest(dest: &str) -> Result<String, OwnedThrow<Io::Owned>> {
    if dest.is_empty() {
        return Err(io_err(
            "Archive destination path cannot be empty".to_owned(),
        ));
    }
    if is_windows_style_path(dest) {
        if dest.len() == 2 && dest.as_bytes()[0].is_ascii_alphabetic() && dest.as_bytes()[1] == b':'
        {
            return Err(io_err(format!(
                "Archive destination `{dest}` must not be a bare drive-relative path"
            )));
        }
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

fn materialize_joined(paths: &ArchivePaths, dest: &str, node_id: usize) -> Result<String, String> {
    let parts = paths.components_of(node_id)?;
    let base = if is_windows_style_path(dest) {
        dest.trim_end_matches(['/', '\\'])
    } else {
        dest.trim_end_matches('/')
    };
    if parts.is_empty() {
        return Ok(if base.is_empty() {
            "/".to_owned()
        } else {
            base.to_owned()
        });
    }
    let rel = parts.join("/");
    if base.is_empty() {
        Ok(format!("/{rel}"))
    } else {
        Ok(format!("{base}/{rel}"))
    }
}

/// Creates an extracted file exclusively (`OPEN_CREATE_NEW`: `O_CREAT | O_EXCL`,
/// plus `O_NOFOLLOW` where supported) so neither a concurrent symlink/file race
/// (CWE-367) nor a case-insensitive archive collision (`Report.txt` vs
/// `report.txt`) can overwrite an existing file or escape through a symlink.
async fn host_write_extracted_file(path: &str, bytes: &[u8]) -> Result<(), OwnedThrow<Io::Owned>> {
    /// RAII guard for the pending `OPEN` host op: if extraction is cancelled
    /// after the host queues `Status::End` (carrying the new handle) but before
    /// the future polls and installs `HandleGuard`, `Drop` drains the queued
    /// reply and closes the handle so it cannot leak.
    struct PendingOpenGuard(Option<HostOp>);
    impl Drop for PendingOpenGuard {
        fn drop(&mut self) {
            let Some(mut op) = self.0.take() else {
                return;
            };
            if let Poll::Ready(Some(Message {
                status: Status::End,
                data,
            })) = op.poll_message(&mut Context::from_waker(Waker::noop()))
            {
                let mut cur = data.as_slice();
                if let Some(h) = fs_proto::read_u32(&mut cur).filter(|&h| h != 0) {
                    host::fs_close_handle(h);
                }
            }
        }
    }

    struct HandleGuard(Option<FsHandle>);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if let Some(h) = self.0.take() {
                host::fs_close_handle(h);
            }
        }
    }

    let mut open_req = Vec::with_capacity(8 + path.len());
    fs_proto::push_str(&mut open_req, path);
    let flags = fs_proto::OPEN_WRITE | fs_proto::OPEN_CREATE_NEW;
    open_req.extend_from_slice(&flags.to_le_bytes());
    let Some(open_op) = host::fs_op(fs_proto::OPEN, &open_req) else {
        return Err(OwnedThrow::Panic(
            crate::bindings::OwnedPanic::HostUnavailable(
                crate::bindings::panics::HostUnavailable::Owned {
                    resource: "filesystem".to_string(),
                    message:
                        "baml.archive.extract is not available without a host filesystem provider"
                            .to_string(),
                },
            ),
        ));
    };
    let mut pending = PendingOpenGuard(Some(open_op));
    let open_msg = std::future::poll_fn(|cx| {
        let Some(op) = pending.0.as_mut() else {
            return Poll::Ready(None);
        };
        op.poll_message(cx)
    })
    .await;
    pending.0 = None;
    let Some(open_msg) = open_msg else {
        return Err(io_err(
            "Archive extract: host closed OPEN operation".to_owned(),
        ));
    };
    let open_data = match open_msg.status {
        Status::End => open_msg.data,
        Status::Error | Status::Timeout | Status::Data => {
            let (code, detail) = fs_proto::decode_error(&open_msg.data);
            if code == fs_proto::ERR_UNSUPPORTED {
                return Err(OwnedThrow::Panic(
                    crate::bindings::OwnedPanic::HostUnavailable(
                        crate::bindings::panics::HostUnavailable::Owned {
                            resource: "filesystem".to_string(),
                            message: detail,
                        },
                    ),
                ));
            }
            return Err(io_err(detail));
        }
    };
    let mut cur = open_data.as_slice();
    let handle = fs_proto::read_u32(&mut cur)
        .filter(|&h| h != 0)
        .ok_or_else(|| io_err("Archive extract: host returned invalid file handle".to_owned()))?;
    let mut guard = HandleGuard(Some(handle));

    let mut written = 0usize;
    while written < bytes.len() {
        let chunk = &bytes[written..];
        let mut wreq = Vec::with_capacity(8 + chunk.len());
        wreq.extend_from_slice(&handle.to_le_bytes());
        fs_proto::push_bytes(&mut wreq, chunk);
        let resp = host_fs_call(fs_proto::FILE_WRITE, &wreq).await?;
        let mut rcur = resp.as_slice();
        let raw_n = fs_proto::read_u64(&mut rcur)
            .ok_or_else(|| io_err("Archive extract: truncated write response".to_owned()))?;
        let n = usize::try_from(raw_n)
            .map_err(|_| io_err("Archive extract: write length overflow".to_owned()))?;
        if n == 0 {
            return Err(io_err(format!("Archive extract: short write on `{path}`")));
        }
        written += n;
    }

    match host_fs_call_classified(fs_proto::FILE_CLOSE, &handle.to_le_bytes()).await {
        Ok(_) => {
            guard.0 = None;
            Ok(())
        }
        Err(HostFsErr::Other(OwnedThrow::Panic(crate::bindings::OwnedPanic::HostUnavailable(
            _,
        )))) => {
            // Custom host without `FILE_CLOSE`: let `HandleGuard` release the handle.
            Ok(())
        }
        Err(HostFsErr::NotFound(msg)) => {
            guard.0 = None;
            Err(io_err(msg))
        }
        Err(HostFsErr::Other(err)) => {
            guard.0 = None;
            Err(err)
        }
    }
}

async fn host_mkdir_all(path: &str) -> Result<(), OwnedThrow<Io::Owned>> {
    let mut req = Vec::with_capacity(5 + path.len());
    fs_proto::push_str(&mut req, path);
    req.push(1); // recursive
    host_fs_call(fs_proto::MKDIR, &req).await?;
    Ok(())
}

enum WasmExtracted {
    Dir(usize),
    File(usize, Vec<u8>, Option<u32>),
}

async fn extract_archive_host(
    data: &[u8],
    format: &str,
    dest: &str,
) -> Result<(), OwnedThrow<Io::Owned>> {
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
    // writing anything to `dest`, so invalid paths fail atomically. Store trie
    // node IDs rather than full joined destination paths to avoid repeating
    // destination prefixes in memory for archives with many members.
    let mut seen = ArchivePaths::new(Web::MAX_PATH_METADATA_BYTES);
    let mut zip_archive: Option<zip::ZipArchive<Cursor<&[u8]>>> = None;
    let mut zip_entries: Vec<(usize, usize, bool, Option<u32>)> = Vec::new();
    let mut plan: Vec<WasmExtracted> = Vec::new();

    if format == "zip" {
        let mut archive = open_zip_without_duplicates(data).map_err(io_err)?;
        let mut declared_total: u64 = 0;
        for i in 0..archive.len() {
            let file = archive.by_index(i).map_err(|e| io_err(e.to_string()))?;
            let (rel, node_id) =
                unique_archive_path_with_node(Path::new(file.name()), file.is_dir(), &mut seen)
                    .map_err(io_err)?;
            let _ = path_string(&rel).map_err(io_err)?;
            if file.is_dir() {
                zip_entries.push((i, node_id, true, None));
            } else if zip_is_regular(file.unix_mode()) {
                declared_total = declared_total.saturating_add(file.size());
                if declared_total > WASM_MAX_EXPANDED_BYTES as u64 {
                    return Err(io_err(format!(
                        "Archive expanded size exceeds the {WASM_MAX_EXPANDED_BYTES}-byte Wasm limit"
                    )));
                }
                zip_entries.push((i, node_id, false, file.unix_mode().map(|m| m & 0o777)));
            }
        }
        zip_archive = Some(archive);
    } else {
        let mut archive = tar::Archive::new(Web::tar_reader(data));
        let mut total_expanded: usize = 0;
        for entry in archive.entries().map_err(|e| io_err(e.to_string()))? {
            let mut entry = entry.map_err(|e| io_err(e.to_string()))?;
            let (rel, node_id) = unique_archive_path_with_node(
                &entry.path().map_err(|e| io_err(e.to_string()))?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )
            .map_err(io_err)?;
            let _ = path_string(&rel).map_err(io_err)?;
            if entry.header().entry_type().is_dir() {
                plan.push(WasmExtracted::Dir(node_id));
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
                plan.push(WasmExtracted::File(node_id, bytes, mode));
            }
        }
    }

    if let Some(mut archive) = zip_archive {
        // Reuse the parsed ZIP archive across both passes while still buffering
        // only one entry at a time (dropping the entry borrow before each await).
        let mut total_expanded: usize = 0;
        for (idx, node_id, is_dir, mode) in zip_entries {
            let path = materialize_joined(&seen, dest, node_id).map_err(io_err)?;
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
            if let Some((parent, _)) = path.rsplit_once('/')
                && !parent.is_empty()
            {
                host_mkdir_all(parent).await?;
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
            WasmExtracted::Dir(node_id) => {
                let path = materialize_joined(&seen, dest, node_id).map_err(io_err)?;
                host_mkdir_all(&path).await?;
            }
            WasmExtracted::File(node_id, bytes, mode) => {
                let path = materialize_joined(&seen, dest, node_id).map_err(io_err)?;
                if let Some((parent, _)) = path.rsplit_once('/')
                    && !parent.is_empty()
                {
                    host_mkdir_all(parent).await?;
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
