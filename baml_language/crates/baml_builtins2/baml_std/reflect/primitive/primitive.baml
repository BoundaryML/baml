/// Which primitive type a `reflect.Primitive` view wraps.
enum Kind {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Never,
    Unknown,
    Uint8Array,
    Type,
    Future,
    Resource,
    PromptAst,
}
