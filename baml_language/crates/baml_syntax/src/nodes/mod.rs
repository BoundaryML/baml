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
        SourceFile, FunctionDef, ReturnType, ThrowsClause, LlmBody, ClientField, PromptField, ToolsField,
        ClassDef, Field, EnumDef, EnumVariant, InterfaceDef, RequiresClause, MethodSig, AssocTypeDecl,
        AssocTypeDef,
        ImplementsBlock, ImplementsFor, InterfaceFieldLink, TypeAliasDef, TestDef,
        WithClause, RemovedItem,
        GenericParamList, GenericParam, GenericParamBounds, GenericArgs, TypeArgs, AssocTypeBinding,
        ParamList, Param, TypeAscription, DefaultValue,
        Attribute, BlockAttr, DottedName, AttrArgs, JinjaArg,
        PathType, LiteralType, ParenType, TupleType, FunctionType, FunctionTypeParam, OptionalType, ArrayType,
        UnionType, QualifiedPath,
        BindingPattern, WildcardPattern, DestructurePattern, FieldPattern, ArrayPattern, RestPattern,
        TypePattern, ParenPattern, TuplePattern, UnionPattern,
        TupleExpr, TupleFieldExpr, Name, PathExpr, GenericApplyExpr, LiteralExpr, StringLit, FieldAccessExpr, OptionalFieldAccessExpr,
        UpcastExpr, SpecExpr, EnvAccessExpr, CallExpr, ArgList, Arg, OptionalCallExpr, IndexExpr,
        OptionalIndexExpr, TaggedTemplateExpr, BinaryExpr, IsExpr, UnaryExpr, AwaitExpr, SpawnExpr,
        CatchExpr, CatchClause, CatchArm, ThrowExpr, ReturnExpr, BreakExpr, ContinueExpr, ParenExpr,
        Block, IfExpr, IfLetExpr, MatchExpr, MatchParen, MatchArm, LambdaExpr, ArrayLiteral, MapLiteral,
        MapEntry, ObjectLiteral, ObjectField, SpreadElement,
        ExprStmt, AssignStmt, EmptyStmt, LetStmt, TypeBindingStmt, DeferStmt, WhileStmt, WhileLetStmt, ForStmt,
        ForInHeader, ParenForInHeader, CForHeader, HeaderStmt, DocLine, Directive, HeaderLine, LetItem,
        BacktickString, TemplateInterp, TemplateFor, TemplateForOpen, TemplateIf, TemplateIfOpen,
        TemplateElif, TemplateElse, TemplateEndTag,
        Bogus,
    },
    pools {
        UnionArm, PatternArm, BoundArm,
        AnyItem, AnyLlmField, AnyClassMember, AnyEnumMember, AnyInterfaceMember, AnyImplMember,
        AnyStmt, AnyObjectMember, AnyMapMember, AnyTemplatePart,
        AnyDoc, Id<Attribute>, Id<CatchClause>, Id<CatchArm>, Id<MatchArm>,
        Id<TemplateElif>,
        PathSegment, ArrayElement,
        SepItem<AnyType, punct::Comma>,
        SepItem<AnyTypeArg, punct::Comma>,
        SepItem<Id<GenericParam>, punct::Comma>,
        SepItem<Id<Param>, punct::Comma>,
        SepItem<AnyAttrArg, punct::Comma>,
        SepItem<Id<FunctionTypeParam>, punct::Comma>,
        SepItem<Id<FieldPattern>, punct::Comma>,
        SepItem<AnyArrayPatternElement, punct::Comma>,
        SepItem<Id<Arg>, punct::Comma>,
        SepItem<AnyExpr, punct::Comma>,
        SepItem<AnyPattern, punct::Comma>,
    },
}
