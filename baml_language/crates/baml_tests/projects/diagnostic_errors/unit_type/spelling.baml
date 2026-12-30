// A mismatch writes each type the way its source does: `()`, `void` and
// `null` are one type, as are `int?` and `int | null`.
function takes_unit(x: ()) -> () {
    x
}

function takes_void(x: void) -> void {
    x
}

function generic<T>(x: T, y: T) -> T {
    x
}

function literal_unit() -> int {
    ()
}

function literal_null() -> int {
    null
}

function returns_unit() -> () {
    return 5;
}

function returns_void() -> void {
    if (true) { 5 } else { null }
}

function returns_optional() -> int? {
    "s"
}

function returns_union() -> int | null {
    "s"
}

function calls() -> int {
    let a: int = takes_unit(());
    let b: int = takes_void(null);
    takes_unit(1);
    takes_void(2);
    0
}

function bindings(p: ()) -> int {
    let v: void = "s";
    let u: () = null;
    let w: string = u;
    p
}

function lambda() -> int {
    let f = (x: int) -> () { "s" };
    0
}

// Derived, inferred and narrowed types are written nowhere: canonical.
function no_source(x: int | ()) -> int {
    let xs: ()[] = [1];
    let inferred = ();
    let s: string = inferred;
    generic<()>((), 5);
    if (x is ()) {
        x
    } else {
        x
    }
}

// A function type may leave out the `throws` a mismatch is about: canonical.
function function_type(f: () -> ()) -> int {
    f
}

// Written in another file, whose names need not resolve here: canonical.
function other_file() -> int {
    elsewhere(1);
    elsewhere(())
}

// The interpolation's own `null` check is synthesized, not written.
function interpolated(a: bool) -> string {
    `${ if (a) { "one" } }`
}
