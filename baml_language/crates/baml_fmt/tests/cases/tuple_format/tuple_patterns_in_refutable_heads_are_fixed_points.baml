function f(t: (int, string)?, ts: (int, string)[], us: (int,)[]) -> int {
    if own (a, "x") = t {
        a
    } else if own (b,) = (1,) {
        b
    } else {
        0
    }
    if own (c, _) = t {
        c
    } else {
        0
    }
    while own (d, _) = t {
        break;
    }
    while own (e,) = (1,) {
        break;
    }
    own (g, _) = t else {
        return 0;
    };
    own (0,) = (g,) else {
        return 1;
    };
    for (own (h, i) in ts) {
        h;
    }
    for (own (j,) in us) {
        j;
    }
    g
}
