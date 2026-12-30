/// Extracts tar.gz or zip, rejecting path traversal and conflicting normalized paths; ignores archive links.
/// The destination must be an empty directory and cannot itself be a symlink. It is created if missing.
/// The whole archive is checked before any of it is written.
/// Files keep their permission bits, and those from a tar.gz their modification times.
/// The destination may be partially populated on failure; use a staging directory and rename to publish.
//rust:async
rust "std_archive" function extract(
    data: uint8array,
    format: "tar.gz" | "zip",
    destination: string,
) -> void throws root.errors.Io

/// Reads a named file without writing to disk; validates paths throughout the archive to reject ambiguity.
//rust:async
rust "std_archive" function read_file(
    data: uint8array,
    format: "tar.gz" | "zip",
    name: string,
) -> uint8array throws root.errors.Io

/// Validate a complete release archive before writing files. Links are rejected.
/// Returns normalized relative file names separated by `/` on every platform.
//rust:async
rust "std_archive" function entries(data: uint8array, format: "tar.gz" | "zip") -> string[]
    throws root.errors.Io
