/// What a macro of this package calls while it runs.
function _plural(name: string) -> string {
    `${name}s`
}

/// What the code that `counted` makes calls.
function note(name: string, calls: string[]) -> void {
    calls.push(name);
}

/// Adds the name of the function to its last parameter.
macro function counted(f: ast.Function, times: int = 1) -> ast.Item[] {
    own name = f.name;
    own label = name.to_string();
    own body = f.body;
    own calls = f.params.at(f.params.length() - 1)?.name ?? name;
    [
        f.with_body(quote {
            for (own i = 0; i < $times; i += 1) {
                note($label, $calls);
            }
            root.inner.nested($calls);
            $body
        }),
    ]
}

/// Adds a class that holds a list of this one.
macro function listed(c: ast.Class) -> ast.Item[] {
    own field = ast.Field.new("items", ast.Type.new(`${c.name}[]`));
    [c, ast.Class.new(_plural(c.name.to_string()), [field])]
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
    own name = f.name.to_string();
    [
        f,
        ast.Function.new(
            `${name}_entries`,
            [],
            ast.Type.of(quote {
                own _: Entry[] = [];
            }),
            quote { [Entry { name: $name }] },
        ),
    ]
}
