//! `baml_compiler2_hir` — Scope-tree-based HIR for the compiler2 pipeline.
//!
//! Provides per-file `FileSemanticIndex` with:
//! - Scope tree (Project → Package → Namespace* → File → items)
//! - Item tree (position-independent item storage)
//! - Expression → scope mappings
//! - Per-scope `ScopeBindings` (let-bindings + parameters)
//! - `FileSymbolContributions` (names exported to the package namespace)
//!
//! Phase 2 adds:
//! - Projection queries: `file_symbol_contributions`, `file_item_tree`, `scope_bindings_query`
//! - Per-item queries: `function_signature`, `function_body`
//! - Cross-file aggregation: `namespace_items`, `package_items`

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
pub mod unrun_macros;

use std::sync::Arc;

use baml_base::SourceFile;
pub use builder::SemanticIndexBuilder;
pub use semantic_index::{ExprMetadataKey, ExprMetadataScope, PathResolution};

use crate::{
    contributions::FileSymbolContributions,
    item_tree::ItemTree,
    semantic_index::{FileSemanticIndex, ScopeBindings},
};

// ── Db trait ─────────────────────────────────────────────────────────────────

/// Database trait for `compiler2_hir` queries — the base of the compiler2
/// `Db` trait chain.
///
/// Provides the source-root table (the packages, their files, and their
/// dependency edges) plus the compile-cache seed inputs ([`inputs`]). Use
/// `file_semantic_index` for HIR queries.
#[salsa::db]
pub trait Db: salsa::Database {
    /// The ordered set of source roots in this database.
    ///
    /// See [`baml_base::SourceRootTable`] for the order invariant
    /// (`Stdlib` < `Dependency` < `Workspace` < `Dynamic`).
    fn source_roots(&self) -> baml_base::SourceRootTable;

    /// Per-file throw-analysis facts seeded from a previous compile.
    ///
    /// When present, `throw_inference::file_throw_facts` returns the seeded
    /// facts for a file instead of re-walking its body. Defaults to `None`:
    /// every other database compiles honestly.
    fn seeded_throw_facts(&self) -> Option<inputs::SeededThrowFacts> {
        None
    }

    /// The stdlib packages' resolved typed interfaces from a previous compile,
    /// keyed by package name.
    ///
    /// When present, `package_interface::package_interface` returns the seeded
    /// interface for a stdlib package instead of re-deriving it from source —
    /// removing the cold-typecheck floor a fresh process otherwise pays to
    /// re-normalize every stdlib signature/class/alias before it can typecheck
    /// user code. The stdlib is a compiler-build constant (no user file can
    /// contribute to a stdlib package), so harnesses with a precomputed stdlib
    /// prefix can seed it once per database. Defaults to `None`: every other
    /// database compiles honestly.
    fn seeded_stdlib_interface(&self) -> Option<inputs::SeededStdlibInterface> {
        None
    }

    /// Build the serialized `InlineMirSection` payload (and the ordered list of
    /// dependency `SourceRoot`s matching its `DepSlot`s, starting with `root` at
    /// `DepSlot::SELF`) for `root`'s exported `inline function`s when exporting
    /// `.bmeta` (BEP-105).
    ///
    /// Implemented by databases that include `baml_compiler2_mir` (such as
    /// `ProjectDatabase` and MIR test DBs). Pure HIR-TY unit tests return `None`,
    /// leaving `BcuMeta::inline_mir` empty.
    fn export_inline_mir_bytes(
        &self,
        _root: baml_base::SourceRoot,
    ) -> Option<(Vec<baml_base::SourceRoot>, Vec<u8>)> {
        None
    }

    /// Per-function `callable_throws` values from a previous compile, keyed by
    /// (source path, item-tree `LocalItemId`).
    ///
    /// When present, `callable::callable_throws` returns the seeded `Ty` for a
    /// clean function instead of inferring its body. Cutting `callable_throws`
    /// removes the last cold `infer_scope_types` pull a dirty file otherwise
    /// forces on its clean callees. Defaults to `None`: every other database
    /// infers honestly.
    fn seeded_callable_throws(&self) -> Option<inputs::SeededCallableThrows> {
        None
    }

    /// Where the language packages are installed (see
    /// [`package::lang_roots`]). Defaults to `None`: a database with no
    /// stdlib knows no language package, and every identity test against
    /// one is `false`.
    fn lang_roots_input(&self) -> Option<inputs::LangRootsInput> {
        None
    }
}

// ── compiler2_all_files ───────────────────────────────────────────────────────

/// Returns all files visible to compiler2 queries, in source-root table order.
///
/// `Stdlib` roots come FIRST and `Dynamic` roots LAST (the table's order
/// invariant): everything
/// assigned by whole-program iteration order downstream (emit's
/// `GlobalIndex`/`ObjectIndex` slots) then gives the
/// stdlib a stable prefix of every index space, independent of user code.
/// That stability is what lets a precompiled stdlib `Program` slice (keyed
/// only by compiler build) be spliced into any project's compile. User edits
/// only ever shift *user* indices.
///
/// Whole-program consumers only (check drivers, emit, MIR tags, caches).
/// Package-scoped readers use `root.files(db)` so edits in one root cannot
/// invalidate another package's file-set-derived queries.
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

// ── file_ast ──────────────────────────────────────────────────────────────────

/// The syntax-tree → AST lowering output for one file: top-level items plus
/// the lowering diagnostics and `env.*` references produced along the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAst {
    pub items: Vec<baml_compiler2_ast::Item>,
    pub diagnostics: Vec<baml_compiler2_ast::LoweringDiagnostic>,
    pub env_var_refs: Vec<baml_compiler2_ast::EnvVarRef>,
}

/// Syntax-tree → AST lowering for one file, computed once and shared.
///
/// Salsa-tracked because several different consumers need a file's AST items:
/// `file_semantic_index` and the LSP check pass.
/// Before this query existed each of them re-lowered the syntax tree from
/// scratch; the repeated tree traversal was ~31% of cold-compile CPU on the
/// test corpus (see `crates/tools_compile_profile/README.md`, July 2026 audit).
#[salsa::tracked(returns(ref))]
pub fn file_ast(db: &dyn Db, file: SourceFile) -> FileAst {
    let tree = baml_parser::typed_tree(db, file);
    // Root-relative: the path names the file's `$init_test_…` function, which
    // is part of the package's unit and must not carry the checkout's location.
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
        // Both test forms lower into a per-file registrar and the global that
        // holds it. Remove them before
        // building HIR so their entire subtree (including nested/catch
        // lambdas) is absent from code, constants, and package interfaces.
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
        // The package's first test file also declares the package's list of
        // them. Only a file with tests asks, so a file without depends on
        // nothing package-wide here.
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

/// The files of package `root` that declare top-level tests, ordered by
/// root-relative path: the order the package's `$tests` lists them in, and so
/// the order their tests are discovered in.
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

/// The hash of the text of `file` that the value of a `quote` in it has, or `None`
/// for a file without a `quote`.
#[salsa::tracked(returns(clone))]
pub fn quote_text_hash(db: &dyn Db, file: SourceFile) -> Option<String> {
    let tree = baml_parser::typed_tree(db, file);
    baml_compiler2_ast::lower_tree::has_quotes(&tree)
        .then(|| baml_base::expansion::text_hash(tree.text()))
}

// ── file_semantic_index ───────────────────────────────────────────────────────

/// Coarse per-file query — always re-runs on file change (`no_eq`).
///
/// Projection queries (`file_symbol_contributions`, `file_item_tree`,
/// `scope_bindings`) provide Salsa early-cutoff via `Arc` equality.
#[salsa::tracked(returns(ref), no_eq)]
pub fn file_semantic_index(db: &dyn Db, file: SourceFile) -> FileSemanticIndex<'_> {
    let file_range = text_size::TextRange::up_to(text_size::TextSize::of(file.text(db)));
    // Syntax-tree → AST lowering is shared via `file_ast` instead of being redone here.
    let ast = file_ast(db, file);

    let builder = SemanticIndexBuilder::new(db, file);
    builder
        .with_lowering_diagnostics(ast.diagnostics.clone())
        .build(&ast.items, file_range)
}

// ── Projection helpers ────────────────────────────────────────────────────────
//
// These are plain functions (not Salsa-tracked) that extract fields from the
// `FileSemanticIndex`. The early-cutoff is achieved at the level of
// `namespace_items` / `package_items` which use `PartialEq` on their results.

/// Returns the symbol contributions for a file (clones the Arc — O(1)).
///
/// Not tracked — callers that need Salsa cut-off should use the
/// `namespace_items` query which re-reads this and uses `PartialEq`.
pub fn file_symbol_contributions(
    db: &dyn Db,
    file: SourceFile,
) -> Arc<FileSymbolContributions<'_>> {
    let index = file_semantic_index(db, file);
    Arc::clone(&index.symbol_contributions)
}

/// Returns the item tree for a file (clones the Arc — O(1)).
///
/// Not tracked — the item tree is cached via `file_semantic_index`.
///
/// `pub(crate)`: the raw `ItemTree` is an implementation detail behind the
/// [`item_data`] firewall. Consumers use the enumeration
/// (`file_classes`/`file_functions`/…) and lookup (`class_data`/
/// `function_data`/…) queries there, never the tree itself.
pub(crate) fn file_item_tree(db: &dyn Db, file: SourceFile) -> Arc<ItemTree> {
    let index = file_semantic_index(db, file);
    Arc::clone(&index.item_tree)
}

/// Returns the item-tree source map for a file.
///
/// `pub(crate)`: spans are served by the per-item `*_source_map` queries in
/// [`item_data`].
pub(crate) fn file_item_tree_source_map(
    db: &dyn Db,
    file: SourceFile,
) -> Arc<crate::item_tree::ItemTreeSourceMap> {
    let index = file_semantic_index(db, file);
    Arc::clone(&index.item_tree_source_map)
}

/// Returns the `ScopeBindings` for a given scope.
///
/// Not tracked — callers use the pre-interned `ScopeId` to look up bindings.
pub fn scope_bindings_query<'db>(
    db: &'db dyn Db,
    scope_id: crate::scope::ScopeId<'db>,
) -> ScopeBindings {
    let file = scope_id.file(db);
    let index = file_semantic_index(db, file);
    let local_id = scope_id.file_scope_id(db);
    index.scope_bindings[local_id.index() as usize].clone()
}

/// Returns the env var references found in a file's expression bodies.
pub fn file_env_var_refs(db: &dyn Db, file: SourceFile) -> &[baml_compiler2_ast::EnvVarRef] {
    &file_ast(db, file).env_var_refs
}
