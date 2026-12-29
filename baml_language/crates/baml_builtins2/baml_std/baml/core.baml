/// Returns a deep copy of `value`: nested arrays, maps, and class instances
/// are cloned recursively.
///
/// Sharing and cycles survive the copy. Two references to the same nested
/// object still point at one copied object afterward, rather than becoming
/// independent copies. `Future` is the exception — a future is a handle onto
/// live async state the runtime owns, not a value with contents to clone, so a
/// future nested inside `value` is shared, not duplicated.
//baml:trust_me_bro
function deep_copy<T>(value: T) -> T throws never {
    `
        bb0: {
            _0 = heap.deep_copy(copy _1);
            return;
        }
    `
}

/// Converts an owned value into `ReadOnly<T>` in O(1) without allocating or copying.
//baml:trust_me_bro
function _readonly<T>(move value: T) -> ReadOnly<T> throws never {
    `
        bb0: {
            _0 = move _1;
            return;
        }
    `
}

/// Internal single-field carrier used by MIR lowering for non-`self` `mut` parameters.
class _MutRef<T> {
    value: T,
}

/// Implemented by all concrete types.
///
/// Use it to test whether a type is concrete, or as a bound restricting a type
/// parameter to concrete types.
interface Concrete {
    /// This type's runtime type value: `int.type()` is the same value as
    /// `reflect.Type.of<int>()`.
    ///
    /// Spell it on a declared type written as one name, optionally qualified
    /// or with generic arguments: `Foo.type()`, `root.models.Base.type()`,
    /// `Box<int[]>.type()`. Array, optional, union, map and function types,
    /// interfaces, and generic type parameters keep the `reflect.Type.of<T>()`
    /// form. A type that declares its own `type` member keeps resolving to it.
    function type() -> reflect.Type throws never {
        reflect.Type.of<Self>()
    }
}

implement<T> Concrete for T {}

/// Opt-in destructor and GC finalizer for a class (BEP-042 / BEP-093).
///
/// Implement `baml.Cleanup` inside a class body to register a `cleanup`
/// finalizer that runs at most once per instance — whether invoked explicitly
/// (`value.cleanup()`), scheduled with `defer`, or run by the garbage
/// collector when the instance becomes unreachable.
///
/// ```baml
/// class TempFile {
///     path: string,
///     implements baml.Cleanup {
///         function cleanup(self) -> void throws never {
///             baml.fs.remove(self.path) catch_all (_) { _ => null };
///         }
///     }
/// }
/// ```
//baml:in_class_only
interface Cleanup {
    function cleanup(self) -> void throws never;
}

/// The structured value a tagged template literal produces.
///
/// A tagged call site `` tag`…` `` lowers to
/// `tag(body = () -> TaggedString { … })`; running `body()` returns this
/// struct. Literals and values alternate, beginning and ending with a literal,
/// so `parts.length == values.length + 1` — an empty string fills the leading
/// or trailing slot when the template starts or ends with an interpolation.
/// See BEP-049 §10.
class TaggedString {
    /// Literal text segments between interpolations, in source order.
    parts: string[],
    /// Interpolated values, in source order. Each entry has the type of its
    /// `${expr}` site, so the array is heterogeneous; tags inspect element
    /// types at runtime.
    values: unknown[],
}
