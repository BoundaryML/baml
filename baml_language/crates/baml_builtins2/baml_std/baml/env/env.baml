//baml:effects Env
//rust:async
rust "std_env" function get(key: string) -> string? throws root.errors.Io | root.errors.ParseError

function get_or_panic(key: string) -> string {
    get(key) ?? root.sys.panic("env var not found: " + key)
}

class Ref {
    name: string,

    function get(self) -> string? {
        root.env.get(self.name)
    }

    function get_or_panic(self) -> string {
        root.env.get_or_panic(self.name)
    }

    function or(self, fallback: string) -> string {
        root.env.get(self.name) ?? fallback
    }
}

function ref(name: string) -> Ref throws never {
    Ref { name: name }
}

function get_or_panic_lenient(key: string, lenient: bool) -> string {
    if (lenient) {
        get(key) ?? ""
    } else {
        get_or_panic(key)
    }
}
