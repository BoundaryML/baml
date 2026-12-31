function top() => /* result */ int { 1 }

function apply() -> int {
    own identity = (x: int) => /* body */ { x }
    identity(1)
}
