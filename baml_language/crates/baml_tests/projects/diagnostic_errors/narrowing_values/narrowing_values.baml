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

class Boxed {
    v: bool,
}

enum Loose {
    A,
    B,
}

implement baml.ops.Equals for Loose {
    function eq(self, other: Self) -> bool throws never {
        true
    }
    function hash(self, state: baml.hash.Hasher) -> void throws never {
        0.hash(state)
    }
}

// An enum's own `Equals` may equate its variants, so `==` proves nothing.
function own_equality(x: Loose) -> Loose.A {
    if (x == Loose.A) {
        return x;
    }
    Loose.A
}

// A task can write a captured binding between the test and the read.
function equality_of_a_captured(x: bool, c: Shade, n: int?) -> void {
    let task = spawn {
        x = false;
        c = Shade.Dark;
        n = null;
    };
    if (x == true) {
        let a: true = x;
    }
    if (c == Shade.Light) {
        let b: Shade.Light = c;
    }
    if (n != null) {
        let d: int = n;
    }
    await task
}

// So can it write a field, which no test narrows.
function equality_of_a_field(b: Boxed) -> true {
    if (b.v == true) {
        return b.v;
    }
    true
}

// A `defer` runs after what follows it in its block.
function deferred_read(n: int | string) -> void {
    if (n is int) {
        defer {
            let a: int = n;
        }
        n = "a";
    }
}

function deferred_write(n: int?) -> int {
    if (n == null) {
        return 0;
    }
    {
        defer {
            n = null;
        }
    }
    n
}

// The other operand assigns the binding after it is read.
function reassigned_by_the_test(x: bool) -> true {
    if (x == {
        x = false;
        true
    }) {
        return x;
    }
    true
}

class Box {
    v: int,
}

// A guard that fails has still run: the very next arm sees what it wrote.
function guard_writes_a_local(y: Box | null, c: bool) -> int {
    if (y == null) {
        return 0;
    }
    match (c) {
        _ if ({
            y = null;
            c
        }) =>
            0,
        _ => y.v,
    }
}

function guard_writes_the_scrutinee(y: Box | null, c: bool) -> int {
    if (y == null) {
        return 0;
    }
    match (y) {
        _ if ({
            y = null;
            c
        }) =>
            0,
        _ => y.v,
    }
}
