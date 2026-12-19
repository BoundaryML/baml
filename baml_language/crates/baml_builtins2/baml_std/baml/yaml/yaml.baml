class ParseError {
    message: string,
}

//rust:allow_object_writes
rust "std_yaml" function parse(s: string) -> root.json.json throws ParseError

function decode<T>(s: string) -> T throws ParseError | root.json.DecodeError {
    root.json.to<T>(parse(s))
}
