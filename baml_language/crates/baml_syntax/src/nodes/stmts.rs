use super::{AnyExpr, AnyPattern, Block, GenericParamBounds, Name, TestDef};
use crate::{
    AnyNode, Node, Walk,
    ops::AssignOpTok,
    tree::{Bogus, Id, Missing},
};

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyStmt {
    Let(Id<LetStmt>),
    TypeBinding(Id<TypeBindingStmt>),
    Expr(Id<ExprStmt>),
    Assign(Id<AssignStmt>),
    Empty(Id<EmptyStmt>),
    Defer(Id<DeferStmt>),
    While(Id<WhileStmt>),
    WhileLet(Id<WhileLetStmt>),
    For(Id<ForStmt>),
    Test(Id<TestDef>),
    Header(Id<HeaderStmt>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExprStmt {
    pub expr: AnyExpr,
    pub semi: Option<Token![";"]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AssignStmt {
    pub target: AnyExpr,
    pub op: AssignOpTok,
    pub value: Result<AnyExpr, Missing>,
    pub semi: Option<Token![";"]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EmptyStmt {
    pub semi: Token![";"],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LetStmt {
    pub introducer: Token![LetIntroducer],
    pub pattern: Result<AnyPattern, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub init: Result<AnyExpr, Missing>,
    pub else_branch: Option<LetElse>,
    pub semi: Option<Token![";"]>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LetElse {
    pub kw: Token!["else"],
    pub block: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeBindingStmt {
    pub let_kw: Token!["let"],
    pub type_kw: Token!["type"],
    pub name: Result<Id<Name>, Missing>,
    pub bounds: Option<Id<GenericParamBounds>>,
    pub eq: Result<Token!["="], Missing>,
    pub init: Result<AnyExpr, Missing>,
    pub else_branch: Option<LetElse>,
    pub semi: Option<Token![";"]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeferStmt {
    pub kw: Token!["defer"],
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WhileStmt {
    pub kw: Token!["while"],
    pub cond: Result<AnyExpr, Missing>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WhileLetStmt {
    pub kw: Token!["while"],
    pub introducer: Token![LetIntroducer],
    pub pattern: Result<AnyPattern, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub scrutinee: Result<AnyExpr, Missing>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForStmt {
    pub kw: Token!["for"],
    pub header: Result<AnyForHeader, Missing>,
    pub body: Result<Id<Block>, Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyForHeader {
    In(Id<ForInHeader>),
    ParenIn(Id<ParenForInHeader>),
    CStyle(Id<CForHeader>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForInHeader {
    pub introducer: Token![LetIntroducer],
    pub pattern: Result<AnyPattern, Missing>,
    pub in_kw: Result<Token!["in"], Missing>,
    pub iter: Result<AnyExpr, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParenForInHeader {
    pub l: Token!["("],
    pub header: Id<ForInHeader>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CForHeader {
    pub l: Result<Token!["("], Missing>,
    pub init: Option<AnyForInit>,
    pub semi1: Result<Token![";"], Missing>,
    pub cond: Option<AnyExpr>,
    pub semi2: Result<Token![";"], Missing>,
    pub step: Option<AnyForStep>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyForInit {
    Let(Id<LetStmt>),
    Expr(AnyExpr),
    Bogus(Id<Bogus>),
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyForStep {
    Assign(Id<AssignStmt>),
    Expr(AnyExpr),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeaderStmt {
    pub token: Token![HeaderComment],
}
