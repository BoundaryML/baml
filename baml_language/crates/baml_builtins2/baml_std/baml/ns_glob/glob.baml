/// Options for `Glob.scan`.
class ScanOptions {
    /// Working directory to resolve relative patterns from.
    cwd: string?,
    /// Include dotfiles (hidden files starting with `.`).
    dot: bool?,
    /// Return absolute paths instead of relative paths.
    absolute: bool?,
    /// Follow symbolic links when scanning.
    follow_symlinks: bool?,
    /// Throw an error if a broken symbolic link is encountered.
    throw_error_on_broken_symlink: bool?,
    /// Only return files, not directories.
    only_files: bool?,
}

/// A compiled glob pattern. Create one with `baml.glob.new(pattern)`.
rust "std_glob" class Glob {
    /// Scans the filesystem and returns all paths matching this glob pattern.
    /// Pass a `string` start path or a `ScanOptions` object for more control.
    //baml:effects FsRead
    //rust:async
    rust function scan(self, start: string | ScanOptions) -> string[] throws root.errors.Io

    /// Returns `true` if `path` matches this glob pattern.
    ///
    /// Pure pattern matching against the already-compiled pattern — it touches
    /// no filesystem, so there is nothing for it to throw.
    //baml:effects none
    //rust:async
    rust function matches(self, path: string) -> bool throws never
}

/// Compiles a glob `pattern` and returns a `Glob` object for scanning or matching.
///
/// # Throws
///
/// - `ParseError` if `pattern` is not a well-formed glob.
//baml:effects none
//rust:async
rust "std_glob" function new(pattern: string) -> Glob throws root.errors.ParseError
