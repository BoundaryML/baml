use super::{AnyExpr, AnyPattern, BindingCond, Block, GenericParamBounds, Name, TestDef};
use crate::{
    AnyNode, Node, Walk,
    ops::AssignOpTok,
    tree::{Bogus, Id, Missing},
};

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyStmt {
    Binding(Id<BindingStmt>),
    TypeBinding(Id<TypeBindingStmt>),
    Expr(Id<ExprStmt>),
    Assign(Id<AssignStmt>),
    Empty(Id<EmptyStmt>),
    Defer(Id<DeferStmt>),
    Drop(Id<DropStmt>),
    While(Id<WhileStmt>),
    WhileBinding(Id<WhileBindingStmt>),
    For(Id<ForStmt>),
    Test(Id<TestDef>),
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

/// `drop x;`
#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DropStmt {
    pub kw: Token![Drop],
    pub place: Result<AnyExpr, Missing>,
    pub semi: Option<Token![";"]>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingStmt {
    pub introducer: Token![BindingWord],
    pub pattern: Result<AnyPattern, Missing>,
    pub eq: Result<Token!["="], Missing>,
    pub init: Result<AnyExpr, Missing>,
    pub else_branch: Option<BindingElse>,
    pub semi: Option<Token![";"]>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingElse {
    pub kw: Token!["else"],
    pub block: Result<Id<Block>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeBindingStmt {
    pub kw: Token!["type"],
    pub name: Result<Id<Name>, Missing>,
    pub bounds: Option<Id<GenericParamBounds>>,
    pub eq: Result<Token!["="], Missing>,
    pub init: Result<AnyExpr, Missing>,
    pub else_branch: Option<BindingElse>,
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
pub struct WhileBindingStmt {
    pub kw: Token!["while"],
    pub cond: BindingCond,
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
    pub introducer: Token![BindingWord],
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
    Binding(Id<BindingStmt>),
    Expr(AnyExpr),
    Bogus(Id<Bogus>),
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyForStep {
    Assign(Id<AssignStmt>),
    Expr(AnyExpr),
    Bogus(Id<Bogus>),
}
