//! Symbol contributions — what names a file adds to its package namespace.

use baml_base::{Name, SourceFile};
use text_size::TextRange;

use crate::loc::{ClassLoc, EnumLoc, FunctionLoc, InterfaceLoc, LetLoc, TypeAliasLoc};

// ── DefinitionKind ──────────────────────────────────────────────────────────

/// Unified kind tag for any named definition, at any scope level.
///
/// Covers both namespace-level items (Class, Function, …) and intra-item
/// members (Field, Method, Variant, Binding, Parameter). Used by
/// `Definition<'db>::kind()` and `Hir2Diagnostic::DuplicateDefinition`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefinitionKind {
    // Namespace-level items
    Class,
    Enum,
    Interface,
    TypeAlias,
    Function,
    Let,

    // Intra-item members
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

    /// Whether this kind uses dot-qualified names (e.g. `Foo.bar`).
    /// Members of a type use dot notation; locals use "in" phrasing.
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

// ── Definition ──────────────────────────────────────────────────────────────

/// What a single definition resolves to.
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
    /// The source file this definition lives in.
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

    /// The unified kind tag for this definition.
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

    /// Human-readable kind label for diagnostics.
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

    /// Whether this definition is outside BAML's user-facing language surface.
    pub fn is_language_internal(self, db: &'db dyn crate::Db) -> bool {
        let Definition::Function(loc) = self else {
            return false;
        };
        crate::item_data::function_data(db, loc)
            .metadata
            .is_language_internal
    }
}

/// A symbol contribution: name, definition, and the name's source span.
///
/// The `TextRange` is the span of the name token (not the full item),
/// used by namespace conflict diagnostics to point at the exact name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contribution<'db> {
    pub name_span: TextRange,
    pub definition: Definition<'db>,
}

/// Names contributed by a single file to its package namespace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbolContributions<'db> {
    /// Type-namespace names (classes, enums, interfaces, type aliases).
    pub types: Vec<(Name, Contribution<'db>)>,
    /// Value-namespace names (functions and top-level lets).
    pub values: Vec<(Name, Contribution<'db>)>,
}
