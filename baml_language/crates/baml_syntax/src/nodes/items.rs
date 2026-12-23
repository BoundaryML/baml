//! Items, declarations, parameters, generics and attributes.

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
    /// A top-level `let`/`const` global, with its docs.
    Let(Id<LetItem>),
    /// A top-level `let type` parses here and is rejected by lowering.
    TypeBinding(Id<TypeBindingStmt>),
    Test(Id<TestDef>),
    Removed(Id<RemovedItem>),
    Bogus(Id<Bogus>),
}

/// A file-scope `let`/`const` binding: the statement, documented. (In a body
/// the statement stands alone; a `///` line there is an error.)
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LetItem {
    pub docs: List<AnyDoc>,
    pub stmt: Id<LetStmt>,
}

// ---------------------------------------------------------------------------
// Functions
// ---------------------------------------------------------------------------

/// `function name<G>(params) -> R throws E { body }`. Also a class method,
/// an interface default method, and an implements-block method.
///
/// `rust function name(params) -> R throws E`,
/// `rust "<crate>" function name(params) -> R throws E`, and
/// `builtin function …` have no body (`body` is `None`). Every other function
/// has one, so its `body` is `Some`, missing or not.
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

/// `-> T` (or `=> T`, accepted in its place).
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

/// `{ client: …  prompt: …  tools: … }`, in any order (duplicates are a
/// lowering diagnostic).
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

// ---------------------------------------------------------------------------
// Classes, enums, interfaces, implementations
// ---------------------------------------------------------------------------

/// `class Name<G> { members }`, `rust class Name<G> { members }`, or
/// `rust "<crate>" class Name<G> { members }`: a rust class, whose state is a
/// Rust value.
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

/// `name: T @attr…,` — the colon may be omitted (`name T`), and the member
/// owns its separator.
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

/// A required method: a signature without a body.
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

/// `type Item extends Bound = Default,` declared in an interface: bound and
/// default both optional.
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

/// `type Item = T,` defined in an implementation: the binding is required.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssocTypeDef {
    pub docs: List<AnyDoc>,
    pub kw: Token!["type"],
    pub name: Result<Id<Name>, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub ty: Result<AnyType, Missing>,
    pub sep: Option<Token![MemberSep]>,
}

/// `implements I { … }` inside a class.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImplementsBlock {
    pub docs: List<AnyDoc>,
    pub kw: Token![ImplementsKw],
    pub target: Result<AnyType, Missing>,
    pub l: Result<Token!["{"], Missing>,
    pub members: List<AnyImplMember>,
    pub r: Result<Token!["}"], Missing>,
}

/// `implements<G> I for T { … }` at the top level.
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

/// `interface_field as class_field,`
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

/// `test "name" with … { … }` / `testset …` — also a statement inside a
/// testset's block.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TestDef {
    pub docs: List<AnyDoc>,
    pub kw: Token![TestKw],
    pub name: Result<AnyExpr, Missing>,
    pub with: Option<Id<WithClause>>,
    pub body: Result<Id<Block>, Missing>,
}

/// `with a, b` — on tests, testsets and `spawn`.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WithClause {
    pub kw: Token!["with"],
    pub items: Sep<AnyExpr, punct::Comma>,
}

/// A removed item form (`retry_policy`,
/// `template_string`, `generator`, `type_builder`, `dynamic class`, a legacy
/// `test X { functions … }`). Kept as token ranges so its diagnostic can point
/// at it and name it; it lowers to nothing. `head` is what sits between the
/// keyword and the name (the `class` of `dynamic class`), usually
/// empty; `body` is everything after the name.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RemovedItem {
    pub kw: Token![RemovedKw],
    pub head: TokenRange,
    pub name: Option<Id<Name>>,
    pub body: TokenRange,
}

// ---------------------------------------------------------------------------
// Generics, parameters
// ---------------------------------------------------------------------------

/// Declaration-site `<T, U extends I>`.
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

/// `extends A & B` — on a generic parameter or a `let type` binding.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericParamBounds {
    pub kw: Token!["extends"],
    pub first: Result<AnyType, Missing>,
    /// `& T` any number of times; a trailing `&` is an arm whose type is
    /// missing.
    pub rest: List<BoundArm>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoundArm {
    pub and: Token!["&"],
    pub ty: Result<AnyType, Missing>,
}

/// Expression-side `foo<T, U>`.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericArgs {
    pub l: Token!["<"],
    pub args: Sep<AnyType, punct::Comma>,
    pub r: Result<Token![">"], Missing>,
}

/// Type-side `Foo<T, Item = U>`.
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

/// `Item = int` inside type arguments.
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

/// `name: T = default`. `self` has no type. A parameter written as a bare
/// type keeps the type and misses the name.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Param {
    pub name: Result<Id<Name>, Missing>,
    pub ascription: Option<Id<TypeAscription>>,
    pub default: Option<Id<DefaultValue>>,
}

/// `: T` — the colon may be omitted where the grammar allows `name T`.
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

// ---------------------------------------------------------------------------
// Attributes
// ---------------------------------------------------------------------------

/// `@name(args)` on a field or variant.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attribute {
    pub at: Token!["@"],
    pub path: Result<Id<DottedName>, Missing>,
    pub args: Option<Id<AttrArgs>>,
}

/// `@@name(args)` on a declaration — before it, or inside its body as a
/// member (the two spellings are the same attribute).
/// `@@name(args)`: an attribute of the declaration whose body it is written
/// in — a class, enum or interface. There is no other position for one.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockAttr {
    pub at: Token!["@@"],
    pub path: Result<Id<DottedName>, Missing>,
    pub args: Option<Id<AttrArgs>>,
}

/// What precedes a declaration that takes `@@attrs`, in source order: its
/// attributes, its `///` doc lines and its `//baml:` directives. A `///` or
/// `//baml:` line is syntax the declaration owns, as in Rust, where `///` is
/// an attribute; one that precedes no declaration is an error.
#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyDoc {
    Doc(Id<DocLine>),
    Directive(Id<Directive>),
    Header(Id<HeaderLine>),
    Bogus(Id<Bogus>),
}

/// A `//#` header line directly above a function: the function's title,
/// which the control-flow visualizer labels its node with. A function takes
/// one; above any other declaration, or twice, it is an error (in a block it
/// is a statement instead, see `HeaderStmt`).
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeaderLine {
    pub token: Token![HeaderComment],
}

/// One `///` line of a declaration's documentation. Its text is the token's
/// text after the `///`, with one optional leading space; the lines of a
/// declaration join with `\n`.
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

/// Which directive a [`Directive`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectiveKind {
    /// `//baml:tagged_string`
    TaggedString,
    /// `//baml:trace_passthrough`
    TracePassthrough,
    /// `//baml:in_class_only`
    InClassOnly,
    /// `//baml:effects Tag Tag…` or `//baml:effects none`: what an IO
    /// `rust function` does outside the engine (BEP-91).
    Effects(EffectTags),
    /// `//baml:dispatches method…` or `//baml:dispatches none`: the interface
    /// methods an async GC `rust function` calls on the values it is handed
    /// (BEP-91).
    Dispatches(DispatchMethods),
    /// `//baml:trust_me_bro`: inline MIR body function (non-suspending).
    TrustMeBro,
    /// `//baml:trust_me_bro(suspend)`: inline MIR body function invoking a suspending op.
    TrustMeBroSuspend,
    /// `//rust:async`: the Rust method of a rust function is async and may
    /// suspend the task.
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
    /// The directive a `//baml:<name>` or `//rust:<name>` comment names, if
    /// any.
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

    /// Whether this is a `//rust:` directive, which applies only to a rust
    /// function.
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

    /// The hook a trace value names: `=a.b.c`, each segment an identifier.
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

/// What a builtin does outside the engine (BEP-91). A tag records what a
/// call does, not why a consumer cares; each consumer maps tags to its own
/// question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectTag {
    /// Reads files or directory listings.
    FsRead,
    /// Creates, changes, or removes files.
    FsWrite,
    /// Takes a named lock other tasks or processes can see.
    Lock,
    /// Sends or receives over the network, including LLM calls.
    Net,
    /// Starts, signals, or exits a process, or calls into the host.
    Process,
    /// Reads input that can change with no source change: environment
    /// variables, argv, standard input.
    Env,
    /// Reads the current time or time zone.
    Clock,
    /// Reads randomness.
    Random,
    /// Writes to standard output or standard error.
    Console,
    /// Yields to the scheduler.
    Suspend,
    /// Calls a `$rust_io_function`, which yields a sysop to the host. A fact
    /// of how a builtin is implemented, not of what it does: the compiler adds
    /// it to every IO builtin, and it cannot be written. It is what makes a
    /// call fatal in `$init` (E0163), where there is no host turn to yield to.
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

/// A set of [`EffectTag`]s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EffectTags(u16);

impl EffectTags {
    pub const NONE: Self = Self(0);
    /// Everything that reaches outside the engine: every tag but `Suspend`
    /// and `RustIo`, which say how a call runs, not what it touches.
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

    /// Raw bitmask representation for compact wire serialization (`.bmeta`).
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Reconstruct from a raw wire bitmask, masking out any unknown bits.
    pub const fn from_bits_truncate(bits: u16) -> Self {
        const ALL_MASK: u16 = (1 << EffectTag::ALL.len()) - 1;
        Self(bits & ALL_MASK)
    }

    pub fn iter(self) -> impl Iterator<Item = EffectTag> {
        EffectTag::ALL.into_iter().filter(move |t| self.has(*t))
    }

    /// `none`, or tag names separated by spaces, each once. `RustIo` is the
    /// compiler's to add, so it is not a name here.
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

/// The interface methods a native function can call back into BAML for, on
/// the values it is handed: structural dispatch (hashing a map key, sorting,
/// serializing) and the operator drivers.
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

    /// The methods, by name.
    pub fn iter(self) -> impl Iterator<Item = &'static str> {
        Self::NAMES
            .into_iter()
            .enumerate()
            .filter(move |(i, _)| self.0 & (1 << i) != 0)
            .map(|(_, name)| name)
    }

    /// `none`, or method names separated by spaces, each once.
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

/// The kind is the parser's reading of the token, not a part of the tree.
impl<A> crate::tree::Walk<A> for DirectiveKind {
    fn walk(&self, _arena: &A, _field: &'static str, _visitor: &mut dyn crate::tree::Visitor) {}
}

/// `a.b.c` where only names are allowed (attribute paths, object keys).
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
    /// A bare word: `@alias(foo)`.
    Unquoted(Id<Name>),
    Bogus(Id<Bogus>),
}

/// `{{ … }}` — a Jinja expression argument, kept as unparsed tokens.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JinjaArg {
    pub l1: Token!["{"],
    pub l2: Token!["{"],
    pub tokens: TokenRange,
    pub r1: Result<Token!["}"], Missing>,
    pub r2: Result<Token!["}"], Missing>,
}
