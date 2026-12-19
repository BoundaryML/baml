class Arg {
    name: string,
    type: root.Type,
}

class Meta {
    alias: string?,
    description: string?,
    docstring: string?,
    other: map<string, string>,
    skip: bool,
}

class WithMeta<T> {
    ty: T,
    alias: string?,
    description: string?,
    docstring: string?,
    other: map<string, string>,
}

class Span {
    file: string?,
    start: int,
    end: int,
}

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

class DiagnosticAnnotation {
    span: Span,
    message: string?,
    message_highlights: DiagnosticHighlight[],
    is_primary: bool,
}

class DiagnosticRelatedInfo {
    span: Span,
    message: string,
    message_highlights: DiagnosticHighlight[],
    file_path: string?,
}

class Diagnostic {
    code: string,
    span: Span?,
    message: string,
    severity: "error" | "warning" | "info",
    phase: ("parse" | "hir" | "validation" | "type")?,
    headline: string,
    primary_label: string?,
    message_highlights: DiagnosticHighlight[],
    annotations: DiagnosticAnnotation[],
    related_info: DiagnosticRelatedInfo[],
}

interface TypeView {
    function as_type(self) -> root.Type throws never;

    function to_baml(self) -> string throws root.errors.CompilationError {
        self.as_type().to_baml()
    }

    function array(self) -> root.Array throws never {
        self.as_type().array()
    }

    function optional(self) -> root.Union throws never {
        self.as_type().optional()
    }

    function kind(self) -> root.TypeKind throws never {
        self.as_type().kind()
    }

    function meta(
        self,
        alias: string? = null,
        description: string? = null,
        docstring: string? = null,
        other: map<string, string>? = null,
    ) -> root.WithMeta<root.Type> throws never {
        self.as_type().meta(
            alias = alias,
            description = description,
            docstring = docstring,
            other = other,
        )
    }

    function implements(self, other: root.TypeView) -> bool throws never {
        self.as_type().implements(other)
    }

    function implemented_by(self, other: root.TypeView) -> bool throws never {
        self.as_type().implemented_by(other)
    }
}

function _as_types(types: root.TypeView[]) -> root.Type[] throws never {
    let out: root.Type[] = [];
    for (let i = 0; i < types.length(); i += 1) {
        out.push(types[i].as_type());
    }
    out
}

function _as_field_rows(
    fields: map<string, root.TypeView | root.WithMeta<root.Type>>,
) -> map<string, root.Type | root.WithMeta<root.Type>> throws never {
    let rows: map<string, root.Type | root.WithMeta<root.Type>> = {};
    for (let i = 0; i < fields.length(); i += 1) {
        let pair: (string, root.TypeView | root.WithMeta<root.Type>) = fields._entry_at(i) else {
            continue;
        };
        rows[pair.0] = match (pair.1) {
            let view: root.TypeView => view.as_type(),
            let row => row,
        };
    }
    rows
}

function _copy_string_map(other: map<string, string>?) -> map<string, string> throws never {
    let copied: map<string, string> = {};
    if let src: map<string, string> = other {
        for (let i = 0; i < src.length(); i += 1) {
            let pair: (string, string) = src._entry_at(i) else {
                continue;
            };
            copied[pair.0] = pair.1;
        }
    }
    copied
}

type TypeKind = root.Class
    | root.Enum
    | root.Union
    | root.Literal
    | root.Array
    | root.Map
    | root.Interface
    | root.Primitive
    | root.Function
    | root.Tuple;

interface AnyFunction {
    type Returns = unknown;
    type Throws = unknown;
}

interface AnyClass {
    function get<T>(self, name: string) -> T
        throws root.errors.NotFound | root.errors.TypeMismatch
    {
        if (!self.has_field(name)) {
            throw root.errors.NotFound {
                message: "no field named "
                    + name
                    + " on "
                    + root.Type.of_value(self)._to_string_impl(),
            };
        }
        root.Class.get_field<T>(self, name) catch (e) {
            root.errors.CompilationError { message } => {
                throw root.errors.TypeMismatch { message: message };
            },
        }
    }

    function find<T>(self, name: string) -> T? throws root.errors.TypeMismatch {
        if (!self.has_field(name)) {
            return null;
        }
        self.get<T>(name) catch (e) {
            root.errors.NotFound => null,
        }
    }

    function get_field(self, name: string) -> root.class.Field throws root.errors.NotFound {
        let field: root.class.Field = self.find_field(name) else {
            throw root.errors.NotFound {
                message: "no field named "
                    + name
                    + " on "
                    + root.Type.of_value(self)._to_string_impl(),
            };
        };
        field
    }

    function find_field(self, name: string) -> root.class.Field? throws never {
        let class_type: root.Class = root.Type.of_value(self).as_class() else {
            return null;
        };
        let class_fields = class_type.fields();
        for (let i = 0; i < class_fields.length(); i += 1) {
            let field = class_fields[i];
            if (field.name == name) {
                return root.class.Field {
                    name: field.name,
                    type: field.type,
                    meta: field.meta,
                    _owner: self,
                };
            }
        }
        null
    }

    function has_field(self, name: string) -> bool throws never {
        let class_type: root.Class = root.Type.of_value(self).as_class() else {
            return false;
        };
        let class_fields = class_type.fields();
        for (let i = 0; i < class_fields.length(); i += 1) {
            let field = class_fields[i];
            if (field.name == name) {
                return true;
            }
        }
        false
    }

    function list_fields(self) -> root.class.Field[] throws never {
        let class_type: root.Class = root.Type.of_value(self).as_class() else {
            return [];
        };
        let fields: root.class.Field[] = [];
        let class_fields = class_type.fields();
        for (let i = 0; i < class_fields.length(); i += 1) {
            let field = class_fields[i];
            fields.push(root.class.Field {
                name: field.name,
                type: field.type,
                meta: field.meta,
                _owner: self,
            })
        }
        fields
    }

    function name(self) -> string throws never {
        root.Type.of_value(self)._to_string_impl()
    }

    function type(self) -> root.Type throws never {
        root.Type.of_value(self)
    }

    function attributes(self) -> root.Meta throws never {
        let class_type: root.Class = root.Type.of_value(self).as_class() else {
            return root.Meta {
                alias: null,
                description: null,
                docstring: null,
                other: {},
                skip: false,
            };
        };
        class_type.metadata()
    }
}

implement<T> AnyClass for T {}

class Signature {
    name: string?,
    args: Arg[],
    opts: map<string, Arg>,
    returns: root.Type,
    errors: root.Type,
    docstring: string?,
}

class InvalidArgumentError {
    argument: string,
    expected: root.Type,
    got: root.Type,
}

rust class CompileArtifact {}

interface _TestSource {
    function package_tests(self, package: Package) -> map<string, () -> null throws unknown>
        throws unknown;
}

class Package {
    _inner: unknown,

    builtin function current() -> Package throws never

    //rust:allow_object_writes
    rust function root() -> Package throws never

    function compile(files: map<string, string>, packages: map<string, Package> = {}) -> Package
        throws unknown
    {
        let artifact = Package._compile(files, packages);
        Package._finish(artifact, packages)
    }

    //baml:effects none
    //rust:async
    rust function _compile(
        files: map<string, string>,
        packages: map<string, Package>,
    ) -> CompileArtifact throws root.errors.CompilationError

    //baml:dispatches none
    //rust:allow_object_writes
    //rust:async
    rust function _finish(artifact: CompileArtifact, packages: map<string, Package>) -> Package
        throws unknown

    function get_class(self, name: string) -> root.Class throws root.errors.NotFound {
        let found: root.Class = self.find_class(name) else {
            throw root.errors.NotFound {
                message: "no class named " + name + " in this package",
            };
        };
        found
    }

    //rust:allow_object_writes
    rust function find_class(self, name: string) -> root.Class? throws never

    function get_enum(self, name: string) -> root.Enum throws root.errors.NotFound {
        let found: root.Enum = self.find_enum(name) else {
            throw root.errors.NotFound {
                message: "no enum named " + name + " in this package",
            };
        };
        found
    }

    //rust:allow_object_writes
    rust function find_enum(self, name: string) -> root.Enum? throws never

    function get_interface(self, name: string) -> root.Interface throws root.errors.NotFound {
        let found: root.Interface = self.find_interface(name) else {
            throw root.errors.NotFound {
                message: "no interface named " + name + " in this package",
            };
        };
        found
    }

    //rust:allow_object_writes
    rust function find_interface(self, name: string) -> root.Interface? throws never

    function with_types(self, types: map<string, root.TypeView>) -> Package
        throws root.errors.CompilationError
    {
        let mounted: map<string, root.Type> = {};
        for (let i = 0; i < types.length(); i += 1) {
            let pair: (string, root.TypeView) = types._entry_at(i) else {
                continue;
            };
            mounted[pair.0] = pair.1.as_type();
        }
        self._with_types(mounted)
    }

    //rust:allow_object_writes
    rust function _with_types(self, types: map<string, root.Type>) -> Package
        throws root.errors.CompilationError
    function get_function<F>(self, name: string) -> F
        throws root.errors.NotFound | root.errors.CompilationError
    {
        match (self.find_function<F>(name)) {
            null => {
                throw root.errors.NotFound {
                    message: "no function named " + name + " in this package",
                };
            },
            let fn_val => fn_val,
        }
    }

    //rust:allow_object_writes
    rust function find_function<F>(self, name: string) -> F? throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function classes(self) -> map<string, root.Class> throws never

    //rust:allow_object_writes
    rust function enums(self) -> map<string, root.Enum> throws never

    //rust:allow_object_writes
    rust function interfaces(self) -> map<string, root.Interface> throws never

    //rust:allow_object_writes
    rust function functions(self) -> map<string, root.Function> throws never

    //rust:allow_object_writes
    rust function globals(self) -> map<string, unknown> throws never

    //rust:allow_object_writes
    rust function get_global<T>(self, name: string) -> T
        throws root.errors.NotFound | root.errors.TypeMismatch

    //rust:allow_object_writes
    rust function find_global<T>(self, name: string) -> T? throws root.errors.TypeMismatch

    function tests(self) -> map<string, () -> null throws unknown> throws unknown {
        let globals = self.globals();
        let names = globals.keys();
        while (true) {
            if let name: string = names.next() {
                if (name.ends_with(".$tests")) {
                    if let sources: _TestSource[] = globals[name] {
                        if (sources.length() > 0) {
                            return sources[0].package_tests(self);
                        }
                    }
                }
            } else {
                break;
            }
        }
        {}
    }

    //rust:allow_object_writes
    rust function diagnostics(self) -> Diagnostic[] throws never
}

//baml:dispatches to_string
//rust:allow_object_writes
//rust:async
rust function _render_cause(value: unknown) -> string throws never

//rust:allow_object_writes
rust function signature(f: AnyFunction) -> Signature throws never

//baml:dispatches none
//rust:allow_object_writes
//rust:async
rust function call_any<R, E>(
    f: AnyFunction<Returns = R, Throws = E>,
    args: map<string, unknown>,
) -> R throws E | InvalidArgumentError | root.errors.CompilationError
