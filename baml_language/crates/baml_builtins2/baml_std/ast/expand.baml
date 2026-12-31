// What the compiler calls: the value of a `quote`, and the text of what a macro
// returned.

/// What a `$name` in a `quote` can stand for.
type Splice = string | int | float | bool | Name | Type | Expr | Expr[] | Block | Node;

/// (internal) The value of a `quote`. `texts` are the pieces around its splices,
/// so there is one more of them. The first starts with the `{`.
function _quote(file: string, hash: string, texts: string[], splices: Splice[]) -> Block
    throws never
{
    own out: _Piece[] = [];
    for (own i = 0; i < texts.length(); i += 1) {
        own text = texts[i];
        if (i > 0) {
            own code = _spliced(splices[i - 1], text);
            // `if (a) { b() } (c)` would call what is before the parenthesis.
            if (
                code.pieces.length() > 0
                    && code.pieces[0].text.starts_with("(")
                    && texts[i - 1].trim().ends_with("}")
            ) {
                out.push(_made_up("\n"));
            }
            _append(out, code.pieces);
            // The comma after a list of nothing: `f($args, 1)`.
            if (code.pieces.is_empty()) {
                own start = _start_of_code(text);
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
    Block {
        _source: _Source { pieces: out },
    }
}

/// (internal) Where the first code in `text` is, after blanks and comments.
function _start_of_code(text: string) -> int throws never {
    own at = text.length() - text.trim_start().length();
    own end: string = match (text.slice(at, at + 2)) {
        "//" => "\n",
        "/*" => "*/",
        _ => return at,
    };
    own inside = at + 2;
    own length: int = text.slice(inside, text.length()).index_of(end) else {
        return text.length();
    };
    own after = inside + length + end.length();
    after + _start_of_code(text.slice(after, text.length()))
}

/// (internal) The code that stands where a splice was, before `next`.
function _spliced(splice: Splice, next: string) -> _Source throws never {
    match (splice) {
        own text: string => _joined([_string_literal(text)]),
        own value: bool => _joined([`${value}`]),
        own number: int | float => {
            own text = `${number}`
                .replace_all("Infinity", "1e999")
                .replace("NaN", "(0.0 / 0.0)");
            // `-1.abs()` is `-(1.abs())`.
            own code = _joined([text]);
            if (text.starts_with("-")) {
                _in_parens(code)
            } else {
                code
            }
        },
        own name: Name => name._source,
        own type: Type => {
            own after = next.trim();
            own continues = ["[", "?", "|"].some((c) -> { after.starts_with(c) });
            if (continues && _is_open(type)) {
                _in_parens(type._source)
            } else {
                type._source
            }
        },
        // An operator next to it applies to all of it.
        own expr: Expr => _in_parens(expr._source),
        // The arguments of a call, or the elements of a list.
        own exprs: Expr[] => _separated(exprs.map((expr) -> { _in_parens(expr._source) }), ", "),
        own block: Block => _statements(block),
        own node: Node => if (node.kind == "Block") {
            _statements(node.to_block())
        } else if (_parentheses(node, null) == null) {
            _source_of(node)
        } else {
            _in_parens(_source_of(node))
        },
    }
}

/// (internal) Puts `more` at the end of `list`.
function _append<T>(list: T[], more: T[]) -> void throws never {
    for (own one in more) {
        list.push(one);
    }
}

/// (internal) The part `text` of `piece`, which starts `offset` bytes after it.
function _cut(piece: _Piece, text: string, offset: int) -> _Piece throws never {
    _Piece {
        ...piece,
        text: text,
        at: if (piece.at < 0) {
            -1
        } else {
            piece.at + offset
        },
    }
}

/// (internal) `block` with a `;` after its `{`. Without one, `{ }` is a map where
/// an expression stands.
function _statements(block: Block) -> _Source throws never {
    own pieces = block._source.pieces;
    if (pieces.is_empty()) {
        baml.sys.panic("a function without a body has no code to put into a quote");
    }
    own first = pieces[0];
    _Source {
        pieces: [
            _cut(first, "{", 0),
            _made_up(";"),
            _cut(first, first.text.slice(1, first.text.length()), 1),
            ...pieces.slice(1, pieces.length()),
        ],
    }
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
    for (own request in baml.json.decode<_Request[]>(_reply("ready") ?? "[]")) {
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
    own answers = baml.json.decode<_Request[]>(requests).map((request) -> {
        {
            own answer: _Ok | _Err = _Ok {
                Ok: run(request.call, request.item),
            };
            answer
        } catch_all_panics (e) {
            _ => _failed(e),
        }
    });
    baml.json.stringify(answers)
}

/// (internal) The answer for a macro, or a run of macros, that `error` ended. Throws
/// if the task that runs this was told to stop: a macro can also wait for another
/// task that was.
function _failed(error: unknown) -> _Err throws never {
    if (error is baml.panics.Cancelled) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
    _Err {
        Err: _message(error),
    }
}

/// (internal) What a run of macros returns when `error` ended all of it.
function _all_failed(error: unknown) -> string throws never {
    // It ended this program too.
    if own end: baml.panics.Exit = error {
        throw end;
    }
    baml.json.stringify(_failed(error)) catch (e) {
        _ => baml.sys.panic("text can be written as JSON"),
    }
}

/// (internal) What to say about `error`, which a macro threw.
function _message(error: unknown) -> string throws never {
    if own panic: baml.panics.UserPanic = error {
        return panic.message;
    }
    { `${error}` } catch_all_panics (e) {
        _ => "it threw an error that has no text",
    }
}

/// (internal) The text of what a macro returned.
function _print(items: Item[]) -> _Output[] throws never {
    items.map((item) -> {
        match (item) {
            own f: Function => _output("Function", _function(f)),
            own c: Class => _output("Class", _class(c)),
            own e: Enum => _output("Enum", _enum(e)),
            own i: Interface => _output("Interface", _interface(i)),
            own i: Implements => _output("Implements", _implements(i)),
            own t: TypeAlias => _output("TypeAlias", _type_alias(t)),
            own g: Global => _output("Global", _global(g)),
            own t: Test => _output("Test", _test(t)),
            own a: AssocType => _output("AssocType", _assoc_type(a)),
        }
    })
}

/// (internal)
function _output(kind: string, source: _Source) -> _Output throws never {
    _Output {
        kind: kind,
        pieces: source.pieces,
    }
}

/// (internal)
function _function(f: Function) -> _Source throws never {
    own params = f.params.map((param) -> {
        _joined([
            param._head,
            param.name._source,
            _after(": ", param.type?._source),
            _after(" = ", param.default?._source),
        ])
    });
    // The clauses after `-> () -> int` are of the function returned.
    own lends = f._lends.text() != "";
    own returns = if ((lends || f.throws != null) && _is_open(f.returns)) {
        _in_parens(f.returns._source)
    } else {
        f.returns._source
    };
    _joined([
        _docs(f.docs),
        f._head,
        f.name._source,
        _generics(f.generics),
        "(",
        _separated(params, ", "),
        ") -> ",
        returns,
        if (lends) {
            _joined([" ", f._lends])
        } else {
            f._lends
        },
        _after(" throws ", f.throws?._source),
        " ",
        f.body._source,
    ])
}

/// (internal)
function _class(c: Class) -> _Source throws never {
    _joined([
        _docs(c.docs),
        _tags(c.tags),
        c._head,
        c.name._source,
        _generics(c.generics),
        " { ",
        _each(c.fields, _field),
        _each(c.methods, _function),
        _each(c.implements, _implements),
        "}",
    ])
}

/// (internal)
function _enum(e: Enum) -> _Source throws never {
    _joined([
        _docs(e.docs),
        _tags(e.tags),
        e._head,
        e.name._source,
        " { ",
        _each(e.variants, _variant),
        "}",
    ])
}

/// (internal)
function _interface(i: Interface) -> _Source throws never {
    _joined([
        _docs(i.docs),
        i._head,
        i.name._source,
        _generics(i.generics),
        _listed(" requires ", i.parents.map((one) -> { one._source })),
        " { ",
        _each(i.types, _assoc_type),
        _each(i.fields, _field),
        _each(i.methods, _function),
        "}",
    ])
}

/// (internal)
function _implements(i: Implements) -> _Source throws never {
    _joined([
        _docs(i.docs),
        i._head,
        _generics(i.generics),
        " ",
        i.interface_type._source,
        _after(" for ", i.target?._source),
        " { ",
        _each(i.types, _assoc_type),
        _each(i.links, _field_link),
        _each(i.methods, _function),
        "}",
    ])
}

/// (internal)
function _type_alias(t: TypeAlias) -> _Source throws never {
    _joined([
        _docs(t.docs),
        t._head,
        t.name._source,
        _generics(t.generics),
        " = ",
        t.type._source,
        ";",
    ])
}

/// (internal)
function _global(g: Global) -> _Source throws never {
    _joined([
        _docs(g.docs),
        g._head,
        g.name._source,
        _after(": ", g.type?._source),
        " = ",
        g.value._source,
        ";",
    ])
}

/// (internal)
function _test(t: Test) -> _Source throws never {
    _joined([
        _docs(t.docs),
        t._head,
        t.name._source,
        _listed(" with ", t.runners.map((one) -> { one._source })),
        " ",
        t.body._source,
    ])
}

/// (internal)
function _assoc_type(a: AssocType) -> _Source throws never {
    _joined([
        _docs(a.docs),
        a._head,
        a.name._source,
        _after(" extends ", a.bound?._source),
        _after(" = ", a.type?._source),
        ",",
    ])
}

/// (internal)
function _field(f: Field) -> _Source throws never {
    _joined([
        _docs(f.docs),
        f._head,
        _tags(f.tags),
        f.name._source,
        ": ",
        f.type._source,
        ", ",
    ])
}

/// (internal)
function _variant(v: Variant) -> _Source throws never {
    _joined([
        _docs(v.docs),
        v._head,
        _tags(v.tags),
        v.name._source,
        ", ",
    ])
}

/// (internal)
function _field_link(link: FieldLink) -> _Source throws never {
    _joined([
        _docs(link.docs),
        link.name._source,
        " as ",
        link.class_field._source,
        ", ",
    ])
}

/// (internal)
function _docs(docs: string?) -> _Source throws never {
    own lines = docs?.split("\n") ?? [];
    _each(lines, (line) -> { _joined([`\n/// ${line}\n`]) })
}

/// (internal)
function _tags(tags: Tag[]) -> _Source throws never {
    _each(tags, (tag) -> {
        own args = tag.args.map((arg) -> {
            match (arg.name) {
                null => arg.value._source,
                own name: Name => _joined([name._source, " = ", arg.value._source]),
            }
        });
        _joined([
            "@",
            tag.name._source,
            _listed("(", args, suffix = ")"),
            " ",
        ])
    })
}

/// (internal)
function _generics(generics: Generic[]) -> _Source throws never {
    own params = generics.map((g) -> {
        own bounds = g.bounds.map((bound) -> { bound._source });
        _joined([
            g.name._source,
            _listed(" extends ", bounds, separator = " & "),
        ])
    });
    _listed("<", params, suffix = ">")
}

/// (internal) What `print` makes of each of `list`, in a row.
function _each<T>(list: T[], print: (T) -> _Source throws never) -> _Source throws never {
    _separated(list.map(print), "")
}

/// (internal) `prefix` and the code, or nothing without code.
function _after(prefix: string, code: _Source?) -> _Source throws never {
    if (code == null) {
        _joined([])
    } else {
        _joined([prefix, code])
    }
}

/// (internal) All of `sources` in a row between `prefix` and `suffix`, or nothing
/// without any.
function _listed(
    prefix: string,
    sources: _Source[],
    separator: string = ", ",
    suffix: string = "",
) -> _Source throws never {
    if (sources.is_empty()) {
        _joined([])
    } else {
        _joined([prefix, _separated(sources, separator), suffix])
    }
}
