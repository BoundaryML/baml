class Field {
    name: string,
    type: root.Type,
    meta: root.Meta,
    _owner: unknown?,

    function metadata(self) -> root.Meta throws never {
        self.meta
    }

    function value<T>(self) -> T? throws root.errors.TypeMismatch {
        let owner: root.AnyClass = self._owner else {
            return null;
        };
        root.Class.get_field<T>(owner, self.name) catch (e) {
            root.errors.CompilationError { message } => {
                throw root.errors.TypeMismatch { message: message };
            },
        }
    }
}

rust class _BuilderState {}

enum _PendingOp {
    Direct,
    Array,
    Optional,
    Union,
}

class Builder {
    _state: _BuilderState,
    _roots: unknown[],
    _neighbors: Builder[],
    _resolved: root.Type?,

    function field(
        self,
        name: string,
        ty: root.TypeView | root.WithMeta<root.Type> | PendingType | root.WithMeta<PendingType>,
    ) -> Builder throws root.errors.CompilationError {
        let row = match (ty) {
            let view: root.TypeView => view.as_type(),
            let other => other,
        };
        self._field(name, row)
    }

    //rust:allow_object_writes
    rust function _field(
        self,
        name: string,
        ty: root.Type | root.WithMeta<root.Type> | PendingType | root.WithMeta<PendingType>,
    ) -> Builder throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function fields_from(self, some_class: root.Class) -> Builder
        throws root.errors.CompilationError

    //rust:allow_object_writes
    rust function type(self) -> PendingType throws never

    function build(self, implementations: root.interface.Implementation[] = []) -> root.Class
        throws root.errors.CompilationError
    {
        self._build(implementations)
    }

    //rust:allow_object_writes
    rust function _build(self, implementations: root.interface.Implementation[]) -> root.Class
        throws root.errors.CompilationError
}

class PendingType {
    _op: _PendingOp,
    _roots: unknown[],
    _resolved: root.Type?,

    //rust:allow_object_writes
    rust function array(self) -> PendingType throws never

    //rust:allow_object_writes
    rust function optional(self) -> PendingType throws never

    function union(self, others: (root.TypeView | PendingType)[]) -> PendingType throws never {
        let members: (root.Type | PendingType)[] = [];
        for (let i = 0; i < others.length(); i += 1) {
            members.push(match (others[i]) {
                let view: root.TypeView => view.as_type(),
                let pending => pending,
            });
        }
        self._union(members)
    }

    //rust:allow_object_writes
    rust function _union(self, others: (root.Type | PendingType)[]) -> PendingType throws never

    //rust:allow_object_writes
    rust function resolved(self) -> root.Type? throws never

    function meta(
        self,
        alias: string? = null,
        description: string? = null,
        docstring: string? = null,
        other: map<string, string>? = null,
    ) -> root.WithMeta<PendingType> throws never {
        let wrapped: root.WithMeta<PendingType> = root.WithMeta {
            ty: self,
            alias: alias,
            description: description,
            docstring: docstring,
            other: root._copy_string_map(other),
        };
        wrapped
    }
}
