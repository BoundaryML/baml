//! Code as a tree: how a macro looks into a body, and changes part of it.

/// What a node is. The names are those of the syntax tree, and after each are
/// its parts, for `get`, `list` and `with`.
type Kind =
    // Statements
    "LetStmt" // introducer, pattern, init, else_branch
        | "TypeBindingStmt" // name, bounds, init, else_branch
        | "AssignStmt" // target, op, value
        | "DeferStmt" // body
        | "WhileStmt" // cond, body
        | "WhileLetStmt" // introducer, pattern, scrutinee, body
        | "ForStmt" // header, body
        | "ForInHeader" // introducer, pattern, iter
        | "CForHeader" // init, cond, step
        | "TestDef" // kw, name, with, body
        // Expressions. One that is a line of a block is a statement too.
        | "PathExpr" // head, segments
        | "Name"
        | "DottedName" // head, segments
        | "LiteralExpr"
        | "StringLit"
        | "SiteTokenExpr"
        | "EnvAccessExpr" // name
        | "CallExpr" // callee, args
        | "OptionalCallExpr" // callee, args
        | "Arg" // label, value
        | "GenericApplyExpr" // base, args
        | "FieldAccessExpr" // base, name
        | "OptionalFieldAccessExpr" // base, name
        | "IndexExpr" // base, index
        | "OptionalIndexExpr" // base, index
        | "UpcastExpr" // base, args
        | "QualifiedPath" // base, iface, member
        | "BinaryExpr" // lhs, op, rhs
        | "UnaryExpr" // op, operand
        | "IsExpr" // expr, pattern
        | "AwaitExpr" // operand
        | "SpawnExpr" // name, with, body
        | "ReturnExpr" // value
        | "ThrowExpr" // payload
        | "BreakExpr"
        | "ContinueExpr"
        | "ParenExpr" // inner
        | "TupleExpr" // elements
        | "TupleFieldExpr" // base, slot
        | "Block" // stmts, tail
        | "IfExpr" // cond, then_branch, else_branch
        | "IfLetExpr" // introducer, pattern, scrutinee, then_branch, else_branch
        | "MatchExpr" // scrutinee, arms
        | "MatchParen" // expr, type
        | "MatchArm" // pattern, cond, body
        | "CatchExpr" // body, clauses
        | "CatchClause" // kw, binding, trace, arms
        | "CatchArm" // pattern, body
        | "LambdaExpr" // params, returns, throws, body
        | "Param" // name, type, default
        | "ArrayLiteral" // elements
        | "MapLiteral" // entries
        | "MapEntry" // key, value
        | "ObjectLiteral" // ctor, members
        | "ObjectField" // key, value
        | "SpreadElement" // value
        | "QuoteExpr" // body
        // Templates
        | "BacktickString" // parts
        | "TaggedTemplateExpr" // tag, template
        | "TemplateInterp" // stmts, tail
        | "TemplateFor" // open, parts, close
        | "TemplateForOpen" // header
        | "TemplateIf" // open, then_parts, elifs, else_part, close
        | "TemplateIfOpen" // cond
        | "TemplateElif" // cond, parts
        | "TemplateElse" // parts
        | "TemplateEndTag"
        // Patterns
        | "BindingPattern" // introducer, name, pattern
        | "WildcardPattern" // introducer, pattern
        | "DestructurePattern" // introducer, path, fields
        | "FieldPattern" // name, pattern
        | "ArrayPattern" // elements, type
        | "RestPattern" // pattern
        | "TypePattern" // type
        | "ParenPattern" // inner
        | "TuplePattern" // elements
        | "UnionPattern" // members
        // Types
        | "PathType" // head, segments, args
        | "AssocTypeBinding" // name, type
        | "LiteralType"
        | "ParenType" // inner
        | "TupleType" // elements
        | "FunctionType" // params, returns, throws
        | "FunctionTypeParam" // name, question, type
        | "OptionalType" // inner
        | "ArrayType" // inner
        | "UnionType" // members
        // An operator, `let` or `const`, the text of a template.
        | "Token"
        // (internal) Punctuation, blanks and comments.
        | "Text";

/// The place of a node in the node around it.
type Part = "args"
    | "arms"
    | "base"
    | "binding"
    | "body"
    | "bounds"
    | "callee"
    | "clauses"
    | "close"
    | "cond"
    | "ctor"
    | "default"
    | "elements"
    | "elifs"
    | "else_branch"
    | "else_part"
    | "entries"
    | "expr"
    | "fields"
    | "head"
    | "header"
    | "iface"
    | "index"
    | "init"
    | "inner"
    | "introducer"
    | "iter"
    | "key"
    | "kw"
    | "label"
    | "lhs"
    | "member"
    | "members"
    | "name"
    | "op"
    | "open"
    | "operand"
    | "params"
    | "parts"
    | "path"
    | "pattern"
    | "payload"
    | "question"
    | "returns"
    | "rhs"
    | "scrutinee"
    | "segments"
    | "slot"
    | "step"
    | "stmts"
    | "tag"
    | "tail"
    | "target"
    | "template"
    | "then_branch"
    | "then_parts"
    | "throws"
    | "trace"
    | "type"
    | "value"
    | "with";

/// Code that can stand in the place of other code.
type Code = Node | Block | Expr | Type | Name;

/// A piece of code and what it is made of. A node never changes: each function
/// gives a new one, in which all that it does not change is as it was written.
class Node {
    kind: Kind,
    /// Its place in the node around it: a call in a sum is its `lhs` or its `rhs`.
    /// Null when nothing is around it.
    part: Part?,
    /// (internal) A number that no other node has, or 0 for one that a macro made.
    /// Code that replaces a node takes its number.
    _id: int,
    /// (internal) Whether it is not as it was written.
    _is_changed: bool,
    /// (internal) Its text, when it has no parts.
    _pieces: _Piece[],
    /// (internal) All it is made of, in order. A `Text` with a `part` is a separator
    /// in the list of that name, or its place when the list is empty.
    _parts: Node[],

    /// The part called `part`, or null when it is not there: the value of a `return;`.
    function get(self, part: Part) -> Node? throws never {
        self.list(part).at(0)
    }

    /// Every part called `part`: the `args` of a call.
    function list(self, part: Part) -> Node[] throws never {
        self.children().filter((n) -> { n.part == part })
    }

    /// Every part, in order.
    function children(self) -> Node[] throws never {
        self._parts.filter((n) -> { n.kind != "Text" })
    }

    /// Every node of a kind in it, but not in nodes of the kinds `skip`.
    function all(self, kind: Kind, skip: Kind[] = []) -> Node[] throws never {
        let found: Node[] = [];
        _find(self, kind, skip, found);
        found
    }

    /// Whether it is one line of a block: a statement, or the value at its end.
    function is_line(self) -> bool throws never {
        self.part == "stmts" || self.part == "tail"
    }

    /// The lines of a block, its value last.
    function lines(self) -> Node[] throws never {
        self.children().filter((n) -> { n.is_line() })
    }

    /// Whether it calls what is written as `name`: `log.info(a)`, `first<int>(b)`.
    function is_call(self, name: string) -> bool throws never {
        let callee = self.get("callee");
        let named = if (callee?.kind == "GenericApplyExpr") {
            callee?.get("base")
        } else {
            callee
        };
        named?.to_string() == name
    }

    /// A copy of a call that calls something else. Its type arguments stay.
    function with_callee(self, callee: string | Code) -> Node throws never {
        let code: Code = match (callee) {
            let text: string => Expr.new(text),
            let code: Code => code,
        };
        let old = self.get("callee");
        if (old != null && old.kind == "GenericApplyExpr") {
            self.with("callee", old.with("base", code))
        } else {
            self.with("callee", code)
        }
    }

    /// A copy with other code for a part. A list takes any number, and the commas
    /// are written for you. Where the code could be read as something else, it gets
    /// parentheses.
    ///
    /// Panics when the part is not there, like the `else` of an `if` without one:
    /// write the whole of it with a `quote`.
    function with(self, part: Part, code: Code | Code[] | Node[]) -> Node throws never {
        let copy = _with_all(self, (n) -> { n.part == part }, part, _codes(code));
        if (part != "op") {
            return copy;
        }
        // Another operator does not bind as the old one did, on either side.
        let sides: Part[] = ["lhs", "rhs", "operand"];
        for (let side in sides) {
            if let one: Node = copy.get(side) {
                if (_parentheses(one, side) != null) {
                    copy = copy.with(side, Node { ...one, _id: 0 });
                }
            }
        }
        Node { ...copy, _id: 0 }
    }

    /// A copy of a block with other lines. A quote gives all of its lines.
    function with_lines(self, lines: Code[] | Node[]) -> Node throws never {
        _with_all(self, (n) -> { n.is_line() }, "stmts", _codes(lines))
    }

    /// A copy with `change` of every node, inner ones first and this one last.
    ///
    /// `change` gets a node with what it changed in it already. It returns the node
    /// for no change, other code, or null to remove a line, an argument or another
    /// part of a list. A quote in the place of a line gives all of its lines.
    /// `skip` are kinds that it does not go into.
    function map<E>(self, change: (Node) -> Code? throws E, skip: Kind[] = []) -> Node throws E {
        _mapped(self, null, change, skip)[0]
    }

    /// The code as an expression, for what takes one.
    function to_expr(self) -> Expr throws never {
        Expr {
            _pieces: _pieces_of(self),
        }
    }

    /// The code as a type, for what takes one.
    function to_type(self) -> Type throws never {
        Type {
            _pieces: _pieces_of(self),
        }
    }

    /// The code as a block: itself, or a block around it.
    function to_block(self) -> Block throws never {
        Block {
            _pieces: _pieces_of(_in_braces(self)),
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            _shown(_pieces_of(self))
        }
    }
}

/// (internal)
function _find(n: Node, kind: Kind, skip: Kind[], found: Node[]) -> void throws never {
    if (n.kind == kind) {
        found.push(n);
    }
    if (!skip.includes(n.kind)) {
        for (let part in n._parts) {
            _find(part, kind, skip, found);
        }
    }
}

/// (internal)
function _pieces_of(n: Node) -> _Piece[] throws never {
    let out: _Piece[] = [];
    _write(n, out);
    out
}

/// (internal)
function _write(n: Node, out: _Piece[]) -> void throws never {
    for (let piece in n._pieces) {
        out.push(piece);
    }
    for (let part in n._parts) {
        _write(part, out);
    }
}

// ─── Making nodes ────────────────────────────────────────────────────────────

/// (internal)
function _made(kind: Kind, part: Part?, text: string, parts: Node[]) -> Node throws never {
    Node {
        kind: kind,
        part: part,
        _id: 0,
        _is_changed: true,
        _pieces: if (text == "") { [] } else { [_made_up(text)] },
        _parts: parts,
    }
}

/// (internal) `n` as the part `part` of a new node, between two texts.
function _around(kind: Kind, before: string, part: Part, n: Node, after: string) -> Node
    throws never
{
    _made(kind, null, "", [
        _made("Text", null, before, []),
        Node { ...n, part: part },
        _made("Text", null, after, []),
    ])
}

/// (internal)
function _in_braces(n: Node) -> Node throws never {
    if (n.kind == "Block") {
        n
    } else {
        _around("Block", "{ ", "tail", n, " }")
    }
}

/// (internal) What keeps `n` together next to other code, or null when it does not
/// need any.
function _parentheses(n: Node, part: Part?) -> Kind? throws never {
    match (n.kind) {
        "BinaryExpr"
        | "UnaryExpr"
        | "IsExpr"
        | "AwaitExpr"
        | "SpawnExpr"
        | "CatchExpr"
        | "ThrowExpr"
        | "ReturnExpr"
        | "BreakExpr"
        | "ContinueExpr"
        | "IfExpr"
        | "IfLetExpr"
        | "MatchExpr"
        | "Block"
        | "LambdaExpr"
        | "ObjectLiteral"
        | "MapLiteral"
        | "QuoteExpr"
        | "OptionalFieldAccessExpr"
        | "OptionalCallExpr"
        | "OptionalIndexExpr" => "ParenExpr",
        "UnionType" | "FunctionType" => "ParenType",
        "UnionPattern" => "ParenPattern",
        "BindingPattern" | "WildcardPattern" if part == "members" => "ParenPattern",
        _ => null,
    }
}

/// (internal) `code` as a node that can stand where `old` was.
function _node_for(code: Code, old: Node) -> Node throws never {
    match (code) {
        let node: Node => node,
        let expr: Expr => expr.node(),
        let type: Type => type.node(),
        let name: Name => {
            let head = Node {
                ..._made("Name", "head", "", []),
                _pieces: name._pieces,
            };
            if (old.kind == "Name" || old.kind == "DottedName") {
                head
            } else {
                _made(
                    if (old.kind == "PathType") {
                        "PathType"
                    } else {
                        "PathExpr"
                    },
                    null,
                    "",
                    [head],
                )
            }
        },
        let block: Block => {
            let node = block.node();
            let lines = node.lines();
            if (old.kind == "Block") {
                node
            } else if (lines.length() == 1 && lines[0].part == "tail") {
                lines[0]
            } else {
                Node {
                    ...node,
                    _pieces: _statements(block),
                    _parts: [],
                }
            }
        },
    }
}

/// (internal) `code` as a list.
function _codes(code: Code | Code[] | Node[]) -> Code[] throws never {
    match (code) {
        let codes: Code[] => codes,
        let nodes: Node[] => nodes.map((n) -> Code throws never { n }),
        let code: Code => [code],
    }
}

/// (internal) What `code` is where `old` was. Only a line can become several.
function _placed(code: Code, old: Node) -> Node[] throws never {
    if let same: Node = code {
        if (same._id != 0 && same._id == old._id) {
            return [same];
        }
    }
    // A block in place of a block keeps its variables to itself.
    if (old.is_line() && old.kind != "Block") {
        if let block: Block = code {
            let lines = block.node().lines().map((n) -> { _fitted(n, old) });
            // The comments before `old` go before the first.
            return [
                ...lines.slice(0, 1),
                ...lines.slice(1, lines.length()).map((n) -> {
                    Node { ...n, _id: 0 }
                }),
            ];
        }
    }
    [_fitted(_node_for(code, old), old)]
}

/// (internal) `n` with what it needs where `old` was.
function _fitted(n: Node, old: Node) -> Node throws never {
    let is_line = old.is_line();
    let parentheses = _parentheses(n, old.part);
    let fitted = if (old.kind == "Name" && n.kind != "Name") {
        root.sys.panic(
            `\`${n}\` cannot stand for the name \`${old}\`: replace all of the code that the name is in`,
        )
    } else if (!is_line && old.kind == "Block") {
        _in_braces(n)
    } else if (old.part == "else_branch" && n.kind != "IfExpr" && n.kind != "IfLetExpr") {
        _in_braces(n)
    } else if (old.part == "args" && (old.kind == "Arg" || old.kind == "Text") && n.kind != "Arg") {
        _made("Arg", null, "", [
            Node {
                ...n,
                part: "value",
            },
        ])
    } else if (
        parentheses != null && old.part != "else_branch" && !(is_line && n.is_line())
    ) {
        _around(parentheses, "(", "inner", n, ")")
    } else {
        n
    };
    Node {
        ...fitted,
        // A statement does not become the value of its block.
        part: if (old.part == "tail" && n.is_line()) {
            n.part
        } else {
            old.part
        },
        _id: old._id,
        _is_changed: true,
    }
}

// ─── Lists ───────────────────────────────────────────────────────────────────

/// (internal) What is between two parts called `part`, or null for a single part.
function _separator(owner: Kind, part: Part?) -> string? throws never {
    match (part) {
        "stmts" | "tail" => "; ",
        "args" | "params" | "elements" | "entries" | "fields" | "arms" | "with" => ", ",
        "members" => if (owner == "ObjectLiteral") {
            ", "
        } else {
            " | "
        },
        "bounds" => " & ",
        "segments" => ".",
        "clauses" => " ",
        "parts" | "then_parts" | "elifs" => "",
        _ => null,
    }
}

/// (internal) `new` where the list `old` was, both with what is between the parts.
/// The separator and the comments before a part stay with it.
function _list(owner: Kind, old: Node[], new: Node[]) -> Node[] throws never {
    let name = old[0].part;
    let separator = _separator(owner, name);
    let is_block = old[0].is_line();
    if (separator == null && new.length() != 1) {
        root.sys.panic(
            `the \`${name ?? owner}\` of a \`${owner}\` is one piece of code, not ${new.length()}`,
        );
    }
    let before: map<int, Node[]> = {};
    let texts: Node[] = [];
    for (let n in old) {
        if (n.kind == "Text") {
            texts.push(n);
        } else {
            if (n._id != 0) {
                before.set(n._id, texts);
            }
            texts = [];
        }
    }
    let between = _made("Text", name, separator ?? "", []);
    // The `.` after the head of a path.
    let is_led = old
        .slice(0, old.find_index((n) -> { n.kind != "Text" }) ?? 0)
        .some((n) -> { n.part != null });
    let out: Node[] = [];
    for (let i = 0; i < new.length(); i += 1) {
        let own = before.get(new[i]._id) ?? [];
        if ((i > 0 || is_led) && !own.some((n) -> { n.part != null })) {
            out.push(between);
        }
        for (let n in own) {
            if (i > 0 || is_led || n.part == null) {
                out.push(n);
            }
        }
        out.push(new[i]);
    }
    // Without a `;`, `{ }` would be a map, and the last line a value.
    if (is_block && (new.is_empty() || new[new.length() - 1].part == "stmts")) {
        out.push(between);
    } else if (new.is_empty()) {
        out.push(_made("Text", name, "", []));
    } else if (new.length() == 1 && ["TupleExpr", "TupleType", "TuplePattern"].includes(owner)) {
        // `(1)` is `1`.
        out.push(between);
    }
    out
}

/// (internal) A copy with other parts: `new` has them by the index of the old one.
function _rebuilt(n: Node, new: map<int, Node[]>) -> Node throws never {
    let is_same_list = (a: Node, b: Node) -> bool throws never {
        a.part == b.part || a.is_line() && b.is_line()
    };
    let out: Node[] = [];
    let i = 0;
    while (i < n._parts.length()) {
        let first = n._parts[i];
        let last = i;
        if (first.part != null) {
            last = n._parts.find_last_index((other) -> { is_same_list(first, other) }) ?? i;
        }
        let old = n._parts.slice(i, last + 1);
        let is_new = false;
        let parts: Node[] = [];
        for (let one in old) {
            if (new.has(i)) {
                is_new = true;
                for (let code in new[i]) {
                    parts.push(code);
                }
            } else if (one.kind != "Text") {
                parts.push(one);
            }
            i += 1;
        }
        for (
            let one in if (is_new) {
                _list(n.kind, old, parts)
            } else {
                old
            }
        ) {
            out.push(one);
        }
    }
    Node {
        ...n,
        _is_changed: true,
        _parts: out,
    }
}

/// (internal) A copy with `codes` for all the parts that `is_old` says.
function _with_all(n: Node, is_old: (Node) -> bool throws never, part: Part, codes: Code[]) -> Node
    throws never
{
    let first = n._parts.find_index(is_old)
        ?? root.sys.panic(`\`${n}\` has no \`${part}\`: write all of it with a quote`);
    let old = n.children().filter(is_old);
    let ids = codes.map((code) -> {
        match (code) {
            let node: Node => node._id,
            _ => 0,
        }
    });
    let new: map<int, Node[]> = {};
    for (let i = first; i < n._parts.length(); i += 1) {
        if (is_old(n._parts[i])) {
            new.set(i, []);
        }
    }
    let placed: Node[] = [];
    for (let i = 0; i < codes.length(); i += 1) {
        // Where it was, or the place of one that is gone, or a new place.
        let at = old.find((one) -> { one._id != 0 && one._id == ids[i] })
            ?? old.slice(i, i + 1).find((one) -> {
                !ids.includes(one._id)
            })
            ?? Node {
                ...n._parts[first],
                _id: 0,
            };
        let is_value = at.is_line() && i == codes.length() - 1;
        for (
            let one in _placed(codes[i], if (is_value) {
                Node {
                    ...at,
                    part: "tail",
                }
            } else {
                at
            })
        ) {
            placed.push(one);
        }
    }
    new.set(first, placed);
    _rebuilt(n, new)
}

/// (internal) What `change` makes of `n`, which is in a node of the kind `owner`.
function _mapped<E>(n: Node, owner: Kind?, change: (Node) -> Code? throws E, skip: Kind[]) -> Node[]
    throws E
{
    let inner = n;
    if (!skip.includes(n.kind)) {
        let new: map<int, Node[]> = {};
        for (let i = 0; i < n._parts.length(); i += 1) {
            let part = n._parts[i];
            if (part.kind != "Text" && part.kind != "Token") {
                let parts = _mapped(part, n.kind, change, skip);
                if (parts.length() != 1 || parts[0]._is_changed) {
                    new.set(i, parts);
                }
            }
        }
        if (new.length() > 0) {
            inner = _rebuilt(n, new);
        }
    }
    match (change(inner)) {
        null => {
            if (owner != null && _separator(owner, n.part) != null) {
                []
            } else if (n.part == "body" && (owner == "MatchArm" || owner == "CatchArm")) {
                [
                    Node {
                        ..._made("Block", "body", "{;}", []),
                        _id: n._id,
                    },
                ]
            } else {
                root.sys.panic(`\`${n}\` cannot be removed: its value is used`)
            }
        },
        let code: Code => _placed(code, n),
    }
}

// ─── Renaming ────────────────────────────────────────────────────────────────

/// (internal) Whether the pattern, parameter or header declares the variable.
function _declares(n: Node, name: Name) -> bool throws never {
    match (n.kind) {
        "Name" => _is_name(n, name),
        // `x: let y` declares `y`.
        "FieldPattern" => _declares(n.get("pattern") ?? n.children()[0], name),
        "BindingPattern"
        | "Param"
        | "ParenPattern"
        | "TuplePattern"
        | "UnionPattern"
        | "ArrayPattern"
        | "RestPattern"
        | "DestructurePattern"
        | "LetStmt"
        | "ForInHeader"
        | "CForHeader"
        | "TemplateForOpen" => n.children().some((part) -> { _declares(part, name) }),
        _ => false,
    }
}

/// (internal) A name in a quote is not the one of the same text around it.
function _is_name(n: Node?, name: Name) -> bool throws never {
    if (n == null || _text(_pieces_of(n)) != _text(name._pieces)) {
        return false;
    }
    _pieces_of(n)[0].file == name._pieces[0].file
}

/// (internal)
function _renamed(n: Node, from: Name, to: Name) -> Node throws never {
    let fail = () -> never throws never {
        root.sys.panic(
            `cannot rename \`${from}\` to \`${to}\`: \`${n}\` would mean something else`,
        )
    };
    if (n.kind == "PathExpr") {
        if (_is_name(n.get("head"), to)) {
            fail();
        }
        return if (_is_name(n.get("head"), from)) {
            n.with("head", to)
        } else {
            n
        };
    }
    if (n.kind == "ObjectField" && n.get("value") == null && _is_name(n.get("key"), to)) {
        fail();
    }
    // `Order { total }` is `Order { total: total }`.
    if (n.kind == "ObjectField" && n.get("value") == null && _is_name(n.get("key"), from)) {
        let value = _made("PathExpr", "value", "", [
            Node {
                ..._made("Name", "head", "", []),
                _pieces: to._pieces,
            },
        ]);
        return Node {
            ...n,
            _is_changed: true,
            _parts: [...n._parts, _made("Text", null, ": ", []), value],
        };
    }
    let declaring: Part[] = ["pattern", "params", "binding", "trace", "header", "open"];
    let outside: Part[] = ["init", "scrutinee", "iter", "else_branch", "header", "open"];
    let is_declared = false;
    for (let part in n.children()) {
        let name = part.part ?? "body";
        if (declaring.includes(name)) {
            is_declared = is_declared || _declares(part, from);
            if (_declares(part, to)) {
                fail();
            }
        }
    }
    // How far a variable of `x is let y` goes is not in the tree.
    if (
        is_declared && n.kind == "IsExpr"
            || n.kind == "QuoteExpr"
                && n.all("Name").some((name) -> {
                    name.to_string() == `$${from}`
                })
    ) {
        fail();
    }
    let new: map<int, Node[]> = {};
    for (let i = 0; i < n._parts.length(); i += 1) {
        let part = n._parts[i];
        let name = part.part ?? "body";
        if (n.kind == "QuoteExpr" || name == "ctor" || is_declared && !outside.includes(name)) {
            continue;
        }
        let renamed = _renamed(part, from, to);
        if (renamed._is_changed) {
            new.set(i, [renamed]);
        }
        // What comes after it is about that variable.
        if (part.kind == "LetStmt" && _declares(part, from)) {
            break;
        }
    }
    if (new.length() == 0) {
        n
    } else {
        _rebuilt(n, new)
    }
}

// ─── Asking the compiler ─────────────────────────────────────────────────────

/// (internal) `Tree` of the compiler. Numbers, since a big body has many nodes.
class _Tree {
    error: string?,
    kinds: Kind[],
    parts: Part?[],
    /// Three for each node, which comes after the one that it is in: its kind, its
    /// part, and the node that it is in.
    nodes: int[],
    /// The text of the nodes without parts, cut where a piece ends.
    texts: string[],
    /// Three for each text: its node, its piece, and the bytes before it in the piece.
    places: int[],
}

/// (internal)
class _Question {
    wanted: "a block" | "an expression" | "a type",
    pieces: _Piece[],
}

/// (internal) The answer of the compiler to the question `id`. Two tasks can ask at
/// once, and one that gets the answer of the other asks for it to be sent again.
function _answer_to(id: int) -> string throws root.errors.Io | root.errors.ParseError {
    let start = `${id} `;
    let line = root.io.input(null);
    while (!line.starts_with(start)) {
        root.io.print(`\n@@baml-macro-again@@${line}\n`);
        line = root.io.input(null);
    }
    line.slice(start.length(), line.length())
}

/// (internal) The answer of the compiler that this program has, or null without one.
//rust:async
rust function _code_tree(question: string) -> string? throws never

/// (internal) The answer to `question`: from the compiler of this program, if it has
/// one, or else from the `baml` command that runs it.
function _answer(question: string) -> string throws root.errors.Io | root.errors.ParseError {
    if let answer: string = _code_tree(question) {
        return answer;
    }
    if (root.env.get("BAML_MACRO") == null) {
        root.sys.panic("only a macro can look into code, while the compiler runs it");
    }
    let id = root.random.SystemRandom.get().random_int();
    root.io.print(`\n@@baml-macro-parse@@${id} ${question}\n`);
    _answer_to(id)
}

/// (internal) The tree of `pieces`. The program of a macro has no parser: it asks
/// a compiler.
function _ask(wanted: "a block" | "an expression" | "a type", pieces: _Piece[]) -> Node
    throws never
{
    let question = _Question {
        wanted: wanted,
        pieces: pieces,
    };
    let tree = {
        root.json.decode<_Tree>(_answer(root.json.stringify(question)))
    } catch (e) {
        _ => root.sys.panic(`the compiler did not answer: ${e}`),
    };
    if let error: string = tree.error {
        root.sys.panic(`\`${_text(pieces)}\` is not ${wanted}: ${error}`);
    }
    // At random, so no other tree has these numbers, and too small to overflow.
    let first = (root.random.SystemRandom.get().random_int() >> 2 & (1 << 61) - 1) + 1;
    let nodes: Node[] = [];
    for (let i = 0; i < tree.nodes.length(); i += 3) {
        let node = Node {
            kind: tree.kinds[tree.nodes[i]],
            part: tree.parts[tree.nodes[i + 1]],
            _id: first + nodes.length(),
            _is_changed: false,
            _pieces: [],
            _parts: [],
        };
        if (i > 0) {
            nodes[tree.nodes[i + 2]]._parts.push(node);
        }
        nodes.push(node);
    }
    for (let i = 0; i < tree.texts.length(); i += 1) {
        let piece = pieces[tree.places[3 * i + 1]];
        nodes[tree.places[3 * i]]._pieces.push(_Piece {
            ...piece,
            text: tree.texts[i],
            at: if (piece.at < 0) {
                -1
            } else {
                piece.at + tree.places[3 * i + 2]
            },
        });
    }
    nodes[0]
}
