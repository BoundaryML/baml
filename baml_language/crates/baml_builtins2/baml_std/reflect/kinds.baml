/// A class-kind view of a `type` value. Users never construct this class.
class Class {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// Construct a closed runtime class. Map iteration order is definition order.
    function new(
        name: string,
        fields: map<string, root.TypeView>,
        implementations: root.interface.Implementation[] = [],
    ) -> root.Class throws root.errors.CompilationError {
        // Native functions receive the omitted-argument sentinel instead of
        // evaluating BAML default expressions. Keep the public API as the BEP
        // specifies and resolve the default in this BAML wrapper before crossing
        // the native boundary.
        Class._new(name, root._as_type_map(fields), implementations)
    }

    /// (internal) Internal native backing `new`; all arguments have been
    /// materialized and every field type is a `type` value.
    //rust:allow_object_writes
    rust function _new(
        name: string,
        fields: map<string, root.Type>,
        implementations: root.interface.Implementation[],
    ) -> root.Class throws root.errors.CompilationError

    /// Construct a closed runtime class that implements the interface `I`.
    ///
    /// The class declares every field of `I` and of the interfaces `I`
    /// requires, transitively, followed by `fields`. A required interface's
    /// fields come before the fields of the interface that requires it, and
    /// required interfaces are visited in the order their `requires` clause
    /// lists them, so for `interface FooBar requires HasA, HasB { c: int }`
    /// the class declares `a`, `b`, `c`, then `fields`. An interface reached
    /// through two paths contributes its fields once, at their first position.
    /// Each interface field keeps its doc comment.
    ///
    /// The class implements `I` and every interface in its `requires` closure,
    /// each interface field satisfied by the class field of the same name.
    /// Interface default methods apply to the class as usual.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.CompilationError` if `I` is not an interface, if an
    ///   interface in the closure has a method without a default body, if
    ///   `fields` names a field an interface already declares, or if two
    ///   interfaces declare the same field with different types.
    function extends<I>(name: string, fields: map<string, root.TypeView>) -> root.Class
        throws root.errors.CompilationError
    {
        Class._extends<I>(name, root._as_type_map(fields))
    }

    /// (internal) Internal native backing `extends`; every field type is a
    /// `type` value.
    //rust:allow_object_writes
    rust function _extends<I>(name: string, fields: map<string, root.Type>) -> root.Class
        throws root.errors.CompilationError

    /// Start an incrementally-defined runtime class. Builders are required when
    /// one or more fields recursively refer to the class being defined.
    //rust:allow_object_writes
    rust function builder(name: string) -> root.class.Builder throws never

    /// Assert-read a named field from a runtime-shaped class instance.
    //rust:allow_object_writes
    rust function get_field<T>(value: unknown, name: string) -> T
        throws root.errors.CompilationError

    /// Builds an instance of the class `T` from its field values.
    ///
    /// `T` is a class, or a generic class with its type arguments, such as
    /// `Box<int>`. It may be a class built at runtime and named with
    /// `let type`. Keys are the declared field names: `@alias` and `@skip`
    /// do not apply. Each value is stored as given, not copied or converted:
    /// an enum value stays an enum value, and a string with the same text
    /// stays a string. A field left out of `fields` holds `null` when its
    /// type accepts `null`.
    ///
    /// A list or map value must already have its field's type. A literal
    /// written inside `fields` is typed by its own elements: `[1, 2]` is
    /// `int[]`, and `[]` fits no typed list. Build such a value with the
    /// field's type first, as in `let tags: string[] = [];`.
    ///
    /// # Parameters
    ///
    /// - `fields`: each field's value, keyed by the field's declared name.
    ///
    /// # Returns
    ///
    /// A new instance of `T`.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.InvalidArgument` if `T` is not a class, if a value
    ///   is not of its field's type, if a field whose type does not accept
    ///   `null` is left out, or if a key names no field of `T`. The message
    ///   names the field and the type it expects. For a list or map built
    ///   with other element types, it also names the type to build. It is
    ///   also thrown for a class that a class literal cannot build either: a
    ///   reflection kind such as `reflect.Class`, or a class holding native
    ///   state such as `baml.fs.File`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// let ticket = reflect.Class.instantiate<Ticket>({ "team": Team.Technical, "urgent": true });
    ///
    /// let tags: string[] = [];  // typed first: `[]` written inside `fields` would be `unknown[]`
    /// let post = reflect.Class.instantiate<Post>({ "tags": tags });
    ///
    /// let type T = ty;  // `ty` is a class held as a `reflect.Type`
    /// let value = reflect.Class.instantiate<T>(fields);
    /// ```
    //rust:allow_object_writes
    rust function instantiate<T>(fields: map<string, unknown>) -> T
        throws root.errors.InvalidArgument

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The class's fields, in declaration order. Ownerless: these describe
    /// the type, so `Field.value` on them returns `null`.
    //rust:allow_object_writes
    rust function fields(self) -> root.class.Field[] throws never
    /// This class's `///` documentation comment, or `null` if none was written.
    //rust:allow_object_writes
    rust function docstring(self) -> string? throws never
    /// True iff this class carries a tag of class `T`. Allocates nothing.
    //rust:allow_object_writes
    rust function has_tag<T extends root.ClassTag>(self) -> bool throws never
    /// (internal) Zero-arg pure builder thunk for tag `T`, or `null`.
    //rust:allow_object_writes
    rust function _tag_builder<T extends root.ClassTag>(self) -> (() -> T throws never)?
        throws never
    /// (internal) All zero-arg pure tag builder thunks, in declaration order.
    //rust:allow_object_writes
    rust function _tag_builders(self) -> (() -> root.ClassTag throws never)[] throws never
    /// Returns a fresh instance of tag `T` attached to this class, or `null`.
    function tag<T extends root.ClassTag>(self) -> T? throws never {
        let build = self._tag_builder<T>();
        if (build == null) {
            return null;
        }
        build()
    }
    /// Returns fresh instances of all tags attached to this class, in declaration order.
    function tags(self) -> root.ClassTag[] throws never {
        let builders = self._tag_builders();
        let out: root.ClassTag[] = [];
        for (let i = 0; i < builders.length(); i += 1) {
            out.push(builders[i]());
        }
        out
    }
    /// The class's name, rendered like `to_string`: `Runtime`,
    /// `shape.Inner`, `Box<int>`.
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
    /// Whether this class's state is BAML-managed fields (`Kind.Baml`) or
    /// Rust-owned native state (`Kind.Rust`).
    //rust:allow_object_writes
    rust function class_kind(self) -> root.class.Kind throws never
    /// The class's realized generic type arguments, in declaration order
    /// (empty for non-generic classes).
    //rust:allow_object_writes
    rust function type_args(self) -> root.Type[] throws never
    /// True iff `self` and `other` instantiate the same nominal class
    /// declaration, regardless of their generic type arguments.
    //rust:allow_object_writes
    rust function same_declaration(self, other: root.Class) -> bool throws never
    /// The unparameterized declaration name of this class (e.g. `Box` or
    /// `shape.Box` for `shape.Box<int>`).
    //rust:allow_object_writes
    rust function declaration_name(self) -> string throws never
}

/// An uninstantiated generic class declaration (e.g. `Box<T>` obtained from
/// `reflect.Package` without type arguments). Users never construct this class.
class GenericClass {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The generic class's name, rendered like `to_string`.
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
    /// The unparameterized declaration name of this generic class.
    //rust:allow_object_writes
    rust function declaration_name(self) -> string throws never
    /// The number of generic type parameters declared on this class.
    //rust:allow_object_writes
    rust function type_param_count(self) -> int throws never
    /// Whether this class's state is BAML-managed fields (`Kind.Baml`) or
    /// Rust-owned native state (`Kind.Rust`).
    //rust:allow_object_writes
    rust function class_kind(self) -> root.class.Kind throws never
    /// This class's `///` documentation comment, or `null` if none was written.
    //rust:allow_object_writes
    rust function docstring(self) -> string? throws never
    /// True iff this class carries a tag of class `T`. Allocates nothing.
    //rust:allow_object_writes
    rust function has_tag<T extends root.ClassTag>(self) -> bool throws never
    /// (internal) Zero-arg pure builder thunk for tag `T`, or `null`.
    //rust:allow_object_writes
    rust function _tag_builder<T extends root.ClassTag>(self) -> (() -> T throws never)?
        throws never
    /// (internal) All zero-arg pure tag builder thunks, in declaration order.
    //rust:allow_object_writes
    rust function _tag_builders(self) -> (() -> root.ClassTag throws never)[] throws never
    /// Returns a fresh instance of tag `T` attached to this class, or `null`.
    function tag<T extends root.ClassTag>(self) -> T? throws never {
        let build = self._tag_builder<T>();
        if (build == null) {
            return null;
        }
        build()
    }
    /// Returns fresh instances of all tags attached to this class, in declaration order.
    function tags(self) -> root.ClassTag[] throws never {
        let builders = self._tag_builders();
        let out: root.ClassTag[] = [];
        for (let i = 0; i < builders.length(); i += 1) {
            out.push(builders[i]());
        }
        out
    }
    /// True iff `self` and `other` name the same nominal class declaration.
    //rust:allow_object_writes
    rust function same_declaration(self, other: root.GenericClass) -> bool throws never
}

/// An enum-kind view of a `type` value. Users never construct this class.
class Enum {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// Construct one enum row for `reflect.Enum.new`.
    function value(name: string) -> root.enum.Value throws never {
        root.enum.Value {
            name: name,
            _owner_ty: null,
            _index: -1,
        }
    }

    /// Mint a fresh runtime enum definition. Every evaluation has distinct type
    /// identity even when its name and rows are byte-identical.
    //rust:allow_object_writes
    rust function new(name: string, values: (string | root.enum.Value)[]) -> root.Enum
        throws root.errors.CompilationError

    /// Recover the source variant name from a runtime or static enum value.
    ///
    /// # Throws
    /// - `reflect.errors.InvalidArgument` if `value` is not an enum value. The
    ///   parameter is `unknown` by design — the check is a runtime one, so a
    ///   caller that passes a non-enum gets an error value rather than a panic.
    //rust:allow_object_writes
    rust function get_value(value: unknown) -> string throws root.errors.InvalidArgument

    /// The value of the enum `T` whose declared name is `name`.
    ///
    /// `name` is the variant's declared name, not its `@alias`. A variant
    /// marked `@skip` is found like any other.
    ///
    /// # Parameters
    ///
    /// - `name`: the declared name of the variant.
    ///
    /// # Returns
    ///
    /// The enum value, equal to writing the variant in code.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.InvalidArgument` if `T` is not an enum, or if `T`
    ///   declares no variant called `name`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// reflect.Enum.value_of<Team>("Technical") == Team.Technical  // true
    /// ```
    //rust:allow_object_writes
    rust function value_of<T>(name: string) -> T throws root.errors.InvalidArgument

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The enum's variants, in declaration order.
    //rust:allow_object_writes
    rust function values(self) -> root.enum.Value[] throws never
    /// This enum's `///` documentation comment, or `null` if none was written.
    //rust:allow_object_writes
    rust function docstring(self) -> string? throws never
    /// True iff this enum carries a tag of class `T`. Allocates nothing.
    //rust:allow_object_writes
    rust function has_tag<T extends root.EnumTag>(self) -> bool throws never
    /// (internal) Zero-arg pure builder thunk for tag `T`, or `null`.
    //rust:allow_object_writes
    rust function _tag_builder<T extends root.EnumTag>(self) -> (() -> T throws never)? throws never
    /// (internal) All zero-arg pure tag builder thunks, in declaration order.
    //rust:allow_object_writes
    rust function _tag_builders(self) -> (() -> root.EnumTag throws never)[] throws never
    /// Returns a fresh instance of tag `T` attached to this enum, or `null`.
    function tag<T extends root.EnumTag>(self) -> T? throws never {
        let build = self._tag_builder<T>();
        if (build == null) {
            return null;
        }
        build()
    }
    /// Returns fresh instances of all tags attached to this enum, in declaration order.
    function tags(self) -> root.EnumTag[] throws never {
        let builders = self._tag_builders();
        let out: root.EnumTag[] = [];
        for (let i = 0; i < builders.length(); i += 1) {
            out.push(builders[i]());
        }
        out
    }
    /// The enum's name, rendered like `to_string`: `Color`, `shape.Kind`.
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// A single-enum-variant-kind view of a `type` value (e.g. `Color.Red`).
/// Users never construct this class.
class EnumVariant {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The owning enum's view (e.g. `Color` for `Color.Red`).
    //rust:allow_object_writes
    rust function enum_type(self) -> root.Enum throws never
    /// The variant descriptor carrying its name, docstring, and tags.
    //rust:allow_object_writes
    rust function value(self) -> root.enum.Value throws never
    /// The variant's declared name (e.g. `"Red"`).
    //rust:allow_object_writes
    rust function name(self) -> string throws never
    /// The runtime enum value represented by this variant type (e.g. `Color.Red`).
    //rust:allow_object_writes
    rust function variant_value(self) -> unknown throws never
}

/// A union-kind view of a `type` value. Users never construct this class.
class Union {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// Constructs the canonical union of `types`.
    ///
    /// # Throws
    ///
    /// - `reflect.errors.CompilationError` if the members cannot form a union.
    function new(types: root.TypeView[]) -> root.Union throws root.errors.CompilationError {
        Union._new(root._as_types(types))
    }

    /// (internal) Internal native backing `new`; every member is a `type`
    /// value.
    //rust:allow_object_writes
    rust function _new(types: root.Type[]) -> root.Union throws root.errors.CompilationError

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The union's members, in canonical order.
    //rust:allow_object_writes
    rust function member_types(self) -> root.Type[] throws never
}

/// A literal-kind view of a `type` value. Users never construct this class.
class Literal {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// Constructs the literal type matching exactly a string, int, bigint, or bool value.
    //rust:allow_object_writes
    rust function new(value: string | int | bigint | bool) -> root.Literal throws never

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }

    /// Returns the string, int, bigint, float, or bool value represented by this literal type.
    //rust:allow_object_writes
    rust function value(self) -> string | int | bigint | float | bool throws never
}

/// An array-kind view of a `type` value. Users never construct this class.
class Array {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The type of the array's elements.
    //rust:allow_object_writes
    rust function element_type(self) -> root.Type throws never
}

/// A map-kind view of a `type` value. Users never construct this class.
class Map {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// Constructs the map type `map<key, value>`.
    function new(key: root.TypeView, value: root.TypeView) -> root.Map throws never {
        Map._new(key.as_type(), value.as_type())
    }

    /// (internal) Internal native backing `new`; both types are `type` values.
    //rust:allow_object_writes
    rust function _new(key: root.Type, value: root.Type) -> root.Map throws never

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The type of the map's keys.
    //rust:allow_object_writes
    rust function key_type(self) -> root.Type throws never
    /// The type of the map's values.
    //rust:allow_object_writes
    rust function value_type(self) -> root.Type throws never
}

/// An interface-kind view of a `type` value. Users never construct this class.
class Interface {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// Start a structural witness for a static interface.
    //rust:allow_object_writes
    rust function implementation<I>() -> root.interface.Implementation
        throws root.errors.CompilationError

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The interface's name, rendered like `to_string`.
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
    /// The unparameterized declaration name of this interface.
    //rust:allow_object_writes
    rust function declaration_name(self) -> string throws never
    /// The interface's realized generic type arguments, in declaration order
    /// (empty for non-generic interfaces).
    //rust:allow_object_writes
    rust function type_args(self) -> root.Type[] throws never
    /// True iff `self` and `other` instantiate the same nominal interface
    /// declaration, regardless of their generic type arguments or associated
    /// type pins.
    //rust:allow_object_writes
    rust function same_declaration(self, other: root.Interface) -> bool throws never
}

/// An uninstantiated or unpinned generic interface declaration (e.g. an
/// interface with unbound type parameters or unpinned associated types
/// obtained from `reflect.Package`). Users never construct this class.
class GenericInterface {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The generic interface's name, rendered like `to_string`.
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
    /// The unparameterized declaration name of this generic interface.
    //rust:allow_object_writes
    rust function declaration_name(self) -> string throws never
    /// The number of generic type parameters declared on this interface.
    //rust:allow_object_writes
    rust function type_param_count(self) -> int throws never
    /// True iff `self` and `other` name the same nominal interface declaration.
    //rust:allow_object_writes
    rust function same_declaration(self, other: root.GenericInterface) -> bool throws never
}

/// A primitive-kind view of a `type` value. Users never construct this class.
class Primitive {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// Which primitive type this view wraps.
    //rust:allow_object_writes
    rust function kind(self) -> root.primitive.Kind throws never
}

/// A function-kind view of a `type` value.
class Function {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The function's parameters, in declaration order.
    //rust:allow_object_writes
    rust function params(self) -> root.function.Parameter[] throws never
    /// The function's return type.
    //rust:allow_object_writes
    rust function return_type(self) -> root.Type throws never
    /// The function's throws type; `never` when the function cannot throw.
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

    /// (internal) The Rust implementation of `as_type`.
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

/// A type-alias-kind view of a `type` value. Users never construct this class.
class TypeAlias {
    /// The wrapped `type` value. Private by invariant: reflection natives are
    /// its only readers, and each kind method panics if the held type no longer
    /// classifies as this view's kind.
    _ty: root.Type,

    /// (internal) The Rust implementation of `as_type`.
    //rust:allow_object_writes
    rust function _as_type(self) -> root.Type throws never

    implements root.TypeView {
        function as_type(self) -> root.Type throws never {
            self._as_type()
        }
    }
    /// The type alias's underlying target type (one step; recursive aliases
    /// reference themselves inside their target).
    //rust:allow_object_writes
    rust function target(self) -> root.Type throws never
    /// The type alias's name, rendered like `to_string`.
    function name(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
    /// True iff `self` and `other` name the same nominal type alias declaration.
    //rust:allow_object_writes
    rust function same_declaration(self, other: root.TypeAlias) -> bool throws never
}
