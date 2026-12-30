//! Owner reactions to [`OwnerEvent`]s: request completions, diagnostics
//! tails, discovery and reload results.

use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};

use baml_base::SourceRoot;

use super::notifications::log_rejections;
use crate::{
    diagnostics,
    discovery::{LayoutProblem, LoadedRoot},
    error::LspError,
    executor::{ReadOutcome, spawn_read},
    macros::{CancelOnDrop, ProjectCopy},
    mutation::SourceMutation,
    snapshot::{RequestCx, TaskFailure, guarded},
    state::{DiagnosticsPass, Found, GlobalState, OwnerEvent},
};

impl GlobalState {
    /// React to one event from [`GlobalState::events`]. Exhaustive over
    /// [`OwnerEvent`].
    pub fn handle_event(&mut self, event: OwnerEvent) {
        match event {
            OwnerEvent::RequestDone {
                session,
                request_id,
                respond,
                outcome,
            } => {
                self.finish_read(session, &request_id);
                respond(
                    outcome
                        .map_err(LspError::from)
                        .and_then(std::convert::identity),
                );
            }
            OwnerEvent::DiagnosticsDue { root } => self.on_diagnostics_due(root),
            OwnerEvent::DiagnosticsResult { root, outcome } => {
                self.on_diagnostics_result(root, outcome);
            }
            OwnerEvent::RootsLoaded {
                folder,
                run,
                roots,
                problems,
                missing,
            } => {
                if self.finish_discovery(&folder, run) {
                    self.on_roots_loaded(folder, roots, problems, missing);
                }
            }
            OwnerEvent::FilesReloaded { files } => self.on_files_reloaded(files),
            OwnerEvent::Call(f) => f(self),
        }
    }

    /// Start a diagnostics pass for `root` unless one is already running
    /// (its completion re-arms if the root is still dirty). The pass runs on
    /// a session-free snapshot: encodings only matter at publication.
    fn on_diagnostics_due(&mut self, root: SourceRoot) {
        let Some(root_state) = self.root_state_mut(root) else {
            // Removed since the tail was armed.
            return;
        };
        if root_state.diagnostics_in_flight {
            return;
        }
        root_state.diagnostics_in_flight = true;
        root_state.diagnostics_pass = Some(CancelOnDrop::default());
        let snap = self.snapshot(RequestCx::default());
        let handle = self.handle();
        let runs_macros = self.macro_expander().is_some();
        spawn_read(
            self.diagnostics_executor(),
            snap,
            move |snap| {
                if runs_macros && let Some(copy) = ProjectCopy::of(snap, root) {
                    return Ok(DiagnosticsPass::RunMacros(copy));
                }
                diagnostics::collect_root_candidate(snap, root).map(DiagnosticsPass::Done)
            },
            move |outcome| handle.post(OwnerEvent::DiagnosticsResult { root, outcome }),
        );
    }

    /// The second half of `pass` over a root that uses macros.
    fn run_macros(&mut self, root: SourceRoot, copy: ProjectCopy, pass: CancelOnDrop) {
        let Some(expander) = self.macro_expander().cloned() else {
            return;
        };
        let is_cancelled = pass.flag();
        if let Some(root_state) = self.root_state_mut(root) {
            root_state.diagnostics_in_flight = true;
            root_state.diagnostics_pass = Some(pass);
        }
        let handle = self.handle();
        self.macros_executor().spawn_job(Box::new(move || {
            let outcome =
                guarded(|| (copy.check(&expander, &is_cancelled)).map(DiagnosticsPass::Done));
            handle.post(OwnerEvent::DiagnosticsResult { root, outcome });
        }));
    }

    fn on_diagnostics_result(&mut self, root: SourceRoot, outcome: ReadOutcome<DiagnosticsPass>) {
        let Some(root_state) = self.root_state_mut(root) else {
            return;
        };
        root_state.diagnostics_in_flight = false;
        // A pass that failed is not repeated on the same text. One that runs
        // macros has no snapshot, so it fails on its own after an edit.
        let pass = root_state.diagnostics_pass.take();
        let is_edited = pass.is_none();
        match outcome {
            Ok(Ok(DiagnosticsPass::RunMacros(copy))) => {
                if let Some(pass) = pass {
                    self.run_macros(root, copy, pass);
                    return;
                }
            }
            Ok(Ok(DiagnosticsPass::Done(candidate))) => {
                diagnostics::publish_candidate(self, &candidate);
            }
            Ok(Err(_)) if is_edited => {}
            Ok(Err(error)) => {
                tracing::error!(?root, %error, "diagnostics pass failed; retry on the next edit");
                return;
            }
            // A mutation landed: it re-armed the tail itself.
            //
            // `PropagatedPanic` belongs here too. It does NOT mean a panic:
            // salsa raises it when the thread computing a query this pass
            // blocked on released its claim by unwinding for anything other
            // than that thread's own `$/cancelRequest`, and a mutation
            // cancelling the producer is exactly that. Treating it as a
            // defect stalled diagnostics until the next edit every time a
            // request and the pass raced one mutation. A genuine panic is
            // still caught by the `Panicked` arm below, on the thread that
            // panics.
            Err(TaskFailure::Cancelled(
                salsa::Cancelled::PendingWrite | salsa::Cancelled::PropagatedPanic,
            )) => {}
            // `Local` (nothing cancels a diagnostics token today) and any
            // future variant: nothing re-armed the tail, so a blind repost
            // could spin — fail safe and wait for the next edit.
            Err(TaskFailure::Cancelled(other)) => {
                tracing::warn!(
                    ?root,
                    ?other,
                    "diagnostics pass cancelled; retry on the next edit"
                );
                return;
            }
            Err(TaskFailure::Panicked(message)) => {
                tracing::error!(?root, %message, "diagnostics pass panicked; retry on the next edit");
                if !is_edited {
                    return;
                }
            }
        }
        // A tail that fired while this pass ran was skipped, and a stale
        // candidate was discarded: either way the root still owes a
        // publication and no timer is pending for it.
        if let Some(root_state) = self.root_state(root)
            && root_state.fence.is_dirty()
            && root_state.diagnostics_due.is_none()
            && !root_state.diagnostics_in_flight
        {
            self.handle().post(OwnerEvent::DiagnosticsDue { root });
        }
    }

    /// Install what `folder` leads to, in place of what it led to before.
    /// Provisional roots inside (or at) a discovered root are superseded by
    /// it, and roots that nothing retains any more are removed. Files skipped
    /// because they were open are re-fed from the overlay (or the database,
    /// if closed meanwhile).
    fn on_roots_loaded(
        &mut self,
        folder: PathBuf,
        roots: Vec<LoadedRoot>,
        problems: Vec<LayoutProblem>,
        missing: BTreeSet<PathBuf>,
    ) {
        if !self.folder_is_live(&folder, None) {
            tracing::debug!(folder = %folder.display(), "withdrawn before discovery finished");
            return;
        }
        let discovered: HashSet<PathBuf> =
            roots.iter().map(|root| root.spec.path.clone()).collect();
        let mut batch: Vec<SourceMutation> = Vec::new();

        let superseded: Vec<PathBuf> = self
            .provisional_roots()
            .filter(|provisional| {
                discovered
                    .iter()
                    .any(|found| provisional.starts_with(found))
            })
            .map(Path::to_path_buf)
            .collect();
        for provisional in superseded {
            if !discovered.contains(&provisional) {
                batch.push(SourceMutation::RemoveRoot {
                    path: provisional.clone(),
                });
            }
            self.unmark_provisional_root(&provisional);
        }

        for root in roots {
            let LoadedRoot {
                spec,
                mut files,
                unread,
            } = root;
            for path in unread {
                if self.open_document(&path).is_some() {
                    // The overlay is merged by `UpsertRoot` itself.
                    continue;
                }
                match self.file_text(&path) {
                    Some(text) => files.push((path, text)),
                    None => tracing::debug!(
                        path = %path.display(),
                        "closed before discovery finished and not in the database; the reload will add it"
                    ),
                }
            }
            batch.push(SourceMutation::UpsertRoot { spec, files });
        }

        let applied = self.apply(batch);
        log_rejections(&applied, "discovery");
        let mut messages: Vec<String> = applied
            .rejected
            .iter()
            .filter(|(mutation, _)| matches!(mutation, SourceMutation::UpsertRoot { .. }))
            .map(|(_, error)| error.to_string())
            .chain(applied.unlinked)
            .chain(applied.skipped)
            .collect();

        let before = self.set_found(
            folder,
            Found {
                roots: discovered,
                problems: problems.clone(),
                missing,
            },
        );
        self.release_roots("discovery");
        let known = before.map(|found| found.problems).unwrap_or_default();
        messages.extend(
            problems
                .into_iter()
                .filter(|problem| problem.manifest.is_none() && !known.contains(problem))
                .map(|problem| problem.message),
        );
        for message in messages {
            let params = lsp_types::ShowMessageParams {
                typ: lsp_types::MessageType::WARNING,
                message,
            };
            match serde_json::to_value(params) {
                Ok(value) => self.notify_all(
                    <lsp_types::notification::ShowMessage as lsp_types::notification::Notification>::METHOD,
                    &value,
                ),
                Err(error) => tracing::error!(%error, "showMessage params did not serialize"),
            }
        }
    }

    fn on_files_reloaded(&mut self, files: Vec<(PathBuf, Option<String>)>) {
        let batch = files
            .into_iter()
            .map(|(path, text)| match text {
                Some(text) => SourceMutation::SetDisk { path, text },
                None => SourceMutation::RemoveFile { path },
            })
            .collect();
        let applied = self.apply(batch);
        // A reload can legitimately outlive its root (closed document in a
        // removed provisional root, a file created outside every project).
        for (mutation, error) in &applied.rejected {
            tracing::debug!(%mutation, %error, "reload not applied");
        }
    }
}
