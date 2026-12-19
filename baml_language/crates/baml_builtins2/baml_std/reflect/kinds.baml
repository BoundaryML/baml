class Class {
    _ty: root.Type,

    function new(
        name: string,
        fields: map<string, root.TypeView | root.WithMeta<root.Type>>,
        implementations: root.interface.Implementation[] = [],
    ) -> root.Class throws root.errors.CompilationError {
        Class._new(name, root._as_field_rows(fields), implementations)
    }

    //rust:allow_object_writes
    rust function _new(
        name: string,
        fields: map<string, root.Type | root.WithMeta<root.Type>>,
        implementations: root.interface.Implementation[],
    ) -> root.Class throws root.errors.CompilationError

    function extends<I>(
        name: string,
        fields: map<string, root.TypeView | root.WithMeta<root.Type>>,
    ) -> root.Class throws root.errors.CompilationError {
        Class._extends<I>(name, root._as_field_rows(fields))
    }

    //rust:allow_object_writes
    rust function _extends<I>(
        name: string,
        fields: map<string, root.Type | root.WithMeta<root.Type>>,
    ) -> root.Class throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function builder(name: string) -> root.class.Builder throws never

    //rust:allow_object_writes
    rust function get_field<T>(value: unknown, name: string) -> T
        throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function instantiate<T>(fields: map<string, unknown>) -> T
        throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function fields(self) -> root.class.Field[] throws never
    //rust:allow_object_writes
    rust function metadata(self) -> root.Meta throws never
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

class Enum {
    _ty: root.Type,

    function value(
        name: string,
        alias: string? = null,
        description: string? = null,
        docstring: string? = null,
        other: map<string, string>? = null,
    ) -> root.enum.Value throws never {
        root.enum.Value {
            name: name,
            meta: root.Meta {
                alias: alias,
                description: description,
                docstring: docstring,
                other: root._copy_string_map(other),
                skip: false,
            },
        }
    }

    //rust:allow_object_writes
    rust function new(name: string, values: (string | root.enum.Value)[]) -> root.Enum
        throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function get_value(value: unknown) -> string throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function value_of<T>(name: string) -> T throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function values(self) -> root.enum.Value[] throws never
    //rust:allow_object_writes
    rust function metadata(self) -> root.Meta throws never
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

class Union {
    _ty: root.Type,

    function new(types: root.TypeView[]) -> root.Union throws root.errors.CompilationError {
        Union._new(root._as_types(types))
    }

    //rust:allow_object_writes
    rust function _new(types: root.Type[]) -> root.Union throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function member_types(self) -> root.Type[] throws never
}

class Literal {
    _ty: root.Type,

    //rust:allow_object_writes
    rust function new(value: string | int | bigint | bool) -> root.Literal throws never

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }

    //rust:allow_object_writes
    rust function value(self) -> unknown throws never
}

class Array {
    _ty: root.Type,

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function element_type(self) -> root.Type throws never
}

class Map {
    _ty: root.Type,

    function new(key: root.TypeView, value: root.TypeView) -> root.Map throws never {
        Map._new(key.as_type(), value.as_type())
    }

    //rust:allow_object_writes
    rust function _new(key: root.Type, value: root.Type) -> root.Map throws never

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function key_type(self) -> root.Type throws never
    //rust:allow_object_writes
    rust function value_type(self) -> root.Type throws never
}

class Interface {
    _ty: root.Type,

    //rust:allow_object_writes
    rust function implementation<I>() -> root.interface.Implementation
        throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
}

class Primitive {
    _ty: root.Type,

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
}

class Function {
    _ty: root.Type,

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function params(self) -> root.function.Parameter[] throws never
    //rust:allow_object_writes
    rust function return_type(self) -> root.Type throws never
    //rust:allow_object_writes
    rust function throws_type(self) -> root.Type throws never
}

class Tuple {
    _ty: root.Type,

    function new(element_types: root.TypeView[]) -> root.Tuple throws never {
        Tuple._new(root._as_types(element_types))
    }

    //rust:allow_object_writes
    rust function _new(element_types: root.Type[]) -> root.Tuple throws never

    //rust:allow_object_writes
    rust function instantiate<T>(values: unknown[]) -> T throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function get_element(value: unknown, index: int) -> unknown
        throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    //rust:allow_object_writes
    rust function element_types(self) -> root.Type[] throws never
}
