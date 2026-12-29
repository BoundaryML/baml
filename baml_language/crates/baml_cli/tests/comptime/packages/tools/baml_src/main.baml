/// The fields of any class as text.
function to_map<T>(x: T) -> map<string, string> {
    let out: map<string, string> = {};
    comptime for (let f in reflect.fields<T>()) {
        out[f.name] = prefix() + reflect.field(x, f).to_string();
    }
    out
}

function prefix() -> string {
    ""
}

class Tool {
    name: string,
}
