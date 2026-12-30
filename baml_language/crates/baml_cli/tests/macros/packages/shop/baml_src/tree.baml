// Macros that look into a body and change parts of it.

function old_price(n: int) -> int {
    n
}

function new_price(n: int) -> int {
    n * 10
}

function same<T>(value: T) -> T {
    value
}

macro function uses_new_price(f: baml.ast.Function) -> baml.ast.Item[] {
    [
        f.with_body(f.body.map((n) -> {
            if (n.is_call("old_price")) {
                n.with_callee("new_price")
            } else {
                n
            }
        })),
    ]
}

#[uses_new_price]
function prices(n: int) -> int {
    let old = old_price(n); // stays
    if (n > 1) {
        old + old_price(2)
    } else {
        same<int>(old_price(1))
    }
}

macro function doubles_returns(f: baml.ast.Function) -> baml.ast.Item[] {
    [
        f.with_body(f.body.map(
            (n) -> {
                let value: baml.ast.Node = n.get("value") else {
                    return n;
                };
                if (n.kind == "ReturnExpr") {
                    n.with("value", quote { 2 * $value })
                } else {
                    n
                }
            },
            skip = ["LambdaExpr"],
        )),
    ]
}

#[doubles_returns]
function sum(a: int, b: int) -> int {
    let inner = () -> int {
        return 100;
    };
    if (a == 0) {
        return b;
    }
    return a + b + inner();
}

macro function counts_lines(f: baml.ast.Function) -> baml.ast.Item[] {
    let steps = f.params[0].name;
    [
        f.with_body(f.body.with_lines(
            f.body.lines().flat_map((line) -> baml.ast.Code[] {
                [
                    quote {
                        $steps.push("line");
                    },
                    line,
                ]
            }),
        )),
    ]
}

#[counts_lines]
function counted(steps: string[]) -> int {
    let a = 1;
    a + 1
}

macro function without_logs(f: baml.ast.Function) -> baml.ast.Item[] {
    [
        f.with_body(f.body.map((n) -> {
            if (n.is_call("calls.push")) {
                null
            } else {
                n
            }
        })),
    ]
}

#[without_logs]
function quiet(calls: string[]) -> int {
    calls.push("start");
    let n = 1;
    calls.push("end");
    n
}

/// The text of a body after each of many changes.
macro function shows_changes(f: baml.ast.Function) -> baml.ast.Item[] {
    let block = (text: string) -> baml.ast.Node { baml.ast.Expr.new(text).node() };
    let swap = (text: string, from: string, to: baml.ast.Code) -> string {
        block(text)
            .map((n) -> {
                if (n.kind == "PathExpr" && n.to_string() == from) {
                    to
                } else {
                    n
                }
            })
            .to_string()
    };
    let caught = (f: () -> string throws unknown) -> string {
        { f() } catch_all_panics (e) {
            let panic: baml.panics.UserPanic => panic.message,
            _ => `${e}`,
        }
    };
    let calls = f.body
        .all("CallExpr")
        .map((n) -> { n.to_string() })
        .join(" ");
    let texts = [
        swap("a * b", "a", baml.ast.Expr.new("x - y")),
        swap("[a, /* two */ b]", "a", baml.ast.Expr.new("x")),
        block("f() + g(a, b)")
            .map((n) -> {
                if (n.kind == "CallExpr") {
                    n.with("args", [baml.ast.Expr.new("ctx"), ...n.list("args")])
                } else {
                    n
                }
            })
            .to_string(),
        f.body.rename("n", "count").to_string(),
        caught(() -> { f.body.rename("n", "other").to_string() }),
        caught(() -> { block("a +").to_string() }),
        calls,
    ];
    let parts = texts.map((text) -> { baml.ast.Expr.new(baml.json.stringify(text)) });
    [
        f,
        f
            .with_name("changes")
            .with_returns(baml.ast.Type.new("string[]"))
            .with_params([])
            .with_body(quote { [$parts] }),
    ]
}

#[shows_changes]
function shown(n: int) -> int {
    let other = same((n) -> { n + 1 });
    other(n) // last
}

macro function with_total(c: baml.ast.Class) -> baml.ast.Item[] {
    let int_type = baml.ast.Type.new("int");
    let more = baml.ast.Name.new("more");
    let total = baml.ast.Function.new(
        "total",
        [
            baml.ast.Param.new("self", null),
            baml.ast.Param.new(more, int_type),
        ],
        int_type,
        quote { self.price + $more },
    );
    let to_string = baml.ast.Function.new(
        "to_string",
        [baml.ast.Param.new("self", null)],
        baml.ast.Type.new("string"),
        quote { `costs ${self.price}` },
    );
    [
        c.with_methods([...c.methods, total]),
        baml.ast.Implements.new(
            baml.ast.Type.new("baml.ToString"),
            baml.ast.Type.new(c.name.to_string()),
            [to_string],
        ),
        baml.ast.TypeAlias.new("ThingAlias", baml.ast.Type.new(c.name.to_string())),
        baml.ast.Let.new("THING_COUNT", int_type, baml.ast.Expr.new("3")),
        baml.ast.Test.new("a test that a macro made", quote {
            assert.equal(1 + 1, 2);
        }),
    ]
}

#[with_total]
class Thing {
    price: int,

    #[calls_twin]
    function make() -> Thing {
        Thing { price: 7 }
    }
}

/// A method knows its class, so that a macro can call another method of it.
macro function calls_twin(f: baml.ast.Function) -> baml.ast.Item[] {
    let twin = `inner_${f.name}`;
    let call = baml.ast.Expr.new(`${f.class_name ?? "none"}.${twin}`);
    [f.with_name(twin), f.with_body(quote { $call() })]
}

test "a macro changes parts of a body" {
    assert.equal(prices(5), 70);
    assert.equal(prices(1), 10);
    assert.equal(sum(0, 3), 6);
    assert.equal(sum(1, 2), 206);
    let calls: string[] = [];
    assert.equal(quiet(calls), 1);
    assert.equal(calls, []);
}

test "changed code means what it says" {
    assert.equal(changes(), [
        "(x - y) * b",
        "[x, /* two */ b]",
        "f(ctx) + g(ctx, a, b)",
        "{\n    let other = same((n) -> { n + 1 });\n    other(count) // last\n}",
        "cannot rename `n` to `other`: `let other = same((n) -> { n + 1 })` would mean something else",
        "`a +` is not an expression: expected expression, found the end",
        "same((n) -> { n + 1 }) other(n)",
    ]);
}

function starred(text: string) -> string {
    "*" + text + "*"
}

/// Puts other code in the places of a template.
macro function stars(f: baml.ast.Function) -> baml.ast.Item[] {
    let nothing: baml.ast.Expr[] = [];
    let first = f.body.map((n) -> {
        if (n.kind == "TemplateInterp") {
            let value = n.get("tail")?.to_expr() ?? baml.ast.Expr.new("0");
            quote { starred($value) }
        } else if (n.kind == "BacktickString") {
            n.with("parts", [
                ...n.list("parts"),
                quote { [$nothing /* none, */, "end"][0] },
            ])
        } else {
            n
        }
    });
    let looped = f.body.map((n) -> {
        if (n.kind == "PathExpr") {
            quote {
                for (let _ in [1]) {}
                $n
            }
        } else {
            n
        }
    });
    [
        f.with_body(quote {
            if (true) {
                let _ = 1;
            }
            $first + $looped
        }),
    ]
}

#[stars]
function greets(name: string) -> string {
    `hello ${name}!`
}

test "a macro changes the parts of a template" {
    assert.equal(greets("bob"), "hello *bob*!endhello bob!");
}

test "a macro makes every kind of declaration" {
    let thing: ThingAlias = Thing.make();
    assert.equal(thing.total(THING_COUNT), 10);
    assert.equal(`${thing}`, "costs 7");
}

/// The usual wrapper of a function, which has the type that the function returns.
macro function wrapped(f: baml.ast.Function) -> baml.ast.Item[] {
    let body = f.body;
    let returns = f.returns;
    [
        f.with_body(quote {
            let result: $returns = $body;
            result
        }),
    ]
}

class Holder<T> {
    first: T,

    #[wrapped]
    function of(value: T) -> Self {
        Holder<T> { first: value }
    }
}

macro function renames_item(a: baml.ast.AssocType) -> baml.ast.AssocType[] {
    [a.with_name("Entry").with_docs("Made.")]
}

interface Shelf {
    #[renames_item]
    type Item;

    #[wrapped_signature]
    function top(self) -> Self.Entry throws never;
}

macro function wrapped_signature(f: baml.ast.Function) -> baml.ast.Item[] {
    if (f.body.to_string() != "") {
        baml.sys.panic("a method without a body has an empty one");
    }
    [f.with_name("first")]
}

class Books {
    names: string[],

    implements Shelf {
        #[renames_item]
        type Item = string;

        #[wrapped]
        function first(self) -> string throws never {
            self.names[0] ?? "none"
        }
    }
}

#[tools.lists]
function listed() -> int {
    1
}

test "macros go on methods and types of every kind" {
    assert.equal(Holder<int>.of(4).first, 4);
    assert.equal(listed_entries()[0].name, "listed");
    assert.equal(Books { names: ["a"] }.first(), "a");
}
