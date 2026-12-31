// `baml.Clone`: a second, independent value of the same type.

class Cart {
    customer: string,
    items: string[],

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Cart {
                customer: self.customer,
                items: self.items.clone(),
            }
        }
    }
}

class Plain {
    n: int,
}

function cart(customer: string) -> Cart throws never {
    Cart {
        customer: customer,
        items: ["tea"],
    }
}

// ─── classes ──────────────────────────────────────────────────────────────────

test "a class cloned by hand is independent of the original" {
    let original = cart("Ada");
    let copy = original.clone();
    assert.equal(copy, original);

    original.customer = "Grace";
    original.items.push("milk");
    assert.equal(copy.customer, "Ada");
    assert.equal(copy.items, ["tea"]);

    copy.items.push("jam");
    assert.equal(original.items, ["tea", "milk"]);
}

// ─── lists and maps ───────────────────────────────────────────────────────────

test "a list clones each element" {
    let original = [cart("Ada"), cart("Grace")];
    let copy = original.clone();
    original[0].items.push("milk");
    original.pop();

    assert.equal(copy.length(), 2);
    assert.equal(copy[0].items, ["tea"]);
    assert.equal(copy[1].customer, "Grace");
}

test "a map clones each value and keeps its order" {
    let original = { "b": cart("Ada"), "a": cart("Grace") };
    let copy = original.clone();
    original["b"].items.push("milk");
    original.delete("a");

    assert.equal(copy.keys().collect(), ["b", "a"]);
    assert.equal(copy["b"].items, ["tea"]);
    assert.equal(copy["a"].customer, "Grace");
}

test "nested lists and maps are cloned all the way down" {
    let rows = [[1, 2], [3]];
    let rows_copy = rows.clone();
    rows[0].push(9);
    assert.equal(rows_copy, [[1, 2], [3]]);

    let stock = { "tea": [1, 2] };
    let stock_copy = stock.clone();
    stock["tea"].push(3);
    assert.equal(stock_copy, { "tea": [1, 2] });
}

test "an empty list and an empty map can be cloned" {
    let numbers: int[] = [];
    let numbers_copy = numbers.clone();
    numbers.push(1);
    assert.equal(numbers_copy.length(), 0);

    let counts: map<string, int> = {};
    let counts_copy = counts.clone();
    counts["a"] = 1;
    assert.equal(counts_copy.length(), 0);
}

// ─── values that can't change, and bytes ──────────────────────────────────────

function clone_null(value: null) -> null throws never {
    value.clone()
}

test "a value that can't change clones to itself" {
    let i = 5;
    let big = 5n;
    let f = 1.5;
    let s = "tea";
    let b = true;
    assert.equal(i.clone(), 5);
    assert.equal(big.clone(), 5n);
    assert.equal(f.clone(), 1.5);
    assert.equal(s.clone(), "tea");
    assert.equal(b.clone(), true);
    assert.equal(clone_null(null), null);
}

test "a uint8array clones its bytes" {
    let original = b"cab";
    let copy = original.clone();
    original.sort();
    assert.equal(original, b"abc");
    assert.equal(copy, b"cab");
}

// ─── generic functions ────────────────────────────────────────────────────────

function twice<T extends baml.Clone>(value: T) -> T[] throws never {
    [value.clone(), value.clone()]
}

test "a generic function clones what its bound allows" {
    let original = cart("Ada");
    let copies = twice(original);
    original.items.push("milk");
    copies[0].items.push("jam");
    assert.equal(copies[1].items, ["tea"]);

    assert.equal(twice(3), [3, 3]);

    let rows = [[1]];
    let row_copies = twice(rows);
    rows[0].push(2);
    assert.equal(row_copies, [[[1]], [[1]]]);
}

// ─── finding out at run time ──────────────────────────────────────────────────

function clone_unknown(value: unknown) -> unknown throws never {
    match (value) {
        let c: baml.Clone => c.clone(),
        _ => "not Clone",
    }
}

function can_clone<T>(value: T) -> bool throws never {
    match (value) {
        baml.Clone => true,
        _ => false,
    }
}

test "match finds Clone through unknown" {
    let original = cart("Ada");
    let copy = clone_unknown(original);
    original.items.push("milk");
    assert.equal(copy, cart("Ada"));

    let carts = [cart("Ada")];
    let carts_copy = clone_unknown(carts);
    carts[0].items.push("milk");
    assert.equal(carts_copy, [cart("Ada")]);

    let counts = { "a": 1 };
    assert.equal(clone_unknown(counts), counts);
    assert.equal(clone_unknown(5), 5);
    assert.equal(clone_unknown(null), null);
}

test "match finds Clone through a type parameter without a bound" {
    assert.is_true(can_clone(cart("Ada")));
    assert.is_true(can_clone([cart("Ada")]));
    assert.is_true(can_clone({ "a": [1] }));
    assert.is_true(can_clone(5));
    assert.is_true(can_clone("tea"));
    assert.is_true(can_clone(b"tea"));
}

test "match does not find Clone where it is not implemented" {
    let plain = Plain { n: 1 };
    let plains = [plain];
    let plains_by_name = { "a": plain };
    assert.equal(clone_unknown(plain), "not Clone");
    assert.equal(clone_unknown(plains), "not Clone");
    assert.equal(clone_unknown(plains_by_name), "not Clone");
    assert.is_true(!can_clone(plain));
    assert.is_true(!can_clone(plains));
}

// ─── names a program already uses ─────────────────────────────────────────────

test "a program's own Clone and clone keep their meaning" {
    root.compiler.AssertCompiles({ "main.baml": `
        class Clone { n: int }

        class Doc {
            text: string

            function clone(self, suffix: string) -> string throws never {
                self.text + suffix
            }
        }

        interface Copier {
            function clone(self) -> int throws never
        }

        class Page {
            implements Copier {
                function clone(self) -> int throws never { 1 }
            }
        }

        function copy<T extends Copier>(value: T) -> int throws never {
            value.clone()
        }

        function main() -> string throws never {
            let own = Clone { n: Page {}.clone() + copy(Page {}) };
            Doc { text: "a" }.clone("b")
        }
    ` })
}

// ─── what is refused ──────────────────────────────────────────────────────────

function twice_of(argument: string) -> string throws never {
    `
        class Plain { n: int }
        function twice<T extends baml.Clone>(value: T) -> T[] throws never {
            [value.clone(), value.clone()]
        }
        function main(plain: Plain, plains: Plain[]) -> void throws never {
            twice(${argument});
        }
    `
}

test "a class without Clone is refused where the bound asks for it" {
    root.compiler.AssertHasMessage(
        { "main.baml": twice_of("plain") },
        "type `Plain` does not implement interface `baml.Clone`",
    )
}

test "a list of a class without Clone is refused where the bound asks for it" {
    root.compiler.AssertHasMessage({ "main.baml": twice_of("plains") }, "`baml.Clone`")
}

test "a list of a class without Clone has no clone" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Plain { n: int }
            function main(plains: Plain[]) -> Plain[] throws never {
                plains.clone()
            }
        ` },
        "no member `clone`",
    )
}

// ─── unions ───────────────────────────────────────────────────────────────────

// Every member of the union implements `Clone`, so the call runs the one the
// value has. The union itself doesn't implement it, so `(Cart | int)[]` has no
// `clone`.
function clone_either(value: Cart | int) -> Cart | int throws never {
    value.clone()
}

function clone_optional(value: Cart?) -> Cart? throws never {
    value.clone()
}

test "a union of types that implement Clone can be cloned" {
    let original = cart("Ada");
    let copy = clone_either(original);
    let optional_copy = clone_optional(original);
    original.items.push("milk");
    assert.equal(copy, cart("Ada"));
    assert.equal(optional_copy, cart("Ada"));
    assert.equal(clone_either(1), 1);
    assert.equal(clone_optional(null), null);
}
