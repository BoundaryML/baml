//! Test helpers for compiling BAML source into bytecode.
//!
//! These utilities panic on compile errors, so they are appropriate for test
//! code only. Production callers check through [`crate::CheckedWorld`] and
//! render a refused world's errors.
//!
//! # These are for white-box tests, not behavior tests
//!
//! Reach for these only when the *subject* of the test is something Rust can
//! see but BAML cannot: emitted bytecode, VM/heap state, salsa invalidation,
//! diagnostics, or a host-boundary value.
//!
//! If the test just compiles some BAML, runs a function, and asserts the
//! returned value or a catchable throw, it does not belong in Rust at all —
//! write it as a `test` block in `crates/baml_tests/baml_src/`, where the whole
//! corpus compiles once instead of once per test. See
//! `baml_language/TEST_INSTRUCTIONS.md` ("Where does a new test go?").
//!
//! # Two flavors: honest and prefix-accelerated
//!
//! The stdlib is the same ~50 files on every compile, so re-deriving it per
//! test is pure waste — and under `cargo nextest`, which runs each test in its
//! own process, no in-process cache can amortize it. The fix is a
//! [`StdlibPrefix`]: the stdlib's typed interfaces plus each of its packages'
//! compiled output, built once per toolchain by a build script (see
//! `baml_tests::stdlib_prefix`) and handed to the compile helpers.
//!
//! - [`compile_source`] and friends derive everything honestly. They are the
//!   reference implementation, and the control arm the equivalence oracle in
//!   `baml_tests` compares the fast path against. They are not deprecated.
//! - [`compile_source_with_prefix`] and friends link the prefix's stdlib
//!   packages in. The output is **byte-identical** to the honest path (pinned
//!   by that oracle) because the stdlib *sources* stay in the database — only
//!   its interface derivation and its packages' emit are skipped.
//!
//! Keeping the sources is load-bearing, not incidental. A database that mounts
//! the stdlib as a source-less precompiled package (what
//! [`ProjectDatabase::ensure_precompiled_stdlib`] builds, and what
//! runtime `reflect.Package.compile` uses) is much faster still, but it is
//! not a faithful substitute: with no stdlib bodies to look through, a direct
//! sysop call is emitted as `Call` instead of `SysOp`, and checks that
//! walk stdlib bodies or declaration sites go quiet. Emit helpers therefore
//! never use that mode.

use std::path::Path;

use baml_base::{Name, SourceFile, SourceRoot, SourceRootKind};
use baml_compiler_diagnostics::{Diagnostic, Severity};
pub use baml_compiler2_emit::OptLevel;
use bex_vm_types::Program;

use crate::{
    ProjectDatabase, SourceRootSpec,
    check::{ProjectDiagnostics, collect_compiler2_diagnostics_narrowed},
    collect_diagnostics,
    program::CheckedWorld,
    stdlib_prefix::StdlibPrefix,
};

/// A fresh database with the stdlib installed and one empty, unnamed
/// `Workspace` root (path `.`).
fn workspace_db() -> (ProjectDatabase, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(".", SourceRootKind::Workspace))
        .unwrap_or_else(|err| unreachable!("a fresh database has no workspace root: {err}"));
    (db, root)
}

/// Set up a test database from BAML source code: the stdlib, a `Workspace`
/// root, and `source` as `test.baml` in it.
pub fn setup_test_db(source: &str) -> ProjectDatabase {
    let (mut db, root) = workspace_db();
    db.add_or_update_file_in(root, Path::new("test.baml"), source);
    db
}

/// Assert that the test's own sources check: no error diagnostic in a
/// workspace file, and none without a span.
#[track_caller]
pub fn assert_no_diagnostic_errors(db: &ProjectDatabase) {
    let diagnostics = collect_diagnostics(db);

    let user_file_ids: std::collections::HashSet<_> =
        db.workspace_files().iter().map(|f| f.file_id(db)).collect();

    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .filter(|d| {
            d.primary_span()
                .is_none_or(|span| user_file_ids.contains(&span.file_id))
        })
        .collect();
    assert_clean(&errors);
}

/// The world `root` heads, admitted by its check; a refused world panics with
/// every error rendered.
#[track_caller]
fn checked_world<'db>(
    diagnostics: &ProjectDiagnostics<'db>,
    root: SourceRoot,
) -> CheckedWorld<'db> {
    CheckedWorld::check(diagnostics, root)
        .unwrap_or_else(|refused| panic!("{}", errors_message(refused.errors())))
}

/// Compile BAML source with default optimization (`OptLevel::One`).
pub fn compile_source(source: &str) -> Program {
    compile_source_with_opt(source, OptLevel::One)
}

/// Compile BAML source with a specific optimization level.
pub fn compile_source_with_opt(source: &str, opt: OptLevel) -> Program {
    let (mut db, root) = workspace_db();
    db.add_or_update_file_in(root, Path::new("test.baml"), source);
    checked_world(&ProjectDiagnostics::collect(&db), root)
        .compile(opt)
        .expect("compile should succeed for valid test source")
}

/// Set up a test database whose stdlib interface derivation is served from
/// `prefix` instead of re-derived from source.
///
/// The stdlib *sources* stay in the database, so name resolution, sysop
/// recognition and every body-walking check behave exactly as they do without
/// a prefix — only the per-package `PackageInterface` derivation is skipped.
pub fn setup_test_db_with_prefix(prefix: &StdlibPrefix, source: &str) -> ProjectDatabase {
    let (mut db, root) = workspace_db_with_prefix(prefix);
    db.add_or_update_file_in(root, Path::new("test.baml"), source);
    db
}

/// [`workspace_db`] with the stdlib interface derivation served from
/// `prefix`. The stdlib sources are still installed (see the module docs on
/// why that is load-bearing); only the per-package `PackageInterface`
/// derivation reads the seed.
fn workspace_db_with_prefix(prefix: &StdlibPrefix) -> (ProjectDatabase, SourceRoot) {
    let (mut db, root) = workspace_db();
    db.set_seeded_stdlib_interface(prefix.interfaces.clone());
    (db, root)
}

/// [`setup_test_db_with_prefix`] for a project of several files, for tests
/// that need cross-file or namespaced (`ns_<name>/`) layout.
pub fn setup_multi_file_db_with_prefix(
    prefix: &StdlibPrefix,
    files: &[(&str, &str)],
) -> ProjectDatabase {
    let (mut db, root) = workspace_db_with_prefix(prefix);
    db.add_or_update_files_in(
        root,
        files
            .iter()
            .map(|(path, content)| (Path::new(*path), *content)),
    );
    db
}

/// Diagnostics for the project's **user** files only.
///
/// [`collect_diagnostics`] deliberately re-checks every file on every call,
/// because narrowing the set on a long-lived, edited database could serve stale
/// diagnostics for a clean file that depends on a changed signature. A test
/// database is neither long-lived nor edited: it is populated once and read
/// once, so nothing can be stale and the stdlib's ~50 files — which no test
/// asserts on, and which the callers below already filter out — need not be
/// checked at all.
///
/// The package-level pass runs too, so cross-file duplicate and shadow
/// diagnostics (which belong to no single file) are not lost.
pub fn check_user_files(db: &ProjectDatabase) -> Vec<Diagnostic> {
    let files = db.workspace_files();
    let mut diagnostics: Vec<Diagnostic> =
        files.iter().flat_map(|file| db.check_file(*file)).collect();
    diagnostics.extend(crate::check::package_level_diagnostics(db, &files));
    // Same total order [`collect_diagnostics`] imposes, so a caller that
    // snapshots the list sees no difference from narrowing the checked set.
    crate::check::sort_diagnostics(&mut diagnostics);
    diagnostics
}

/// Panic with every error rendered, or return if there are none.
#[track_caller]
fn assert_clean(errors: &[&Diagnostic]) {
    assert!(
        errors.is_empty(),
        "{}",
        errors_message(errors.iter().copied())
    );
}

/// Every error, one numbered line each.
fn errors_message<'a>(errors: impl IntoIterator<Item = &'a Diagnostic>) -> String {
    use std::fmt::Write;

    let mut msg = String::from("Compilation produced diagnostic errors:\n");
    for (i, err) in errors.into_iter().enumerate() {
        let _ = writeln!(
            msg,
            "  {}. [{}] {}",
            i + 1,
            err.code(),
            err.message_with_primary_label()
        );
    }
    msg
}

/// [`assert_no_diagnostic_errors`] over [`check_user_files`].
#[track_caller]
pub fn assert_no_user_diagnostic_errors(db: &ProjectDatabase) {
    let diagnostics = check_user_files(db);
    let errors: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .collect();
    assert_clean(&errors);
}

/// [`compile_source_with_opt`] accelerated by `prefix`.
///
/// Byte-identical to the honest path — pinned by the equivalence oracle in
/// `baml_tests` — because the prefix only replaces work whose inputs are the
/// stdlib sources that are still present in the database.
///
/// # Panics
///
/// If `opt` differs from the level `prefix` was built at: the stdlib packages
/// it serves and the user package linked with them must be lowered the same
/// way.
pub fn compile_source_with_prefix(prefix: &StdlibPrefix, source: &str, opt: OptLevel) -> Program {
    compile_multi_file_with_prefix(prefix, &[("test.baml", source)], opt)
}

/// [`compile_multi_file`] accelerated by `prefix`. See
/// [`compile_source_with_prefix`] for the guarantees and the panic.
pub fn compile_multi_file_with_prefix(
    prefix: &StdlibPrefix,
    files: &[(&str, &str)],
    opt: OptLevel,
) -> Program {
    assert_eq!(
        prefix.opt, opt,
        "stdlib prefix was lowered at {:?} but the caller asked to compile at {opt:?}; \
         the served stdlib packages and the user package linked with them must agree",
        prefix.opt
    );
    let (mut db, root) = workspace_db_with_prefix(prefix);
    db.add_or_update_files_in(
        root,
        files
            .iter()
            .map(|(path, content)| (Path::new(*path), *content)),
    );
    // The stdlib's check is the prefix's: `build_stdlib_prefix` emits only a
    // stdlib that checked clean, so only the test's own files are checked.
    let user_files: std::collections::HashSet<SourceFile> =
        db.workspace_files().into_iter().collect();
    let diagnostics =
        collect_compiler2_diagnostics_narrowed(&db, &|file| user_files.contains(&file), Vec::new());
    checked_world(&diagnostics.merged, root)
        .compile_with(opt, prefix)
        .expect("compile should succeed for valid test source")
}

/// Compile multiple BAML files at the given relative paths in one project.
/// Use when a test needs cross-file or namespaced (`ns_<name>/`) layout,
/// which `compile_source`'s single-file helper can't express.
pub fn compile_multi_file(files: &[(&str, &str)]) -> Program {
    let (mut db, root) = workspace_db();
    db.add_or_update_files_in(
        root,
        files
            .iter()
            .map(|(path, content)| (Path::new(*path), *content)),
    );
    checked_world(&ProjectDiagnostics::collect(&db), root)
        .compile(OptLevel::One)
        .expect("compile should succeed for valid test source")
}

// ── Root-aware fixture builders ─────────────────────────────────────────────

/// Test-database conveniences over [`ProjectDatabase`]'s source-root API.
///
/// Test fixtures overwhelmingly want one thing: a stdlib-equipped database
/// with a single `Workspace` root that files are dropped into by path, plus
/// the occasional source-bearing dependency package. This trait spells that
/// out once so fixtures read `db.workspace(root)` / `db.file(path, text)`
/// instead of repeating the root bookkeeping. It is test support only —
/// production code adds roots and files explicitly.
pub trait TestDbExt {
    /// Install the stdlib sources (if not yet installed) and add an unnamed
    /// `Workspace` root at `root` — the package the default spelling `user`
    /// displays.
    ///
    /// # Panics
    ///
    /// Panics if `root` is rejected (see [`crate::SourceRootError`]), or if
    /// a non-stdlib root was added before the stdlib.
    fn workspace(&mut self, root: &Path) -> SourceRoot;

    /// Add a source-bearing `Dependency` root for `package` at
    /// `<builtin>/<package>`.
    ///
    /// The `<builtin>/` prefix is deliberate: it is the emit layer's wire
    /// contract for non-workspace units, so files added under this root
    /// (`db.file("<builtin>/<package>/lib.baml", ...)`) ride the same emit
    /// group as the stdlib and can be captured as a mountable
    /// `PackageInterface` blob plus symbolic compilation units.
    ///
    /// # Panics
    ///
    /// Panics if `package` is already served by another root or a mounted
    /// blob (see [`crate::SourceRootError`]).
    fn dependency(&mut self, package: &str) -> SourceRoot;

    /// Mount a serialized `PackageInterface` as a source-less package reached
    /// from the workspace root under `alias` — the runtime compiler's shape:
    /// a `Dynamic` root at `<builtin>/<alias>` served from the blob, plus the
    /// edge. Errors are the database's own ([`crate::SourceRootError`]).
    fn try_mount(
        &mut self,
        alias: &str,
        blob: Vec<u8>,
    ) -> Result<SourceRoot, crate::SourceRootError>;

    /// [`Self::try_mount`], panicking on refusal.
    fn mount(&mut self, alias: &str, blob: Vec<u8>) -> SourceRoot {
        self.try_mount(alias, blob)
            .unwrap_or_else(|err| panic!("cannot mount `{alias}`: {err}"))
    }

    /// The package the workspace root reaches by the edge `name` — a
    /// dependency added by [`Self::dependency`], a mount by [`Self::mount`],
    /// or a language package under its fixed name (`"baml"`, `"reflect"`),
    /// which every workspace root carries as edges. Names live on edges:
    /// this reads the workspace's.
    ///
    /// # Panics
    ///
    /// Panics without a workspace root, or when no edge of it is called
    /// `name`.
    fn dependency_named(&self, name: &str) -> SourceRoot;

    /// Add or update the file at `path`, owned by the live root whose path is
    /// the longest prefix of `path`; a path under no root (e.g. the bare
    /// `test.baml` most fixtures use) goes to the `Workspace` root.
    ///
    /// # Panics
    ///
    /// Panics if `path` is under no root and the database has no `Workspace`
    /// root — call [`TestDbExt::workspace`] first.
    fn file(&mut self, path: impl AsRef<Path>, text: &str) -> SourceFile;
}

impl TestDbExt for ProjectDatabase {
    fn workspace(&mut self, root: &Path) -> SourceRoot {
        self.ensure_stdlib_sources();
        self.add_source_root(SourceRootSpec::new(root, SourceRootKind::Workspace))
            .unwrap_or_else(|err| {
                panic!(
                    "cannot add the workspace source root at `{}`: {err}",
                    root.display()
                )
            })
    }

    fn dependency(&mut self, package: &str) -> SourceRoot {
        let workspace = self.workspace_root().unwrap_or_else(|| {
            panic!("`TestDbExt::dependency(\"{package}\")` needs a workspace root to depend on it")
        });
        let root = self
            .add_source_root(
                SourceRootSpec::new(format!("<builtin>/{package}"), SourceRootKind::Dependency)
                    .named(Name::new(package)),
            )
            .unwrap_or_else(|err| {
                panic!("cannot add the dependency source root `{package}`: {err}")
            });
        self.add_dependency(
            workspace,
            baml_base::Dependency {
                name: Name::new(package),
                root,
            },
        )
        .unwrap_or_else(|err| panic!("cannot depend on `{package}`: {err}"));
        root
    }

    fn dependency_named(&self, name: &str) -> SourceRoot {
        let workspace = self.workspace_root().unwrap_or_else(|| {
            panic!("`TestDbExt::dependency_named(\"{name}\")` needs a workspace root whose edge to read")
        });
        baml_compiler2_hir::package::dependency_named(self, workspace, &Name::new(name))
            .unwrap_or_else(|| panic!("the workspace reaches no package as `{name}`"))
    }

    fn try_mount(
        &mut self,
        alias: &str,
        blob: Vec<u8>,
    ) -> Result<SourceRoot, crate::SourceRootError> {
        let workspace = self.workspace_root().unwrap_or_else(|| {
            panic!("`TestDbExt::mount(\"{alias}\")` needs a workspace root to mount into")
        });
        let root = self.add_source_root(
            SourceRootSpec::new(format!("<builtin>/{alias}"), SourceRootKind::Dynamic)
                .named(Name::new(alias))
                .served_from(blob),
        )?;
        self.add_dependency(
            workspace,
            baml_base::Dependency {
                name: Name::new(alias),
                root,
            },
        )?;
        Ok(root)
    }

    fn file(&mut self, path: impl AsRef<Path>, text: &str) -> SourceFile {
        let path = path.as_ref();
        let root = self
            .source_root_for_path(path)
            .or_else(|| self.workspace_root())
            .unwrap_or_else(|| {
                panic!(
                    "no source root owns `{}` and the database has no workspace root; \
                     call `TestDbExt::workspace` (or `db_with_root`) first",
                    path.display()
                )
            });
        self.add_or_update_file_in(root, path, text)
    }
}

#[cfg(test)]
mod contract_rules {
    use std::sync::Arc;

    use baml_compiler2_hir::contributions::Definition;
    use baml_compiler2_mir::{
        BcuLookup, BcuModule, BcuResolver, FuncId, InlineCallee, MirFunction, MirFunctionKind,
        ModuleInterner, Operand, Place, Rule, RuntimeTy, Rvalue, StatementKind, Subject,
        Terminator,
    };

    use super::*;

    struct LoweredFunc {
        root: SourceRoot,
        module: Arc<BcuModule>,
        func_id: FuncId,
        mir: MirFunction,
    }

    impl LoweredFunc {
        fn callee(&self) -> InlineCallee {
            InlineCallee::Func(self.func_id)
        }
    }

    /// Run `test` on a copy of `name`'s MIR at `O0`, from `source`.
    fn with_lowered(source: &str, name: &str, test: impl FnOnce(&ProjectDatabase, LoweredFunc)) {
        let db = setup_test_db(source);
        assert_no_diagnostic_errors(&db);
        let lowered = lowered(&db, name);
        test(&db, lowered);
    }

    /// A copy of `name`'s MIR at `O0`, along with its package's [`BcuModule`]
    /// and [`FuncId`].
    fn lowered(db: &ProjectDatabase, name: &str) -> LoweredFunc {
        let root = db.workspace_files()[0].source_root(db);
        let Some(Definition::Function(function)) =
            baml_compiler2_hir::package::package_items(db, root)
                .lookup_value(&[], &Name::new(name))
        else {
            panic!("the source declares `{name}`")
        };
        let module = baml_compiler2_mir::lower_package(db, root, OptLevel::Zero)
            .as_ref()
            .unwrap_or_else(|error| panic!("`{name}` lowers: {error:?}"))
            .clone();
        let func_id = baml_compiler2_mir::func_id_for_function(db, root, function)
            .unwrap_or_else(|| panic!("`{name}` has a FuncId"));
        let mir = module
            .funcs
            .get_local(func_id)
            .unwrap_or_else(|| panic!("`{name}` is a local function"))
            .body
            .clone();
        LoweredFunc {
            root,
            module,
            func_id,
            mir,
        }
    }

    /// Whether the verifier rejects `mir` for `rule`.
    fn rejects<'db>(
        lookup: &(impl BcuLookup<'db> + ?Sized),
        callee: &InlineCallee,
        mir: &MirFunction,
        rule: Rule,
    ) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            baml_compiler2_mir::verify(
                lookup,
                Subject::Function {
                    callee,
                    function: mir,
                },
            );
        }))
        .is_err_and(|panic| {
            panic
                .downcast_ref::<String>()
                .is_some_and(|message| message.starts_with(rule.statement()))
        })
    }

    /// The local `mir`'s one dispatch dispatches on.
    fn receiver_of(mir: &mut MirFunction) -> &mut RuntimeTy {
        let MirFunctionKind::Bytecode(body) = &mut mir.kind else {
            panic!("the function has a body")
        };
        let receiver = body
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                Some(Terminator::VirtualCall {
                    args,
                    ntypeargs,
                    self_arg,
                    ..
                }) => match &args[ntypeargs + self_arg] {
                    Operand::Copy(Place::Local(local)) => Some(*local),
                    _ => None,
                },
                _ => None,
            })
            .expect("the function dispatches");
        &mut body.locals[receiver.0].ty
    }

    #[test]
    fn the_dispatch_rule_reports_exactly_what_the_rewrite_resolves() {
        let source = "interface Shape { function area(self) -> int throws never }\n\
                      class Sq { s: int }\n\
                      implements Shape for Sq { function area(self) -> int throws never { self.s } }\n\
                      class Rc { w: int }\n\
                      implements Shape for Rc { function area(self) -> int throws never { self.w } }\n\
                      function f(s: Shape) -> int { s.area() }\n\
                      function g(a: Sq, b: Sq | Rc) -> int { 0 }\n";
        with_lowered(source, "f", |db, f| {
            let g = lowered(db, "g");
            let declared = |index: usize| match &g.mir.kind {
                MirFunctionKind::Bytecode(body) => body.locals[index].ty.clone(),
                MirFunctionKind::Builtin { .. } => panic!("`g` has a body"),
            };
            let scoped = RuntimeTy::TypeVar(baml_type::ParamTy::new(
                baml_type::SCOPED_PARAM_BIT,
                Name::new("T"),
            ));
            let shape = receiver_of(&mut f.mir.clone()).clone();
            // Unions the checker would absorb into one member are written out.
            let union = |members: [RuntimeTy; 2]| RuntimeTy::Union(members.into());
            // Each receiver type, and whether the dispatch is resolved: an
            // interface value and a `let type` binding stay; a class is a
            // direct call; a union of classes, or of a class and an
            // interface, is split; a union with `unknown` stays.
            let cases = [
                ("Shape", shape.clone(), false),
                ("let type T", scoped, false),
                ("Sq", declared(1), true),
                ("Sq | Rc", declared(2), true),
                ("Shape | Sq", union([shape, declared(1)]), true),
                (
                    "unknown | Sq",
                    union([RuntimeTy::Unknown, declared(1)]),
                    false,
                ),
            ];
            let callee = f.callee();
            for (name, ty, resolved) in cases {
                let mut mir = f.mir.clone();
                *receiver_of(&mut mir) = ty;
                let mut interner = ModuleInterner::from_module(db, f.root, &f.module)
                    .expect("freshly lowered module binds");
                let reported = rejects(&interner, &callee, &mir, Rule::DispatchOperand);
                let changed =
                    baml_compiler2_mir::resolve_dispatches(&mut interner, &callee, &mut mir);
                assert_eq!(reported, resolved, "the rule on a receiver `{name}`");
                assert_eq!(changed, resolved, "the rewrite on a receiver `{name}`");
                let verified = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    baml_compiler2_mir::verify(
                        &interner,
                        Subject::Function {
                            callee: &callee,
                            function: &mir,
                        },
                    );
                }));
                assert!(verified.is_ok(), "the rewritten `{name}` verifies");
            }
        });
    }

    #[test]
    fn a_receiver_with_a_type_variable_is_resolved_only_through_a_blanket_impl() {
        let source = "interface Shape { function area(self) -> int throws never }\n\
                      class Box<T> { v: T }\n\
                      class Cell<T> { v: T }\n\
                      implements<T> Shape for Cell<T> { function area(self) -> int throws never { 1 } }\n\
                      implements Shape for Box<int> { function area(self) -> int throws never { 2 } }\n\
                      function f<T>(s: Shape, c: Cell<T>, b: Box<T>) -> int { s.area() }\n\
                      function g<T>(s: baml.ToString, b: Box<T>) -> string { s.to_string() }\n";
        with_lowered(source, "f", |db, f| {
            let g = lowered(db, "g");
            let declared = |mir: &MirFunction, index: usize| match &mir.kind {
                MirFunctionKind::Bytecode(body) => body.locals[index].ty.clone(),
                MirFunctionKind::Builtin { .. } => panic!("the function has a body"),
            };
            // `Cell<T>` through its blanket impl is one function for every
            // `T`; `Box<T>` has an impl only for `Box<int>`, and `ToString`
            // on it has only the structural default, so both stay.
            let cases = [
                ("Shape on Cell<T>", &f, declared(&f.mir, 2), true),
                ("Shape on Box<T>", &f, declared(&f.mir, 3), false),
                ("ToString on Box<T>", &g, declared(&g.mir, 2), false),
            ];
            for (name, function, ty, resolved) in cases {
                let mut mir = function.mir.clone();
                *receiver_of(&mut mir) = ty;
                let callee = function.callee();
                let mut interner = ModuleInterner::from_module(db, function.root, &function.module)
                    .expect("freshly lowered module binds");
                let reported = rejects(&interner, &callee, &mir, Rule::DispatchOperand);
                let changed =
                    baml_compiler2_mir::resolve_dispatches(&mut interner, &callee, &mut mir);
                assert_eq!(reported, resolved, "the rule on {name}");
                assert_eq!(changed, resolved, "the rewrite on {name}");
            }
        });
    }

    #[test]
    fn an_index_read_on_a_class_names_the_impl_of_each_widened_key_member() {
        let source = "class P { k: int }\n\
                      implements baml.ops.Index<int> for P { type Output = int; function index(self, idx: int) -> int throws never { self.k } }\n\
                      implements baml.ops.Index<string> for P { type Output = int; function index(self, idx: string) -> int throws never { self.k } }\n\
                      function f(p: P, i: 1 | 2) -> int { p[i] }\n\
                      function g(p: P, k: 1 | \"a\") -> int { p[k] }\n";
        let db = setup_test_db(source);
        assert_no_diagnostic_errors(&db);
        let index = |ty: &str| format!("user.<(user.P as baml.ops.Index<{ty}>)>.index");
        // `1 | 2` widens to one key type; `1 | "a"` is split on the key.
        for (name, keys) in [("f", &["int"][..]), ("g", &["int", "string"])] {
            // Lowering ends with the dispatch rewrite, so each is a direct call.
            let func = lowered(&db, name);
            let resolver = BcuResolver::new(&db, func.root, &func.module)
                .expect("freshly lowered module binds");
            let callee = func.callee();
            baml_compiler2_mir::verify(
                &resolver,
                Subject::Function {
                    callee: &callee,
                    function: &func.mir,
                },
            );
            let text = baml_compiler2_mir::pretty::display_function(&resolver, &callee, &func.mir);
            for key in keys {
                assert!(
                    text.contains(&index(key)),
                    "`{name}` calls `Index<{key}>`:\n{text}"
                );
            }
            assert_eq!(
                text.matches("baml.ops.Index<").count(),
                keys.len(),
                "{text}"
            );
        }
    }

    #[test]
    fn a_direct_call_without_its_type_arguments_is_rejected() {
        let source = "function f(m: map<string, int>) -> int { m[\"k\"] }\n";
        with_lowered(source, "f", |db, mut func| {
            let resolver = BcuResolver::new(db, func.root, &func.module)
                .expect("freshly lowered module binds");
            let callee = func.callee();
            assert!(!rejects(&resolver, &callee, &func.mir, Rule::TypeArguments));
            // The `m["k"]` call with its `K` and `V` left out.
            let MirFunctionKind::Bytecode(body) = &mut func.mir.kind else {
                panic!("`f` has a body")
            };
            let (args, ntypeargs) = body
                .blocks
                .iter_mut()
                .find_map(|block| match &mut block.terminator {
                    Some(Terminator::Call {
                        args, ntypeargs, ..
                    }) if *ntypeargs == 2 => Some((args, ntypeargs)),
                    _ => None,
                })
                .expect("`m[\"k\"]` passes `K` and `V`");
            args.drain(..2);
            *ntypeargs = 0;
            assert!(rejects(&resolver, &callee, &func.mir, Rule::TypeArguments));
        });
    }

    #[test]
    fn an_iterator_step_declared_unknown_is_rejected() {
        let source = "function f(xs: int[]) -> int {\n\
                      let t = 0;\n\
                      for (let x in xs) { t += x; }\n\
                      t\n\
                      }\n";
        with_lowered(source, "f", |db, mut func| {
            let resolver = BcuResolver::new(db, func.root, &func.module)
                .expect("freshly lowered module binds");
            let callee = func.callee();
            assert!(!rejects(&resolver, &callee, &func.mir, Rule::NextUnknown));
            // The loop's `next` result declared `unknown` instead of
            // `int | baml.iter.Done`.
            let MirFunctionKind::Bytecode(body) = &mut func.mir.kind else {
                panic!("`f` has a body")
            };
            let result = body
                .blocks
                .iter()
                .find_map(|block| match &block.terminator {
                    Some(Terminator::VirtualCall {
                        method,
                        destination: Place::Local(result),
                        ..
                    }) if method.as_str() == "next" => Some(*result),
                    _ => None,
                })
                .expect("the loop calls `next`");
            body.locals[result.0].ty = RuntimeTy::Unknown;
            assert!(rejects(&resolver, &callee, &func.mir, Rule::NextUnknown));
        });
    }

    #[test]
    fn a_defaulted_parameter_read_as_a_value_is_rejected() {
        let source = "function f(a: int, b: int = a * 2) -> int { a + b }
";
        with_lowered(source, "f", |db, mut func| {
            let resolver = BcuResolver::new(db, func.root, &func.module)
                .expect("freshly lowered module binds");
            let callee = func.callee();
            assert!(!rejects(&resolver, &callee, &func.mir, Rule::MaybeOmitted));
            // The prologue's `take(_2)` read as a plain copy, so the body
            // could see "omitted" as an int.
            let MirFunctionKind::Bytecode(body) = &mut func.mir.kind else {
                panic!("`f` has a body")
            };
            let take = body
                .blocks
                .iter_mut()
                .flat_map(|block| &mut block.statements)
                .find_map(|statement| match &mut statement.kind {
                    StatementKind::Assign { value, .. } if matches!(value, Rvalue::Take(_)) => {
                        Some(value)
                    }
                    _ => None,
                })
                .expect("the prologue takes `b`");
            let Rvalue::Take(place) = take.clone() else {
                unreachable!("found a take")
            };
            *take = Rvalue::Use(Operand::Copy(place));
            assert!(rejects(&resolver, &callee, &func.mir, Rule::MaybeOmitted));
        });
    }

    #[test]
    fn a_rust_function_with_a_default_is_rejected() {
        // A Rust-written declaration is never optimized, so its MIR is
        // verified where lowering makes it. Here `f`'s declaration, with its
        // default, stands as one.
        let source = "function f(a: int, b: int = 1) -> int { a + b }
";
        with_lowered(source, "f", |db, mut func| {
            let resolver = BcuResolver::new(db, func.root, &func.module)
                .expect("freshly lowered module binds");
            let callee = func.callee();
            assert!(!rejects(
                &resolver,
                &callee,
                &func.mir,
                Rule::RustFunctionDefault
            ));
            func.mir.kind = MirFunctionKind::Builtin {
                kind: baml_compiler2_ast::BuiltinKind::Vm,
                native_key: None,
            };
            assert!(rejects(
                &resolver,
                &callee,
                &func.mir,
                Rule::RustFunctionDefault
            ));
        });
    }

    #[test]
    fn a_rust_function_with_a_default_is_a_checker_error() {
        // Only a builtin package may write `$rust_function`: one is added
        // under `<builtin>/`, without touching the standard library.
        let (mut db, _) = workspace_db();
        db.dependency("natives");
        let file = db.file(
            "<builtin>/natives/lib.baml",
            "function f(a: int, b: int = 1) -> int {\n  $rust_function\n}\n\
             function g(a: int, b: int) -> int {\n  $rust_function\n}\n",
        );
        let codes: Vec<String> = db
            .check_file(file)
            .iter()
            .map(|diagnostic| diagnostic.code().to_string())
            .collect();
        assert_eq!(
            codes.iter().filter(|code| code.as_str() == "E0187").count(),
            1,
            "{codes:?}"
        );
    }
}
