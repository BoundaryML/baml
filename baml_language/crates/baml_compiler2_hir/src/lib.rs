//! `baml_compiler2_hir` — Scope-tree-based HIR for the compiler2 pipeline.
//!
//! `file_semantic_index` walks a file's AST once and records its scope tree,
//! its items, its local bindings and the names it contributes to its
//! namespace. It re-runs on every edit, so everything read across items goes
//! through queries whose results compare equal when nothing they say changed:
//!
//! - [`item_data`]: one item's signature, and the lists of a file's items;
//! - [`body`]: one item's body;
//! - [`namespace`] and [`package`]: names, merged across files.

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
mod item_tree;
pub mod loc;
pub mod namespace;
pub mod package;
pub mod resolve;
pub mod scope;
pub mod semantic_index;
pub mod signature;
pub mod type_ref;
pub mod unrun_macros;

use baml_base::SourceFile;

use crate::{
    builder::SemanticIndexBuilder, contributions::FileSymbolContributions,
    semantic_index::FileSemanticIndex,
};

/// Database trait for `compiler2_hir` queries — the base of the compiler2
/// `Db` trait chain.
///
/// Provides the source-root table (the packages, their files, and their
/// dependency edges) plus the owner-set inputs ([`inputs`]). Use
/// `file_semantic_index` for HIR queries.
#[salsa::db]
pub trait Db: salsa::Database {
    fn source_roots(&self) -> baml_base::SourceRootTable;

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

    fn lang_roots_input(&self) -> Option<inputs::LangRootsInput> {
        None
    }
}

/// Returns all files visible to compiler2 queries, in source-root table order.
///
/// `Stdlib` roots come FIRST and `Dynamic` roots LAST (the table's order
/// invariant): everything assigned by whole-program iteration order downstream
/// (emit's `GlobalIndex`/`ObjectIndex` slots) then gives the stdlib a stable
/// prefix of every index space, independent of user code.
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

/// The syntax-tree → AST lowering output for one file: top-level items plus
/// the lowering diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAst {
    pub items: Vec<baml_compiler2_ast::Item>,
    pub diagnostics: Vec<baml_compiler2_ast::LoweringDiagnostic>,
}

/// Syntax-tree → AST lowering for one file, computed once and shared.
///
/// Salsa-tracked because several different consumers need a file's AST items:
/// `file_semantic_index`, the item queries and the check pass.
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
    let (mut items, diagnostics, _) = baml_compiler2_ast::lower_tree::lower_file_with_stdlib(
        &tree,
        Some(path.as_path()),
        Some(&test_owner),
        is_stdlib,
    );
    if package.root.exclude_tests(db) {
        // Both test forms lower into a per-file registrar and the global that
        // holds it. Remove them before building HIR so their entire subtree (including nested/catch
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
    FileAst { items, diagnostics }
}

#[salsa::tracked(returns(ref))]
fn package_test_files(db: &dyn Db, root: baml_base::SourceRoot) -> Vec<SourceFile> {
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

/// The scope tree, items and bindings of one file. Re-runs on every edit of
/// it (`no_eq`).
#[salsa::tracked(returns(ref), no_eq)]
pub fn file_semantic_index(db: &dyn Db, file: SourceFile) -> FileSemanticIndex<'_> {
    // Reading the text here, not only its AST, makes every edit re-run this
    // query, so that a span taken from it is never stale.
    let file_range = text_size::TextRange::up_to(text_size::TextSize::of(file.text(db)));
    SemanticIndexBuilder::new(db, file).build(&file_ast(db, file).items, file_range)
}

/// The names a file adds to its namespace, with the spans they are declared
/// at. Not a query of its own: `namespace_items` compares what it reads here.
pub fn file_symbol_contributions(db: &dyn Db, file: SourceFile) -> &FileSymbolContributions<'_> {
    &file_semantic_index(db, file).symbol_contributions
}

#[cfg(test)]
mod ownership_tests {
    use baml_base::{
        FileId, Name, SourceFile, SourcePath, SourceRoot, SourceRootKind, SourceRootTable,
    };
    use baml_compiler2_ast as ast;
    use salsa::Setter;

    use crate::{
        Db, file_semantic_index,
        item_data::{class_data, file_classes, file_functions, file_lets, function_data, let_data},
        semantic_index::{ExprMetadataKey, ExprMetadataScope, PathResolution},
    };

    #[salsa::db]
    struct TestDb {
        storage: salsa::Storage<TestDb>,
        roots: Option<SourceRootTable>,
    }

    impl Default for TestDb {
        fn default() -> Self {
            let mut db = Self {
                storage: salsa::Storage::default(),
                roots: None,
            };
            db.roots = Some(SourceRootTable::new(&db, Vec::new()));
            db
        }
    }

    #[salsa::db]
    impl salsa::Database for TestDb {}

    #[salsa::db]
    impl Db for TestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("table present")
        }
    }

    #[test]
    fn hir_propagates_ownership_metadata_and_capture_resolution() {
        let mut db = TestDb::default();
        let root = SourceRoot::new(
            &db,
            SourceRootKind::Workspace,
            Some(Name::new("app")),
            Vec::new(),
            None,
            Vec::new(),
        );

        let src = r#"
global LIMIT: int = 10;

class Store {
  mut items: int[]
  name: string
}

function work(own s: Store, mut n: int) -> int lends { s.name } {
  own local_s = s;
  borrow mut ref_n = n;
  borrow Store { mut items, name } = local_s;
  let cb = () -> |mut local_s| {
    let _ = binding_lifetime ref_n;
    local_s.items
  };
  lend local_s.name;
}
"#;
        let file = SourceFile::new(
            &db,
            src.to_string(),
            SourcePath::new("main.baml").unwrap(),
            FileId::new(0),
            root,
        );
        root.set_files(&mut db).to(vec![file]);
        let table = db.roots.unwrap();
        table.set_roots(&mut db).to(vec![root]);

        // Global LetData
        let lets = file_lets(&db, file);
        assert_eq!(lets.len(), 1);
        let gd = let_data(&db, lets[0]);
        assert_eq!(gd.origin, ast::LetOrigin::Global);

        // Class FieldData.is_mut
        let classes = file_classes(&db, file);
        let cd = class_data(&db, classes[0]);
        assert!(cd.fields[0].is_mut);
        assert!(!cd.fields[1].is_mut);

        // Function FunctionParamData.ownership & FunctionData.lends
        let funcs = file_functions(&db, file);
        let fd = function_data(&db, funcs[0]);
        assert_eq!(fd.params[0].ownership, ast::ParamOwnership::Own);
        assert_eq!(fd.params[1].ownership, ast::ParamOwnership::Mut);
        assert!(fd.lends.is_some());

        // SemanticIndex: local bindings, explicit captures,
        // and binding_lifetime resolves path without adding a closure capture.
        let index = file_semantic_index(&db, file);
        let fn_scope = index
            .scopes
            .iter()
            .position(|s| s.name.as_deref() == Some("work"))
            .expect("work scope");
        let fn_bindings = &index.scope_bindings[fn_scope].bindings;
        for name in ["local_s", "ref_n", "items", "name"] {
            assert!(
                fn_bindings.iter().any(|b| b.name.as_str() == name),
                "expected local binding `{name}`"
            );
        }

        // Find the lambda scope and check its explicit captures & runtime captures.
        let (lambda_idx, _) = index
            .scopes
            .iter()
            .enumerate()
            .find(|(_, s)| s.kind == crate::scope::ScopeKind::Lambda)
            .expect("lambda scope");
        let lambda_bindings = &index.scope_bindings[lambda_idx];
        assert_eq!(lambda_bindings.explicit_captures.len(), 1);
        assert_eq!(
            lambda_bindings.explicit_captures[0].mode,
            ast::CaptureMode::Mut
        );
        assert!(lambda_bindings.explicit_captures[0].root_binding.is_some());
        // `local_s` is captured, `ref_n` (only inside `binding_lifetime`) is NOT captured!
        assert!(
            lambda_bindings
                .captures
                .iter()
                .any(|(name, _)| name.as_str() == "local_s")
        );
        assert!(
            !lambda_bindings
                .captures
                .iter()
                .any(|(name, _)| name.as_str() == "ref_n"),
            "binding_lifetime must not pollute closure runtime captures"
        );

        // Still, the path inside `binding_lifetime ref_n` MUST resolve to Local(...)!
        let crate::body::FunctionBody::Expr(expr_body) = crate::body::function_body(&db, funcs[0])
        else {
            panic!("expected expr body");
        };
        let bl_target = expr_body
            .exprs
            .iter()
            .find_map(|(_, e)| match e {
                ast::Expr::BindingLifetime { target } => Some(*target),
                _ => None,
            })
            .expect("binding_lifetime expr");
        let lambda_scope_id = crate::scope::FileScopeId::new(u32::try_from(lambda_idx).unwrap());
        let res = index.path_resolution(ExprMetadataKey::new(
            ExprMetadataScope::Body(lambda_scope_id),
            bl_target,
        ));
        assert!(
            matches!(res, Some(PathResolution::Local(_))),
            "binding_lifetime target must resolve to Local binding, got {res:?}"
        );
    }
}
