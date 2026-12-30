// Every member of a union argument reaches the parameter's member it fits
//
// A type parameter is inferred when context determines it: each member of the
// argument has exactly one member of the parameter to go to, however many
// members there are.
function parts<R, V>(x: R[] | map<string, V>) -> R | V | null throws never {
    null
}

function two_members(x: int[] | map<string, bool>) -> null throws never {
    let p = parts(x);
     // ^ int | bool | null
    null
}

// A function fits a function member with fewer optional parameters, as it
// fits the function type alone.
function gen<T>(x: T, y: int = 0) -> T throws never {
    x
}

function optional_callback() -> int throws never {
    let g: ((int) -> int throws never) | null = gen;
    if (g != null) {
        g(1)
    //  ^^^^ int
    } else {
        0
    }
}
