//! Notification handlers: owner-inline, each a [`SourceMutation`] batch and
//! at most a job posted to the executor.
//!
//! Document lifecycle: `didOpen` tracks the buffer and applies it as an
//! overlay (minting a provisional root when no root contains the file, and
//! asking the executor to discover the enclosing project); `didChange`
//! replaces the overlay; `didClose` drops it and reconciles with disk. The
//! opened document is never read from disk. Watched-file events touch only
//! the paths they name.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use baml_base::SourceRootKind;
use baml_db::{
    project_resolution::{BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML},
    workspace::{BAML_LOCK, BAML_WORKSPACE_LOCK},
};
use lsp_types::{
    DidChangeConfigurationParams, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWorkspaceFoldersParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, FileChangeType, InitializedParams, WillSaveTextDocumentParams,
};

use crate::{
    diagnostics,
    discovery::workspace_root_spec,
    error::LspError,
    mutation::SourceMutation,
    paths,
    position_codec::{PositionCodec, PositionCodecError},
    state::{Applied, Found, GlobalState, OpenDocument, SessionKey},
};

/// Whether documents under this root may carry editor overlays and be
/// reconciled with disk. Exhaustive so a new kind must decide.
fn is_editable(kind: SourceRootKind) -> bool {
    match kind {
        SourceRootKind::Workspace => true,
        SourceRootKind::Stdlib | SourceRootKind::Dependency | SourceRootKind::Dynamic => false,
    }
}

/// The first rejection of a batch as the handler's error, so the host can
/// log why a notification had no effect.
fn first_rejection(applied: Applied) -> Result<(), LspError> {
    match applied.rejected.into_iter().next() {
        Some((mutation, error)) => {
            tracing::warn!(%mutation, %error, "mutation rejected");
            Err(error)
        }
        None => Ok(()),
    }
}

/// A manifest, a lockfile, a `baml_src` directory or an ignore file: the
/// packages, or the files in them, may have changed with it.
fn is_project_marker(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [
                BAML_TOML,
                BAML_WORKSPACE_TOML,
                BAML_LOCK,
                BAML_WORKSPACE_LOCK,
                BAML_SRC_DIR,
                ".gitignore",
                ".ignore",
            ]
            .contains(&name)
        })
}

fn is_baml_source(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "baml")
}

// ── Lifecycle ────────────────────────────────────────────────────────────

pub(super) fn initialized(
    state: &mut GlobalState,
    session: SessionKey,
    _params: InitializedParams,
) -> Result<(), LspError> {
    let folders = state.session(session)?.workspace_folders.clone();
    if folders.is_empty() {
        tracing::info!("no workspace folders; projects are discovered from opened documents");
    }
    for folder in folders {
        state.spawn_discovery(folder);
    }
    // A session joining a server whose roots are already settled needs one
    // full publication; nothing else would push standing diagnostics to it.
    state.schedule_publications_for(session);
    diagnostics::publish_problems(state);
    Ok(())
}

/// The host terminates the process; nothing to tear down here.
#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn exit(_state: &mut GlobalState, _session: SessionKey, (): ()) -> Result<(), LspError> {
    Ok(())
}

/// The transport claims the response on its own thread (the client gets
/// `RequestCanceled` promptly; no double-respond is possible). This side
/// cuts the *computation* short: the read's snapshot token makes its next
/// Salsa query entry unwind with `Cancelled::Local`, freeing the pool
/// worker and letting a pending mutation proceed sooner. A request that
/// never reached the pool (still queued in the transport, or already
/// finished) has nothing to cancel here.
#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn cancel_request(
    state: &mut GlobalState,
    session: SessionKey,
    params: lsp_types::CancelParams,
) -> Result<(), LspError> {
    let request_id = match params.id {
        lsp_types::NumberOrString::Number(id) => lsp_server::RequestId::from(id),
        lsp_types::NumberOrString::String(id) => lsp_server::RequestId::from(id),
    };
    state.cancel_read(session, &request_id);
    Ok(())
}

#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn set_trace(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: lsp_types::SetTraceParams,
) -> Result<(), LspError> {
    Ok(())
}

// ── Documents ────────────────────────────────────────────────────────────

pub(super) fn did_open(
    state: &mut GlobalState,
    session: SessionKey,
    params: DidOpenTextDocumentParams,
) -> Result<(), LspError> {
    let lsp_types::TextDocumentItem {
        uri, version, text, ..
    } = params.text_document;
    let path = paths::canonical_document_path(state.roots(), &uri)?;

    let provisional_root = match state.roots().root_for_path(&path) {
        Some(entry) if is_editable(entry.kind) => None,
        Some(entry) => {
            tracing::debug!(
                path = %path.display(),
                root = %entry.path.display(),
                "document is in a read-only root; buffer not tracked"
            );
            return Ok(());
        }
        // No root contains the file: serve it now from a provisional root at
        // its directory, and let discovery find the enclosing project.
        None => {
            Some(
                path.parent()
                    .map(Path::to_path_buf)
                    .ok_or_else(|| LspError::InvalidPath {
                        path: path.clone(),
                        message: "document has no parent directory".to_owned(),
                    })?,
            )
        }
    };
    // A name the compiler cannot hold is refused before it is tracked, so an
    // open document is always one its package can have.
    let package = provisional_root
        .as_deref()
        .or_else(|| Some(state.roots().root_for_path(&path)?.path.as_path()));
    if let Some(Ok(within)) = package.map(|package| path.strip_prefix(package)) {
        baml_base::SourcePath::from_relative(within).map_err(|error| LspError::InvalidPath {
            path: path.clone(),
            message: error.to_string(),
        })?;
    }

    state.track_open_document(
        path.clone(),
        OpenDocument {
            uri,
            version: Some(version),
            session,
            text: Arc::from(text.as_str()),
        },
    );
    let mut batch = Vec::with_capacity(2);
    if let Some(root) = &provisional_root {
        // The overlay just tracked is merged into the root's file set.
        batch.push(SourceMutation::UpsertRoot {
            spec: workspace_root_spec(root.clone()),
            files: Vec::new(),
        });
    }
    batch.push(SourceMutation::SetOverlay {
        path,
        text,
        version: Some(version),
    });
    let applied = state.apply(batch);
    if let Some(root) = provisional_root
        && !applied
            .rejected
            .iter()
            .any(|(mutation, _)| matches!(mutation, SourceMutation::UpsertRoot { .. }))
    {
        state.mark_provisional_root(root.clone());
        state.spawn_discovery(root);
    }
    first_rejection(applied)
}

/// INCREMENTAL sync: change events apply in order, each ranged event
/// against the text produced by the ones before it (a rangeless event
/// replaces the whole document, so FULL-sync clients work unchanged).
/// Ranges arrive in the session's negotiated position encoding.
#[expect(
    clippy::needless_pass_by_value,
    reason = "uniform dispatch-table signature"
)]
pub(super) fn did_change(
    state: &mut GlobalState,
    session: SessionKey,
    params: DidChangeTextDocumentParams,
) -> Result<(), LspError> {
    let path = paths::canonical_document_path(state.roots(), &params.text_document.uri)?;
    let Some(doc) = state.open_document(&path) else {
        // Read-only roots are never tracked; anything else is a protocol
        // violation (didChange before didOpen).
        return match state.roots().root_for_path(&path) {
            Some(entry) if !is_editable(entry.kind) => Ok(()),
            Some(_) | None => Err(LspError::InvalidParams(format!(
                "didChange for a document that is not open: {}",
                path.display()
            ))),
        };
    };
    let encoding = state.session(session)?.encoding.unwrap_or_default();
    let mut text = doc.text.to_string();
    for change in &params.content_changes {
        match change.range {
            None => {
                text.clone_from(&change.text);
            }
            Some(range) => {
                let codec = PositionCodec::new(&text, encoding);
                let start = codec.position_to_offset(range.start)?;
                let end = codec.position_to_offset(range.end)?;
                if start > end {
                    return Err(PositionCodecError::MalformedRange.into());
                }
                text.replace_range(usize::from(start)..usize::from(end), &change.text);
            }
        }
    }
    let applied = state.apply(vec![SourceMutation::SetOverlay {
        path,
        text,
        version: Some(params.text_document.version),
    }]);
    first_rejection(applied)
}

#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn will_save(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: WillSaveTextDocumentParams,
) -> Result<(), LspError> {
    Ok(())
}

/// The buffer already is the database text; disk catching up changes
/// nothing.
#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn did_save(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: DidSaveTextDocumentParams,
) -> Result<(), LspError> {
    Ok(())
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "uniform dispatch-table signature"
)]
pub(super) fn did_close(
    state: &mut GlobalState,
    _session: SessionKey,
    params: DidCloseTextDocumentParams,
) -> Result<(), LspError> {
    let path = paths::canonical_document_path(state.roots(), &params.text_document.uri)?;
    state.evict_token_baselines(&path);
    state.close_document(&path);
    Ok(())
}

impl GlobalState {
    /// Drop a document's overlay. The text stays until the disk reload
    /// posted here reconciles it (`SetDisk`/`RemoveFile`), unless its root
    /// goes: the roots nothing retains once this document closes (see
    /// [`GlobalState::unretained_roots`]) are removed with it. Closing an
    /// untracked path is a no-op.
    pub fn close_document(&mut self, path: &Path) {
        if self.open_document(path).is_none() {
            return;
        }
        let unretained = self.unretained_roots(Some(path));
        let goes = self
            .roots()
            .root_for_path(path)
            .is_some_and(|entry| unretained.contains(&entry.path));
        let mut batch = vec![SourceMutation::CloseDocument {
            path: path.to_path_buf(),
        }];
        batch.extend(
            unretained
                .into_iter()
                .map(|path| SourceMutation::RemoveRoot { path }),
        );
        let applied = self.apply(batch);
        log_rejections(&applied, "didClose");
        if !goes {
            self.spawn_reload(vec![path.to_path_buf()]);
        }
        self.follow_open_documents();
        diagnostics::publish_problems(self);
    }

    /// Remove the roots that nothing retains any more, and what the editors
    /// show about folders that are no longer live.
    pub(crate) fn release_roots(&mut self, context: &str) {
        let batch = self
            .unretained_roots(None)
            .into_iter()
            .map(|path| SourceMutation::RemoveRoot { path })
            .collect();
        let applied = self.apply(batch);
        log_rejections(&applied, context);
        diagnostics::publish_problems(self);
    }

    /// The folders that a change to the manifests in `manifests`, or a BAML
    /// file of `sources` that appeared or went, can lead somewhere else. One
    /// whose discovery is still running may have missed the change, and would
    /// also put back the old text of a file that was only edited.
    fn folders_changed_by(
        &self,
        manifests: &BTreeSet<PathBuf>,
        sources: &BTreeSet<PathBuf>,
    ) -> Vec<PathBuf> {
        let is_served = |file: &Path| {
            self.roots().root_for_path(file).is_some_and(|entry| {
                file.starts_with(baml_db::project_source_root(&entry.path))
                    || self.is_provisional_root(&entry.path)
            })
        };
        let leads_to = |folder: &Path, found: &Found, dir: &Path| {
            dir.starts_with(folder)
                || folder.starts_with(dir)
                || found.roots.contains(dir)
                || found.missing.iter().any(|missing| dir.starts_with(missing))
        };
        let is_changed = |folder: &Path, found: &Found| {
            manifests.iter().any(|dir| leads_to(folder, found, dir))
                || sources.iter().any(|file| {
                    (!found.problems.is_empty() || !is_served(file))
                        && file
                            .ancestors()
                            .skip(1)
                            .any(|dir| leads_to(folder, found, dir))
                })
        };
        self.live_folders(None)
            .filter(|(path, folder)| {
                let found = folder.found.as_ref();
                folder.is_running() || found.is_some_and(|found| is_changed(path, found))
            })
            .map(|(path, _)| path.clone())
            .collect()
    }
}

pub(super) fn log_rejections(applied: &Applied, context: &str) {
    for (mutation, error) in &applied.rejected {
        tracing::warn!(context, %mutation, %error, "mutation rejected");
    }
}

// ── Workspace ────────────────────────────────────────────────────────────

#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn did_change_configuration(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: DidChangeConfigurationParams,
) -> Result<(), LspError> {
    Ok(())
}

/// Only the named URIs are touched: a deleted source leaves the database
/// inline; created/changed sources are re-read on the executor; a project
/// marker, or a source that appears where it can matter for the layout, re-runs
/// the discoveries it can change.
#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn did_change_watched_files(
    state: &mut GlobalState,
    _session: SessionKey,
    params: DidChangeWatchedFilesParams,
) -> Result<(), LspError> {
    let mut manifests: BTreeSet<PathBuf> = BTreeSet::new();
    let mut sources: BTreeSet<PathBuf> = BTreeSet::new();
    let mut reload: Vec<PathBuf> = Vec::new();
    let mut batch: Vec<SourceMutation> = Vec::new();
    for change in params.changes {
        let path = match paths::canonical_document_path(state.roots(), &change.uri) {
            Ok(path) => path,
            Err(error) => {
                tracing::debug!(uri = %change.uri, %error, "ignoring watched-file event");
                continue;
            }
        };
        if is_project_marker(&path) {
            manifests.extend(path.parent().map(Path::to_path_buf));
            continue;
        }
        if !is_baml_source(&path) {
            continue;
        }
        if state
            .roots()
            .root_for_path(&path)
            .is_some_and(|entry| !is_editable(entry.kind))
        {
            continue;
        }
        // Also one that is open: until it was saved, its folder was not there.
        if change.typ == FileChangeType::DELETED || change.typ == FileChangeType::CREATED {
            sources.insert(path.clone());
        }
        match change.typ {
            FileChangeType::DELETED => batch.push(SourceMutation::RemoveFile { path }),
            FileChangeType::CREATED | FileChangeType::CHANGED => reload.push(path),
            other => tracing::debug!(?other, "unknown file change type"),
        }
    }
    let applied = state.apply(batch);
    log_rejections(&applied, "didChangeWatchedFiles");
    if !(manifests.is_empty() && sources.is_empty() && reload.is_empty()) {
        for folder in state.folders_changed_by(&manifests, &sources) {
            state.spawn_discovery(folder);
        }
    }
    state.spawn_reload(reload);
    Ok(())
}

/// Added folders are discovered; withdrawn folders drop the workspace roots
/// that nothing retains any more ([`GlobalState::unretained_roots`]): an open
/// document keeps its project until it closes.
#[expect(
    clippy::needless_pass_by_value,
    reason = "uniform dispatch-table signature"
)]
pub(super) fn did_change_workspace_folders(
    state: &mut GlobalState,
    session: SessionKey,
    params: DidChangeWorkspaceFoldersParams,
) -> Result<(), LspError> {
    let added: Vec<PathBuf> = params
        .event
        .added
        .iter()
        .filter_map(|folder| paths::canonical_folder_path(&folder.uri))
        .collect();
    let removed: Vec<PathBuf> = params
        .event
        .removed
        .iter()
        .filter_map(|folder| paths::canonical_folder_path(&folder.uri))
        .collect();

    {
        let folders = &mut state.session_mut(session)?.workspace_folders;
        folders.retain(|folder| !removed.contains(folder));
        for folder in &added {
            if !folders.contains(folder) {
                folders.push(folder.clone());
            }
        }
    }

    state.release_roots("didChangeWorkspaceFolders");
    state.follow_open_documents();

    for folder in added {
        state.spawn_discovery(folder);
    }
    Ok(())
}

#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn did_create_files(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: lsp_types::CreateFilesParams,
) -> Result<(), LspError> {
    Ok(())
}

#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn did_rename_files(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: lsp_types::RenameFilesParams,
) -> Result<(), LspError> {
    Ok(())
}

#[expect(clippy::unnecessary_wraps, reason = "uniform dispatch-table signature")]
pub(super) fn did_delete_files(
    _state: &mut GlobalState,
    _session: SessionKey,
    _params: lsp_types::DeleteFilesParams,
) -> Result<(), LspError> {
    Ok(())
}
