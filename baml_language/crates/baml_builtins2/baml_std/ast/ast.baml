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

    implements baml.Clone {}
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

/// (internal) Code as its pieces. Its text is what it is equal by.
class _Source {
    pieces: _Piece[],

    implements baml.Clone {}

    /// The text for the compiler.
    function text(self) -> string throws never {
        self.pieces.map((piece) -> { piece.text }).join("").trim()
    }

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.text() == other.text()
        }

        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.text().hash(state)
        }
    }

    /// The text for a person: the variables that another macro declared have a mark
    /// in their names.
    implements baml.ToString {
        function to_string(self) -> string throws never {
            own parts = self.text().split("__baml_macro");
            own out = parts[0];
            for (own part in parts.slice(1, parts.length())) {
                own digits = 0;
                while (
                    digits < part.length() && "0123456789".includes(part.slice(digits, digits + 1))
                ) {
                    digits += 1;
                }
                out += part.slice(digits, part.length());
            }
            out
        }
    }
}

/// (internal) `parts` in a row: code, and text that no file has.
function _joined(parts: (string | _Source)[]) -> _Source throws never {
    _Source {
        pieces: parts.flat_map((part) -> {
            match (part) {
                borrow text: string => [_made_up(text)],
                borrow source: _Source => source.pieces.clone(),
            }
        }),
    }
}

/// (internal) `sources` in a row, with `separator` between them.
function _separated(sources: _Source[], separator: string) -> _Source throws never {
    own all = sources.flat_map((source) -> {
        [_made_up(separator), ...source.pieces.clone()]
    });
    _Source {
        pieces: all.slice(1, all.length()),
    }
}

/// (internal)
function _in_parens(source: _Source) -> _Source throws never {
    _joined(["(", source.clone(), ")"])
}

/// (internal) The code that a user gave as `text`. A comment at its end must not
/// go on in the code after it.
function _code(text: string) -> _Source throws never {
    if (text.includes("//")) {
        _joined([text, "\n"])
    } else {
        _joined([text])
    }
}

/// (internal) `text` as a BAML string literal.
function _string_literal(text: string) -> string throws never {
    own escaped = text
        .replace_all("\\", "\\\\")
        .replace_all("\"", "\\\"")
        .replace_all("\n", "\\n")
        .replace_all("\r", "\\r")
        .replace_all("\t", "\\t");
    `"${escaped}"`
}

/// (internal) A copy of `old`, which shares nothing with it, after `change` of the
/// copy.
function _changed<T extends baml.Clone>(old: T, mut change: mut (mut T) -> void throws never) -> T throws never {
    own copy = old.clone();
    change(mut copy);
    copy
}

// ─── Code ────────────────────────────────────────────────────────────────────

/// The name of a declaration, a field, a parameter or a variant. Two names are equal
/// when their text is the same, wherever each was written.
class Name {
    _source: _Source,

    implements baml.Clone {}

    /// A name with the given text.
    function new(text: string) -> Name throws never {
        Name {
            _source: _joined([text]),
        }
    }

    implements baml.ToString {
        function to_string(self) -> string throws never {
            self._source.to_string()
        }
    }
}

/// (internal) A name given as text or as a name.
function _name(name: string | Name) -> Name throws never {
    match (name) {
        borrow text: string => Name.new(text),
        borrow name: Name => name.clone(),
    }
}

/// A type, as it was written: `string?`.
///
/// Two spellings of one type are different code. With `type Id = int`, the text
/// of a field's type is `Id` or `int`, whichever the field was declared with.
/// Two types are equal when their text is the same, wherever each was written.
class Type {
    _source: _Source,

    implements baml.Clone {}

    /// The type written as `text`.
    function new(text: string) -> Type throws never {
        Type {
            _source: _code(text),
        }
    }

    /// The type of the first variable in `code`. A name in it means what it means
    /// where the quote is written, so a macro can use a type of its own package in a
    /// signature. A name in the text of `new` is looked up where the macro is used.
    ///
    /// # Examples
    ///
    /// ```baml
    /// f.with_returns(ast.Type.of(quote { let _: Entry[] = []; }))
    /// ```
    function of(code: Block) -> Type throws never {
        code.all("TypePattern").at(0)?.get("type")?.to_type()
            ?? baml.sys.panic("no variable in this quote has a type")
    }

    /// The code as a tree, to look into it or to change a part of it. Panics when
    /// the text is not a type.
    function node(self) -> Node throws never {
        _ask("a type", self._source)
    }

    implements baml.ToString {
        function to_string(self) -> string throws never {
            self._source.to_string()
        }
    }
}

/// An expression: `a + b`. Two expressions are equal when their text is the same,
/// wherever each was written.
class Expr {
    _source: _Source,

    implements baml.Clone {}

    /// The expression written as `text`. The text of other code does not say which
    /// of two variables with one name it means: splice the code itself instead.
    function new(text: string) -> Expr throws never {
        Expr {
            _source: _code(text),
        }
    }

    /// The code as a tree, to look into it or to change a part of it. Panics when
    /// the text is not an expression.
    function node(self) -> Node throws never {
        _ask("an expression", self._source)
    }

    implements baml.ToString {
        function to_string(self) -> string throws never {
            self._source.to_string()
        }
    }
}

/// Code in braces: the body of a function, or a `quote { ... }`.
///
/// A block that is spliced into a quote stays a block of its own, so a quote that
/// adds one block after another to itself nests them. Blocks can be nested 128
/// levels deep. All quotes that one use of a macro makes share their variables.
/// Two blocks are equal when their text is the same, wherever each was written.
class Block {
    /// (internal) The code with its braces.
    _source: _Source,

    implements baml.Clone {}

    /// The code as a tree, to look into it or to change a part of it.
    function node(self) -> Node throws never {
        _ask("a block", self._source)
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
    /// macro function renames_call(f: ast.Function) -> ast.Item[] {
    ///     [f.with_body(f.body.map((n) -> {
    ///         if (n.is_call("old_api")) { n.with_callee("new_api") } else { n }
    ///     }))]
    /// }
    /// ```
    function map<E>(
        self,
        mut change: mut (Node) -> Code? throws E,
        skip: Kind[] = [],
    ) -> Block throws E {
        self.node().map(mut change, skip = skip).to_block()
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

    implements baml.ToString {
        function to_string(self) -> string throws never {
            self._source.to_string()
        }
    }
}

/// (internal) Whether a `?` or a `[]` after the type is only of its last part.
function _is_open(t: Type) -> bool throws never {
    own text = t.to_string();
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
/// macro function partial(c: ast.Class) -> ast.Item[] {
///     [c.with_fields(c.fields.map((f) -> { f.with_type(ast.optional(f.type)) }))]
/// }
/// ```
function optional(t: Type) -> Type throws never {
    own text = t.to_string();
    // The `?` of `() -> int?` is not of the function.
    if (text.ends_with("?") && !text.includes("->")) {
        return t.clone();
    }
    // `?` binds to the last member of a union and to the return type of a
    // function type.
    own code = if (_is_open(t) || text.includes("//")) {
        _in_parens(t._source)
    } else {
        t._source.clone()
    };
    Type {
        _source: _joined([own code, "?"]),
    }
}

// ─── Parts of declarations ───────────────────────────────────────────────────

/// How a parameter takes its argument: `"own"`, `"mut"`, or `"last"`.
type ParamMode = "own" | "mut" | "last";

/// A parameter of a function: `a: int = 0`, `own a: int`, `mut self`.
class Param {
    /// `"own"`, `"mut"`, `"last"`, or null for a shared borrow.
    mut mode: ParamMode?,
    mut name: Name,
    /// Null for `self`.
    mut type: Type?,
    /// The default value, or null without one.
    mut default: Expr?,

    implements baml.Clone {}

    /// A parameter with no default value and a shared borrow mode. Only `self` has
    /// no type.
    function new(name: string | Name, type: Type?) -> Param throws never {
        Param {
            mode: null,
            name: _name(name),
            type: type.clone(),
            default: null,
        }
    }

    /// A copy with another ownership mode, or with none for a shared borrow.
    function with_mode(self, mode: ParamMode?) -> Param throws never {
        _changed(self, (mut copy) -> {
            copy.mode = mode;
        })
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Param throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with another type.
    function with_type(self, type: Type) -> Param throws never {
        _changed(self, (mut copy) -> {
            copy.type = type.clone();
        })
    }

    /// A copy with another default value, or with none.
    function with_default(self, value: Expr?) -> Param throws never {
        _changed(self, (mut copy) -> {
            copy.default = value.clone();
        })
    }
}

/// A generic parameter: `T extends Check`.
class Generic {
    mut name: Name,
    mut bounds: Type[],

    implements baml.Clone {}

    /// A generic parameter that can be any type that meets all of `bounds`.
    function new(name: string | Name, bounds: Type[]) -> Generic throws never {
        Generic {
            name: _name(name),
            bounds: bounds.clone(),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Generic throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other bounds.
    function with_bounds(self, bounds: Type[]) -> Generic throws never {
        _changed(self, (mut copy) -> {
            copy.bounds = bounds.clone();
        })
    }
}

/// One argument of a tag: `value = 1`.
class TagArg {
    /// Null for a positional argument.
    mut name: Name?,
    mut value: Expr,

    implements baml.Clone {}

    /// An argument with a name, or a positional one without.
    function new(name: string | Name | null, value: Expr) -> TagArg throws never {
        TagArg {
            name: if (name == null) { null } else { _name(name) },
            value: value.clone(),
        }
    }

    /// A copy with another name, or with none.
    function with_name(self, name: string | Name | null) -> TagArg throws never {
        TagArg.new(name, self.value)
    }

    /// A copy with another value.
    function with_value(self, value: Expr) -> TagArg throws never {
        _changed(self, (mut copy) -> {
            copy.value = value.clone();
        })
    }
}

/// A tag on a declaration: `@Min(value = 1)`.
class Tag {
    mut name: Name,
    mut args: TagArg[],

    implements baml.Clone {}

    /// A tag with positional arguments. `with_args` takes those with a name.
    function new(name: string | Name, args: Expr[]) -> Tag throws never {
        Tag {
            name: _name(name),
            args: args.map((value) -> { TagArg.new(null, value) }),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Tag throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other arguments.
    function with_args(self, args: TagArg[]) -> Tag throws never {
        _changed(self, (mut copy) -> {
            copy.args = args.clone();
        })
    }
}

/// A field of a class: `total: int`, or `mut total: int`.
class Field {
    mut name: Name,
    mut type: Type,
    mut is_mut: bool,
    mut docs: string?,
    mut tags: Tag[],
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// An immutable field with no docs and no tags.
    function new(name: string | Name, type: Type) -> Field throws never {
        Field {
            name: _name(name),
            type: type.clone(),
            is_mut: false,
            docs: null,
            tags: [],
            _head: _joined([]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Field throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with another type.
    function with_type(self, type: Type) -> Field throws never {
        _changed(self, (mut copy) -> {
            copy.type = type.clone();
        })
    }

    /// A copy that is mutable or immutable.
    function with_mut(self, is_mut: bool) -> Field throws never {
        _changed(self, (mut copy) -> {
            copy.is_mut = is_mut;
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Field throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Field throws never {
        _changed(self, (mut copy) -> {
            copy.tags = tags.clone();
        })
    }
}

/// A variant of an enum: `Paid`.
class Variant {
    mut name: Name,
    mut docs: string?,
    mut tags: Tag[],
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// A variant with no docs and no tags.
    function new(name: string | Name) -> Variant throws never {
        Variant {
            name: _name(name),
            docs: null,
            tags: [],
            _head: _joined([]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Variant throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Variant throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Variant throws never {
        _changed(self, (mut copy) -> {
            copy.tags = tags.clone();
        })
    }
}

// Each declaration, field and variant has a `_head`: all that is written before its
// name but the docs and those tags that are a part of their own. It has the macros
// that are still to run, the `//baml:` lines and the keywords.

// ─── Declarations ────────────────────────────────────────────────────────────

/// `function add(a: int, b: int) -> int { a + b }`, or a method of a class.
class Function {
    mut name: Name,
    /// The class that it is a method of, or null. In an `implements ... for B`, it
    /// is `B`.
    mut class_name: Name?,
    mut docs: string?,
    mut generics: Generic[],
    mut params: Param[],
    mut returns: Type,
    /// Null when the function has no `throws`.
    mut throws: Type?,
    /// Empty, without braces, for a `rust` function and for a method of an interface
    /// that has none.
    mut body: Block,
    /// (internal) The `lends ...` clause, or null without one.
    mut _lends: _Source?,
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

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
            params: params.clone(),
            returns: returns.clone(),
            throws: null,
            body: body.clone()
                ?? Block {
                    _source: _joined([]),
                },
            _lends: null,
            _head: _joined(["function "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.generics = generics.clone();
        })
    }

    /// A copy with other parameters.
    function with_params(self, params: Param[]) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.params = params.clone();
        })
    }

    /// A copy with another return type.
    function with_returns(self, returns: Type) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.returns = returns.clone();
        })
    }

    /// A copy with another `throws` type, or with none.
    function with_throws(self, throws: Type?) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.throws = throws.clone();
        })
    }

    /// A copy with another body. A `rust` function becomes one in BAML.
    function with_body(self, body: Block) -> Function throws never {
        _changed(self, (mut copy) -> {
            copy.body = body.clone();
            copy._head = _without_rust(copy._head);
        })
    }
}

/// (internal) The head of a function that is now in BAML. `//rust:async` goes with the
/// `rust`.
function _without_rust(head: _Source) -> _Source throws never {
    own keywords = head.pieces[head.pieces.length() - 1].text;
    if (!keywords.starts_with("rust") && !keywords.starts_with("builtin")) {
        return head.clone();
    }
    own lines = head.pieces
        .slice(0, head.pieces.length() - 1)
        .filter((piece) -> { !piece.text.starts_with("//") });
    _Source {
        pieces: [...lines, _made_up("function ")],
    }
}

/// `class Order { ... }`
class Class {
    mut name: Name,
    mut docs: string?,
    mut generics: Generic[],
    mut fields: Field[],
    mut methods: Function[],
    mut implements: Implements[],
    /// The `@` tags before the class.
    mut tags: Tag[],
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// A class with only fields.
    function new(name: string | Name, fields: Field[]) -> Class throws never {
        Class {
            name: _name(name),
            docs: null,
            generics: [],
            fields: fields.clone(),
            methods: [],
            implements: [],
            tags: [],
            _head: _joined(["class "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.generics = generics.clone();
        })
    }

    /// A copy with other fields.
    function with_fields(self, fields: Field[]) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.fields = fields.clone();
        })
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.methods = methods.clone();
        })
    }

    /// A copy with other `implements` blocks.
    function with_implements(self, implements: Implements[]) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.implements = implements.clone();
        })
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Class throws never {
        _changed(self, (mut copy) -> {
            copy.tags = tags.clone();
        })
    }
}

/// `enum Status { ... }`
class Enum {
    mut name: Name,
    mut docs: string?,
    mut variants: Variant[],
    /// The `@` tags before the enum.
    mut tags: Tag[],
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// An enum with no docs and no tags.
    function new(name: string | Name, variants: Variant[]) -> Enum throws never {
        Enum {
            name: _name(name),
            docs: null,
            variants: variants.clone(),
            tags: [],
            _head: _joined(["enum "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Enum throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Enum throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other variants.
    function with_variants(self, variants: Variant[]) -> Enum throws never {
        _changed(self, (mut copy) -> {
            copy.variants = variants.clone();
        })
    }

    /// A copy with other tags.
    function with_tags(self, tags: Tag[]) -> Enum throws never {
        _changed(self, (mut copy) -> {
            copy.tags = tags.clone();
        })
    }
}

/// `interface Check { ... }`
class Interface {
    mut name: Name,
    mut docs: string?,
    mut generics: Generic[],
    /// The interfaces that a type must implement too: `requires Named`.
    mut parents: Type[],
    /// The associated types: `type Item`.
    mut types: AssocType[],
    mut fields: Field[],
    /// The body of a method is its default. It is empty for one without a default.
    mut methods: Function[],
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// An interface with only methods.
    function new(name: string | Name, methods: Function[]) -> Interface throws never {
        Interface {
            name: _name(name),
            docs: null,
            generics: [],
            parents: [],
            types: [],
            fields: [],
            methods: methods.clone(),
            _head: _joined(["interface "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.generics = generics.clone();
        })
    }

    /// A copy with other parents.
    function with_parents(self, parents: Type[]) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.parents = parents.clone();
        })
    }

    /// A copy with other associated types.
    function with_types(self, types: AssocType[]) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.types = types.clone();
        })
    }

    /// A copy with other fields.
    function with_fields(self, fields: Field[]) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.fields = fields.clone();
        })
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Interface throws never {
        _changed(self, (mut copy) -> {
            copy.methods = methods.clone();
        })
    }
}

/// A field of an interface that is a field of the class with another name:
/// `name as title`.
class FieldLink {
    /// The name in the interface.
    mut name: Name,
    /// The name in the class.
    mut class_field: Name,
    mut docs: string?,

    implements baml.Clone {}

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
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy for another field of the class.
    function with_class_field(self, class_field: string | Name) -> FieldLink throws never {
        _changed(self, (mut copy) -> {
            copy.class_field = _name(class_field);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> FieldLink throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }
}

/// `implements Check for Order { ... }`, or `implements Check { ... }` in a class.
class Implements {
    /// The interface: `Check`.
    mut interface_type: Type,
    /// The type that implements it, or null for a block in a class.
    mut target: Type?,
    mut docs: string?,
    mut generics: Generic[],
    /// The associated types: `type Item = int`.
    mut types: AssocType[],
    /// The fields that have another name in the class.
    mut links: FieldLink[],
    mut methods: Function[],
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// `target` implementing `interface_type`, with only methods. Without a target,
    /// it is a block for the `implements` of a class.
    function new(interface_type: Type, target: Type?, methods: Function[]) -> Implements
        throws never
    {
        Implements {
            interface_type: interface_type.clone(),
            target: target.clone(),
            docs: null,
            generics: [],
            types: [],
            links: [],
            methods: methods.clone(),
            _head: _joined(["implements"]),
        }
    }

    /// A copy for another interface.
    function with_interface_type(self, interface_type: Type) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.interface_type = interface_type.clone();
        })
    }

    /// A copy for another type, or for a class that it is put in.
    function with_target(self, target: Type?) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.target = target.clone();
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.generics = generics.clone();
        })
    }

    /// A copy with other associated types.
    function with_types(self, types: AssocType[]) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.types = types.clone();
        })
    }

    /// A copy with other links of fields.
    function with_links(self, links: FieldLink[]) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.links = links.clone();
        })
    }

    /// A copy with other methods.
    function with_methods(self, methods: Function[]) -> Implements throws never {
        _changed(self, (mut copy) -> {
            copy.methods = methods.clone();
        })
    }
}

/// `type Id = int`
class TypeAlias {
    mut name: Name,
    mut docs: string?,
    mut generics: Generic[],
    mut type: Type,
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// `type name = type`
    function new(name: string | Name, type: Type) -> TypeAlias throws never {
        TypeAlias {
            name: _name(name),
            docs: null,
            generics: [],
            type: type.clone(),
            _head: _joined(["type "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> TypeAlias throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> TypeAlias throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with other generic parameters.
    function with_generics(self, generics: Generic[]) -> TypeAlias throws never {
        _changed(self, (mut copy) -> {
            copy.generics = generics.clone();
        })
    }

    /// A copy that names another type.
    function with_type(self, type: Type) -> TypeAlias throws never {
        _changed(self, (mut copy) -> {
            copy.type = type.clone();
        })
    }
}

/// `const limit: int = 10`, outside a function.
class Let {
    mut name: Name,
    mut docs: string?,
    /// Null when none is written.
    mut type: Type?,
    mut value: Expr,
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// `const name: type = value`
    function new(name: string | Name, type: Type, value: Expr) -> Let throws never {
        Let {
            name: _name(name),
            docs: null,
            type: type.clone(),
            value: value.clone(),
            _head: _joined(["const "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> Let throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Let throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with another type, or with none.
    function with_type(self, type: Type?) -> Let throws never {
        _changed(self, (mut copy) -> {
            copy.type = type.clone();
        })
    }

    /// A copy with another value.
    function with_value(self, value: Expr) -> Let throws never {
        _changed(self, (mut copy) -> {
            copy.value = value.clone();
        })
    }
}

/// `test "adds" { ... }`
class Test {
    /// The name, which is an expression: `"adds"`.
    mut name: Expr,
    mut docs: string?,
    /// What runs it: the `a, b` of `with a, b`.
    mut runners: Expr[],
    mut body: Block,
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// `test "name" { ... }`
    function new(name: string, body: Block) -> Test throws never {
        Test {
            name: Expr.new(_string_literal(name)),
            docs: null,
            runners: [],
            body: body.clone(),
            _head: _joined(["test "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Expr) -> Test throws never {
        _changed(self, (mut copy) -> {
            copy.name = match (name) {
                borrow text: string => Expr.new(_string_literal(text)),
                borrow code: Expr => code.clone(),
            };
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> Test throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy that other code runs.
    function with_runners(self, runners: Expr[]) -> Test throws never {
        _changed(self, (mut copy) -> {
            copy.runners = runners.clone();
        })
    }

    /// A copy with another body.
    function with_body(self, body: Block) -> Test throws never {
        _changed(self, (mut copy) -> {
            copy.body = body.clone();
        })
    }
}

/// `type Item extends Bound = Default` in an interface, or `type Item = int` in an
/// `implements`.
class AssocType {
    mut name: Name,
    mut docs: string?,
    /// What the type must implement, or null.
    mut bound: Type?,
    /// The type it stands for, or the default. Null without one.
    mut type: Type?,
    /// (internal)
    mut _head: _Source,

    implements baml.Clone {}

    /// `type name = type`, or only `type name` in an interface.
    function new(name: string | Name, type: Type?) -> AssocType throws never {
        AssocType {
            name: _name(name),
            docs: null,
            bound: null,
            type: type.clone(),
            _head: _joined(["type "]),
        }
    }

    /// A copy with another name.
    function with_name(self, name: string | Name) -> AssocType throws never {
        _changed(self, (mut copy) -> {
            copy.name = _name(name);
        })
    }

    /// A copy with other docs, or with none.
    function with_docs(self, docs: string?) -> AssocType throws never {
        _changed(self, (mut copy) -> {
            copy.docs = docs;
        })
    }

    /// A copy with another bound, or with none.
    function with_bound(self, bound: Type?) -> AssocType throws never {
        _changed(self, (mut copy) -> {
            copy.bound = bound.clone();
        })
    }

    /// A copy with another type, or with none.
    function with_type(self, type: Type?) -> AssocType throws never {
        _changed(self, (mut copy) -> {
            copy.type = type.clone();
        })
    }
}

/// Any declaration: what a macro returns a list of.
///
/// A macro whose first parameter is an `ast.Item` goes on all of them.
type Item = Function | Class | Enum | Interface | Implements | TypeAlias | Let | Test | AssocType;
