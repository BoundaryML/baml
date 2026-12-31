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
    own original = cart("Ada");
    own copy = original.clone();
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
    own original = [cart("Ada"), cart("Grace")];
    own copy = original.clone();
    original[0].items.push("milk");
    original.pop();

    assert.equal(copy.length(), 2);
    assert.equal(copy[0].items, ["tea"]);
    assert.equal(copy[1].customer, "Grace");
}

test "a map clones each value and keeps its order" {
    own original = { "b": cart("Ada"), "a": cart("Grace") };
    own copy = original.clone();
    original["b"].items.push("milk");
    original.delete("a");

    assert.equal(copy.keys().collect(), ["b", "a"]);
    assert.equal(copy["b"].items, ["tea"]);
    assert.equal(copy["a"].customer, "Grace");
}

test "nested lists and maps are cloned all the way down" {
    own rows = [[1, 2], [3]];
    own rows_copy = rows.clone();
    rows[0].push(9);
    assert.equal(rows_copy, [[1, 2], [3]]);

    own stock = { "tea": [1, 2] };
    own stock_copy = stock.clone();
    stock["tea"].push(3);
    assert.equal(stock_copy, { "tea": [1, 2] });
}

test "an empty list and an empty map can be cloned" {
    own numbers: int[] = [];
    own numbers_copy = numbers.clone();
    numbers.push(1);
    assert.equal(numbers_copy.length(), 0);

    own counts: map<string, int> = {};
    own counts_copy = counts.clone();
    counts["a"] = 1;
    assert.equal(counts_copy.length(), 0);
}

// ─── values that can't change, and bytes ──────────────────────────────────────

function clone_null(value: null) -> null throws never {
    value.clone()
}

test "a value that can't change clones to itself" {
    own i = 5;
    own big = 5n;
    own f = 1.5;
    own s = "tea";
    own b = true;
    assert.equal(i.clone(), 5);
    assert.equal(big.clone(), 5n);
    assert.equal(f.clone(), 1.5);
    assert.equal(s.clone(), "tea");
    assert.equal(b.clone(), true);
    assert.equal(clone_null(null), null);
}

test "a uint8array clones its bytes" {
    own original = b"cab";
    own copy = original.clone();
    original.sort();
    assert.equal(original, b"abc");
    assert.equal(copy, b"cab");
}

// ─── generic functions ────────────────────────────────────────────────────────

function twice<T extends baml.Clone>(value: T) -> T[] throws never {
    [value.clone(), value.clone()]
}

test "a generic function clones what its bound allows" {
    own original = cart("Ada");
    own copies = twice(original);
    original.items.push("milk");
    copies[0].items.push("jam");
    assert.equal(copies[1].items, ["tea"]);

    assert.equal(twice(3), [3, 3]);

    own rows = [[1]];
    own row_copies = twice(rows);
    rows[0].push(2);
    assert.equal(row_copies, [[[1]], [[1]]]);
}

// ─── finding out at run time ──────────────────────────────────────────────────

function clone_unknown(value: unknown) -> unknown throws never {
    match (value) {
        own c: baml.Clone => c.clone(),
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
    own original = cart("Ada");
    own copy = clone_unknown(original);
    original.items.push("milk");
    assert.equal(copy, cart("Ada"));

    own carts = [cart("Ada")];
    own carts_copy = clone_unknown(carts);
    carts[0].items.push("milk");
    assert.equal(carts_copy, [cart("Ada")]);

    own counts = { "a": 1 };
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
    own plain = Plain { n: 1 };
    own plains = [plain];
    own plains_by_name = { "a": plain };
    assert.equal(clone_unknown(plain), "not Clone");
    assert.equal(clone_unknown(plains), "not Clone");
    assert.equal(clone_unknown(plains_by_name), "not Clone");
    assert.is_true(!can_clone(plain));
    assert.is_true(!can_clone(plains));
}

// ─── unions ───────────────────────────────────────────────────────────────────

// Every member of the union implements `Clone`, so the call runs the one the
// value has.
function clone_either(value: Cart | int) -> Cart | int throws never {
    value.clone()
}

function clone_optional(value: Cart?) -> Cart? throws never {
    value.clone()
}

test "a union of types that implement Clone can be cloned" {
    own original = cart("Ada");
    own copy = clone_either(original);
    own optional_copy = clone_optional(original);
    original.items.push("milk");
    assert.equal(copy, cart("Ada"));
    assert.equal(optional_copy, cart("Ada"));
    assert.equal(clone_either(1), 1);
    assert.equal(clone_optional(null), null);
}

test "a list and a map of a union can be cloned" {
    own mixed: (Cart | int | null)[] = [cart("Ada"), 1, null];
    own mixed_copy = mixed.clone();
    if (own c: Cart = mixed[0]) {
        c.items.push("milk");
    }
    assert.equal(mixed_copy, [cart("Ada"), 1, null]);

    own by_name: map<string, Cart?> = { "a": cart("Ada"), "b": null };
    own by_name_copy = by_name.clone();
    by_name["a"] = null;
    assert.equal(by_name_copy, { "a": cart("Ada"), "b": null });

    own copies = twice(clone_either(cart("Ada")));
    assert.equal(copies.length(), 2);
}

test "match finds Clone in a list of a union only when every member has it" {
    own yes: (Cart | int)[] = [1];
    own no: (Cart | Plain)[] = [cart("Ada")];
    assert.is_true(can_clone(yes));
    assert.is_true(!can_clone(no));
    assert.equal(clone_unknown(yes), yes);
    assert.equal(clone_unknown(no), "not Clone");
}

type Tree = int | Tree[] | map<string, Tree>;

test "a recursive type can be cloned" {
    own tree: Tree = [1, { "a": [2] }];
    own copy = tree.clone();
    assert.equal(copy, tree);

    own trees: Tree[] = [[1], { "a": 2 }];
    own trees_copy = trees.clone();
    trees.push(3);
    assert.equal(trees_copy.length(), 2);
    assert.is_true(can_clone(trees));
}

// ─── enums and tuples ─────────────────────────────────────────────────────────

enum Color {
    Red,
    Green,
}

test "every enum can be cloned" {
    own color = Color.Red;
    assert.equal(color.clone(), Color.Red);
    assert.equal([Color.Red, Color.Green].clone(), [Color.Red, Color.Green]);
    assert.equal(twice(Color.Green), [Color.Green, Color.Green]);
    assert.is_true(can_clone(color));
    assert.equal(clone_unknown(color), Color.Red);
    assert.equal(clone_unknown([color]), [Color.Red]);
}

test "the clone of a value that can't change has the same type" {
    own kind: "small" | "big" = "small";
    own again: "small" | "big" = kind.clone();
    own red: Color.Red = Color.Red;
    own red_again: Color.Red = red.clone();
    own one: 1 | "one" | null = 1;
    own one_again: 1 | "one" | null = one.clone();
    assert.equal(again, "small");
    assert.equal(red_again, Color.Red);
    assert.equal(one_again, 1);
}

test "a tuple clones its elements" {
    own pair = (cart("Ada"), [1]);
    own copy = pair.clone();
    pair.0.items.push("milk");
    pair.1.push(2);
    assert.equal(copy, (cart("Ada"), [1]));
    assert.equal((1, "a", true, 2.5, Color.Red, null).clone(), (1, "a", true, 2.5, Color.Red, null));
}

// ─── the clone that the compiler writes ───────────────────────────────────────

class Order {
    cart: Cart,
    notes: string[],
    by_day: map<string, int[]>,
    color: Color,
    gift: Cart?,
    kind: "order",
    first: Color.Red,
    size: "small" | "big",
    place: (int, int),

    implements baml.Clone {}
}

function order() -> Order throws never {
    Order {
        cart: cart("Ada"),
        notes: ["call"],
        by_day: { "monday": [1] },
        color: Color.Green,
        gift: null,
        kind: "order",
        first: Color.Red,
        size: "big",
        place: (1, 2),
    }
}

test "an empty block clones every field" {
    own original = order();
    own copy = original.clone();
    assert.equal(copy, original);

    original.cart.items.push("milk");
    original.notes.push("ring");
    original.by_day["monday"].push(2);
    original.gift = cart("Grace");
    assert.equal(copy, order());
    assert.equal(clone_unknown(copy), order());
}

class Nothing {
    implements baml.Clone {}
}

class Chain {
    value: int[],
    next: Chain?,

    implements baml.Clone {}
}

test "an empty block works without fields and for a class that holds itself" {
    assert.equal(Nothing {}.clone(), Nothing {});

    own chain = Chain { value: [1], next: Chain { value: [2], next: null } };
    own copy = chain.clone();
    chain.next?.value.push(3);
    assert.equal(copy, Chain { value: [1], next: Chain { value: [2], next: null } });
}

class Pair<A, B extends baml.ToString> {
    first: A,
    second: B[],

    implements baml.Clone {}
}

test "a generic class can be cloned when its type arguments can" {
    own pair = Pair { first: cart("Ada"), second: [1] };
    own copy = pair.clone();
    pair.first.items.push("milk");
    pair.second.push(2);
    assert.equal(copy, Pair { first: cart("Ada"), second: [1] });

    assert.is_true(can_clone(pair));
    assert.is_true(!can_clone(Pair { first: Plain { n: 1 }, second: [1] }));
}
