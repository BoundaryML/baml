rust "std_fs" class File {
    function text(self) -> string throws root.errors.Io | root.errors.ParseError {
        self.upcast<root.io.Read>().text()
    }

    function bytes(self) -> uint8array throws root.errors.Io {
        self.upcast<root.io.Read>().bytes()
    }

    //baml:effects FsRead
    //rust:async
    rust function _read(self, limit: int) -> uint8array? throws root.errors.Io

    //baml:effects FsRead
    //rust:async
    rust function _bytes(self) -> uint8array throws root.errors.Io

    implements root.io.Read {
        function read(self, limit: int) -> uint8array? throws root.errors.Io {
            self._read(limit)
        }

        function bytes(self) -> uint8array throws root.errors.Io {
            self._bytes()
        }
    }

    //baml:effects FsWrite
    //rust:async
    rust function close(self) -> null throws root.errors.Io

    //baml:effects FsWrite
    //rust:async
    rust function seek_from(self, whence: "start" | "current" | "end", offset: int) -> int
        throws root.errors.Io | root.errors.InvalidArgument

    //baml:effects FsWrite
    //rust:async
    rust function _write_some(self, data: uint8array) -> int throws root.errors.Io

    //baml:effects FsWrite
    //rust:async
    rust function _flush(self) -> void throws root.errors.Io

    implements root.io.Write {
        function write_some(self, data: uint8array) -> int throws root.errors.Io {
            self._write_some(data)
        }

        function flush(self) -> void throws root.errors.Io {
            self._flush()
        }
    }

    function write(self, data: string | uint8array) -> int throws root.errors.Io {
        self.upcast<root.io.Write>().write(data)
    }
}

//baml:effects FsRead FsWrite
//rust:async
rust "std_fs" function open(path: string, mode: "r" | "r+" | "w" | "w+" | "a" | "a+") -> File
    throws root.errors.Io | root.errors.InvalidArgument

//baml:effects FsRead
//rust:async
rust "std_fs" function exists(path: string) -> bool throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function remove(path: string) -> null throws root.errors.Io

//baml:effects FsRead
//rust:async
rust "std_fs" function size(path: string) -> int throws root.errors.Io

//baml:effects FsRead
//rust:async
rust "std_fs" function read(path: string) -> string throws root.errors.Io | root.errors.ParseError

function write(path: string, content: string) -> int throws root.errors.Io {
    write_bytes(path, content.to_utf8())
}

//baml:effects FsWrite
//rust:async
rust "std_fs" function write_bytes(path: string, content: uint8array) -> int throws root.errors.Io

class DirEntry {
    name: string,
    is_dir: bool,
    is_file: bool,
    is_symlink: bool,
}

class MkdirOptions {
    recursive: bool,
}

//baml:effects FsRead
//rust:async
rust "std_fs" function read_dir(path: string) -> DirEntry[] throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function mkdir(path: string, options: MkdirOptions) -> null throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function remove_dir(path: string) -> null throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function remove_dir_all(path: string) -> null throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function chmod(path: string, mode: int) -> void
    throws root.errors.Io | root.errors.InvalidArgument

//baml:effects FsWrite
//rust:async
rust "std_fs" function symlink(target: string, path: string) -> void throws root.errors.Io

class Metadata {
    is_file: bool,
    is_dir: bool,
    is_executable: bool,
    modified_ms: int?,
}

//baml:effects FsRead
//rust:async
rust "std_fs" function metadata(path: string) -> Metadata throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function rename(source: string, destination: string) -> void throws root.errors.Io

//baml:effects FsRead
//rust:async
rust "std_fs" function canonicalize(path: string) -> string throws root.errors.Io

//baml:effects FsWrite
//rust:async
rust "std_fs" function write_atomic(path: string, content: uint8array) -> void throws root.errors.Io

//baml:effects FsWrite Env
//rust:async
rust "std_fs" function make_temp_dir(prefix: string) -> string
    throws root.errors.Io | root.errors.InvalidArgument

rust "std_fs" class Lock {
    //baml:effects FsWrite
    //rust:async
    rust function close(self) -> void throws never
}

//baml:effects Lock
//rust:async
rust "std_fs" function lock(path: string, timeout_ms: int) -> Lock throws root.errors.Io
