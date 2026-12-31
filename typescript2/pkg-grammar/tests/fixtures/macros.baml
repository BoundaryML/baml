/// Logs what a function returns.
macro function logged(f: ast.Function, level: int = 1) -> ast.Item[] {
    own label = f.name.to_string();
    own body = f.body;
    [
        f.with_body(quote {
            own result = $body;
            log.info(`${$label} returned ${result}`);
            result
        }),
    ]
}

#[logged]
#[tools.traced("add", level = 2)]
function add(a: int, b: int) -> int {
    a + b
}

#[patch]
class Order {
    id: int,

    #[logged]
    function label(self) -> string {
        own quote = "x";
        quote
    }
}

type Id = int

macro function same(f: ast.Function) -> ast.Item[] {
    [f]
}

type Other = string

#[same((1), "]", ["a", { "b": 2 }])]
interface Named {
    #[same]
    function name(self) -> string {
        if quote { "a" } else { "b" }
    }
}

implements Named for Order {
    #[same]
    function name(self) -> string {
        own object = quote { a: 1 };
        match (quote { 1 }) { _ => "c" }
    }
}

#[same] function g() -> int { 1 }
#[same] class Pair { a: int }
#[same] enum Side { Left }
