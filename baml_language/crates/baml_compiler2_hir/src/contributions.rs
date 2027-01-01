use baml_base::{Name, SourceFile};
use text_size::TextRange;

use crate::loc::{ClassLoc, EnumLoc, FunctionLoc, InterfaceLoc, LetLoc, TypeAliasLoc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefinitionKind {
    Class,
    Enum,
    Interface,
    TypeAlias,
    Function,
    Let,

    Field,
    AssociatedType,
    Method,
    Variant,
    Binding,
    Parameter,
}

impl DefinitionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Enum => "enum",
            Self::Interface => "interface",
            Self::TypeAlias => "type",
            Self::Function => "function",
            Self::Let => "const",
            Self::Field => "field",
            Self::AssociatedType => "associated type",
            Self::Method => "method",
            Self::Variant => "variant",
            Self::Binding => "binding",
            Self::Parameter => "parameter",
        }
    }

    pub fn is_member(self) -> bool {
        matches!(
            self,
            Self::Field | Self::AssociatedType | Self::Method | Self::Variant
        )
    }
}

impl std::fmt::Display for DefinitionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Definition<'db> {
    Class(ClassLoc<'db>),
    Enum(EnumLoc<'db>),
    Interface(InterfaceLoc<'db>),
    TypeAlias(TypeAliasLoc<'db>),
    Function(FunctionLoc<'db>),
    Let(LetLoc<'db>),
}

impl<'db> Definition<'db> {
    pub fn file(self, db: &'db dyn crate::Db) -> SourceFile {
        match self {
            Definition::Class(loc) => loc.file(db),
            Definition::Enum(loc) => loc.file(db),
            Definition::Interface(loc) => loc.file(db),
            Definition::TypeAlias(loc) => loc.file(db),
            Definition::Function(loc) => loc.file(db),
            Definition::Let(loc) => loc.file(db),
        }
    }

    pub fn kind(self) -> DefinitionKind {
        match self {
            Definition::Class(_) => DefinitionKind::Class,
            Definition::Enum(_) => DefinitionKind::Enum,
            Definition::Interface(_) => DefinitionKind::Interface,
            Definition::TypeAlias(_) => DefinitionKind::TypeAlias,
            Definition::Function(_) => DefinitionKind::Function,
            Definition::Let(_) => DefinitionKind::Let,
        }
    }

    pub fn kind_name(self) -> &'static str {
        self.kind().as_str()
    }

    /// This definition's entry among its file's contributions: the name it is
    /// declared under and where. `None` for a method, which contributes no
    /// name to a namespace.
    pub fn contribution(self, db: &'db dyn crate::Db) -> Option<&'db (Name, Contribution<'db>)> {
        let contributions = crate::file_symbol_contributions(db, self.file(db));
        (contributions.types.iter())
            .chain(&contributions.values)
            .find(|(_, contribution)| contribution.definition == self)
    }

    pub fn is_language_internal(self, db: &'db dyn crate::Db) -> bool {
        let Definition::Function(loc) = self else {
            return false;
        };
        crate::item_data::function_data(db, loc)
            .metadata
            .is_language_internal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contribution<'db> {
    pub name_span: TextRange,
    pub definition: Definition<'db>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbolContributions<'db> {
    /// Type-namespace names (classes, enums, interfaces, type aliases).
    pub types: Vec<(Name, Contribution<'db>)>,
    /// Value-namespace names (functions and top-level lets).
    pub values: Vec<(Name, Contribution<'db>)>,
}

/// Span-free view of the top-level symbols a file contributes to its namespace.
///
/// Returned by [`crate::file_symbol_items`] so downstream queries (like
/// `file_interface_fragment` and `rust_interface_digest`) cut off on cosmetic
/// edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbolItems<'db> {
    /// Type-namespace items (classes, enums, interfaces, type aliases).
    pub types: Vec<(Name, Definition<'db>)>,
    /// Value-namespace items (functions and top-level lets).
    pub values: Vec<(Name, Definition<'db>)>,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for FileSymbolItems<'_> {}
