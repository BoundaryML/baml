/// Logs what a function returns.
macro function logged(f: ast.Function, level: int = 1) -> ast.Item[] {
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
