/// What a macro of this package calls while it runs.
function _plural(name: string) -> string {
    `${name}s`
}

/// What the code that `counted` makes calls.
function note(name: string, calls: string[]) -> void {
    calls.push(name);
}

/// Adds the name of the function to its last parameter.
macro function counted(f: baml.ast.Function, times: int = 1) -> baml.ast.Item[] {
    let name = f.name;
    let label = name.to_string();
    let body = f.body;
    let calls = f.params.at(f.params.length() - 1)?.name ?? name;
    [
        f.with_body(quote {
            for (let i = 0; i < $times; i += 1) {
                note($label, $calls);
            }
            root.inner.nested($calls);
            $body
        }),
    ]
}

/// Adds a class that holds a list of this one.
macro function listed(c: baml.ast.Class) -> baml.ast.Item[] {
    let field = baml.ast.Field.new("items", baml.ast.Type.new(`${c.name}[]`));
    [c, baml.ast.Class.new(_plural(c.name.to_string()), [field])]
}

function origin() -> string {
    "tools"
}

/// A quote for macros of other packages: `origin` is the one above.
function origin_code() -> baml.ast.Block {
    quote { origin() }
}

class Entry {
    name: string,
}

/// Uses a type of this package in a signature.
macro function lists(f: baml.ast.Function) -> baml.ast.Item[] {
    let name = f.name.to_string();
    [
        f,
        baml.ast.Function.new(
            `${name}_entries`,
            [],
            baml.ast.Type.of(quote {
                let _: Entry[] = [];
            }),
            quote { [Entry { name: $name }] },
        ),
    ]
}
