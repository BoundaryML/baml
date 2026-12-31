function f(p: string?) -> int {
    match (p) {
        null => {
        },
        own t: string => {
            log(t);
        },
    }
    if (p == null) {
    }
    0
}
