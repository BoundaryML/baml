/// A runtime value describing a BAML type.
///
/// `reflect.Type.of<T>()` describes a type argument and
/// `reflect.Type.of_value(value)` describes a value's concrete runtime type.
/// A type value's identity is its declarations': two values naming the same
/// declarations compare equal, and a runtime-created declaration is equal only
/// to itself. Reflection methods are exposed directly.
class Type {
    /// Return the runtime type value for the type argument `T`.
    ///
    /// Lowers directly to `Rvalue::LoadType` for both direct calls and
    /// first-class function values.
    //baml:trust_me_bro
    function of<T>() -> root.Type throws never {
        `
            bb0: {
                _0 = load_type(T);
                return;
            }
        `
    }

    /// Return the concrete runtime type of `value`, never a literal type.
    ///
    /// Values with no reconstructable BAML type produce the `unknown` type.
    //rust:allow_object_writes
    rust function of_value(value: unknown) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self
        }
    }

    /// Construct an array type whose element is this type.
    //rust:allow_object_writes
    rust function array(self) -> root.Array throws never

    /// Construct the canonical union of this type and null.
    //rust:allow_object_writes
    rust function optional(self) -> root.Union throws never

    /// Render deterministic canonical BAML source for this definition.
    /// Non-equivalent declarations with the same display name are rejected.
    //rust:allow_object_writes
    rust function to_baml(self) -> string throws root.errors.CompilationError

    /// Returns the precise kind view of this type value: a freshly
    /// allocated view instance wrapping the receiver in its `_ty` field.
    //rust:allow_object_writes
    rust function kind(self) -> root.TypeKind throws never

    /// The class view of this type, or `null` when it does not describe
    /// a concrete class.
    function as_class(self) -> root.Class? throws never {
        match (self.kind()) {
            let view: root.Class => view,
            _ => null,
        }
    }
    /// The generic-class view of this type, or `null` when it does not
    /// describe an uninstantiated generic class declaration.
    function as_generic_class(self) -> root.GenericClass? throws never {
        match (self.kind()) {
            let view: root.GenericClass => view,
            _ => null,
        }
    }
    /// The enum view of this type, or `null` when it does not describe
    /// an enum.
    function as_enum(self) -> root.Enum? throws never {
        match (self.kind()) {
            let view: root.Enum => view,
            _ => null,
        }
    }
    /// The enum-variant view of this type, or `null` when it does not
    /// describe a single enum variant type (such as `Color.Red`).
    function as_enum_variant(self) -> root.EnumVariant? throws never {
        match (self.kind()) {
            let view: root.EnumVariant => view,
            _ => null,
        }
    }
    /// The union view of this type, or `null` when it does not describe
    /// a union.
    function as_union(self) -> root.Union? throws never {
        match (self.kind()) {
            let view: root.Union => view,
            _ => null,
        }
    }
    /// The literal view of this type, or `null` when it does not describe
    /// a literal.
    function as_literal(self) -> root.Literal? throws never {
        match (self.kind()) {
            let view: root.Literal => view,
            _ => null,
        }
    }
    /// The array view of this type, or `null` when it does not describe
    /// an array.
    function as_array(self) -> root.Array? throws never {
        match (self.kind()) {
            let view: root.Array => view,
            _ => null,
        }
    }
    /// The map view of this type, or `null` when it does not describe
    /// a map.
    function as_map(self) -> root.Map? throws never {
        match (self.kind()) {
            let view: root.Map => view,
            _ => null,
        }
    }
    /// The interface view of this type, or `null` when it does not describe
    /// a concrete interface.
    function as_interface(self) -> root.Interface? throws never {
        match (self.kind()) {
            let view: root.Interface => view,
            _ => null,
        }
    }
    /// The generic-interface view of this type, or `null` when it does not
    /// describe an uninstantiated or unpinned generic interface declaration.
    function as_generic_interface(self) -> root.GenericInterface? throws never {
        match (self.kind()) {
            let view: root.GenericInterface => view,
            _ => null,
        }
    }
    /// The primitive view of this type, or `null` when it does not describe
    /// a primitive.
    function as_primitive(self) -> root.Primitive? throws never {
        match (self.kind()) {
            let view: root.Primitive => view,
            _ => null,
        }
    }
    /// The function view of this type, or `null` when it does not describe
    /// a function.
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
    /// The type-alias view of this type, or `null` when it does not describe
    /// a type alias.
    function as_type_alias(self) -> root.TypeAlias? throws never {
        match (self.kind()) {
            let view: root.TypeAlias => view,
            _ => null,
        }
    }

    /// (internal) Internal shared-render-boundary guard for BEP-066 R-1 and R-3.
    //rust:allow_object_writes
    rust function _validate_renderable(self) -> void throws root.errors.CompilationError

    /// (internal) The rendering behind `baml.ToString` for every type value.
    /// `reflect.Type` and each kind view implement `baml.ToString` by
    /// out-of-body `implement` blocks beside the interface
    /// (baml/conversions.baml): `baml` depends on `reflect`, never the reverse.
    /// Code inside `reflect` cannot see those implementations, so it calls this
    /// method directly.
    //rust:allow_object_writes
    rust function _to_string_impl(self) -> string throws never

    /// True iff the receiver type nominally implements the interface `other`
    /// (BEP-044): an `implements other { ... }` block in the receiver's body,
    /// or an `implement other for ...` block anywhere in the program, applies
    /// to it with its bounds satisfied. The receiver can be any concrete type:
    /// a class, an enum, a primitive, a list, a map, ...
    ///
    /// `other` is an interface type, so it names every associated type the
    /// interface declares without a default, and an omitted one takes its
    /// default: `baml.iter.Iterator<Item = int>` is
    /// `baml.iter.Iterator<Item = int, Error = never>`. Only an
    /// implementation with exactly those associated types matches, so an int
    /// iterator that throws does not implement `Iterator<Item = int>`, and
    /// there is no way to ask "is this any iterator".
    ///
    /// Returns `false` when `other` is not an interface, or when the receiver
    /// is not a concrete type (an interface does not implement itself).
    function implements(self, other: root.TypeView) -> bool throws never {
        self._implements(other.as_type())
    }

    /// Reverse of [`implements`]: `iface.implemented_by(t)` is the same as
    /// `t.implements(iface)`, with the same associated-type rule. Useful when
    /// the call site naturally reads "does this interface include that type?".
    function implemented_by(self, other: root.TypeView) -> bool throws never {
        other.as_type()._implements(self)
    }

    /// (internal) Internal native backing `implements` and `implemented_by`;
    /// both sides are `type` values.
    //rust:allow_object_writes
    rust function _implements(self, other: root.Type) -> bool throws never

    /// The realized associated type named `name` on this type's implementation
    /// of interface `iface`, or `null` if this type does not implement `iface`,
    /// `iface` is not an interface, or `iface` declares no associated type
    /// named `name`.
    ///
    /// Unlike `implements`, any associated-type pins on `iface` are ignored:
    /// both unpinned interface views (such as `pkg.find_interface(...)`) and
    /// pinned interface types (such as `reflect.Type.of<I<Assoc = unknown>>()`)
    /// resolve this type's concrete binding for `name`.
    function associated_type(self, iface: root.TypeView, name: string) -> root.Type? throws never {
        self._associated_type(iface.as_type(), name)
    }

    /// (internal) Internal native backing `associated_type`; both types are
    /// `type` values.
    //rust:allow_object_writes
    rust function _associated_type(self, iface: root.Type, name: string) -> root.Type? throws never
}
