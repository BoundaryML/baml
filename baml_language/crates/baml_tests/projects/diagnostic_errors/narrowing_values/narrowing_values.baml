// Narrowings that must not happen. The cases that compile are in the corpus
// namespace `narrowing_values`.

class Oops {
    m: string,
}

class Other {
    k: int,
}

function risky(n: int) -> int throws Oops | Other {
    if (n == 0) {
        throw Oops { m: "oops" };
    }
    if (n == 1) {
        throw Other { k: 1 };
    }
    n
}

// A catch binding a closure captures is not narrowed in an arm: the closure
// can write it between the arm's test and a read.
function captured(n: int) -> int {
    risky(n) catch (e) {
        Oops => {
            let swap = () -> null {
                e = Other { k: 2 };
            };
            swap();
            e.m.length()
        },
        Other => 0,
    }
}

enum Shade {
    Light,
    Dark,
}

interface Named {
    function name(self) -> string throws never;
}

implement Named for Shade {
    function name(self) -> string {
        "shade"
    }
}

// Every variant implements what its enum does, so a test of the interface
// keeps the enum, never drops it.
function variants_keep_their_impls(x: Shade | int) -> int {
    if (x is Named) {
        let s: string = x;
        return s.length();
    }
    -1
}
