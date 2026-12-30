// Declarations changed by macros of this package and of `tools`.

/// A class with every field optional.
macro function patch(c: baml.ast.Class) -> baml.ast.Item[] {
    let fields = c.fields.map((f) -> { f.with_type(baml.ast.optional(f.type)) });
    [c, baml.ast.Class.new(`${c.name}Patch`, fields)]
}

/// Declares variables with the names of what the functions below use.
macro function busy(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    [
        f.with_body(quote {
            let start = 100;
            let twice = (n: int) -> { n * 2 };
            let pair = Pair { start, end: start };
            let sum = match (pair) {
                Pair { start, end } => start + end,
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

macro function between(f: baml.ast.Function, before: string, after: string) -> baml.ast.Item[] {
    let body = f.body;
    [f.with_body(quote { $before + $body + $after })]
}

/// Works on any declaration.
macro function described(item: baml.ast.Item, text: string) -> baml.ast.Item[] {
    match (item) {
        let f: baml.ast.Function => [f.with_docs(text)],
        let c: baml.ast.Class => [c.with_docs(text)],
        let e: baml.ast.Enum => [e.with_docs(text)],
        let i: baml.ast.Interface => [i.with_docs(text)],
        let i: baml.ast.Implements => [i.with_docs(text)],
        let t: baml.ast.TypeAlias => [t.with_docs(text)],
        let l: baml.ast.Let => [l.with_docs(text)],
        let t: baml.ast.Test => [t.with_docs(text)],
        let a: baml.ast.AssocType => [a.with_docs(text)],
    }
}

macro function also_as(f: baml.ast.Function, name: string) -> baml.ast.Item[] {
    [f, f.with_name(name)]
}

const AMOUNT: int = 5;

/// Uses a constant of the package, and a quote of another one.
macro function borrowed(f: baml.ast.Function, text: string) -> baml.ast.Item[] {
    let theirs = tools.origin_code();
    let sum = baml.ast.Expr.new("1 // one");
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
function count(n: int, calls: string[]) -> int {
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

#[described("An enum.")]
enum Color {
    Red,
    /// Not red.
    Blue,
}

#[described("An interface.")]
interface Named {
    function name(self) -> string throws never;
}

#[described("An implementation.")]
implement Named for Order {
    function name(self) -> string throws never {
        "order"
    }
}

#[described("Generic.")]
type Pairs<T> = T[][];

#[described("A constant.")]
const LIMIT: int = 10;

#[described("Generic too.")]
function first<T>(values: T[]) -> T? throws never {
    values.at(0)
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
    assert.equal(orders.items[0].name(), "order");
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
    assert.equal(count(1, calls), 4);
    assert.equal(calls, ["count", "count", "nested"]);
}

test "a macro uses constants and quotes of others" {
    assert.equal(borrows(), "tools shop 6 a\nb");
}

test "every kind of declaration" {
    let pairs: Pairs<int> = [[LIMIT]];
    assert.equal(first(pairs), [10]);
    assert.equal(`${Color.Blue}`, "Blue");
}

test "lines are those of the file" {
    assert.equal(line_after_macros(), 165);
}
