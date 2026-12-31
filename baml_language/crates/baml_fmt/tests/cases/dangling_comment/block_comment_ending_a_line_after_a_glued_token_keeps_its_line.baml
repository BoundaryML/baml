class /* c */
Foo {}

enum /* c */
E { A }

implement /* c */
I for Foo {}

class Bar {
    implements /* c */
    I {}
}

type T = ( /* c */
    int)[];

function f(o: O, p: P, xs: int[], x: int) -> int {
    o. /* c */
    m();
    a.b. /* c */
    c;
    o?. /* c */
    m;
    env. /* c */
    X;
    match ( /* c */
    x) {
        _ => 1,
    }
    for ( /* c */
    own i in xs) {
        i;
    }
    own q = P { ... /* c */
    p, x: 9 };
    t. /* c */
    0;
    1
}
