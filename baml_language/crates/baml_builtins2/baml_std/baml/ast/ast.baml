//! Declarations as code: what a `macro function` takes and returns.
//!
//! A macro runs apart from the program: it keeps nothing from one use to the next,
//! and `reflect.Package.current()` in it has only what the macros use. The compiler
//! talks to it on its standard input, so a macro cannot read that.
//!
//! Code is kept as the pieces of source text it was put together from, so that
//! the compiler can tell which file each part of a macro's result was written
//! in. That decides what a name in it means, and where an error in it is shown.

/// (internal) A piece of source text and where it was written.
class _Piece {
    text: string,
    /// The file of the `quote` that the text was written in. Empty for text that
    /// is in none.
    file: string,
    /// The hash of the text of `file`: two packages can have a file with one path.
    hash: string,
    /// Where the text starts in the file that the macro runs on. `-1` for text
    /// that is not from there.
    at: int,
}

/// (internal) Text that no file has.
function _made_up(text: string) -> _Piece throws never {
    _Piece {
        text: text,
        file: "",
        hash: "",
        at: -1,
    }
}

/// (internal) The text of `pieces`.
function _text(pieces: _Piece[]) -> string throws never {
    pieces.map((piece) -> { piece.text }).join("").trim()
}

/// (internal) The text of `pieces` for a person: the variables that another macro
/// declared have a mark in their names.
function _shown(pieces: _Piece[]) -> string throws never {
    let parts = _text(pieces).split("__baml_macro");
    let out = parts[0];
    for (let part in parts.slice(1, parts.length())) {
        let digits = 0;
        while (digits < part.length() && "0123456789".includes(part.slice(digits, digits + 1))) {
            digits += 1;
        }
        out += part.slice(digits, part.length());
    }
    out
}

/// (internal) `lists` in a row, with `separator` between them.
function _separated(lists: _Piece[][], separator: string) -> _Piece[] throws never {
    let all = lists.flat_map((list) -> { [_made_up(separator), ...list] });
    all.slice(1, all.length())
}

/// (internal) The code that a user gave as `text`. A comment at its end must not
/// go on in the code after it.
function _code(text: string) -> _Piece[] throws never {
    [
        _made_up(if (text.includes("//")) {
            text + "\n"
        } else {
            text
        }),
    ]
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
            _pieces: [_made_up(text)],
        }
    }

    /// Whether the code is the same text, wherever it was written.
    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _text(self._pieces) == _text(other._pieces)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            _text(self._pieces).hash(state)
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            _shown(self._pieces)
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
            _pieces: _code(text),
        }
    }

    /// The type of the first variable in `code`. A name in it means what it means
    /// where the quote is written, so a macro can use a type of its own package in a
    /// signature. A name in the text of `new` is looked up where the macro is used.
    ///
    /// # Examples
    ///
    /// ```baml
    /// f.with_returns(baml.ast.Type.of(quote { let _: Entry[] = []; }))
    /// ```
    function of(code: Block) -> Type throws never {
        code.all("TypePattern").at(0)?.get("type")?.to_type()
            ?? root.sys.panic("no variable in this quote has a type")
    }

    /// The code as a tree, to look into it or to change a part of it. Panics when
    /// the text is not a type.
    function node(self) -> Node throws never {
        _ask("a type", self._pieces)
    }

    /// Whether the code is the same text, wherever it was written.
    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _text(self._pieces) == _text(other._pieces)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            _text(self._pieces).hash(state)
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            _shown(self._pieces)
        }
    }
}

/// An expression: `a + b`.
class Expr {
    _pieces: _Piece[],

    /// The expression written as `text`. The text of other code does not say which
    /// of two variables with one name it means: splice the code itself instead.
    function new(text: string) -> Expr throws never {
        Expr {
            _pieces: _code(text),
        }
    }

    /// The code as a tree, to look into it or to change a part of it. Panics when
    /// the text is not an expression.
    function node(self) -> Node throws never {
        _ask("an expression", self._pieces)
    }

    /// Whether the code is the same text, wherever it was written.
    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _text(self._pieces) == _text(other._pieces)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            _text(self._pieces).hash(state)
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            _shown(self._pieces)
        }
    }
}

/// Code in braces: the body of a function, or a `quote { ... }`.
///
/// A block that is spliced into a quote stays a block of its own, so a quote that
/// adds one block after another to itself nests them. Blocks can be nested 128
/// levels deep. All quotes that one use of a macro makes share their variables.
class Block {
    /// (internal) The code with its braces.
    _pieces: _Piece[],

    /// The code as a tree, to look into it or to change a part of it.
    function node(self) -> Node throws never {
        _ask("a block", self._pieces)
    }

    /// The lines of the block: its statements, and the value at its end.
    function lines(self) -> Node[] throws never {
        self.node().lines()
    }

    /// Every node of a kind in it, but not in nodes of the kinds `skip`.
    function all(self, kind: Kind, skip: Kind[] = []) -> Node[] throws never {
        self.node().all(kind, skip = skip)
    }

    /// A copy with `change` of every node, inner ones first. See `Node.map`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// macro function renames_call(f: baml.ast.Function) -> baml.ast.Item[] {
    ///     [f.with_body(f.body.map((n) -> {
    ///         if (n.is_call("old_api")) { n.with_callee("new_api") } else { n }
    ///     }))]
    /// }
    /// ```
    function map<E>(self, change: (Node) -> Code? throws E, skip: Kind[] = []) -> Block throws E {
        self.node().map(change, skip = skip).to_block()
    }

    /// A copy with other lines.
    function with_lines(self, lines: Code[]) -> Block throws never {
        self.node().with_lines(lines).to_block()
    }

    /// A copy in which the variable `from` is called `to`. This is for the variables
    /// from outside of the block, like a parameter: those that it declares itself,
    /// and those of a quote, stay as they are. Panics when that would make some code
    /// mean something else.
    function rename(self, from: string | Name, to: string | Name) -> Block throws never {
        _renamed(self.node(), _name(from), _name(to)).to_block()
    }

    /// Whether the code is the same text, wherever it was written.
    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _text(self._pieces) == _text(other._pieces)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            _text(self._pieces).hash(state)
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            _shown(self._pieces)
        }
    }
}

/// (internal) Whether a `?` or a `[]` after the type is only of its last part.
function _is_open(t: Type) -> bool throws never {
    let text = t.to_string();
    text.includes("|") || text.includes("->")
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
    let simple = !_is_open(t) && !text.includes("//");
    let pieces = if (simple) {
        [...t._pieces, _made_up("?")]
    } else {
        [_made_up("("), ...t._pieces, _made_up(")?")]
    };
    Type { _pieces: pieces }
}

// ─── Parts of declarations ───────────────────────────────────────────────────

/// A parameter of a function: `a: int = 0`.
class Param {
    name: Name,
    /// Null for `self`.
    type: Type?,
    /// The default value, or null without one.
    default: Expr?,

    /// A parameter with no default value. Only `self` has no type.
    function new(name: string | Name, type: Type?) -> Param throws never {
        Param {
            name: _name(name),
            type: type,
            default: null,
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Param throws never {
        Param {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with another type.
    function with_type(self, type: Type) -> Param throws never {
        Param {
            ...root.deep_copy(self),
            type: type,
        }
    }

    /// A copy with another default value, or with none.
    function with_default(self, value: Expr?) -> Param throws never {
        Param {
            ...root.deep_copy(self),
            default: value,
        }
    }
}

/// A generic parameter: `T extends Check`.
class Generic {
    name: Name,
    bounds: Type[],

    /// A generic parameter that can be any type that meets all of `bounds`.
    function new(name: string | Name, bounds: Type[]) -> Generic throws never {
        Generic {
            name: _name(name),
            bounds: bounds,
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Generic throws never {
        Generic {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other bounds.
    function with_bounds(self, bounds: Type[]) -> Generic throws never {
        Generic {
            ...root.deep_copy(self),
            bounds: bounds,
        }
    }
}

/// One argument of a tag: `value = 1`.
class TagArg {
    /// Null for a positional argument.
    name: Name?,
    value: Expr,

    /// An argument with a name, or a positional one without.
    function new(name: string | Name | null, value: Expr) -> TagArg throws never {
        TagArg {
            name: if (name == null) { null } else { _name(name) },
            value: value,
        }
    }

    /// A copy with another name, or with none.
    function with_name(self, name: string | Name | null) -> TagArg throws never {
        TagArg {
            ...root.deep_copy(self),
            name: if (name == null) { null } else { _name(name) },
        }
    }

    /// A copy with another value.
    function with_value(self, value: Expr) -> TagArg throws never {
        TagArg {
            ...root.deep_copy(self),
            value: value,
        }
    }
}

/// A tag on a declaration: `@Min(value = 1)`.
class Tag {
    name: Name,
    args: TagArg[],

    /// A tag with positional arguments. `with_args` takes those with a name.
    function new(name: string | Name, args: Expr[]) -> Tag throws never {
        Tag {
            name: _name(name),
            args: args.map((value) -> { TagArg.new(null, value) }),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Tag throws never {
        Tag {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other arguments.
    function with_args(self, args: TagArg[]) -> Tag throws never {
        Tag {
            ...root.deep_copy(self),
            args: args,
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
            name: _name(name),
            type: type,
            docs: null,
            tags: [],
            _macros: [],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Field throws never {
        Field {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with another type.
    function with_type(self, type: Type) -> Field throws never {
        Field {
            ...root.deep_copy(self),
            type: type,
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Field throws never {
        Field {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Field throws never {
        Field {
            ...root.deep_copy(self),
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
            name: _name(name),
            docs: null,
            tags: [],
            _macros: [],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Variant throws never {
        Variant {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Variant throws never {
        Variant {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Variant throws never {
        Variant {
            ...root.deep_copy(self),
            tags: tags,
        }
    }
}

// ─── Declarations ────────────────────────────────────────────────────────────

/// `function add(a: int, b: int) -> int { a + b }`, or a method of a class.
class Function {
    name: Name,
    /// The class that it is a method of, or null. In an `implements ... for B`, it
    /// is `B`.
    class_name: Name?,
    docs: string?,
    generics: Generic[],
    params: Param[],
    returns: Type,
    /// Null when the function has no `throws`.
    throws: Type?,
    /// Empty, without braces, for a `rust` function and for a method of an interface
    /// that has none.
    body: Block,
    /// (internal) `//baml:` lines and the macros still to run.
    _head: _Piece[],
    /// (internal) All from there to the name.
    _keywords: _Piece[],

    /// A function with no docs, no generic parameters and no `throws`. With null
    /// for the body it is the signature of a function in an interface.
    function new(name: string | Name, params: Param[], returns: Type, body: Block?) -> Function
        throws never
    {
        Function {
            name: _name(name),
            class_name: null,
            docs: null,
            generics: [],
            params: params,
            returns: returns,
            throws: null,
            body: body ?? Block { _pieces: [] },
            _head: [],
            _keywords: [_made_up("function ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            generics: generics,
        }
    }

    /// A copy with other parameters.
    function with_params(self, params: Param[]) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            params: params,
        }
    }

    /// A copy with another return type.
    function with_returns(self, returns: Type) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            returns: returns,
        }
    }

    /// A copy with another `throws` type, or with none.
    function with_throws(self, throws: Type?) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            throws: throws,
        }
    }

    /// A copy with another body. A `rust` function becomes one in BAML.
    function with_body(self, body: Block) -> Function throws never {
        Function {
            ...root.deep_copy(self),
            body: body,
            _keywords: if (_text(self._keywords).starts_with("inline")) {
                self._keywords
            } else {
                [_made_up("function ")]
            },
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
    _head: _Piece[],

    /// A class with only fields.
    function new(name: string | Name, fields: Field[]) -> Class throws never {
        Class {
            name: _name(name),
            docs: null,
            generics: [],
            fields: fields,
            methods: [],
            implements: [],
            tags: [],
            _head: [_made_up("class ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Class throws never {
        Class {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Class throws never {
        Class {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Class throws never {
        Class {
            ...root.deep_copy(self),
            generics: generics,
        }
    }

    /// A copy with other fields.
    function with_fields(self, fields: Field[]) -> Class throws never {
        Class {
            ...root.deep_copy(self),
            fields: fields,
        }
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Class throws never {
        Class {
            ...root.deep_copy(self),
            methods: methods,
        }
    }

    /// A copy with other `implements` blocks.
    function with_implements(self, implements: Implements[]) -> Class throws never {
        Class {
            ...root.deep_copy(self),
            implements: implements,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Class throws never {
        Class {
            ...root.deep_copy(self),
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
    _head: _Piece[],

    /// An enum with no docs and no tags.
    function new(name: string | Name, variants: Variant[]) -> Enum throws never {
        Enum {
            name: _name(name),
            docs: null,
            variants: variants,
            tags: [],
            _head: [_made_up("enum ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Enum throws never {
        Enum {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Enum throws never {
        Enum {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other variants.
    function with_variants(self, variants: Variant[]) -> Enum throws never {
        Enum {
            ...root.deep_copy(self),
            variants: variants,
        }
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Enum throws never {
        Enum {
            ...root.deep_copy(self),
            tags: tags,
        }
    }
}

/// `interface Check { ... }`
class Interface {
    name: Name,
    docs: string?,
    generics: Generic[],
    /// The interfaces that a type must implement too: `requires Named`.
    parents: Type[],
    /// The associated types: `type Item`.
    types: AssocType[],
    fields: Field[],
    /// The body of a method is its default. It is empty for one without a default.
    methods: Function[],
    /// (internal) Everything between the docs and the name.
    _head: _Piece[],

    /// An interface with only methods.
    function new(name: string | Name, methods: Function[]) -> Interface throws never {
        Interface {
            name: _name(name),
            docs: null,
            generics: [],
            parents: [],
            types: [],
            fields: [],
            methods: methods,
            _head: [_made_up("interface ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            generics: generics,
        }
    }

    /// A copy with other parents.
    function with_parents(self, parents: Type[]) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            parents: parents,
        }
    }

    /// A copy with other associated types.
    function with_types(self, types: AssocType[]) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            types: types,
        }
    }

    /// A copy with other fields.
    function with_fields(self, fields: Field[]) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            fields: fields,
        }
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Interface throws never {
        Interface {
            ...root.deep_copy(self),
            methods: methods,
        }
    }
}

/// A field of an interface that is a field of the class with another name:
/// `name as title`.
class FieldLink {
    /// The name in the interface.
    name: Name,
    /// The name in the class.
    class_field: Name,
    docs: string?,

    /// `name as class_field`
    function new(name: string | Name, class_field: string | Name) -> FieldLink throws never {
        FieldLink {
            name: _name(name),
            class_field: _name(class_field),
            docs: null,
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> FieldLink throws never {
        FieldLink {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy for another field of the class.
    function with_class_field(self, class_field: string | Name) -> FieldLink throws never {
        FieldLink {
            ...root.deep_copy(self),
            class_field: _name(class_field),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> FieldLink throws never {
        FieldLink {
            ...root.deep_copy(self),
            docs: docs,
        }
    }
}

/// `implements Check for Order { ... }`, or `implements Check { ... }` in a class.
class Implements {
    /// The interface: `Check`.
    interface_type: Type,
    /// The type that implements it, or null for a block in a class.
    target: Type?,
    docs: string?,
    generics: Generic[],
    /// The associated types: `type Item = int`.
    types: AssocType[],
    /// The fields that have another name in the class.
    links: FieldLink[],
    methods: Function[],
    /// (internal) Everything between the docs and the generic parameters.
    _head: _Piece[],

    /// `target` implementing `interface_type`, with only methods. Without a target,
    /// it is a block for the `implements` of a class.
    function new(interface_type: Type, target: Type?, methods: Function[]) -> Implements
        throws never
    {
        Implements {
            interface_type: interface_type,
            target: target,
            docs: null,
            generics: [],
            types: [],
            links: [],
            methods: methods,
            _head: [_made_up("implements")],
        }
    }

    /// A copy for another interface.
    function with_interface_type(self, interface_type: Type) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            interface_type: interface_type,
        }
    }

    /// A copy for another type, or for a class that it is put in.
    function with_target(self, target: Type?) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            target: target,
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            generics: generics,
        }
    }

    /// A copy with other associated types.
    function with_types(self, types: AssocType[]) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            types: types,
        }
    }

    /// A copy with other links of fields.
    function with_links(self, links: FieldLink[]) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            links: links,
        }
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Implements throws never {
        Implements {
            ...root.deep_copy(self),
            methods: methods,
        }
    }
}

/// `type Id = int`
class TypeAlias {
    name: Name,
    docs: string?,
    generics: Generic[],
    type: Type,
    /// (internal)
    _head: _Piece[],

    /// `type name = type`
    function new(name: string | Name, type: Type) -> TypeAlias throws never {
        TypeAlias {
            name: _name(name),
            docs: null,
            generics: [],
            type: type,
            _head: [_made_up("type ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> TypeAlias throws never {
        TypeAlias {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> TypeAlias throws never {
        TypeAlias {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> TypeAlias throws never {
        TypeAlias {
            ...root.deep_copy(self),
            generics: generics,
        }
    }

    /// A copy that names another type.
    function with_type(self, type: Type) -> TypeAlias throws never {
        TypeAlias {
            ...root.deep_copy(self),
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

    /// `const name: type = value`
    function new(name: string | Name, type: Type, value: Expr) -> Let throws never {
        Let {
            name: _name(name),
            docs: null,
            type: type,
            value: value,
            _head: [_made_up("const ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Let throws never {
        Let {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Let throws never {
        Let {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with another type, or with none.
    function with_type(self, type: Type?) -> Let throws never {
        Let {
            ...root.deep_copy(self),
            type: type,
        }
    }

    /// A copy with another value.
    function with_value(self, value: Expr) -> Let throws never {
        Let {
            ...root.deep_copy(self),
            value: value,
        }
    }
}

/// `test "adds" { ... }`
class Test {
    /// The name, which is an expression: `"adds"`.
    name: Expr,
    docs: string?,
    /// What runs it: the `a, b` of `with a, b`.
    runners: Expr[],
    body: Block,
    /// (internal) Everything between the docs and the name.
    _head: _Piece[],

    /// `test "name" { ... }`
    function new(name: string, body: Block) -> Test throws never {
        Test {
            name: Expr.new(_string_literal(name)),
            docs: null,
            runners: [],
            body: body,
            _head: [_made_up("test ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Expr) -> Test throws never {
        let code = match (name) {
            let text: string => Expr.new(_string_literal(text)),
            let code: Expr => code,
        };
        Test {
            ...root.deep_copy(self),
            name: code,
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Test throws never {
        Test {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy that other code runs.
    function with_runners(self, runners: Expr[]) -> Test throws never {
        Test {
            ...root.deep_copy(self),
            runners: runners,
        }
    }

    /// A copy with another body.
    function with_body(self, body: Block) -> Test throws never {
        Test {
            ...root.deep_copy(self),
            body: body,
        }
    }
}

/// `type Item extends Bound = Default` in an interface, or `type Item = int` in an
/// `implements`.
class AssocType {
    name: Name,
    docs: string?,
    /// What the type must implement, or null.
    bound: Type?,
    /// The type it stands for, or the default. Null without one.
    type: Type?,
    /// (internal)
    _head: _Piece[],

    /// `type name = type`, or only `type name` in an interface.
    function new(name: string | Name, type: Type?) -> AssocType throws never {
        AssocType {
            name: _name(name),
            docs: null,
            bound: null,
            type: type,
            _head: [_made_up("type ")],
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> AssocType throws never {
        AssocType {
            ...root.deep_copy(self),
            name: _name(name),
        }
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> AssocType throws never {
        AssocType {
            ...root.deep_copy(self),
            docs: docs,
        }
    }

    /// A copy with another bound, or with none.
    function with_bound(self, bound: Type?) -> AssocType throws never {
        AssocType {
            ...root.deep_copy(self),
            bound: bound,
        }
    }

    /// A copy with another type, or with none.
    function with_type(self, type: Type?) -> AssocType throws never {
        AssocType {
            ...root.deep_copy(self),
            type: type,
        }
    }
}

/// Any declaration: what a macro returns a list of.
///
/// A macro whose first parameter is a `baml.ast.Item` goes on all of them.
type Item = Function | Class | Enum | Interface | Implements | TypeAlias | Let | Test | AssocType;
