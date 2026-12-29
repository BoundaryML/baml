/// The fields of any class as text.
function to_map<T>(x: T) -> map<string, string> {
    let out: map<string, string> = {};
    comptime for (let f in reflect.fields<T>()) {
        out[f.name] = reflect.field(x, f).to_string();
    }
    out
}

function trim_all<T>(x: T) -> void {
    comptime let fields = reflect.fields<T>();
    comptime for (let f in fields) {
        comptime if (f.type == reflect.Type.of<string>()) {
            reflect.field(x, f) = reflect.field(x, f).trim();
        } else if let min: Min = f.tag<Min>() {
            reflect.field(x, f) += min.value;
        }
    }
}

let columns = comptime { reflect.fields<Order>().map((f) -> { f.name }) };

function named() -> int {
    let comptime = 1;
    let object = comptime { a: 1 };
    comptime + 1
}
