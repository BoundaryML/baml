function run_case() -> string throws never {
    own a: int = 1;
    borrow b: int | string = a;
    own c: int | string = a;
    own sb = match (b) {
        borrow n: int => n.to_string(),
        borrow s: string => s,
    };
    own sc = match (c) {
        borrow n: int => n.to_string(),
        borrow s: string => s,
    };
    `${sb}:${sc}`
}

test "borrow_mut_invariance_positive" {
    assert.equal(run_case(), "1:1")
}
