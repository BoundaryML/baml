// What the compiler calls: the value of a `quote`, and the text of what a macro
// returned.

/// What a `$name` in a `quote` can stand for.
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
            // `if (a) { b() } (c)` would call what is before the parenthesis.
            if (
                code.length() > 0
                    && code[0].text.starts_with("(")
                    && texts[i - 1].trim().ends_with("}")
            ) {
                out.push(_made_up("\n"));
            }
            for (let piece in code) {
                out.push(piece);
            }
            // The comma after a list of nothing: `f($args, 1)`.
            if (code.is_empty()) {
                let start = _start_of_code(text);
                if (text.slice(start, start + 1) == ",") {
                    text = text.slice(0, start) + " " + text.slice(start + 1, text.length());
                }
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

/// (internal) Where the first code in `text` is, after blanks and comments.
function _start_of_code(text: string) -> int throws never {
    let at = 0;
    while (at < text.length()) {
        let end = if (" \t\r\n".includes(text.slice(at, at + 1))) {
            at + 1
        } else if (text.slice(at, at + 2) == "//") {
            _after_text(text, "\n", at + 2)
        } else if (text.slice(at, at + 2) == "/*") {
            _after_text(text, "*/", at + 2)
        } else {
            return at;
        };
        at = end;
    }
    at
}

/// (internal) Where the first `end` from `at` on ends in `text`, or the end of it.
function _after_text(text: string, end: string, at: int) -> int throws never {
    let parts = text.slice(at, text.length()).split(end);
    if (parts.length() < 2) {
        text.length()
    } else {
        at + parts[0].length() + end.length()
    }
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
    if (block._pieces.is_empty()) {
        baml.sys.panic("a function without a body has no code to put into a quote");
    }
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

/// (internal) `main` for the `baml` command that started this program. Each answer is
/// sent when it is there, since the next macro can end this program.
function _serve(main: (requests: string) -> string throws unknown) -> null throws unknown {
    for (let request in baml.json.decode<_Request[]>(_reply("ready") ?? "[]")) {
        _reply(`answer ${main(baml.json.stringify([request]))}`);
    }
    _reply("end");
    null
}

/// (internal) Runs the macros that the compiler asks for. The answer to each is an
/// `_Ok` or an `_Err`.
function _answers(
    requests: string,
    run: (call: int, item: string) -> _Output[] throws unknown,
) -> string {
    let answers = baml.json.decode<_Request[]>(requests).map((request) -> {
        {
            let answer: _Ok | _Err = _Ok {
                Ok: run(request.call, request.item),
            };
            answer
        } catch_all_panics (e) {
            // The program that this runs in was told to stop.
            baml.panics.Cancelled => {
                _end_if_cancelled();
                _Err { Err: _message(e) }
            },
            _ => _Err { Err: _message(e) },
        }
    });
    baml.json.stringify(answers)
}

/// (internal) Throws if the task that runs this was told to stop. A macro can also
/// wait for another task that was.
function _end_if_cancelled() -> void throws never {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
}

/// (internal) What to say about `error`, which a macro threw.
function _message(error: unknown) -> string throws never {
    if let panic: baml.panics.UserPanic = error {
        return panic.message;
    }
    { `${error}` } catch_all_panics (e) {
        _ => "it threw an error that has no text",
    }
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
                ...c.fields.flat_map(_field),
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
            pieces: [
                ..._docs(i.docs),
                ...i._head,
                ...i.name._pieces,
                ..._generics(i.generics),
                ..._listed(" requires ", i.parents.map((one) -> { one._pieces })),
                _made_up(" { "),
                ...i.types.flat_map(_assoc_type),
                ...i.fields.flat_map(_field),
                ...i.methods.flat_map(_function),
                _made_up("}"),
            ],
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
                ..._generics(t.generics),
                ..._after(" = ", t.type._pieces),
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
            pieces: _assoc_type(a),
        },
        let t: Test => _Output {
            kind: "Test",
            pieces: [
                ..._docs(t.docs),
                ...t._head,
                ...t.name._pieces,
                ..._listed(" with ", t.runners.map((one) -> { one._pieces })),
                _made_up(" "),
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

/// (internal) `prefix` and all of `codes` with commas, or nothing without any.
function _listed(prefix: string, codes: _Piece[][]) -> _Piece[] throws never {
    if (codes.is_empty()) {
        []
    } else {
        [_made_up(prefix), ..._separated(codes, ", ")]
    }
}

/// (internal)
function _field(f: Field) -> _Piece[] throws never {
    [
        ..._docs(f.docs),
        ...f._macros,
        ..._tags(f.tags),
        ...f.name._pieces,
        ..._after(": ", f.type._pieces),
        _made_up(", "),
    ]
}

/// (internal)
function _assoc_type(a: AssocType) -> _Piece[] throws never {
    [
        ..._docs(a.docs),
        ...a._head,
        ...a.name._pieces,
        ..._after(" extends ", a.bound?._pieces),
        ..._after(" = ", a.type?._pieces),
        _made_up(","),
    ]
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
        ..._generics(i.generics),
        ..._after(" ", i.interface_type._pieces),
        ..._after(" for ", i.target?._pieces),
        _made_up(" { "),
        ...i.types.flat_map(_assoc_type),
        ...i.links.flat_map((link) -> {
            [
                ..._docs(link.docs),
                ...link.name._pieces,
                ..._after(" as ", link.class_field._pieces),
                _made_up(", "),
            ]
        }),
        ...i.methods.flat_map(_function),
        _made_up("}"),
    ]
}
