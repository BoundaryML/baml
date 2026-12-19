//baml:effects none
//rust:async
rust "std_core" function join(parts: string[]) -> string throws never

//baml:effects none
//rust:async
rust "std_core" function parent(path: string) -> string? throws never

//baml:effects none
//rust:async
rust "std_core" function is_absolute(path: string) -> bool throws never

function absolute(path: string, base: string? = null) -> string throws root.errors.Io {
    _absolute(path, base)
}

//baml:effects Env
//rust:async
rust "std_core" function _absolute(path: string, base: string?) -> string throws root.errors.Io
