function f(foo: (int) -> int, a: ((int) -> int)[], t: (int, (int) -> int)) -> int {
    own p = (foo)(1);
    own q = ((foo))(1);
    own r = (a[0])(1);
    own s = (t.1)(1);
    own g = (foo)<int>(1);
    own h = (t.1)<int>(1);
    p + q + r + s + g + h
}
