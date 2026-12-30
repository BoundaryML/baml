// A function that wraps what its own call threw throws ever larger types:
// no finite union holds them, so the effect is `unknown`.
function grows(n: int) -> int {
      // ^^^^^ throws unknown
    grows(n) catch (e) {
        _ => throw [e]
    }
}
