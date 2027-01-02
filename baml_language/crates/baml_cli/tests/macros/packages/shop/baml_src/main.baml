// Declarations changed by macros of this package and of `tools`.

/// A class with every field optional.
macro function patch(c: ast.Class) -> ast.Item[] {
    let fields = c.fields.map((f) -> { f.with_type(ast.optional(f.type)) });
    [c.clone(), ast.Class.new(`${c.name}Patch`, fields)]
}

/// Declares variables with the names of what the functions below use.
macro function busy(f: ast.Function) -> ast.Item[] {
    let body = f.body.clone();
    [
        f.with_body(quote {
            let start = 100;
            let twice = (n: int) -> { n * 2 };
            let pair = Pair { start, end: start };
            let sum = match (pair) {
                Pair {
                    start: borrow start,
                    end: borrow end,
                } => start + end,
            };
            let result = $body;
            helper(result) + twice(start) - sum
        }),
    ]
}

class Pair {
    start: int,
    end: int,
}

function helper(n: int) -> int {
    n + 1000
}

macro function between(f: ast.Function, before: string, after: string) -> ast.Item[] {
    let body = f.body.clone();
    [f.with_body(quote { $before + $body + $after })]
}

macro function also_as(f: ast.Function, name: string) -> ast.Item[] {
    [f.clone(), f.with_name(name)]
}

const AMOUNT: int = 5;

/// Uses a constant of the package, and a quote of another one.
macro function borrowed(f: ast.Function, text: string) -> ast.Item[] {
    let theirs = tools.origin_code();
    let sum = ast.Expr.new("1 // one");
    [
        f.with_body(quote {
            `${$theirs} ${origin()} ${$AMOUNT + $sum} ${$text}`
        }),
    ]
}

function origin() -> string {
    "shop"
}

#[borrowed(
    // The line break is part of the text.
    `
        a
        b
    `, // The last one.
)]
function borrows() -> string {
    ""
}

/// An order.
#[patch]
#[tools.listed]
class Order {
    /// The number of the order.
    id: int,
    note: string?,
    price: int | float,
    total: (() -> int? throws never)?,
}

/// `start`, `twice` and `helper` are not those of the macro.
#[busy]
function add(start: int, twice: int) -> int {
    // A comment before the last line.
    let helper = 1;
    start + twice + helper // A comment after it.
}

#[between("<", ">")]
#[between("(", after = ")")]
function brackets(text: string) -> string {
    text
}

#[tools.counted(times = 2)]
function count(n: int, mut calls: string[]) -> int {
    n + calls.length()
}

class Counter {
    value: int,

    #[also_as("plus")]
    #[busy]
    function add(self, n: int) -> int {
        self.value + n
    }

    implements baml.ToString {
        #[between("Counter ", "!")]
        function to_string(self) -> string throws never {
            baml.String.from(self.value)
        }
    }
}

function line_after_macros() -> int {
    __LINE__
}

test "a macro adds classes" {
    let patch = OrderPatch {
        id: null,
        note: null,
        price: 1.5,
        total: null,
    };
    let orders = Orders {
        items: [
            Order {
                id: 1,
                note: null,
                price: 2,
                total: null,
            },
        ],
    };
    assert.equal(patch.id, null);
    assert.equal(orders.items[0].id, 1);
}

test "variables of a macro and of the function are apart" {
    assert.equal(add(1, 2), 1004);
    assert.equal(Counter { value: 1 }.add(2), 1003);
    assert.equal(Counter { value: 1 }.plus(2), 1003);
}

test "the first macro runs first" {
    assert.equal(brackets("a"), "(<a>)");
    assert.equal(`${Counter { value: 3 }}`, "Counter 3!");
}

test "quoted code uses the package of its macro" {
    let calls: string[] = [];
    assert.equal(count(1, mut calls), 4);
    assert.equal(calls, ["count", "count", "nested"]);
}

test "a macro uses constants and quotes of others" {
    assert.equal(borrows(), "tools shop 6 a\nb");
}

test "lines are those of the file" {
    assert.equal(line_after_macros(), 123);
}
