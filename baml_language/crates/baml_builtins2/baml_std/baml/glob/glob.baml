class ScanOptions {
    cwd: string?,
    dot: bool?,
    absolute: bool?,
    follow_symlinks: bool?,
    throw_error_on_broken_symlink: bool?,
    only_files: bool?,
}

rust "std_glob" class Glob {
    //baml:effects FsRead
    //rust:async
    rust function scan(self, start: string | ScanOptions) -> string[] throws root.errors.Io

    //baml:effects none
    //rust:async
    rust function matches(self, path: string) -> bool throws never
}

//baml:effects none
//rust:async
rust "std_glob" function new(pattern: string) -> Glob throws root.errors.ParseError
