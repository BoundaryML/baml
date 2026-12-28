/// Human-readable string conversion with an implicit structural default.
///
/// A type implements `baml.ToString` to control how `string.from(value)`
/// renders it. Conversion is total — `to_string` never throws.
///
/// ```baml
/// class Point {
///   x int
///   y int
///   implements baml.ToString {
///     function to_string(self) -> string throws never {
///       "(" + string.from(self.x) + ", " + string.from(self.y) + ")"
///     }
///   }
/// }
/// ```
///
/// Every type has an implicit implementation. An explicit implementation
/// overrides the structural rendering (see [`_to_string_default`]).
///
/// `to_string` carries that same structural rendering as its default body, so
/// `implements baml.ToString {}` with no override is valid and renders exactly
/// like a non-implementor.
interface ToString {
    function to_string(self) -> string throws never {
        root._to_string_default(self)
    }
}

default implements<T> ToString for T {
    function to_string(self) -> string throws never {
        root._to_string_default(self)
    }
}

/// Renders a reflected type's name.
///
/// Declared here beside the interface it implements rather than in the
/// `reflect` package: `baml` depends on `reflect`, so `reflect` cannot name
/// `baml.ToString` without a dependency cycle. The kind views below are
/// declared here for the same reason.
implement root.ToString for reflect.Type {
    function to_string(self) -> string throws never {
        self._to_string_impl()
    }
}

/// Renders a `reflect.Class` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Class {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.GenericClass` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.GenericClass {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Enum` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Enum {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.EnumVariant` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.EnumVariant {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Union` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Union {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Literal` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Literal {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Array` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Array {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Map` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Map {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Interface` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Interface {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.GenericInterface` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.GenericInterface {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Primitive` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Primitive {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.Function` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.Function {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Tuple {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// Renders a `reflect.TypeAlias` as the type it wraps, like `reflect.Type`.
implement root.ToString for reflect.TypeAlias {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

/// (internal) The structural rendering used by the default `baml.ToString` body.
///
/// Primitives render naturally (`5`, `true`, `null`); containers and class
/// instances render structurally (`[1, 2]`, `Point { x: 1, y: 2 }`). A nested
/// value whose runtime class *does* implement `baml.ToString` renders through
/// that override, so the default honors overrides at every depth, just as
/// `string.from` does. Never throws.
//baml:dispatches to_string
//baml:trust_me_bro
function _to_string_default<T>(value: T) -> string throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call to_string_default(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// (internal) `string.from` for an `int`, `float`, `bool` or `null`, with the
/// same text. The compiler calls it for a template hole or a `string.from` of
/// one of those types: no package can override how a primitive renders
/// (E0139), so the generic `baml.ToString` dispatch has nothing to find.
//baml:trust_me_bro
function _to_string_primitive(value: int | float | bool | null) -> string throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call to_string_primitive(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// (internal) Run-once guard for a class's `baml.Cleanup.cleanup` finalizer
/// (BEP-042 / BEP-093), emitted into the method's MIR prologue as
/// `if (!baml._cleanup_begin(self)) { return; }`.
///
/// Atomically test-and-sets the receiver instance's per-instance "cleaned"
/// latch and returns `true` only on the *first* invocation, so the body runs
/// once. A second `cleanup` on the same instance — from an explicit call, a
/// `defer`, or the GC finalizer — returns `false` and the body is skipped. The
/// latch is set on entry, so a `cleanup` that panics still counts as cleaned
/// (BEP-042). A non-instance receiver returns `true` defensively; the guard is
/// only emitted for in-body `implements baml.Cleanup` methods, whose `self` is
/// always a class instance.
//baml:trust_me_bro
function _cleanup_begin(value: unknown) -> bool throws never {
    `
        bb0: {
            _0 = heap.cleanup_begin(copy _1);
            return;
        }
    `
}

/// JSON conversion with an implicit structural default.
///
/// A type implements `baml.ToJson` to control how `baml.json.from(value)`
/// renders it, the json analog of `baml.ToString`. Implicit implementations
/// render primitives naturally and containers and instances structurally.
/// An explicit implementation customizes its own json shape.
///
/// ```baml
/// class Temp {
///   celsius float
///   implements baml.ToJson {
///     function to_json(self) -> baml.json.json throws baml.json.SerializationError {
///       { "c": baml.json.from(self.celsius), "f": baml.json.from(self.celsius * 1.8 + 32.0) }
///     }
///   }
/// }
/// ```
///
/// Unlike `to_string`, the conversion can fail: a value with no json
/// representation — a `uint8array` without an explicit encoding, a function
/// value — throws `baml.json.SerializationError`.
///
/// `to_json` carries the structural rendering as its default body, so
/// `implements baml.ToJson {}` with no override is valid and renders exactly
/// like a non-implementor.
///
/// To rename a key, keep unlisted keys or leave out nulls, use the `@json`
/// attributes instead: `@json.rename`, `@json.flatten`, `@json.fallback` and
/// `@@json.omit_nulls`. They need no override, and generated `serde` impls
/// follow them, which an override can't offer. A class can't have both.
interface ToJson {
    function to_json(self) -> root.json.json throws root.json.SerializationError {
        root._to_json_default(self)
    }
}

default implements<T> ToJson for T {
    function to_json(self) -> root.json.json throws root.json.SerializationError {
        root._to_json_default(self)
    }
}

/// (internal) The structural rendering used by the default `baml.ToJson` body.
///
/// Primitives render naturally; containers and class instances render
/// structurally (`[1, 2]`, `{"field": value}`), enums as their variant name,
/// media as the tagged form. A nested value whose runtime class *does*
/// implement `baml.ToJson` renders through that override, so the default honors
/// overrides at every depth, just as `baml.json.from` does. Throws
/// `baml.json.SerializationError` for non-representable values.
//baml:dispatches to_json
//baml:trust_me_bro
function _to_json_default<T>(value: T) -> root.json.json throws root.json.SerializationError {
    `
        bb0: {
            _0 = do_not_use_heap_call to_json_default(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// JSON deserialization with an implicit structural default.
///
/// A type implements `baml.FromJson` to control how `baml.json.to<T>(j)` (and
/// JSON deserialization generally) constructs it from a `json` value. Unlike
/// `to_json`, `from_json` has no `self`: it is an associated constructor taking
/// a `json` and returning `Self`. Implicit implementations decode
/// structurally, field by field, honoring nested `baml.FromJson` overrides, so
/// implement this only when a type's json shape differs from its field layout.
///
/// ```baml
/// class Temp {
///   celsius float
///   implements baml.FromJson {
///     function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
///       Temp { celsius: baml.json.to<float>(baml.json.field(j, "c")) }
///     }
///   }
/// }
/// ```
///
/// `from_json` is required in an explicit implementation. The compiler supplies
/// a structural implementation when no explicit implementation applies.
///
/// To read a renamed key, keep unlisted keys or pick a union member by its tag,
/// use the `@json` attributes instead: `@json.rename`, `@json.flatten` and
/// `@json.fallback`. They need no override, and generated `serde` impls follow
/// them, which an override can't offer. A class can't have both.
interface FromJson {
    function from_json(j: root.json.json) -> Self throws root.json.DecodeError;
}

default implements<T> FromJson for T {
    function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
        root._from_json_structural_default<Self>(j)
    }
}

/// Decode the root structurally while honoring nested FromJson implementations.
//baml:dispatches from_json
//baml:trust_me_bro
function _from_json_structural_default<T>(j: root.json.json) -> T throws root.json.DecodeError {
    `
        let _2: type;
        bb0: {
            _2 = load_type(T);
            _0 = do_not_use_heap_call from_json_structural_default<copy _2>(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// Compare structurally in one cycle-aware walk, honoring nested Equals overrides.
//baml:dispatches eq neq
//baml:trust_me_bro
function _equals_structural_default(a: unknown, b: unknown) -> bool throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call equals_structural_default(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

//baml:dispatches cmp
//baml:trust_me_bro
function _compare_structural_default(a: unknown, b: unknown) -> root.ops.Ordering throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call compare_structural_default(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}
