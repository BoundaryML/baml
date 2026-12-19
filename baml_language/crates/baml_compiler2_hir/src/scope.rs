use std::ops::Range;

use baml_base::{Name, SourceFile};
use text_size::TextRange;

use crate::ids::{
    ClassMarker, EnumMarker, FunctionMarker, ImplMarker, InterfaceMarker, LetMarker, LocalItemId,
    TypeAliasMarker,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileScopeId(u32);

impl FileScopeId {
    pub const ROOT: FileScopeId = FileScopeId(0);

    pub fn new(index: u32) -> Self {
        Self(index)
    }

    pub fn index(self) -> u32 {
        self.0
    }

    #[must_use]
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[salsa::tracked]
pub struct ScopeId<'db> {
    #[returns(clone)]
    pub file: SourceFile,
    #[returns(clone)]
    pub file_scope_id: FileScopeId,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ScopeKind {
    Project,
    Package,
    Namespace,
    File,
    Class,
    Enum,
    Function,
    TypeAlias,
    Block,
    Lambda,
    MatchArm,
    CatchClause,
    CatchArm,
    Let,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemScopeOwner {
    Function(LocalItemId<FunctionMarker>),
    Class(LocalItemId<ClassMarker>),
    Enum(LocalItemId<EnumMarker>),
    Interface(LocalItemId<InterfaceMarker>),
    TypeAlias(LocalItemId<TypeAliasMarker>),
    Let(LocalItemId<LetMarker>),
    Impl(LocalItemId<ImplMarker>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub parent: Option<FileScopeId>,
    pub kind: ScopeKind,
    pub name: Option<Name>,
    pub owner: Option<ItemScopeOwner>,
    pub range: TextRange,
    pub descendants: Range<FileScopeId>,
    pub is_template_body: bool,
}
