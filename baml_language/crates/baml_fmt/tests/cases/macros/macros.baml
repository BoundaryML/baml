/// Logs.
macro   function logged(f:baml.ast.Function)->baml.ast.Item[]{
let name=f.name.to_string();
let body=f.body;
[f.with_body(quote{
log.info( $name );   // The name.

$body
})]
}
macro function small(f: baml.ast.Function) -> baml.ast.Item[] { let q = quote { $f }; [f.with_body(quote { 1 })] }

/// Docs.
#[ logged ]
#[tools . deprecated( "use add2" ,level=2 )]
function add(a: int, b: int) -> int { a + b }
#[patch] class Order {
#[skip] id: int
#[logged] function f(self) -> int { 1 }
}
