use baml_base::{Name, SourceFile, SourceRoot, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase};
use indexmap::{IndexMap, IndexSet};
use text_size::TextRange;

use crate::contributions::{Contribution, Definition};

#[salsa::interned]
pub struct NamespaceId<'db> {
    #[returns(clone)]
    pub package: SourceRoot,
    #[returns(clone)]
    pub path: Vec<Name>,
}

#[salsa::tracked(returns(ref))]
pub fn namespace_item_names<'db>(
    db: &'db dyn crate::Db,
    namespace_id: NamespaceId<'db>,
) -> Vec<Name> {
    let package = namespace_id.package(db);
    let ns_path = namespace_id.path(db);
    let mut names: Vec<Name> = package
        .files(db)
        .iter()
        .copied()
        .filter(|file| crate::file_package::file_package(db, *file).namespace_path == ns_path)
        .flat_map(|file| crate::file_ast(db, file).items.iter().filter_map(item_name))
        .collect();
    names.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    names.dedup();
    names
}

fn item_name(item: &baml_compiler2_ast::Item) -> Option<Name> {
    use baml_compiler2_ast::Item;
    match item {
        Item::Function(f) => Some(f.name.clone()),
        Item::Class(c) => Some(c.name.clone()),
        Item::Enum(e) => Some(e.name.clone()),
        Item::TypeAlias(ta) => Some(ta.name.clone()),
        Item::Let(l) => Some(l.name.clone()),
        Item::Interface(i) => Some(i.name.clone()),
        Item::ImplementsFor(_) => None,
    }
}

pub fn namespace_declares(
    db: &dyn crate::Db,
    package: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> bool {
    namespace_item_names(db, NamespaceId::new(db, package, namespace.to_vec()))
        .binary_search_by(|candidate| candidate.as_str().cmp(name.as_str()))
        .is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictEntry<'db> {
    pub definition: Definition<'db>,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameConflict<'db> {
    pub name: Name,
    pub entries: Vec<ConflictEntry<'db>>,
}

impl<'db> NameConflict<'db> {
    pub fn to_diagnostic(&self, db: &'db dyn crate::Db) -> Diagnostic {
        let first = &self.entries[0];
        let rest = &self.entries[1..];

        let first_kind = first.definition.kind();
        let kinds_match = rest.iter().all(|e| e.definition.kind() == first_kind);
        let message = if kinds_match {
            format!("duplicate {} `{}`", first_kind, self.name)
        } else {
            let kind_list: Vec<&str> = self
                .entries
                .iter()
                .map(|e| e.definition.kind_name())
                .collect();
            format!(
                "name `{}` defined {} times as: {}",
                self.name,
                self.entries.len(),
                kind_list.join(", ")
            )
        };

        let mut diag = Diagnostic::error(DiagnosticId::DuplicateName, message);

        let first_file_id = first.definition.file(db).file_id(db);
        diag = diag.with_secondary(
            Span {
                file_id: first_file_id,
                range: first.name_span,
            },
            format!("first defined as {} here", first.definition.kind_name()),
        );

        for entry in rest {
            let file_id = entry.definition.file(db).file_id(db);
            diag = diag.with_primary(
                Span {
                    file_id,
                    range: entry.name_span,
                },
                format!("duplicate {} definition", entry.definition.kind_name()),
            );
        }

        diag.with_phase(DiagnosticPhase::Validation)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceItemsExtra<'db> {
    pub conflicts: Vec<NameConflict<'db>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceItems<'db> {
    pub types: IndexMap<Name, Definition<'db>>,
    pub values: IndexMap<Name, Definition<'db>>,
    pub extra: Option<Box<NamespaceItemsExtra<'db>>>,
}

impl<'db> NamespaceItems<'db> {
    pub fn conflicts(&self) -> &[NameConflict<'db>] {
        self.extra
            .as_ref()
            .map(|e| e.conflicts.as_slice())
            .unwrap_or(&[])
    }
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for NamespaceItems<'_> {}

#[salsa::tracked(returns(ref))]
pub fn namespace_items<'db>(
    db: &'db dyn crate::Db,
    namespace_id: NamespaceId<'db>,
) -> NamespaceItems<'db> {
    let package = namespace_id.package(db);
    let ns_path = namespace_id.path(db);

    let mut matching_files: Vec<SourceFile> = package
        .files(db)
        .iter()
        .copied()
        .filter(|file| {
            let pkg_info = crate::file_package::file_package(db, *file);
            pkg_info.namespace_path == *ns_path
        })
        .collect();
    matching_files.sort_by_key(|a| a.path(db));

    let mut type_defs: IndexMap<Name, Vec<Contribution<'db>>> = IndexMap::new();
    let mut value_defs: IndexMap<Name, Vec<Contribution<'db>>> = IndexMap::new();

    for file in &matching_files {
        let contributions = crate::file_symbol_contributions(db, *file);
        for (name, contrib) in &contributions.types {
            type_defs.entry(name.clone()).or_default().push(*contrib);
        }
        for (name, contrib) in &contributions.values {
            value_defs.entry(name.clone()).or_default().push(*contrib);
        }
    }

    let mut types: IndexMap<Name, Definition<'db>> = IndexMap::new();
    let mut values: IndexMap<Name, Definition<'db>> = IndexMap::new();
    let mut conflicts: Vec<NameConflict<'db>> = Vec::new();

    let declaration_names: IndexSet<_> =
        type_defs.keys().chain(value_defs.keys()).cloned().collect();
    for name in declaration_names {
        let mut entries: Vec<_> = type_defs
            .get(&name)
            .into_iter()
            .flatten()
            .chain(value_defs.get(&name).into_iter().flatten())
            .copied()
            .collect();

        if entries.len() < 2 {
            continue;
        }

        entries.sort_by(|left, right| {
            left.definition
                .file(db)
                .path(db)
                .cmp(right.definition.file(db).path(db))
                .then_with(|| left.name_span.start().cmp(&right.name_span.start()))
                .then_with(|| {
                    left.definition
                        .kind_name()
                        .cmp(right.definition.kind_name())
                })
        });
        conflicts.push(NameConflict {
            name,
            entries: entries
                .into_iter()
                .map(|entry| ConflictEntry {
                    definition: entry.definition,
                    name_span: entry.name_span,
                })
                .collect(),
        });
    }

    for (name, contribs) in type_defs {
        types.insert(name, contribs[0].definition);
    }
    for (name, contribs) in value_defs {
        values.insert(name, contribs[0].definition);
    }

    conflicts.sort_by(|a, b| a.name.cmp(&b.name));

    let extra = if conflicts.is_empty() {
        None
    } else {
        Some(Box::new(NamespaceItemsExtra { conflicts }))
    };

    NamespaceItems {
        types,
        values,
        extra,
    }
}
