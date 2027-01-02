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
            _append(mut out, code.pieces.clone());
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
        _source: _Source { pieces: own out },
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
        borrow text: string => _joined([_string_literal(text)]),
        borrow value: bool => _joined([`${value}`]),
        borrow number: int | float => {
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
        borrow name: Name => name._source.clone(),
        borrow type: Type => {
            own after = next.trim();
            own continues = ["[", "?", "|"].some((c) -> { after.starts_with(c) });
            if (continues && _is_open(type)) {
                _in_parens(type._source)
            } else {
                type._source.clone()
            }
        },
        // An operator next to it applies to all of it.
        borrow expr: Expr => _in_parens(expr._source),
        // The arguments of a call, or the elements of a list.
        borrow exprs: Expr[] => _separated(exprs.map((expr) -> { _in_parens(expr._source) }), ", "),
        borrow block: Block => _statements(block),
        borrow node: Node => if (node.kind == "Block") {
            _statements(node.to_block())
        } else if (_parentheses(node, null) == null) {
            _source_of(node)
        } else {
            _in_parens(_source_of(node))
        },
    }
}

/// (internal) Puts `more` at the end of `list`.
function _append<T>(mut list: T[], own more: T[]) -> void throws never {
    for (own one in more) {
        list.push(own one);
    }
}

/// (internal) The part `text` of `piece`, which starts `offset` bytes after it.
function _cut(piece: _Piece, text: string, offset: int) -> _Piece throws never {
    _Piece {
        text: text,
        file: piece.file,
        hash: piece.hash,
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
    borrow pieces = block._source.pieces;
    if (pieces.is_empty()) {
        baml.sys.panic("a function without a body has no code to put into a quote");
    }
    borrow first = pieces[0];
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
        _reply(`answer ${main(baml.json.stringify([own request]))}`);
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
    if borrow end: baml.panics.Exit = error {
        baml.sys.exit(end.code);
    }
    baml.json.stringify(_failed(error)) catch (e) {
        _ => baml.sys.panic("text can be written as JSON"),
    }
}

/// (internal) What to say about `error`, which a macro threw.
function _message(error: unknown) -> string throws never {
    if borrow panic: baml.panics.UserPanic = error {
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
            borrow f: Function => _output("Function", _function(f)),
            borrow c: Class => _output("Class", _class(c)),
            borrow e: Enum => _output("Enum", _enum(e)),
            borrow i: Interface => _output("Interface", _interface(i)),
            borrow i: Implements => _output("Implements", _implements(i)),
            borrow t: TypeAlias => _output("TypeAlias", _type_alias(t)),
            borrow l: Let => _output("Let", _let(l)),
            borrow t: Test => _output("Test", _test(t)),
            borrow a: AssocType => _output("AssocType", _assoc_type(a)),
        }
    })
}

/// (internal)
function _output(kind: string, source: _Source) -> _Output throws never {
    _Output {
        kind: kind,
        pieces: source.pieces.clone(),
    }
}

/// (internal)
function _function(f: Function) -> _Source throws never {
    own params = f.params.map((param) -> {
        _joined([
            _before(param.mode, " "),
            param.name._source.clone(),
            _after(": ", param.type?._source),
            _after(" = ", param.default?._source),
        ])
    });
    // The `lends` or `throws` of `-> () -> int throws E` is that of the function returned.
    own returns = if ((f._lends != null || f.throws != null) && _is_open(f.returns)) {
        _in_parens(f.returns._source)
    } else {
        f.returns._source.clone()
    };
    _joined([
        _docs(f.docs),
        f._head.clone(),
        f.name._source.clone(),
        _generics(f.generics),
        "(",
        _separated(params, ", "),
        ") -> ",
        own returns,
        _after(" ", f._lends),
        _after(" throws ", f.throws?._source),
        " ",
        f.body._source.clone(),
    ])
}

/// (internal)
function _class(c: Class) -> _Source throws never {
    _joined([
        _docs(c.docs),
        _tags(c.tags),
        c._head.clone(),
        c.name._source.clone(),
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
        e._head.clone(),
        e.name._source.clone(),
        " { ",
        _each(e.variants, _variant),
        "}",
    ])
}

/// (internal)
function _interface(i: Interface) -> _Source throws never {
    _joined([
        _docs(i.docs),
        i._head.clone(),
        i.name._source.clone(),
        _generics(i.generics),
        _listed(" requires ", i.parents.map((one) -> { one._source.clone() })),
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
        i._head.clone(),
        _generics(i.generics),
        " ",
        i.interface_type._source.clone(),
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
        t._head.clone(),
        t.name._source.clone(),
        _generics(t.generics),
        " = ",
        t.type._source.clone(),
        ";",
    ])
}

/// (internal)
function _let(l: Let) -> _Source throws never {
    _joined([
        _docs(l.docs),
        l._head.clone(),
        l.name._source.clone(),
        _after(": ", l.type?._source),
        " = ",
        l.value._source.clone(),
        ";",
    ])
}

/// (internal)
function _test(t: Test) -> _Source throws never {
    _joined([
        _docs(t.docs),
        t._head.clone(),
        t.name._source.clone(),
        _listed(" with ", t.runners.map((one) -> { one._source.clone() })),
        " ",
        t.body._source.clone(),
    ])
}

/// (internal)
function _assoc_type(a: AssocType) -> _Source throws never {
    _joined([
        _docs(a.docs),
        a._head.clone(),
        a.name._source.clone(),
        _after(" extends ", a.bound?._source),
        _after(" = ", a.type?._source),
        ",",
    ])
}

/// (internal)
function _field(f: Field) -> _Source throws never {
    _joined([
        _docs(f.docs),
        f._head.clone(),
        _tags(f.tags),
        _before(if (f.is_mut) { "mut" } else { null }, " "),
        f.name._source.clone(),
        ": ",
        f.type._source.clone(),
        ", ",
    ])
}

/// (internal)
function _variant(v: Variant) -> _Source throws never {
    _joined([
        _docs(v.docs),
        v._head.clone(),
        _tags(v.tags),
        v.name._source.clone(),
        ", ",
    ])
}

/// (internal)
function _field_link(link: FieldLink) -> _Source throws never {
    _joined([
        _docs(link.docs),
        link.name._source.clone(),
        " as ",
        link.class_field._source.clone(),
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
                null => arg.value._source.clone(),
                borrow name: Name => _joined([
                    name._source.clone(),
                    " = ",
                    arg.value._source.clone(),
                ]),
            }
        });
        _joined([
            "@",
            tag.name._source.clone(),
            _listed("(", args, suffix = ")"),
            " ",
        ])
    })
}

/// (internal)
function _generics(generics: Generic[]) -> _Source throws never {
    own params = generics.map((g) -> {
        own bounds = g.bounds.map((bound) -> { bound._source.clone() });
        _joined([
            g.name._source.clone(),
            _listed(" extends ", bounds, separator = " & "),
        ])
    });
    _listed("<", params, suffix = ">")
}

/// (internal) What `print` makes of each of `list`, in a row.
function _each<T>(list: T[], print: (T) -> _Source throws never) -> _Source throws never {
    _separated(list.map((item) -> { print(item) }), "")
}

/// (internal) `text` and `suffix`, or nothing without text.
function _before(text: string?, suffix: string) -> _Source throws never {
    if (text == null) {
        _joined([])
    } else {
        _joined([text, suffix])
    }
}

/// (internal) `prefix` and the code, or nothing without code.
function _after(prefix: string, code: _Source?) -> _Source throws never {
    if (code == null) {
        _joined([])
    } else {
        _joined([prefix, code.clone()])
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
