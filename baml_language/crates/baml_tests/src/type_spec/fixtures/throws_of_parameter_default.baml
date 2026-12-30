// A parameter default runs in the callee, so what it throws is part of what
// the function throws: inferred with the body's, or judged by the clause.
class PdBoom {
    m: string
}

function pd_bad() -> int throws PdBoom {
    throw PdBoom { m: "x" }
}

function pd_inferred(a: int = pd_bad()) -> int {
      // ^^^^^^^^^^^ throws user.PdBoom
    a
}

function pd_with_body(a: int = pd_bad()) -> int {
      // ^^^^^^^^^^^^ throws string | user.PdBoom
    if (a > 1) {
        throw "big"
    }
    a
}

function pd_partial(a: int = pd_bad()) -> int throws string | _ {
      // ^^^^^^^^^^ throws string | user.PdBoom
    a
}

function pd_declared(a: int = pd_bad()) -> int throws PdBoom {
    a
}

function pd_refused(a: int = pd_bad()) -> int throws never {
                          // ^^^^^^^^ mismatch: expected never, got user.PdBoom
    a
}

function pd_handled(a: int = pd_bad() catch (e) { _ => 0 }) -> int throws never {
    a
}

function pd_effect<E>(callback: () -> int throws E, a: int = callback()) -> int throws E {
    a
}

function pd_instantiated() -> int throws never {
    pd_effect(() -> int throws never { 1 })
}

class PdHolder {
    function get(self, a: int = pd_bad()) -> int throws never {
                             // ^^^^^^^^ mismatch: expected never, got user.PdBoom
        a
    }
}

interface PdGet {
    function get(self, a: int = pd_bad()) -> int throws never {
                             // ^^^^^^^^ mismatch: expected never, got user.PdBoom
        a
    }
}

// A default that calls its own function settles.
function pd_recursive(a: int = pd_recursive(1)) -> int {
      // ^^^^^^^^^^^^ throws string
    if (a > 1) {
        throw "big"
    }
    a
}
