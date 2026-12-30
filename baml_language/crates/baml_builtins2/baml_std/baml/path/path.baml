/// Joins path components using the host's path rules. An absolute component resets the preceding path.
//rust:async
rust "std_core" function join(parts: string[]) -> string throws never

/// Returns the parent directory, or null at a root.
//rust:async
rust "std_core" function parent(path: string) -> string? throws never

/// Whether the path is absolute on this host.
//rust:async
rust "std_core" function is_absolute(path: string) -> bool throws never

/// Expands a leading ~/ and resolves relative paths against base (or the program's working directory).
/// The path does not have to exist. A relative base is resolved against the working directory.
/// Uses the host's absolute-path rules without resolving symlinks. On Unix, `..`
/// is retained so paths through symlinks keep their meaning, even for new files.
///
/// # Panics
///
/// - `baml.panics.HostUnavailable` if the working directory is needed and the host has no filesystem (e.g. in a browser).
function absolute(path: string, base: string? = null) -> string throws root.errors.Io {
    _absolute(path, base)
}

/// (internal) Native path resolution.
//rust:async
rust "std_core" function _absolute(path: string, base: string?) -> string throws root.errors.Io
