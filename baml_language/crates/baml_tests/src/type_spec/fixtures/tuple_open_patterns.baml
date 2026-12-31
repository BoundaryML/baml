function top_generic<T>(value: T) -> unknown throws never {
    match value {
        own (a, b) => {
            own first = a;
             // ^^^^^ unknown
            first
        },
        _ => null,
    }
}

function generic_union<T>(value: T | (int, bool)) -> unknown throws never {
    match value {
        own (a, b) => {
            own first = a;
             // ^^^^^ unknown
            own second = b;
             // ^^^^^^ unknown
            first
        },
        _ => null,
    }
}

function generic_typed_slot<T>(value: T | (int, bool)) -> int throws never {
    match value {
        own (n: int, _) => {
            own number = n;
             // ^^^^^^ int
            number
        },
        _ => 0,
    }
}

function nested_generic<T>(value: (T, string)) -> unknown throws never {
    match value {
        own ((a, _), _) => {
            own first = a;
             // ^^^^^ unknown
            first
        },
        _ => null,
    }
}
