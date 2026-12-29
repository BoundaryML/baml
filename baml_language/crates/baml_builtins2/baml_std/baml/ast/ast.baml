//! Declarations as code: what a `macro function` takes and returns.
//!
//! Code is kept as the pieces of source text it was put together from, so that
//! the compiler can tell which file each part of a macro's result was written
//! in. That decides what a name in it means, and where an error in it is shown.

/// (internal) A piece of source text and where it was written.
class _Piece {
    text: string,
    /// Whether the text was written inside a `quote`, rather than in the code
    /// the macro runs on.
    quoted: bool,
    /// The file of a quoted piece. Empty for any other.
    file: string,
    /// The hash of the text of `file`: two packages can have a file with one path.
    hash: string,
    /// Where the piece starts in its file. `-1` for text no file has.
    at: int,
}

/// (internal) Text that no file has.
function _made_up(text: string) -> _Piece throws never {
    _Piece {
        text: text,
        quoted: false,
        file: "",
        hash: "",
        at: -1,
    }
}

/// (internal) The text of `pieces`.
function _text(pieces: _Piece[]) -> string throws never {
    pieces.map((piece) -> { piece.text }).join("").trim()
}

/// (internal) Appends `pieces` to `out`.
function _add(out: _Piece[], pieces: _Piece[]) -> void throws never {
    for (let piece in pieces) {
        out.push(piece);
    }
}

/// (internal) Appends each list of `lists` to `out`, with `separator` between them.
function _add_separated(out: _Piece[], lists: _Piece[][], separator: string) -> void throws never {
    for (let i = 0; i < lists.length(); i += 1) {
        if (i > 0) {
            out.push(root.ast._made_up(separator));
        }
        root.ast._add(out, lists[i]);
    }
}

/// (internal) `text` as a BAML string literal.
function _string_literal(text: string) -> string throws never {
    let escaped = text
        .replace_all("\\", "\\\\")
        .replace_all("\"", "\\\"")
        .replace_all("\n", "\\n")
        .replace_all("\r", "\\r")
        .replace_all("\t", "\\t");
    `"${escaped}"`
}

// ─── Code ────────────────────────────────────────────────────────────────────

/// The name of a declaration, a field, a parameter or a variant.
class Name {
    _pieces: _Piece[],

    /// A name with the given text.
    function new(text: string) -> Name throws never {
        Name {
            _pieces: [root.ast._made_up(text)],
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            root.ast._text(self._pieces)
        }
    }
}

/// (internal) A name given as text or as a name.
function _name(name: string | Name) -> Name throws never {
    match (name) {
        let text: string => Name.new(text),
        let name: Name => name,
    }
}

/// A type, as it was written: `string?`.
///
/// Two spellings of one type are different code. With `type Id = int`, the text
/// of a field's type is `Id` or `int`, whichever the field was declared with.
class Type {
    _pieces: _Piece[],

    /// The type written as `text`.
    function new(text: string) -> Type throws never {
        Type {
            _pieces: [root.ast._made_up(text)],
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            root.ast._text(self._pieces)
        }
    }
}

/// An expression: `a + b`.
class Expr {
    _pieces: _Piece[],

    /// The expression written as `text`.
    function new(text: string) -> Expr throws never {
        Expr {
            _pieces: [root.ast._made_up(text)],
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            root.ast._text(self._pieces)
        }
    }
}

/// The code between two braces: the body of a function, or a `quote { ... }`.
class Block {
    /// (internal) The code without its braces.
    _pieces: _Piece[],

    implements root.ToString {
        function to_string(self) -> string throws never {
            let inner = root.ast._text(self._pieces);
            if (inner == "") {
                "{ }"
            } else {
                `{ ${inner} }`
            }
        }
    }
}

/// `t?`: the type `t`, or null. A type that is already optional stays as it is.
///
/// # Parameters
///
/// - `t`: the type to make optional
///
/// # Returns
///
/// The optional type.
///
/// # Examples
///
/// ```baml
/// macro function partial(c: baml.ast.Class) -> baml.ast.Item[] {
///     [c.with_fields(c.fields.map((f) -> { f.with_type(baml.ast.optional(f.type)) }))]
/// }
/// ```
function optional(t: Type) -> Type throws never {
    let text = t.to_string();
    // The `?` of `() -> int?` is not of the function.
    if (text.ends_with("?") && !text.includes("->")) {
        return t;
    }
    // `?` binds to the last member of a union and to the return type of a
    // function type.
    let simple = !text.includes("|") && !text.includes("->");
    let out: _Piece[] = [];
    if (!simple) {
        out.push(root.ast._made_up("("));
    }
    root.ast._add(out, t._pieces);
    out.push(root.ast._made_up(if (simple) { "?" } else { ")?" }));
    Type { _pieces: out }
}

// ─── Parts of declarations ───────────────────────────────────────────────────

/// A parameter of a function: `a: int = 0`.
class Param {
    name: Name,
    /// Null for `self`.
    type: Type?,
    /// The default value, or null without one.
    default: Expr?,

    /// A parameter with no default value.
    function new(name: string | Name, type: Type) -> Param throws never {
        Param {
            name: root.ast._name(name),
            type: type,
            default: null,
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Param throws never {
        Param {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with another type.
    function with_type(self, type: Type) -> Param throws never {
        Param {
            ...self,
            type: type,
        }
    }

    /// A copy with another default value, or with none.
    function with_default(self, value: Expr?) -> Param throws never {
        Param {
            ...self,
            default: value,
        }
    }
}

/// A generic parameter: `T extends Check`.
class Generic {
    name: Name,
    bounds: Type[],
}

/// One argument of a tag: `value = 1`.
class TagArg {
    /// Null for a positional argument.
    name: Name?,
    value: Expr,
}

/// A tag on a declaration: `@Min(value = 1)`.
class Tag {
    name: Name,
    args: TagArg[],

    /// A tag with positional arguments.
    function new(name: string | Name, args: Expr[]) -> Tag throws never {
        Tag {
            name: root.ast._name(name),
            args: args.map((value) -> {
                TagArg {
                    name: null,
                    value: value,
                }
            }),
        }
    }
}

/// A field of a class: `total: int`.
class Field {
    name: Name,
    type: Type,
    docs: string?,
    tags: Tag[],
    /// (internal)
    _macros: _Piece[],

    /// A field with no docs and no tags.
    function new(name: string | Name, type: Type) -> Field throws never {
        Field {
            name: root.ast._name(name),
            type: type,
            docs: null,
            tags: [],
            _macros: [],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Field throws never {
        Field {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with another type.
    function with_type(self, type: Type) -> Field throws never {
        Field {
            ...self,
            type: type,
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Field throws never {
        Field {
            ...self,
            docs: docs,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Field throws never {
        Field {
            ...self,
            tags: tags,
        }
    }
}

/// A variant of an enum: `Paid`.
class Variant {
    name: Name,
    docs: string?,
    tags: Tag[],
    /// (internal)
    _macros: _Piece[],

    /// A variant with no docs and no tags.
    function new(name: string | Name) -> Variant throws never {
        Variant {
            name: root.ast._name(name),
            docs: null,
            tags: [],
            _macros: [],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Variant throws never {
        Variant {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Variant throws never {
        Variant {
            ...self,
            docs: docs,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Variant throws never {
        Variant {
            ...self,
            tags: tags,
        }
    }
}

// ─── Declarations ────────────────────────────────────────────────────────────

/// `function add(a: int, b: int) -> int { a + b }`, or a method of a class.
class Function {
    name: Name,
    docs: string?,
    generics: Generic[],
    params: Param[],
    returns: Type,
    /// Null when the function has no `throws`.
    throws: Type?,
    body: Block,
    /// (internal) `//baml:` lines and the macros still to run.
    _macros: _Piece[],
    /// (internal) `inline `, or nothing.
    _prefix: string,

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Function throws never {
        Function {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Function throws never {
        Function {
            ...self,
            docs: docs,
        }
    }

    /// A copy with other parameters.
    function with_params(self, params: Param[]) -> Function throws never {
        Function {
            ...self,
            params: params,
        }
    }

    /// A copy with another return type.
    function with_returns(self, returns: Type) -> Function throws never {
        Function {
            ...self,
            returns: returns,
        }
    }

    /// A copy with another `throws` type, or with none.
    function with_throws(self, throws: Type?) -> Function throws never {
        Function {
            ...self,
            throws: throws,
        }
    }

    /// A copy with another body.
    function with_body(self, body: Block) -> Function throws never {
        Function {
            ...self,
            body: body,
        }
    }
}

/// `class Order { ... }`
class Class {
    name: Name,
    docs: string?,
    generics: Generic[],
    fields: Field[],
    methods: Function[],
    implements: Implements[],
    /// The `@` tags before the class.
    tags: Tag[],
    /// (internal)
    _macros: _Piece[],

    /// A class with only fields.
    function new(name: string | Name, fields: Field[]) -> Class throws never {
        Class {
            name: root.ast._name(name),
            docs: null,
            generics: [],
            fields: fields,
            methods: [],
            implements: [],
            tags: [],
            _macros: [],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Class throws never {
        Class {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Class throws never {
        Class {
            ...self,
            docs: docs,
        }
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Class throws never {
        Class {
            ...self,
            generics: generics,
        }
    }

    /// A copy with other fields.
    function with_fields(self, fields: Field[]) -> Class throws never {
        Class {
            ...self,
            fields: fields,
        }
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Class throws never {
        Class {
            ...self,
            methods: methods,
        }
    }

    /// A copy with other `implements` blocks.
    function with_implements(self, implements: Implements[]) -> Class throws never {
        Class {
            ...self,
            implements: implements,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Class throws never {
        Class {
            ...self,
            tags: tags,
        }
    }
}

/// `enum Status { ... }`
class Enum {
    name: Name,
    docs: string?,
    variants: Variant[],
    /// The `@` tags before the enum.
    tags: Tag[],
    /// (internal)
    _macros: _Piece[],

    /// An enum with no docs and no tags.
    function new(name: string | Name, variants: Variant[]) -> Enum throws never {
        Enum {
            name: root.ast._name(name),
            docs: null,
            variants: variants,
            tags: [],
            _macros: [],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Enum throws never {
        Enum {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Enum throws never {
        Enum {
            ...self,
            docs: docs,
        }
    }

    /// A copy with other variants.
    function with_variants(self, variants: Variant[]) -> Enum throws never {
        Enum {
            ...self,
            variants: variants,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Enum throws never {
        Enum {
            ...self,
            tags: tags,
        }
    }
}

/// `interface Check { ... }`. What is in its braces cannot be looked at.
class Interface {
    name: Name,
    docs: string?,
    /// (internal) Everything between the docs and the name.
    _head: _Piece[],
    /// (internal) Everything after the name.
    _rest: _Piece[],

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Interface throws never {
        Interface {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Interface throws never {
        Interface {
            ...self,
            docs: docs,
        }
    }
}

/// `implements Check for Order { ... }`. What is in its braces cannot be looked
/// at.
class Implements {
    /// The interface: `Check`.
    interface: Type,
    /// The type that implements it, or null for a block in a class.
    target: Type?,
    docs: string?,
    /// (internal) Everything between the docs and the interface.
    _head: _Piece[],
    /// (internal) Everything after the type, or after the interface.
    _rest: _Piece[],

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Implements throws never {
        Implements {
            ...self,
            docs: docs,
        }
    }
}

/// `type Id = int`
class TypeAlias {
    name: Name,
    docs: string?,
    type: Type,
    /// (internal)
    _head: _Piece[],
    /// (internal) `<T>`, or nothing.
    _generics: _Piece[],

    /// A copy with another name.
    function with_name(self, name: string | Name) -> TypeAlias throws never {
        TypeAlias {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> TypeAlias throws never {
        TypeAlias {
            ...self,
            docs: docs,
        }
    }

    /// A copy that names another type.
    function with_type(self, type: Type) -> TypeAlias throws never {
        TypeAlias {
            ...self,
            type: type,
        }
    }
}

/// `const limit: int = 10`, outside a function.
class Let {
    name: Name,
    docs: string?,
    /// Null when none is written.
    type: Type?,
    value: Expr,
    /// (internal)
    _head: _Piece[],

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Let throws never {
        Let {
            ...self,
            name: root.ast._name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Let throws never {
        Let {
            ...self,
            docs: docs,
        }
    }

    /// A copy with another value.
    function with_value(self, value: Expr) -> Let throws never {
        Let {
            ...self,
            value: value,
        }
    }
}

/// `test "adds" { ... }`
class Test {
    /// The name, which is an expression: `"adds"`.
    name: Expr,
    docs: string?,
    body: Block,
    /// (internal) Everything between the docs and the name.
    _head: _Piece[],
    /// (internal) Everything between the name and the body.
    _with: _Piece[],

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Test throws never {
        Test {
            ...self,
            docs: docs,
        }
    }

    /// A copy with another body.
    function with_body(self, body: Block) -> Test throws never {
        Test {
            ...self,
            body: body,
        }
    }
}

/// `type Item` inside an `interface` or an `implements`.
class AssocType {
    name: Name,
    docs: string?,
    /// (internal)
    _head: _Piece[],
    /// (internal) Everything after the name.
    _rest: _Piece[],

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> AssocType throws never {
        AssocType {
            ...self,
            docs: docs,
        }
    }
}

/// Any declaration: what a macro returns a list of.
///
/// A macro whose first parameter is a `baml.ast.Item` goes on every declaration.
type Item = Function | Class | Enum | Interface | Implements | TypeAlias | Let | Test | AssocType;
