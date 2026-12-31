//! Reads the members of an archive, for listing, reading, and extracting.

use std::{
    cell::Cell,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    rc::Rc,
};

use flate2::{
    CrcReader,
    read::{DeflateDecoder, GzDecoder},
};

use crate::{bindings::archive::Format, paths::ArchivePaths};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
    /// Devices, metadata, and the like.
    Other,
}

pub(crate) struct Member {
    pub(crate) path: PathBuf,
    /// Whether the archive has `path` in UTF-8. Otherwise, only Unix can
    /// represent it; elsewhere `path` has replacement characters.
    pub(crate) is_utf8: bool,
    /// Its place in the [`ArchivePaths`] that [`scan`] returns.
    pub(crate) node: usize,
    pub(crate) kind: Kind,
    /// How long the archive says the contents are.
    pub(crate) size: u64,
    pub(crate) mode: Option<u32>,
    pub(crate) modified_ms: Option<i64>,
    pub(crate) body: Location,
}

/// Where the contents of a member are.
#[derive(Clone, Copy)]
pub(crate) enum Location {
    /// In the decompressed tar stream.
    Tar { start: u64, len: u64 },
    /// In what the caller kept from [`scan`].
    Kept { start: usize, end: usize },
    /// In the archive itself.
    Zip {
        start: u64,
        len: u64,
        deflated: bool,
        crc: u32,
    },
}

/// What an archive may still expand to.
pub(crate) struct Allowance {
    limit: u64,
    left: u64,
}

impl Allowance {
    pub(crate) fn new(limit: u64) -> Self {
        Self { limit, left: limit }
    }

    fn take(&mut self, bytes: u64) -> Result<(), String> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| {
            format!(
                "The archive expands to more than the limit of {} bytes; raise `max_expanded_bytes`",
                self.limit
            )
        })?;
        Ok(())
    }
}

/// Takes what is read from `inner` out of `allowance`.
struct Limited<'a, R> {
    inner: R,
    allowance: &'a mut Allowance,
}

impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.allowance.take(n as u64).map_err(io::Error::other)?;
        Ok(n)
    }
}

/// Calls `visit` with each member and its contents, in archive order. Fails if
/// any name is unsafe, repeated, or in conflict with another, or if the members
/// expand to more than `limit` bytes, by their stated sizes or in fact.
pub(crate) fn scan(
    data: &[u8],
    format: Format,
    limit: u64,
    mut visit: impl FnMut(Member, &mut dyn Read) -> Result<(), String>,
) -> Result<ArchivePaths, String> {
    let mut paths = ArchivePaths::new();
    match format {
        Format::Zip => scan_zip(data, limit, &mut paths, &mut visit)?,
        Format::TarGz => scan_tar(data, limit, &mut paths, &mut visit).map_err(|e| match e {
            TarError::Io(e) => e.to_string(),
            TarError::Member(e) => e,
        })?,
    }
    Ok(paths)
}

type Visit<'a> = &'a mut dyn FnMut(Member, &mut dyn Read) -> Result<(), String>;

fn scan_zip(
    data: &[u8],
    limit: u64,
    paths: &mut ArchivePaths,
    visit: Visit<'_>,
) -> Result<(), String> {
    let mut stated = Allowance::new(limit);
    let mut expanded = Allowance::new(limit);
    let mut archive = open_zip_without_duplicates(data)?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        stated.take(file.size())?;
        let is_dir = file.is_dir();
        let (path, node) = paths.add(Path::new(file.name()), is_dir)?;
        let member = Member {
            path,
            is_utf8: true,
            node,
            kind: match file.unix_mode().unwrap_or(0) & 0o170_000 {
                _ if is_dir => Kind::Dir,
                0 | 0o100_000 => Kind::File,
                _ => Kind::Link,
            },
            size: file.size(),
            mode: file.unix_mode(),
            modified_ms: None,
            body: Location::Zip {
                start: file.data_start(),
                len: file.compressed_size(),
                // `by_index` rejects the methods this build does not support.
                deflated: file.compression() != zip::CompressionMethod::Stored,
                crc: file.crc32(),
            },
        };
        // The stated size may be wrong.
        let mut contents = Limited {
            inner: &mut file,
            allowance: &mut expanded,
        };
        visit(member, &mut contents)?;
    }
    Ok(())
}

enum TarError {
    Io(io::Error),
    Member(String),
}

impl From<io::Error> for TarError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The `tar` crate holds a member's extended headers (long names and pax
/// records) in memory, so this limits what they may expand to.
const MAX_TAR_HEADER_BYTES: u64 = 16 * 1024 * 1024;

/// Fails once `left` bytes have been read.
struct Budget<R> {
    inner: R,
    left: Rc<Cell<u64>>,
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let left = self.left.get().checked_sub(n as u64).ok_or_else(|| {
            io::Error::other(format!(
                "The tar headers of one member take up more than {MAX_TAR_HEADER_BYTES} bytes"
            ))
        })?;
        self.left.set(left);
        Ok(n)
    }
}

fn scan_tar(
    data: &[u8],
    limit: u64,
    paths: &mut ArchivePaths,
    visit: Visit<'_>,
) -> Result<(), TarError> {
    // A tar has no contents beyond the sizes it states.
    let mut allowance = Allowance::new(limit);
    // What `budget` started from, and how much of that is not for headers.
    let mut budgeted = MAX_TAR_HEADER_BYTES;
    let mut skipped = 0;
    let budget = Rc::new(Cell::new(MAX_TAR_HEADER_BYTES));
    let mut archive = tar::Archive::new(Budget {
        inner: GzDecoder::new(data),
        left: Rc::clone(&budget),
    });
    for entry in archive.entries()? {
        // Extended headers count too, or many could take forever to expand. The
        // header that every member has does not, nor the padding before it.
        let headers = (budgeted - budget.get()).saturating_sub(skipped);
        allowance
            .take(headers.saturating_sub(1024))
            .map_err(TarError::Member)?;
        budget.set(u64::MAX);
        let mut entry = entry?;
        let header = entry.header();
        let entry_type = header.entry_type();
        // Holes in a sparse member are never expanded.
        let size = if entry_type.is_gnu_sparse() {
            header.entry_size()?
        } else {
            entry.size()
        };
        allowance.take(size).map_err(TarError::Member)?;
        // Before ustar, a folder was a file whose name ends with a slash.
        let is_dir = entry_type.is_dir()
            || (entry_type.is_file()
                && header.as_ustar().is_none()
                && entry.path_bytes().ends_with(b"/"));
        let name = entry.path_bytes();
        let is_utf8 = std::str::from_utf8(&name).is_ok();
        let (path, node) = match entry.path() {
            Ok(path) => paths.add(&path, is_dir),
            Err(_) => paths.add(Path::new(&*String::from_utf8_lossy(&name)), is_dir),
        }
        .map_err(TarError::Member)?;
        let member = Member {
            path,
            is_utf8,
            node,
            kind: if is_dir {
                Kind::Dir
            } else if entry_type.is_file() {
                Kind::File
            } else if entry_type.is_symlink() || entry_type.is_hard_link() {
                Kind::Link
            } else {
                Kind::Other
            },
            size,
            mode: header.mode().ok(),
            modified_ms: header.mtime().ok().map(|seconds| {
                // Some tools mishandle files from 1970, so `tar` avoids them.
                i64::try_from(seconds.max(1))
                    .unwrap_or(i64::MAX)
                    .saturating_mul(1000)
            }),
            body: Location::Tar {
                start: entry.raw_file_position(),
                len: entry.size(),
            },
        };
        visit(member, &mut entry).map_err(TarError::Member)?;
        // Reads on to the next header, which has a budget of its own.
        if entry_type.is_gnu_sparse() {
            // A few bytes can describe any length of zeros, which reading would
            // produce one by one. The archive skips what is really there.
            skipped = size;
        } else {
            io::copy(&mut entry, &mut io::sink())?;
            skipped = 0;
        }
        budgeted = skipped.saturating_add(MAX_TAR_HEADER_BYTES);
        budget.set(budgeted);
    }
    Ok(())
}

/// Reads the contents of members again after [`scan`], in archive order.
/// Unlike the archive crates' readers this can be held while awaiting.
pub(crate) struct Bodies<'a> {
    data: &'a [u8],
    kept: &'a [u8],
    tar: GzDecoder<&'a [u8]>,
    tar_position: u64,
    allowance: Allowance,
    current: Body<'a>,
}

enum Body<'a> {
    None,
    /// How many bytes are left.
    Tar(u64),
    Kept(&'a [u8]),
    Stored(CrcReader<&'a [u8]>, u32),
    Deflated(CrcReader<DeflateDecoder<&'a [u8]>>, u32),
}

impl<'a> Bodies<'a> {
    pub(crate) fn new(data: &'a [u8], kept: &'a [u8], limit: u64) -> Self {
        Self {
            data,
            kept,
            tar: GzDecoder::new(data),
            tar_position: 0,
            allowance: Allowance::new(limit),
            current: Body::None,
        }
    }

    pub(crate) fn start(&mut self, body: Location) -> io::Result<()> {
        self.current = match body {
            Location::Tar { start, len } => {
                let skip = start
                    .checked_sub(self.tar_position)
                    .ok_or_else(|| io::Error::other("archive members are out of order"))?;
                if io::copy(&mut self.tar.by_ref().take(skip), &mut io::sink())? != skip {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.tar_position = start;
                Body::Tar(len)
            }
            Location::Kept { start, end } => Body::Kept(&self.kept[start..end]),
            Location::Zip {
                start,
                len,
                deflated,
                crc,
            } => {
                let range = || {
                    let start = usize::try_from(start).ok()?;
                    let end = start.checked_add(usize::try_from(len).ok()?)?;
                    self.data.get(start..end)
                };
                let bytes = range().ok_or(io::ErrorKind::UnexpectedEof)?;
                if deflated {
                    Body::Deflated(CrcReader::new(DeflateDecoder::new(bytes)), crc)
                } else {
                    Body::Stored(CrcReader::new(bytes), crc)
                }
            }
        };
        Ok(())
    }

    /// Fills `buf` as far as the current member goes; 0 at its end.
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            let rest = &mut buf[filled..];
            let n = match &mut self.current {
                Body::None => 0,
                Body::Tar(left) => {
                    let n = self.tar.by_ref().take(*left).read(rest)?;
                    if n == 0 && *left > 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    *left -= n as u64;
                    self.tar_position += n as u64;
                    n
                }
                Body::Kept(bytes) => bytes.read(rest)?,
                Body::Stored(reader, crc) => read_checked(reader, *crc, rest)?,
                Body::Deflated(reader, crc) => read_checked(reader, *crc, rest)?,
            };
            if n == 0 {
                break;
            }
            self.allowance.take(n as u64).map_err(io::Error::other)?;
            filled += n;
        }
        Ok(filled)
    }
}

fn read_checked(reader: &mut CrcReader<impl Read>, crc: u32, buf: &mut [u8]) -> io::Result<usize> {
    let n = reader.read(buf)?;
    if n == 0 && reader.crc().sum() != crc {
        return Err(io::Error::other("Invalid checksum"));
    }
    Ok(n)
}

/// Appends all of `reader` to `out`. What a small archive expands to can be
/// more than fits in memory, which must not abort the program.
pub(crate) fn append(reader: &mut dyn Read, out: &mut Vec<u8>) -> Result<(), String> {
    const CHUNK: usize = 64 * 1024;
    loop {
        out.try_reserve(CHUNK)
            .map_err(|_| "The archived file does not fit in memory".to_owned())?;
        // Never reads past the memory just reserved.
        let n = reader
            .take(CHUNK as u64)
            .read_to_end(out)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
    }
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
