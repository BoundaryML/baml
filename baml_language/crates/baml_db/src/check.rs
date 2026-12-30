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
//! let result = db.check();
//! for diag in &result.diagnostics {
//!     println!("{}", diag.message);
//! }
//! ```

use std::collections::{HashMap, HashSet};

use baml_base::{FileId, Name, SourceFile, Span};
use baml_compiler_diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticIdentifierKind, DiagnosticPhase, DiagnosticText, Severity,
    runtime_type, typed_parse_error_diagnostic,
};
use baml_compiler2_ast::LoweringDiagnostic;
use baml_compiler2_hir::{file_semantic_index, scope::ScopeKind};
use baml_compiler2_hir_ty::{
    diagnostics::{ScopedTypeEscapeKind, TirTypeError},
    render::{Spell as _, Viewpoint},
};
use baml_type::{Ty, interned::SpelledTy};
use text_size::TextRange;

use crate::ProjectDatabase;

// ── Project-level collectors ─────────────────────────────────────────────────

/// Result of checking a project, containing diagnostics and metadata for rendering.
#[derive(Debug)]
pub struct CheckResult {
    /// The collected diagnostics.
    pub diagnostics: Vec<Diagnostic>,
    /// Maps `FileId` to source text for diagnostic rendering.
    pub sources: HashMap<FileId, String>,
    /// Maps `FileId` to file path (for URL generation).
    pub file_paths: HashMap<FileId, std::path::PathBuf>,
}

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

/// Collect all diagnostics from the **compiler2** pipeline (parse + HIR2 + TIR2).
///
/// Files checked are [`baml_compiler2_hir::compiler2_all_files`]: every
/// source root's files — workspace sources, source-bearing dependencies, and
/// the compiler2 stdlib under `<builtin>/...` (packages `baml`, `env`, etc.).
///
/// Diagnostics are sorted by (`file_id`, primary span start, message) for
/// stable snapshot output.
pub fn collect_compiler2_diagnostics(db: &ProjectDatabase) -> Vec<Diagnostic> {
    let source_files = baml_compiler2_hir::compiler2_all_files(db);
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    // Parallel by default; tiny projects skip the pool dispatch overhead.
    // Thread count follows rayon's global pool (`RAYON_NUM_THREADS` to cap).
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

/// Run `check_file` for every file across worker threads.
///
/// Output order does not matter — the caller sorts diagnostics by
/// (file, span, message).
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
                // Receiver outlives the scope; a send only fails if it
                // dropped early, which would mean a panic elsewhere.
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
    /// Every file's diagnostics and the package-level ones
    /// ([`collect_compiler2_diagnostics`]).
    pub fn collect(db: &'db ProjectDatabase) -> Self {
        Self {
            db,
            diagnostics: collect_compiler2_diagnostics(db),
        }
    }

    /// The database the diagnostics were collected from.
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

/// The per-checked-file split alongside the merged, honest-ordered set produced
/// by [`collect_compiler2_diagnostics_narrowed`].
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
    // Filter up front (outside any parallel region): `should_check` is a plain
    // `&dyn Fn`, so it never has to be thread-safe.
    let checked: Vec<SourceFile> = source_files
        .iter()
        .copied()
        .filter(|file| should_check(*file))
        .collect();
    let mut fresh: Vec<Diagnostic> = Vec::new();
    // Same parallel-by-default policy as [`collect_compiler2_diagnostics`]. On
    // a cold check `should_check` is all-true and `checked` is the whole
    // project, so a serial loop here would leave every core but one idle; on a
    // warm incremental check the dirty set is small and stays on the serial
    // arm. Cross-file collection order is not part of the contract: `merged`
    // gets the total-order sort below, and `fresh` consumers group by owner
    // file (per-file order is preserved — each file's diagnostics come from
    // one `check_file` call, appended contiguously).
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

/// Package-level diagnostics (misnamed folders, cross-file name conflicts and
/// namespace shadows), emitted outside `check_file` and therefore recomputed on
/// every compile.
pub(crate) fn package_level_diagnostics(
    db: &ProjectDatabase,
    source_files: &[SourceFile],
) -> Vec<Diagnostic> {
    // Insertion-ordered so the diagnostics come out in file order, not
    // hash order.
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
            // Structural catch-all: a stable, total encoding of every remaining
            // field, so distinct diagnostics never compare Equal.
            .then_with(|| format!("{a:?}").cmp(&format!("{b:?}")))
    });
}

impl ProjectDatabase {
    /// Check the entire project and return all diagnostics.
    ///
    /// This is the centralized entry point for diagnostic collection, replacing
    /// the duplicated logic in the LSP server and test infrastructure.
    ///
    /// Returns a `CheckResult` containing diagnostics and metadata for rendering
    /// (sources and paths of every checked file, stdlib included).
    pub fn check(&self) -> CheckResult {
        let mut sources: HashMap<FileId, String> = HashMap::new();
        let mut file_paths: HashMap<FileId, std::path::PathBuf> = HashMap::new();
        for file in baml_compiler2_hir::compiler2_all_files(self) {
            let file_id = file.file_id(self);
            sources.insert(file_id, file.written_text(self).to_string());
            file_paths.insert(file_id, self.file_location(file).to_path_buf());
        }

        let diagnostics = collect_compiler2_diagnostics(self);

        CheckResult {
            diagnostics,
            sources,
            file_paths,
        }
    }

    /// Check a single file and return diagnostics for that file only.
    ///
    /// Note: This still requires the full project context for type checking.
    pub fn check_file(&self, file: SourceFile) -> Vec<Diagnostic> {
        check_file(self, file)
    }
}

// ── Per-file check ───────────────────────────────────────────────────────────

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
    let vp = baml_compiler2_hir_ty::render::Viewpoint::for_file(db, file);

    // ── 1. Parse errors ───────────────────────────────────────────────────────
    //
    // The parse is Salsa-cached per file. Reading its errors here is cheap
    // after the first call for a given file revision.
    let parse_errors = baml_parser::typed_parse_errors(db, file);
    for err in parse_errors.iter() {
        diagnostics.push(typed_parse_error_diagnostic(err, file_id));
    }

    // ── 2. HIR2 diagnostics ───────────────────────────────────────────────────
    //
    // `file_semantic_index` is Salsa-tracked with `no_eq` (re-runs on every
    // file change). HIR2 diagnostics live in the optional `extra` box — we only
    // pay for iteration when there are diagnostics.
    let index = file_semantic_index(db, file);
    if let Some(extra) = &index.extra {
        // 2a. Lowering diagnostics (CST → AST structural errors)
        for ld in &extra.lowering_diagnostics {
            // The macros of a file with a syntax error are not run, and that is
            // the error to fix.
            let is_unexpanded = matches!(ld, LoweringDiagnostic::UnexpandedMacro { .. });
            if parse_errors.is_empty() || !is_unexpanded {
                diagnostics.push(ld.to_diagnostic(file_id));
            }
        }
        // 2b. HIR2 semantic diagnostics (duplicate definitions, etc.)
        for hir_diag in &extra.diagnostics {
            diagnostics.push(hir_diag.to_diagnostic(file_id));
        }
    }

    // A misnamed folder is a package-level diagnostic. Until it is renamed, an
    // unresolved name, and any type error that follows, may only be its
    // consequence.
    if *baml_compiler2_hir::folder_names::has_misnamed_folders_in_reach(db, file.source_root(db)) {
        return diagnostics;
    }

    // ── 3. TIR2 scope diagnostics ─────────────────────────────────────────────
    //
    // `render_scope_diagnostics` calls `infer_scope_types(db, scope_id)` (Salsa-
    // cached per scope) and resolves the arena IDs in each diagnostic to source
    // `TextRange` values via the function body's `AstSourceMap`.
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
    // Body-owner granularity (hir_ty infers whole bodies, lambdas in the
    // owner's arena): an owner is suppressed when ITS scope or any
    // descendant scope is parse-tainted - the same cascades the per-scope
    // walk suppressed.
    //
    {
        use baml_compiler2_hir::body::BodyOwnerId;
        let mut owners: Vec<BodyOwnerId> = Vec::new();
        for owner in baml_compiler2_hir::body::file_body_owners(db, file) {
            owners.push(owner);
            if let BodyOwnerId::Function(function) = owner {
                owners.push(BodyOwnerId::ParameterDefaults(function));
            }
        }
        for &class in baml_compiler2_hir::item_data::file_classes(db, file) {
            owners.push(BodyOwnerId::ClassTags(class));
        }
        for &enm in baml_compiler2_hir::item_data::file_enums(db, file) {
            owners.push(BodyOwnerId::EnumTags(enm));
        }
        for owner in owners {
            // A scopeless owner (a builtin declaration's parameter
            // defaults) has no parse-taint surface; it still infers.
            let owner_tainted = match baml_compiler2_hir::body::body_scope(db, owner) {
                Some(scope) => {
                    let idx = scope.file_scope_id(db).index() as usize;
                    idx < index.scopes.len()
                        && if matches!(owner, BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_))
                        {
                            // Class/enum tags live on the declaration header/fields,
                            // not inside descendant method bodies.
                            tainted.contains(&idx)
                        } else {
                            let descendants = &index.scopes[idx].descendants;
                            tainted.contains(&idx)
                                || (descendants.start.index()..descendants.end.index())
                                    .any(|i| tainted.contains(&(i as usize)))
                        }
                }
                None if matches!(owner, BodyOwnerId::ParameterDefaults(_)) => false,
                None => continue,
            };
            let result = baml_compiler2_hir_ty::infer::infer_body(db, owner);
            if result.diagnostics.is_empty() {
                continue;
            }
            let source_map = baml_compiler2_hir::body::body_source_map(db, owner);
            let type_ref_spans = baml_compiler2_hir::body_type_refs::body_type_ref_spans(db, owner);
            for diagnostic in &result.diagnostics {
                let rendered = diagnostic.render_with_body_type_refs(
                    db,
                    file,
                    source_map.as_ref(),
                    type_ref_spans.as_ref(),
                );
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
        // SIGNATURE-side diagnostics: unresolved references (E0002) and
        // non-interface bounds (E0145), re-lowered with the sink - plus the
        // BEP-105: `inline function` validation (E0200 invalid target, E0201
        // recursion cycles, E0202 call-site-sensitive bare value captures).
        for (error, range) in
            baml_compiler2_hir_ty::inline_analysis::file_inline_diagnostics(db, file)
        {
            let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                message: error.render(&vp),
                error,
                range,
                severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                related: Vec::new(),
            };
            diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
        }

        // declaration-structural parameter-default rules (required-after-
        // default ordering, `self` defaults, forward references).
        for &func_loc in baml_compiler2_hir::item_data::file_functions(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::defaults::parameter_default_diagnostics(db, func_loc)
                    .into_iter()
                    .chain(
                        baml_compiler2_hir_ty::lower::signature_lowering_diagnostics(db, func_loc),
                    )
            {
                let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                    message: error.render(&vp),
                    error,
                    range,
                    severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                    related: Vec::new(),
                };
                diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
            }
            for diagnostic in
                baml_compiler2_hir_ty::infer::trace_hooks::declaration_diagnostics(db, func_loc)
            {
                diagnostics.push(tir_rendered_to_diagnostic_for_file(
                    db,
                    file,
                    diagnostic.render(db, file, None),
                ));
            }
        }
        // Global initializer diagnostics: uncaught throws (E0183) and
        // initialization cycles (E0181).
        //
        // Parse-tainted declarations are skipped for the same reason inference
        // findings are above: recovery rebuilds a broken initializer into some
        // other expression, and reporting what THAT reaches is noise on top of
        // the syntax error the user actually needs to see.
        for &let_loc in baml_compiler2_hir::item_data::file_lets(db, file) {
            let tainted_decl = baml_compiler2_hir::body::body_scope(
                db,
                baml_compiler2_hir::body::BodyOwnerId::Let(let_loc),
            )
            .is_some_and(|scope| {
                let idx = scope.file_scope_id(db).index() as usize;
                idx < index.scopes.len() && {
                    let descendants = &index.scopes[idx].descendants;
                    tainted.contains(&idx)
                        || (descendants.start.index()..descendants.end.index())
                            .any(|i| tainted.contains(&(i as usize)))
                }
            });
            // The written `: T` is a declaration-level type, checked like a
            // type alias body: unresolved names, argument counts, bounds.
            let annotation = baml_compiler2_hir_ty::lower::let_lowering_diagnostics(db, let_loc);
            if tainted_decl {
                for (range, error) in annotation {
                    let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                        message: error.render(&vp),
                        error,
                        range,
                        severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                        related: Vec::new(),
                    };
                    diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
                }
                continue;
            }
            // A throw nothing catches (E0183) and initialization cycles (E0181).
            let throws = baml_compiler2_hir_ty::globals::let_init_throw_diagnostics(db, let_loc)
                .into_iter()
                .map(|(range, error)| {
                    (
                        range,
                        error,
                        baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Warning,
                    )
                });
            for (range, error, severity) in annotation
                .into_iter()
                .chain(baml_compiler2_hir_ty::globals::let_init_cycle_diagnostics(
                    db, let_loc,
                ))
                .map(|(range, error)| {
                    (
                        range,
                        error,
                        baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                    )
                })
                .chain(throws)
            {
                let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                    message: error.render(&vp),
                    error,
                    range,
                    severity,
                    related: Vec::new(),
                };
                diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
            }
        }
        // CLASS generic-bound diagnostics.
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::lower::class_lowering_diagnostics(db, class_loc)
            {
                let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                    message: error.render(&vp),
                    error,
                    range,
                    severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                    related: Vec::new(),
                };
                diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
            }
        }
        // `@json` ATTRIBUTE errors: a declaration's own, and each union its
        // types spell that can't pick a member by tag.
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
                baml_compiler2_hir_ty::tags::stdlib_variant_tags(db, tags)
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
            let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                message: error.render(&vp),
                error,
                range,
                severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                related: Vec::new(),
            };
            diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
        }
        diagnostics.extend(crate::macro_signature::errors(db, file));
        // INTERFACE requires-clause diagnostics.
        for &iface_loc in baml_compiler2_hir::item_data::file_interfaces(db, file) {
            for (range, error) in
                baml_compiler2_hir_ty::lower::interface_lowering_diagnostics(db, iface_loc)
            {
                let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                    message: error.render(&vp),
                    error,
                    range,
                    severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                    related: Vec::new(),
                };
                diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
            }
        }
    }

    // ── 4. Declaration structural diagnostics ────────────────────────────────
    //
    // Type-alias bodies re-lowered with the sink (class field annotations
    // ride the layer-3 class walk).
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
            let rendered = baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic {
                message: error.render(&vp),
                error,
                range,
                severity: baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error,
                related: Vec::new(),
            };
            diagnostics.push(tir_rendered_to_diagnostic_for_file(db, file, rendered));
        }
    }

    let pkg_info = baml_compiler2_hir::file_package::file_package(db, file);
    let pkg_id = pkg_info.root;
    // This validation needs only the package's symbols. A full resolution
    // context also derives and clones every dependency interface, needlessly
    // serializing otherwise independent file checks on those shared queries.
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    // Reuse the memoized CST → AST lowering instead of re-lowering here.
    let ast_items = &baml_compiler2_hir::file_ast(db, file).items;
    diagnostics.extend(validate_associated_type_bindings_in_items(
        db,
        file_id,
        ast_items,
        pkg_items,
        &pkg_info.namespace_path,
    ));

    // Backtick templates are parsed and type-checked by the compiler.

    // ── 7. Interface impl + coherence diagnostics (BEP-044) ──────────────────
    //
    // tir2 owns all of these; check.rs is only the surfacing host. See
    // `check_interfaces` for the three families it surfaces (structural impl
    // diagnostics, coherence overlap, and impl signature/type conformance).
    diagnostics.extend(check_interfaces(db, file, file_id));

    // Deduplicate: multiple steps can produce the same diagnostic (e.g. scope
    // inference + signature validation for the same unresolved return type).
    diagnostics.dedup_by(|a, b| {
        a.code() == b.code() && a.message == b.message && a.primary_span() == b.primary_span()
    });

    diagnostics
}

/// Indices (into the file's scope arena) of scopes whose TIR type-inference
/// diagnostics should be suppressed because the scope body failed to parse.
///
/// Parser error recovery turns broken syntax into a malformed AST that then
/// produces cascading, misleading type errors. We taint the innermost
/// *executable* scope containing each parse error, plus all of its descendant
/// scopes, so a single syntax error doesn't drag a pile of spurious type errors
/// along with it. Parse errors at structural positions (class/enum names,
/// top-level declarations, type-alias bodies) resolve to a structural scope and
/// are ignored here, leaving genuine type errors elsewhere in the file intact.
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
                | ScopeKind::Let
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

/// Surface tir2's interface `implements` diagnostics for a single file.
///
/// check.rs owns none of the validation here — tir2 computes it and this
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
    use baml_compiler2_hir_ty::interfaces::ImplDataError;

    let mut diagnostics = Vec::new();
    let vp = baml_compiler2_hir_ty::render::Viewpoint::for_file(db, file);

    // ── 1. Coherence (E0132) ─────────────────────────────────────────────────
    //
    // Overlap is a per-package property over the whole dependency closure, not a
    // per-file one. Compute it once for the package and surface the violations
    // whose offending impl lives in this file (its conflicting partner may be in
    // another file or a dependency).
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
        // A definite overlap and an undecidable one are both rejected (overlap
        // can't be ruled out, and the resolver assumes ≤1 impl), but the message
        // distinguishes them so the user knows whether it's a proven conflict or a
        // type too complex to analyze.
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
            // Precompiled stdlib rows are rehydrated like source-backed
            // facts and take the ordinary coherence road above.
            if baml_compiler2_hir::package::is_precompiled_stdlib(db, mounted_package) {
                continue;
            }
            let Some(interface) =
                baml_compiler2_hir_ty::package_interface::mounted_interface(db, mounted_package)
            else {
                continue;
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
simplify the types involved so coherence can be decided (conflicts with the mounted \
dependency's `{partner}`)"
                    )
                } else {
                    format!(
                        "overlapping interface implementations for the same receiver/interface \
(conflicts with the mounted dependency's `{partner}`)"
                    )
                };
                let range = baml_compiler2_hir::item_data::impl_block_source_map(db, impl_loc).span;
                diagnostics.push(
                    Diagnostic::error(DiagnosticId::OverlappingImplements, message)
                        .with_primary_span(Span::new(file_id, range))
                        .with_phase(DiagnosticPhase::Type),
                );
            }
        }
    }

    // ── 2 + 3. Per-impl structural + signature/conformance diagnostics ────────
    //
    // `impl_data(loc).diagnostics` (name/membership) and
    // `validate_impl_signatures(loc)` (type conformance) each yield
    // `(TirTypeError, ImplDiagnosticLocation)` pairs anchored via the same source
    // map; a `Method` / field-link / binding location may mark several sites.
    for &impl_loc in baml_compiler2_hir::item_data::file_impls(db, file) {
        let sm = baml_compiler2_hir_ty::interfaces::impl_data_source_map(db, impl_loc);
        // The loc-based declaration validator cannot open a source-less
        // interface declaration. Replay its name-level conformance from the
        // exported row so mounted and source dependency modes retain the same
        // required/default/override surface.
        if let Some(source) = baml_compiler2_hir_ty::impls::impl_facts(db, impl_loc).resolved()
            && let Some(baml_compiler2_hir_ty::package_interface::ExportedType::Interface {
                fields,
                required_methods,
                default_methods,
                in_class_only,
                ..
            }) = baml_compiler2_hir_ty::package_interface::mounted_type_row(
                db,
                &source.interface.name,
            )
        {
            let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            let override_names: Vec<Name> = block
                .methods
                .iter()
                .map(|method| {
                    baml_compiler2_hir::item_data::function_data(db, *method)
                        .name
                        .clone()
                })
                .collect();
            let default_names: Vec<&Name> =
                default_methods.iter().map(|method| &method.name).collect();
            let mut mounted_structural = Vec::new();
            for required in required_methods {
                if !override_names.contains(&required.name)
                    && !default_names.iter().any(|name| **name == required.name)
                {
                    mounted_structural.push((
                        TirTypeError::MissingInterfaceMethod {
                            interface: source.interface.name.clone(),
                            method: required.name.clone(),
                        },
                        baml_compiler2_hir_ty::interfaces::ImplDiagnosticLocation::InterfaceTarget,
                    ));
                }
            }
            for (index, name) in override_names.iter().enumerate() {
                if override_names[..index].contains(name) {
                    continue;
                }
                let known = required_methods.iter().any(|method| method.name == *name)
                    || default_names.iter().any(|default| **default == *name);
                if !known {
                    mounted_structural.push((
                        TirTypeError::UnknownInterfaceMember {
                            interface: source.interface.name.clone(),
                            member: name.clone(),
                        },
                        baml_compiler2_hir_ty::interfaces::ImplDiagnosticLocation::Method(
                            name.clone(),
                        ),
                    ));
                }
            }
            let out_of_body = block.origin == baml_compiler2_ast::ImplOrigin::OutOfBody;
            if out_of_body && (*in_class_only || !fields.is_empty()) {
                mounted_structural.push((
                    TirTypeError::OutOfBodyImplementsInClassOnlyInterface {
                        interface: source.interface.name.clone(),
                        in_class_only: *in_class_only,
                    },
                    baml_compiler2_hir_ty::interfaces::ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
            if !out_of_body
                && baml_compiler2_hir_ty::layout::cleanup_interface_head(db).as_ref()
                    == Some(&source.interface.name)
                && let Some(class) =
                    baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
            {
                let class_data = baml_compiler2_hir::item_data::class_data(db, class);
                if class_data.rust_type.is_some() {
                    mounted_structural.push((
                        TirTypeError::RustClassImplementsCleanup {
                            class_name: class_data.name.clone(),
                        },
                        baml_compiler2_hir_ty::interfaces::ImplDiagnosticLocation::InterfaceTarget,
                    ));
                }
            }
            for (error, loc) in &mounted_structural {
                for span in impl_diagnostic_spans(loc, sm) {
                    diagnostics.push(
                        Diagnostic::error(
                            tir_type_error_to_diagnostic_id(error),
                            error.render(&vp),
                        )
                        .with_primary_span(span)
                        .with_phase(DiagnosticPhase::Type),
                    );
                }
            }
        }
        // `impl_data` owns an impl's structural diagnostics whether or not it
        // fully resolves: an unresolved interface target still carries the
        // diagnostics it lowered (the bad target, the for-target, the bounds). A
        // cyclic header carries none — `validate_impl_signatures` re-detects and
        // surfaces `CyclicImplHeader` for it.
        let structural = match baml_compiler2_hir_ty::interfaces::impl_data(db, impl_loc).as_ref() {
            Ok(data) => Some(&data.diagnostics),
            Err(ImplDataError::InterfaceUnresolved { diagnostics }) => Some(diagnostics),
            Err(ImplDataError::CyclicHeader | ImplDataError::Malformed) => None,
        };
        let signatures = baml_compiler2_hir_ty::interfaces::validate_impl_signatures(db, impl_loc);
        for (error, loc) in structural.into_iter().flatten().chain(signatures) {
            for span in impl_diagnostic_spans(loc, sm) {
                diagnostics.push(
                    Diagnostic::error(tir_type_error_to_diagnostic_id(error), error.render(&vp))
                        .with_primary_span(span)
                        .with_phase(DiagnosticPhase::Type),
                );
            }
        }
    }

    // ── 4. BEP-104 Rule 3: bare inherent methods colliding with directly
    //        visible `default implements` interfaces ─────────────────────────
    let default_roots = baml_compiler2_hir_ty::impls::direct_default_impl_roots(db, pkg_id);
    if !default_roots.is_empty() {
        for &class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
            let class_data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            for &method_loc in &class_data.methods {
                let func_data = baml_compiler2_hir::item_data::function_data(db, method_loc);
                let method_name = &func_data.name;
                for iface in &default_roots {
                    if baml_compiler2_hir_ty::interfaces::interface_declared_kind(
                        db,
                        &iface.name,
                        method_name,
                        baml_compiler2_hir_ty::interfaces::MemberNamespace::Value,
                    ) != Some(
                        baml_compiler2_hir_ty::interfaces::InterfaceMemberKind::Value(
                            baml_compiler2_hir_ty::interfaces::ValueMemberKind::Method,
                        ),
                    ) {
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

/// Resolve an [`ImplDiagnosticLocation`] to the source span(s) it marks, via an
/// impl block's [`ImplDataSourceMap`]. The name-keyed locations (`Method`,
/// field links, associated bindings) can mark several same-named sites; an empty
/// or missing entry falls back to the whole-block span.
fn impl_diagnostic_spans(
    loc: &baml_compiler2_hir_ty::interfaces::ImplDiagnosticLocation,
    sm: &baml_compiler2_hir_ty::interfaces::ImplDataSourceMap,
) -> Vec<Span> {
    use baml_compiler2_hir_ty::interfaces::ImplDiagnosticLocation;

    let named = |spans: Option<&Vec<Span>>| -> Vec<Span> {
        spans
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| vec![sm.impl_span])
    };
    match loc {
        ImplDiagnosticLocation::InterfaceTarget => vec![sm.interface_target_span],
        ImplDiagnosticLocation::ForTarget => vec![sm.for_target_span.unwrap_or(sm.impl_span)],
        ImplDiagnosticLocation::Bound => vec![sm.impl_span],
        ImplDiagnosticLocation::Method(name) => named(sm.method_spans.get(name)),
        ImplDiagnosticLocation::InterfaceFieldLink(name) => {
            named(sm.interface_field_link_spans.get(name))
        }
        ImplDiagnosticLocation::ClassFieldLink(name) => named(sm.class_field_link_spans.get(name)),
        ImplDiagnosticLocation::AssociatedBinding(name) => {
            named(sm.associated_binding_spans.get(name))
        }
    }
}

/// Resolve a `TypeExprKind::Path` to an interface, by name, walking the package.
///
/// Returns `None` if the path doesn't name an interface (including: name
/// doesn't exist, or resolves to a class/enum/etc.).
/// The interface an `extends` bound names, or `None` when it does not resolve to
/// one (diagnosed elsewhere). Only the `loc` is needed: rendering a declarer's
/// name goes through the compiler's `interface_loc_qtn`, so this does not carry
/// a second copy of the identity.
fn resolve_interface_path<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
) -> Option<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    baml_compiler2_hir_ty::interfaces::resolve_path_to_interface_identity(
        db,
        target,
        pkg_items,
        namespace_path,
    )
    .map(|resolved| resolved.loc)
}

fn validate_associated_type_bindings_in_items(
    db: &dyn baml_compiler2_hir::Db,
    file_id: FileId,
    items: &[baml_compiler2_ast::Item],
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    namespace_path: &[Name],
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for item in items {
        match item {
            baml_compiler2_ast::Item::Function(function) => {
                let empty_bounds = GenericBoundExprMap::new();
                validate_associated_type_bindings_in_function(
                    db,
                    file_id,
                    function,
                    &empty_bounds,
                    pkg_items,
                    namespace_path,
                    &mut diagnostics,
                );
            }
            baml_compiler2_ast::Item::Class(class) => {
                let outer_bounds = generic_bound_expr_map(&class.generic_params);
                for method in &class.methods {
                    validate_associated_type_bindings_in_function(
                        db,
                        file_id,
                        method,
                        &outer_bounds,
                        pkg_items,
                        namespace_path,
                        &mut diagnostics,
                    );
                }
            }
            baml_compiler2_ast::Item::Interface(iface) => {
                validate_associated_type_declaration_names(file_id, iface, &mut diagnostics);
                let iface_bounds = generic_bound_expr_map(&iface.generic_params);
                for method in &iface.required_methods {
                    validate_associated_type_bindings_in_method_sig(
                        db,
                        file_id,
                        method,
                        &iface_bounds,
                        pkg_items,
                        namespace_path,
                        &mut diagnostics,
                    );
                }
                for method in &iface.default_methods {
                    validate_associated_type_bindings_in_function(
                        db,
                        file_id,
                        method,
                        &iface_bounds,
                        pkg_items,
                        namespace_path,
                        &mut diagnostics,
                    );
                }
            }
            baml_compiler2_ast::Item::ImplementsFor(imp) => {
                let impl_bounds = generic_bound_expr_map(&imp.generic_params);
                for method in &imp.methods {
                    validate_associated_type_bindings_in_function(
                        db,
                        file_id,
                        method,
                        &impl_bounds,
                        pkg_items,
                        namespace_path,
                        &mut diagnostics,
                    );
                }
            }
            _ => {}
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

/// Each in-scope type variable's declared bound *conjunction* — `T extends A & B`
/// maps `T` to `[A, B]`, so a `T.member` projection is resolved against all of
/// them (and reports ambiguity when more than one supplies `member`).
type GenericBoundExprMap = std::collections::HashMap<Name, Vec<baml_compiler2_ast::TypeExpr>>;

fn generic_bound_expr_map(params: &[baml_compiler2_ast::GenericParam]) -> GenericBoundExprMap {
    params
        .iter()
        .filter(|param| !param.bounds.is_empty())
        .map(|param| (param.name.clone(), param.bounds.clone()))
        .collect()
}

fn extend_generic_bound_expr_map(
    outer: &GenericBoundExprMap,
    params: &[baml_compiler2_ast::GenericParam],
) -> GenericBoundExprMap {
    let mut merged = outer.clone();
    merged.extend(generic_bound_expr_map(params));
    merged
}

fn validate_associated_type_bindings_in_function(
    db: &dyn baml_compiler2_hir::Db,
    file_id: FileId,
    function: &baml_compiler2_ast::FunctionDef,
    outer_generic_bounds: &GenericBoundExprMap,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    namespace_path: &[Name],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let generic_bounds =
        extend_generic_bound_expr_map(outer_generic_bounds, &function.generic_params);
    for param in &function.params {
        if let Some(te) = &param.type_expr {
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                te,
                te.span,
                pkg_items,
                namespace_path,
                &generic_bounds,
                diagnostics,
            );
        }
    }
    if let Some(ret) = &function.return_type {
        validate_ambiguous_typevar_associated_projection_in_type_expr(
            db,
            file_id,
            ret,
            ret.span,
            pkg_items,
            namespace_path,
            &generic_bounds,
            diagnostics,
        );
    }
    if let Some(throws) = &function.throws {
        validate_ambiguous_typevar_associated_projection_in_type_expr(
            db,
            file_id,
            throws,
            throws.span,
            pkg_items,
            namespace_path,
            &generic_bounds,
            diagnostics,
        );
    }
}

fn validate_associated_type_bindings_in_method_sig(
    db: &dyn baml_compiler2_hir::Db,
    file_id: FileId,
    method: &baml_compiler2_ast::MethodSigDef,
    outer_generic_bounds: &GenericBoundExprMap,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    namespace_path: &[Name],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let generic_bounds =
        extend_generic_bound_expr_map(outer_generic_bounds, &method.generic_params);
    for param in &method.params {
        if let Some(te) = &param.type_expr {
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                te,
                te.span,
                pkg_items,
                namespace_path,
                &generic_bounds,
                diagnostics,
            );
        }
    }
    if let Some(ret) = &method.return_type {
        validate_ambiguous_typevar_associated_projection_in_type_expr(
            db,
            file_id,
            ret,
            ret.span,
            pkg_items,
            namespace_path,
            &generic_bounds,
            diagnostics,
        );
    }
    if let Some(throws) = &method.throws {
        validate_ambiguous_typevar_associated_projection_in_type_expr(
            db,
            file_id,
            throws,
            throws.span,
            pkg_items,
            namespace_path,
            &generic_bounds,
            diagnostics,
        );
    }
}

#[expect(clippy::too_many_arguments)]
fn validate_ambiguous_typevar_associated_projection_in_type_expr(
    db: &dyn baml_compiler2_hir::Db,
    file_id: FileId,
    expr: &baml_compiler2_ast::TypeExpr,
    span: TextRange,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    namespace_path: &[Name],
    generic_bounds: &GenericBoundExprMap,
    diagnostics: &mut Vec<Diagnostic>,
) {
    use baml_compiler2_ast::TypeExprKind;

    match &expr.kind {
        TypeExprKind::Path {
            path,
            generic_args,
            associated_type_bindings,
            ..
        } => {
            if path.len() == 2 && generic_args.is_empty() && associated_type_bindings.is_empty() {
                let base = &path[0];
                let member = &path[1];
                if let Some(bounds) = generic_bounds.get(base) {
                    // The legacy structural renderer below is loc-based. A
                    // mounted bound has no InterfaceLoc; hir_ty's ordinary
                    // projection lowering owns its loc-free requires walk and
                    // diagnostics, so do not manufacture an "unknown" here.
                    let has_mounted_bound = bounds.iter().any(|bound| {
                        let TypeExprKind::Path { path, .. } = &bound.kind else {
                            return false;
                        };
                        match baml_compiler2_hir::package::path_head(
                            db,
                            pkg_items.root,
                            namespace_path,
                            path,
                        ) {
                            baml_compiler2_hir::package::PathHead::Package(root)
                            | baml_compiler2_hir::package::PathHead::Lang(root) => {
                                baml_compiler2_hir_ty::package_interface::mounted_interface(
                                    db, root,
                                )
                                .is_some()
                            }
                            baml_compiler2_hir::package::PathHead::Plain => false,
                        }
                    });
                    if has_mounted_bound {
                        return;
                    }
                    // `T extends A & B` — the member may come from any conjunct,
                    // so the declarers are collected across the whole conjunction:
                    // none means unknown, two or more is ambiguous. The compiler
                    // owns that walk (and its cross-conjunct deduplication, without
                    // which two bounds reaching the same declarer through `requires`
                    // would look like an ambiguity); this only renders the result.
                    let roots = bounds.iter().filter_map(|bound| {
                        resolve_interface_path(db, bound, pkg_items, namespace_path)
                    });
                    let sources: Vec<String> =
                        baml_compiler2_hir_ty::interfaces::interfaces_declaring_associated_type(
                            db, roots, member,
                        )
                        .into_iter()
                        .filter_map(|loc| {
                            baml_compiler2_hir_ty::interfaces::interface_loc_qtn(db, loc).map(
                                |qtn| {
                                    baml_compiler2_hir_ty::render::Viewpoint::for_namespace(
                                        db,
                                        pkg_items.root,
                                        std::borrow::Cow::Borrowed(namespace_path),
                                    )
                                    .path(&qtn)
                                },
                            )
                        })
                        .collect();
                    if sources.is_empty() {
                        let rendered = bounds
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(" & ");
                        diagnostics.push(
                            Diagnostic::error(
                                DiagnosticId::UnknownType,
                                format!(
                                    "unknown associated type `{member}` for bound `{rendered}`"
                                ),
                            )
                            .with_primary_span(Span {
                                file_id,
                                range: span,
                            })
                            .with_phase(DiagnosticPhase::Type),
                        );
                    } else if sources.len() >= 2 {
                        let alternatives = sources
                            .iter()
                            .map(|interface| format!("({base} as {interface}).{member}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        diagnostics.push(
                            Diagnostic::error(
                                DiagnosticId::TypeMismatch,
                                format!(
                                    "ambiguous associated type projection `{base}.{member}`; disambiguate with one of: {alternatives}"
                                ),
                            )
                            .with_primary_span(Span {
                                file_id,
                                range: span,
                            })
                            .with_phase(DiagnosticPhase::Type),
                        );
                    }
                }
            }
            for arg in generic_args {
                validate_ambiguous_typevar_associated_projection_in_type_expr(
                    db,
                    file_id,
                    arg,
                    span,
                    pkg_items,
                    namespace_path,
                    generic_bounds,
                    diagnostics,
                );
            }
            for binding in associated_type_bindings {
                validate_ambiguous_typevar_associated_projection_in_type_expr(
                    db,
                    file_id,
                    &binding.ty,
                    span,
                    pkg_items,
                    namespace_path,
                    generic_bounds,
                    diagnostics,
                );
            }
        }
        TypeExprKind::AssociatedTypeProjection {
            base, interface, ..
        } => {
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                base,
                span,
                pkg_items,
                namespace_path,
                generic_bounds,
                diagnostics,
            );
            if let Some(interface) = interface {
                validate_ambiguous_typevar_associated_projection_in_type_expr(
                    db,
                    file_id,
                    interface,
                    span,
                    pkg_items,
                    namespace_path,
                    generic_bounds,
                    diagnostics,
                );
            }
        }
        TypeExprKind::Optional { inner, .. } | TypeExprKind::List { inner, .. } => {
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                inner,
                span,
                pkg_items,
                namespace_path,
                generic_bounds,
                diagnostics,
            );
        }
        TypeExprKind::Map { key, value, .. } => {
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                key,
                span,
                pkg_items,
                namespace_path,
                generic_bounds,
                diagnostics,
            );
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                value,
                span,
                pkg_items,
                namespace_path,
                generic_bounds,
                diagnostics,
            );
        }
        TypeExprKind::Union { variants, .. } => {
            for variant in variants {
                validate_ambiguous_typevar_associated_projection_in_type_expr(
                    db,
                    file_id,
                    variant,
                    span,
                    pkg_items,
                    namespace_path,
                    generic_bounds,
                    diagnostics,
                );
            }
        }
        TypeExprKind::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                validate_ambiguous_typevar_associated_projection_in_type_expr(
                    db,
                    file_id,
                    &param.ty,
                    span,
                    pkg_items,
                    namespace_path,
                    generic_bounds,
                    diagnostics,
                );
            }
            validate_ambiguous_typevar_associated_projection_in_type_expr(
                db,
                file_id,
                ret,
                span,
                pkg_items,
                namespace_path,
                generic_bounds,
                diagnostics,
            );
            if let Some(throws) = throws {
                validate_ambiguous_typevar_associated_projection_in_type_expr(
                    db,
                    file_id,
                    throws,
                    span,
                    pkg_items,
                    namespace_path,
                    generic_bounds,
                    diagnostics,
                );
            }
        }
        _ => {}
    }
}

/// Convert a `RenderedTirDiagnostic` to the shared `Diagnostic` type.
///
/// `RenderedTirDiagnostic` has already resolved arena IDs to `TextRange`.
/// We add the `file_id` to form a full `Span` for the primary annotation.
///
#[cfg(test)]
fn tir_rendered_to_diagnostic(
    vp: &baml_compiler2_hir_ty::render::Viewpoint<'_>,
    rendered: baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic,
    file_id: FileId,
) -> Diagnostic {
    let message = DiagnosticText::from(rendered.message.clone());
    tir_rendered_to_diagnostic_with_message(vp, rendered, file_id, message)
}

fn tir_rendered_to_diagnostic_with_message(
    vp: &baml_compiler2_hir_ty::render::Viewpoint<'_>,
    rendered: baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic,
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
    let warning = matches!(
        rendered.severity,
        baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Warning
    );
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
        // The reachability family labels the code it talks about in the
        // same frame: the unreachable branch, body or arm of a constant
        // condition, and the never-ending loop that leaves the code after
        // it dead.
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
    rendered: baml_compiler2_hir_ty::diagnostics::RenderedTirDiagnostic,
) -> Diagnostic {
    let message = rich_source_aware_tir_type_error_message(db, file, &rendered.error);
    let vp = baml_compiler2_hir_ty::render::Viewpoint::for_file(db, file);
    tir_rendered_to_diagnostic_with_message(&vp, rendered, file.file_id(db), message)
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
    if let TirTypeError::ComputedGenericArgumentRequiresLetType { name } = error {
        return runtime_type::computed_generic_argument_requires_let_type(name.as_str())
            .with_primary_span(span)
            .with_phase(DiagnosticPhase::Type);
    }
    if let TirTypeError::BoundedLetTypeRequiresElse { name } = error {
        return runtime_type::bounded_let_type_requires_else(name.as_str())
            .with_primary_span(span)
            .with_phase(DiagnosticPhase::Type);
    }
    if let TirTypeError::LetTypePendingOperand = error {
        return runtime_type::let_type_pending_operand()
            .with_primary_span(span)
            .with_phase(DiagnosticPhase::Type);
    }
    if let TirTypeError::CannotConstructReflectionKind { class_name } = error {
        return runtime_type::cannot_construct_reflection_kind(&vp.path(class_name))
            .with_primary_span(span)
            .with_phase(DiagnosticPhase::Type);
    }
    if let TirTypeError::ScopedTypeEscapesBlock { name, value, kind } = error {
        let value = value.render_with(vp);
        let label = match kind {
            ScopedTypeEscapeKind::Value => format!(
                "this has type `{value}`; a value leaves the block only through a type that does not mention `{name}`, such as `unknown`"
            ),
            // The remedy names the clause to write, not the rule that
            // derives it: the author is being asked to type something.
            ScopedTypeEscapeKind::Thrown { relaxation } => match relaxation {
                Some(relaxation) => format!(
                    "this throws `{value}`, which would be published past the block; catch it inside the block, or declare `throws {}`",
                    relaxation.render_with(vp)
                ),
                None => format!(
                    "this throws `{value}`, which would be published past the block; catch it inside the block, or declare a `throws` clause that does not mention `{name}`"
                ),
            },
            ScopedTypeEscapeKind::Inferred => format!(
                "the type inferred here would be `{value}`; give the binding it flows into a type that does not mention `{name}`, such as `unknown`"
            ),
        };
        return runtime_type::scoped_type_escapes_block(name.as_str())
            .with_primary(span, label)
            .with_phase(DiagnosticPhase::Type);
    }
    if let TirTypeError::CannotConstructBuiltinCompanion {
        class_name,
        companion,
    } = error
    {
        return runtime_type::cannot_construct_builtin_companion(
            &vp.path(class_name),
            companion.builtin,
            companion.origin,
            companion.carries_methods,
        )
        .with_primary_span(span)
        .with_phase(DiagnosticPhase::Type);
    }
    if matches!(
        error,
        TirTypeError::TypeMismatch { .. }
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

fn rich_source_aware_tir_type_error_message(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    error: &TirTypeError,
) -> DiagnosticText {
    let vp = Viewpoint::for_file(db, file);
    let ty = |ty: &Ty| display_ty_for_file(db, file, ty);
    let spelled = |ty: &SpelledTy| ty.spell(&vp);
    match error {
        TirTypeError::TypeMismatch { expected, got } => DiagnosticText::new()
            .text("expected ")
            .type_expr(spelled(expected))
            .text(", found ")
            .type_expr(spelled(got)),
        TirTypeError::UnresolvedName { name, suggestions } => {
            let text = DiagnosticText::new()
                .text("unresolved name: ")
                .identifier(name, DiagnosticIdentifierKind::Variable);
            match &**suggestions {
                [] => text,
                [only] => text.text(". Did you mean ").code(only).text("?"),
                [first, rest @ ..] => rest
                    .iter()
                    .fold(
                        text.text(". Did you mean one of these: ").code(first),
                        |text, suggestion| text.text(", ").code(suggestion),
                    )
                    .text("?"),
            }
        }
        TirTypeError::UnresolvedMember {
            base_type, member, ..
        } => {
            let message = DiagnosticText::new()
                .text("type ")
                .type_expr(ty(base_type))
                .text(" has no member ")
                .identifier(member, DiagnosticIdentifierKind::Field);
            if matches!(base_type, Ty::Tuple(_)) {
                message.text("; tuple slots are numbered, such as `.0`")
            } else {
                message
            }
        }
        TirTypeError::NotCallable { ty: callee_ty } => DiagnosticText::new()
            .type_expr(ty(callee_ty))
            .text(" is not a function and cannot be called"),
        TirTypeError::NotIterable { ty: iter_ty } => DiagnosticText::new()
            .text("cannot iterate over type ")
            .type_expr(ty(iter_ty)),
        TirTypeError::NotIndexable { ty: index_ty } => {
            let message = DiagnosticText::new()
                .text("cannot index into type ")
                .type_expr(ty(index_ty));
            if matches!(index_ty, Ty::Tuple(_)) {
                message.text("; tuples use fixed dot slots such as `.0`; use `reflect.Tuple.get_element` for a runtime-selected slot")
            } else {
                message
            }
        }
        TirTypeError::ImplicitUnit {
            form,
            expected,
            admits_unit,
        } => {
            let (before, after) = form.around_expected(*admits_unit);
            DiagnosticText::new()
                .text(before)
                .type_expr(ty(expected))
                .text(after)
        }
        TirTypeError::ListPatternNeverMatches { scrutinee } => DiagnosticText::new()
            .text("a list pattern never matches a value of type ")
            .type_expr(ty(scrutinee)),
        TirTypeError::UnitExpected {
            context,
            expected,
            found,
        } => {
            let (before, after) = context.around_found(&spelled(expected));
            DiagnosticText::new()
                .text(before)
                .type_expr(spelled(found))
                .text(after)
        }
        _ => DiagnosticText::from(source_aware_tir_type_error_message(db, file, error)),
    }
}

fn source_aware_tir_type_error_message(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    error: &TirTypeError,
) -> String {
    let ty = |ty: &Ty| display_ty_for_file(db, file, ty);
    match error {
        TirTypeError::TypeMismatch { expected, got } => {
            let vp = Viewpoint::for_file(db, file);
            format!(
                "type mismatch: expected {}, got {}",
                expected.spell(&vp),
                got.spell(&vp)
            )
        }
        TirTypeError::UnresolvedMember {
            base_type: Ty::Unknown,
            member,
        } => {
            format!("cannot access field `{member}` on `unknown`")
        }
        TirTypeError::UnresolvedMember { base_type, member } => {
            format!("type `{}` has no member `{member}`", ty(base_type))
        }
        TirTypeError::NotCallable { ty: callee_ty } => {
            format!(
                "`{}` is not a function — it cannot be called",
                ty(callee_ty)
            )
        }
        TirTypeError::NotIterable { ty: iter_ty } => {
            format!("cannot iterate over type `{}`", ty(iter_ty))
        }
        TirTypeError::NotIndexable { ty: index_ty } => {
            format!("type `{}` is not indexable", ty(index_ty))
        }
        TirTypeError::InvalidBinaryOp { op, lhs, rhs } => {
            format!(
                "operator `{op}` cannot be applied to `{}` and `{}`",
                ty(lhs),
                ty(rhs)
            )
        }
        TirTypeError::InvalidUnaryOp { op, operand } => {
            format!("operator `{op}` cannot be applied to `{}`", ty(operand))
        }
        TirTypeError::OrderingDifferentTypes { op, lhs, rhs } => {
            format!(
                "cannot order `{}` and `{}` with `{op}`: ordering requires both operands \
                 to have the same type",
                ty(lhs),
                ty(rhs)
            )
        }
        TirTypeError::OrderingRequiresCompare { op, ty: operand_ty } => {
            format!(
                "`{}` does not implement `Compare`, so it cannot be ordered with `{op}`",
                ty(operand_ty)
            )
        }
        TirTypeError::ComparisonAlwaysDisjoint { op, lhs, rhs } => {
            let always = if matches!(op, baml_compiler2_ast::BinaryOp::Ne) {
                "true"
            } else {
                "false"
            };
            format!(
                "`{}` and `{}` share no value, so this comparison is always {always}",
                ty(lhs),
                ty(rhs)
            )
        }
        TirTypeError::NonExhaustiveMatch {
            scrutinee_type,
            missing_cases,
        } => {
            if missing_cases.is_empty() {
                format!("non-exhaustive match on type {}", ty(scrutinee_type))
            } else {
                format!(
                    "non-exhaustive match on type {}; missing: {}",
                    ty(scrutinee_type),
                    missing_cases.join(", ")
                )
            }
        }
        TirTypeError::NonExhaustiveCatchAll {
            keyword,
            caught_type,
            missing_cases,
        } => {
            if missing_cases.is_empty() {
                format!("non-exhaustive {keyword} on type {}", ty(caught_type))
            } else {
                format!(
                    "non-exhaustive {keyword} on type {}; missing: {}",
                    ty(caught_type),
                    missing_cases.join(", ")
                )
            }
        }
        TirTypeError::OrPatternBindingTypeMismatch {
            name,
            first_type,
            other_type,
        } => {
            format!(
                "or-pattern binding `{name}` has conflicting types: {} and {}",
                ty(first_type),
                ty(other_type)
            )
        }
        TirTypeError::ThrowsContractViolation {
            declared,
            extra,
            unknown_help,
        } => {
            let help = unknown_help.as_ref().map_or_else(String::new, |help| {
                baml_compiler2_hir_ty::diagnostics::unknown_throws_violation_help(
                    declared, help, &ty,
                )
            });
            format!(
                "declared throws is `{}`, but this function may also throw `{}`{help}",
                ty(declared),
                ty(extra)
            )
        }
        TirTypeError::CallbackThrowsContractViolation {
            callback_name,
            declared,
            concrete_throws,
        } => {
            if let Some(concrete_throws) = concrete_throws {
                format!(
                    "this body may throw through callback `{callback_name}`, but declared throws is `{}`. Add `throws {}` to the callback, catch the call, or make the callback non-throwing.",
                    ty(declared),
                    ty(concrete_throws)
                )
            } else {
                format!(
                    "this body may throw through callback `{callback_name}`, but declared throws is `{}`. The callback type does not say what it can throw. If `{callback_name}` is an infallible host callback, annotate it with `throws never`; otherwise catch the call or let the enclosing function declare/propagate the callback's throws.",
                    ty(declared)
                )
            }
        }
        // Both spellings that write an interface qualifier report here:
        // `x.upcast<T>()` and `(Base as T).item`.
        TirTypeError::InvalidInterfaceUpcastTarget { target } => {
            format!("expected an interface qualifier, got {}", ty(target))
        }
        _ => error.render(&baml_compiler2_hir_ty::render::Viewpoint::for_file(
            db, file,
        )),
    }
}

/// Map a `TirTypeError` to an approximate `DiagnosticId` for structural items.
///
/// This is used when we have access to the typed `TirTypeError` (for class field
/// and type alias diagnostics) rather than just the rendered string.
fn tir_type_error_to_diagnostic_id(
    error: &baml_compiler2_hir_ty::diagnostics::TirTypeError,
) -> DiagnosticId {
    use baml_compiler2_hir_ty::diagnostics::TirTypeError;
    match error {
        TirTypeError::InvalidTraceHook { .. } | TirTypeError::InvalidTrustMeBroBody { .. } => {
            DiagnosticId::MalformedAttribute
        }
        TirTypeError::TypeMismatch { .. } | TirTypeError::ListPatternNeverMatches { .. } => {
            DiagnosticId::TypeMismatch
        }
        TirTypeError::UnresolvedMember { .. } => DiagnosticId::NoSuchField,
        TirTypeError::UnionMemberNoCommonInterface { .. } => DiagnosticId::NoSuchField,
        TirTypeError::UnionMemberAssociatedTypeConflict { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::UnknownClassField { .. } | TirTypeError::UnknownClassPatternField { .. } => {
            DiagnosticId::NoSuchField
        }
        TirTypeError::UnknownClassPropertyShorthand { .. } => DiagnosticId::NoSuchField,
        TirTypeError::MissingRequiredClassFields { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::UnresolvedName { .. } | TirTypeError::UnresolvedPropertyShorthand { .. } => {
            DiagnosticId::UnknownVariable
        }
        TirTypeError::ComputedGenericArgumentRequiresLetType { name } => {
            runtime_type::computed_generic_argument_requires_let_type(name.as_str()).id
        }
        TirTypeError::BoundedLetTypeRequiresElse { name } => {
            runtime_type::bounded_let_type_requires_else(name.as_str()).id
        }
        TirTypeError::LetTypePendingOperand => runtime_type::let_type_pending_operand().id,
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
        TirTypeError::ExplicitCleanupCall => DiagnosticId::ExplicitCleanupCall,
        TirTypeError::NotIndexable { .. } => DiagnosticId::NotIndexable,
        TirTypeError::InvalidMapKeyType { .. } => DiagnosticId::InvalidMapKeyType,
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
        TirTypeError::ClassCycle { .. } => DiagnosticId::ClassCycle,
        TirTypeError::NonExhaustiveMatch { .. } | TirTypeError::NonExhaustiveCatchAll { .. } => {
            DiagnosticId::NonExhaustiveMatch
        }
        TirTypeError::UnreachableArm => DiagnosticId::UnreachableArm,
        TirTypeError::OrPatternBindingTypeMismatch { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::GenericClassDestructureRequiresTypeArgs { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::RestSubPatternNotBinding => DiagnosticId::TypeMismatch,
        TirTypeError::RefutablePatternInLet { .. } => DiagnosticId::RefutablePatternInLet,
        TirTypeError::IrrefutablePatternInIfLet => DiagnosticId::IrrefutablePatternInIfLet,
        TirTypeError::LetElseMustDiverge { .. } => DiagnosticId::LetElseMustDiverge,
        TirTypeError::IrrefutablePatternInLetElse => DiagnosticId::IrrefutablePatternInLetElse,
        TirTypeError::IrrefutablePatternInWhileLet => DiagnosticId::IrrefutablePatternInWhileLet,
        TirTypeError::InvalidCatchBindingType { .. } => DiagnosticId::InvalidCatchBindingType,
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
        TirTypeError::TypeIsNotGeneric { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::GenericFunctionValueNotSpecialized { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::WrongTypeArgArity { .. } => DiagnosticId::ArgumentCountMismatch,
        TirTypeError::ScopedTypeEscapesBlock { .. } => DiagnosticId::ScopedTypeEscapesBlock,
        TirTypeError::CannotConstructOpaqueClass { .. } => DiagnosticId::CannotConstructOpaqueClass,
        // Optional chaining diagnostics
        TirTypeError::UnnecessaryOptionalChaining { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::UnnecessaryNullCoalesce { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::SuggestNullCoalesce { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::NullCoalesceWithNull { .. } => DiagnosticId::InvalidOperator,
        TirTypeError::NullableMemberAccess { .. } => DiagnosticId::TypeMismatch,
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
        TirTypeError::InterfaceMemberRequiresReceiver { .. } => DiagnosticId::NoSuchField,
        TirTypeError::InvalidSelfCallThroughInterface { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::SelflessMethodNeedsConcreteSelf { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::SelflessInstanceMember { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::ErasedSelfMethodValue { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::DefaultOnRequiredMethod { .. } => DiagnosticId::DefaultOnRequiredMethod,
        TirTypeError::BareDefaultKeyword => DiagnosticId::BareDefaultKeyword,
        TirTypeError::TypeDoesNotImplementInterface { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::BlanketBoundNotSatisfied { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::GenericBoundNotInterface { .. } => DiagnosticId::GenericBoundNotInterface,
        // Builtin interfaces (BEP-062, E0153/E0154).
        TirTypeError::BuiltinInterfaceNotImplementable { .. } => {
            DiagnosticId::BuiltinInterfaceNotImplementable
        }
        TirTypeError::BuiltinInterfaceNotABound { .. } => DiagnosticId::BuiltinInterfaceNotABound,
        // A `_` placeholder in a non-inferable position.
        TirTypeError::CannotInferType | TirTypeError::WildcardInProjectionSubject => {
            DiagnosticId::WildcardTypeNotAllowed
        }
        TirTypeError::TypeMustBeKnown { .. } => DiagnosticId::TypeMustBeKnown,
        TirTypeError::ReceiverTypeMustBeKnown { .. } => DiagnosticId::TypeMustBeKnown,
        TirTypeError::AmbiguousImplementation { .. } => DiagnosticId::TypeMustBeKnown,
        // Generic-parameter / associated-type declaration hygiene.
        TirTypeError::TypeParamShadowed { .. }
        | TirTypeError::TypeParamShadowedImplParam { .. }
        | TirTypeError::DuplicateGenericParam { .. }
        | TirTypeError::UnusedTypeAliasGenericParam { .. }
        | TirTypeError::DuplicateAssociatedType { .. }
        | TirTypeError::AssociatedTypeConflictsWithGenericParam { .. } => {
            DiagnosticId::DuplicateField
        }
        // Generic type-argument constraints.
        TirTypeError::BoundedTypeArgNotConcrete { .. }
        | TirTypeError::MissingAssociatedTypeBindings { .. }
        | TirTypeError::AmbiguousInterfacePatternBindings { .. } => DiagnosticId::TypeMismatch,
        TirTypeError::InterfaceProjectionBase { .. } => DiagnosticId::InterfaceProjectionBase,
        // `$init` rules.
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
        // Global variables.
        TirTypeError::AssignmentToGlobal { .. } => DiagnosticId::AssignmentToGlobal,
        TirTypeError::ReturnOutsideFunctionBody { .. } => DiagnosticId::ReturnOutsideFunctionBody,
        TirTypeError::GlobalInitializationCycle { .. } => DiagnosticId::GlobalInitializationCycle,
        // Interface impl conformance (BEP-044, E0113–E0139): tir2 owns these and
        // check.rs surfaces them via `check_interfaces`.
        TirTypeError::MissingInterfaceMethod { .. } => DiagnosticId::MissingInterfaceMethod,
        TirTypeError::OutOfBodyImplementsInClassOnlyInterface { .. } => {
            DiagnosticId::OutOfBodyImplementsInClassOnlyInterface
        }
        TirTypeError::RustClassImplementsCleanup { .. } => DiagnosticId::RustClassImplementsCleanup,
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
        TirTypeError::SelfInInterfaceField { .. } => DiagnosticId::SelfInInterfaceField,
        TirTypeError::SelfInAssociatedTypeDefault { .. } => {
            DiagnosticId::SelfInAssociatedTypeDefault
        }
        TirTypeError::InterfaceRequiresNonInterface { .. } => {
            DiagnosticId::InterfaceRequiresNonInterface
        }
        // The `requires` graph is the trait-model successor to `extends`; it shares E0118.
        TirTypeError::InterfaceRequiresCycle { .. } => DiagnosticId::InterfaceExtendsCycle,
        // Associated-binding hygiene and cyclic/throwless impl-header
        // well-formedness have no dedicated codes yet; surface as generic type
        // errors.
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

// ── File-contextual type rendering ───────────────────────────────────────────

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
    /// A collection with exactly `diagnostics`, for this crate's tests of
    /// what the check does with them.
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

    use baml_compiler_diagnostics::Severity;
    use baml_compiler2_hir_ty::diagnostics::{DiagnosticSeverity, RenderedTirDiagnostic};
    use text_size::{TextRange, TextSize};

    use super::*;
    use crate::testing::setup_test_db;

    /// A single-file workspace plus that file.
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
            ("{\n  let x = 1;\n  x\n}", "{ return 1; ", "#[m]"),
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
            "${for (let x in xs)}${@x}${endfor}${if true}y${endif}",
            "${for (let x in xs)}${@x}${endfor}${if true}${endif}",
            "${for (let x in xs)}${@x}${endfor}${if true}y${else}n${endif}",
            "${for (let x in xs)}${@x}${endfor}${if true}y${else if false}z${endif}",
            "${for (let x in xs)}${if @x > 1}y${else}n${endif}${@x}${endfor}",
            "${if true}${for (let x in xs)}${@x}${endfor}${else}n${endif}",
            "${if true}y${endif}${for (let x in xs)}${@x}${endfor}",
            "${for (let x = 0; x < 2; x += 1)}${@x}${endfor}${if true}y${endif}",
        ] {
            let source =
                format!("function f(xs: int[]) -> int {{ let p = prompt`{template}`; 1 }}");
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
    fn b_1681_if_let_function_return_and_throws_unions_compile_without_parse_errors() {
        let source = "function Demo(x: unknown) -> int { if let callback: (int, image) -> string | int throws unknown = x { 1 } else { 0 } }";
        let (db, file) = single_file(source);
        let parse_errors = baml_parser::typed_parse_errors(&db, file);
        assert!(
            parse_errors.is_empty(),
            "unparenthesized bare return and throws unions must parse: {parse_errors:#?}"
        );
        let diagnostics = check_file(&db, file);
        assert!(
            diagnostics.is_empty(),
            "the unparenthesized if-let function type should compile: {diagnostics:#?}"
        );
    }

    /// `void` and `()` are one type, so nothing semantic changes here. The
    /// message still has to follow the edit, at the declaration and at a call.
    #[test]
    fn an_edit_to_a_types_spelling_alone_updates_the_message() {
        use salsa::Setter as _;

        let source = |unit: &str| {
            format!(
                "function f(x: {unit}) -> {unit} {{ return 1; }}\n\
                 function g() -> int {{ f(2); f(null) }}"
            )
        };
        let messages = |db: &ProjectDatabase, file| {
            let diagnostics = check_file(db, file);
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message_with_primary_label().into_owned())
                .collect::<Vec<_>>()
        };
        let expected = |unit: &str| {
            vec![
                format!("mismatched types: expected `{unit}`, found `1`"),
                format!("mismatched types: expected `{unit}`, found `2`"),
                format!("mismatched types: expected `int`, found `{unit}`"),
            ]
        };

        let (mut db, file) = single_file(&source("void"));
        assert_eq!(messages(&db, file), expected("void"));
        file.set_text(&mut db).to(source("()"));
        assert_eq!(messages(&db, file), expected("()"));
        file.set_text(&mut db).to(source("null"));
        assert_eq!(messages(&db, file), expected("null"));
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
        // Use index 0 — sufficient for span construction in unit tests.
        FileId::new(0)
    }

    fn dummy_rendered(severity: DiagnosticSeverity) -> RenderedTirDiagnostic {
        RenderedTirDiagnostic {
            error: baml_compiler2_hir_ty::diagnostics::TirTypeError::TypeMismatch {
                expected: (&baml_type::Ty::Never).into(),
                got: (&baml_type::Ty::Never).into(),
            },
            message: "test message".to_string(),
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
        let diag = tir_rendered_to_diagnostic(&viewpoint, rendered, dummy_file_id());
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
        let diag = tir_rendered_to_diagnostic(&viewpoint, rendered, dummy_file_id());
        assert_eq!(
            diag.severity,
            Severity::Error,
            "DiagnosticSeverity::Error must produce an error-level Diagnostic"
        );
    }

    #[test]
    fn check_file_reports_concrete_callback_throws_violation() {
        // The callback's effective throws (`string`) now binds the callee's
        // effect param, so a COVERED callback throw (`demo() throws string`)
        // no longer reports at all (the old "current limitation" is lifted),
        // and a genuine violation reports the precise concrete type.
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
        // The concrete-type violation carries no callback-provenance related
        // info (that path only fires when the thrown type cannot be named).
        assert!(diag.related_info.is_empty());
    }

    /// The E0096 messages `source` produces, in source order.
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
        // The help leads with declaring a specific error type at the source,
        // then the `UnknownError` fallback, then what removing the clause does.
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
        // `throws never` names no known error, so the conversion is
        // `from<never>` and the open spelling `throws never | _` is not offered.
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
        // `apply` writes `throws unknown` on its callback, so the caller's
        // `Boom` is erased even though it catches `Boom`. The first help line
        // points at the parameter; the general one follows.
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
        // The callee is reached through a value (`runner.apply`), the shape
        // a registry method has.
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
        // The state right after following the help at one call: the clause
        // names `UnknownError`, and another call still lets `unknown` out.
        // The conversion targets the other declared types only.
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
        // `apply` leaves the callback's clause off, so it is inferred per
        // call. The `unknown` comes from the stored `tool.run`, and no
        // parameter is named.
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
        // `f` writes `throws unknown` but `apply` never calls it; the
        // `unknown` comes from the stored `tool.run`.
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
        // `apply` calls `f`, which writes `throws unknown`, and also the
        // stored `tool.run`. Removing `f`'s clause would not close the
        // effect, so `f` is not named.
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
        // The `catch` base calls `f` and the stored `tool.run`; what its arm
        // leaves is re-recorded as one fact, so neither source is named.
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
    let n = f();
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
        // The `catch` base is the call `f(...)`, and its argument also throws
        // `unknown`. What the arm leaves is re-recorded at that call, so `f`
        // is not the only source and is not named.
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
        // Interface signatures are dispatch contracts: `throws` is never
        // inferred, for required and default methods alike (E0170).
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
        // A `throws` clause is a SIGNATURE annotation: its type reference
        // lives in the signature's `TypeRefStore`, while a body's lowering
        // sink hands back ids read against the BODY's store. Lowering the
        // clause with that sink live anchored the failure at whatever the
        // body had written at the same index — an unrelated annotation, or
        // nothing at all, which panicked the whole file's check.
        //
        // Three bodies, chosen for the three outcomes the old code had:
        // no body annotations (index out of bounds), one (out of bounds by
        // one), two (in bounds and pointing at the wrong one).
        for body in [
            "0",
            r#"let a: string = "x"; 0"#,
            r#"let a: string = "x"; let b: bool = true; 0"#,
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
        // A parameter default is its own body owner whose annotations live
        // in the DEFAULTS arena — the other place besides a `throws` clause
        // where a diagnostic's anchor and the enclosing function's body
        // arena could disagree (upstream B-1607's second case).
        let source = r#"function parameter_default(
  value: int = { let typed: MissingDefault = 1; 1 }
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
        // A required (bodyless) interface method's signature is still a
        // signature: an unresolved reference in it is E0002 like anywhere
        // else. The signature pass used to skip these items outright, so
        // nothing reported them and the `Error` sentinel travelled all the
        // way to emit, which converts interface declarations under an
        // `unreachable!` — a three-line file aborted `baml check`.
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
        // Why the pass skipped required methods: the exclusion assumed a
        // re-lowering would false-fire E0002 on every `Self.*`. It does not.
        // `function_generic_frame` binds `Self`, the interface's generics,
        // and the method's own; an associated type is not a frame slot at
        // all — `Self.X` is a projection over the `Self` slot, reduced by
        // the resolver at use. Either way these must check clean, and that
        // is what makes reporting the genuinely-unresolved case above safe.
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
        // `unknown` is the user-visible top type, and it implements no
        // operator and is not callable — so using it as one is a real
        // diagnostic, not silence.
        //
        // Inference used to screen the top type as if it were the error
        // sentinel, so every use of `unknown` type-checked vacuously.
        let (db, file) = single_file(
            "function op(a: unknown) -> int throws never { return a + 1 }\nfunction call(g: unknown) -> int throws never { return g(1) }\n",
        );
        let ids: Vec<_> = check_file(&db, file).into_iter().map(|d| d.id).collect();
        assert!(ids.contains(&DiagnosticId::InvalidOperator), "{ids:?}");
        assert!(ids.contains(&DiagnosticId::NotCallable), "{ids:?}");

        // Ordering is a third operator road with its own screen, so it needs
        // its own case: against another type it is a different-types report,
        // and against itself it fails the `baml.ops.Compare` requirement.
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

        // The other half of the rule: a GENUINE cascade still stays quiet.
        // The operand here is the error sentinel (its annotation did not
        // resolve), so the unresolved type is reported once and no operator
        // complaint piles on top of it.
        let (db, file) = single_file(
            "function f() -> int throws never {\n  let a: NoSuchType = 1\n  return a + 1\n}\n",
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
        // The three constraint positions an interface declares. Each used to
        // leave the unresolved head as a silent `Ty::Error`: the generic
        // parameter had no diagnostic walk at all, the associated-type bound
        // lowered through a sink-less context, and the default's diagnostics
        // were computed and dropped by every caller. Each is fail-open (a
        // typo'd bound constrains nothing) and each reaches emit, where a
        // non-runtime type is `unreachable!`.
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
        // Bound shape is judged by one helper for every position, so these
        // must match what the byte-identical `class` form reports — they
        // previously produced nothing at all on an interface.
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
        // `type Assoc extends Iface` on `Iface` itself is valid (a bound is
        // a constraint head — it never demands the target's associated
        // types be pinned). Regression: this used to reach emit as an
        // unreported Error sentinel and panic the interface registry.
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
        // A missing right-hand operand is a syntax error in the function body.
        // The function-body scope containing the parse error — and its
        // descendant lambda scope — must be tainted so cascading type errors
        // are suppressed.
        let (db, file) = single_file(
            "function Broken() -> int {\n  let broken = 1 + ;\n  let f = (x: int) -> { x + 1 };\n  f(2)\n}\n",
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

        // The lambda scope is a *descendant* of the function-body scope that
        // holds the parse error, so descendant tainting must reach it.
        let lambda_idx = index
            .scopes
            .iter()
            .position(|s| s.kind == ScopeKind::Lambda)
            .expect("a descendant lambda scope should exist");
        assert!(
            tainted.contains(&lambda_idx),
            "descendant lambda scope (index {lambda_idx}) must be tainted, got {tainted:?}"
        );

        // Invariant the suppression relies on: every descendant of a tainted
        // scope is itself tainted.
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
        // A parse error at a structural position (an invalid class name)
        // resolves to a structural scope, which must never be tainted — so a
        // type error in an unrelated executable body stays visible.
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

    /// `sort_diagnostics` must impose a total order: diagnostics tied on the
    /// primary key (file, start, message) but differing elsewhere must sort
    /// into the same sequence regardless of input order, or parallel check
    /// (which produces them in nondeterministic completion order) would render
    /// nondeterministically.
    #[test]
    fn sort_diagnostics_is_a_total_order_over_ties() {
        let at = |start: u32, end: u32| Span {
            file_id: FileId::new(0),
            range: TextRange::new(start.into(), end.into()),
        };
        // All four share (file 0, start 10, message "dup") — the entire primary
        // key — but differ in span end, id, severity, and phase.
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

        // Sorting any permutation must yield the identical sequence.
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
        // And the span-end tie-breaker actually ran (the end=15 one sorts first).
        assert_eq!(canonical[0].primary_span().unwrap().range.end(), 15.into());
    }

    #[test]
    fn test_check_parse_error() {
        let (db, _file) = single_file("class Foo {");

        let result = db.check();
        assert!(!result.diagnostics.is_empty());
    }

    #[test]
    fn narrowed_all_dirty_equals_honest() {
        // The oracle floor: with `should_check` all-true and no precomputed
        // clean-file set, the narrowed collector must reproduce the honest
        // collector's merged set exactly (same diagnostics, same order).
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
        // `fresh` is exactly `merged` minus the always-recomputed package-level
        // set (with `precomputed` empty here): removing the package-level
        // diagnostics from the merged set must leave precisely the fresh set.
        // This pins that the narrowed collector neither double-counts a
        // check_file diagnostic into `fresh` nor leaks a package-level one there.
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
