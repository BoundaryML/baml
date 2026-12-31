function cannot_assume_concrete_slots<T>(value: T | (int, bool)) -> int {
    match value {
        own (number, _) => number + 1,
        _ => 0,
    }
}

function cannot_consume_open_holder<T>(value: T | null) -> null {
    match value {
        own (a, b) => null,
        _ => value,
    }
}

function cannot_retag_open_holder<T>(value: T) -> (unknown, unknown) {
    match value {
        own (a, b) => value,
        _ => (null, null),
    }
}
