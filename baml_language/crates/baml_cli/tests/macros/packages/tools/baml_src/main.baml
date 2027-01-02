/// What a macro of this package calls while it runs.
function _plural(name: string) -> string {
    `${name}s`
}

/// What the code that `counted` makes calls.
function note(name: string, mut calls: string[]) -> void {
    calls.push(name);
}

/// Adds the name of the function to its last parameter.
macro function counted(f: ast.Function, times: int = 1) -> ast.Item[] {
    let name = f.name.clone();
    let label = name.to_string();
    let body = f.body.clone();
    let calls = f.params.at(f.params.length() - 1)?.name.clone() ?? name.clone();
    [
        f.with_body(quote {
            for (let i = 0; i < $times; i += 1) {
                note($label, mut $calls);
            }
            root.inner.nested(mut $calls);
            $body
        }),
    ]
}

/// Adds a class that holds a list of this one.
macro function listed(c: ast.Class) -> ast.Item[] {
    let field = ast.Field.new("items", ast.Type.new(`${c.name}[]`));
    [
        c.clone(),
        ast.Class.new(_plural(c.name.to_string()), [field]),
    ]
}

function origin() -> string {
    "tools"
}

/// A quote for macros of other packages: `origin` is the one above.
function origin_code() -> ast.Block {
    quote { origin() }
}

class Entry {
    name: string,
}

/// Uses a type of this package in a signature.
macro function lists(f: ast.Function) -> ast.Item[] {
    let name = f.name.to_string();
    [
        f.clone(),
        ast.Function.new(
            `${name}_entries`,
            [],
            ast.Type.of(quote {
                let _: Entry[] = [];
            }),
            quote { [Entry { name: $name }] },
        ),
    ]
}
