//! Every node of the BAML grammar.
//!
//! Field order is source order. A field's type is its grammar position:
//! `Token<…>`/`Id<…>` present, `Result<_, Missing>` required but possibly
//! missing after an error, `Option<_>` optional, `List<_>`/`Sep<_, _>`
//! repeated. `Any*` enums are the alternatives at a position; each has a
//! `Bogus` variant for recovered garbage.
//!
//! Trivia (whitespace, comments) never appear in a node; they stay in the
//! token array between the tokens nodes own. A `///` or `//baml:` line is
//! syntax a declaration owns.

mod exprs;
mod items;
mod patterns;
mod stmts;
mod templates;
mod types;

pub use exprs::*;
pub use items::*;
pub use patterns::*;
pub use stmts::*;
pub use templates::*;
pub use types::*;

pub use crate::tree::Bogus;
use crate::{
    token::punct,
    tree::{Id, SepItem},
};

crate::define_tree! {
    root: SourceFile,
    nodes {
        SourceFile, FunctionDef, ReturnType, LendsClause, LendsEntry, ThrowsClause, GlobalDef,
        ClassDef, Field, EnumDef, EnumVariant, InterfaceDef, RequiresClause, MethodSig, AssocTypeDecl,
        AssocTypeDef,
        ImplementsBlock, ImplementsFor, InterfaceFieldLink, TypeAliasDef, TestDef,
        WithClause,
        GenericParamList, GenericParam, GenericParamBounds, GenericArgs, TypeArgs, AssocTypeBinding,
        ParamList, Param, TypeAscription, DefaultValue,
        Attribute, MacroAttribute, DottedName,
        // types
        PathType, LiteralType, ParenType, TupleType, FunctionType, FunctionTypeParam, OptionalType, ArrayType,
        UnionType, QualifiedPath,
        BindingPattern, WildcardPattern, DestructurePattern, FieldPattern, ArrayPattern, RestPattern,
        TypePattern, ParenPattern, TuplePattern, UnionPattern,
        TupleExpr, TupleFieldExpr, Name, PathExpr, GenericApplyExpr, LiteralExpr, SiteTokenExpr, StringLit, FieldAccessExpr, OptionalFieldAccessExpr,
        UpcastExpr, EnvAccessExpr, CallExpr, ArgList, Arg, OptionalCallExpr, IndexExpr,
        OptionalIndexExpr, TaggedTemplateExpr, BinaryExpr, IsExpr, UnaryExpr, AwaitExpr, SpawnExpr,
        GlobalSpawnExpr, BindingLifetimeExpr, CaptureList, CaptureItem, PassElement,
        CatchExpr, CatchClause, CatchArm, ThrowExpr, ReturnExpr, BreakExpr, ContinueExpr, ParenExpr,
        Block, IfExpr, IfLetExpr, MatchExpr, MatchParen, MatchArm, LambdaExpr, QuoteExpr, ScopeExpr, ArrayLiteral, MapLiteral,
        MapEntry, ObjectLiteral, ObjectField, SpreadElement,
        ExprStmt, AssignStmt, EmptyStmt, LetStmt, DropStmt, LendStmt, TypeBindingStmt, DeferStmt, WhileStmt, WhileLetStmt, ForStmt,
        ForInHeader, ParenForInHeader, CForHeader, DocLine, Directive, LetItem,
        BacktickString, TemplateInterp, TemplateFor, TemplateForOpen, TemplateIf, TemplateIfOpen,
        TemplateElif, TemplateElse, TemplateEndTag,
        Bogus,
    },
    pools {
        UnionArm, PatternArm, BoundArm,
        AnyItem, AnyClassMember, AnyEnumMember, AnyInterfaceMember, AnyImplMember,
        AnyStmt, AnyObjectMember, AnyMapMember, AnyTemplatePart,
        AnyDoc, Id<CatchClause>, Id<CatchArm>, Id<MatchArm>,
        Id<TemplateElif>,
        PathSegment, ArrayElement,
        SepItem<AnyType, punct::Comma>,
        SepItem<AnyTypeArg, punct::Comma>,
        SepItem<Id<GenericParam>, punct::Comma>,
        SepItem<Id<Param>, punct::Comma>,
        SepItem<Id<LendsEntry>, punct::Comma>,
        SepItem<Id<CaptureItem>, punct::Comma>,
        SepItem<Id<FunctionTypeParam>, punct::Comma>,
        SepItem<Id<FieldPattern>, punct::Comma>,
        SepItem<AnyArrayPatternElement, punct::Comma>,
        SepItem<Id<Arg>, punct::Comma>,
        SepItem<AnyExpr, punct::Comma>,
        SepItem<AnyPattern, punct::Comma>,
    },
}
