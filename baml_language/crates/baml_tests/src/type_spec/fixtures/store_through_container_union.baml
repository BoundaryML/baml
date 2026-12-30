// Indexing a union of containers reads an element of any of them, but a store
// goes into whichever container the value is, so it must fit every element
// type.
function sc_list(u: int[] | string[]) -> void {
    let read = u[0];
     // ^^^^ int | string
    u[0] = 1;
        // ^ mismatch: expected string, got 1
}

function sc_map(m: map<string, int> | map<string, string>) -> void {
    m["a"] = "s";
          // ^^^ mismatch: expected int, got "s"
}

function sc_optional(u: int[] | string[] | null) -> void {
    u?.[0] = 1;
          // ^ mismatch: expected string, got 1
}

function sc_compound(u: int[] | float[]) -> void {
    u[0] += 1;
         // ^ mismatch: expected int, got int | float
}

function sc_fits_every_member(u: int[] | (int | string)[], n: int?[] | int[]) -> void {
    u[0] = 1;
    n[0] = 1;
    n?.[0] = 1;
}

type ScInt = (n: int) -> int throws never;
type ScIntOrString = (n: int) -> int | string throws never;

// An element type that fits all the others is the one a store must have, so it
// is also the context the value is typed in.
function sc_narrowest_is_the_context(u: ScInt[] | ScIntOrString[]) -> void {
    u[0] = (x) -> { x };
    u[0] = (x) -> { "a" };
               // ^^^^^^^ mismatch: expected int, got "a"
}
