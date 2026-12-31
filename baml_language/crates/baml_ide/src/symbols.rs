use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{function_data, global_data},
};
use baml_db::Name;

/// What a declaration is, as far as any enumeration of the language surface
/// is concerned.
///
/// TOTAL: every declaration is exactly one of these, so a view states its
/// policy as an exhaustive `match` rather than a stack of predicates. That
/// is the point. Four views enumerate this surface — describe's listings,
/// describe's search, completion's qualifier arm, completion's bare-name
/// arms — and they disagreed about three of these categories with nothing
/// in the code saying so. A new category now breaks all four until each one
/// decides what to do with it.
///
/// Variants are ordered by how far off-surface they are, strongest claim
/// first, because a declaration can satisfy several and the strongest wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    LanguageInternal,
    Generated,
    /// A companion carrier an ALIAS already reaches: `baml.Int` is written
    /// `int`, so its own path teaches a spelling nobody uses. Carriers with
    /// no alias (`baml.Array`, `baml.Map`, `reflect.Type`) are
    /// [`Surface::Public`] — they are the only handle on their own members.
    AliasedCarrier,
    StdlibInternal,
    Public,
}

pub(crate) fn surface_of(
    db: &dyn baml_compiler2_hir::Db,
    name: &Name,
    def: Definition<'_>,
) -> Surface {
    let metadata = match def {
        Definition::Function(func) => Some(function_data(db, func).metadata),
        Definition::Class(_)
        | Definition::Enum(_)
        | Definition::Interface(_)
        | Definition::TypeAlias(_)
        | Definition::Global(_) => None,
    };
    if metadata.is_some_and(|metadata| metadata.is_language_internal) {
        return Surface::LanguageInternal;
    }
    if let Definition::Global(binding) = def
        && matches!(
            global_data(db, binding).origin,
            baml_compiler2_ast::GlobalOrigin::TestFile | baml_compiler2_ast::GlobalOrigin::TestList
        )
    {
        return Surface::LanguageInternal;
    }
    if let Some(metadata) = metadata {
        use baml_compiler2_ast::ast::FunctionOrigin;
        match metadata.origin {
            FunctionOrigin::UserDefined | FunctionOrigin::Macro => {}
            FunctionOrigin::Internal
            | FunctionOrigin::AutoDerive
            | FunctionOrigin::TestInitializer => {
                return Surface::Generated;
            }
        }
    }
    if let Definition::Class(class) = def
        && is_aliased_carrier(db, class)
    {
        return Surface::AliasedCarrier;
    }
    if is_stdlib_internal(db, name.as_str(), def.file(db)) {
        return Surface::StdlibInternal;
    }
    Surface::Public
}

fn is_aliased_carrier(
    db: &dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'_>,
) -> bool {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let pkg = baml_compiler2_hir::file_package::file_package(db, class.file(db));
    let decl = baml_type::DeclName::in_root(pkg.root, pkg.namespace_path, data.name.clone());
    baml_type::type_kind::builtin_companion_of_decl(
        baml_compiler2_hir::package::lang_roots(db),
        &decl,
    )
    .is_some_and(|companion| companion.members_reachable_without_carrier)
}

/// What completion offers, stated once for all three of its arms.
///
/// A completion list is a MENU of what to write, so it drops everything a
/// reader cannot write — and, unlike describe, everything a better spelling
/// already reaches: `baml.Int` is real documentation but `int` is how one
/// writes it, so the menu offers the alias and the reference lists the
/// carrier.
///
/// [`Surface::StdlibInternal`] is deliberately NOT decided here. Completion
/// also offers dot members, which have no [`Definition`] to classify, so its
/// accumulator applies [`Internals`] to declarations and members alike in
/// one place.
pub(crate) fn offered_in_completion(
    db: &dyn baml_compiler2_hir::Db,
    name: &Name,
    def: Definition<'_>,
) -> bool {
    match surface_of(db, name, def) {
        Surface::LanguageInternal | Surface::Generated | Surface::AliasedCarrier => false,
        Surface::StdlibInternal | Surface::Public => true,
    }
}

const INTERNAL_PREFIX: &str = "_";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Internals {
    Hide,
    Show,
}

impl Internals {
    pub fn for_query(query: &str) -> Self {
        if query
            .split(|c: char| c.is_whitespace() || c == '.')
            .any(|word| word.starts_with(INTERNAL_PREFIX))
        {
            Self::Show
        } else {
            Self::Hide
        }
    }

    pub fn hides(
        self,
        db: &dyn baml_compiler2_hir::Db,
        name: &str,
        declared_in: baml_base::SourceFile,
    ) -> bool {
        self == Self::Hide && is_stdlib_internal(db, name, declared_in)
    }
}

fn is_stdlib_internal(
    db: &dyn baml_compiler2_hir::Db,
    name: &str,
    declared_in: baml_base::SourceFile,
) -> bool {
    name.starts_with(INTERNAL_PREFIX)
        && declared_in.source_root(db).kind(db) == baml_base::SourceRootKind::Stdlib
}
