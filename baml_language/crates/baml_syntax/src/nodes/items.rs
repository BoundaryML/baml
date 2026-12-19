use super::{
    AnyExpr, AnyType, BacktickString, Block, LetStmt, Name, PathSegment, StringLit, TypeBindingStmt,
};
use crate::{
    AnyNode, Node, Walk,
    token::punct,
    tree::{Bogus, Id, List, Missing, Sep, Sep1, TokenRange},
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
    Let(Id<LetItem>),
    TypeBinding(Id<TypeBindingStmt>),
    Test(Id<TestDef>),
    Removed(Id<RemovedItem>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LetItem {
    pub docs: List<AnyDoc>,
    pub stmt: Id<LetStmt>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionDef {
    pub docs: List<AnyDoc>,
    pub modifier: Option<Token![FunctionModifier]>,
    pub rust_crate: Option<Id<StringLit>>,
    pub kw: Token!["function"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub params: Result<Id<ParamList>, Missing>,
    pub ret: Result<Id<ReturnType>, Missing>,
    pub throws: Option<Id<ThrowsClause>>,
    pub body: Option<Result<AnyFunctionBody, Missing>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReturnType {
    pub arrow: Token![AnyArrow],
    pub ty: Result<AnyType, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThrowsClause {
    pub kw: Token!["throws"],
    pub ty: Result<AnyType, Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyFunctionBody {
    Expr(Id<Block>),
    Llm(Id<LlmBody>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LlmBody {
    pub l: Token!["{"],
    pub fields: List<AnyLlmField>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyLlmField {
    Client(Id<ClientField>),
    Prompt(Id<PromptField>),
    Tools(Id<ToolsField>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientField {
    pub kw: Token!["client"],
    pub colon: Result<Token![":"], Missing>,
    pub value: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PromptField {
    pub kw: Token!["prompt"],
    pub colon: Result<Token![":"], Missing>,
    pub value: Result<AnyStringLike, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ToolsField {
    pub kw: Token!["tools"],
    pub colon: Result<Token![":"], Missing>,
    pub value: Result<AnyExpr, Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyStringLike {
    String(Id<StringLit>),
    Backtick(Id<BacktickString>),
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
    BlockAttr(Id<BlockAttr>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Field {
    pub docs: List<AnyDoc>,
    pub name: Id<Name>,
    pub colon: Option<Token![":"]>,
    pub ty: Result<AnyType, Missing>,
    pub attrs: List<Id<Attribute>>,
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
    BlockAttr(Id<BlockAttr>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnumVariant {
    pub docs: List<AnyDoc>,
    pub name: Id<Name>,
    pub attrs: List<Id<Attribute>>,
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
    BlockAttr(Id<BlockAttr>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MethodSig {
    pub docs: List<AnyDoc>,
    pub kw: Token!["function"],
    pub name: Result<Id<Name>, Missing>,
    pub generics: Option<Id<GenericParamList>>,
    pub params: Result<Id<ParamList>, Missing>,
    pub ret: Result<Id<ReturnType>, Missing>,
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
pub struct RemovedItem {
    pub kw: Token![RemovedKw],
    pub head: TokenRange,
    pub name: Option<Id<Name>>,
    pub body: TokenRange,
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
    pub name: Result<Id<Name>, Missing>,
    pub ascription: Option<Id<TypeAscription>>,
    pub default: Option<Id<DefaultValue>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeAscription {
    pub colon: Option<Token![":"]>,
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
    pub args: Option<Id<AttrArgs>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockAttr {
    pub at: Token!["@@"],
    pub path: Result<Id<DottedName>, Missing>,
    pub args: Option<Id<AttrArgs>>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyDoc {
    Doc(Id<DocLine>),
    Directive(Id<Directive>),
    Header(Id<HeaderLine>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeaderLine {
    pub token: Token![HeaderComment],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocLine {
    pub token: Token![DocComment],
}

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
    Effects(EffectTags),
    Dispatches(DispatchMethods),
    TrustMeBro,
    TrustMeBroSuspend,
    RustAsync,
    RustObjectWrites,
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
            name => {
                if let Some(methods) = name.strip_prefix("dispatches ") {
                    Self::Dispatches(DispatchMethods::parse(methods)?)
                } else {
                    Self::Effects(EffectTags::parse(name.strip_prefix("effects ")?)?)
                }
            }
        })
    }

    pub const fn is_rust(self) -> bool {
        matches!(self, Self::RustAsync | Self::RustObjectWrites)
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectTag {
    FsRead,
    FsWrite,
    Lock,
    Net,
    Process,
    Env,
    Clock,
    Random,
    Console,
    Suspend,
    RustIo,
}

impl EffectTag {
    pub const ALL: [EffectTag; 11] = [
        Self::FsRead,
        Self::FsWrite,
        Self::Lock,
        Self::Net,
        Self::Process,
        Self::Env,
        Self::Clock,
        Self::Random,
        Self::Console,
        Self::Suspend,
        Self::RustIo,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::FsRead => "FsRead",
            Self::FsWrite => "FsWrite",
            Self::Lock => "Lock",
            Self::Net => "Net",
            Self::Process => "Process",
            Self::Env => "Env",
            Self::Clock => "Clock",
            Self::Random => "Random",
            Self::Console => "Console",
            Self::Suspend => "Suspend",
            Self::RustIo => "RustIo",
        }
    }

    const fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EffectTags(u16);

impl EffectTags {
    pub const NONE: Self = Self(0);
    pub const IO: Self = Self(
        ((1 << EffectTag::ALL.len()) - 1) & !EffectTag::Suspend.bit() & !EffectTag::RustIo.bit(),
    );
    #[must_use]
    pub const fn with(self, tag: EffectTag) -> Self {
        Self(self.0 | tag.bit())
    }

    pub const fn has(self, tag: EffectTag) -> bool {
        self.0 & tag.bit() != 0
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = EffectTag> {
        EffectTag::ALL.into_iter().filter(move |t| self.has(*t))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "none" {
            return Some(Self::NONE);
        }
        let mut tags = Self::NONE;
        for word in text.split_whitespace() {
            let tag = EffectTag::ALL
                .into_iter()
                .find(|t| *t != EffectTag::RustIo && t.name() == word)?;
            if tags.has(tag) {
                return None;
            }
            tags = tags.with(tag);
        }
        (!tags.is_empty()).then_some(tags)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct DispatchMethods(u32);

impl DispatchMethods {
    pub const NAMES: [&'static str; 19] = [
        "to_string",
        "to_json",
        "from_json",
        "from_llm_output",
        "eq",
        "neq",
        "hash",
        "cmp",
        "add",
        "sub",
        "mul",
        "div",
        "rem",
        "neg",
        "bit_and",
        "bit_or",
        "bit_xor",
        "shl",
        "shr",
    ];

    pub const NONE: Self = Self(0);

    pub fn iter(self) -> impl Iterator<Item = &'static str> {
        Self::NAMES
            .into_iter()
            .enumerate()
            .filter(move |(i, _)| self.0 & (1 << i) != 0)
            .map(|(_, name)| name)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "none" {
            return Some(Self::NONE);
        }
        let mut bits = 0u32;
        for word in text.split_whitespace() {
            let i = Self::NAMES.iter().position(|name| *name == word)?;
            if bits & (1 << i) != 0 {
                return None;
            }
            bits |= 1 << i;
        }
        (bits != 0).then_some(Self(bits))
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

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttrArgs {
    pub l: Token!["("],
    pub args: Sep<AnyAttrArg, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyAttrArg {
    String(Id<StringLit>),
    Backtick(Id<BacktickString>),
    Jinja(Id<JinjaArg>),
    Unquoted(Id<Name>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JinjaArg {
    pub l1: Token!["{"],
    pub l2: Token!["{"],
    pub tokens: TokenRange,
    pub r1: Result<Token!["}"], Missing>,
    pub r2: Result<Token!["}"], Missing>,
}
