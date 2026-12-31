type X // c
= int;

global K // c
= "x";

class C {
    x // c
    : int,
    @alias("y")
    y: int // c
    ,
}

implement I for C {
    type Y // c
    = int;
    a // c
    as b,
}

function f(a // c
: int, b: int // c
= 1, m: Map<int, Item // c
= int>) -> int {
    own x // c
    = 1;
    x // c
    += 1;
    own o = { a // c
    : 1 };
    match (x) {
        1 // c
        => 2,
        _ => 3,
    }
    own z = foo() // c
    catch (e) { _ => 0 };
    own r = g() catch (e) // d
    { _ => 1, };
    own r2 = g() catch // c
    (e) { _ => 1, };
    own w = x // c
    else { return 0; };
    if own y // c
    = x {
        1;
    }
    own e = (x: int) // c4
    -> int { x };
    own l = spawn task // c12
    with a { 1 };
    own i = x is // c
    int;
    own j = o. // c
    a;
    x
}
