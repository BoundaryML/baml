// An enum with one variant is tested like any other on a wider type
enum Only {
    One
}

function by_type(x: unknown) -> int {
    let r = match (x) {
     // ^ int
        Only => 1,
        _ => 2,
    };
    r
}

function its_variant_covers_it(x: Only | null) -> int {
    match (x) {
        Only.One => 1,
        null => 2,
    }
}
