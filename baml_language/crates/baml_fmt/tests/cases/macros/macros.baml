/// Logs.
macro   function logged(f:ast.Function)->ast.Item[]{
own name=f.name.to_string();
own body=f.body;
[f.with_body(quote{
log.info( $name );   // The name.

$body
})]
}
macro function small(f: ast.Function) -> ast.Item[] { own q = quote { $f }; [f.with_body(quote { 1 })] }

/// Docs.
#[ logged ]
#[tools . deprecated( "use add2" ,level=2 )]
function add(a: int, b: int) -> int { a + b }
#[patch] class Order {
#[skip] id: int
#[logged] function f(self) -> int { 1 }
}
