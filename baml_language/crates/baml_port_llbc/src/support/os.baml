/// `fs::File`.
rust class File {
  function close(self) -> void {
    os_close(self);
  }
}

/// `fs::ReadDir`.
rust class ReadDir {}

/// `fs::Metadata`, which a `fs::FileType` is the `kind` of.
class Metadata {
  kind: string,
  len: bigint,
  dev: bigint,
  ino: bigint,
  mode: bigint,
  modified: baml.time.Instant?,
  accessed: baml.time.Instant?,
  created: baml.time.Instant?,
}

/// `fs::DirEntry`.
class DirEntry {
  path: string,
  name: string,
  kind: string,
  ino: bigint,
}

rust function os_open(path: string) -> File throws IoError
/// Opens `path` with the options of `fs::OpenOptions` that `to` names.
rust function os_open_with(path: string, to: string) -> File throws IoError
rust function os_read(file: File, limit: int) -> uint8array throws IoError
rust function os_write(file: File, bytes: uint8array) -> bigint throws IoError
rust function os_close(file: File) -> null
rust function os_file_metadata(file: File) -> Metadata throws IoError
rust function os_metadata(path: string, follow: bool) -> Metadata throws IoError
rust function os_read_dir(path: string) -> ReadDir throws IoError
/// The next entry, or null after the last, when the directory is closed.
rust function os_next_entry(dir: ReadDir) -> DirEntry? throws IoError
/// `fs::canonicalize` when it is to `resolve` links, else `path::absolute`.
rust function os_absolute(path: string, resolve: bool) -> string throws IoError
rust function os_write_file(path: string, bytes: uint8array) -> null throws IoError
rust function os_read_file(path: string) -> uint8array throws IoError
/// `fs::create_dir_all` when it is to make `all` the directories of `path`.
rust function os_create_dir(path: string, all: bool) -> null throws IoError
/// Removes the `file`, the empty `dir` or the `dir_all` at `path`.
rust function os_remove(path: string, what: string) -> null throws IoError
/// Moves `from` to `to` when `how` is `rename`, else makes `to` a `hard_link`
/// or a `symlink` to `from`.
rust function os_link(from: string, to: string, how: string) -> null throws IoError
/// `fs::set_permissions` with the permissions of a Unix `mode`.
rust function os_set_mode(path: string, mode: int) -> null throws IoError
rust function os_temp_dir() -> string
rust function os_args() -> string[]
/// The `io::Error` of an error code of the system.
rust function os_error(code: int) -> IoError
rust function os_stdin_read(limit: int) -> uint8array throws IoError

function os_result<T>(f: () -> T throws IoError) -> root.Ok<T> | root.Err<IoError> {
  root.Ok { value: f() } catch (e) {
    let e: IoError => root.Err { error: e },
  }
}

function file_open(path: string) -> root.Ok<File> | root.Err<IoError> {
  os_result<File>(() -> { os_open(path) })
}

function file_create(path: string) -> root.Ok<File> | root.Err<IoError> {
  os_result<File>(() -> { os_open_with(path, "write create truncate") })
}

/// `fs::OpenOptions`: the names of those that are set.
class OpenOptions {
  set: string[],
}

function open_options() -> OpenOptions {
  OpenOptions { set: [] }
}

function open_option(options: OpenOptions, name: string, value: bool) -> OpenOptions {
  options.set = options.set.filter((n) -> { n != name });
  if (value) {
    options.set.push(name);
  }
  options
}

function open_with(options: OpenOptions, path: string) -> root.Ok<File> | root.Err<IoError> {
  os_result<File>(() -> { os_open_with(path, options.set.join(" ")) })
}

function fs_write(path: string, bytes: int[]) -> root.Ok<null> | root.Err<IoError> {
  let bytes = baml.Uint8Array.from_array(bytes) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("bytes"),
  };
  os_result<null>(() -> { os_write_file(path, bytes) })
}

function fs_read(path: string) -> root.Ok<int[]> | root.Err<IoError> {
  match (os_result<uint8array>(() -> { os_read_file(path) })) {
    let e: root.Err<IoError> => e,
    let bytes: root.Ok<uint8array> => root.Ok { value: bytes.value.to_array() },
  }
}

function fs_read_to_string(path: string) -> root.Ok<string> | root.Err<IoError> {
  match (os_result<uint8array>(() -> { os_read_file(path) })) {
    let e: root.Err<IoError> => e,
    let bytes: root.Ok<uint8array> => root.Ok { value: baml.String.from_utf8(bytes.value) } catch (e) {
      baml.errors.InvalidArgument => root.Err {
        error: IoError { kind: "InvalidData", message: "stream did not contain valid UTF-8" },
      },
    },
  }
}

function fs_create_dir(path: string, all: bool) -> root.Ok<null> | root.Err<IoError> {
  os_result<null>(() -> { os_create_dir(path, all) })
}

function fs_link(from: string, to: string, how: string) -> root.Ok<null> | root.Err<IoError> {
  os_result<null>(() -> { os_link(from, to, how) })
}

function fs_set_permissions(path: string, mode: bigint) -> root.Ok<null> | root.Err<IoError> {
  os_result<null>(() -> { os_set_mode(path, root.to_int(mode)) })
}

function fs_remove_file(path: string) -> root.Ok<null> | root.Err<IoError> {
  os_result<null>(() -> { os_remove(path, "file") })
}

function fs_remove_dir(path: string) -> root.Ok<null> | root.Err<IoError> {
  os_result<null>(() -> { os_remove(path, "dir") })
}

function fs_remove_dir_all(path: string) -> root.Ok<null> | root.Err<IoError> {
  os_result<null>(() -> { os_remove(path, "dir_all") })
}

function file_metadata(file: File) -> root.Ok<Metadata> | root.Err<IoError> {
  os_result<Metadata>(() -> { os_file_metadata(file) })
}

/// `fs::metadata`, and `fs::symlink_metadata` unless it is to `follow`.
function metadata(path: string, follow: bool) -> root.Ok<Metadata> | root.Err<IoError> {
  os_result<Metadata>(() -> { os_metadata(path, follow) })
}

function absolute_path(path: string, resolve: bool) -> root.Ok<string> | root.Err<IoError> {
  os_result<string>(() -> { os_absolute(path, resolve) })
}

/// A time of `fs::Metadata`, which a platform may not have.
function file_time(t: baml.time.Instant?) -> root.Ok<baml.time.Instant> | root.Err<IoError> {
  match (t) {
    null => root.Err {
      error: IoError { kind: "Unsupported", message: "not available on this platform" },
    },
    let t: baml.time.Instant => root.Ok { value: t },
  }
}

function read_dir(path: string) -> root.Ok<baml.iter.Iterator<Item = root.Ok<DirEntry> | root.Err<IoError>>> | root.Err<IoError> {
  match (os_result<ReadDir>(() -> { os_read_dir(path) })) {
    let e: root.Err<IoError> => e,
    let dir: root.Ok<ReadDir> => root.Ok {
      value: pull<ReadDir, root.Ok<DirEntry> | root.Err<IoError>>(dir.value, (dir) -> {
        match (os_result<DirEntry?>(() -> { os_next_entry(dir) })) {
          let e: root.Err<IoError> => e,
          let found: root.Ok<DirEntry?> => {
            let entry = found.value ?? return null;
            root.Ok { value: entry }
          },
        }
      }),
    },
  }
}

/// Puts up to `buf.length()` bytes that `read` gives into `buf`.
function os_fill(buf: int[], read: (int) -> uint8array throws IoError) -> root.Ok<bigint> | root.Err<IoError> {
  match (os_result<uint8array>(() -> { read(buf.length()) })) {
    let e: root.Err<IoError> => e,
    let bytes: root.Ok<uint8array> => {
      let bytes = bytes.value.to_array();
      fill_part<int>(buf, 0, bytes);
      root.Ok { value: root.to_bigint(bytes.length()) }
    },
  }
}

implements Read for File {
  function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    os_fill(buf, (limit) -> { os_read(self, limit) })
  }
}

implements Write for File {
  function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    let bytes = baml.Uint8Array.from_array(buf) catch (e) {
      baml.errors.InvalidArgument => baml.sys.panic("bytes"),
    };
    os_result<bigint>(() -> { os_write(self, bytes) })
  }

  function flush(self) -> root.Ok<null> | root.Err<IoError> {
    root.Ok { value: null }
  }
}

implements Read for Stdin {
  function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    os_fill(buf, (limit) -> { os_stdin_read(limit) })
  }
}

/// `{:?}` of a `fs::FileType`, which is a `Metadata.kind`.
function debug_file_type(kind: string) -> string {
  `FileType { is_file: ${kind == "file"}, is_dir: ${kind == "dir"}, is_symlink: ${kind == "symlink"}, .. }`
}

/// `{:?}` of a `fs::Permissions`: the mode in octal and as `ls` shows it.
function debug_permissions(mode: bigint) -> string {
  let digits = [32768n, 4096n, 512n, 64n, 8n, 1n].map((unit) -> { root.to_int(mode / unit % 8n) });
  let octal = `0o${digits.map((d) -> { d.to_string() }).join("")}`;
  let letter = match (root.to_int(mode / 4096n % 16n)) {
    4 => "d",
    6 => "b",
    2 => "c",
    10 => "l",
    1 => "p",
    8 => "-",
    _ => return `Permissions(FilePermissions { mode: ${octal} })`,
  };
  let special = digits[2];
  let rights = (digit: int, set: bool, mark: string) -> {
    let read = if (digit / 4 == 1) { "r" } else { "-" };
    let write = if (digit / 2 % 2 == 1) { "w" } else { "-" };
    let runs = digit % 2 == 1;
    let execute = if (set) {
      if (runs) { mark } else { mark.to_upper_case() }
    } else if (runs) {
      "x"
    } else {
      "-"
    };
    `${read}${write}${execute}`
  };
  let owner = rights(digits[3], special / 4 == 1, "s");
  let group = rights(digits[4], special / 2 % 2 == 1, "s");
  let other = rights(digits[5], special % 2 == 1 && letter == "d", "t");
  `Permissions(FilePermissions { mode: ${octal} (${letter}${owner}${group}${other}) })`
}

/// `{:?}` of a `SystemTime`.
function debug_system_time(t: baml.time.Instant) -> string {
  let nanos = t.to_timestamp_nanoseconds();
  let part = (nanos % 1000000000n + 1000000000n) % 1000000000n;
  `SystemTime { tv_sec: ${(nanos - part) / 1000000000n}, tv_nsec: ${part} }`
}

/// `{:?}` of a `fs::Metadata`.
function debug_metadata(of: Metadata) -> string {
  let time = (name: string, t: baml.time.Instant?) -> {
    match (t) {
      null => "",
      let t: baml.time.Instant => `, ${name}: ${debug_system_time(t)}`,
    }
  };
  let times = [time("modified", of.modified), time("accessed", of.accessed), time("created", of.created)];
  `Metadata { file_type: ${debug_file_type(of.kind)}, permissions: ${debug_permissions(of.mode)}, len: ${of.len}${times.join("")}, .. }`
}
