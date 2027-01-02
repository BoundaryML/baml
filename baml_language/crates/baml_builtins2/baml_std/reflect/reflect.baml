/// One parameter of a function signature (BEP-062).
class Arg {
    /// The parameter's name. When the callable carries no name for a
    /// positional parameter (a host callable from a language without
    /// parameter-name introspection), this is the placeholder `$argN` for
    /// position N. `$` cannot appear in a user identifier, so a placeholder
    /// can never collide with a declared parameter or named-argument key.
    name: string,
    /// The parameter's type.
    type: root.Type,
}

/// A source range attached to a compiler diagnostic. Compile- and eval-door
/// diagnostics carry their source range; structured construction diagnostics
/// report `span = null`, including constructors invoked from BAML.
class Span {
    file: string?,
    start: int,
    end: int,
}

/// A UTF-8 byte range inside a diagnostic headline or annotation label.
class DiagnosticHighlight {
    start: int,
    end: int,
    kind: "identifier.type"
        | "identifier.function"
        | "identifier.field"
        | "identifier.variable"
        | "identifier.enum_variant"
        | "identifier.attribute"
        | "type_expression"
        | "code",
}

/// A primary or secondary source annotation. `message = null` represents a
/// span-only annotation.
class DiagnosticAnnotation {
    span: Span,
    message: string?,
    message_highlights: DiagnosticHighlight[],
    is_primary: bool,
}

/// Additional source information associated with a diagnostic.
class DiagnosticRelatedInfo {
    span: Span,
    message: string,
    message_highlights: DiagnosticHighlight[],
    file_path: string?,
}

/// The stable structured diagnostic surfaced by reflection constructors and
/// runtime compilation. `message` retains the historical flattened
/// headline-plus-primary-label representation; use `headline` and
/// `primary_label` when those parts must be inspected independently.
class Diagnostic {
    code: string,
    span: Span?,
    message: string,
    /// Severity retained from the compiler diagnostic stream.
    severity: "error" | "warning" | "info",
    /// Compiler stage that emitted a source diagnostic. Runtime-generated
    /// diagnostics which do not belong to a compiler stage report `null`.
    phase: ("parse" | "hir" | "validation" | "type")?,
    headline: string,
    primary_label: string?,
    message_highlights: DiagnosticHighlight[],
    annotations: DiagnosticAnnotation[],
    related_info: DiagnosticRelatedInfo[],
}

/// Any `type` value: `reflect.Type` itself and every reflection kind view.
///
/// Every reflection API that takes a type takes a `TypeView`, so a kind view
/// goes wherever a `reflect.Type` does, and so does a class of your own that
/// implements `TypeView`: the API calls its `as_type()`. The shared type
/// operations below are default methods that run on the wrapped `type` value;
/// `reflect.Type` declares its own. `to_string` comes from `baml.ToString`,
/// which `reflect.Type` and every kind view implement.
interface TypeView {
    /// The `type` value this view wraps, restoring the unnarrowed type.
    /// `reflect.Type` returns itself.
    function as_type(self) -> root.Type throws never;

    /// Render deterministic canonical BAML source for this definition.
    /// Non-equivalent declarations with the same display name are rejected.
    function to_baml(self) -> string throws root.errors.CompilationError {
        self.as_type().to_baml()
    }

    /// Construct an array type whose element is this type.
    function array(self) -> root.Array throws never {
        self.as_type().array()
    }

    /// Construct the canonical union of this type and null.
    function optional(self) -> root.Union throws never {
        self.as_type().optional()
    }

    /// Returns the precise kind view of this type value.
    function kind(self) -> root.TypeKind throws never {
        self.as_type().kind()
    }

    /// True iff this type nominally implements the interface `other`. Any
    /// concrete type can: a class, an enum, a primitive, a list, a map, ...
    /// `other` pins the interface's associated types (an omitted one takes
    /// its default), and only an implementation with exactly those matches:
    /// see `reflect.Type.implements`. `false` when `other` is not an
    /// interface, or when this type is not a concrete type.
    function implements(self, other: root.TypeView) -> bool throws never {
        self.as_type().implements(other)
    }

    /// Reverse of `implements`: `iface.implemented_by(t)` is the same as
    /// `t.implements(iface)`. `false` when this type is not an interface, or
    /// when `other` is not a concrete type.
    function implemented_by(self, other: root.TypeView) -> bool throws never {
        self.as_type().implemented_by(other)
    }

    /// The realized associated type named `name` on this type's implementation
    /// of `iface`, or `null` if this type does not implement `iface` or `iface`
    /// declares no such associated type.
    function associated_type(self, iface: root.TypeView, name: string) -> root.Type? throws never {
        self.as_type().associated_type(iface, name)
    }
}

/// (internal) `types` with each view replaced by the `type` value it views.
///
/// Every API that takes a `TypeView` converts it in BAML before it reaches a
/// native, so a class of the caller's own that implements `TypeView` runs
/// its own `as_type()`, and the native only ever receives `type` values.
function _as_types(types: root.TypeView[]) -> root.Type[] throws never {
    own out: root.Type[] = [];
    // NOTE: an index loop, not `for ... in`; see `AnyClass.get_field`.
    for (own i = 0; i < types.length(); i += 1) {
        out.push(types[i].as_type());
    }
    out
}

function _as_type_map(fields: map<string, root.TypeView>) -> map<string, root.Type> throws never {
    own rows: map<string, root.Type> = {};
    // NOTE: an index loop, not `for ... in`; see `AnyClass.get_field`.
    for (own i = 0; i < fields.length(); i += 1) {
        borrow pair: (string, root.TypeView) = fields._entry_at(i) else {
            continue;
        };
        rows[pair.0] = pair.1.as_type();
    }
    rows
}

/// The closed set of reflection views for a runtime `type` value.
type TypeKind = root.Class
    | root.GenericClass
    | root.Enum
    | root.EnumVariant
    | root.Union
    | root.Literal
    | root.Array
    | root.Map
    | root.Interface
    | root.GenericInterface
    | root.Primitive
    | root.Function
    | root.Tuple
    | root.TypeAlias;

/// The ownership and borrow access level of a binding at a program point,
/// returned by `binding_lifetime`.
enum BindingLevel {
    Owns,
    BorrowMut,
    Borrows,
    Blocked,
    DoesNotExist,
}

/// Compile-time ownership and borrow state of a binding at a program point,
/// produced by the `binding_lifetime` expression.
class BindingLifetime {
    level: BindingLevel,
    depends_on: string[],
    reason: string?,
}

/// Implemented automatically by every function value, with its parameter
/// list erased. `Returns` pins the held function's return type and `Throws`
/// its error type; both default to `unknown`, so a bare `AnyFunction`
/// accepts any function. A compiler builtin: it cannot be implemented by
/// hand, cannot be used as a generic bound, and declares no methods. Narrow
/// it to `reflect.SharedFunction`, `reflect.MutFunction`, or
/// `reflect.OnceFunction` and call `call_dynamic`; read its signature with
/// `reflect.signature`.
interface AnyFunction {
    /// The held function's return type. `unknown` accepts any return.
    type Returns = unknown;
    /// The held function's error type. `unknown` accepts any throws clause.
    type Throws = unknown;
}

/// Implemented automatically by shared function values (callable through a
/// shared look).
interface SharedFunction {
    /// The held function's return type. `unknown` accepts any return.
    type Returns = unknown;
    /// The held function's error type. `unknown` accepts any throws clause.
    type Throws = unknown;

    /// Calls this function dynamically with arguments keyed by parameter name,
    /// consuming `args`.
    function call_dynamic(
        self,
        own args: map<string, unknown>,
        allow_coercion: bool = false,
    ) -> Self.Returns throws Self.Throws | InvalidArgumentError | root.errors.CompilationError;
}

/// Implemented automatically by mutable function values (callable through
/// `borrow mut` or ownership).
interface MutFunction {
    /// The held function's return type. `unknown` accepts any return.
    type Returns = unknown;
    /// The held function's error type. `unknown` accepts any throws clause.
    type Throws = unknown;

    /// Calls this function dynamically with arguments keyed by parameter name,
    /// consuming `args`.
    function call_dynamic(
        mut self,
        own args: map<string, unknown>,
        allow_coercion: bool = false,
    ) -> Self.Returns throws Self.Throws | InvalidArgumentError | root.errors.CompilationError;
}

/// Implemented automatically by one-shot function values (callable only by
/// consuming ownership).
interface OnceFunction {
    /// The held function's return type. `unknown` accepts any return.
    type Returns = unknown;
    /// The held function's error type. `unknown` accepts any throws clause.
    type Throws = unknown;

    /// Calls this function dynamically with arguments keyed by parameter name,
    /// consuming both `self` and `args`.
    function call_dynamic(
        own self,
        own args: map<string, unknown>,
        allow_coercion: bool = false,
    ) -> Self.Returns throws Self.Throws | InvalidArgumentError | root.errors.CompilationError;
}

/// (internal) Re-tags a freshly reflected value as lent from `owner`.
//baml:internal
//baml:trust_me_bro
function _lend_from<T>(own value: T, owner: unknown) -> T lends { owner } throws never {
    `
        bb0: {
            _0 = heap.mark_borrowed(own _1);
            lend _0;
        }
    `
}

/// (internal) Re-tags a reflected `Field` descriptor as lent from `owner`.
//baml:internal
//baml:trust_me_bro
function _lend_field(field: root.class.Field, owner: unknown) -> root.class.Field
    lends { owner }
    throws never
{
    `
        bb0: {
            _0 = heap.mark_borrowed(borrow _1);
            lend _0;
        }
    `
}

/// A read-only reflected view implemented automatically by class values.
///
/// Narrow an opaque value with `let value: reflect.AnyClass = opaque else { ... }`
/// before using this surface. Ordinary class instances implement it, including
/// runtime-minted classes. Of the sealed reflection-kind views, only
/// `reflect.Class` implements it.
interface AnyClass {
    /// Read the field called `name` as `T`. Read a nullable field with a
    /// nullable `T` (`get<int?>`). `find` returns `null` for a missing field
    /// instead of throwing.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if this value's class declares no field
    ///   called `name`.
    /// - `reflect.errors.TypeMismatch` if the field's value is not a `T`.
    function get<T>(self, name: string) -> T lends { self }
        throws root.errors.NotFound | root.errors.TypeMismatch
    {
        if (!self.has_field(name)) {
            // NOTE: `_to_string_impl()`, not `to_string()`; see `name`.
            throw root.errors.NotFound {
                message: "no field named "
                    + name
                    + " on "
                    + root.Type.of_value(self)._to_string_impl(),
            };
        }
        borrow val = root.Class.get_field<T>(self, name) catch (e) {
            root.errors.CompilationError { message } => {
                throw root.errors.TypeMismatch { message: message };
            },
        };
        lend val
    }

    /// Read the field called `name` as `T`, or `null` if this value's class
    /// declares no such field. A present field holding null also reads as
    /// `null`; use `has_field` or `get<T?>` to tell the two apart.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.TypeMismatch` if the field's value is not a `T`.
    function find<T>(self, name: string) -> T? lends { self } throws root.errors.TypeMismatch {
        if (!self.has_field(name)) {
            lend null
        }
        borrow val = self.get<T>(name) catch (e) {
            root.errors.NotFound => {
                lend null
            },
        };
        lend val
    }

    /// A value-bound handle to the field called `name`. `find_field` returns
    /// `null` instead of throwing.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if this value's class declares no field
    ///   called `name`.
    function get_field(self, name: string) -> root.class.Field lends { self }
        throws root.errors.NotFound
    {
        borrow field: root.class.Field = self.find_field(name) else {
            // NOTE: `_to_string_impl()`, not `to_string()`; see `name`.
            throw root.errors.NotFound {
                message: "no field named "
                    + name
                    + " on "
                    + root.Type.of_value(self)._to_string_impl(),
            };
        };
        lend field
    }

    /// A value-bound handle to the field called `name`, or `null` if this
    /// value's class declares no such field.
    function find_field(self, name: string) -> root.class.Field? lends { self } throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            lend null
        };
        // NOTE: an index loop, not `for (let field in ...)`. `reflect` must not
        // depend on `baml`, and code generation looks up the list's `Iterable`
        // implementation (declared in `baml`) only in the packages this one
        // depends on: a `for ... in` over a list type-checks here but fails to
        // compile. Methods on the list itself (`length`, indexing) need no
        // dependency.
        own class_fields = class_type.fields();
        for (own i = 0; i < class_fields.length(); i += 1) {
            if (class_fields[i].name == name) {
                class_fields[i]._set_owner(self);
                lend _lend_field(class_fields[i], self)
            }
        }
        lend null
    }

    /// Whether this value's runtime class declares a field called `name`.
    /// `false` when the runtime type is not a class.
    function has_field(self, name: string) -> bool throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            return false;
        };
        // NOTE: an index loop, not `for ... in`; see `get_field`.
        own class_fields = class_type.fields();
        for (own i = 0; i < class_fields.length(); i += 1) {
            borrow field = class_fields[i];
            if (field.name == name) {
                return true;
            }
        }
        false
    }

    /// Whether the field called `name` currently stores an owned (`BORROWED == 0`) value.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if this value's class declares no field
    ///   called `name`.
    function field_is_owned(self, name: string) -> bool throws root.errors.NotFound {
        if (!self.has_field(name)) {
            throw root.errors.NotFound {
                message: "no field named "
                    + name
                    + " on "
                    + root.Type.of_value(self)._to_string_impl(),
            };
        }
        _field_is_owned_raw(self, name)
    }

    /// Reflected fields bound to this value for `Field.value<T>()`.
    function list_fields(self) -> root.class.Field[] lends { self } throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            own empty: root.class.Field[] = [];
            lend _lend_from(own empty, self)
        };
        // NOTE: an index loop, not `for ... in`; see `get_field`.
        own class_fields = class_type.fields();
        for (own i = 0; i < class_fields.length(); i += 1) {
            class_fields[i]._set_owner(self);
        }
        lend _lend_from(own class_fields, self)
    }

    /// The rendered name of this value's concrete runtime type.
    function name(self) -> string throws never {
        // NOTE: `_to_string_impl()`, not `to_string()`. `reflect.Type`'s
        // `baml.ToString` implementation is declared in `baml`, which `reflect`
        // must not depend on, so here `to_string()` would silently bind to the
        // interface's default body instead and crash the VM.
        root.Type.of_value(self)._to_string_impl()
    }

    /// This value's concrete runtime type.
    function type(self) -> root.Type throws never {
        root.Type.of_value(self)
    }

    /// This class declaration's `///` documentation comment, or `null` if
    /// none was written (or when the runtime type is not a class).
    function docstring(self) -> string? throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            return null;
        };
        class_type.docstring()
    }

    /// True iff this value's class carries a tag of class `T`. Allocates nothing.
    function has_tag<T extends root.ClassTag>(self) -> bool throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            return false;
        };
        class_type.has_tag<T>()
    }

    /// Returns a fresh instance of tag `T` attached to this value's class, or `null`.
    function tag<T extends root.ClassTag>(self) -> T? throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            return null;
        };
        class_type.tag<T>()
    }

    /// Returns fresh instances of all tags attached to this value's class, in declaration order.
    function tags(self) -> root.ClassTag[] throws never {
        own class_type: root.Class = root.Type.of_value(self).as_class() else {
            return [];
        };
        class_type.tags()
    }
}

implement<T> AnyClass for T {}

/// The runtime signature of a function value, reconstructed from the value
/// itself (BEP-062). Positional (required) parameters appear in `args` in
/// declaration order; named/optional parameters appear in `opts`, keyed by
/// name. A bound method reports its receiver-adjusted signature (no `self`).
class Signature {
    /// The name the function was declared with; null for host callables and
    /// compiler-synthesized callables (including lambdas).
    name: string?,
    /// Positional (required) parameters, in order.
    args: Arg[],
    /// Named/optional parameters, keyed by parameter name.
    opts: map<string, Arg>,
    /// The return type.
    returns: root.Type,
    /// The error type; `never` if the function cannot throw.
    errors: root.Type,
    /// The function's doc comment (joined `///` lines); null when absent.
    docstring: string?,
    /// (internal) The declaration this signature was read from, for tag
    /// lookup; null when it has no tags.
    _func: AnyFunction?,

    /// True iff the function carries a tag of class `T`. Allocates nothing.
    //rust:allow_object_writes
    rust function has_tag<T extends FunctionTag>(self) -> bool throws never

    /// (internal) Zero-arg pure builder thunk for tag `T`, or `null`.
    //rust:allow_object_writes
    rust function _tag_builder<T extends FunctionTag>(self) -> (() -> T throws never)? throws never

    /// (internal) All zero-arg pure tag builder thunks, in declaration order.
    //rust:allow_object_writes
    rust function _tag_builders(self) -> (() -> FunctionTag throws never)[] throws never

    /// Returns a fresh instance of tag `T` attached to the function, or `null`.
    function tag<T extends FunctionTag>(self) -> T? throws never {
        own build = self._tag_builder<T>();
        if (build == null) {
            return null;
        }
        build()
    }

    /// Returns fresh instances of all tags attached to the function, in
    /// declaration order. Empty for a lambda or a host callable.
    function tags(self) -> FunctionTag[] throws never {
        own builders = self._tag_builders();
        own out: FunctionTag[] = [];
        for (own i = 0; i < builders.length(); i += 1) {
            out.push(builders[i]());
        }
        out
    }
}

/// Thrown by `call_dynamic` when the supplied arguments or returned value
/// do not fit its runtime signature. `argument` names the offending key
/// (`$argN` placeholders included); a return mismatch names the
/// `call_dynamic return value` boundary. An ill-typed value reports the
/// expected and actual types; a missing required parameter reports the
/// parameter's type and `never`; a key naming no parameter reports the
/// callee's whole function type and the value's type.
class InvalidArgumentError {
    argument: string,
    expected: root.Type,
    got: root.Type,
}

/// One-shot compiler output consumed by Package._finish: a package, or the next
/// program of macros to run (`Package._macro_step`).
rust class CompileArtifact {}

/// (internal) A value through which a package's tests are reached. The
/// testing package depends on this one, not the other way round, so
/// `Package.tests` asks the first entry of the package's test list.
interface _TestSource {
    function package_tests(self, package: Package) -> map<string, () -> null throws unknown>
        throws unknown;
}

/// An isolated runtime-compiled package.
class Package {
    _inner: unknown,

    /// The package lexically enclosing this call site.
    //baml:trust_me_bro
    inline function current() -> Package throws never {
        `
            bb0: {
                _0 = site_package();
                return;
            }
        `
    }

    /// The program's root package: the one the host loaded, whichever
    /// package the call is written in.
    //rust:allow_object_writes
    rust function root() -> Package throws never

    /// Compiles `files` into an isolated package, resolving its dependencies
    /// against `packages`.
    ///
    /// The macros that the source uses run in this program first: those it
    /// declares, and those of `packages`.
    ///
    /// # Parameters
    ///
    /// - `files`: source text keyed by path, as the package's `baml_src`.
    /// - `packages`: packages the source may depend on, keyed by the alias it
    ///   imports them under.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.CompilationError` if the source does not compile.
    /// - anything the package's top-level initialization throws, which is why
    ///   the clause is `unknown`.
    function compile(files: map<string, string>, packages: map<string, Package> = {}) -> Package
        throws unknown
    {
        own answers: map<string, string> = {};
        while (true) {
            // The compiler keeps nothing between two calls. It gets as far as the
            // next run of macros that `answers` does not have.
            own artifact = Package._compile(files, packages, answers);
            own step: string[] = Package._macro_step(artifact) else {
                return Package._finish(artifact, packages);
            };
            own answer = {
                own main = Package._finish(artifact, packages)
                    .get_function<(string) -> string throws unknown>("root._baml_macro_main");
                main(step[1])
            } catch_all_panics (e) {
                _ => ast._all_failed(e),
            };
            answers.set(step[0] + step[1], answer);
        }
    }

    /// (internal) The compiler's output for `files`, whose macros returned `answers`
    /// so far, each by the name of its program and the argument in a row.
    //rust:async
    rust function _compile(
        files: map<string, string>,
        packages: map<string, Package>,
        answers: map<string, string>,
    ) -> CompileArtifact throws root.errors.CompilationError

    /// (internal) The name of a program of macros to run before the rest can be
    /// compiled, and the argument for it, or `null` when `artifact` is the package.
    /// `artifact` is the program then.
    //rust:allow_object_writes
    rust function _macro_step(artifact: CompileArtifact) -> string[]? throws never

    //rust:allow_object_writes
    //rust:async
    rust function _finish(artifact: CompileArtifact, packages: map<string, Package>) -> Package
        throws unknown

    /// The exported class called `name`. A name the package exports as some
    /// other kind of declaration is a miss. `find_class` returns `null`
    /// instead of throwing.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if the package exports no class called
    ///   `name`.
    function get_class(self, name: string) -> root.Class | root.GenericClass
        throws root.errors.NotFound
    {
        own found: root.Class | root.GenericClass = self.find_class(name) else {
            throw root.errors.NotFound {
                message: "no class named " + name + " in this package",
            };
        };
        found
    }

    /// The exported class called `name`, or `null` if the package exports
    /// none.
    //rust:allow_object_writes
    rust function find_class(self, name: string) -> (root.Class | root.GenericClass)? throws never

    /// The exported enum called `name`. A name the package exports as some
    /// other kind of declaration is a miss. `find_enum` returns `null` instead
    /// of throwing.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if the package exports no enum called
    ///   `name`.
    function get_enum(self, name: string) -> root.Enum throws root.errors.NotFound {
        own found: root.Enum = self.find_enum(name) else {
            throw root.errors.NotFound {
                message: "no enum named " + name + " in this package",
            };
        };
        found
    }

    /// The exported enum called `name`, or `null` if the package exports none.
    //rust:allow_object_writes
    rust function find_enum(self, name: string) -> root.Enum? throws never

    /// The exported interface called `name`. A name the package exports as
    /// some other kind of declaration is a miss. `find_interface` returns
    /// `null` instead of throwing.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if the package exports no interface called
    ///   `name`.
    function get_interface(self, name: string) -> root.Interface | root.GenericInterface
        throws root.errors.NotFound
    {
        own found: root.Interface | root.GenericInterface = self.find_interface(name) else {
            throw root.errors.NotFound {
                message: "no interface named " + name + " in this package",
            };
        };
        found
    }

    /// The exported interface called `name`, or `null` if the package exports
    /// none.
    //rust:allow_object_writes
    rust function find_interface(self, name: string) -> (root.Interface | root.GenericInterface)?
        throws never

    /// A package that exports everything this one does, plus `types` under
    /// the given names, for a later `Package.compile` to mount: a bare class,
    /// enum, interface, or alias declaration is re-exported under its name
    /// (the same declaration, so a consumer that mounts both packages sees
    /// one type), any other type is declared as an alias, and every
    /// declaration a mounted type reaches is exported under its own name. A
    /// name this package already exports is refused.
    function with_types(self, types: map<string, root.TypeView>) -> Package
        throws root.errors.CompilationError
    {
        own mounted: map<string, root.Type> = {};
        // NOTE: an index loop, not `for ... in`; see `AnyClass.get_field`.
        for (own i = 0; i < types.length(); i += 1) {
            borrow pair: (string, root.TypeView) = types._entry_at(i) else {
                continue;
            };
            mounted[pair.0] = pair.1.as_type();
        }
        self._with_types(mounted)
    }

    //rust:allow_object_writes
    rust function _with_types(self, types: map<string, root.Type>) -> Package
        throws root.errors.CompilationError
    /// Extract an exported function through an ordinary function-type contract.
    /// `find_function` returns `null` for a missing name instead of throwing.
    ///
    /// A lookup by name has nowhere to put type arguments, so an unspecialized
    /// generic function is refused here.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if the package exports no function called
    ///   `name`.
    /// - `reflect.errors.CompilationError` if the function exists but is not
    ///   an `F`, or is an unspecialized generic.
    function get_function<F>(self, name: string) -> F
        throws root.errors.NotFound | root.errors.CompilationError
    {
        match (own self.find_function<F>(name)) {
            null => {
                throw root.errors.NotFound {
                    message: "no function named " + name + " in this package",
                };
            },
            own fn_val => fn_val,
        }
    }

    /// Extract an exported function through an ordinary function-type
    /// contract, or `null` if the package exports no function called `name`.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.CompilationError` if the function exists but is not
    ///   an `F`, or is an unspecialized generic.
    //rust:allow_object_writes
    rust function find_function<F>(self, name: string) -> F? throws root.errors.CompilationError

    /// Exported class types, keyed by package-local name.
    //rust:allow_object_writes
    rust function classes(self) -> map<string, root.Class | root.GenericClass> throws never

    /// Exported enum types, keyed by package-local name.
    //rust:allow_object_writes
    rust function enums(self) -> map<string, root.Enum> throws never

    /// Exported interface types, keyed by package-local name.
    //rust:allow_object_writes
    rust function interfaces(self) -> map<string, root.Interface | root.GenericInterface>
        throws never

    /// Exported free-function signatures, keyed by package-local name.
    //rust:allow_object_writes
    rust function functions(self) -> map<string, root.Function> throws never

    /// Global variables, keyed by package-local
    /// name, with their current values. Each value is the global itself,
    /// shared with every reader: changing its contents is visible everywhere.
    //rust:allow_object_writes
    rust function globals(self) -> map<string, unknown> lends { } throws never

    /// The value of the global variable called
    /// `name`, as `T`. `find_global` returns `null` for a missing name instead
    /// of throwing.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.NotFound` if the package has no global called `name`.
    /// - `reflect.errors.TypeMismatch` if the global's value is not a `T`.
    //rust:allow_object_writes
    rust function get_global<T>(self, name: string) -> T lends { }
        throws root.errors.NotFound | root.errors.TypeMismatch

    /// The value of the global called `name` as `T`, or `null` if the package
    /// has none. With a nullable `T`, a global holding `null` also reads as
    /// `null`; use `get_global` to tell the two apart.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.TypeMismatch` if the global's value is not a `T`.
    //rust:allow_object_writes
    rust function find_global<T>(self, name: string) -> T? lends { }
        throws root.errors.TypeMismatch

    /// Bundled tests as directly invocable zero-argument callables.
    function tests(self) -> map<string, () -> null throws unknown> throws unknown {
        // The package's test list is the one global named `$tests`, in
        // whichever namespace its first test file is. Use an index loop via
        // `_entry_at`: `reflect` cannot depend on `baml`, which declares
        // `MapKeyCloneOps` and the `Iterable` implementations.
        borrow globals = self.globals();
        for (own i = 0; i < globals.length(); i += 1) {
            borrow pair: (string, unknown) = globals._entry_at(i) else {
                continue;
            };
            if (pair.0.ends_with(".$tests")) {
                if borrow sources: _TestSource[] = globals[pair.0] {
                    if (sources.length() > 0) {
                        return sources[0].package_tests(self);
                    }
                }
            }
        }
        {}
    }

    /// Diagnostics produced while compiling this package.
    //rust:allow_object_writes
    rust function diagnostics(self) -> Diagnostic[] throws never

    /// (internal) Allocates a fresh owned handle to the same compiled package.
    //baml:internal
    //rust:allow_object_writes
    rust function _clone(self) -> Package throws never
}

/// (internal) Structural error rendering that keeps `reflect` a root
/// package. This is the dependency-free counterpart of `string.from`: its VM
/// implementation shares the same renderer without importing `baml`.
//rust:allow_object_writes
//rust:async
rust function _render_cause(value: unknown) -> string throws never

/// Returns the runtime signature of `f`.
///
/// Usage:
///   let sig = reflect.signature(f)
///   sig.returns.to_string()
//rust:allow_object_writes
rust function signature(f: AnyFunction) -> Signature throws never

/// (internal) Reads the raw `ValueHeaderFlags::BORROWED == 0` bit of a class field
/// slot without stripping or adding `BORROWED`.
//baml:internal
//baml:trust_me_bro
function _field_is_owned_raw(obj: unknown, name: string) -> bool throws never {
    `
        bb0: {
            _0 = heap.field_is_owned(borrow _1, borrow _2);
            return;
        }
    `
}

/// Returns `true` if `x` is currently held with `ValueHeaderFlags::BORROWED == 0`
/// (owned value, fresh `exclusive` wrapper, or primitive) and `false` if `x` is a
/// borrowed reference.
//baml:trust_me_bro
function is_owned<T>(x: T) -> bool throws never {
    `
        bb0: {
            _0 = heap.is_owned(borrow _1);
            return;
        }
    `
}
