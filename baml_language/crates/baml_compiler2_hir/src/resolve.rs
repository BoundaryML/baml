use baml_base::{Name, SourceFile, SourceRoot};
use text_size::TextSize;

use crate::{
    contributions::Definition, package::PackageItems, scope::ScopeKind,
    semantic_index::DefinitionSite,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedName<'db> {
    Local {
        name: Name,
        definition_site: Option<DefinitionSite>,
    },
    Item(Definition<'db>),
    Builtin(Definition<'db>),
    Unknown,
}

pub fn resolve_name_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    name: &Name,
) -> ResolvedName<'db> {
    resolve_name_at_in_scope(db, file, at_offset, name, None)
}

pub fn resolve_name_at_in_scope<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    name: &Name,
    scope_name: Option<&Name>,
) -> ResolvedName<'db> {
    let index = crate::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(at_offset, scope_name);

    for ancestor_id in index.ancestor_scopes(scope_id) {
        let scope = &index.scopes[ancestor_id.index() as usize];

        if matches!(scope.kind, ScopeKind::Class) && ancestor_id != scope_id {
            continue;
        }

        let bindings = &index.scope_bindings[ancestor_id.index() as usize];

        for binding in bindings.bindings.iter().rev() {
            if &binding.name == name && index.binding_visible_at(binding, at_offset) {
                return ResolvedName::Local {
                    name: name.clone(),
                    definition_site: Some(binding.site),
                };
            }
        }

        for (param_name, param_idx) in &bindings.params {
            if param_name == name {
                return ResolvedName::Local {
                    name: name.clone(),
                    definition_site: Some(DefinitionSite::Parameter(*param_idx)),
                };
            }
        }

        if matches!(scope.kind, ScopeKind::File | ScopeKind::Package) {
            let pkg_info = crate::file_package::file_package(db, file);
            let own_items: &PackageItems<'db> = crate::package::package_items(db, pkg_info.root);

            if let Some(def) = own_items.lookup_value(&pkg_info.namespace_path, name) {
                return ResolvedName::Item(def);
            }
            if let Some(def) = own_items.lookup_type(&pkg_info.namespace_path, name) {
                return ResolvedName::Item(def);
            }
        }
    }

    ResolvedName::Unknown
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeName<'db> {
    pub name: Name,
    pub kind: ScopeNameKind<'db>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeNameKind<'db> {
    Local {
        definition_site: Option<DefinitionSite>,
    },
    Item(Definition<'db>),
    Package,
}

pub fn names_in_scope_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
) -> Vec<ScopeName<'db>> {
    let index = crate::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(at_offset, None);
    let mut out: Vec<ScopeName<'db>> = Vec::new();
    let push = |name: Name, kind: ScopeNameKind<'db>, out: &mut Vec<ScopeName<'db>>| {
        if out.iter().any(|entry| entry.name == name) {
            return;
        }
        out.push(ScopeName { name, kind });
    };

    for ancestor_id in index.ancestor_scopes(scope_id) {
        let scope = &index.scopes[ancestor_id.index() as usize];
        if matches!(scope.kind, ScopeKind::Class) && ancestor_id != scope_id {
            continue;
        }
        let bindings = &index.scope_bindings[ancestor_id.index() as usize];

        for binding in bindings.bindings.iter().rev() {
            if index.binding_visible_at(binding, at_offset) {
                push(
                    binding.name.clone(),
                    ScopeNameKind::Local {
                        definition_site: Some(binding.site),
                    },
                    &mut out,
                );
            }
        }
        for (param_name, param_idx) in &bindings.params {
            push(
                param_name.clone(),
                ScopeNameKind::Local {
                    definition_site: Some(DefinitionSite::Parameter(*param_idx)),
                },
                &mut out,
            );
        }

        if matches!(scope.kind, ScopeKind::File | ScopeKind::Package) {
            let pkg_info = crate::file_package::file_package(db, file);
            let own_items: &PackageItems<'db> = crate::package::package_items(db, pkg_info.root);
            if let Some(namespace) = own_items.namespaces.get(&pkg_info.namespace_path) {
                for (name, def) in &namespace.values {
                    push(name.clone(), ScopeNameKind::Item(*def), &mut out);
                }
                for (name, def) in &namespace.types {
                    push(name.clone(), ScopeNameKind::Item(*def), &mut out);
                }
            }
            for dependency in pkg_info.root.dependencies(db) {
                push(dependency.name.clone(), ScopeNameKind::Package, &mut out);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeScopeName<'db> {
    pub name: Name,
    pub kind: TypeScopeNameKind<'db>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeScopeNameKind<'db> {
    Item(Definition<'db>),
    GenericParam,
    Package,
}

pub fn type_names_in_scope_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
) -> Vec<TypeScopeName<'db>> {
    let index = crate::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(at_offset, None);
    let mut out: Vec<TypeScopeName<'db>> = Vec::new();
    let push = |name: Name, kind: TypeScopeNameKind<'db>, out: &mut Vec<TypeScopeName<'db>>| {
        if out.iter().any(|entry| entry.name == name) {
            return;
        }
        out.push(TypeScopeName { name, kind });
    };

    for ancestor_id in index.ancestor_scopes(scope_id) {
        let scope = &index.scopes[ancestor_id.index() as usize];
        if matches!(
            scope.kind,
            ScopeKind::Function | ScopeKind::Class | ScopeKind::TypeAlias
        ) {
            let owner_scope_id = index.scope_ids[ancestor_id.index() as usize];
            match crate::item_data::scope_owner(db, owner_scope_id) {
                Some(crate::item_data::ScopeOwner::Function(function)) => {
                    let data = crate::item_data::function_data(db, function);
                    for param in &data.generic_params {
                        push(
                            param.name.clone(),
                            TypeScopeNameKind::GenericParam,
                            &mut out,
                        );
                    }
                }
                Some(crate::item_data::ScopeOwner::Class(class)) => {
                    let data = crate::item_data::class_data(db, class);
                    for param in &data.generic_params {
                        push(
                            param.name.clone(),
                            TypeScopeNameKind::GenericParam,
                            &mut out,
                        );
                    }
                }
                Some(crate::item_data::ScopeOwner::TypeAlias(alias)) => {
                    let data = crate::item_data::type_alias_data(db, alias);
                    for param in &data.generic_params {
                        push(
                            param.name.clone(),
                            TypeScopeNameKind::GenericParam,
                            &mut out,
                        );
                    }
                }
                _ => {}
            }
        }
        if matches!(scope.kind, ScopeKind::File | ScopeKind::Package) {
            let pkg_info = crate::file_package::file_package(db, file);
            let own_items: &PackageItems<'db> = crate::package::package_items(db, pkg_info.root);
            if let Some(namespace) = own_items.namespaces.get(&pkg_info.namespace_path) {
                for (name, def) in &namespace.types {
                    push(name.clone(), TypeScopeNameKind::Item(*def), &mut out);
                }
            }
            for dependency in pkg_info.root.dependencies(db) {
                push(
                    dependency.name.clone(),
                    TypeScopeNameKind::Package,
                    &mut out,
                );
            }
        }
    }
    out
}

fn accessible_path_package<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<(SourceRoot, &'db PackageItems<'db>, usize)> {
    let own = file.source_root(db);
    let first = segments.first()?;
    if first.as_str() != crate::package::ROOT_SEGMENT {
        let namespace = crate::file_package::file_package(db, file).namespace_path;
        if crate::namespace::namespace_declares(db, own, &namespace, first) {
            return None;
        }
    }
    let package = crate::package::path_package(db, own, first)?;
    Some((package, crate::package::package_items(db, package), 1))
}

pub fn resolve_path_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    segments: &[Name],
    scope_name: Option<&Name>,
) -> ResolvedName<'db> {
    if segments.is_empty() {
        return ResolvedName::Unknown;
    }
    if segments.len() == 1 {
        return resolve_name_at_in_scope(db, file, at_offset, &segments[0], scope_name);
    }
    let Some((_package, pkg_items, namespace_start)) = accessible_path_package(db, file, segments)
    else {
        return ResolvedName::Unknown;
    };
    let after_pkg = &segments[namespace_start..];
    let item = after_pkg
        .last()
        .expect("multi-segment path has elements after pkg prefix");
    let ns = &after_pkg[..after_pkg.len() - 1];
    if let Some(def) = pkg_items.lookup_value(ns, item) {
        return ResolvedName::Builtin(def);
    }
    if let Some(def) = pkg_items.lookup_type(ns, item) {
        return ResolvedName::Builtin(def);
    }
    ResolvedName::Unknown
}

pub fn resolve_namespace_prefix(
    db: &dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<bool> {
    let own = crate::file_package::file_package(db, file).root;
    let (package, pkg_items, namespace_start) = accessible_path_package(db, file, segments)?;
    let ns_prefix = &segments[namespace_start..];
    let is_namespace = ns_prefix.is_empty()
        || pkg_items
            .namespaces
            .keys()
            .any(|k| k.starts_with(ns_prefix));
    if !is_namespace {
        return None;
    }
    Some(package != own)
}

pub fn qualified_type_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<Definition<'db>> {
    let (item, prefix) = segments.split_last()?;
    if prefix.is_empty() {
        let pkg_info = crate::file_package::file_package(db, file);
        return crate::package::package_items(db, pkg_info.root)
            .lookup_type(&pkg_info.namespace_path, item);
    }
    let (_, pkg_items, namespace_start) = accessible_path_package(db, file, segments)?;
    let namespace = &prefix[namespace_start.min(prefix.len())..];
    pkg_items.lookup_type(namespace, item)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceMember<'db> {
    pub name: Name,
    pub kind: NamespaceMemberKind<'db>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamespaceMemberKind<'db> {
    Item(Definition<'db>),
    Namespace,
}

pub fn namespace_members_at<'db>(
    db: &'db dyn crate::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<Vec<NamespaceMember<'db>>> {
    let (_, pkg_items, namespace_start) = accessible_path_package(db, file, segments)?;
    let prefix = &segments[namespace_start..];
    let mut out: Vec<NamespaceMember<'db>> = Vec::new();

    if let Some(namespace) = pkg_items.namespaces.get(prefix) {
        for (name, def) in namespace.values.iter().chain(namespace.types.iter()) {
            out.push(NamespaceMember {
                name: name.clone(),
                kind: NamespaceMemberKind::Item(*def),
            });
        }
    }

    for path in pkg_items.namespaces.keys() {
        if path.len() > prefix.len()
            && path.starts_with(prefix)
            && let Some(child) = path.get(prefix.len())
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

pub fn resolve_enum_variant(
    db: &dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    segments: &[Name],
) -> bool {
    let Some((variant, prefix)) = segments.split_last() else {
        return false;
    };
    if prefix.is_empty() {
        return false;
    }
    let (ResolvedName::Item(def) | ResolvedName::Builtin(def)) =
        resolve_path_at(db, file, at_offset, prefix, None)
    else {
        return false;
    };
    let Definition::Enum(enum_loc) = def else {
        return false;
    };
    crate::item_data::enum_data(db, enum_loc)
        .variants
        .iter()
        .any(|v| v.name == *variant)
}

pub fn resolve_field(
    db: &dyn crate::Db,
    file: SourceFile,
    at_offset: TextSize,
    type_segments: &[Name],
    field: &Name,
) -> bool {
    if type_segments.is_empty() {
        return false;
    }
    let (ResolvedName::Item(def) | ResolvedName::Builtin(def)) =
        resolve_path_at(db, file, at_offset, type_segments, None)
    else {
        return false;
    };
    match def {
        Definition::Class(loc) => crate::item_data::class_data(db, loc)
            .fields
            .iter()
            .any(|f| f.name == *field),
        Definition::Interface(loc) => crate::item_data::interface_data(db, loc)
            .fields
            .iter()
            .any(|f| f.name == *field),
        _ => false,
    }
}
