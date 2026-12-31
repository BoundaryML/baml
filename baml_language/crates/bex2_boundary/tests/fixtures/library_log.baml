// Builtins the native compiler lowers itself, with no Rust symbol: a function
// that uses one is exported and runs. `made` uses one that native code lacks.

function logged(x: int) -> int {
    log.info("logged from a library");
    x + 1
}

function called_any(x: int) -> bool {
    reflect.call_any(logged, { "x": x }) == 42
}

function made() -> bool {
    let _ = reflect.Class.builder("Made");
    true
}
