/// Extracts tar.gz or zip, rejecting path traversal and conflicting normalized paths; ignores archive links.
/// The destination must be an empty directory and cannot itself be a symlink. It is created if missing.
/// The whole archive is checked before any of it is written.
/// Files keep their permission bits, and those from a tar.gz their modification times.
///
/// All files together may expand to at most `max_expanded_bytes` (4 GiB by default), so that a small
/// archive cannot fill the disk. A larger archive throws `Io`: before writing if it states its size, and
/// otherwise on reaching the limit.
///
/// The destination may be partially populated on failure; use a staging directory and rename to publish.
function extract(
    data: uint8array,
    format: "tar.gz" | "zip",
    destination: string,
    max_expanded_bytes: int = 4294967296,
) -> void throws root.errors.Io {
    _extract(data, format, destination, max_expanded_bytes)
}

/// (internal)
//rust:async
rust "std_archive" function _extract(
    data: uint8array,
    format: "tar.gz" | "zip",
    destination: string,
    max_expanded_bytes: int,
) -> void throws root.errors.Io

/// Reads a named file without writing to disk; validates paths throughout the archive to reject ambiguity.
/// Throws `Io` if all files in the archive expand to more than `max_expanded_bytes` (4 GiB by default), going
/// by the sizes a ZIP states for its other files, or if this file does not fit in memory.
function read_file(
    data: uint8array,
    format: "tar.gz" | "zip",
    name: string,
    max_expanded_bytes: int = 4294967296,
) -> uint8array throws root.errors.Io {
    _read_file(data, format, name, max_expanded_bytes)
}

/// (internal)
//rust:async
rust "std_archive" function _read_file(
    data: uint8array,
    format: "tar.gz" | "zip",
    name: string,
    max_expanded_bytes: int,
) -> uint8array throws root.errors.Io

/// Validate a complete release archive before writing files. Links are rejected.
/// Returns normalized relative file names separated by `/` on every platform.
/// Throws `Io` if the files expand to more than `max_expanded_bytes` (4 GiB by default), by a ZIP's stated sizes.
function entries(
    data: uint8array,
    format: "tar.gz" | "zip",
    max_expanded_bytes: int = 4294967296,
) -> string[] throws root.errors.Io {
    _entries(data, format, max_expanded_bytes)
}

/// (internal)
//rust:async
rust "std_archive" function _entries(
    data: uint8array,
    format: "tar.gz" | "zip",
    max_expanded_bytes: int,
) -> string[] throws root.errors.Io
