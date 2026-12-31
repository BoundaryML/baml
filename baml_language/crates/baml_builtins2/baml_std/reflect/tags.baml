/// Base marker interface for all typed declaration tags (`@MyTag(...)`).
///
/// A tag is an ordinary BAML class that implements one or more of the five
/// position interfaces below (`ClassTag`, `FieldTag`, `EnumTag`, `VariantTag`,
/// `FunctionTag`) inside its own class body.
//baml:in_class_only
interface Tag {}

/// A tag that can be attached to a `class` (`@MyTag(...)`).
//baml:in_class_only
interface ClassTag requires Tag {
    function build_tag() -> Self throws never;
}

/// A tag that can be attached to a `class` field (`@MyTag(...)`).
//baml:in_class_only
interface FieldTag requires Tag {
    function build_tag() -> Self throws never;
}

/// A tag that can be attached to an `enum` (`@MyTag(...)`).
//baml:in_class_only
interface EnumTag requires Tag {
    function build_tag() -> Self throws never;
}

/// A tag that can be attached to an `enum` variant (`@MyTag(...)`).
//baml:in_class_only
interface VariantTag requires Tag {
    function build_tag() -> Self throws never;
}

/// A tag that can be attached to a `function` or method with a body
/// (`@MyTag(...)`). Read it back with `reflect.signature(f).tag<MyTag>()`.
//baml:in_class_only
interface FunctionTag requires Tag {
    function build_tag() -> Self throws never;
}
