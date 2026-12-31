// A type keeps how it was spelled: `()`, `void` and `null` are one type, as
// are `int?` and `int | null`, and a mismatch shows each as written.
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

// A spelling follows the type through elements, bindings and generics.
function carried(x: int | ()) -> int {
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

// Spellings inside a function type, beside the `throws` its source elides.
function function_type(f: () -> ()) -> int {
    f
}

// Declared in another file.
function other_file() -> int {
    elsewhere(1);
    elsewhere(())
}

// The interpolation's own `null` check is synthesized: nothing spelled it.
function interpolated(a: bool) -> string {
    `${ if (a) { "one" } }`
}

// `T?` survives being the result of a call, and a generic one.
function optional_results() -> int {
    let a: int = returns_optional();
    let b: int = first_or_none<string>(["x"]);
    0
}

function first_or_none<T>(xs: T[]) -> T? {
    null
}

// A declared field and a declared global keep their spelling, read or written.
class Fields {
    unit: (),
    optional: int?,
}

const GLOBAL: int? = "s";

function fields(f: Fields) -> int {
    let written = Fields { unit: 1, optional: "s" };
    let a: int = f.unit;
    let b: int = f.optional;
    let c: int = GLOBAL;
    let Fields { optional: let bound } = f;
    bound
}

// The checker orders a union's members; each keeps its spelling, and so does
// the `?` around them.
function reordered(a: void | int, b: (string | int)?) -> bool {
    let x: bool = a;
    b
}

interface Source {
    type Item
}

function pinned(source: Source<Item = void>) -> int {
    source
}

// A list's element type keeps the spelling of each member it joins, and a
// written type keeps it under a repeated `?` and in the long names of `T[]`
// and `map<K, V>`.
function nested(
    a: (void[]?)?,
    b: baml.Array<void>,
    c: baml.Map<string, void>,
) -> int {
    let joined: int = [(), 1];
    let x: int = a;
    let y: int = b;
    c
}

interface Closes {
    function close(self, reason: ()) -> int {
        0
    }
}

class Door {}
implement Closes for Door {}

class Gate {}
implement Closes for Gate {}

// A method reads the same through an interface and through a union.
function closes(one: Closes, either: Door | Gate) -> int {
    one.close(1);
    either.close(1)
}

interface Sink<T> {
    function accept(self, value: T) -> int throws never
}

class Drain {}
implement Sink<()> for Drain {
    function accept(self, value: ()) -> int {
        0
    }
}

// The written interface's arguments, and an argument its bound rejects, which
// reports once through an alias.
function qualified(drain: Drain) -> int {
    (Drain as Sink<()>).accept(drain, 1)
}

interface Required {}

class Holder<T extends Required> {}

type Held<T extends Required> = Holder<T>;

function bounded(a: Holder<()>, b: Held<void>) -> int {
    0
}

function throws_unit() -> int throws () {
    throw ();
}

// A `throws` clause reads as written too.
function throwing() -> string {
    throws_unit
}
