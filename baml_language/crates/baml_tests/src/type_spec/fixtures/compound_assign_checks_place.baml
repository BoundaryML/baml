// `place op= value` reads the place at its own type and stores the result
// back at it. The `null` a `?.` target's READ type adds for a skipped link
// never reaches the operator; a nullable place's own null does. The result
// has to fit the place, whatever kind of place it is.
interface CaCounted {
    count: int
    total: int?
}

class CaNode {
    count: int
    total: int?
    ratio: float
    name: string
    xs: int[]
    ys: (int?)[]
    counts: map<string, int>
    next: CaNode?
    implements CaCounted {}
}

class CaBox<T> {
    value: T
}

function ca_valid(x: CaNode, y: CaNode?, items: int[]?, b: CaBox<int>?) -> void {
    let read = y?.count;
     // ^^^^ int | null
    x.count += 1;
    x.ratio += 1;
    x.name += "!";
    y?.count += 1;
    y?.ratio *= 1.5;
    y?.name += "!";
    y?.next?.count += items?.[0] ?? 1;
    y?.xs[0] += 1;
    y?.counts["a"] += 1;
    items?.[0] += 1;
    b?.value += 1;
}

function ca_nullable_place(x: CaNode, y: CaNode?, i: CaCounted?) -> void {
    x.total += 1;
            // ^ operator: `+` on int | null and 1
    y?.total += 1;
             // ^ operator: `+` on int | null and 1
    y?.next?.total += 1;
                   // ^ operator: `+` on int | null and 1
    y?.ys[0] += 1;
             // ^ operator: `+` on int | null and 1
    i?.total += 1;
             // ^ operator: `+` on int | null and 1
}

function ca_result_misfit(x: CaNode, y: CaNode?, i: CaCounted, j: CaCounted?, items: int[]?, b: CaBox<int>?) -> void {
    x.count += 1.5;
            // ^^^ mismatch: expected int, got float
    x.xs[0] += 1.5;
            // ^^^ mismatch: expected int, got float
    y?.count += 1.5;
             // ^^^ mismatch: expected int, got float
    y?.next?.count += 1.5;
                   // ^^^ mismatch: expected int, got float
    y?.xs[0] += 1.5;
             // ^^^ mismatch: expected int, got float
    y?.counts["a"] += 1.5;
                   // ^^^ mismatch: expected int, got float
    items?.[0] += 1.5;
               // ^^^ mismatch: expected int, got float
    i.count += 1.5;
            // ^^^ mismatch: expected int, got float
    j?.count += 1.5;
             // ^^^ mismatch: expected int, got float
    b?.value += 1.5;
             // ^^^ mismatch: expected int, got float
}

function ca_literal_place(step: 1 | 2) -> void {
    let s: 1 | 2 = step;
    s += 1;
      // ^ mismatch: expected 1 | 2, got int
}

function ca_captured_local() -> int {
    let n: int = 1;
    let g = () -> int => { n };
    n += 1;
    n += 1.5;
      // ^^^ mismatch: expected int, got float
    g()
}
