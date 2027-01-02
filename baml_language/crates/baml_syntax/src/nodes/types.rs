use super::{BacktickString, LendsClause, Name, PathSegment, ThrowsClause, TypeArgs};
use crate::{
    AnyNode, Node, Walk,
    token::punct,
    tree::{Bogus, Id, List, List1, Missing, Sep},
};

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyType {
    Path(Id<PathType>),
    Literal(Id<LiteralType>),
    Paren(Id<ParenType>),
    Tuple(Id<TupleType>),
    Function(Id<FunctionType>),
    Optional(Id<OptionalType>),
    Array(Id<ArrayType>),
    Union(Id<UnionType>),
    Qualified(Id<QualifiedPath>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PathType {
    pub head: Id<Name>,
    pub segments: List<PathSegment>,
    pub args: Option<Id<TypeArgs>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiteralType {
    pub minus: Option<Token!["-"]>,
    pub value: AnyLiteralTypeValue,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyLiteralTypeValue {
    Scalar(Token![LiteralTypeToken]),
    Backtick(Id<BacktickString>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParenType {
    pub l: Token!["("],
    pub inner: Result<AnyType, Missing>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionType {
    pub modifier: Option<Token![FnTypeModifier]>,
    pub l: Token!["("],
    pub params: Sep<Id<FunctionTypeParam>, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
    pub arrow: Token!["->"],
    pub ret: Result<AnyType, Missing>,
    pub lends: Option<Id<LendsClause>>,
    pub throws: Option<Id<ThrowsClause>>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionTypeParam {
    pub modifier: Option<Token![ParamOwnershipKw]>,
    pub name: Option<FunctionTypeParamName>,
    pub ty: Result<AnyType, Missing>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionTypeParamName {
    pub name: Id<Name>,
    pub question: Option<Token!["?"]>,
    pub colon: Token![":"],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OptionalType {
    pub inner: AnyType,
    pub q: Token!["?"],
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayType {
    pub inner: AnyType,
    pub l: Token!["["],
    pub r: Result<Token!["]"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnionType {
    pub first: AnyType,
    pub arms: List1<UnionArm>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnionArm {
    pub pipe: Token!["|"],
    pub ty: Result<AnyType, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QualifiedPath {
    pub l: Token!["("],
    pub base: AnyType,
    pub as_kw: Token!["as"],
    pub iface: Result<AnyType, Missing>,
    pub r: Result<Token![")"], Missing>,
    pub dot: Result<Token!["."], Missing>,
    pub member: Result<Id<Name>, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TupleType {
    pub l: Token!["("],
    pub elements: Sep<AnyType, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
}
