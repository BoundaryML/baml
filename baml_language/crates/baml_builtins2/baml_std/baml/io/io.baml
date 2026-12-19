//baml:effects Env
//rust:async
rust "std_io" function input(prompt: string?) -> string throws root.errors.Io

//baml:effects Console
//rust:async
rust "std_io" function print(s: string) -> null throws never

function println(s: string) -> null throws never {
    print(s + "\n")
}

//baml:effects Console
//rust:async
rust "std_io" function eprint(s: string) -> null throws never

function eprintln(s: string) -> null throws never {
    eprint(s + "\n")
}
