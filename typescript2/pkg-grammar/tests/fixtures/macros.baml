/// Logs what a function returns.
macro function logged(f: baml.ast.Function, level: int = 1) -> baml.ast.Item[] {
    let label = f.name.to_string();
    let body = f.body;
    [
        f.with_body(quote {
            let result = $body;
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
        let quote = "x";
        quote
    }
}

type Id = int

macro function same(f: baml.ast.Function) -> baml.ast.Item[] {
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
        let object = quote { a: 1 };
        match (quote { 1 }) { _ => "c" }
    }
}

#[same] function g() -> int { 1 }
#[same] class Pair { a: int }
#[same] enum Side { Left }
