use super::{
    AnyPattern, AnyStmt, AnyType, BacktickString, BindingIntroducer, DottedName, FileTree,
    GenericArgs, ParamList, QualifiedPath, ThrowsClause, TypeAscription, WithClause,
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
    Spawn(Id<SpawnExpr>),
    GlobalSpawn(Id<GlobalSpawnExpr>),
    BindingLifetime(Id<BindingLifetimeExpr>),
    Catch(Id<CatchExpr>),
    Throw(Id<ThrowExpr>),
    Return(Id<ReturnExpr>),
    Break(Id<BreakExpr>),
    Continue(Id<ContinueExpr>),
    Paren(Id<ParenExpr>),
    Tuple(Id<TupleExpr>),
    TupleField(Id<TupleFieldExpr>),
    Block(Id<Block>),
    If(Id<IfExpr>),
    IfLet(Id<IfLetExpr>),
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
    pub pass: Option<Token![PassModifier]>,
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
pub struct CaptureList {
    pub l: Token!["|"],
    pub items: Sep<Id<CaptureItem>, punct::Comma>,
    pub r: Result<Token!["|"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaptureItem {
    pub modifier: Option<Token![CaptureModifier]>,
    pub path: Id<DottedName>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpawnExpr {
    pub kw: Token!["spawn"],
    pub captures: Option<Id<CaptureList>>,
    pub name: Option<AnyExpr>,
    pub with: Option<Id<WithClause>>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlobalSpawnExpr {
    pub kw: Token![GlobalSpawn],
    pub captures: Option<Id<CaptureList>>,
    pub name: Option<AnyExpr>,
    pub with: Option<Id<WithClause>>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingLifetimeExpr {
    pub kw: Token![BindingLifetime],
    pub operand: Result<AnyExpr, Missing>,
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
    IfLet(Id<IfLetExpr>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IfLetExpr {
    pub kw: Token!["if"],
    pub l: Option<Token!["("]>,
    pub introducer: BindingIntroducer,
    pub pattern: Result<AnyPattern, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub scrutinee: Result<AnyExpr, Missing>,
    pub r: Option<Result<Token![")"], Missing>>,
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
    pub introducer: Option<BindingIntroducer>,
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
    Pass(Id<PassElement>),
    Spread(Id<SpreadElement>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PassElement {
    pub pass: Token![PassModifier],
    pub value: Result<AnyExpr, Missing>,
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
    pub pass: Option<Token![PassModifier]>,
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
    pub pass: Option<Token![PassModifier]>,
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
    pub pass: Option<Token![PassModifier]>,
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
