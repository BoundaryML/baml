// A macro is compiled with only what it uses. What it computes is the same as
// when the program runs.

type Num = int;

type size = int;

class Square<T> {
    side: T,
}

interface Area {
    function area(self) -> int throws never;
}

implement baml.ToString for Square<Num> {
    function to_string(self) -> string throws never {
        "square"
    }
}

/// `Order` is not the class, which has macros on it.
implement<Order> Area for Square<Order> {
    function area(self) -> int throws never {
        4
    }
}

function doubled(size: size) -> int {
    let other: size = size;
    size + other
}

function first_of<Order>(own values: Order[]) -> Order? {
    match (own values) {
        [own one, ..] => one,
        _ => null,
    }
}

function facts() -> string {
    let square = Square<int> { side: 3 };
    `${square} ${square.area()} ${doubled(2)} ${first_of<int>([7]) ?? 0}`
}

macro function computed(f: ast.Function) -> ast.Item[] {
    let text = facts();
    [f.with_body(quote { $text })]
}

#[computed]
function computed_facts() -> string {
    ""
}

test "a macro computes what the program does" {
    assert.equal(facts(), "square 4 4 7");
    assert.equal(computed_facts(), facts());
}

macro function spliced(f: ast.Function) -> ast.Item[] {
    let type = f.returns.clone();
    let below = -2;
    let body = f.body.clone();
    [
        f.with_body(quote {
            let list: $type[] = [$below];
            let one: $type? = list.at(0);
            let of: int | string = 5 - $below;
            let twice = (of: int) -> { of * 2 };
            match (of) {
                borrow of: int => twice(of) + $body,
                borrow of: string => 0,
            }
        }),
    ]
}

#[spliced]
function of() -> int {
    // A comment.
    100 // And another one.
}

test "values and types go into a quote as they are" {
    assert.equal(of(), 114);
}

/// Changes a copy in place.
macro function twin(f: ast.Function) -> ast.Item[] {
    let other = f.with_name(`${f.name}_twin`);
    other.params[0].default = ast.Expr.new("10 // ten");
    [f.clone(), other]
}

#[twin]
function plus_one(n: int = 1) -> int {
    n + 1
}

test "a copy shares nothing with the original" {
    assert.equal(plus_one(), 2);
    assert.equal(plus_one_twin(), 11);
}
