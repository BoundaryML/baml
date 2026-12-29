// What the compiler calls: the value of a `quote`, and the text of what a macro
// returned.

/// (internal) What a `$name` in a `quote` can stand for.
type _Splice = string | int | float | bool | Name | Type | Expr | Block;

/// (internal) The value of a `quote`. `texts` are the pieces around its splices,
/// so there is one more of them, and `offsets` is where in `file` each starts.
function _quote(
    file: string,
    hash: string,
    texts: string[],
    offsets: int[],
    splices: _Splice[],
) -> Block throws never {
    let out: _Piece[] = [];
    for (let i = 0; i < texts.length(); i += 1) {
        out.push(_Piece {
            text: texts[i],
            quoted: true,
            file: file,
            hash: hash,
            at: offsets[i],
        });
        if (i < splices.length()) {
            root.ast._add(out, root.ast._spliced(splices[i]));
        }
    }
    Block { _pieces: out }
}

/// (internal) The code that stands where a splice was.
function _spliced(splice: _Splice) -> _Piece[] throws never {
    match (splice) {
        let text: string => [root.ast._made_up(root.ast._string_literal(text))],
        let number: int => [root.ast._made_up(number.to_string())],
        let number: float => [root.ast._made_up(number.to_string())],
        let value: bool => [root.ast._made_up(value.to_string())],
        let name: Name => name._pieces,
        let type: Type => type._pieces,
        let expr: Expr => root.ast._grouped(expr._pieces),
        let block: Block => root.ast._braced(block),
    }
}

/// (internal) `(expr)`, so that an operator next to it applies to all of it.
function _grouped(pieces: _Piece[]) -> _Piece[] throws never {
    let out = [root.ast._made_up("(")];
    root.ast._add(out, pieces);
    // On a line of its own when the code can end with a comment.
    out.push(root.ast._made_up(if (root.ast._text(pieces).includes("//")) {
        "\n)"
    } else {
        ")"
    }));
    out
}

/// (internal) `block` in the braces it was written in, or null when it was
/// changed. With them, an error about the whole block is shown at the block.
function _as_written(block: Block) -> _Piece[]? throws never {
    match (block._pieces) {
        [let code: _Piece] if !code.quoted && code.at > 0 => [
            _Piece {
                ...code,
                text: "{",
                at: code.at - 1,
            },
            code,
            _Piece {
                ...code,
                text: "}",
                at: code.at + code.text.byte_length(),
            },
        ],
        _ => null,
    }
}

/// (internal) `{ code }`. An empty block has a `;`, since `{ }` can be a map.
function _braced(block: Block) -> _Piece[] throws never {
    if (root.ast._text(block._pieces) == "") {
        return [root.ast._made_up("{ ; }")];
    }
    if let pieces: _Piece[] = root.ast._as_written(block) {
        return pieces;
    }
    let out = [root.ast._made_up("{")];
    root.ast._add(out, block._pieces);
    // On a line of its own, since the code can end with a comment.
    out.push(root.ast._made_up("\n}"));
    out
}

/// (internal) One declaration that a macro returned.
class _Output {
    kind: string,
    pieces: _Piece[],
}

/// (internal) The text of what a macro returned.
function _print(items: Item[]) -> _Output[] throws never {
    items.map((item) -> {
        let out: _Piece[] = [];
        let kind = root.ast._print_item(out, item);
        _Output {
            kind: kind,
            pieces: out,
        }
    })
}

/// (internal) Appends the text of `item` and returns the name of its class.
function _print_item(out: _Piece[], item: Item) -> string throws never {
    match (item) {
        let f: Function => {
            root.ast._print_function(out, f);
            "Function"
        },
        let c: Class => {
            root.ast._print_class(out, c);
            "Class"
        },
        let e: Enum => {
            root.ast._print_docs(out, e.docs);
            root.ast._add(out, e._macros);
            root.ast._print_tags(out, e.tags);
            out.push(root.ast._made_up("enum "));
            root.ast._add(out, e.name._pieces);
            out.push(root.ast._made_up(" { "));
            for (let variant in e.variants) {
                root.ast._print_docs(out, variant.docs);
                root.ast._add(out, variant._macros);
                root.ast._print_tags(out, variant.tags);
                root.ast._add(out, variant.name._pieces);
                out.push(root.ast._made_up(", "));
            }
            out.push(root.ast._made_up("}"));
            "Enum"
        },
        let i: Interface => {
            root.ast._print_docs(out, i.docs);
            root.ast._add(out, i._head);
            root.ast._add(out, i.name._pieces);
            root.ast._add(out, i._rest);
            "Interface"
        },
        let i: Implements => {
            root.ast._print_implements(out, i);
            "Implements"
        },
        let t: TypeAlias => {
            root.ast._print_docs(out, t.docs);
            root.ast._add(out, t._head);
            root.ast._add(out, t.name._pieces);
            root.ast._add(out, t._generics);
            out.push(root.ast._made_up(" = "));
            root.ast._add(out, t.type._pieces);
            out.push(root.ast._made_up(";"));
            "TypeAlias"
        },
        let l: Let => {
            root.ast._print_docs(out, l.docs);
            root.ast._add(out, l._head);
            root.ast._add(out, l.name._pieces);
            root.ast._print_type(out, ": ", l.type);
            out.push(root.ast._made_up(" = "));
            root.ast._add(out, l.value._pieces);
            out.push(root.ast._made_up(";"));
            "Let"
        },
        let t: Test => {
            root.ast._print_docs(out, t.docs);
            root.ast._add(out, t._head);
            root.ast._add(out, t.name._pieces);
            root.ast._add(out, t._with);
            root.ast._add(out, root.ast._braced(t.body));
            "Test"
        },
        let a: AssocType => {
            root.ast._print_docs(out, a.docs);
            root.ast._add(out, a._head);
            root.ast._add(out, a.name._pieces);
            root.ast._add(out, a._rest);
            "AssocType"
        },
    }
}

/// (internal)
function _print_docs(out: _Piece[], docs: string?) -> void throws never {
    if let text: string = docs {
        for (let line in text.split("\n")) {
            out.push(root.ast._made_up(`\n/// ${line}\n`));
        }
    }
}

/// (internal)
function _print_tags(out: _Piece[], tags: Tag[]) -> void throws never {
    for (let tag in tags) {
        out.push(root.ast._made_up("@"));
        root.ast._add(out, tag.name._pieces);
        if (tag.args.length() > 0) {
            let args = tag.args.map((arg) -> {
                let pieces: _Piece[] = [];
                if let name: Name = arg.name {
                    root.ast._add(pieces, name._pieces);
                    pieces.push(root.ast._made_up(" = "));
                }
                root.ast._add(pieces, arg.value._pieces);
                pieces
            });
            out.push(root.ast._made_up("("));
            root.ast._add_separated(out, args, ", ");
            out.push(root.ast._made_up(")"));
        }
        out.push(root.ast._made_up(" "));
    }
}

/// (internal) `prefix` and the type, or nothing without one.
function _print_type(out: _Piece[], prefix: string, type: Type?) -> void throws never {
    if let type: Type = type {
        out.push(root.ast._made_up(prefix));
        root.ast._add(out, type._pieces);
    }
}

/// (internal)
function _print_generics(out: _Piece[], generics: Generic[]) -> void throws never {
    if (generics.length() == 0) {
        return;
    }
    let params = generics.map((generic) -> {
        let pieces: _Piece[] = [];
        root.ast._add(pieces, generic.name._pieces);
        if (generic.bounds.length() > 0) {
            pieces.push(root.ast._made_up(" extends "));
            root.ast._add_separated(
                pieces,
                generic.bounds.map((bound) -> { bound._pieces }),
                " & ",
            );
        }
        pieces
    });
    out.push(root.ast._made_up("<"));
    root.ast._add_separated(out, params, ", ");
    out.push(root.ast._made_up(">"));
}

/// (internal)
function _print_function(out: _Piece[], f: Function) -> void throws never {
    root.ast._print_docs(out, f.docs);
    root.ast._add(out, f._macros);
    out.push(root.ast._made_up(`${f._prefix}function `));
    root.ast._add(out, f.name._pieces);
    root.ast._print_generics(out, f.generics);
    let params = f.params.map((param) -> {
        let pieces: _Piece[] = [];
        root.ast._add(pieces, param.name._pieces);
        root.ast._print_type(pieces, ": ", param.type);
        if let value: Expr = param.default {
            pieces.push(root.ast._made_up(" = "));
            root.ast._add(pieces, value._pieces);
        }
        pieces
    });
    out.push(root.ast._made_up("("));
    root.ast._add_separated(out, params, ", ");
    out.push(root.ast._made_up(")"));
    root.ast._print_type(out, " -> ", f.returns);
    root.ast._print_type(out, " throws ", f.throws);
    out.push(root.ast._made_up(" "));
    root.ast._add(out, root.ast._braced(f.body));
}

/// (internal)
function _print_class(out: _Piece[], c: Class) -> void throws never {
    root.ast._print_docs(out, c.docs);
    root.ast._add(out, c._macros);
    root.ast._print_tags(out, c.tags);
    out.push(root.ast._made_up("class "));
    root.ast._add(out, c.name._pieces);
    root.ast._print_generics(out, c.generics);
    out.push(root.ast._made_up(" { "));
    for (let field in c.fields) {
        root.ast._print_docs(out, field.docs);
        root.ast._add(out, field._macros);
        root.ast._print_tags(out, field.tags);
        root.ast._add(out, field.name._pieces);
        out.push(root.ast._made_up(": "));
        root.ast._add(out, field.type._pieces);
        out.push(root.ast._made_up(", "));
    }
    for (let method in c.methods) {
        root.ast._print_function(out, method);
        out.push(root.ast._made_up(" "));
    }
    for (let implements in c.implements) {
        root.ast._print_implements(out, implements);
        out.push(root.ast._made_up(" "));
    }
    out.push(root.ast._made_up("}"));
}

/// (internal)
function _print_implements(out: _Piece[], i: Implements) -> void throws never {
    root.ast._print_docs(out, i.docs);
    root.ast._add(out, i._head);
    root.ast._add(out, i.interface._pieces);
    root.ast._print_type(out, " for ", i.target);
    root.ast._add(out, i._rest);
}
