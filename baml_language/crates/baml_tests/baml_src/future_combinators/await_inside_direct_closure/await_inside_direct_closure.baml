// Control: awaiting inside a closure called DIRECTLY (not via a native
// continuation). Isolates whether the bug is closure-general or map-specific.

function one() -> int {
    7
}

function main() -> int {
    scope {
        own fut = spawn { one() };
        own g = (own x: baml.future.Future<int, never>) -> {
            await x
        };
        g(own fut)
    }
}

test "await_inside_direct_closure" {
    assert.equal(main(), 7)
}
