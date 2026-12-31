use super::{
    AnyPattern, AnyStmt, AnyType, BacktickString, CaptureList, DottedName, FileTree, GenericArgs,
    LendsClause, ParamList, QualifiedPath, ThrowsClause, TypeAscription, WithClause,
};
use crate::{
    AnyNode, Node, Walk,
    ops::BinaryOpTok,
    token::{TokenIdx, TokenKind, punct},
    tree::{Bogus, Id, List, List1, Missing, Sep},
};

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyExpr {
    Path(Id<PathExpr>),
    GenericApply(Id<GenericApplyExpr>),
    Literal(Id<LiteralExpr>),
    SiteToken(Id<SiteTokenExpr>),
    String(Id<StringLit>),
    Backtick(Id<BacktickString>),
    FieldAccess(Id<FieldAccessExpr>),
    OptionalFieldAccess(Id<OptionalFieldAccessExpr>),
    Upcast(Id<UpcastExpr>),
    QualifiedPath(Id<QualifiedPath>),
    EnvAccess(Id<EnvAccessExpr>),
    Call(Id<CallExpr>),
    OptionalCall(Id<OptionalCallExpr>),
    Index(Id<IndexExpr>),
    OptionalIndex(Id<OptionalIndexExpr>),
    TaggedTemplate(Id<TaggedTemplateExpr>),
    Binary(Id<BinaryExpr>),
    Is(Id<IsExpr>),
    Unary(Id<UnaryExpr>),
    Await(Id<AwaitExpr>),
    Held(Id<HeldExpr>),
    BindingLifetime(Id<BindingLifetimeExpr>),
    Spawn(Id<SpawnExpr>),
    Catch(Id<CatchExpr>),
    Throw(Id<ThrowExpr>),
    Return(Id<ReturnExpr>),
    Lend(Id<LendExpr>),
    Break(Id<BreakExpr>),
    Continue(Id<ContinueExpr>),
    Paren(Id<ParenExpr>),
    Tuple(Id<TupleExpr>),
    TupleField(Id<TupleFieldExpr>),
    Block(Id<Block>),
    If(Id<IfExpr>),
    IfBinding(Id<IfBindingExpr>),
    Match(Id<MatchExpr>),
    Lambda(Id<LambdaExpr>),
    Quote(Id<QuoteExpr>),
    Scope(Id<ScopeExpr>),
    Array(Id<ArrayLiteral>),
    Map(Id<MapLiteral>),
    Object(Id<ObjectLiteral>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Name {
    pub token: Token![NameToken],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PathExpr {
    pub head: Id<Name>,
    pub segments: List<PathSegment>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PathSegment {
    pub dot: Token!["."],
    pub name: Result<Id<Name>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenericApplyExpr {
    pub base: AnyExpr,
    pub args: Id<GenericArgs>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiteralExpr {
    pub token: Token![LiteralExprToken],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SiteTokenExpr {
    pub token: Token![SiteToken],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StringLit {
    pub token: Token![StringToken],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FieldAccessExpr {
    pub base: AnyExpr,
    pub dot: Token![MemberDot],
    pub name: Result<Id<Name>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OptionalFieldAccessExpr {
    pub base: AnyExpr,
    pub qdot: Token!["?."],
    pub name: Result<Id<Name>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UpcastExpr {
    pub base: AnyExpr,
    pub dot: Token!["."],
    pub upcast_kw: Token!["upcast"],
    pub args: Result<Id<GenericArgs>, Missing>,
    pub call: Option<Id<ArgList>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnvAccessExpr {
    pub env: Token!["env"],
    pub dot: Token!["."],
    pub name: Result<Id<Name>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallExpr {
    pub callee: AnyExpr,
    pub args: Id<ArgList>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArgList {
    pub l: Token!["("],
    pub args: Sep<Id<Arg>, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Arg {
    pub label: Option<ArgLabel>,
    pub value: Result<AnyExpr, Missing>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArgLabel {
    pub name: Id<Name>,
    pub eq: Token!["="],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OptionalCallExpr {
    pub callee: AnyExpr,
    pub qdot: Token!["?."],
    pub args: Id<ArgList>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IndexExpr {
    pub base: AnyExpr,
    pub l: Token!["["],
    pub index: Result<AnyExpr, Missing>,
    pub r: Result<Token!["]"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OptionalIndexExpr {
    pub base: AnyExpr,
    pub qdot: Token!["?."],
    pub l: Token!["["],
    pub index: Result<AnyExpr, Missing>,
    pub r: Result<Token!["]"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaggedTemplateExpr {
    pub tag: AnyExpr,
    pub template: Id<BacktickString>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BinaryExpr {
    pub lhs: AnyExpr,
    pub op: BinaryOpTok,
    pub rhs: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IsExpr {
    pub expr: AnyExpr,
    pub is_kw: Token!["is"],
    pub pattern: Result<AnyPattern, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnaryExpr {
    pub op: Token![UnaryOpToken],
    pub operand: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AwaitExpr {
    pub kw: Token!["await"],
    pub operand: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpawnExpr {
    pub kw: Token!["spawn"],
    pub name: Option<AnyExpr>,
    pub with: Option<Id<WithClause>>,
    pub captures: Option<Id<CaptureList>>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CatchExpr {
    pub body: AnyExpr,
    pub clauses: List1<Id<CatchClause>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CatchClause {
    pub kw: Token![CatchKw],
    pub l: Result<Token!["("], Missing>,
    pub binding: Result<Id<Name>, Missing>,
    pub trace: Option<TraceBinding>,
    pub r: Result<Token![")"], Missing>,
    pub lbrace: Result<Token!["{"], Missing>,
    pub arms: List<Id<CatchArm>>,
    pub rbrace: Result<Token!["}"], Missing>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TraceBinding {
    pub comma: Token![","],
    pub name: Result<Id<Name>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CatchArm {
    pub pattern: Result<AnyPattern, Missing>,
    pub arrow: Result<Token!["=>"], Missing>,
    pub body: Result<AnyExpr, Missing>,
    pub comma: Option<Token![","]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThrowExpr {
    pub kw: Token!["throw"],
    pub payload: Result<AnyExpr, Missing>,
}

/// `own item`, `mut prices`: a value that a call or a literal takes or changes.
/// Only an argument, or a value in an object, a list or a map.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeldExpr {
    pub word: Token![HoldWord],
    pub value: Result<AnyExpr, Missing>,
}

/// `binding_lifetime cart.items`
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingLifetimeExpr {
    pub kw: Token![BindingLifetime],
    pub place: Result<AnyExpr, Missing>,
}

/// `lend cart.items[0]`: ends the function, like `return`.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LendExpr {
    pub kw: Token![Lend],
    pub value: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReturnExpr {
    pub kw: Token!["return"],
    pub value: Option<AnyExpr>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BreakExpr {
    pub kw: Token!["break"],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContinueExpr {
    pub kw: Token!["continue"],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParenExpr {
    pub l: Token!["("],
    pub inner: Result<AnyExpr, Missing>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Block {
    pub l: Token!["{"],
    pub stmts: List<AnyStmt>,
    pub tail: Option<AnyExpr>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IfExpr {
    pub kw: Token!["if"],
    pub cond: Result<AnyExpr, Missing>,
    pub then_branch: Result<Id<Block>, Missing>,
    pub else_branch: Option<ElseBranch>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ElseBranch {
    pub kw: Token!["else"],
    pub body: Result<AnyElse, Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyElse {
    Block(Id<Block>),
    If(Id<IfExpr>),
    IfBinding(Id<IfBindingExpr>),
    Bogus(Id<Bogus>),
}

/// `own [a] = xs` or `(own [a] = xs)`, after an `if` or a `while`.
#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingCond {
    pub l: Option<Token!["("]>,
    pub introducer: Token![BindingWord],
    pub pattern: Result<AnyPattern, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub scrutinee: Result<AnyExpr, Missing>,
    pub r: Option<Result<Token![")"], Missing>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IfBindingExpr {
    pub kw: Token!["if"],
    pub cond: BindingCond,
    pub then_branch: Result<Id<Block>, Missing>,
    pub else_branch: Option<ElseBranch>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchExpr {
    pub kw: Token!["match"],
    pub scrutinee: Result<AnyMatchScrutinee, Missing>,
    pub l: Result<Token!["{"], Missing>,
    pub arms: List<Id<MatchArm>>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyMatchScrutinee {
    Paren(Id<MatchParen>),
    Bare(AnyExpr),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchParen {
    pub l: Token!["("],
    pub expr: Result<AnyExpr, Missing>,
    pub ascription: Option<Id<TypeAscription>>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchArm {
    pub pattern: Result<AnyPattern, Missing>,
    pub guard: Option<MatchGuard>,
    pub arrow: Result<Token!["=>"], Missing>,
    pub body: Result<AnyExpr, Missing>,
    pub comma: Option<Token![","]>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchGuard {
    pub kw: Token!["if"],
    pub cond: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LambdaExpr {
    pub rejected_generics: Option<Id<Bogus>>,
    pub params: Id<ParamList>,
    pub arrow: Result<Token![AnyArrow], Missing>,
    pub ret: Option<AnyType>,
    pub lends: Option<Id<LendsClause>>,
    pub throws: Option<Id<ThrowsClause>>,
    pub captures: Option<Id<CaptureList>>,
    pub body: Result<Id<Block>, Missing>,
}

/// `quote { … }`: the code in the braces as a value. A name in it that starts
/// with `$` is a splice: the variable of that name, put into the code.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QuoteExpr {
    pub kw: Token!["quote"],
    pub body: Id<Block>,
}

/// `scope { … }`: a block that ends only when every task spawned in it has.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScopeExpr {
    pub kw: Token![Scope],
    pub body: Id<Block>,
}

impl QuoteExpr {
    /// The `$name` of each splice, in order.
    pub fn splices<'t>(&self, tree: &'t FileTree) -> impl Iterator<Item = TokenIdx> + use<'t> {
        let tokens = tree.tokens();
        let body = tree.get(self.body);
        // Without its `}`, where the code ends is not known.
        let end = body.r.map_or(body.l.idx, |r| r.idx);
        (body.l.idx.0..end.0).map(TokenIdx).filter(move |token| {
            tokens.kind(*token) == TokenKind::Word && tree.token_text(*token).starts_with('$') && {
                // `f($trace = t)` has the label of an argument that every call takes.
                let is_label = tree.token_text(*token) == "$trace"
                    && tokens
                        .next_significant(*token)
                        .is_some_and(|next| tokens.kind(next) == TokenKind::Equals)
                    && tokens.prev_significant(*token).is_some_and(|before| {
                        matches!(tokens.kind(before), TokenKind::LParen | TokenKind::Comma)
                    });
                !is_label
            }
        })
    }
}

/// `[a, b, ...rest]` — commas between elements are optional.
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayLiteral {
    pub l: Token!["["],
    pub elements: List<ArrayElement>,
    pub r: Result<Token!["]"], Missing>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayElement {
    pub value: AnyArrayElement,
    pub comma: Option<Token![","]>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyArrayElement {
    Expr(AnyExpr),
    Spread(Id<SpreadElement>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapLiteral {
    pub map_kw: Option<Token!["map"]>,
    pub l: Token!["{"],
    pub entries: List<AnyMapMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyMapMember {
    Entry(Id<MapEntry>),
    Spread(Id<SpreadElement>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapEntry {
    pub key: AnyExpr,
    pub colon: Result<Token![":"], Missing>,
    pub value: Result<AnyExpr, Missing>,
    pub comma: Option<Token![","]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjectLiteral {
    pub ctor: AnyObjectCtor,
    pub l: Token!["{"],
    pub members: List<AnyObjectMember>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyObjectCtor {
    Path(Id<PathExpr>),
    Generic(Id<GenericApplyExpr>),
    Bogus(Id<Bogus>),
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyObjectMember {
    Field(Id<ObjectField>),
    Spread(Id<SpreadElement>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjectField {
    pub key: AnyObjectKey,
    pub value: Option<FieldValue>,
    pub comma: Option<Token![","]>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyObjectKey {
    Name(Id<DottedName>),
    Bogus(Id<Bogus>),
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FieldValue {
    pub colon: Token![":"],
    pub value: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpreadElement {
    pub dots: Token!["..."],
    pub value: Result<AnyExpr, Missing>,
    pub comma: Option<Token![","]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TupleExpr {
    pub l: Token!["("],
    pub elements: Sep<AnyExpr, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TupleFieldExpr {
    pub base: AnyExpr,
    pub dot: Token![TupleDot],
    pub slot: Token![LiteralExprToken],
}
