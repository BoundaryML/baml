//! Centralized diagnostic collection for BAML projects.
//!
//! Two layers live here:
//!
//! - [`check_file`] — the per-file aggregator: parse + HIR + TIR diagnostics
//!   for a single file, as a plain function over `&dyn baml_compiler2_hir::Db`
//!   (NOT a Salsa query — it calls cached Salsa queries beneath it and
//!   aggregates their results into a `Vec<Diagnostic>`).
//! - the project-level collectors ([`collect_diagnostics`],
//!   [`collect_compiler2_diagnostics`], [`collect_compiler2_diagnostics_narrowed`],
//!   [`collect_package_level_diagnostics`]) and the parallel drivers
//!   ([`check_files_parallel`], [`prime_file_indexes_parallel`]) over
//!   [`ProjectDatabase`], plus its `check()` / `check_file()` methods.
//!
//! ## Per-file pipeline
//!
//! 1. **Parse errors** — via `baml_parser::typed_parse_errors`. Always fast
//!    because parsing is Salsa-cached per file.
//! 2. **HIR2 diagnostics** — stored in `file_semantic_index(...).extra`. These
//!    cover duplicate field/variant/binding names found during scope tree
//!    construction.
//! 3. **TIR2 scope diagnostics** — inference findings per body owner,
//!    resolved to source ranges via the body's source map. Calls
//!    `infer_body` (Salsa-cached per owner) internally.
//! 4. **TIR2 structural diagnostics** — type errors in signatures, class
//!    field annotations, type alias bodies, interface impls (all
//!    Salsa-cached per item).
//!
//! ## Example
//!
//! ```ignore
//! for diag in &collect_compiler2_diagnostics(&db) {
//!     println!("{}", diag.message);
//! }
//! ```

use std::collections::{HashMap, HashSet};

use baml_base::{FileId, SourceFile, Span};
use baml_compiler_diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticPhase, DiagnosticText, Severity, runtime_type,
    typed_parse_error_diagnostic,
};
use baml_compiler2_ast::LoweringDiagnostic;
use baml_compiler2_hir::{
    file_semantic_index,
    scope::{FileScopeId, ScopeKind},
};
use baml_compiler2_hir_ty::{
    diagnostics::{DiagnosticSeverity, RenderedTirDiagnostic, ScopedTypeEscapeKind, TirTypeError},
    infer::scoped_type_relaxation,
};
use baml_type::Ty;
use text_size::TextRange;

use crate::ProjectDatabase;

/// Collect all diagnostics from a project using the compiler2 pipeline.
///
/// Diagnostics are ALWAYS collected over the full project: the compiler2 pipeline
/// derives the file set internally from [`baml_compiler2_hir::compiler2_all_files`]
/// and checks every file.
///
/// Per-file narrowing is deliberately not done yet. Callers that hold a per-file
/// "dirty set" must NOT expect this function to honor it as a filter. Per-file
/// diagnostics invalidation is not yet
/// proven complete — narrowing the checked set to only the dirty files would risk
/// surfacing stale diagnostics for clean files that transitively depend on a
/// changed signature. Until that invalidation is proven sound, every file is
/// re-diagnosed on every call.
pub fn collect_diagnostics(db: &ProjectDatabase) -> Vec<Diagnostic> {
    collect_compiler2_diagnostics(db)
}

pub fn collect_compiler2_diagnostics(db: &ProjectDatabase) -> Vec<Diagnostic> {
    let source_files = baml_compiler2_hir::compiler2_all_files(db);
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    if source_files.len() > 8 {
        collect_file_diagnostics_parallel(db, &source_files, &mut diagnostics);
    } else {
        for file in &source_files {
            diagnostics.extend(check_file(db, *file));
        }
    }
    diagnostics.extend(package_level_diagnostics(db, &source_files));
    sort_diagnostics(&mut diagnostics);
    diagnostics
}

fn collect_file_diagnostics_parallel(
    db: &ProjectDatabase,
    source_files: &[SourceFile],
    diagnostics: &mut Vec<Diagnostic>,
) {
    for file_diagnostics in check_files_parallel(db, source_files) {
        diagnostics.extend(file_diagnostics);
    }
}

/// Prime every compiler2 file's HIR semantic index across worker threads.
///
/// Whole-package aggregate queries (`package_items` / `namespace_items`)
/// fold over **every** file's semantic index, and every file's check demands
/// them. On a cold database, the first worker to claim such an aggregate
/// memo computes parse + lowering + indexing for the entire project inline
/// on its own thread while every other worker parks on that memo's sync
/// slot — the whole compile degenerates to ~1 effective core regardless of
/// thread count. Priming the per-file indexes first keeps all workers busy
/// on file-local work; the aggregate fold itself is then cheap for whichever
/// worker claims it.
///
/// Public because warm cache paths (the serve-time throws gate, package-level
/// diagnostics on a no-op check) demand the same aggregates outside any
/// per-file check fan-out. Priming twice is harmless — the second wave is all
/// memo hits.
pub fn prime_file_indexes_parallel(db: &ProjectDatabase) {
    const CHUNK: usize = 4;
    let all_files = baml_compiler2_hir::compiler2_all_files(db);
    let chunks: Vec<&[SourceFile]> = all_files.chunks(CHUNK).collect();
    let handles: Vec<ProjectDatabase> = chunks.iter().map(|_| db.clone()).collect();
    rayon::scope(move |s| {
        for (chunk, db) in chunks.into_iter().zip(handles) {
            s.spawn(move |_| {
                salsa::attach_allow_change(&db, || {
                    for file in chunk {
                        let _ = baml_compiler2_hir::file_semantic_index(&db, *file);
                    }
                });
            });
        }
    });
}

/// Check `files` across worker threads, returning each file's diagnostics in
/// input order (so callers that group per file — the LSP's diagnostics
/// candidate — can zip results back to their inputs).
///
/// Every query `check_file` reaches is read-only, and `ProjectDatabase`'s
/// `Clone` produces a shared-storage salsa handle (the rust-analyzer
/// concurrency model): workers share one memo table, so a scope inferred by
/// one thread is a cache hit for every other. `ProjectDatabase` is `Send`
/// but deliberately not `Sync` (each salsa handle carries thread-confined
/// query-stack state), so tasks cannot share `&db` — every task MOVES its
/// own cloned handle instead (an Arc bump; all clones share one memo table).
/// Small chunks keep work-stealing effective on rayon's global pool — files
/// vary a lot in check cost — while amortizing the per-task clone.
pub fn check_files_parallel(db: &ProjectDatabase, files: &[SourceFile]) -> Vec<Vec<Diagnostic>> {
    const CHUNK: usize = 4;

    prime_file_indexes_parallel(db);

    let chunks: Vec<(usize, &[SourceFile])> = files.chunks(CHUNK).enumerate().collect();
    // Handles are cloned OUTSIDE the rayon scope: a `!Sync` database can't be
    // borrowed by the (Send) scope closure, so each chunk's handle is created
    // up front and MOVED into its task.
    let handles: Vec<ProjectDatabase> = chunks.iter().map(|_| db.clone()).collect();
    let (tx, rx) = std::sync::mpsc::channel::<(usize, Vec<Vec<Diagnostic>>)>();
    rayon::scope(move |s| {
        for ((chunk_index, chunk), db) in chunks.into_iter().zip(handles) {
            let tx = tx.clone();
            s.spawn(move |_| {
                let out: Vec<Vec<Diagnostic>> = salsa::attach_allow_change(&db, || {
                    chunk.iter().map(|file| check_file(&db, *file)).collect()
                });
                let _ = tx.send((chunk_index, out));
            });
        }
    });
    let mut slots: Vec<Option<Vec<Diagnostic>>> = (0..files.len()).map(|_| None).collect();
    for (chunk_index, out) in rx {
        for (offset, file_diagnostics) in out.into_iter().enumerate() {
            slots[chunk_index * CHUNK + offset] = Some(file_diagnostics);
        }
    }
    slots.into_iter().map(Option::unwrap_or_default).collect()
}

/// The project's diagnostics as one of this crate's collectors produced them
/// ([`Self::collect`], or a narrowed collection's
/// [`NarrowedDiagnostics::merged`]): the only evidence
/// [`crate::CheckedWorld::check`] accepts. It borrows the database, so no
/// edit can land between the collection and the check; nothing outside this
/// crate can build one from an arbitrary list.
pub struct ProjectDiagnostics<'db> {
    db: &'db ProjectDatabase,
    diagnostics: Vec<Diagnostic>,
}

impl<'db> ProjectDiagnostics<'db> {
    pub fn collect(db: &'db ProjectDatabase) -> Self {
        Self {
            db,
            diagnostics: collect_compiler2_diagnostics(db),
        }
    }

    pub fn db(&self) -> &'db ProjectDatabase {
        self.db
    }

    pub fn into_vec(self) -> Vec<Diagnostic> {
        self.diagnostics
    }
}

impl std::fmt::Debug for ProjectDiagnostics<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.diagnostics).finish()
    }
}

impl std::ops::Deref for ProjectDiagnostics<'_> {
    type Target = [Diagnostic];

    fn deref(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
}

pub struct NarrowedDiagnostics<'db> {
    /// Merged set: freshly-checked files' diagnostics, the caller-supplied
    /// clean-file `precomputed`, and the always-recomputed package-level
    /// diagnostics — sorted by the same comparator as the honest collector, so
    /// it renders byte-identically to a full run. The `precomputed` rows are
    /// the caller's to vouch for: a store that serves them answers for them.
    pub merged: ProjectDiagnostics<'db>,
    /// Only the diagnostics `check_file` freshly produced for the checked
    /// files. Excludes `precomputed` and the package-level set, so it is exactly
    /// what the caller persists per dirty file (the package-level set is never
    /// cached — it is recomputed every compile).
    pub fresh: Vec<Diagnostic>,
}

/// Like [`collect_compiler2_diagnostics`], but run `check_file` only for files
/// where `should_check(file)` is true and fold in `precomputed` — diagnostics
/// for the skipped (clean) files, already rehydrated with current-process
/// `FileId`s. Builtins must be forced through `should_check` by the caller
/// (they never appear in the manifest / clean set). Package-level
/// conflicts/shadows are always recomputed. The final sort re-runs on
/// current-process `FileId`s, so the merged set renders byte-identically to the
/// honest collector when `should_check` is all-true and `precomputed` is empty.
pub fn collect_compiler2_diagnostics_narrowed<'db>(
    db: &'db ProjectDatabase,
    should_check: &dyn Fn(SourceFile) -> bool,
    precomputed: Vec<Diagnostic>,
) -> NarrowedDiagnostics<'db> {
    let source_files = baml_compiler2_hir::compiler2_all_files(db);
    // Even a fully-served (zero-checked-files) collection ends in
    // `package_level_diagnostics`, which derives the whole-package aggregates
    // — prime the per-file indexes across workers so that derivation is a
    // parallel-fed fold, not a serial parse of the project. When the caller
    // already primed (cache gate, cold fan-out) this is all memo hits.
    prime_file_indexes_parallel(db);
    let checked: Vec<SourceFile> = source_files
        .iter()
        .copied()
        .filter(|file| should_check(*file))
        .collect();
    let mut fresh: Vec<Diagnostic> = Vec::new();
    if checked.len() > 8 {
        collect_file_diagnostics_parallel(db, &checked, &mut fresh);
    } else {
        for file in &checked {
            fresh.extend(check_file(db, *file));
        }
    }
    let mut merged = fresh.clone();
    merged.extend(precomputed);
    merged.extend(package_level_diagnostics(db, &source_files));
    sort_diagnostics(&mut merged);
    NarrowedDiagnostics {
        merged: ProjectDiagnostics {
            db,
            diagnostics: merged,
        },
        fresh,
    }
}

/// Public wrapper over the private `package_level_diagnostics` for callers that assemble
/// per-file diagnostics themselves (the LSP's candidate builder): these
/// cross-file diagnostics come from `package_items`, not `check_file`, so a
/// per-file sweep alone silently misses them.
pub fn collect_package_level_diagnostics(db: &ProjectDatabase) -> Vec<Diagnostic> {
    let source_files = baml_compiler2_hir::compiler2_all_files(db);
    package_level_diagnostics(db, &source_files)
}

pub(crate) fn package_level_diagnostics(
    db: &ProjectDatabase,
    source_files: &[SourceFile],
) -> Vec<Diagnostic> {
    let mut seen_packages: indexmap::IndexSet<baml_base::SourceRoot> = indexmap::IndexSet::new();
    for file in source_files {
        seen_packages.insert(baml_compiler2_hir::file_package::file_package(db, *file).root);
    }
    let mut diagnostics = Vec::new();
    for package in seen_packages {
        for folder in baml_compiler2_hir::folder_names::misnamed_folders(db, package) {
            diagnostics.push(folder.to_diagnostic(db));
        }
        let items = baml_compiler2_hir::package::package_items(db, package);
        for conflict in items.conflicts() {
            diagnostics.push(conflict.to_diagnostic(db));
        }
        for shadow in items.shadows() {
            diagnostics.push(shadow.to_diagnostic(db));
        }
    }
    to_written_places(db, &mut diagnostics);
    diagnostics
}

/// Total, deterministic diagnostic ordering.
///
/// The primary key is unchanged — (`file_id`, primary span start, message) —
/// so any set of diagnostics without exact ties renders exactly as before.
/// But parallel check ([`collect_file_diagnostics_parallel`]) collects file
/// chunks in nondeterministic completion order, and a `sort_by` leaves
/// elements that compare `Equal` in their (now-arbitrary) input order. So two
/// *distinct* diagnostics sharing the same file/start/message would render in
/// run-dependent order. The tie-breakers below — span end, then a structural
/// `Debug` encoding that totally covers the remaining fields (id, severity,
/// phase, annotations, related info) — give a total order, guaranteeing
/// byte-identical output regardless of thread scheduling. They only run on
/// exact (file, start, message) ties, so non-tied output is untouched and the
/// `Debug` formatting cost is not paid in the common case.
pub(crate) fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    use std::cmp::Ordering;
    diagnostics.sort_by(|a, b| {
        let a_span = a.primary_span();
        let b_span = b.primary_span();
        let primary = match (a_span, b_span) {
            (Some(sa), Some(sb)) => sa
                .file_id
                .as_u32()
                .cmp(&sb.file_id.as_u32())
                .then_with(|| sa.range.start().cmp(&sb.range.start()))
                .then_with(|| a.message.cmp(&b.message)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a.message.cmp(&b.message),
        };
        primary
            .then_with(|| match (a_span, b_span) {
                (Some(sa), Some(sb)) => sa.range.end().cmp(&sb.range.end()),
                _ => Ordering::Equal,
            })
            .then_with(|| format!("{a:?}").cmp(&format!("{b:?}")))
    });
}

impl ProjectDatabase {
    pub fn check_file(&self, file: SourceFile) -> Vec<Diagnostic> {
        check_file(self, file)
    }
}

/// Collect all compiler2 diagnostics for a file (parse + HIR2 + TIR2).
///
/// Returns a flat `Vec<Diagnostic>` in source order (parse first, then HIR,
/// then TIR). The LSP layer converts these to `lsp_types::Diagnostic` values.
///
/// This is a regular function, not a Salsa query. Caching happens at the
/// underlying query layers (parsing, HIR indexing, type inference).
///
/// The spans are places in the files as the user wrote them
/// ([`SourceFile::written_text`]).
pub fn check_file(db: &dyn baml_compiler2_hir::Db, file: SourceFile) -> Vec<Diagnostic> {
    let mut diagnostics = check_file_text(db, file);
    if diagnostics.iter().any(is_unresolved)
        && *baml_compiler2_hir::unrun_macros::has_unrun_macros_in_reach(db, file.source_root(db))
    {
        diagnostics.retain(|diagnostic| !is_unresolved(diagnostic));
    }
    to_written_places(db, &mut diagnostics);
    if let Some(expansion) = file.expansion(db) {
        // What else is wrong in the code of a macro that failed is often the same.
        diagnostics.retain(|diagnostic| {
            !diagnostic.primary_span().is_some_and(|span| {
                span.file_id == file.file_id(db)
                    && (expansion.failures.iter()).any(|failure| failure.range == span.range)
            })
        });
        for failure in &expansion.failures {
            let span = Span::new(file.file_id(db), failure.range);
            diagnostics.push(
                Diagnostic::error(DiagnosticId::MacroError, failure.message.clone())
                    .with_primary_span(span),
            );
        }
    }
    diagnostics
}

/// Whether something is missing that a macro could have made.
fn is_unresolved(diagnostic: &Diagnostic) -> bool {
    matches!(
        diagnostic.id,
        DiagnosticId::UnknownType | DiagnosticId::UnknownVariable | DiagnosticId::NoSuchField
    )
}

/// Whether the `#[...]` at `range` of the written text names a macro of another package.
fn is_macro_of_dependency(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
) -> bool {
    let path = file.written_text(db)[range].trim_start_matches(['#', '[']);
    path.split_once('.').is_some_and(|(package, _)| {
        let package = package.trim();
        (file.source_root(db).dependencies(db).iter()).any(|edge| edge.name.as_str() == package)
    })
}

/// Moves every span to where its code was written, for files whose macros were
/// run. Code that a macro used twice gives the same diagnostic twice, and one is
/// kept.
fn to_written_places(db: &dyn baml_compiler2_hir::Db, diagnostics: &mut Vec<Diagnostic>) {
    if diagnostics.is_empty() {
        return;
    }
    let expanded: HashMap<FileId, SourceFile> = db
        .source_roots()
        .roots(db)
        .iter()
        .flat_map(|root| root.files(db))
        .filter(|file| file.expansion(db).is_some())
        .map(|file| (file.file_id(db), *file))
        .collect();
    if expanded.is_empty() {
        return;
    }
    let to_written = |span: &mut Span| {
        if let Some(file) = expanded.get(&span.file_id) {
            span.range = file.written_range(db, span.range);
        }
    };
    // The styled ranges are of the text with the marks.
    let unmark = |message: &mut String, highlights: &mut Vec<_>| {
        let shown = baml_base::without_variable_marks(message);
        if shown != *message {
            *message = shown;
            highlights.clear();
        }
    };
    let mut kept: Vec<Diagnostic> = Vec::with_capacity(diagnostics.len());
    for mut diagnostic in diagnostics.drain(..) {
        // The `#[...]` that is to blame.
        let maker = diagnostic.primary_span().and_then(|span| {
            let file = *expanded.get(&span.file_id)?;
            let expansion = file.expansion(db).as_ref()?;
            let start = span.range.start();
            let maker = if expansion.is_made(start) {
                expansion.written_range(span.range)
            } else if diagnostic.id == DiagnosticId::UnreachableCode {
                // What comes before the user's code can be a `return` of the macro.
                expansion.made_before(file.text(db), start)?
            } else {
                return None;
            };
            Some((file, maker))
        });
        if let Some((file, maker)) = maker {
            // `#[retry(debug = false)]` can make an `if (false)`, which is fine. And the
            // user cannot change the macro of another package.
            if diagnostic.severity == Severity::Warning
                && (diagnostic.id == DiagnosticId::ConditionAlwaysConstant
                    || is_macro_of_dependency(db, file, maker))
            {
                continue;
            }
            // The place shown is only the `#[...]`.
            say_that_it_is_made(&mut diagnostic);
        }
        unmark(&mut diagnostic.message, &mut diagnostic.message_highlights);
        for info in &mut diagnostic.related_info {
            to_written(&mut info.span);
        }
        // Copies of one declaration are all in its place.
        let mut places = Vec::new();
        for mut annotation in std::mem::take(&mut diagnostic.annotations) {
            to_written(&mut annotation.span);
            if let Some((_, maker)) = maker
                && annotation.is_primary
            {
                annotation.span.range = maker;
            }
            if let Some(message) = &mut annotation.message {
                unmark(message, &mut annotation.message_highlights);
            }
            if !places.contains(&annotation) {
                places.push(annotation);
            }
        }
        diagnostic.annotations = places;
        if !kept.contains(&diagnostic) {
            kept.push(diagnostic);
        }
    }
    *diagnostics = kept;
}

/// Adds that a macro made the code to the first line of the message, before its full
/// stop. The other lines explain the error.
fn say_that_it_is_made(diagnostic: &mut Diagnostic) {
    const MADE: &str = " in the code that this macro made";
    let line = diagnostic.message.lines().next().unwrap_or_default();
    let end = line.trim_end_matches(['.', ':']).len();
    diagnostic.message.insert_str(end, MADE);
    let length = u32::try_from(MADE.len()).unwrap_or_default();
    for highlight in &mut diagnostic.message_highlights {
        if highlight.start as usize >= end {
            highlight.start += length;
            highlight.end += length;
        }
    }
}

fn check_file_text(db: &dyn baml_compiler2_hir::Db, file: SourceFile) -> Vec<Diagnostic> {
    let file_id = file.file_id(db);
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let error_at = |range: TextRange, error: TirTypeError| {
        spanned_diagnostic(db, file, range, error, DiagnosticSeverity::Error)
    };

    let parse_errors = baml_parser::typed_parse_errors(db, file);
    for err in parse_errors.iter() {
        diagnostics.push(typed_parse_error_diagnostic(err, file_id));
    }

    // ── 2. HIR2 diagnostics ───────────────────────────────────────────────────
    //
    // First the errors of lowering the syntax tree, then those of indexing the
    // result (duplicate definitions, etc.).
    let lowering = &baml_compiler2_hir::file_ast(db, file).diagnostics;
    // The macros of a file with a syntax error are not run, and that is the
    // error to fix.
    let reported = lowering.iter().filter(|found| {
        parse_errors.is_empty() || !matches!(found, LoweringDiagnostic::UnexpandedMacro { .. })
    });
    diagnostics.extend(reported.map(|found| found.to_diagnostic(file_id)));
    let index = file_semantic_index(db, file);
    diagnostics.extend(
        index
            .diagnostics
            .iter()
            .map(|found| found.to_diagnostic(file_id)),
    );

    // A misnamed folder is a package-level diagnostic. Until it is renamed, an
    // unresolved name, and any type error that follows, may only be its
    // consequence.
    if *baml_compiler2_hir::folder_names::has_misnamed_folders_in_reach(db, file.source_root(db)) {
        return diagnostics;
    }

    // ── 3. TIR2 scope diagnostics ─────────────────────────────────────────────
    //
    // Suppress type-inference diagnostics for any scope whose body failed to
    // parse. When a function or lambda body contains a syntax error, parser
    // error recovery produces a malformed AST that then yields cascading,
    // misleading type errors. For example, the braceless lambda
    // `(x: int) => x + 1` makes the parser consume `x` as the lambda's *return
    // type* and leaves `+ 1` dangling, emitting `unresolved type: x` and
    // `operator + cannot be applied to a function` *before* the real
    // `Expected lambda body '{'` syntax error. Tainting the innermost executable
    // scope containing each parse error (plus its descendant scopes) keeps the
    // syntax error as the only diagnostic surfaced for the broken body. Parse
    // errors at structural positions (class/enum names, top-level declarations)
    // never taint a scope, so unrelated type errors elsewhere in the file are
    // unaffected.
    let tainted = parse_error_tainted_scopes(index, &parse_errors);
    let scope_tainted = |scope: FileScopeId, include_descendants: bool| {
        let idx = scope.index() as usize;
        index.scopes.get(idx).is_some_and(|scope| {
            let descendants = &scope.descendants;
            tainted.contains(&idx)
                || (include_descendants
                    && (descendants.start.index()..descendants.end.index())
                        .any(|i| tainted.contains(&(i as usize))))
        })
    };
    // Body-owner granularity (hir_ty infers whole bodies, lambdas in the
    // owner's arena): an owner is suppressed when ITS scope or any
    // descendant scope is parse-tainted - the same cascades the per-scope
    // walk suppressed.
    //
    {
        use baml_compiler2_hir::body::BodyOwnerId;
        let checks_ownership = baml_compiler2_ownership::is_checked(db, file);
        for owner in baml_compiler2_hir::body::file_inferred_owners(db, file) {
            // A scopeless owner (a builtin declaration's parameter
            // defaults) has no parse-taint surface; it still infers.
            let owner_tainted = match baml_compiler2_hir::body::body_scope(db, owner) {
                // Tags live on the declaration header/fields, not inside
                // descendant method bodies.
                Some(scope) => scope_tainted(scope.file_scope_id(db), !owner.is_tags()),
                None if matches!(owner, BodyOwnerId::ParameterDefaults(_)) => false,
                None => continue,
            };
            let result = baml_compiler2_hir_ty::infer::infer_body(db, owner);
            let source_map = baml_compiler2_hir::body::body_source_map(db, owner);
            if checks_ownership && !owner_tainted {
                for found in &baml_compiler2_ownership::ownership(db, owner).diagnostics {
                    let range = source_map
                        .map(|map| found.at.range(map))
                        .unwrap_or_default();
                    diagnostics.push(
                        Diagnostic::error(found.error.id(), found.error.to_string())
                            .with_primary_span(Span { file_id, range })
                            .with_phase(DiagnosticPhase::Type),
                    );
                }
            }
            if result.diagnostics.is_empty() || block_says_why_unwritten(db, owner) {
                continue;
            }
            let type_ref_spans = baml_compiler2_hir::body_type_refs::body_type_ref_spans(db, owner);
            for diagnostic in &result.diagnostics {
                let rendered = diagnostic.render(db, file, source_map, type_ref_spans.as_ref());
                // Inside a parse-tainted scope's span, inference findings
                // are cascades of the syntax error and stay suppressed -
                // but an UNRESOLVED TYPE still surfaces (a broken lambda's
                // mis-parsed annotation names its unknown type rather than
                // vanishing with the whole body). Unresolved NAMES stay
                // suppressed with the rest: recovery routinely rereads
                // stray tokens as value paths, and reporting those reads
                // as missing names is noise, not signal.
                if owner_tainted
                    && !matches!(
                        rendered.error,
                        baml_compiler2_hir_ty::diagnostics::TirTypeError::UnresolvedType { .. }
                    )
                {
                    continue;
                }
                diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
            }
        }
        for (error, range) in
            baml_compiler2_hir_ty::inline_analysis::file_inline_diagnostics(db, file)
        {
            diagnostics.push(error_at(range, error));
        }

        // Parameter-default rules (required-after-default ordering, `self`
        // defaults, forward references), then signature errors: unresolved
        // references (E0002) and non-interface bounds (E0145).
        for &func_loc in baml_compiler2_hir::item_data::file_functions(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::defaults::parameter_default_diagnostics(db, func_loc)
                    .into_iter()
                    .chain(
                        baml_compiler2_hir_ty::lower::signature_lowering_diagnostics(db, func_loc),
                    )
            {
                diagnostics.push(error_at(range, error));
            }
            for diagnostic in
                baml_compiler2_hir_ty::infer::trace_hooks::declaration_diagnostics(db, func_loc)
            {
                diagnostics.push(tir_rendered_to_diagnostic_for_file(
                    db,
                    file,
                    diagnostic.render(db, file, None, None),
                ));
            }
        }
        for &global_loc in baml_compiler2_hir::item_data::file_globals(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::lower::global_lowering_diagnostics(db, global_loc)
            {
                diagnostics.push(error_at(range, error));
            }
            if baml_compiler2_hir::body::body_scope(db, BodyOwnerId::Global(global_loc))
                .is_some_and(|scope| scope_tainted(scope.file_scope_id(db), true))
            {
                continue;
            }
            for (range, error) in
                baml_compiler2_hir_ty::globals::global_init_cycle_diagnostics(db, global_loc)
            {
                diagnostics.push(error_at(range, error));
            }
            for (range, error) in
                baml_compiler2_hir_ty::globals::global_init_throw_diagnostics(db, global_loc)
            {
                diagnostics.push(spanned_diagnostic(
                    db,
                    file,
                    range,
                    error,
                    DiagnosticSeverity::Warning,
                ));
            }
        }
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::lower::class_lowering_diagnostics(db, class_loc)
            {
                diagnostics.push(error_at(range, error));
            }
        }
        let package = baml_compiler2_hir::file_package::file_package(db, file).root;
        let overrides = baml_compiler2_hir_ty::json_attrs::json_overrides(db, package);
        let mut errors = Vec::new();
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
            let data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            let head = baml_compiler2_hir_ty::lower::qualify_def(
                db,
                baml_compiler2_hir::contributions::Definition::Class(class_loc),
                &data.name,
            );
            errors.extend(baml_compiler2_hir_ty::json_attrs::class_errors(
                db, class_loc, &head, overrides,
            ));
            errors.extend(
                baml_compiler2_hir_ty::tags::checked_class_tags(db, class_loc)
                    .diagnostics
                    .iter()
                    .cloned(),
            );
            let source_map = baml_compiler2_hir::item_data::class_source_map(db, class_loc);
            let fields = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class_loc);
            for (field, (_, ty)) in data.fields.iter().zip(fields.iter()) {
                if let Some(error) = baml_compiler2_hir_ty::json_attrs::union_error(db, ty) {
                    errors.push((source_map.type_refs.span(field.type_ref), error));
                }
            }
        }
        for &enum_loc in baml_compiler2_hir::item_data::file_enums(db, file) {
            let checked_enum = baml_compiler2_hir_ty::tags::checked_enum_tags(db, enum_loc);
            errors.extend(checked_enum.diagnostics.iter().cloned());
            let data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
            let head = baml_compiler2_hir_ty::lower::qualify_def(
                db,
                baml_compiler2_hir::contributions::Definition::Enum(enum_loc),
                &data.name,
            );
            let renames = checked_enum.variant_tags.iter().any(|tags| {
                baml_compiler2_hir_ty::tags::stdlib_tags(db, tags)
                    .json_rename
                    .is_some()
            });
            if renames
                && let Some(interface) =
                    baml_compiler2_hir_ty::json_attrs::override_of(overrides, &head)
            {
                errors.push((
                    baml_compiler2_hir::item_data::enum_source_map(db, enum_loc).name_span,
                    TirTypeError::JsonAttributesWithOverride {
                        name: data.name.clone(),
                        interface: interface.to_string(),
                    },
                ));
            }
        }
        for &func_loc in baml_compiler2_hir::item_data::file_tagged_functions(db, file) {
            errors.extend(
                baml_compiler2_hir_ty::tags::checked_function_tags(db, func_loc)
                    .diagnostics
                    .iter()
                    .cloned(),
            );
        }
        for &func_loc in baml_compiler2_hir::item_data::file_functions(db, file) {
            let signature = baml_compiler2_hir_ty::lower::function_signature(db, func_loc);
            let error = signature
                .params
                .iter()
                .map(|param| &param.ty)
                .chain([&signature.ret])
                .find_map(|ty| baml_compiler2_hir_ty::json_attrs::union_error(db, ty));
            if let Some(error) = error {
                let name_span =
                    baml_compiler2_hir::item_data::function_source_map(db, func_loc).name_span;
                errors.push((name_span, error));
            }
        }
        for (range, error) in errors {
            diagnostics.push(error_at(range, error));
        }
        diagnostics.extend(crate::macro_signature::errors(db, file));
        for &iface_loc in baml_compiler2_hir::item_data::file_interfaces(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::lower::interface_lowering_diagnostics(db, iface_loc)
            {
                diagnostics.push(error_at(range, error));
            }
        }
    }

    for (_name, contrib) in &index.symbol_contributions.types {
        use baml_compiler2_hir::contributions::Definition;
        let Definition::TypeAlias(alias_loc) = contrib.definition else {
            continue;
        };
        let value = baml_compiler2_hir_ty::lower::type_alias_value(db, alias_loc);
        let untagged = baml_compiler2_hir_ty::json_attrs::union_error(db, &value);
        let declaration_span =
            baml_compiler2_hir::item_data::type_alias_source_map(db, alias_loc).name_span;
        for (range, error) in
            baml_compiler2_hir_ty::lower::type_alias_lowering_diagnostics(db, alias_loc)
                .iter()
                .cloned()
                .chain(untagged.map(|error| (declaration_span, error)))
        {
            diagnostics.push(error_at(range, error));
        }
    }

    for item in &baml_compiler2_hir::file_ast(db, file).items {
        if let baml_compiler2_ast::Item::Interface(iface) = item {
            validate_associated_type_declaration_names(file_id, iface, &mut diagnostics);
        }
    }

    // ── 7. Interface impl + coherence diagnostics (BEP-044) ──────────────────
    //
    // hir_ty owns all of these; check.rs is only the surfacing host. See
    // `check_interfaces` for the three families it surfaces (structural impl
    // diagnostics, coherence overlap, and impl signature/type conformance).
    diagnostics.extend(check_interfaces(db, file, file_id));

    diagnostics.dedup_by(|a, b| {
        a.code() == b.code() && a.message == b.message && a.primary_span() == b.primary_span()
    });

    diagnostics
}

fn parse_error_tainted_scopes(
    index: &baml_compiler2_hir::semantic_index::FileSemanticIndex<'_>,
    parse_errors: &[baml_parser::ParseError],
) -> HashSet<usize> {
    let mut tainted = HashSet::new();
    for err in parse_errors {
        let fsid = index.scope_at_offset(err.range().start(), None);
        let scope = &index.scopes[fsid.index() as usize];
        if !matches!(
            scope.kind,
            ScopeKind::Function
                | ScopeKind::Lambda
                | ScopeKind::Block
                | ScopeKind::Global
                | ScopeKind::MatchArm
                | ScopeKind::CatchClause
                | ScopeKind::CatchArm
        ) {
            continue;
        }
        tainted.insert(fsid.index() as usize);
        for d in scope.descendants.start.index()..scope.descendants.end.index() {
            tainted.insert(d as usize);
        }
    }
    tainted
}

/// Surface `hir_ty`'s interface `implements` diagnostics for a single file.
///
/// check.rs owns none of the validation here — `hir_ty` computes it and this
/// function only maps each span-free diagnostic origin onto a source range.
/// Three complementary families are surfaced (this is the *only* place any of
/// them reaches the LSP):
///
/// 1. **Structural impl diagnostics** — `impl_data(loc).diagnostics`: the
///    name/membership checks (unknown interface member, missing/extra override,
///    field-link and associated-binding hygiene). `impl_data` owns these even
///    when the impl fails to fully resolve.
/// 2. **Coherence (E0132)** — `package_coherence_diagnostics`: overlapping
///    `implements` for the same receiver/interface. A per-package property over
///    the whole dependency closure, computed once and filtered to the impls in
///    this file.
/// 3. **Signature / type conformance** — `validate_impl_signatures(loc)`: field
///    and method *type* mismatches (E0116 / E0120), missing-required-interface,
///    non-concrete target, unconstrained/orphan params, cyclic impl headers, and
///    associated-binding-bound violations. Nothing else in the workspace calls
///    this query, so it must be surfaced here.
fn check_interfaces(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    file_id: FileId,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let vp = baml_compiler2_hir_ty::render::Viewpoint::for_file(db, file);

    let pkg_id = baml_compiler2_hir::file_package::file_package(db, file).root;
    for violation in baml_compiler2_hir_ty::interfaces::package_coherence_diagnostics(db, pkg_id) {
        // Anchor the error on whichever conflicting impl lives in *this* file, pointing
        // at its partner. A cross-file pair is reported once per file (each anchored on
        // its own impl), so neither offending file is left unmarked — checking only the
        // `primary` side left the file holding the `secondary` impl looking clean.
        let (primary, secondary) = if violation.primary.file_id == file_id {
            (violation.primary, violation.secondary)
        } else if violation.secondary.file_id == file_id {
            (violation.secondary, violation.primary)
        } else {
            continue;
        };
        let message: &str = if violation.indeterminate {
            "these interface implementations are too complex to prove disjoint; \
             simplify the types involved so coherence can be decided"
        } else {
            "overlapping interface implementations for the same receiver/interface"
        };
        diagnostics.push(
            Diagnostic::error(DiagnosticId::OverlappingImplements, message)
                .with_primary_span(primary)
                .with_secondary(secondary, "conflicting implementation is here")
                .with_phase(DiagnosticPhase::Type),
        );
    }
    // Mounted impls have no source span and therefore cannot enter the legacy
    // loc-paired coherence report above.  Compare each source impl against the
    // exported rows with hir_ty's shared overlap engine, anchoring only the
    // editable source side and retaining a structural description of its
    // mounted partner in the message.
    for &impl_loc in baml_compiler2_hir::item_data::file_impls(db, file) {
        if baml_compiler2_hir::item_data::impl_block_data(db, impl_loc).is_default {
            continue;
        }
        let Some(source) = baml_compiler2_hir_ty::impls::impl_facts(db, impl_loc).resolved() else {
            continue;
        };
        for &mounted_package in baml_compiler2_hir::package::package_dependency_closure(db, pkg_id)
        {
            let Some(interface) =
                baml_compiler2_hir_ty::package_interface::mounted_interface(db, mounted_package)
            else {
                continue;
            };
            let owner = if baml_compiler2_hir::package::is_precompiled_stdlib(db, mounted_package) {
                "standard library's"
            } else {
                "mounted dependency's"
            };
            for mounted in &interface.impls {
                let overlap = baml_compiler2_hir_ty::coherence::source_mounted_impl_conflict(
                    db, pkg_id, source, mounted,
                );
                if overlap == baml_compiler2_hir_ty::coherence::Overlap::No {
                    continue;
                }
                let partner = format!(
                    "implement {} for {}",
                    vp.path(&mounted.interface.name),
                    mounted.for_ty_pattern.render_with(&vp)
                );
                let message = if overlap == baml_compiler2_hir_ty::coherence::Overlap::Unknown {
                    format!(
                        "these interface implementations are too complex to prove disjoint; \
simplify the types involved so coherence can be decided (conflicts with the \
{owner} `{partner}`)"
                    )
                } else {
                    format!(
                        "overlapping interface implementations for the same receiver/interface \
(conflicts with the {owner} `{partner}`)"
                    )
                };
                let range = baml_compiler2_hir::item_data::impl_block_source_map(db, impl_loc).span;
                diagnostics.push(
                    Diagnostic::error(DiagnosticId::OverlappingImplements, message)
                        .with_primary_span(Span::new(file_id, range))
                        .with_phase(DiagnosticPhase::Type),
                );
                // A blanket impl can overlap every impl there; one says so.
                break;
            }
        }
    }

    for &impl_loc in baml_compiler2_hir::item_data::file_impls(db, file) {
        // `impl_data` owns an impl's structural diagnostics whether or not it
        // fully resolves: an unresolved interface target still carries the
        // diagnostics it lowered (the bad target, the for-target, the bounds), and
        // a cyclic header the cycle.
        let structural = match baml_compiler2_hir_ty::interfaces::impl_data(db, impl_loc).as_ref() {
            Ok(data) => &data.diagnostics,
            Err(diagnostics) => diagnostics,
        };
        let signatures = baml_compiler2_hir_ty::interfaces::validate_impl_signatures(db, impl_loc);
        for (error, loc) in structural.iter().chain(signatures) {
            for span in baml_compiler2_hir_ty::interfaces::impl_diagnostic_spans(db, impl_loc, loc)
            {
                diagnostics.push(spanned_diagnostic(
                    db,
                    file,
                    span.range,
                    error.clone(),
                    DiagnosticSeverity::Error,
                ));
            }
        }
    }

    let default_roots = baml_compiler2_hir_ty::impls::direct_default_impl_roots(db, pkg_id);
    if !default_roots.is_empty() {
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
            let class_data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            for &method_loc in &class_data.methods {
                let func_data = baml_compiler2_hir::item_data::function_data(db, method_loc);
                let method_name = &func_data.name;
                for iface in &default_roots {
                    let declared = baml_compiler2_hir_ty::layout::interface_ref_of(db, &iface.name)
                        .and_then(|interface| {
                            baml_compiler2_hir_ty::layout::interface_member(
                                db,
                                interface,
                                method_name,
                            )
                        });
                    if declared != Some(baml_compiler2_hir_ty::layout::InterfaceMember::Method) {
                        continue;
                    }
                    let err = baml_compiler2_hir_ty::diagnostics::TirTypeError::InherentMethodCollidesWithDefaultImpl {
                        class_name: class_data.name.clone(),
                        method_name: method_name.clone(),
                        interface: iface.name.clone(),
                    };
                    let span = Span::new(
                        file_id,
                        baml_compiler2_hir::item_data::function_source_map(db, method_loc)
                            .name_span,
                    );
                    diagnostics.push(
                        Diagnostic::error(
                            DiagnosticId::InherentMethodCollidesWithDefaultImpl,
                            err.render(&vp),
                        )
                        .with_primary(
                            span,
                            format!(
                                "implement `{}` instead of declaring a bare method",
                                vp.path(&iface.name)
                            ),
                        )
                        .with_phase(DiagnosticPhase::Type),
                    );
                    break;
                }
            }
        }
    }

    diagnostics
}

fn validate_associated_type_declaration_names(
    file_id: FileId,
    iface: &baml_compiler2_ast::InterfaceDef,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for assoc in &iface.associated_types {
        if iface
            .generic_params
            .iter()
            .any(|param| param.name == assoc.name)
        {
            diagnostics.push(
                Diagnostic::error(
                    DiagnosticId::DuplicateField,
                    format!(
                        "associated type `{}` collides with generic parameter `{}`",
                        assoc.name, assoc.name
                    ),
                )
                .with_primary_span(Span {
                    file_id,
                    range: assoc.span,
                })
                .with_phase(DiagnosticPhase::Type),
            );
        }
    }
}

/// Convert a `RenderedTirDiagnostic` to the shared `Diagnostic` type.
///
/// `RenderedTirDiagnostic` has already resolved arena IDs to `TextRange`.
/// We add the `file_id` to form a full `Span` for the primary annotation.
fn tir_rendered_to_diagnostic_with_message(
    vp: &baml_compiler2_hir_ty::render::Viewpoint<'_>,
    rendered: RenderedTirDiagnostic,
    file_id: FileId,
    message: DiagnosticText,
) -> Diagnostic {
    let unknown_member_access_member = match &rendered.error {
        TirTypeError::UnresolvedMember {
            base_type: Ty::Unknown,
            member,
        } => Some(member.clone()),
        _ => None,
    };
    let span = Span {
        file_id,
        range: rendered.range,
    };
    let warning = matches!(rendered.severity, DiagnosticSeverity::Warning);
    let mut diag = new_tir_diagnostic(vp, &rendered.error, message, span, warning);
    let diag = if let Some(member) = &unknown_member_access_member {
        diag.annotations.clear();
        diag.with_primary(
            span,
            format!("use `match` to narrow this value before accessing `{member}`"),
        )
    } else {
        diag
    };
    rendered.related.into_iter().fold(diag, |diag, related| {
        let span = Span {
            file_id: related.file_id,
            range: related.range,
        };
        let message = related.message;
        if matches!(
            rendered.error,
            TirTypeError::UncalledFunctionInCondition { .. }
                | TirTypeError::ConditionAlwaysConstant { .. }
                | TirTypeError::ComparisonAlwaysDisjoint { .. }
                | TirTypeError::DeadCode { .. }
        ) {
            return diag.with_secondary(span, message);
        }
        let diag = if unknown_member_access_member.is_some() {
            diag.with_secondary(span, message.clone())
        } else {
            diag
        };
        diag.with_related(span, message)
    })
}

fn tir_rendered_to_diagnostic_for_file(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    rendered: RenderedTirDiagnostic,
) -> Diagnostic {
    let vp = baml_compiler2_hir_ty::render::Viewpoint::for_file(db, file);
    let message = rendered.error.text(&vp);
    tir_rendered_to_diagnostic_with_message(&vp, rendered, file.file_id(db), message)
}

/// The diagnostic for `error` at `range` of `file`.
fn spanned_diagnostic(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
    error: TirTypeError,
    severity: DiagnosticSeverity,
) -> Diagnostic {
    let rendered = RenderedTirDiagnostic {
        error,
        range,
        severity,
        related: Vec::new(),
    };
    tir_rendered_to_diagnostic_for_file(db, file, rendered)
}

fn new_tir_diagnostic(
    vp: &baml_compiler2_hir_ty::render::Viewpoint<'_>,
    error: &TirTypeError,
    message: DiagnosticText,
    span: Span,
    warning: bool,
) -> Diagnostic {
    if let TirTypeError::UncalledFunctionInCondition { suggestion, .. } = error {
        let mut label = "did you mean to call this function?".to_string();
        if let Some(suggestion) = suggestion {
            label.push_str(" Replace with `");
            label.push_str(suggestion);
            label.push('`');
        }
        return Diagnostic::warning(DiagnosticId::ConditionAlwaysConstant, message)
            .with_primary(span, label)
            .with_phase(DiagnosticPhase::Type);
    }
    if let TirTypeError::ScopedTypeEscapesBlock { name, value, kind } = error {
        let spelled = value.render_with(vp);
        let label = match kind {
            ScopedTypeEscapeKind::Value => format!(
                "this has type `{spelled}`; a value leaves the block only through a type that does not mention `{name}`, such as `unknown`"
            ),
            ScopedTypeEscapeKind::Thrown => format!(
                "this throws `{spelled}`, which would be published past the block; catch it inside the block, or declare `throws {}`",
                scoped_type_relaxation(value).render_with(vp)
            ),
            ScopedTypeEscapeKind::Inferred => format!(
                "the type inferred here would be `{spelled}`; give the binding it flows into a type that does not mention `{name}`, such as `unknown`"
            ),
        };
        return runtime_type::scoped_type_escapes_block(name.as_str())
            .with_primary(span, label)
            .with_phase(DiagnosticPhase::Type);
    }
    if matches!(
        error,
        TirTypeError::TypeMismatch { .. }
            | TirTypeError::LentAsAnotherType { .. }
            | TirTypeError::UnitExpected { .. }
            | TirTypeError::SpreadTypeMismatch { .. }
            | TirTypeError::ListPatternNeverMatches { .. }
    ) {
        let base = runtime_type::mismatched_types();
        let diagnostic = if warning {
            Diagnostic::warning(base.id, base.message)
        } else {
            base
        };
        return diagnostic
            .with_primary(span, message)
            .with_phase(DiagnosticPhase::Type);
    }
    let id = tir_type_error_to_diagnostic_id(error);
    let headline = match error {
        TirTypeError::ImplicitUnit { .. } => Some("missing value"),
        _ => None,
    };
    let diagnostic = match headline {
        Some(headline) => {
            let diagnostic = if warning {
                Diagnostic::warning(id, headline)
            } else {
                Diagnostic::error(id, headline)
            };
            diagnostic.with_primary(span, message)
        }
        None => {
            let diagnostic = if warning {
                Diagnostic::warning(id, message)
            } else {
                Diagnostic::error(id, message)
            };
            diagnostic.with_primary_span(span)
        }
    };
    diagnostic.with_phase(DiagnosticPhase::Type)
}

/// Whether `owner` is a `clone` that the compiler wrote and whose block has
/// errors: they say in the class's own terms what is wrong with it.
fn block_says_why_unwritten<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: baml_compiler2_hir::body::BodyOwnerId<'db>,
) -> bool {
    use baml_compiler2_hir::{body::BodyOwnerId, item_data};
    let BodyOwnerId::Function(function) = owner else {
        return false;
    };
    item_data::function_data(db, function).metadata.origin
        == baml_compiler2_ast::FunctionOrigin::AutoDerive
        && matches!(
            item_data::method_owner(db, function),
            Some(item_data::MethodOwner::Impl(block))
                if !baml_compiler2_hir_ty::interfaces::validate_impl_signatures(db, block).is_empty()
        )
}

fn tir_type_error_to_diagnostic_id(
    error: &baml_compiler2_hir_ty::diagnostics::TirTypeError,
) -> DiagnosticId {
    use baml_compiler2_hir_ty::diagnostics::TirTypeError;
    match error {
        TirTypeError::InvalidTraceHook { .. } | TirTypeError::InvalidTrustMeBroBody { .. } => {
            DiagnosticId::MalformedAttribute
        }
        TirTypeError::TypeMismatch { .. }
        | TirTypeError::LentAsAnotherType { .. }
        | TirTypeError::ListPatternNeverMatches { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::UnresolvedMember { .. } => DiagnosticId::NoSuchField,
        TirTypeError::UnionMemberNoCommonInterface { .. } => DiagnosticId::NoSuchField,
        TirTypeError::UnionMemberAssociatedTypeConflict { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::UnknownClassField { .. } => DiagnosticId::NoSuchField,
        TirTypeError::UnknownClassPropertyShorthand { .. } => DiagnosticId::NoSuchField,
        TirTypeError::MissingRequiredClassFields { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::UnresolvedName { .. } | TirTypeError::UnresolvedPropertyShorthand { .. } => {
            DiagnosticId::UnknownVariable
        }
        TirTypeError::ComputedGenericArgumentRequiresTypeBinding { name } => {
            runtime_type::computed_generic_argument_requires_type_binding(name.as_str()).id
        }
        TirTypeError::BoundedTypeBindingRequiresElse { name } => {
            runtime_type::bounded_type_binding_requires_else(name.as_str()).id
        }
        TirTypeError::TypeBindingPendingOperand => runtime_type::type_binding_pending_operand().id,
        TirTypeError::MountedPackageCallUnsupported { path } => {
            runtime_type::mounted_package_call_unsupported(path.as_str()).id
        }
        TirTypeError::InvalidAssignmentTarget { .. } => DiagnosticId::InvalidSyntax,
        TirTypeError::InvalidRegexPattern { .. } => DiagnosticId::InvalidRegexPattern,
        TirTypeError::CannotConstructReflectionKind { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::CannotConstructAlias { .. }
        | TirTypeError::ConstructedTypeParameter { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::CannotConstructBuiltinCompanion { .. } => {
            DiagnosticId::CannotConstructBuiltinCompanion
        }
        TirTypeError::DeadCode { .. } => DiagnosticId::UnreachableCode,
        TirTypeError::ConditionAlwaysConstant { .. }
        | TirTypeError::UncalledFunctionInCondition { .. } => DiagnosticId::ConditionAlwaysConstant,
        TirTypeError::UnitExpected { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::SpreadTypeMismatch { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::InvalidSpreadOperand { .. } => DiagnosticId::InvalidSpreadOperand,
        TirTypeError::NotCallable { .. } => DiagnosticId::NotCallable,
        TirTypeError::NotIterable { .. } => DiagnosticId::NotCallable,
        TirTypeError::MisplacedLast => DiagnosticId::MisplacedLast,
        TirTypeError::NotIndexable { .. } => DiagnosticId::NotIndexable,
        TirTypeError::InvalidBinaryOp { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::OrderingDifferentTypes { .. }
        | TirTypeError::OrderingRequiresCompare { .. }
        | TirTypeError::ComparisonAlwaysDisjoint { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::InvalidUnaryOp { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::UnresolvedType { .. } => DiagnosticId::UnknownType,
        TirTypeError::ItemShadowsPackage { .. } => DiagnosticId::UnknownVariable,
        TirTypeError::NonInterfaceProjectionQualifier => DiagnosticId::TypeMismatch,
        TirTypeError::TupleElementNotAssignable | TirTypeError::FunctionFieldNeedsParens => {
            DiagnosticId::TypeMismatch
        }
        TirTypeError::TupleIndexOutOfRange { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::TupleTypeTestNeverMatches { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::UnknownAssociatedType { .. } => DiagnosticId::UnknownType,
        TirTypeError::AmbiguousAssociatedTypeProjection { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::ArgumentCountMismatch { .. }
        | TirTypeError::PositionalArgumentAfterNamed
        | TirTypeError::DuplicateNamedArgument { .. }
        | TirTypeError::UnknownNamedArgument { .. }
        | TirTypeError::TraceUnsupportedCall
        | TirTypeError::DefaultedParamPassedPositionally { .. }
        | TirTypeError::MissingRequiredArgument { .. } => DiagnosticId::ArgumentCountMismatch,
        TirTypeError::RequiredParamAfterDefault { .. }
        | TirTypeError::SelfParamDefault
        | TirTypeError::SelfParamOutsideMethod
        | TirTypeError::DefaultParamForwardReference { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::ImplicitUnit { .. } => DiagnosticId::MissingReturnExpression,
        TirTypeError::AliasCycle { .. } => DiagnosticId::AliasCycle,
        TirTypeError::CyclicAssociatedTypeBinding { .. }
        | TirTypeError::AssociatedTypeBindingTooLarge { .. } => {
            DiagnosticId::UnresolvableAssociatedTypeBinding
        }
        TirTypeError::NonExhaustive { .. } => DiagnosticId::NonExhaustiveMatch,
        TirTypeError::UnreachableArm => DiagnosticId::UnreachableArm,
        TirTypeError::OrPatternBindingTypeMismatch { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::GenericClassDestructureRequiresTypeArgs { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::RestSubPatternNotBinding => DiagnosticId::TypeMismatch,
        TirTypeError::RefutablePatternInBinding { .. } => DiagnosticId::RefutablePatternInBinding,
        TirTypeError::BindingElseMustDiverge { .. } => DiagnosticId::BindingElseMustDiverge,
        TirTypeError::DeferControlFlowEscape { .. } => DiagnosticId::DeferControlFlowEscape,
        TirTypeError::LoopControlOutsideLoop { .. } => DiagnosticId::LoopControlOutsideLoop,
        TirTypeError::LoopControlInLoopHeader { .. } => DiagnosticId::LoopControlInLoopHeader,
        TirTypeError::ThrowsContractViolation { .. }
        | TirTypeError::CallbackThrowsContractViolation { .. } => {
            DiagnosticId::ThrowsContractViolation
        }
        TirTypeError::ExtraneousThrowsDeclaration { .. }
        | TirTypeError::ImpreciseUnknownThrows { .. } => DiagnosticId::ThrowsContractExtraneous,
        TirTypeError::CannotInferTypeParameter { .. }
        | TirTypeError::CannotInferAssociatedType { .. }
        | TirTypeError::ConflictingTypeArguments { .. } => DiagnosticId::UnknownType,
        TirTypeError::CannotInferLambdaParamType { .. } => DiagnosticId::UnknownType,
        TirTypeError::WrongNumberOfTypeArgs { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::GenericFunctionValueNotSpecialized { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::WrongTypeArgArity { .. } => DiagnosticId::ArgumentCountMismatch,
        TirTypeError::ScopedTypeEscapesBlock { .. } => DiagnosticId::ScopedTypeEscapesBlock,
        TirTypeError::CannotConstructOpaqueClass { .. } => DiagnosticId::CannotConstructOpaqueClass,
        TirTypeError::UnnecessaryOptionalChaining { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::TaggedTagNotAFunction { .. } => DiagnosticId::NotCallable,
        TirTypeError::TaggedTagNotMarked { .. } | TirTypeError::TaggedTagBadBodyParam { .. } => {
            DiagnosticId::TypeMismatch
        }
        TirTypeError::InterpolatedValueMaybeNull { .. }
        | TirTypeError::RoleMarkerInUntaggedTemplate { .. }
        | TirTypeError::OutputFormatNotCalled => DiagnosticId::TypeMismatch,
        TirTypeError::AmbiguousInterfaceMethod { .. } => DiagnosticId::AmbiguousInterfaceMethod,
        TirTypeError::AmbiguousInterfaceField { .. } => DiagnosticId::AmbiguousInterfaceField,
        TirTypeError::InterfaceFieldRequiresProjection { .. } => DiagnosticId::NoSuchField,
        TirTypeError::InterfaceFieldRequiresQualifiedConstruction { .. } => {
            DiagnosticId::NoSuchField
        }
        TirTypeError::InvalidInterfaceUpcastTarget { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::InvalidSelfCallThroughInterface { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::SelflessMethodNeedsConcreteSelf { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::SelflessInstanceMember { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::ErasedSelfMethodValue { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::TypeDoesNotImplementInterface { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::BlanketBoundNotSatisfied { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::GenericBoundNotInterface { .. } => DiagnosticId::GenericBoundNotInterface,
        TirTypeError::BuiltinInterfaceNotImplementable { .. } => {
            DiagnosticId::BuiltinInterfaceNotImplementable
        }
        TirTypeError::BuiltinInterfaceNotABound { .. } => DiagnosticId::BuiltinInterfaceNotABound,
        TirTypeError::CannotInferType
        | TirTypeError::WildcardInProjectionSubject
        | TirTypeError::WildcardInAliasArgument => DiagnosticId::WildcardTypeNotAllowed,
        TirTypeError::TypeMustBeKnown { .. } => DiagnosticId::TypeMustBeKnown,
        TirTypeError::ReceiverTypeMustBeKnown { .. } => DiagnosticId::TypeMustBeKnown,
        TirTypeError::AmbiguousImplementation { .. } => DiagnosticId::TypeMustBeKnown,
        // Generic-parameter declaration hygiene.
        TirTypeError::TypeParamShadowed { .. }
        | TirTypeError::TypeParamShadowedImplParam { .. }
        | TirTypeError::DuplicateGenericParam { .. }
        | TirTypeError::UnusedTypeAliasGenericParam { .. } => DiagnosticId::DuplicateField,
        TirTypeError::TypeAliasUseTooLarge { .. } => DiagnosticId::TypeAliasUseTooLarge,
        TirTypeError::BoundedTypeArgNotConcrete { .. }
        | TirTypeError::MissingAssociatedTypeBindings { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::InterfaceProjectionBase { .. } => DiagnosticId::InterfaceProjectionBase,
        TirTypeError::InitThrowNotHandled { .. } => DiagnosticId::InitThrowNotHandled,
        TirTypeError::JsonAttributesWithOverride { .. }
        | TirTypeError::JsonRestFieldType { .. }
        | TirTypeError::JsonRestRenamed { .. }
        | TirTypeError::JsonRestRepeated { .. }
        | TirTypeError::JsonAttributeSkipped { .. }
        | TirTypeError::JsonFallbackFieldNotLiteral { .. }
        | TirTypeError::JsonFallbackNoTag { .. }
        | TirTypeError::JsonFallbackUntaggedMember { .. }
        | TirTypeError::JsonFallbackOverlap { .. } => DiagnosticId::InvalidJsonAttribute,
        TirTypeError::UnknownTag { .. } => DiagnosticId::UnknownAttribute,
        TirTypeError::TagNotAClass { .. }
        | TirTypeError::TagGenericClassNotAllowed { .. }
        | TirTypeError::TagWrongPosition { .. } => DiagnosticId::InvalidAttributeContext,
        TirTypeError::DuplicateTag { .. } => DiagnosticId::DuplicateAttribute,
        TirTypeError::TagArgNotConstant => DiagnosticId::InvalidAttributeArg,
        TirTypeError::AssignmentToGlobal { .. } => DiagnosticId::AssignmentToGlobal,
        TirTypeError::ReturnOutsideFunctionBody { .. } => DiagnosticId::ReturnOutsideFunctionBody,
        TirTypeError::GlobalInitializationCycle { .. } => DiagnosticId::GlobalInitializationCycle,
        // Interface impl conformance (BEP-044, E0113–E0139): hir_ty owns these and
        // check.rs surfaces them via `check_interfaces`.
        TirTypeError::MissingInterfaceMethod { .. } => DiagnosticId::MissingInterfaceMethod,
        TirTypeError::OutOfBodyImplementsInClassOnlyInterface { .. } => {
            DiagnosticId::OutOfBodyImplementsInClassOnlyInterface
        }
        TirTypeError::RustClassImplementsDrop { .. } => DiagnosticId::RustClassImplementsDrop,
        TirTypeError::CloneOfFieldNotClone { .. } | TirTypeError::CloneOfClassWithDrop { .. } => {
            DiagnosticId::CloneNotWritten
        }
        TirTypeError::UnknownInterfaceMember { .. } => DiagnosticId::UnknownInterfaceMember,
        TirTypeError::MissingInterfaceField { .. } => DiagnosticId::MissingInterfaceField,
        TirTypeError::InterfaceFieldTypeMismatch { .. } => DiagnosticId::InterfaceFieldTypeMismatch,
        TirTypeError::InterfaceMethodSignatureMismatch { .. }
        | TirTypeError::InterfaceMethodAddsGenericBound { .. } => {
            DiagnosticId::InterfaceMethodSignatureMismatch
        }
        TirTypeError::MissingRequiredInterface { .. } => DiagnosticId::MissingRequiredInterface,
        TirTypeError::ImplTargetNotInterface { .. } => DiagnosticId::NotAnInterface,
        TirTypeError::ImplTargetNotConcrete { .. } => DiagnosticId::ImplTargetNotConcrete,
        TirTypeError::UnconstrainedImplTypeParam { .. } => DiagnosticId::UnconstrainedImplTypeParam,
        TirTypeError::ImplViolatesOrphanRule { .. } | TirTypeError::DefaultImplOrphan { .. } => {
            DiagnosticId::ImplViolatesOrphanRule
        }
        TirTypeError::InvalidDefaultImplTarget { .. }
        | TirTypeError::DefaultImplAbstractAssociatedType { .. } => {
            DiagnosticId::InvalidDefaultImpl
        }
        TirTypeError::InherentMethodCollidesWithDefaultImpl { .. } => {
            DiagnosticId::InherentMethodCollidesWithDefaultImpl
        }
        TirTypeError::InvalidInlineTarget { .. } => DiagnosticId::InvalidInlineTarget,
        TirTypeError::RecursiveInlineFunction { .. } => DiagnosticId::RecursiveInlineFunction,
        TirTypeError::CallSiteInlineFunctionValue { .. } => {
            DiagnosticId::CallSiteInlineFunctionValue
        }
        TirTypeError::UnknownInterfaceFieldLink { .. } => DiagnosticId::UnknownInterfaceFieldLink,
        TirTypeError::UnknownClassFieldInInterfaceLink { .. } => {
            DiagnosticId::UnknownClassFieldInInterfaceLink
        }
        TirTypeError::DuplicateInterfaceFieldLink { .. } => {
            DiagnosticId::DuplicateInterfaceFieldLink
        }
        TirTypeError::InterfaceRequiresNonInterface { .. } => {
            DiagnosticId::InterfaceRequiresNonInterface
        }
        TirTypeError::InterfaceRequiresCycle { .. } => DiagnosticId::InterfaceExtendsCycle,
        TirTypeError::UnknownAssociatedTypeBinding { .. }
        | TirTypeError::DuplicateAssociatedTypeBinding { .. }
        | TirTypeError::MissingImplAssociatedTypeBinding { .. }
        | TirTypeError::AssociatedTypeBindingsOnImplementsTarget { .. }
        | TirTypeError::AssociatedTypeBindingViolatesBound { .. }
        | TirTypeError::AssociatedTypeDefaultViolatesBound { .. }
        | TirTypeError::CyclicImplHeader => DiagnosticId::TypeMismatch,
        TirTypeError::InterfaceMethodMissingThrows { .. } => {
            DiagnosticId::InterfaceMethodMissingThrows
        }
        TirTypeError::FunctionTypeMissingThrows => DiagnosticId::FunctionTypeMissingThrows,
    }
}

/// Render `ty` as seen from `file`: a declaration of the file's namespace
/// bare, the rest of its package `root.`-qualified, cross-package names by
/// the package's edge name
/// ([`Viewpoint::for_file`](baml_compiler2_hir_ty::render::Viewpoint::for_file)). This is the type
/// printer every diagnostic message produced by [`check_file`] uses; IDE
/// surfaces that must match diagnostic wording render through it too.
pub fn display_ty_for_file(db: &dyn baml_compiler2_hir::Db, file: SourceFile, ty: &Ty) -> String {
    ty.render_with(&baml_compiler2_hir_ty::render::Viewpoint::for_file(
        db, file,
    ))
}

#[cfg(test)]
impl<'db> ProjectDiagnostics<'db> {
    pub(crate) fn from_parts_for_test(
        db: &'db ProjectDatabase,
        diagnostics: Vec<Diagnostic>,
    ) -> Self {
        Self { db, diagnostics }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use baml_base::Name;
    use baml_compiler_diagnostics::Severity;
    use text_size::{TextRange, TextSize};

    use super::*;
    use crate::testing::setup_test_db;

    fn single_file(source: &str) -> (ProjectDatabase, SourceFile) {
        let db = setup_test_db(source);
        let file = db.workspace_files()[0];
        (db, file)
    }

    /// The `id` and the message of everything that is wrong in `file`, with the code
    /// it is about.
    fn found(db: &ProjectDatabase, file: SourceFile) -> Vec<(DiagnosticId, String, String)> {
        let text = file.written_text(db);
        check_file(db, file)
            .into_iter()
            .map(|one| {
                let place = one.primary_span().map(|span| text[span.range].to_string());
                (one.id, one.message, place.unwrap_or_default())
            })
            .collect()
    }

    /// A program whose text was made from `written`: `parts` are its pieces, each with
    /// whether the `#[m]` at the start of `written` made it.
    fn made_file(written: &str, parts: &[(bool, &str)]) -> (ProjectDatabase, SourceFile) {
        use baml_base::{ExpansionPart, PartOrigin};
        use salsa::Setter as _;

        let mut text = String::new();
        let mut origins = Vec::new();
        for (is_made, part) in parts {
            origins.push(ExpansionPart {
                start: TextSize::of(text.as_str()),
                origin: if *is_made {
                    PartOrigin::Macro(TextRange::up_to(TextSize::of("#[m]")))
                } else {
                    let at = written.find(part.trim_start()).unwrap();
                    let before = part.len() - part.trim_start().len();
                    PartOrigin::Written(TextSize::try_from(at - before).unwrap())
                },
            });
            text.push_str(part);
        }
        let (mut db, file) = single_file(&text);
        let expansion = baml_base::Expansion {
            written: written.to_string(),
            parts: origins,
            failures: vec![],
            has_unrun: false,
        };
        file.set_expansion(&mut db)
            .to(Some(std::sync::Arc::new(expansion)));
        (db, file)
    }

    #[test]
    fn a_name_that_an_unrun_macro_could_make_is_not_missing() {
        let user = "function f(p: OrderPatch) -> int { p.id + g() + Order.meta() }\n";
        let ids = |source: &str| -> Vec<DiagnosticId> {
            let (db, file) = single_file(source);
            let found = found(&db, file);
            found.into_iter().map(|(id, ..)| id).collect()
        };
        let class = "class Order { id: int }\n";
        assert_eq!(ids(&format!("{class}{user}")).len(), 3);
        assert_eq!(
            ids(&format!("#[patch]\n{class}{user}")),
            [DiagnosticId::MacroError]
        );
        // The syntax error is the reason, and it stays.
        let broken = ids(&format!("#[patch]\nclass Order {{ id: }}\n{user}"));
        assert_eq!(broken, [DiagnosticId::UnexpectedToken]);
        // Without a macro, a syntax error is not a reason.
        let broken = ids(&format!("class Order {{ id: }}\n{user}"));
        assert!(broken.contains(&DiagnosticId::UnknownType), "{broken:?}");

        // The `#[m]` was taken away, and only the reason says why.
        let written = format!("#[m]\n{class}{user}");
        let blank = written.replace("#[m]", "    ");
        let (db, file) = made_file(&written, &[(false, &blank)]);
        assert_eq!(found(&db, file).len(), 3, "no other error is there");
        let (db, file) = made_file(&written, &[(true, "\n"), (false, &written[5..])]);
        assert_eq!(found(&db, file).len(), 3, "the macro was run");
    }

    #[test]
    fn dead_code_is_blamed_on_the_macro_that_made_it() {
        for (code, made, place) in [
            ("{\n  own x = 1;\n  x\n}", "{ return 1; ", "#[m]"),
            // What the user made unreachable is shown there.
            ("{ return 1; 2 }", "{ ", "2"),
        ] {
            let head = "function f() -> int ";
            let (db, file) = made_file(
                &format!("#[m]\n{head}{code}\n"),
                &[(false, head), (true, made), (false, code), (true, " }\n")],
            );
            let found = found(&db, file);
            let [(DiagnosticId::UnreachableCode, message, at)] = found.as_slice() else {
                panic!("{found:?}");
            };
            let is_blamed = message.ends_with(" in the code that this macro made");
            assert_eq!((at.as_str(), is_blamed), (place, place == "#[m]"));
        }
    }

    #[test]
    fn the_first_line_says_that_a_macro_made_the_code() {
        for (message, expected) in [
            ("bad", "bad in the code that this macro made"),
            ("bad.", "bad in the code that this macro made."),
            ("bad:\nwhy.", "bad in the code that this macro made:\nwhy."),
        ] {
            let mut one = Diagnostic::error(DiagnosticId::TypeMismatch, message);
            say_that_it_is_made(&mut one);
            assert_eq!(one.message, expected);
        }
    }

    /// A name is looked up by its place, as for the code of a macro.
    #[test]
    fn a_text_branch_of_a_tagged_template_hides_no_variable() {
        use baml_compiler2_hir::resolve::{ResolvedName, resolve_name_at};

        for template in [
            "${for (own x in xs)}${@x}${endfor}${if true}y${endif}",
            "${for (own x in xs)}${@x}${endfor}${if true}${endif}",
            "${for (own x in xs)}${@x}${endfor}${if true}y${else}n${endif}",
            "${for (own x in xs)}${@x}${endfor}${if true}y${else if false}z${endif}",
            "${for (own x in xs)}${if @x > 1}y${else}n${endif}${@x}${endfor}",
            "${if true}${for (own x in xs)}${@x}${endfor}${else}n${endif}",
            "${if true}y${endif}${for (own x in xs)}${@x}${endfor}",
            "${for (own x = 0; x < 2; x += 1)}${@x}${endfor}${if true}y${endif}",
        ] {
            let source =
                format!("function f(xs: int[]) -> int {{ own p = prompt`{template}`; 1 }}");
            let (db, file) = single_file(&source.replace('@', ""));
            for (count, (at, _)) in source.match_indices('@').enumerate() {
                let at = TextSize::try_from(at - count).unwrap();
                let found = resolve_name_at(&db, file, at, &Name::new("x"));
                assert!(matches!(found, ResolvedName::Local { .. }), "{template}");
            }
        }
    }

    #[test]
    fn a_type_named_quote_is_warned_about() {
        let (db, file) = single_file(
            "class quote { a: int, b: int }
            function f(a: int, b: int, q: quote) -> quote[] { [quote { a, b }, quote { ...q }] }",
        );
        let found = found(&db, file);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].2, "quote");
    }

    #[test]
    fn a_type_named_scope_is_warned_about() {
        let (db, file) = single_file(
            "class scope { a: int, b: int }
            function f(a: int, b: int, s: scope) -> scope[] { [scope { a, b }, scope { ...s }] }",
        );
        let found = found(&db, file);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].2, "scope");
    }

    #[test]
    fn b_1681_if_own_function_return_and_throws_unions_compile_without_parse_errors() {
        let source = "function Demo(x: unknown) -> int { if own callback: (int, image) -> string | int throws unknown = x { 1 } else { 0 } }";
        let (db, file) = single_file(source);
        let parse_errors = baml_parser::typed_parse_errors(&db, file);
        assert!(
            parse_errors.is_empty(),
            "unparenthesized bare return and throws unions must parse: {parse_errors:#?}"
        );
        let diagnostics = check_file(&db, file);
        assert!(
            diagnostics.is_empty(),
            "the unparenthesized `if own` function type should compile: {diagnostics:#?}"
        );
    }

    #[test]
    fn ambiguous_function_union_reaches_compiler_diagnostics_at_the_pipe() {
        let source = "type Callback = (int) -> string | (image) -> bool";
        let (db, file) = single_file(source);
        let diagnostics = check_file(&db, file);
        let ambiguous: Vec<_> = diagnostics
            .iter()
            .filter(|diag| diag.id == DiagnosticId::AmbiguousUnion)
            .collect();
        assert_eq!(ambiguous.len(), 1, "{diagnostics:#?}");
        let span = ambiguous[0].primary_span().expect("pipe span");
        let start: usize = span.range.start().into();
        let end: usize = span.range.end().into();
        assert_eq!(&source[start..end], "|");
        assert_eq!(ambiguous[0].message, "ambiguous union");
        let rendered = ambiguous[0].message_with_primary_label();
        assert!(!rendered.contains('\n'), "{rendered}");
        assert_eq!(
            rendered,
            "ambiguous union: use parentheses to make the intended grouping explicit: \
             `(int) -> (string | (image) -> bool)` or `((int) -> string) | ((image) -> bool)`"
        );
    }

    #[test]
    fn retired_runtime_identity_forms_are_rejected() {
        for source in [
            "function main() -> string { $id }",
            "function main() -> string { baml.id.current() }",
            "function main() -> string { baml.id.new() }",
            "function main() -> string { baml.id.set(\"x\") }",
            "function main() -> string { boundary.id.current() }",
            "function main() -> unknown { boundary.id() }",
            "function leaf(x: int) -> int { x } function main() -> int { leaf(1, $id = 2) }",
        ] {
            let (db, file) = single_file(source);
            let diagnostics = check_file(&db, file);
            assert!(
                diagnostics
                    .iter()
                    .any(|diag| diag.severity == Severity::Error),
                "removed identity form unexpectedly accepted: {source}"
            );
        }
    }

    fn dummy_file_id() -> FileId {
        FileId::new(0)
    }

    fn dummy_rendered(severity: DiagnosticSeverity) -> RenderedTirDiagnostic {
        RenderedTirDiagnostic {
            error: baml_compiler2_hir_ty::diagnostics::TirTypeError::TypeMismatch {
                expected: baml_type::Ty::Never,
                got: baml_type::Ty::Never,
            },
            range: TextRange::new(TextSize::from(0u32), TextSize::from(5u32)),
            severity,
            related: Vec::new(),
        }
    }

    #[test]
    fn tir_warning_severity_maps_to_warning_diagnostic() {
        let (db, _) = single_file("");
        let viewpoint = baml_compiler2_hir_ty::render::Viewpoint::canonical(&db);
        let rendered = dummy_rendered(DiagnosticSeverity::Warning);
        let diag = tir_rendered_to_diagnostic_with_message(
            &viewpoint,
            rendered,
            dummy_file_id(),
            "test message".into(),
        );
        assert_eq!(
            diag.severity,
            Severity::Warning,
            "DiagnosticSeverity::Warning must produce a warning-level Diagnostic"
        );
    }

    #[test]
    fn tir_error_severity_maps_to_error_diagnostic() {
        let (db, _) = single_file("");
        let viewpoint = baml_compiler2_hir_ty::render::Viewpoint::canonical(&db);
        let rendered = dummy_rendered(DiagnosticSeverity::Error);
        let diag = tir_rendered_to_diagnostic_with_message(
            &viewpoint,
            rendered,
            dummy_file_id(),
            "test message".into(),
        );
        assert_eq!(
            diag.severity,
            Severity::Error,
            "DiagnosticSeverity::Error must produce an error-level Diagnostic"
        );
    }

    #[test]
    fn check_file_reports_concrete_callback_throws_violation() {
        let (db, file) = single_file(
            r#"function forward(cb: (x: int) -> int) -> int {
  return cb(1)
}

function demo() -> int throws never {
  return forward((x: int) -> int {
    throw "boom"
  })
}
"#,
        );

        let diagnostics = check_file(&db, file);
        let diag = diagnostics
            .iter()
            .find(|diag| {
                diag.id == DiagnosticId::ThrowsContractViolation
                    && diag.message.contains("declared throws is `never`")
                    && diag.message.contains("`string`")
            })
            .expect("concrete callback throws violation");
        assert!(diag.related_info.is_empty());
    }

    fn throws_violations(source: &str) -> Vec<String> {
        let (db, file) = single_file(source);
        check_file(&db, file)
            .into_iter()
            .filter(|diag| diag.id == DiagnosticId::ThrowsContractViolation)
            .map(|diag| diag.message)
            .collect()
    }

    #[test]
    fn uncovered_unknown_from_a_stored_function_type_suggests_unknown_error() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Tool {
    run: () -> int throws unknown,
}

function run_tool(tool: Tool) -> int throws Boom {
    (tool.run)()
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert_eq!(
            message,
            "declared throws is `Boom`, but this function may also throw `unknown`\n\
             help: declare a specific error type where `unknown` comes from: a function \
             type or interface method written `throws unknown` should name the error type \
             its implementations must throw\n\
             help: if the `unknown` comes from code you don't control, convert it where \
             it enters: `catch_all (e) { _ => throw baml.errors.UnknownError.from<Boom>(e) }`, \
             then declare `throws Boom | baml.errors.UnknownError`. Removing the clause, or \
             writing `throws Boom | _`, also compiles, but passes `unknown` on to callers"
        );
    }

    #[test]
    fn uncovered_unknown_under_throws_never_suggests_wrapping_everything() {
        let messages = throws_violations(
            r#"class Tool {
    run: () -> int throws unknown,
}

function run_tool(tool: Tool) -> int throws never {
    (tool.run)()
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert_eq!(
            message,
            "declared throws is `never`, but this function may also throw `unknown`\n\
             help: declare a specific error type where `unknown` comes from: a function \
             type or interface method written `throws unknown` should name the error type \
             its implementations must throw\n\
             help: if the `unknown` comes from code you don't control, convert it where \
             it enters: `catch_all (e) { _ => throw baml.errors.UnknownError.from<never>(e) }`, \
             then declare `throws baml.errors.UnknownError`. Removing the `throws` clause \
             also compiles, but passes `unknown` on to callers"
        );
    }

    #[test]
    fn uncovered_unknown_from_a_callee_parameter_names_that_parameter() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

function apply(f: () -> int throws unknown) -> int {
    f()
}

function caller() -> int throws never {
    apply(() -> int { throw Boom { message: "x" } }) catch (e) {
        Boom => 0,
    }
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(
            lines.len(),
            3,
            "message, parameter help, general help: {message}"
        );
        assert_eq!(
            lines[1],
            "help: parameter `f` of `apply` is declared `throws unknown`, which hides what \
             the function passed to it throws. Declare the specific error type it must throw \
             instead, or remove `throws unknown` so a call to `apply` throws what its \
             argument throws"
        );
        assert!(
            lines[2].contains("UnknownError.from<never>(e)"),
            "{message}"
        );
    }

    #[test]
    fn uncovered_unknown_from_the_function_s_own_parameter_names_it() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

function call_it(f: () -> int throws unknown) -> int throws Boom {
    f()
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(
            lines.len(),
            3,
            "message, parameter help, general help: {message}"
        );
        assert_eq!(
            lines[1],
            "help: parameter `f` is declared `throws unknown`, which hides what the function \
             passed to it throws. Declare the specific error type it must throw instead, or \
             remove `throws unknown` so BAML infers what `f` throws at each call"
        );
        assert!(lines[2].contains("UnknownError.from<Boom>(e)"), "{message}");
    }

    #[test]
    fn uncovered_unknown_from_a_method_parameter_names_that_parameter() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Runner {
    label: string,

    function apply(self, f: () -> int throws unknown) -> int {
        f()
    }
}

function caller(runner: Runner) -> int throws never {
    runner.apply(() -> int { throw Boom { message: "x" } }) catch (e) {
        Boom => 0,
    }
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(
            lines.len(),
            3,
            "message, parameter help, general help: {message}"
        );
        assert!(
            lines[1].starts_with("help: parameter `f` of `apply` is declared `throws unknown`"),
            "{message}"
        );
    }

    #[test]
    fn clause_that_already_lists_unknown_error_is_not_told_to_add_it_again() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Tool {
    run: () -> int throws unknown,
}

function run_tool(tool: Tool) -> int throws Boom | baml.errors.UnknownError {
    (tool.run)()
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(lines.len(), 3, "{message}");
        assert_eq!(
            lines[2],
            "help: if the `unknown` comes from code you don't control, convert it where \
             it enters: `catch_all (e) { _ => throw baml.errors.UnknownError.from<Boom>(e) }`; \
             the clause already lists `baml.errors.UnknownError`. Removing the clause, or \
             writing `throws baml.errors.UnknownError | Boom | _`, also compiles, but passes \
             `unknown` on to callers"
        );
    }

    #[test]
    fn unknown_from_elsewhere_in_a_callee_does_not_blame_an_inferred_parameter() {
        let messages = throws_violations(
            r#"class Tool {
    run: () -> int throws unknown,
}

function apply(tool: Tool, f: () -> int) -> int {
    f() + (tool.run)()
}

function caller(tool: Tool) -> int throws never {
    apply(tool, () -> int { 1 })
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw `unknown`"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
        assert_eq!(message.lines().count(), 3, "{message}");
    }

    #[test]
    fn unused_unknown_parameter_of_a_callee_is_not_blamed() {
        let messages = throws_violations(
            r#"class Tool {
    run: () -> int throws unknown,
}

function apply(tool: Tool, f: () -> int throws unknown) -> int {
    (tool.run)()
}

function caller(tool: Tool) -> int throws never {
    apply(tool, () -> int { 1 })
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw `unknown`"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
        assert_eq!(message.lines().count(), 3, "{message}");
    }

    #[test]
    fn unknown_parameter_of_a_callee_is_not_blamed_when_unknown_also_enters_elsewhere() {
        let messages = throws_violations(
            r#"class Tool {
    run: () -> int throws unknown,
}

function apply(tool: Tool, f: () -> int throws unknown) -> int {
    f() + (tool.run)()
}

function caller(tool: Tool) -> int throws never {
    apply(tool, () -> int { 1 })
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw `unknown`"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
        assert_eq!(message.lines().count(), 3, "{message}");
    }

    #[test]
    fn unknown_parameter_is_not_blamed_when_a_catch_merges_it_with_another_source() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Tool {
    run: () -> int throws unknown,
}

function apply(tool: Tool, f: (int) -> int throws unknown) -> int {
    f((tool.run)()) catch (e) {
        Boom => 0,
    }
}

function caller(tool: Tool) -> int throws never {
    apply(tool, (x: int) -> int { x })
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw `unknown`"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
        assert_eq!(message.lines().count(), 3, "{message}");
    }

    #[test]
    fn unknown_parameter_is_not_blamed_when_an_alias_of_unknown_is_also_thrown() {
        let messages = throws_violations(
            r#"type AnyError = unknown

function apply(f: () -> int throws unknown, e: AnyError) -> int {
    own n = f();
    if (n > 0) {
        throw e;
    }
    n
}

function caller(e: AnyError) -> int throws never {
    apply(() -> int { 1 }, e)
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
    }

    #[test]
    fn own_parameter_is_not_blamed_when_a_catch_merges_an_unknown_argument() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Tool {
    run: () -> int throws unknown,
}

function call_it(tool: Tool, f: (int) -> int throws unknown) -> int throws never {
    f((tool.run)()) catch (e) {
        Boom => 0,
    }
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw `unknown`"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
        assert_eq!(message.lines().count(), 3, "{message}");
    }

    #[test]
    fn callee_parameter_is_not_blamed_when_a_catch_merges_an_unknown_argument() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Tool {
    run: () -> int throws unknown,
}

function apply(f: () -> int throws unknown, x: int) -> int {
    f() + x
}

function caller(tool: Tool) -> int throws never {
    apply(() -> int { 1 }, (tool.run)()) catch (e) {
        Boom => 0,
    }
}
"#,
        );
        let [message] = messages.as_slice() else {
            panic!("expected one E0096, got: {messages:?}");
        };
        assert!(message.contains("may also throw `unknown`"), "{message}");
        assert!(!message.contains("parameter"), "{message}");
        assert_eq!(message.lines().count(), 3, "{message}");
    }

    #[test]
    fn uncovered_known_type_carries_no_unknown_error_help() {
        let messages = throws_violations(
            r#"class Boom {
    message: string,
}

class Bang {
    message: string,
}

function demo() -> int throws Boom {
    throw Bang { message: "y" }
}
"#,
        );
        assert_eq!(
            messages,
            ["declared throws is `Boom`, but this function may also throw `Bang`"]
        );
    }

    #[test]
    fn check_file_reports_interface_method_missing_throws() {
        let (db, file) = single_file(
            r#"interface Store {
    function get(self, key: string) -> string
    function get_or(self, key: string, fallback: string) -> string {
        fallback
    }
    function put(self, key: string) -> string throws never
}
"#,
        );

        let diagnostics = check_file(&db, file);
        let missing: Vec<&str> = diagnostics
            .iter()
            .filter(|diag| diag.id == DiagnosticId::InterfaceMethodMissingThrows)
            .map(|diag| diag.message.as_str())
            .collect();
        assert_eq!(missing.len(), 2, "required + default, got: {missing:?}");
        assert!(missing.iter().any(|m| m.contains("`get`")));
        assert!(missing.iter().any(|m| m.contains("`get_or`")));
    }

    #[test]
    fn an_unresolved_throws_clause_is_reported_once_at_its_own_span() {
        for body in [
            "0",
            r#"own a: string = "x"; 0"#,
            r#"own a: string = "x"; own b: bool = true; 0"#,
        ] {
            let source = format!("function f() -> int throws Nonexistent {{ {body} }}\n");
            let (db, file) = single_file(&source);
            let unresolved: Vec<_> = check_file(&db, file)
                .into_iter()
                .filter(|diag| diag.id == DiagnosticId::UnknownType)
                .collect();
            assert_eq!(
                unresolved.len(),
                1,
                "one clause, one report; body `{body}` gave {unresolved:?}"
            );
            let span = unresolved[0].annotations[0].span.range;
            assert_eq!(
                &source[span], "Nonexistent",
                "the report underlines the clause itself"
            );
        }
    }

    #[test]
    fn an_unresolved_type_in_a_parameter_default_anchors_at_its_own_span() {
        let source = r#"function parameter_default(
  value: int = { own typed: MissingDefault = 1; 1 }
) -> int {
  value
}
"#;
        let (db, file) = single_file(source);
        let unresolved: Vec<_> = check_file(&db, file)
            .into_iter()
            .filter(|diag| diag.id == DiagnosticId::UnknownType)
            .collect();
        assert_eq!(unresolved.len(), 1, "{unresolved:?}");
        let span = unresolved[0].annotations[0].span.range;
        assert_eq!(&source[span], "MissingDefault");
    }

    #[test]
    fn an_unresolved_type_in_a_required_interface_method_is_reported() {
        let source =
            "interface Store {\n    function get(self, key: string) -> Missing throws never\n}\n";
        let (db, file) = single_file(source);
        let unresolved: Vec<_> = check_file(&db, file)
            .into_iter()
            .filter(|diag| diag.id == DiagnosticId::UnknownType)
            .collect();
        assert_eq!(unresolved.len(), 1, "{unresolved:?}");
        let span = unresolved[0].annotations[0].span.range;
        assert_eq!(&source[span], "Missing", "the report underlines the type");
    }

    #[test]
    fn required_interface_signatures_resolve_self_and_method_generics() {
        let (db, file) = single_file(
            r#"interface Iter {
    type Item
    type Error
    function next(self) -> Self.Item throws Self.Error
    function map_to<Out>(self, seed: Out) -> Out throws Self.Error
    function clone_me(self) -> Self throws never
}

interface Pair<A, B> {
    type Joined
    function join<Extra>(self, a: A, b: B, e: Extra) -> Self.Joined throws never
}
"#,
        );
        let unresolved: Vec<_> = check_file(&db, file)
            .into_iter()
            .filter(|diag| diag.id == DiagnosticId::UnknownType)
            .collect();
        assert!(unresolved.is_empty(), "{unresolved:?}");
    }

    #[test]
    fn unknown_is_not_operator_permissive_but_error_cascades_stay_quiet() {
        let (db, file) = single_file(
            "function op(a: unknown) -> int throws never { return a + 1 }\nfunction call(g: unknown) -> int throws never { return g(1) }\n",
        );
        let ids: Vec<_> = check_file(&db, file).into_iter().map(|d| d.id).collect();
        assert!(ids.contains(&DiagnosticId::InvalidOperator), "{ids:?}");
        assert!(ids.contains(&DiagnosticId::NotCallable), "{ids:?}");

        for source in [
            "function ord(a: unknown) -> bool throws never { return a < 1 }\n",
            "function ord(a: unknown, b: unknown) -> bool throws never { return a < b }\n",
        ] {
            let (db, file) = single_file(source);
            let ids: Vec<_> = check_file(&db, file).into_iter().map(|d| d.id).collect();
            assert!(
                ids.contains(&DiagnosticId::InvalidOperator),
                "ordering on `unknown` must report: {source} gave {ids:?}"
            );
        }

        let (db, file) = single_file(
            "function f() -> int throws never {\n  own a: NoSuchType = 1\n  return a + 1\n}\n",
        );
        let ids: Vec<_> = check_file(&db, file).into_iter().map(|d| d.id).collect();
        assert!(ids.contains(&DiagnosticId::UnknownType), "{ids:?}");
        assert!(
            !ids.contains(&DiagnosticId::InvalidOperator),
            "an errored operand must not cascade an operator report: {ids:?}"
        );
    }

    #[test]
    fn every_interface_bound_position_reports_an_unresolved_head() {
        let cases = [
            (
                "generic parameter",
                "interface Named<T> { function n(self) -> T throws never }\ninterface Box<T extends Named<NoSuchType>> {\n    function get(self) -> int throws never\n}\n",
            ),
            (
                "associated-type bound",
                "interface Named<T> { function n(self) -> T throws never }\ninterface Box {\n    type A extends Named<NoSuchType>\n    function get(self) -> int throws never\n}\n",
            ),
            (
                "associated-type default",
                "interface Box {\n    type Item = NoSuchType\n    function get(self) -> int throws never\n}\n",
            ),
        ];
        for (position, source) in cases {
            let (db, file) = single_file(source);
            let unresolved: Vec<_> = check_file(&db, file)
                .into_iter()
                .filter(|diag| diag.id == DiagnosticId::UnknownType)
                .collect();
            assert_eq!(unresolved.len(), 1, "{position}: {unresolved:?}");
            let span = unresolved[0].annotations[0].span.range;
            assert_eq!(
                &source[span], "NoSuchType",
                "{position}: the report underlines the unresolved head"
            );
        }
    }

    #[test]
    fn an_interface_generic_bound_obeys_the_rules_a_class_bound_does() {
        let (db, file) = single_file(
            "class Plain { f: int }\ninterface I<T extends Plain> { function g(self) -> T throws never }\n",
        );
        let ids: Vec<_> = check_file(&db, file).into_iter().map(|d| d.id).collect();
        assert!(
            ids.contains(&DiagnosticId::GenericBoundNotInterface),
            "{ids:?}"
        );
    }

    #[test]
    fn self_referential_associated_bound_checks_clean() {
        let (db, file) = single_file(
            r#"interface Iface {
    type Assoc extends Iface
    fld: string
    function reqmethod(self) -> string throws never
}
"#,
        );

        let errors: Vec<String> = check_file(&db, file)
            .into_iter()
            .filter(|diag| diag.severity == Severity::Error)
            .map(|diag| diag.message)
            .collect();
        assert!(errors.is_empty(), "expected a clean check, got: {errors:?}");
    }

    #[test]
    fn check_file_reports_builtin_function_default_constraints() {
        let (db, file) = single_file(
            r#"rust function BadBuiltin(
  a: int = b,
  b: int = 1,
  label: string = 2,
  required: int
) -> int
"#,
        );

        let diagnostics = check_file(&db, file);
        let messages = diagnostics
            .iter()
            .map(|diag| diag.message.as_str())
            .collect::<Vec<_>>();

        assert!(
            messages.contains(&"default for parameter `a` cannot reference later parameter `b`"),
            "missing forward-reference diagnostic; got {messages:#?}"
        );
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message == "mismatched types"
                    && diagnostic.annotations.iter().any(|annotation| {
                        annotation.message.as_deref() == Some("expected `string`, found `2`")
                    })
            }),
            "missing default type-mismatch diagnostic; got {diagnostics:#?}"
        );
        assert!(
            messages.contains(
                &"required parameter `required` cannot appear after a defaulted parameter"
            ),
            "missing required-after-default diagnostic; got {messages:#?}"
        );
    }

    #[test]
    fn check_file_reports_builtin_self_default_constraint() {
        let (db, file) = single_file(
            r#"class Counter {
  value: int

  rust function Current(self = null) -> int
}
"#,
        );

        let messages = check_file(&db, file)
            .into_iter()
            .map(|diag| diag.message)
            .collect::<Vec<_>>();

        assert!(
            messages
                .iter()
                .any(|message| message == "`self` cannot have a default value"),
            "missing self-default diagnostic; got {messages:#?}"
        );
    }

    #[test]
    fn parse_error_in_body_taints_scope_and_descendants() {
        let (db, file) = single_file(
            "function Broken() -> int {\n  own broken = 1 + ;\n  own f = (x: int) -> { x + 1 };\n  f(2)\n}\n",
        );

        let index = file_semantic_index(&db, file);
        let parse_errors = baml_parser::typed_parse_errors(&db, file);
        assert!(
            !parse_errors.is_empty(),
            "missing right-hand operand should produce a parse error"
        );

        let tainted = parse_error_tainted_scopes(index, &parse_errors);
        assert!(
            !tainted.is_empty(),
            "the broken function body should be tainted"
        );

        let lambda_idx = index
            .scopes
            .iter()
            .position(|s| s.kind == ScopeKind::Lambda)
            .expect("a descendant lambda scope should exist");
        assert!(
            tainted.contains(&lambda_idx),
            "descendant lambda scope (index {lambda_idx}) must be tainted, got {tainted:?}"
        );

        for &i in &tainted {
            let scope = &index.scopes[i];
            for d in scope.descendants.start.index()..scope.descendants.end.index() {
                assert!(
                    tainted.contains(&(d as usize)),
                    "descendant {d} of tainted scope {i} must also be tainted"
                );
            }
        }
    }

    #[test]
    fn structural_parse_error_does_not_taint_scopes() {
        let (db, file) = single_file(
            "class 123Bad {\n  field: string\n}\n\nfunction Good() -> int {\n  42\n}\n",
        );

        let index = file_semantic_index(&db, file);
        let parse_errors = baml_parser::typed_parse_errors(&db, file);
        assert!(
            !parse_errors.is_empty(),
            "invalid class name should produce a parse error"
        );

        let tainted = parse_error_tainted_scopes(index, &parse_errors);
        assert!(
            tainted.is_empty(),
            "a structural parse error must not taint any scope, got {tainted:?}"
        );
    }

    #[test]
    fn sort_diagnostics_is_a_total_order_over_ties() {
        let at = |start: u32, end: u32| Span {
            file_id: FileId::new(0),
            range: TextRange::new(start.into(), end.into()),
        };
        let make = |id, sev, end, phase| {
            let mut d = Diagnostic::new(id, sev, "dup");
            d = d.with_primary_span(at(10, end)).with_phase(phase);
            d
        };
        let originals = vec![
            make(
                DiagnosticId::TypeMismatch,
                Severity::Error,
                20,
                DiagnosticPhase::Type,
            ),
            make(
                DiagnosticId::UnknownType,
                Severity::Warning,
                15,
                DiagnosticPhase::Parse,
            ),
            make(
                DiagnosticId::TypeMismatch,
                Severity::Warning,
                20,
                DiagnosticPhase::Type,
            ),
            make(
                DiagnosticId::UnknownVariable,
                Severity::Error,
                20,
                DiagnosticPhase::Hir,
            ),
        ];

        let mut canonical = originals.clone();
        sort_diagnostics(&mut canonical);
        for rotate in 0..originals.len() {
            let mut perm = originals.clone();
            perm.rotate_left(rotate);
            perm.reverse();
            sort_diagnostics(&mut perm);
            assert_eq!(
                format!("{perm:?}"),
                format!("{canonical:?}"),
                "sort is not a total order: permutation (rotate {rotate}, reversed) diverged",
            );
        }
        assert_eq!(canonical[0].primary_span().unwrap().range.end(), 15.into());
    }

    #[test]
    fn test_check_parse_error() {
        let (db, _file) = single_file("class Foo {");

        assert!(!collect_compiler2_diagnostics(&db).is_empty());
    }

    #[test]
    fn narrowed_all_dirty_equals_honest() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db
            .add_source_root(crate::SourceRootSpec::new(
                "/narrow-eq",
                baml_base::SourceRootKind::Workspace,
            ))
            .expect("fresh workspace root");
        db.add_or_update_files_in(
            root,
            [
                (
                    Path::new("/narrow-eq/a.baml"),
                    "class Foo {\n  x: int\n}\nfunction bad() -> int {\n  \"nope\"\n}\n",
                ),
                (
                    Path::new("/narrow-eq/b.baml"),
                    "function ok() -> int {\n  1\n}\n",
                ),
            ],
        )
        .unwrap();

        let honest = collect_compiler2_diagnostics(&db);
        let narrowed = collect_compiler2_diagnostics_narrowed(&db, &|_| true, Vec::new());
        assert_eq!(
            honest, *narrowed.merged,
            "narrowed all-true must equal honest"
        );
        let source_files = baml_compiler2_hir::compiler2_all_files(&db);
        let package_level = package_level_diagnostics(&db, &source_files);
        assert_eq!(
            narrowed.merged.len(),
            narrowed.fresh.len() + package_level.len(),
            "merged = fresh + package-level (precomputed empty)"
        );
        let mut fresh_sorted = narrowed.fresh;
        sort_diagnostics(&mut fresh_sorted);
        let mut merged_minus_pkg = narrowed.merged.into_vec();
        for pkg in &package_level {
            let pos = merged_minus_pkg
                .iter()
                .position(|d| d == pkg)
                .expect("each package-level diagnostic appears in merged");
            merged_minus_pkg.remove(pos);
        }
        assert_eq!(
            fresh_sorted, merged_minus_pkg,
            "fresh must equal merged with the package-level diagnostics removed"
        );
    }
}
