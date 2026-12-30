type Unit = ();

function bump(x: int) -> () {
    let _y = x + 1;
}

function early(x: int) -> () {
    if (x > 0) {
        return;
    }
    return ();
}

function as_void() -> void {
    ()
}

function as_null() -> null {
    ()
}

function from_void() -> () {
    as_void()
}

function run(f: () -> ()) -> () {
    f()
}

function maybe(x: int) -> int | () {
    if (x > 0) {
        x
    } else {
        ()
    }
}

function classify(x: int | ()) -> string {
    match (x) {
        () => "unit",
        let n: int => "int",
    }
}

function nested() -> string {
    let t: ((), int) = ((), 1);
    match (t) {
        ((), let n) => "nested " + n.to_string(),
    }
}

function scrut() -> string {
    match () {
        () => "scrutinee",
    }
}

function arr() -> int {
    let xs: ()[] = [(), (), null];
    xs.length()
}

function opt(x: ()?) -> bool {
    x == ()
}

function generic<T>(x: T) -> T {
    x
}

test "unit_value" {
    bump(1);
    early(1);
    early(0);
    assert.equal(as_void(), null);
    assert.equal(as_null(), ());
    assert.equal(from_void(), ());
    run(() -> () { () });
    assert.equal(maybe(0), ());
    assert.equal(maybe(3), 3);
    assert.equal(classify(()), "unit");
    assert.equal(classify(null), "unit");
    assert.equal(classify(4), "int");
    assert.equal(nested(), "nested 1");
    assert.equal(scrut(), "scrutinee");
    assert.equal(arr(), 3);
    assert.is_true(opt(()));
    let () = as_void();
    let u: Unit = generic<()>(());
    assert.is_true(u is ());
    assert.equal(().to_string(), "null");
}
