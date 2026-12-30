//! On-demand name resolution.
//!
//! A bare name is a local in scope at the offset, else a top-level name of the
//! file's OWN namespace. Everything else, in this package or another, is
//! written qualified and resolves through [`resolve_path_at`]: there is no
//! outward walk to a parent namespace and no fall through into a dependency.
//!
//! No pre-built resolution map: each call re-derives the answer from the
//! scope tree (Salsa-cached via `file_semantic_index`).

use baml_base::{Name, SourceFile, SourceRoot};
use rustc_hash::FxHashSet;
use text_size::TextSize;

use crate::{
    contributions::Definition, namespace::NamespaceItems, package::PackageItems,
    semantic_index::DefinitionSite,
};

/// What a name resolves to - produced on demand, NOT stored in a map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedName<'db> {
    /// Local variable (let binding or parameter).
    Local {
        name: Name,
        definition_site: Option<DefinitionSite>,
    },
    /// A top-level item from the file's own `package_items`.
    Item(Definition<'db>),
    /// An item from a dependency package (e.g. `baml`).
    Builtin(Definition<'db>),
    /// Could not resolve.
    Unknown,
}

impl<'db> ResolvedName<'db> {
    fn definition(self) -> Option<Definition<'db>> {
        match self {
            Self::Item(def) | Self::Builtin(def) => Some(def),
            Self::Local { .. } | Self::Unknown => None,
        }
    }
}

/// What the file's own namespace declares.
fn own_namespace(db: &dyn crate::Db, file: SourceFile) -> Option<&NamespaceItems<'_>> {
    let own = crate::file_package::file_package(db, file);
    let items = crate::package::package_items(db, own.root);
    items.namespaces.get(&own.namespace_path)
}

/// The item `name` is in `namespace`, a value before a type.
fn declared<'db>(namespace: &NamespaceItems<'db>, name: &Name) -> Option<Definition<'db>> {
    let value = namespace.values.get(name);
    value.or_else(|| namespace.types.get(name)).copied()
}

/// The first entry of each name: an inner spelling hides the outer ones.
fn unshadowed<'a, K>(
    names: impl Iterator<Item = (&'a Name, K)>,
) -> impl Iterator<Item = (Name, K)> {
    let mut seen = FxHashSet::default();
    names
        .filter(move |(name, _)| seen.insert(*name))
        .map(|(name, kind)| (name.clone(), kind))
}

/// Resolve a bare `name` at `at_offset` in `file`, honoring local
/// shadowing (a local wins over any item of the same name).
pub fn resolve_name_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    name: &Name,
) -> ResolvedName<'db> {
    resolve_name_at_in_scope(db, file, at_offset, name, None)
}

/// Like [`resolve_name_at`], but disambiguates functions that both cover
/// `at_offset` by requiring the scope name to match `scope_name`.
pub fn resolve_name_at_in_scope<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    name: &Name,
    scope_name: Option<&Name>,
) -> ResolvedName<'db> {
    let index = crate::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(at_offset, scope_name);

    if let Some(binding) = index.visible_binding_at(scope_id, at_offset, name) {
        return ResolvedName::Local {
            name: name.clone(),
            definition_site: index.definition_site(binding),
        };
    }
    own_namespace(db, file)
        .and_then(|namespace| declared(namespace, name))
        .map_or(ResolvedName::Unknown, ResolvedName::Item)
}

/// One name that resolves at a position, with what it resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeName<'db> {
    pub name: Name,
    pub kind: ScopeNameKind<'db>,
}

/// What an enumerated name is. The first two mirror [`ResolvedName`]
/// exactly — an enumerated name resolves to what [`resolve_name_at`] would
/// return for it. `Package` has no `ResolvedName` counterpart because a bare
/// package name is not a value: it can only ROOT a qualified path, which
/// [`resolve_path_at`] handles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeNameKind<'db> {
    Local {
        definition_site: Option<DefinitionSite>,
    },
    Item(Definition<'db>),
    Package,
}

/// Every bare name that resolves at `at_offset`, innermost first.
///
/// The enumeration counterpart of [`resolve_name_at`]: a local or item that
/// appears here resolves, and to the kind reported here. A dependency
/// contributes its edge NAME and nothing else: its items are written
/// qualified.
pub fn names_in_scope_at(
    db: &dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
) -> Vec<ScopeName<'_>> {
    let index = crate::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(at_offset, None);
    let locals = index
        .visible_bindings(scope_id, at_offset)
        .map(|(name, binding)| {
            let definition_site = index.definition_site(binding);
            (name, ScopeNameKind::Local { definition_site })
        });
    let items = own_namespace(db, file)
        .into_iter()
        .flat_map(|namespace| namespace.values.iter().chain(&namespace.types))
        .map(|(name, def)| (name, ScopeNameKind::Item(*def)));
    let dependencies = file.source_root(db).dependencies(db).iter();
    let packages = dependencies.map(|dependency| (&dependency.name, ScopeNameKind::Package));
    unshadowed(locals.chain(items).chain(packages))
        .map(|(name, kind)| ScopeName { name, kind })
        .collect()
}

/// One TYPE name that resolves at a position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeScopeName<'db> {
    pub name: Name,
    pub kind: TypeScopeNameKind<'db>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeScopeNameKind<'db> {
    /// A type declaration in the file's own namespace.
    Item(Definition<'db>),
    /// A generic parameter declared by an enclosing item (`T`).
    GenericParam,
    /// A dependency package name, rooting a qualified type path.
    Package,
}

/// Every bare name that resolves AS A TYPE at `at_offset`.
///
/// The enumeration counterpart of the type resolver (`lower::resolve_type`):
/// generic parameters of the enclosing items, the file's own namespace's
/// types, and dependency package names. Builtin aliases (`int`, `string`,
/// `json`) are the language's own table, not database state, so the
/// completion layer enumerates them from `baml_type` directly.
pub fn type_names_in_scope_at(
    db: &dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
) -> Vec<TypeScopeName<'_>> {
    use crate::item_data::{
        ScopeOwner, class_data, function_data, impl_block_data, impl_enclosing_class,
        interface_data, scope_owner, type_alias_data,
    };

    let index = crate::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(at_offset, None);
    // Generic parameters come from the DECLARING items, exactly the frames
    // the resolver's lexical overlay reads.
    let generics = index
        .ancestor_scopes(scope_id)
        .into_iter()
        .filter_map(|scope| scope_owner(db, index.scope_ids[scope.index() as usize]))
        .flat_map(|owner| {
            let own = match owner {
                ScopeOwner::Function(function) => &function_data(db, function).generic_params[..],
                ScopeOwner::Interface(interface) => &interface_data(db, interface).generic_params,
                ScopeOwner::TypeAlias(alias) => &type_alias_data(db, alias).generic_params,
                ScopeOwner::Impl(block) => &impl_block_data(db, block).generics,
                _ => &[],
            };
            // A block in a class body also sees the class's.
            let class = match owner {
                ScopeOwner::Class(class) => Some(class),
                ScopeOwner::Impl(block) => impl_enclosing_class(db, block),
                _ => None,
            };
            let class = class.map_or(&[][..], |class| &class_data(db, class).generic_params);
            own.iter().chain(class)
        })
        .map(|param| (&param.name, TypeScopeNameKind::GenericParam));
    let items = own_namespace(db, file)
        .into_iter()
        .flat_map(|namespace| &namespace.types)
        .map(|(name, def)| (name, TypeScopeNameKind::Item(*def)));
    let dependencies = file.source_root(db).dependencies(db).iter();
    let packages = dependencies.map(|dependency| (&dependency.name, TypeScopeNameKind::Package));
    unshadowed(generics.chain(items).chain(packages))
        .map(|(name, kind)| TypeScopeName { name, kind })
        .collect()
}

/// The package a QUALIFIER names, with its items and the segments after the
/// package. `segments` is what stands before a `.` — a whole path's prefix,
/// or the `baml` of a `baml.` the cursor sits after — so its first segment is
/// read as a package head however many segments follow here: the dot is the
/// follower. The reading is the checker's
/// ([`path_head`](crate::package::path_head)): an item of the file's own
/// namespace spelled like a package claims the head, `root` is this package,
/// anything else is an edge of it. `None` when no package is named.
fn accessible_path_package<'db, 'a>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    segments: &'a [Name],
) -> Option<(SourceRoot, &'db PackageItems<'db>, &'a [Name])> {
    let own = file.source_root(db);
    let (first, rest) = segments.split_first()?;
    if first.as_str() != crate::package::ROOT_SEGMENT {
        let namespace = crate::file_package::file_package(db, file).namespace_path;
        if crate::namespace::namespace_declares(db, own, &namespace, first) {
            return None;
        }
    }
    let package = crate::package::path_package(db, own, first)?;
    Some((package, crate::package::package_items(db, package), rest))
}

/// Resolve a path expression at a given position.
///
/// Single-segment paths are resolved via `resolve_name_at`. Multi-segment
/// paths treat the first segment as either `root` (the current file's
/// package) or a package the file's package can spell; the remaining
/// segments look up inside that package.
pub fn resolve_path_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    segments: &[Name],
    scope_name: Option<&Name>,
) -> ResolvedName<'db> {
    if let [name] = segments {
        return resolve_name_at_in_scope(db, file, at_offset, name, scope_name);
    }
    let qualified = || {
        let (_, items, rest) = accessible_path_package(db, file, segments)?;
        let (item, namespace) = rest.split_last()?;
        declared(items.namespaces.get(namespace)?, item)
    };
    qualified().map_or(ResolvedName::Unknown, ResolvedName::Builtin)
}

/// Resolve a path *prefix* that names a namespace - a package (`baml`,
/// `root`) and/or a namespace within it. `Some(is_builtin)` reports whether
/// the namespace lives outside the file's own package; `None` means the
/// prefix names nothing (stays neutral rather than painting a bogus
/// namespace).
pub fn resolve_namespace_prefix(
    db: &dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<bool> {
    let (package, items, prefix) = accessible_path_package(db, file, segments)?;
    let is_namespace =
        prefix.is_empty() || items.namespaces.keys().any(|path| path.starts_with(prefix));
    is_namespace.then(|| package != file.source_root(db))
}

/// The type a qualified path names: `baml.iter.Range`, `root.Point`.
///
/// Shares `accessible_path_package` with [`resolve_path_at`] and
/// [`namespace_members_at`], so a qualifier reaches the same packages a
/// written path does — and only a package a file actually depends on.
pub fn qualified_type_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<Definition<'db>> {
    if let [name] = segments {
        return own_namespace(db, file)?.types.get(name).copied();
    }
    let (_, items, rest) = accessible_path_package(db, file, segments)?;
    let (item, namespace) = rest.split_last()?;
    items.lookup_type(namespace, item)
}

/// One thing that can follow a package/namespace qualifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceMember<'db> {
    pub name: Name,
    pub kind: NamespaceMemberKind<'db>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamespaceMemberKind<'db> {
    Item(Definition<'db>),
    /// A child namespace: `baml.` offers `http`, which qualifies further.
    Namespace,
}

/// Everything that can follow `<segments>.` when `segments` names a package
/// or a namespace inside one.
///
/// The enumeration counterpart of [`resolve_path_at`]'s qualifier half,
/// sharing `accessible_path_package` with it — so the packages a qualifier
/// can name are the same ones a written path can reach, including the `root`
/// spelling for the file's own package and the `json` namespace shorthand
/// (`reflect` and `type` are real root packages, not shorthands).
///
/// `None` when the prefix names no reachable package or namespace, which is
/// what distinguishes `baml.` (a qualifier) from `some_local.` (a value).
pub fn namespace_members_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<Vec<NamespaceMember<'db>>> {
    let (_, items, prefix) = accessible_path_package(db, file, segments)?;
    let mut out: Vec<NamespaceMember<'db>> = Vec::new();

    if let Some(namespace) = items.namespaces.get(prefix) {
        out.extend(
            namespace
                .values
                .iter()
                .chain(&namespace.types)
                .map(|(name, def)| NamespaceMember {
                    name: name.clone(),
                    kind: NamespaceMemberKind::Item(*def),
                }),
        );
    }

    // The next segment of every namespace that extends this prefix.
    for path in items.namespaces.keys() {
        if let Some([child, ..]) = path.strip_prefix(prefix)
            && !out.iter().any(|member| member.name == *child)
        {
            out.push(NamespaceMember {
                name: child.clone(),
                kind: NamespaceMemberKind::Namespace,
            });
        }
    }

    (!out.is_empty()).then_some(out)
}

/// Resolve `Enum.Variant` - the leaf of an enum-rooted type path. `true`
/// only for a real variant, so a typo'd `Enum.Nope` stays a plain type.
pub fn resolve_enum_variant(
    db: &dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    segments: &[Name],
) -> bool {
    let Some((variant, prefix)) = segments.split_last() else {
        return false;
    };
    let def = resolve_path_at(db, file, at_offset, prefix, None).definition();
    let Some(Definition::Enum(enum_loc)) = def else {
        return false;
    };
    crate::item_data::enum_data(db, enum_loc)
        .variants
        .iter()
        .any(|v| v.name == *variant)
}

/// Resolve a field of the type named by `type_segments` (class or
/// interface). `true` only when the field exists on that type.
pub fn resolve_field(
    db: &dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    type_segments: &[Name],
    field: &Name,
) -> bool {
    match resolve_path_at(db, file, at_offset, type_segments, None).definition() {
        Some(Definition::Class(loc)) => crate::item_data::class_data(db, loc)
            .fields
            .iter()
            .any(|f| f.name == *field),
        Some(Definition::Interface(loc)) => crate::item_data::interface_data(db, loc)
            .fields
            .iter()
            .any(|f| f.name == *field),
        _ => false,
    }
}
