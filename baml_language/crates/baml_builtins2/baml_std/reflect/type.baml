class Type {
    //baml:trust_me_bro
    function of<T>() -> root.Type throws never {
        `
            bb0: {
                _0 = load_type(T);
                return;
            }
        `
    }

    //rust:allow_object_writes
    rust function of_value(value: unknown) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self
        }
    }

    //rust:allow_object_writes
    rust function array(self) -> root.Array throws never

    //rust:allow_object_writes
    rust function optional(self) -> root.Union throws never

    //rust:allow_object_writes
    rust function to_baml(self) -> string throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function kind(self) -> root.TypeKind throws never

    function as_class(self) -> root.Class? throws never {
        match (self.kind()) {
            let view: root.Class => view,
            _ => null,
        }
    }
    function as_enum(self) -> root.Enum? throws never {
        match (self.kind()) {
            let view: root.Enum => view,
            _ => null,
        }
    }
    function as_union(self) -> root.Union? throws never {
        match (self.kind()) {
            let view: root.Union => view,
            _ => null,
        }
    }
    function as_literal(self) -> root.Literal? throws never {
        match (self.kind()) {
            let view: root.Literal => view,
            _ => null,
        }
    }
    function as_array(self) -> root.Array? throws never {
        match (self.kind()) {
            let view: root.Array => view,
            _ => null,
        }
    }
    function as_map(self) -> root.Map? throws never {
        match (self.kind()) {
            let view: root.Map => view,
            _ => null,
        }
    }
    function as_interface(self) -> root.Interface? throws never {
        match (self.kind()) {
            let view: root.Interface => view,
            _ => null,
        }
    }
    function as_primitive(self) -> root.Primitive? throws never {
        match (self.kind()) {
            let view: root.Primitive => view,
            _ => null,
        }
    }
    function as_function(self) -> root.Function? throws never {
        match (self.kind()) {
            let view: root.Function => view,
            _ => null,
        }
    }
    function as_tuple(self) -> root.Tuple? throws never {
        match (self.kind()) {
            let view: root.Tuple => view,
            _ => null,
        }
    }

    //rust:allow_object_writes
    rust function _validate_renderable(self) -> void throws root.errors.CompilationError

    function meta(
        self,
        alias: string? = null,
        description: string? = null,
        docstring: string? = null,
        other: map<string, string>? = null,
    ) -> root.WithMeta<root.Type> throws never {
        let wrapped: root.WithMeta<root.Type> = root.WithMeta {
            ty: self,
            alias: alias,
            description: description,
            docstring: docstring,
            other: root._copy_string_map(other),
        };
        wrapped
    }

    //rust:allow_object_writes
    rust function _to_string_impl(self) -> string throws never

    function implements(self, other: root.TypeView) -> bool throws never {
        self._implements(other.as_type())
    }

    function implemented_by(self, other: root.TypeView) -> bool throws never {
        other.as_type()._implements(self)
    }

    //rust:allow_object_writes
    rust function _implements(self, other: root.Type) -> bool throws never
}
