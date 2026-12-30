// What the compiler calls: the value of a `quote`, and the text of what a macro
// returned.

/// (internal) What a `$name` in a `quote` can stand for.
type Splice = string | int | float | bool | Name | Type | Expr | Expr[] | Block | Node;

/// (internal) The value of a `quote`. `texts` are the pieces around its splices,
/// so there is one more of them. The first starts with the `{`.
function _quote(file: string, hash: string, texts: string[], splices: Splice[]) -> Block
    throws never
{
    let out: _Piece[] = [];
    for (let i = 0; i < texts.length(); i += 1) {
        let text = texts[i];
        if (i > 0) {
            let code = _spliced(splices[i - 1], text);
            for (let piece in code) {
                out.push(piece);
            }
            // The comma after a list of nothing: `f($args, 1)`.
            if (code.is_empty() && text.trim().starts_with(",")) {
                text = text.replace(",", " ");
            }
        }
        out.push(_Piece {
            text: text,
            file: file,
            hash: hash,
            at: -1,
        });
    }
    Block { _pieces: out }
}

/// (internal) The code that stands where a splice was, before `next`.
function _spliced(splice: Splice, next: string) -> _Piece[] throws never {
    match (splice) {
        let text: string => [_made_up(_string_literal(text))],
        let value: bool => [_made_up(`${value}`)],
        let number: int | float => {
            let text = `${number}`
                .replace_all("Infinity", "1e999")
                .replace("NaN", "(0.0 / 0.0)");
            // `-1.abs()` is `-(1.abs())`.
            [
                _made_up(if (text.starts_with("-")) {
                    `(${text})`
                } else {
                    text
                }),
            ]
        },
        let name: Name => name._pieces,
        let type: Type => {
            let after = next.trim();
            let continues = ["[", "?", "|"].some((c) -> { after.starts_with(c) });
            if (continues && _is_open(type)) {
                [_made_up("("), ...type._pieces, _made_up(")")]
            } else {
                type._pieces
            }
        },
        // An operator next to it applies to all of it.
        let expr: Expr => _in_parens(expr),
        // The arguments of a call, or the elements of a list.
        let exprs: Expr[] => _separated(exprs.map(_in_parens), ", "),
        let block: Block => _statements(block),
        let node: Node => if (node.kind == "Block") {
            _statements(node.to_block())
        } else if (_parentheses(node, null) == null) {
            _pieces_of(node)
        } else {
            [_made_up("("), ..._pieces_of(node), _made_up(")")]
        },
    }
}

/// (internal)
function _in_parens(expr: Expr) -> _Piece[] throws never {
    [_made_up("("), ...expr._pieces, _made_up(")")]
}

/// (internal) `block` with a `;` after its `{`. Without one, `{ }` is a map where
/// an expression stands.
function _statements(block: Block) -> _Piece[] throws never {
    let first = block._pieces[0];
    let rest = _Piece {
        ...first,
        text: first.text.slice(1, first.text.length()),
        at: if (first.at < 0) { -1 } else { first.at + 1 },
    };
    [
        _Piece {
            ...first,
            text: "{",
        },
        _made_up(";"),
        rest,
        ...block._pieces.slice(1, block._pieces.length()),
    ]
}

/// (internal) One declaration that a macro returned.
class _Output {
    kind: string,
    pieces: _Piece[],
}

/// (internal) A macro to run: the number of its call, and what it goes on as JSON.
class _Request {
    call: int,
    item: string,
}

/// (internal)
class _Ok {
    Ok: _Output[],
}

/// (internal)
class _Err {
    Err: string,
}

/// (internal) `main` for the standard input, as the `baml` command reads it. Each
/// answer is sent when it is there, since the next macro can end this program. A
/// line in the errors says whose they are.
function _serve(main: (requests: string) -> string throws unknown) -> null throws unknown {
    // The command can be killed while a macro runs.
    root.io._end_with_input();
    for (let request in root.json.decode<_Request[]>(root.io.input(null))) {
        let answer = main(root.json.stringify([request]));
        root.io.eprint("\n@@baml-macro-next@@\n");
        root.io.print(`\n@@baml-macro-answer@@${answer}\n`);
    }
    root.io.print("\n@@baml-macro-end@@\n");
}

/// (internal) Runs the macros that the compiler asks for. The answer to each is an
/// `_Ok` or an `_Err`.
function _answers(
    requests: string,
    run: (call: int, item: string) -> _Output[] throws unknown,
) -> string {
    let answers = root.json.decode<_Request[]>(requests).map((request) -> {
        {
            let answer: _Ok | _Err = _Ok {
                Ok: run(request.call, request.item),
            };
            answer
        } catch_all_panics (e) {
            // The program that this runs in was told to stop.
            let end: root.panics.Cancelled => throw end,
            let panic: root.panics.UserPanic => _Err { Err: panic.message },
            _ => _Err { Err: `${e}` },
        }
    });
    root.json.stringify(answers)
}

/// (internal) The text of what a macro returned.
function _print(items: Item[]) -> _Output[] throws never {
    items.map(_print_item)
}

/// (internal)
function _print_item(item: Item) -> _Output throws never {
    match (item) {
        let f: Function => _Output {
            kind: "Function",
            pieces: _function(f),
        },
        let c: Class => _Output {
            kind: "Class",
            pieces: [
                ..._docs(c.docs),
                ..._tags(c.tags),
                ...c._head,
                ...c.name._pieces,
                ..._generics(c.generics),
                _made_up(" { "),
                ...c.fields.flat_map((f) -> {
                    [
                        ..._docs(f.docs),
                        ...f._macros,
                        ..._tags(f.tags),
                        ...f.name._pieces,
                        ..._after(": ", f.type._pieces),
                        _made_up(", "),
                    ]
                }),
                ...c.methods.flat_map(_function),
                ...c.implements.flat_map(_implements),
                _made_up("}"),
            ],
        },
        let e: Enum => _Output {
            kind: "Enum",
            pieces: [
                ..._docs(e.docs),
                ..._tags(e.tags),
                ...e._head,
                ...e.name._pieces,
                _made_up(" { "),
                ...e.variants.flat_map((v) -> {
                    [
                        ..._docs(v.docs),
                        ...v._macros,
                        ..._tags(v.tags),
                        ...v.name._pieces,
                        _made_up(", "),
                    ]
                }),
                _made_up("}"),
            ],
        },
        let i: Interface => _Output {
            kind: "Interface",
            pieces: [..._docs(i.docs), ...i._head, ...i.name._pieces, ...i._rest],
        },
        let i: Implements => _Output {
            kind: "Implements",
            pieces: _implements(i),
        },
        let t: TypeAlias => _Output {
            kind: "TypeAlias",
            pieces: [
                ..._docs(t.docs),
                ...t._head,
                ...t.name._pieces,
                ...t._rest,
                ...t.type._pieces,
                _made_up(";"),
            ],
        },
        let l: Let => _Output {
            kind: "Let",
            pieces: [
                ..._docs(l.docs),
                ...l._head,
                ...l.name._pieces,
                ..._after(": ", l.type?._pieces),
                ..._after(" = ", l.value._pieces),
                _made_up(";"),
            ],
        },
        let a: AssocType => _Output {
            kind: "AssocType",
            pieces: [
                ..._docs(a.docs),
                ...a._head,
                ...a.name._pieces,
                ..._after(" extends ", a.bound?._pieces),
                ..._after(" = ", a.type?._pieces),
                _made_up(","),
            ],
        },
        let t: Test => _Output {
            kind: "Test",
            pieces: [
                ..._docs(t.docs),
                ...t._head,
                ...t.name._pieces,
                ...t._with,
                ...t.body._pieces,
            ],
        },
    }
}

/// (internal)
function _docs(docs: string?) -> _Piece[] throws never {
    docs?.split("\n").map((line) -> {
        _made_up(`\n/// ${line}\n`)
    }) ?? []
}

/// (internal) `prefix` and the code, or nothing without code.
function _after(prefix: string, code: _Piece[]?) -> _Piece[] throws never {
    if (code == null) {
        []
    } else {
        [_made_up(prefix), ...code]
    }
}

/// (internal)
function _tags(tags: Tag[]) -> _Piece[] throws never {
    tags.flat_map((tag) -> {
        let args = tag.args.map((arg) -> {
            match (arg.name) {
                null => arg.value._pieces,
                let name: Name => [...name._pieces, ..._after(" = ", arg.value._pieces)],
            }
        });
        if (args.is_empty()) {
            [_made_up("@"), ...tag.name._pieces, _made_up(" ")]
        } else {
            [
                _made_up("@"),
                ...tag.name._pieces,
                _made_up("("),
                ..._separated(args, ", "),
                _made_up(") "),
            ]
        }
    })
}

/// (internal)
function _generics(generics: Generic[]) -> _Piece[] throws never {
    if (generics.is_empty()) {
        return [];
    }
    let params = generics.map((g) -> {
        let bounds = _separated(g.bounds.map((bound) -> { bound._pieces }), " & ");
        [
            ...g.name._pieces,
            _made_up(if (bounds.is_empty()) { "" } else { " extends " }),
            ...bounds,
        ]
    });
    [_made_up("<"), ..._separated(params, ", "), _made_up(">")]
}

/// (internal)
function _function(f: Function) -> _Piece[] throws never {
    let params = f.params.map((param) -> {
        [
            ...param.name._pieces,
            ..._after(": ", param.type?._pieces),
            ..._after(" = ", param.default?._pieces),
        ]
    });
    [
        ..._docs(f.docs),
        ...f._head,
        ...f._keywords,
        ...f.name._pieces,
        ..._generics(f.generics),
        _made_up("("),
        ..._separated(params, ", "),
        _made_up(")"),
        ..._after(
            " -> ",
            // The `throws` of `-> () -> int throws E` is that of the function returned.
            if (f.throws != null && _is_open(f.returns)) {
                [_made_up("("), ...f.returns._pieces, _made_up(")")]
            } else {
                f.returns._pieces
            },
        ),
        ..._after(" throws ", f.throws?._pieces),
        _made_up(" "),
        ...f.body._pieces,
    ]
}

/// (internal)
function _implements(i: Implements) -> _Piece[] throws never {
    [
        ..._docs(i.docs),
        ...i._head,
        ...i.interface_type._pieces,
        ..._after(" for ", i.target?._pieces),
        ...i._rest,
    ]
}
