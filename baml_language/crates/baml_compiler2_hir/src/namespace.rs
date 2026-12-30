//! Namespace-level cross-file symbol aggregation.
//!
//! A namespace is the files of one package whose folders name one path. The
//! first declaration of a name, by file path, wins; the others are recorded
//! as conflicts, so downstream layers always see a resolved symbol.

use std::collections::BTreeMap;

use baml_base::{Name, SourceFile, SourceRoot, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase};
use indexmap::IndexMap;
use rustc_hash::FxHashMap;

use crate::contributions::{Contribution, Definition};

/// Interned namespace identity — the package (its root) + path within it.
#[salsa::interned]
pub struct NamespaceId<'db> {
    #[returns(clone)]
    pub package: SourceRoot,
    #[returns(ref)]
    pub path: Vec<Name>,
}

/// The files of `package` by the namespace they are in: the namespaces in the
/// order the package's files first name them, the files of each by path.
#[salsa::tracked(returns(ref))]
pub(crate) fn namespace_files(
    db: &dyn crate::Db,
    package: SourceRoot,
) -> Vec<(Vec<Name>, Vec<SourceFile>)> {
    let mut namespaces: IndexMap<Vec<Name>, Vec<SourceFile>> = IndexMap::new();
    for &file in package.files(db) {
        let namespace = crate::file_package::file_package(db, file).namespace_path;
        namespaces.entry(namespace).or_default().push(file);
    }
    for files in namespaces.values_mut() {
        files.sort_by_key(|file| file.path(db));
    }
    // A list and not the map, whose equality ignores its order.
    namespaces.into_iter().collect()
}

fn files_of<'db>(db: &'db dyn crate::Db, namespace_id: NamespaceId<'db>) -> &'db [SourceFile] {
    let path = namespace_id.path(db);
    namespace_files(db, namespace_id.package(db))
        .iter()
        .find(|(namespace, _)| namespace == path)
        .map_or(&[], |(_, files)| files)
}

/// The name of every item the files of `namespace_id` declare, read off
/// their ASTs — a layer below the semantic index, so the index builder may
/// ask while it runs. Sorted, for [`namespace_declares`].
#[salsa::tracked(returns(ref))]
pub(crate) fn namespace_item_names<'db>(
    db: &'db dyn crate::Db,
    namespace_id: NamespaceId<'db>,
) -> Vec<Name> {
    let mut names: Vec<Name> = files_of(db, namespace_id)
        .iter()
        .flat_map(|&file| crate::file_ast(db, file).items.iter().filter_map(item_name))
        .cloned()
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The name an item declares, if it declares one (an `implements` block
/// declares none).
fn item_name(item: &baml_compiler2_ast::Item) -> Option<&Name> {
    use baml_compiler2_ast::Item;
    match item {
        Item::Function(f) => Some(&f.name),
        Item::Class(c) => Some(&c.name),
        Item::Enum(e) => Some(&e.name),
        Item::TypeAlias(ta) => Some(&ta.name),
        Item::Let(l) => Some(&l.name),
        Item::Interface(i) => Some(&i.name),
        Item::ImplementsFor(_) => None,
    }
}

/// Whether the namespace `namespace` of `package` declares an item named
/// `name`, in either the type or the value namespace.
pub fn namespace_declares(
    db: &dyn crate::Db,
    package: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> bool {
    namespace_item_names(db, NamespaceId::new(db, package, namespace.to_vec()))
        .binary_search(name)
        .is_ok()
}

/// A name defined more than once within a namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameConflict<'db> {
    pub name: Name,
    /// Its declarations, types and values alike, by file path and position.
    pub entries: Vec<Contribution<'db>>,
}

impl<'db> NameConflict<'db> {
    /// Convert to a `Diagnostic` with cross-file span annotations.
    pub fn to_diagnostic(&self, db: &'db dyn crate::Db) -> Diagnostic {
        let (first, rest) = (&self.entries[0], &self.entries[1..]);
        let first_kind = first.definition.kind();
        let message = if rest.iter().all(|e| e.definition.kind() == first_kind) {
            format!("duplicate {} `{}`", first_kind, self.name)
        } else {
            let kinds: Vec<&str> = (self.entries.iter())
                .map(|e| e.definition.kind_name())
                .collect();
            format!(
                "name `{}` defined {} times as: {}",
                self.name,
                kinds.len(),
                kinds.join(", ")
            )
        };
        let span = |entry: &Contribution<'db>| Span {
            file_id: entry.definition.file(db).file_id(db),
            range: entry.name_span,
        };
        let diag = Diagnostic::error(DiagnosticId::DuplicateName, message)
            .with_secondary(span(first), format!("first defined as {first_kind} here"));
        rest.iter()
            .fold(diag, |diag, entry| {
                let kind = entry.definition.kind_name();
                diag.with_primary(span(entry), format!("duplicate {kind} definition"))
            })
            .with_phase(DiagnosticPhase::Validation)
    }
}

/// Merged symbol contributions for all files within a namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceItems<'db> {
    /// Type-namespace items (classes, enums, type aliases).
    /// First definition (alphabetically by file path) wins.
    pub types: IndexMap<Name, Definition<'db>>,
    /// Value-namespace items (functions, clients, etc.).
    /// First definition (alphabetically by file path) wins.
    pub values: IndexMap<Name, Definition<'db>>,
    conflicts: Vec<NameConflict<'db>>,
}

impl<'db> NamespaceItems<'db> {
    /// The names declared more than once, by name.
    pub fn conflicts(&self) -> &[NameConflict<'db>] {
        &self.conflicts
    }
}

// ── Salsa retention safety ────────────────────────────────────────────────

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for NamespaceItems<'_> {}

/// Merges the `symbol_contributions` of all files within a namespace. A
/// comment-only edit re-runs this and yields an equal value, so nothing
/// downstream re-runs.
#[salsa::tracked(returns(ref))]
pub fn namespace_items<'db>(
    db: &'db dyn crate::Db,
    namespace_id: NamespaceId<'db>,
) -> NamespaceItems<'db> {
    let mut types: IndexMap<Name, Definition<'db>> = IndexMap::new();
    let mut values: IndexMap<Name, Definition<'db>> = IndexMap::new();
    // Lookup keeps types and values apart, but BAML source does not: all
    // declarations of one spelling are one conflict.
    let mut first: FxHashMap<&Name, Contribution<'db>> = FxHashMap::default();
    let mut repeated: BTreeMap<&Name, Vec<Contribution<'db>>> = BTreeMap::new();
    for &file in files_of(db, namespace_id) {
        let declared = &crate::file_semantic_index(db, file).symbol_contributions;
        for (table, names) in [
            (&mut types, &declared.types),
            (&mut values, &declared.values),
        ] {
            for (name, contribution) in names {
                table.entry(name.clone()).or_insert(contribution.definition);
                if let Some(first) = first.get(name) {
                    let entries = repeated.entry(name).or_insert_with(|| vec![*first]);
                    entries.push(*contribution);
                } else {
                    first.insert(name, *contribution);
                }
            }
        }
    }
    let conflicts = repeated
        .into_iter()
        .map(|(name, mut entries)| {
            entries.sort_by_key(|entry| {
                let definition = entry.definition;
                let path = definition.file(db).path(db);
                (path, entry.name_span.start(), definition.kind_name())
            });
            NameConflict {
                name: name.clone(),
                entries,
            }
        })
        .collect();
    NamespaceItems {
        types,
        values,
        conflicts,
    }
}
