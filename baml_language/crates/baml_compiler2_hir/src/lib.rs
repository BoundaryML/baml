mod attrs;
pub mod body;
pub mod body_type_refs;
mod builder;
pub mod contributions;
pub mod diagnostic;
pub mod file_package;
pub mod folder_names;
pub mod ids;
pub mod inputs;
pub mod item_data;
pub mod item_tree;
pub mod loc;
pub mod namespace;
pub mod package;
pub mod resolve;
pub mod scope;
pub mod semantic_index;
pub mod signature;
pub mod type_ref;

use std::sync::Arc;

use baml_base::SourceFile;
pub use builder::SemanticIndexBuilder;
pub use semantic_index::{ExprMetadataKey, ExprMetadataScope, PathResolution};

use crate::{
    contributions::FileSymbolContributions,
    item_tree::ItemTree,
    semantic_index::{FileSemanticIndex, ScopeBindings},
};

#[salsa::db]
pub trait Db: salsa::Database {
    fn source_roots(&self) -> baml_base::SourceRootTable;

    fn seeded_throw_facts(&self) -> Option<inputs::SeededThrowFacts> {
        None
    }

    fn seeded_stdlib_interface(&self) -> Option<inputs::SeededStdlibInterface> {
        None
    }

    fn seeded_callable_throws(&self) -> Option<inputs::SeededCallableThrows> {
        None
    }

    fn lang_roots_input(&self) -> Option<inputs::LangRootsInput> {
        None
    }
}

pub fn compiler2_all_files(db: &dyn Db) -> Vec<baml_base::SourceFile> {
    let roots = db.source_roots().roots(db);
    debug_assert!(
        roots.is_sorted_by_key(|root| root.kind(db)),
        "source-root table order invariant violated (Stdlib < Dependency < Workspace < Dynamic)"
    );
    roots
        .iter()
        .flat_map(|root| root.files(db).iter().copied())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAst {
    pub items: Vec<baml_compiler2_ast::Item>,
    pub diagnostics: Vec<baml_compiler2_ast::LoweringDiagnostic>,
    pub env_var_refs: Vec<baml_compiler2_ast::EnvVarRef>,
}

#[salsa::tracked(returns(ref))]
pub fn file_ast(db: &dyn Db, file: SourceFile) -> FileAst {
    let tree = baml_parser::typed_tree(db, file);
    let path = file.path(db);
    let package = file_package::file_package(db, file);
    let test_owner = if package.namespace_path.is_empty() {
        "root".to_string()
    } else {
        format!(
            "root.{}",
            package
                .namespace_path
                .iter()
                .map(baml_base::Name::as_str)
                .collect::<Vec<_>>()
                .join(".")
        )
    };
    let is_stdlib = package.root.kind(db) == baml_base::SourceRootKind::Stdlib;
    let (mut items, diagnostics, env_var_refs) =
        baml_compiler2_ast::lower_tree::lower_file_with_stdlib(
            &tree,
            Some(path.as_path()),
            Some(&test_owner),
            is_stdlib,
        );
    if package.root.exclude_tests(db) {
        items.retain(|item| match item {
            baml_compiler2_ast::Item::Function(function) => {
                function.metadata.origin != baml_compiler2_ast::FunctionOrigin::TestInitializer
            }
            baml_compiler2_ast::Item::Let(binding) => !matches!(
                binding.origin,
                baml_compiler2_ast::LetOrigin::TestFile | baml_compiler2_ast::LetOrigin::TestList
            ),
            _ => true,
        });
    } else if baml_compiler2_ast::lower_tree::items::has_top_level_tests(&tree)
        && package_test_files(db, package.root).first() == Some(&file)
    {
        let listed = package_test_files(db, package.root)
            .iter()
            .map(|&listed| {
                let segments = std::iter::once(baml_base::Name::new("root"))
                    .chain(file_package::file_package(db, listed).namespace_path)
                    .chain(std::iter::once(baml_base::Name::new(
                        baml_compiler2_ast::test_file_global_name(listed.path(db).as_path()),
                    )))
                    .collect();
                baml_base::Path::new(segments)
            })
            .collect::<Vec<_>>();
        items.push(baml_compiler2_ast::Item::Let(
            baml_compiler2_ast::synthesize_test_list_let(&listed),
        ));
    }
    FileAst {
        items,
        diagnostics,
        env_var_refs,
    }
}

#[salsa::tracked(returns(ref))]
pub fn package_test_files(db: &dyn Db, root: baml_base::SourceRoot) -> Vec<SourceFile> {
    let mut files: Vec<SourceFile> = root
        .files(db)
        .iter()
        .copied()
        .filter(|&file| {
            baml_compiler2_ast::lower_tree::items::has_top_level_tests(&baml_parser::typed_tree(
                db, file,
            ))
        })
        .collect();
    files.sort_by_key(|file| file.path(db));
    files
}

#[salsa::tracked(returns(ref), no_eq)]
pub fn file_semantic_index(db: &dyn Db, file: SourceFile) -> FileSemanticIndex<'_> {
    let file_range = text_size::TextRange::up_to(text_size::TextSize::of(file.text(db)));
    let ast = file_ast(db, file);

    let builder = SemanticIndexBuilder::new(db, file);
    builder
        .with_lowering_diagnostics(ast.diagnostics.clone())
        .build(&ast.items, file_range)
}

pub fn file_symbol_contributions(
    db: &dyn Db,
    file: SourceFile,
) -> Arc<FileSymbolContributions<'_>> {
    let index = file_semantic_index(db, file);
    Arc::clone(&index.symbol_contributions)
}

pub(crate) fn file_item_tree(db: &dyn Db, file: SourceFile) -> Arc<ItemTree> {
    let index = file_semantic_index(db, file);
    Arc::clone(&index.item_tree)
}

pub(crate) fn file_item_tree_source_map(
    db: &dyn Db,
    file: SourceFile,
) -> Arc<crate::item_tree::ItemTreeSourceMap> {
    let index = file_semantic_index(db, file);
    Arc::clone(&index.item_tree_source_map)
}

pub fn scope_bindings_query<'db>(
    db: &'db dyn Db,
    scope_id: crate::scope::ScopeId<'db>,
) -> ScopeBindings {
    let file = scope_id.file(db);
    let index = file_semantic_index(db, file);
    let local_id = scope_id.file_scope_id(db);
    index.scope_bindings[local_id.index() as usize].clone()
}

pub fn file_env_var_refs(db: &dyn Db, file: SourceFile) -> &[baml_compiler2_ast::EnvVarRef] {
    &file_ast(db, file).env_var_refs
}
