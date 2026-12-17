// A self-referencing object renders with a `<...>` marker where it reaches
// itself, instead of looping. Native only: the VM renders the repeated
// field as `…`.

class CycNode {
    label: string,
    next: CycNode?,
}

test "a self-referencing object renders with a cycle marker" {
    let cyc = CycNode { label: "loop", next: null };
    cyc.next = cyc;
    assert.contains(`${cyc}`, "<...>")
}
