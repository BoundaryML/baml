/// Makes a second, independent value of the same type.
///
/// A class implements `baml.Clone` to say that it can be cloned and how.
/// Changing the clone never changes the original, so an implementation clones
/// every field that can change. Nothing implements it implicitly: a class
/// without an `implements baml.Clone` block has no `clone`.
///
/// ```baml
/// class Cart {
///   customer: string
///   items: string[]
///   implements baml.Clone {
///     function clone(self) -> Self throws never {
///       Cart { customer: self.customer, items: self.items.clone() }
///     }
///   }
/// }
///
/// let saved = cart.clone();
/// cart.items.push("tea");   // `saved.items` is unchanged
/// ```
///
/// `int`, `bigint`, `float`, `bool`, `string` and `null` can't change, so their
/// clone is the value itself. A `uint8array` clones its bytes. `T[]` implements
/// `Clone` when `T` does, and `map<K, V>` when both `K` and `V` do.
///
/// `clone` runs each type's `baml.Clone` implementation to produce a fresh,
/// independent copy. It doesn't track sharing: an object that a list holds
/// twice becomes two objects.
interface Clone {
    /// Returns a value equal in content to `self` that shares nothing with it
    /// that can change.
    function clone(self) -> Self throws never;
}

implement Clone for int {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for bigint {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for float {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for bool {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for string {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for null {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for uint8array {
    /// Returns a new array with the same bytes.
    function clone(self) -> Self throws never {
        self.slice(0, self.length())
    }
}

implement<T extends Clone> Clone for T[] {
    /// Returns a new array holding a clone of each element, in order.
    ///
    /// # Examples
    /// ```baml
    /// let rows = [[1], [2]];
    /// let copy = rows.clone();
    /// rows[0].push(9);   // copy is still [[1], [2]]
    /// ```
    function clone(self) -> Self throws never {
        self.map((item: T) -> T throws never { item.clone() })
    }
}

implement<K extends Clone, V extends Clone> Clone for map<K, V> {
    /// Returns a new map holding a clone of each key and value, in the same
    /// order.
    ///
    /// # Examples
    /// ```baml
    /// let stock = { "tea": [1, 2] };
    /// let copy = stock.clone();
    /// stock["tea"].push(3);   // copy["tea"] is still [1, 2]
    /// ```
    function clone(self) -> Self throws never {
        own out: map<K, V> = {};
        own n = self.length();
        own i = 0;
        while (i < n) {
            match (self._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    out.set(pair.0.clone(), pair.1.clone());
                },
            }
            i += 1;
        }
        out
    }
}

implement<T extends Clone> Clone for Set<T> {
    /// Returns a new set holding a clone of each element, in the same order.
    function clone(self) -> Self throws never {
        Set<T> {
            _entries: self._entries.clone(),
        }
    }
}

implement Clone for reflect.Type {
    function clone(self) -> Self throws never {
        self.as_type()
    }
}

implement Clone for reflect.Package {
    function clone(self) -> Self throws never {
        self._clone()
    }
}

implement Clone for reflect.Class {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_class()) {
            own v: reflect.Class => v,
            null => root.sys.panic("reflect.Class.clone: unreachable"),
        }
    }
}

implement Clone for reflect.GenericClass {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_generic_class()) {
            own v: reflect.GenericClass => v,
            null => root.sys.panic("reflect.GenericClass.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Enum {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_enum()) {
            own v: reflect.Enum => v,
            null => root.sys.panic("reflect.Enum.clone: unreachable"),
        }
    }
}

implement Clone for reflect.EnumVariant {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_enum_variant()) {
            own v: reflect.EnumVariant => v,
            null => root.sys.panic("reflect.EnumVariant.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Union {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_union()) {
            own v: reflect.Union => v,
            null => root.sys.panic("reflect.Union.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Literal {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_literal()) {
            own v: reflect.Literal => v,
            null => root.sys.panic("reflect.Literal.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Array {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_array()) {
            own v: reflect.Array => v,
            null => root.sys.panic("reflect.Array.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Map {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_map()) {
            own v: reflect.Map => v,
            null => root.sys.panic("reflect.Map.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Interface {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_interface()) {
            own v: reflect.Interface => v,
            null => root.sys.panic("reflect.Interface.clone: unreachable"),
        }
    }
}

implement Clone for reflect.GenericInterface {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_generic_interface()) {
            own v: reflect.GenericInterface => v,
            null => root.sys.panic("reflect.GenericInterface.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Primitive {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_primitive()) {
            own v: reflect.Primitive => v,
            null => root.sys.panic("reflect.Primitive.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Function {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_function()) {
            own v: reflect.Function => v,
            null => root.sys.panic("reflect.Function.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Tuple {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_tuple()) {
            own v: reflect.Tuple => v,
            null => root.sys.panic("reflect.Tuple.clone: unreachable"),
        }
    }
}

implement Clone for reflect.TypeAlias {
    function clone(self) -> Self throws never {
        match (own self.as_type().as_type_alias()) {
            own v: reflect.TypeAlias => v,
            null => root.sys.panic("reflect.TypeAlias.clone: unreachable"),
        }
    }
}

implement Clone for reflect.Span {
    function clone(self) -> Self throws never {
        reflect.Span {
            file: self.file,
            start: self.start,
            end: self.end,
        }
    }
}

implement Clone for reflect.DiagnosticHighlight {
    function clone(self) -> Self throws never {
        reflect.DiagnosticHighlight {
            start: self.start,
            end: self.end,
            kind: self.kind,
        }
    }
}

implement Clone for reflect.DiagnosticAnnotation {
    function clone(self) -> Self throws never {
        reflect.DiagnosticAnnotation {
            span: self.span.clone(),
            message: self.message,
            message_highlights: self.message_highlights.clone(),
            is_primary: self.is_primary,
        }
    }
}

implement Clone for reflect.DiagnosticRelatedInfo {
    function clone(self) -> Self throws never {
        reflect.DiagnosticRelatedInfo {
            span: self.span.clone(),
            message: self.message,
            message_highlights: self.message_highlights.clone(),
            file_path: self.file_path,
        }
    }
}

implement Clone for reflect.Diagnostic {
    function clone(self) -> Self throws never {
        reflect.Diagnostic {
            code: self.code,
            span: self.span.clone(),
            message: self.message,
            severity: self.severity,
            phase: self.phase,
            headline: self.headline,
            primary_label: self.primary_label,
            message_highlights: self.message_highlights.clone(),
            annotations: self.annotations.clone(),
            related_info: self.related_info.clone(),
        }
    }
}

implement Clone for reflect.errors.CompilationError {
    function clone(self) -> Self throws never {
        reflect.errors.CompilationError {
            message: self.message,
            diagnostics: self.diagnostics.clone(),
        }
    }
}

/// (internal) Identity clone for Copy values such as user enums.
//baml:internal
//baml:trust_me_bro
function _clone_copy<T>(value: T) -> T throws never {
    `
        bb0: {
            _0 = copy _1;
            return;
        }
    `
}

/// (internal) Element-by-element runtime clone for tuples whose elements all
/// implement `baml.Clone`.
//baml:internal
function _clone_tuple<T>(value: T) -> T throws never {
    own ty = reflect.Type.of_value(value);
    match (own ty.as_tuple()) {
        null => root.sys.panic("Clone.clone: unreachable non-tuple"),
        own tuple_ty => {
            own n = tuple_ty.element_types().length();
            own items: unknown[] = [];
            own i = 0;
            while (i < n) {
                borrow elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
                    reflect.errors.InvalidArgument => root.sys.panic("Clone.clone: tuple index out of bounds"),
                };
                match (elem) {
                    borrow c: Clone => items.push(c.clone()),
                    _ => root.sys.panic("Clone.clone: tuple element does not implement Clone"),
                }
                i += 1;
            }
            reflect.Tuple.instantiate<T>(own items) catch (_) {
                reflect.errors.InvalidArgument => root.sys.panic("Clone.clone: tuple instantiate failed"),
            }
        },
    }
}
