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
        | "ScopeExpr" // body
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

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Node {
                kind: self.kind,
                part: self.part,
                _id: self._id,
                _is_changed: self._is_changed,
                _pieces: self._pieces.clone(),
                _parts: self._parts.clone(),
            }
        }
    }

    /// The part called `part`, or null when it is not there: the value of a `return;`.
    function get(self, part: Part) -> Node? throws never {
        self.list(part).shift()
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
        own found: Node[] = [];
        _find(self, kind, skip, mut found);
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
        own callee = self.get("callee");
        own named = if (callee?.kind == "GenericApplyExpr") {
            callee?.get("base")
        } else {
            callee
        };
        named?.to_string() == name
    }

    /// A copy of a call that calls something else. Its type arguments stay.
    function with_callee(self, callee: string | Code) -> Node throws never {
        own code: Code = match (callee) {
            borrow text: string => Expr.new(text),
            borrow code: Code => code.clone(),
        };
        own old = self.get("callee");
        if (old != null && old.kind == "GenericApplyExpr") {
            self.with("callee", old.with("base", code))
        } else {
            self.with("callee", code)
        }
    }

    /// A copy with other code for a part. A list takes any number, and the commas
    /// are written for you. Write a list of nodes as `[...nodes]`. Where the code could be read as something else, it gets
    /// parentheses.
    ///
    /// Panics when the part is not there, like the `else` of an `if` without one:
    /// write the whole of it with a `quote`.
    function with(self, part: Part, code: Code | Code[]) -> Node throws never {
        own copy = _with_all(self, (n) -> { n.part == part }, part, _codes(code));
        if (part != "op") {
            return copy;
        }
        // Another operator does not bind as the old one did, on either side.
        own sides: Part[] = ["lhs", "rhs", "operand"];
        for (own side in sides) {
            if own one: Node = copy.get(side) {
                if (_parentheses(one, side) != null) {
                    copy = copy.with(side, Node { ...one, _id: 0 });
                }
            }
        }
        Node { ...copy, _id: 0 }
    }

    /// A copy of a block with other lines. A quote gives all of its lines.
    function with_lines(self, lines: Code[]) -> Node throws never {
        _with_all(self, (n) -> { n.is_line() }, "stmts", _codes(lines))
    }

    /// A copy with `change` of every node, inner ones first and this one last.
    ///
    /// `change` gets a node with what it changed in it already. It returns the node
    /// for no change, other code, or null to remove a line, an argument or another
    /// part of a list. A quote in the place of a line gives all of its lines.
    /// `skip` are kinds that it does not go into.
    function map<E>(
        self,
        mut change: mut (Node) -> Code? throws E,
        skip: Kind[] = [],
    ) -> Node throws E {
        _mapped(self, null, mut change, skip).remove_at(0)
            ?? baml.sys.panic("mapped root node produced no nodes")
    }

    /// The code as an expression, for what takes one.
    function to_expr(self) -> Expr throws never {
        Expr {
            _source: _source_of(self),
        }
    }

    /// The code as a type, for what takes one.
    function to_type(self) -> Type throws never {
        Type {
            _source: _source_of(self),
        }
    }

    /// The code as a block: itself, or a block around it.
    function to_block(self) -> Block throws never {
        Block {
            _source: _source_of(_in_braces(self)),
        }
    }

    implements baml.ToString {
        function to_string(self) -> string throws never {
            _source_of(self).to_string()
        }
    }
}

/// (internal)
function _find(n: Node, kind: Kind, skip: Kind[], mut found: Node[]) -> void throws never {
    if (n.kind == kind) {
        found.push(n.clone());
    }
    if (!skip.includes(n.kind)) {
        for (own i = 0; i < n._parts.length(); i += 1) {
            _find(n._parts[i], kind, skip, mut found);
        }
    }
}

/// (internal)
function _source_of(n: Node) -> _Source throws never {
    own out: _Piece[] = [];
    _write(n, mut out);
    _Source { pieces: own out }
}

/// (internal)
function _write(n: Node, mut out: _Piece[]) -> void throws never {
    _append(mut out, n._pieces.clone());
    for (own i = 0; i < n._parts.length(); i += 1) {
        _write(n._parts[i], mut out);
    }
}

// ─── Making nodes ────────────────────────────────────────────────────────────

/// (internal)
function _made(kind: Kind, part: Part?, text: string, own parts: Node[]) -> Node throws never {
    Node {
        kind: kind,
        part: part,
        _id: 0,
        _is_changed: true,
        _pieces: if (text == "") { [] } else { [_made_up(text)] },
        _parts: own parts,
    }
}

/// (internal) `name` as the first name of a path.
function _head_of(name: Name) -> Node throws never {
    Node {
        ..._made("Name", "head", "", []),
        _pieces: name._source.pieces.clone(),
    }
}

/// (internal) `n` as the part `part` of a new node, between two texts.
function _around(kind: Kind, before: string, part: Part, own n: Node, after: string) -> Node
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
        n.clone()
    } else {
        _around("Block", "{ ", "tail", n.clone(), " }")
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
        | "ScopeExpr"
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
        borrow node: Node => node.clone(),
        borrow expr: Expr => expr.node(),
        borrow type: Type => type.node(),
        borrow name: Name => {
            own head = _head_of(name);
            match (old.kind) {
                "Name" | "DottedName" => head,
                "PathType" => _made("PathType", null, "", [own head]),
                _ => _made("PathExpr", null, "", [own head]),
            }
        },
        borrow block: Block => {
            own node = block.node();
            own lines = node.lines();
            if (old.kind == "Block") {
                node
            } else if (lines.length() == 1 && lines[0].part == "tail") {
                lines.remove_at(0) ?? baml.sys.panic("lines has length 1")
            } else {
                Node {
                    ...node,
                    _pieces: _statements(block).pieces,
                    _parts: [],
                }
            }
        },
    }
}

/// (internal) `code` as a list.
function _codes(code: Code | Code[]) -> Code[] throws never {
    match (code) {
        borrow codes: Code[] => codes.clone(),
        borrow code: Code => [code.clone()],
    }
}

/// (internal) What `code` is where `old` was in a node of the kind `owner`. Only a
/// line can become several.
function _placed(code: Code, old: Node, owner: Kind?) -> Node[] throws never {
    if borrow same: Node = code {
        if (same._id != 0 && same._id == old._id) {
            return [same.clone()];
        }
    }
    // A block in place of a block keeps its variables to itself. After a `${`, a
    // `for` is another one.
    if (old.is_line() && old.kind != "Block" && owner != "TemplateInterp") {
        if borrow block: Block = code {
            own lines = block.node().lines().map((n) -> { _fitted(n, old) });
            // The comments before `old` go before the first.
            return [
                ...lines.slice(0, 1),
                ...lines.slice(1, lines.length()).map((n) -> {
                    Node { ...n.clone(), _id: 0 }
                }),
            ];
        }
    }
    [_fitted(_node_for(code, old), old)]
}

/// (internal) `n` with what it needs where `old` was.
function _fitted(n: Node, old: Node) -> Node throws never {
    own is_line = old.is_line();
    own parentheses = _parentheses(n, old.part);
    own in_parentheses = if (parentheses == null) {
        n.clone()
    } else {
        _around(parentheses, "(", "inner", n.clone(), ")")
    };
    own is_template = ["Token", "TemplateInterp", "TemplateFor", "TemplateIf"].includes(n.kind);
    own fitted = if (!is_template && ["parts", "then_parts"].includes(old.part ?? "")) {
        _around("TemplateInterp", "${", "tail", own in_parentheses, "}")
    } else if (old.kind == "Name" && n.kind != "Name") {
        baml.sys.panic(
            `\`${n}\` cannot stand for the name \`${old}\`: replace all of the code that the name is in`,
        )
    } else if (!is_line && old.kind == "Block") {
        _in_braces(n)
    } else if (old.part == "else_branch") {
        if (n.kind == "IfExpr" || n.kind == "IfLetExpr") {
            n.clone()
        } else {
            _in_braces(n)
        }
    } else if (old.part == "args" && (old.kind == "Arg" || old.kind == "Text") && n.kind != "Arg") {
        _made("Arg", null, "", [
            Node {
                ...n.clone(),
                part: "value",
            },
        ])
    } else if (is_line && n.is_line()) {
        n.clone()
    } else {
        in_parentheses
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
    own name = old[0].part;
    own separator = _separator(owner, name);
    own is_block = old[0].is_line();
    if (separator == null && new.length() != 1) {
        baml.sys.panic(
            `the \`${name ?? owner}\` of a \`${owner}\` is one piece of code, not ${new.length()}`,
        );
    }
    own before: map<int, Node[]> = {};
    own texts: Node[] = [];
    for (own i = 0; i < old.length(); i += 1) {
        borrow n = old[i];
        if (n.kind == "Text") {
            texts.push(n.clone());
        } else {
            if (n._id != 0) {
                before.set(n._id, texts.take_all());
            } else {
                texts.clear();
            }
        }
    }
    own between = _made("Text", name, separator ?? "", []);
    // The `.` after the head of a path.
    own is_led = old
        .slice(0, old.find_index((n) -> { n.kind != "Text" }) ?? 0)
        .some((n) -> { n.part != null });
    own out: Node[] = [];
    for (own i = 0; i < new.length(); i += 1) {
        own leading = before.get(new[i]._id)?.clone() ?? [];
        if ((i > 0 || is_led) && !leading.some((n) -> { n.part != null })) {
            out.push(between.clone());
        }
        for (own n in leading) {
            if (i > 0 || is_led || n.part == null) {
                out.push(own n);
            }
        }
        out.push(new[i].clone());
    }
    // Without a `;`, `{ }` would be a map, and the last line a value.
    if (is_block && (new.is_empty() || new[new.length() - 1].part == "stmts")) {
        out.push(own between);
    } else if (new.is_empty()) {
        out.push(_made("Text", name, "", []));
    } else if (new.length() == 1 && ["TupleExpr", "TupleType", "TuplePattern"].includes(owner)) {
        // `(1)` is `1`.
        out.push(own between);
    }
    out
}

/// (internal) A copy in which `change` says what stands for each part, or `n` itself
/// when that is null, for no change, for all of them.
function _with_parts<E>(n: Node, mut change: mut (Node) -> Node[]? throws E) -> Node throws E {
    own changes: Node[]?[] = n._parts.map(mut change);
    if (!changes.some((new) -> { new != null })) {
        return n.clone();
    }
    borrow is_same_list = (a: Node, b: Node) -> bool throws never {
        a.part == b.part || a.is_line() && b.is_line()
    };
    own out: Node[] = [];
    own i = 0;
    while (i < n._parts.length()) {
        borrow first = n._parts[i];
        own last = i;
        if (first.part != null) {
            last = n._parts.find_last_index((other) -> { is_same_list(first, other) }) ?? i;
        }
        own old = n._parts.slice(i, last + 1);
        own is_new = false;
        own parts: Node[] = [];
        for (own j = 0; j < old.length(); j += 1) {
            borrow one = old[j];
            borrow new = changes[i];
            if (new != null) {
                is_new = true;
                _append(mut parts, new.clone());
            } else if (one.kind != "Text") {
                parts.push(one.clone());
            }
            i += 1;
        }
        _append(mut out, if (is_new) {
            _list(n.kind, old, parts)
        } else {
            old
        });
    }
    Node {
        ...n.clone(),
        _is_changed: true,
        _parts: own out,
    }
}

/// (internal) A copy with `codes` for all the parts that `is_old` says.
function _with_all(n: Node, is_old: (Node) -> bool throws never, part: Part, codes: Code[]) -> Node
    throws never
{
    borrow first = n._parts.find((one) -> { is_old(one) })
        ?? baml.sys.panic(`\`${n}\` has no \`${part}\`: write all of it with a quote`);
    own old = n.children().filter((one) -> { is_old(one) });
    own ids = codes.map((code) -> {
        match (code) {
            borrow node: Node => node._id,
            _ => 0,
        }
    });
    own placed: Node[] = [];
    for (own i = 0; i < codes.length(); i += 1) {
        // Where it was, or the place of one that is gone, or a new place.
        own at = old.find((one) -> { one._id != 0 && one._id == ids[i] })?.clone()
            ?? old.slice(i, i + 1).find((one) -> {
                !ids.includes(one._id)
            })?.clone()
            ?? Node { ...first.clone(), _id: 0 };
        if (at.is_line() && i == codes.length() - 1) {
            own at_tail = Node {
                ...at,
                part: "tail",
            };
            _append(mut placed, _placed(codes[i], at_tail, n.kind));
        } else {
            _append(mut placed, _placed(codes[i], at, n.kind));
        }
    }
    // All of them stand for the first old one.
    own is_placed = false;
    _with_parts(n, (one) -> |mut is_placed| {
        if (!is_old(one)) {
            null
        } else if (is_placed) {
            []
        } else {
            is_placed = true;
            placed.clone()
        }
    })
}

/// (internal) What `change` makes of `n`, which is in a node of the kind `owner`.
function _mapped<E>(
    n: Node,
    owner: Kind?,
    mut change: mut (Node) -> Code? throws E,
    skip: Kind[],
) -> Node[] throws E {
    own inner = if (skip.includes(n.kind)) {
        n.clone()
    } else {
        _with_parts(n, (part) -> |mut change| {
            if (part.kind == "Text" || part.kind == "Token") {
                return null;
            }
            own parts = _mapped(part, n.kind, mut change, skip);
            if (parts.length() != 1 || parts[0]._is_changed) {
                parts
            } else {
                null
            }
        })
    };
    match (own change(inner)) {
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
                baml.sys.panic(`\`${n}\` cannot be removed: its value is used`)
            }
        },
        own code: Code => _placed(code, n, owner),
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
    if (n == null) {
        return false;
    }
    own source = _source_of(n);
    source == name._source && source.pieces[0].file == name._source.pieces[0].file
}

/// (internal)
function _renamed(n: Node, from: Name, to: Name) -> Node throws never {
    borrow fail = () -> never throws never {
        baml.sys.panic(
            `cannot rename \`${from}\` to \`${to}\`: \`${n}\` would mean something else`,
        )
    };
    own is_path = n.kind == "PathExpr";
    // `Order { total }` is `Order { total: total }`.
    own is_short_field = n.kind == "ObjectField" && n.get("value") == null;
    own used: Node? = if (is_path) {
        n.get("head")
    } else if (is_short_field) {
        n.get("key")
    } else {
        null
    };
    if (_is_name(used, to)) {
        fail();
    }
    if (_is_name(used, from)) {
        return if (is_path) {
            n.with("head", to)
        } else {
            own value = _made("PathExpr", "value", "", [_head_of(to)]);
            Node {
                ...n.clone(),
                _is_changed: true,
                _parts: [...n._parts.clone(), _made("Text", null, ": ", []), own value],
            }
        };
    }
    if (is_path) {
        return n.clone();
    }
    own declaring: Part[] = ["pattern", "params", "binding", "trace", "header", "open"];
    own outside: Part[] = ["init", "scrutinee", "iter", "else_branch", "header", "open"];
    own is_declared = false;
    for (own part in n.children()) {
        own name = part.part ?? "body";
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
    own is_after = false;
    _with_parts(n, (part) -> |mut is_after| {
        own name = part.part ?? "body";
        if (
            is_after
                || n.kind == "QuoteExpr"
                || name == "ctor"
                || is_declared && !outside.includes(name)
        ) {
            return null;
        }
        // What comes after it is about that variable.
        is_after = part.kind == "LetStmt" && _declares(part, from);
        own renamed = _renamed(part, from, to);
        if (renamed._is_changed) {
            [own renamed]
        } else {
            null
        }
    })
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

/// (internal) What the compiler that runs this macro replies to `message`, or null
/// without one: the `baml` command that started this program, or the compiler in it.
//rust:async
rust function _reply(message: string) -> string? throws never

/// (internal) The tree of `source`. The program of a macro has no parser: it asks
/// a compiler.
function _ask(wanted: "a block" | "an expression" | "a type", source: _Source) -> Node
    throws never
{
    borrow pieces = source.pieces;
    own question = _Question {
        wanted: wanted,
        pieces: pieces.clone(),
    };
    own tree = {
        own reply: string = _reply(`parse ${baml.json.stringify(question)}`) else {
            baml.sys.panic(
                "only a macro can look into code, while the compiler runs it",
            )
        };
        baml.json.decode<_Tree>(reply)
    } catch (e) {
        _ => baml.sys.panic(`the compiler did not answer: ${e}`),
    };
    if borrow error: string = tree.error {
        baml.sys.panic(`\`${source.text()}\` is not ${wanted}: ${error}`);
    }
    // Two trees of the same code have the same numbers, which other trees do not
    // have. They are too small to overflow.
    own state = baml.hash.DefaultHasher.new();
    wanted.hash(state);
    for (own i = 0; i < pieces.length(); i += 1) {
        borrow piece = pieces[i];
        `${piece.file}:${piece.at}:${piece.text}`.hash(state);
    }
    own first = (state.finish() >> 2 & (1 << 61) - 1) + 1;
    own node_count = tree.nodes.length() / 3;
    own node_pieces: _Piece[][] = baml.Array.generate(node_count, (_) -> _Piece[] { [] });
    for (own i = 0; i < tree.texts.length(); i += 1) {
        borrow piece = pieces[tree.places[3 * i + 1]];
        node_pieces[tree.places[3 * i]].push(
            _cut(piece, tree.texts[i], tree.places[3 * i + 2]),
        );
    }
    own node_parts: Node[][] = baml.Array.generate(node_count, (_) -> Node[] { [] });
    own idx = node_count - 1;
    while (idx >= 0) {
        own my_parts: Node[] = [];
        while (true) {
            match (own node_parts[idx].pop()) {
                own child: Node => {
                    my_parts.push(own child);
                },
                null => break,
            }
        }
        own node = Node {
            kind: tree.kinds[tree.nodes[3 * idx]],
            part: tree.parts[tree.nodes[3 * idx + 1]],
            _id: first + idx,
            _is_changed: false,
            _pieces: node_pieces[idx].take_all(),
            _parts: own my_parts,
        };
        if (idx == 0) {
            return node;
        }
        node_parts[tree.nodes[3 * idx + 2]].push(own node);
        idx -= 1;
    }
    baml.sys.panic("tree has no root node")
}
