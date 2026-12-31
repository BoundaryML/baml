use super::{AnyExpr, AnyType, ArgList, BindingStmt, Block, Name, PathSegment, StringLit};
use crate::{
    AnyNode, Node, Walk,
    token::punct,
    tree::{Bogus, Id, List, Missing, Sep, Sep1},
};

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceFile {
    pub items: List<AnyItem>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyItem {
    Function(Id<FunctionDef>),
    Class(Id<ClassDef>),
    Enum(Id<EnumDef>),
    Interface(Id<InterfaceDef>),
    ImplementsFor(Id<ImplementsFor>),
    TypeAlias(Id<TypeAliasDef>),
    Global(Id<GlobalItem>),
    Test(Id<TestDef>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlobalItem {
    pub docs: List<AnyDoc>,
    pub stmt: Id<BindingStmt>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionDef {
    pub docs: List<AnyDoc>,
    pub macro_kw: Option<Token!["macro"]>,
    pub inline_kw: Option<Token!["inline"]>,
    pub modifier: Option<Token![FunctionModifier]>,
    pub rust_crate: Option<Id<StringLit>>,
    pub kw: Token!["function"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub params: Result<Id<ParamList>, Missing>,
    pub ret: Result<Id<ReturnType>, Missing>,
    pub lends: Option<Id<LendsClause>>,
    pub throws: Option<Id<ThrowsClause>>,
    pub body: Option<Result<AnyFunctionBody, Missing>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReturnType {
    pub arrow: Token![AnyArrow],
    pub ty: Result<AnyType, Missing>,
}

/// `lends mut { mut cart.items, sale }`: what stays borrowed while the caller
/// has the result.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LendsClause {
    pub kw: Token![Lends],
    /// The caller may change the result.
    pub mutable: Option<Token![Mut]>,
    pub l: Token!["{"],
    pub places: Sep<Id<HeldPlace>, punct::Comma>,
    pub r: Result<Token!["}"], Missing>,
}

/// `|mut total, own cart|`: what a closure changes or takes.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaptureList {
    pub l: Token!["|"],
    pub places: Sep<Id<HeldPlace>, punct::Comma>,
    pub r: Result<Token!["|"], Missing>,
}

/// `mut cart.items`: a variable or a field in one.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeldPlace {
    pub word: Option<Token![HoldWord]>,
    pub place: Id<DottedName>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThrowsClause {
    pub kw: Token!["throws"],
    pub ty: Result<AnyType, Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyFunctionBody {
    Expr(Id<Block>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassDef {
    pub docs: List<AnyDoc>,
    pub rust: Option<Token!["rust"]>,
    pub rust_crate: Option<Id<StringLit>>,
    pub kw: Token!["class"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub l: Result<Token!["{"], Missing>,
    pub members: List<AnyClassMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyClassMember {
    Field(Id<Field>),
    Method(Id<FunctionDef>),
    Implements(Id<ImplementsBlock>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Field {
    pub docs: List<AnyDoc>,
    /// The field can change after construction.
    pub mutable: Option<Token![Mut]>,
    pub name: Id<Name>,
    pub colon: Result<Token![":"], Missing>,
    pub ty: Result<AnyType, Missing>,
    pub sep: Option<Token![MemberSep]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnumDef {
    pub docs: List<AnyDoc>,
    pub kw: Token!["enum"],
    pub name: Result<Id<Name>, Missing>,
    pub l: Result<Token!["{"], Missing>,
    pub members: List<AnyEnumMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyEnumMember {
    Variant(Id<EnumVariant>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnumVariant {
    pub docs: List<AnyDoc>,
    pub name: Id<Name>,
    pub sep: Option<Token![MemberSep]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InterfaceDef {
    pub docs: List<AnyDoc>,
    pub kw: Token!["interface"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub requires: Option<Id<RequiresClause>>,
    pub l: Result<Token!["{"], Missing>,
    pub members: List<AnyInterfaceMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequiresClause {
    pub kw: Token!["requires"],
    pub types: Result<Sep1<AnyType, punct::Comma>, Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyInterfaceMember {
    MethodSig(Id<MethodSig>),
    Method(Id<FunctionDef>),
    Field(Id<Field>),
    AssocType(Id<AssocTypeDecl>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MethodSig {
    pub docs: List<AnyDoc>,
    pub inline_kw: Option<Token!["inline"]>,
    pub kw: Token!["function"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub params: Result<Id<ParamList>, Missing>,
    pub ret: Result<Id<ReturnType>, Missing>,
    pub lends: Option<Id<LendsClause>>,
    pub throws: Option<Id<ThrowsClause>>,
    pub semi: Option<Token![";"]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssocTypeDecl {
    pub docs: List<AnyDoc>,
    pub kw: Token!["type"],
    pub name: Result<Id<Name>, Missing>,
    pub bound: Option<AssocBound>,
    pub default: Option<AssocDefault>,
    pub sep: Option<Token![MemberSep]>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssocBound {
    pub kw: Token!["extends"],
    pub ty: Result<AnyType, Missing>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssocDefault {
    pub eq: Token!["="],
    pub ty: Result<AnyType, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssocTypeDef {
    pub docs: List<AnyDoc>,
    pub kw: Token!["type"],
    pub name: Result<Id<Name>, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub ty: Result<AnyType, Missing>,
    pub sep: Option<Token![MemberSep]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImplementsBlock {
    pub docs: List<AnyDoc>,
    pub kw: Token![ImplementsKw],
    pub target: Result<AnyType, Missing>,
    pub l: Result<Token!["{"], Missing>,
    pub members: List<AnyImplMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImplementsFor {
    pub docs: List<AnyDoc>,
    pub default_kw: Option<Token!["default"]>,
    pub kw: Token![ImplementsKw],
    pub generics: Option<Id<GenericParamList>>,
    pub target: Result<AnyType, Missing>,
    pub for_kw: Result<Token!["for"], Missing>,
    pub self_ty: Result<AnyType, Missing>,
    pub l: Result<Token!["{"], Missing>,
    pub members: List<AnyImplMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyImplMember {
    Method(Id<FunctionDef>),
    AssocType(Id<AssocTypeDef>),
    FieldLink(Id<InterfaceFieldLink>),
    Field(Id<Field>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InterfaceFieldLink {
    pub docs: List<AnyDoc>,
    pub iface_field: Id<Name>,
    pub as_kw: Result<Token!["as"], Missing>,
    pub class_field: Result<Id<Name>, Missing>,
    pub sep: Option<Token![MemberSep]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeAliasDef {
    pub docs: List<AnyDoc>,
    pub kw: Token!["type"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub eq: Result<Token!["="], Missing>,
    pub ty: Result<AnyType, Missing>,
    pub semi: Option<Token![";"]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TestDef {
    pub docs: List<AnyDoc>,
    pub kw: Token![TestKw],
    pub name: Result<AnyExpr, Missing>,
    pub with: Option<Id<WithClause>>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WithClause {
    pub kw: Token!["with"],
    pub items: Sep<AnyExpr, punct::Comma>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericParamList {
    pub l: Token!["<"],
    pub params: Sep<Id<GenericParam>, punct::Comma>,
    pub r: Result<Token![">"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericParam {
    pub name: Id<Name>,
    pub bounds: Option<Id<GenericParamBounds>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericParamBounds {
    pub kw: Token!["extends"],
    pub first: Result<AnyType, Missing>,
    pub rest: List<BoundArm>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoundArm {
    pub and: Token!["&"],
    pub ty: Result<AnyType, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericArgs {
    pub l: Token!["<"],
    pub args: Sep<AnyType, punct::Comma>,
    pub r: Result<Token![">"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeArgs {
    pub l: Token!["<"],
    pub args: Sep<AnyTypeArg, punct::Comma>,
    pub r: Result<Token![">"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyTypeArg {
    Type(AnyType),
    Binding(Id<AssocTypeBinding>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssocTypeBinding {
    pub name: Id<Name>,
    pub eq: Token!["="],
    pub ty: Result<AnyType, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParamList {
    pub l: Token!["("],
    pub params: Sep<Id<Param>, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Param {
    pub word: Option<Token![ParamWord]>,
    pub name: Id<Name>,
    pub ascription: Option<Id<TypeAscription>>,
    pub default: Option<Id<DefaultValue>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeAscription {
    pub colon: Result<Token![":"], Missing>,
    pub ty: Result<AnyType, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DefaultValue {
    pub eq: Token!["="],
    pub value: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attribute {
    pub at: Token!["@"],
    pub path: Result<Id<DottedName>, Missing>,
    pub args: Option<Id<ArgList>>,
}

/// `#[name(args)]`: runs the macro `name` on the declaration it precedes. It
/// is one of the declaration's [`AnyDoc`]s, and no compiled program has one:
/// macros are expanded before the program is compiled.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MacroAttribute {
    pub hash: Token!["#"],
    pub l: Token!["["],
    pub path: Result<Id<DottedName>, Missing>,
    pub args: Option<Id<ArgList>>,
    pub r: Result<Token!["]"], Missing>,
}

/// What precedes a declaration, in source order: its
/// `@name(args)` attributes, its `///` doc lines and its `//baml:` directives. A `///` or
/// `//baml:` line is syntax the declaration owns, as in Rust, where `///` is
/// an attribute; one that precedes no declaration is an error.
#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyDoc {
    Doc(Id<DocLine>),
    Directive(Id<Directive>),
    Attribute(Id<Attribute>),
    Macro(Id<MacroAttribute>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocLine {
    pub token: Token![DocComment],
}

/// A `//baml:<name>` directive on a declaration, or a `/// baml:$trace=path`
/// trace hook: an internal attribute spelled as a comment. The parser
/// classifies it; a line it cannot classify is a `Bogus` with an error.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Directive {
    pub token: Token![DocToken],
    pub kind: DirectiveKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectiveKind {
    TaggedString,
    TracePassthrough,
    InClassOnly,
    /// `//baml:trust_me_bro`: inline MIR body function (non-suspending).
    TrustMeBro,
    /// `//baml:trust_me_bro(suspend)`: inline MIR body function invoking a suspending op.
    TrustMeBroSuspend,
    /// `//baml:internal`: language-internal stdlib helper (callable inside its own
    /// defining package, hidden from external callers and public docs).
    Internal,
    RustAsync,
    /// `//rust:allow_object_writes`: the Rust method of a rust function can
    /// create and change BAML objects.
    RustObjectWrites,
    /// `/// baml:$trace=path.to.hook`; the path is
    /// [`DirectiveKind::trace_hook_path`] of the token's text, valid by
    /// construction.
    Trace,
}

impl DirectiveKind {
    pub fn of_comment(comment: &str) -> Option<Self> {
        if let Some(name) = comment.strip_prefix("//rust:") {
            return Some(match name.trim_end() {
                "async" => Self::RustAsync,
                "allow_object_writes" => Self::RustObjectWrites,
                _ => return None,
            });
        }
        Some(match comment.strip_prefix("//baml:")?.trim_end() {
            "tagged_string" => Self::TaggedString,
            "trace_passthrough" => Self::TracePassthrough,
            "in_class_only" => Self::InClassOnly,
            "trust_me_bro" => Self::TrustMeBro,
            "trust_me_bro(suspend)" => Self::TrustMeBroSuspend,
            "internal" => Self::Internal,
            _ => return None,
        })
    }

    pub const fn is_rust(self) -> bool {
        matches!(self, Self::RustAsync | Self::RustObjectWrites)
    }

    /// What follows `baml:$trace` in a comment of either spelling
    /// (`/// baml:$trace=…`, `//baml:$trace=…`), if the comment is a trace
    /// hook.
    pub fn trace_hook_value(comment: &str) -> Option<&str> {
        comment
            .trim_start_matches('/')
            .trim()
            .strip_prefix("baml:$trace")
    }

    pub fn trace_hook_path(value: &str) -> Option<&str> {
        let path = value.trim_start().strip_prefix('=')?.trim();
        let is_identifier = |segment: &str| {
            let mut chars = segment.chars();
            chars
                .next()
                .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
                && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        };
        (!path.is_empty() && path.split('.').all(is_identifier)).then_some(path)
    }
}

impl<A> crate::tree::Walk<A> for DirectiveKind {
    fn walk(&self, _arena: &A, _field: &'static str, _visitor: &mut dyn crate::tree::Visitor) {}
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DottedName {
    pub head: Id<Name>,
    pub segments: List<PathSegment>,
}
