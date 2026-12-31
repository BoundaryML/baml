function classify(n: int) -> string {
    //# statements
    own label = match (n) {
        0 => "zero",
        _ => "big",
    };
    //# result
    label
}
