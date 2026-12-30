// A compound assignment stores its result, so the result checks against the
// type of the place, whatever the place is: a local, a local that a closure
// captured, a field or an element. For a `?.` target the place is the one the
// chain ends at, so the `null` of a skipped link is not part of its type.
class CapCounter {
    n: int
    f: float
    step: 1 | 2
}

function cap_field(c: CapCounter) -> void {
    c.n += 1;
    c.n += 1.5;
        // ^^^ mismatch: expected int, got float
    c.f += 1.5;
    c.step += 1;
           // ^ mismatch: expected 1 | 2, got int
}

function cap_optional_field(c: CapCounter?) -> void {
    c?.n += 1;
    c?.n += 1.5;
         // ^^^ mismatch: expected int, got float
}

function cap_captured_local() -> int {
    let n: int = 1;
    let g = () -> int => { n };
    n += 1;
    n += 1.5;
      // ^^^ mismatch: expected int, got float
    g()
}

function cap_local_and_element(xs: int[]) -> void {
    let n: int = 1;
    n += 1.5;
      // ^^^ mismatch: expected int, got float
    xs[0] += 1.5;
          // ^^^ mismatch: expected int, got float
}
