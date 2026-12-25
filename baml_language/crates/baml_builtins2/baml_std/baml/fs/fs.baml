/// A handle to an open file. Use `baml.fs.open` to obtain one.
///
/// Read and write operations on a closed handle throw `Io`. `text()`
/// additionally throws `ParseError` when the remaining bytes are not valid
/// UTF-8.
rust "std_fs" class File {
    /// Reads the entire remaining file contents as a UTF-8 string.
    ///
    /// # Throws
    ///
    /// - `Io` if an I/O error occurs while reading (for example, the file is closed).
    /// - `ParseError` if the remaining bytes are not valid UTF-8.
    function text(self) -> string throws root.errors.Io | root.errors.ParseError {
        self.upcast<root.io.Read>().text()
    }

    /// Reads the entire remaining file contents as raw bytes.
    ///
    /// # Throws
    ///
    /// - `Io` if an I/O error occurs while reading (for example, the file is closed).
    function bytes(self) -> uint8array throws root.errors.Io {
        self.upcast<root.io.Read>().bytes()
    }

    /// (internal) The Rust implementation of `read`.
    //baml:effects FsRead
    //rust:async
    rust function _read(self, limit: int) -> uint8array? throws root.errors.Io

    /// (internal) The Rust implementation of `bytes`.
    //baml:effects FsRead
    //rust:async
    rust function _bytes(self) -> uint8array throws root.errors.Io

    implements root.io.Read {
        /// Reads up to `limit` bytes from the file.
        /// Returns `null` if the end of the file has already been reached.
        ///
        /// # Throws
        ///
        /// - `Io` if an I/O error occurs while reading (for example, the file is closed).
        function read(self, limit: int) -> uint8array? throws root.errors.Io {
            self._read(limit)
        }

        // The default reads in chunks and joins them one at a time, which
        // copies what it has read so far for every chunk.
        function bytes(self) -> uint8array throws root.errors.Io {
            self._bytes()
        }
    }

    /// Closes the file handle, flushing any pending writes.
    /// Closing is an idempotent operation: calling `close()` multiple times is safe.
    ///
    /// # Throws
    ///
    /// - `Io` if an I/O error occurs while closing.
    //baml:effects FsWrite
    //rust:async
    rust function close(self) -> null throws root.errors.Io

    /// Moves the file cursor. `whence` is `"start"`, `"current"`, or `"end"`. Returns the new cursor position in bytes.
    ///
    /// Throws `InvalidArgument` if `offset` is negative when paired with
    /// `whence="start"` (the underlying syscall takes an unsigned offset).
    //baml:effects FsWrite
    //rust:async
    rust function seek_from(self, whence: "start" | "current" | "end", offset: int) -> int
        throws root.errors.Io | root.errors.InvalidArgument

    /// Forces written data to disk. Returns once the OS reports it is stored, so
    /// it survives a power loss. Skips metadata that isn't needed to read the data
    /// back, such as the modification time; use `sync_all` to include it.
    ///
    /// # Throws
    ///
    /// - `Io` if the data cannot be synced (for example, the file is closed).
    //baml:effects FsWrite
    //rust:async
    rust function sync_data(self) -> void throws root.errors.Io

    /// Forces written data and all file metadata to disk.
    ///
    /// # Throws
    ///
    /// - `Io` if the file cannot be synced (for example, the file is closed).
    //baml:effects FsWrite
    //rust:async
    rust function sync_all(self) -> void throws root.errors.Io

    /// Sets the file's length to `len` bytes. Data past `len` is removed; a longer
    /// `len` pads the file with zero bytes. The cursor does not move.
    ///
    /// On Windows, a file opened with `"a"` cannot be truncated; use `"r+"`.
    ///
    /// # Throws
    ///
    /// - `Io` if the length cannot be changed (for example, the file is closed or
    ///   was opened read-only).
    /// - `InvalidArgument` if `len` is negative.
    //baml:effects FsWrite
    //rust:async
    rust function truncate(self, len: int) -> void
        throws root.errors.Io | root.errors.InvalidArgument

    /// (internal) The Rust implementation of `write_some`.
    //baml:effects FsWrite
    //rust:async
    rust function _write_some(self, data: uint8array) -> int throws root.errors.Io

    /// (internal) The Rust implementation of `flush`.
    //baml:effects FsWrite
    //rust:async
    rust function _flush(self) -> void throws root.errors.Io

    implements root.io.Write {
        /// Writes as much of `data` as the handle accepts and settles it with
        /// the OS before returning, so a rejected write is reported here
        /// rather than deferred to a later call. An unbuffered file handle,
        /// matching `std::fs::File` / `os.File` / `FileOutputStream`.
        ///
        /// # Throws
        ///
        /// - `Io` if the bytes cannot be written (for example, the file is
        ///   closed or was opened read-only).
        function write_some(self, data: uint8array) -> int throws root.errors.Io {
            self._write_some(data)
        }

        function flush(self) -> void throws root.errors.Io {
            self._flush()
        }
    }

    /// Writes all of `data` to the file at the current cursor position.
    /// Returns the encoded byte count.
    ///
    /// # Throws
    ///
    /// - `Io` if the data cannot be written (for example, the file is closed
    ///   or was opened read-only).
    function write(self, data: string | uint8array) -> int throws root.errors.Io {
        self.upcast<root.io.Write>().write(data)
    }
}

/// Opens the file at `path` with the given `mode`.
///
/// Mode values: `"r"` (read), `"r+"` (read/write), `"w"` (write/truncate),
/// `"w+"` (read/write/truncate), `"a"` (append), `"a+"` (read/append),
/// `"x"` (create for writing), `"x+"` (create for read/write). The `"x"` modes
/// throw `Io` if `path` already exists.
//baml:effects FsRead FsWrite
//rust:async
rust "std_fs" function open(path: string, mode: "r" | "r+" | "w" | "w+" | "a" | "a+" | "x" | "x+") -> File
    throws root.errors.Io | root.errors.InvalidArgument

/// Returns `true` if a file or directory exists at `path`.
//baml:effects FsRead
//rust:async
rust "std_fs" function exists(path: string) -> bool throws root.errors.Io

/// Removes the file at `path`. Throws `Io` if the file does not exist or cannot be deleted.
///
/// This handles regular files only. To delete a directory use `remove_dir`
/// (empty directories) or `remove_dir_all` (directory trees).
//baml:effects FsWrite
//rust:async
rust "std_fs" function remove(path: string) -> null throws root.errors.Io

/// Returns the size of the file at `path` in bytes.
//baml:effects FsRead
//rust:async
rust "std_fs" function size(path: string) -> int throws root.errors.Io

/// Reads the entire contents of the file at `path` as a UTF-8 string.
/// Throws `ParseError` if the file's bytes are not valid UTF-8.
//baml:effects FsRead
//rust:async
rust "std_fs" function read(path: string) -> string throws root.errors.Io | root.errors.ParseError

/// Writes `content` to the file at `path`, creating or truncating it. Returns the number of bytes written.
function write(path: string, content: string) -> int throws root.errors.Io {
    write_bytes(path, content.to_utf8())
}

/// Writes raw bytes `content` to the file at `path`, creating or truncating it. Returns the number of bytes written.
//baml:effects FsWrite
//rust:async
rust "std_fs" function write_bytes(path: string, content: uint8array) -> int throws root.errors.Io

/// A single entry returned by `read_dir`.
class DirEntry {
    name: string,
    is_dir: bool,
    is_file: bool,
    is_symlink: bool,
}

/// Options for `mkdir`.
class MkdirOptions {
    /// If `true`, creates all missing parent directories (like `mkdir -p`).
    recursive: bool,
}

/// Returns an array of directory entries for the directory at `path`.
//baml:effects FsRead
//rust:async
rust "std_fs" function read_dir(path: string) -> DirEntry[] throws root.errors.Io

/// Creates the directory at `path`. Pass `MkdirOptions { recursive: true }` to create parent directories.
//baml:effects FsWrite
//rust:async
rust "std_fs" function mkdir(path: string, options: MkdirOptions) -> null throws root.errors.Io

/// Removes the empty directory at `path`. Throws `Io` if `path` is not a
/// directory, is not empty, or does not exist. Mirrors Bun's `fs.promises.rmdir`.
//baml:effects FsWrite
//rust:async
rust "std_fs" function remove_dir(path: string) -> null throws root.errors.Io

/// Recursively removes the directory at `path` and all of its contents.
/// Idempotent: returns successfully if `path` does not exist. Like Bun's
/// `fs.promises.rm(path, { recursive: true, force: true })` for directory trees
/// and missing paths — but, unlike `rm -rf`, it targets directories only and
/// throws `Io` if `path` is a regular file.
//baml:effects FsWrite
//rust:async
rust "std_fs" function remove_dir_all(path: string) -> null throws root.errors.Io

/// Changes the permissions of the file at `path` to `mode`.
///
/// `mode` is the POSIX (unix) mode octal permissions value:
/// a numeric bitmask typically using three octal digits `0oUGO` (permissions for user/group/other)
/// Where each octal digit represents bit flags:
/// - `0o4` = read
/// - `0o2` = write
/// - `0o1` = execute
///
/// An optional fourth leading digit carries the setuid (`0o4000`), setgid
/// (`0o2000`), and sticky (`0o1000`) bits on platforms where these are supported.
/// `mode` must therefore be in `0 ..= 0o7777`; anything outside that range throws
/// `InvalidArgument` rather than being silently masked down to it.
///
/// On Windows there is no mode as a file is either writable or read-only.
/// Only the owner-write bit (`0o200`) has any effect: setting it clears the
/// read-only attribute and clearing it sets it. Every other bit, including the
/// group and other digits, is accepted and ignored. `path` must exist on
/// Windows even when the resulting attribute is unchanged.
//baml:effects FsWrite
//rust:async
rust "std_fs" function chmod(path: string, mode: int) -> void
    throws root.errors.Io | root.errors.InvalidArgument

/// Creates a symbolic link at `path` that points to `target`.
///
/// `target` is stored verbatim and need not exist: a dangling link is created
/// if it does not. A relative `target` is resolved by the operating system
/// against the directory containing `path`, not against the working directory.
///
/// Throws `Io` if `path` already exists.
///
/// On Windows the link is created as a directory link when `target` resolves to
/// an existing directory and as a file link otherwise (a dangling link is
/// always a file link), and creating one requires Developer Mode or
/// `SeCreateSymbolicLinkPrivilege`; without it the OS refuses and this throws
/// `Io`.
//baml:effects FsWrite
//rust:async
rust "std_fs" function symlink(target: string, path: string) -> void throws root.errors.Io

/// Filesystem metadata, following symlinks.
class Metadata {
    is_file: bool,
    is_dir: bool,
    /// Unix execute bits; on Windows true for regular files.
    is_executable: bool,
    modified_ms: int?,
}

//baml:effects FsRead
//rust:async
rust "std_fs" function metadata(path: string) -> Metadata throws root.errors.Io

/// Renames a file or directory using the OS operation. Replacement semantics are platform dependent.
//baml:effects FsWrite
//rust:async
rust "std_fs" function rename(source: string, destination: string) -> void throws root.errors.Io

/// Returns the physical absolute path, resolving symlinks. The path must exist.
//baml:effects FsRead
//rust:async
rust "std_fs" function canonicalize(path: string) -> string throws root.errors.Io

/// Writes through a unique temporary file beside destination, then atomically replaces it.
/// Readers observe either the old complete file or the new complete file.
//baml:effects FsWrite
//rust:async
rust "std_fs" function write_atomic(path: string, content: uint8array) -> void throws root.errors.Io

/// Creates a new, empty directory in the system temporary directory and
/// returns its absolute path. The name is `prefix` followed by random
/// characters, and only the current user can access it. Like Go's
/// `os.MkdirTemp` and Python's `tempfile.mkdtemp`, the directory is not
/// removed automatically: remove it with `remove_dir_all` when done.
///
/// # Throws
///
/// - `InvalidArgument` if `prefix` contains a path separator.
/// - `Io` if the directory cannot be created.
//baml:effects FsWrite Env
//rust:async
rust "std_fs" function make_temp_dir(prefix: string) -> string
    throws root.errors.Io | root.errors.InvalidArgument

/// An advisory cross-process lock. Keep the handle alive; close or process exit releases it.
/// The lock file remains on disk and must not be deleted while other processes may use it.
rust "std_fs" class Lock {
    //baml:effects FsWrite
    //rust:async
    rust function close(self) -> void throws never
}

/// Acquires an exclusive advisory lock, waiting up to timeout_ms. Creates missing parent directories.
//baml:effects Lock
//rust:async
rust "std_fs" function lock(path: string, timeout_ms: int) -> Lock throws root.errors.Io
