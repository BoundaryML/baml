/// Whether a class's state is BAML-managed fields or Rust-owned native state.
enum Kind {
    Baml,
    Rust,
}

/// One field of a class: its name, its declared type, and its schema
/// metadata.
///
/// A descriptor from `reflect.AnyClass.list_fields`, `get_field` or
/// `find_field` is bound to the instance it came from, so `value` can read
/// it; one from `reflect.Class.fields()` describes the type only and is
/// ownerless.
class Field {
    name: string,
    type: root.Type,
    meta: root.Meta,
    /// Present only for handles returned from `reflect.AnyClass.list_fields`,
    /// `get_field` or `find_field`. Type-side descriptors returned by
    /// `reflect.Class.fields()` are intentionally ownerless.
    _owner: unknown?,
    /// (internal) Owning class `reflect.Type` for tag & docstring lookup.
    _owner_ty: root.Type?,
    /// (internal) Field index in `_owner_ty`'s class declaration.
    _index: int,

    /// This field's schema metadata. Same value as the `meta` field.
    function metadata(self) -> root.Meta throws never {
        self.meta
    }

    /// This field's `///` documentation comment, or `null` if none was written.
    //rust:allow_object_writes
    rust function docstring(self) -> string? throws never

    /// True iff this field carries a tag of class `T`. Allocates nothing.
    //rust:allow_object_writes
    rust function has_tag<T extends root.FieldTag>(self) -> bool throws never

    /// (internal) Zero-arg pure builder thunk for tag `T`, or `null`.
    //rust:allow_object_writes
    rust function _tag_builder<T extends root.FieldTag>(self) -> (() -> T throws never)?
        throws never

    /// (internal) All zero-arg pure tag builder thunks, in declaration order.
    //rust:allow_object_writes
    rust function _tag_builders(self) -> (() -> root.FieldTag throws never)[] throws never

    /// Returns a fresh instance of tag `T` attached to this field, or `null`.
    function tag<T extends root.FieldTag>(self) -> T? throws never {
        let build = self._tag_builder<T>();
        if (build == null) {
            return null;
        }
        build()
    }

    /// Returns fresh instances of all tags attached to this field, in declaration order.
    function tags(self) -> root.FieldTag[] throws never {
        let builders = self._tag_builders();
        let out: root.FieldTag[] = [];
        for (let i = 0; i < builders.length(); i += 1) {
            out.push(builders[i]());
        }
        out
    }

    /// Read this field from its bound owner. An ownerless type-side descriptor
    /// returns `null`.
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

/// (internal) A `Builder`'s state: the class it is defining, field by field.
rust class _BuilderState {}

/// (internal) How a `PendingType` is built from its roots.
enum _PendingOp {
    Direct,
    Array,
    Optional,
    Union,
}

/// A mutable runtime-class definition. Calling `build` freezes every builder
/// connected through a pending field type as one atomic recursive group.
class Builder {
    _state: _BuilderState,
    _roots: unknown[],
    _neighbors: Builder[],
    _resolved: root.Type?,

    /// Append one field in definition order.
    ///
    /// A recursive field carries metadata the same way a resolved one does:
    /// `PendingType.meta(...)` produces the `WithMeta<PendingType>` row, and the
    /// metadata survives the atomic group build.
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

    /// (internal) Internal native backing `field`; a field type that is not
    /// pending is a `type` value.
    //rust:allow_object_writes
    rust function _field(
        self,
        name: string,
        ty: root.Type | root.WithMeta<root.Type> | PendingType | root.WithMeta<PendingType>,
    ) -> Builder throws root.errors.CompilationError

    /// Append every field of `some_class`, in declaration order, with all of
    /// its metadata: alias, description, docstring, other and skip.
    ///
    /// Only the fields are copied. The new class gets neither `some_class`'s
    /// own metadata nor its interfaces; it implements what `build` is given.
    //rust:allow_object_writes
    rust function fields_from(self, some_class: root.Class) -> Builder
        throws root.errors.CompilationError

    /// A statically-distinct reference to this builder's eventual class type.
    //rust:allow_object_writes
    rust function type(self) -> PendingType throws never

    /// Validate and freeze this builder's complete connected recursive group.
    function build(self, implementations: root.interface.Implementation[] = []) -> root.Class
        throws root.errors.CompilationError
    {
        self._build(implementations)
    }

    /// (internal) Internal native backing `build`; all arguments have been materialized.
    //rust:allow_object_writes
    rust function _build(self, implementations: root.interface.Implementation[]) -> root.Class
        throws root.errors.CompilationError
}

/// A reference to a not-yet-frozen builder type. It is deliberately not a
/// subtype of the built-in `type`; only Builder.field accepts it directly.
class PendingType {
    _op: _PendingOp,
    _roots: unknown[],
    _resolved: root.Type?,

    /// Construct an array over this pending type.
    //rust:allow_object_writes
    rust function array(self) -> PendingType throws never

    /// Construct the canonical union of this pending type and null.
    //rust:allow_object_writes
    rust function optional(self) -> PendingType throws never

    /// Construct a union containing this pending type and `others`.
    function union(self, others: (root.TypeView | PendingType)[]) -> PendingType throws never {
        let members: (root.Type | PendingType)[] = [];
        // NOTE: an index loop, not `for ... in`; see `reflect.AnyClass.get_field`.
        for (let i = 0; i < others.length(); i += 1) {
            members.push(match (others[i]) {
                let view: root.TypeView => view.as_type(),
                let pending => pending,
            });
        }
        self._union(members)
    }

    /// (internal) Internal native backing `union`; a member that is not
    /// pending is a `type` value.
    //rust:allow_object_writes
    rust function _union(self, others: (root.Type | PendingType)[]) -> PendingType throws never

    /// Return the frozen type, or null while any referenced builder is pending.
    //rust:allow_object_writes
    rust function resolved(self) -> root.Type? throws never

    /// Pair this pending reference with schema metadata, mirroring `reflect.Type.meta`.
    /// Only `Builder.field` accepts the result.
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
