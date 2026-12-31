use super::{AnyType, Name, PathType, TypeAscription};
use crate::{
    AnyNode, Node, Walk,
    token::punct,
    tree::{Bogus, Id, List1, Missing, Sep},
};

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyPattern {
    Binding(Id<BindingPattern>),
    Wildcard(Id<WildcardPattern>),
    Destructure(Id<DestructurePattern>),
    Array(Id<ArrayPattern>),
    Type(Id<TypePattern>),
    Paren(Id<ParenPattern>),
    Tuple(Id<TuplePattern>),
    Union(Id<UnionPattern>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingPattern {
    pub introducer: Option<Token![BindingWord]>,
    /// Under a `borrow`: this name may change what it borrows.
    pub mutable: Option<Token![Mut]>,
    pub name: Id<Name>,
    pub ascription: Option<PatternAscription>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternAscription {
    pub colon: Token![":"],
    pub pattern: Result<AnyPattern, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WildcardPattern {
    pub introducer: Option<Token![BindingWord]>,
    pub underscore: Token!["_"],
    pub ascription: Option<PatternAscription>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DestructurePattern {
    pub introducer: Option<Token![BindingWord]>,
    pub path: Id<PathType>,
    pub l: Token!["{"],
    pub fields: Sep<Id<FieldPattern>, punct::Comma>,
    pub r: Result<Token!["}"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FieldPattern {
    /// As in [`BindingPattern`], when the field's name is the new name.
    pub mutable: Option<Token![Mut]>,
    pub name: Id<Name>,
    pub sub: Option<PatternAscription>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayPattern {
    pub introducer: Option<Token![BindingWord]>,
    pub l: Token!["["],
    pub elements: Sep<AnyArrayPatternElement, punct::Comma>,
    pub r: Result<Token!["]"], Missing>,
    pub ascription: Option<Id<TypeAscription>>,
}

#[derive(AnyNode, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnyArrayPatternElement {
    Pattern(AnyPattern),
    Rest(Id<RestPattern>),
    Bogus(Id<Bogus>),
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RestPattern {
    pub dots: Token![".."],
    pub pattern: Option<AnyPattern>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypePattern {
    pub ty: AnyType,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParenPattern {
    pub introducer: Option<Token![BindingWord]>,
    pub l: Token!["("],
    pub inner: Result<AnyPattern, Missing>,
    pub r: Result<Token![")"], Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnionPattern {
    pub first: AnyPattern,
    pub arms: List1<PatternArm>,
}

#[derive(Walk, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternArm {
    pub pipe: Token!["|"],
    pub pattern: Result<AnyPattern, Missing>,
}

#[derive(Node, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TuplePattern {
    pub introducer: Option<Token![BindingWord]>,
    pub l: Token!["("],
    pub elements: Sep<AnyPattern, punct::Comma>,
    pub r: Result<Token![")"], Missing>,
}
