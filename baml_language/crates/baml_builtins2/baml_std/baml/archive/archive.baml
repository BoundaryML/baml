//baml:effects FsWrite
//rust:async
rust "std_archive" function extract(
    data: uint8array,
    format: "tar.gz" | "zip",
    destination: string,
) -> void throws root.errors.Io

//baml:effects FsRead
//rust:async
rust "std_archive" function read_file(
    data: uint8array,
    format: "tar.gz" | "zip",
    name: string,
) -> uint8array throws root.errors.Io

//baml:effects FsRead
//rust:async
rust "std_archive" function entries(data: uint8array, format: "tar.gz" | "zip") -> string[]
    throws root.errors.Io
