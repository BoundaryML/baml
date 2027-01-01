//! The owner-thread state.
//!
//! One [`GlobalState`] per server process, touched by exactly one thread (the
//! owner). It holds the unique [`ProjectDatabase`] handle privately with two
//! accessors — [`GlobalState::apply`] for mutations and
//! [`GlobalState::snapshot`] for reads — so no tracked query ever runs on the
//! owner's handle and every read runs on a pool [`Snapshot`]. Everything
//! else here (sessions, open documents, per-root diagnostics fences, tail
//! deadlines) is plain owner-only data: no locks, nothing to poison.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_db::{ProjectDatabase, SourceRootSpec};
use lsp_types::Url;
use parking_lot::Mutex;

use crate::{
    diagnostics,
    discovery::{LayoutProblem, LoadedRoot, ProjectFs},
    error::LspError,
    executor::{Executor, Executors, ReadOutcome},
    lsp_ingress::{IngressLimits, IngressScheduler, LifecycleState, SessionId},
    macros::{CancelOnDrop, MacroExpander, ProjectCopy},
    mutation::SourceMutation,
    paths,
    position_codec::PositionEncoding,
    roots::{RootEntry, RootsView},
    snapshot::{RequestCx, Snapshot},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) struct SourceRevision(pub(crate) u64);

impl std::fmt::Display for SourceRevision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "r{}", self.0)
    }
}

pub(crate) const DIAGNOSTICS_DEBOUNCE: Duration = Duration::from_millis(150);

/// An editor buffer whose text is authoritative over disk.
///
/// The owner keeps the buffer text itself (not just a pointer into the
/// database): a root that is removed and re-added underneath an open
/// document — a provisional single-file root merging into its discovered
/// project — parks the database's copy, and the overlay must survive that
/// to be re-applied. Cheap to share: snapshots hold the map by `Arc`.
#[derive(Debug, Clone)]
pub(crate) struct OpenDocument {
    pub(crate) uri: Url,
    pub(crate) version: Option<i32>,
    pub(crate) session: SessionId,
    pub(crate) text: Arc<str>,
}

pub(crate) type OpenDocuments = HashMap<PathBuf, OpenDocument>;

pub(crate) enum CloseOverlayOutcome {
    /// The session did not have this document open.
    NotOpen,
    /// Another session still has this document open; `Some(doc)` means `doc`
    /// was promoted to become the active overlay and must be written to the DB.
    Survived(Option<OpenDocument>),
    /// No session has this document open anymore.
    LastClosed,
}

/// Multi-session open-document overlays, owned exclusively by the owner thread.
///
/// Tracks every session's open buffer for a canonical database path while
/// keeping `active: Arc<OpenDocuments>` ready to clone into read [`Snapshot`]s.
/// When the active owner closes a buffer or terminates, the newest surviving
/// session's overlay is promoted directly without synthesizing a
/// `textDocument/didOpen` notification.
#[derive(Debug, Default)]
struct OverlayStore {
    active: Arc<OpenDocuments>,
    per_session: HashMap<PathBuf, BTreeMap<SessionId, OpenDocument>>,
}

impl OverlayStore {
    fn active(&self) -> &Arc<OpenDocuments> {
        &self.active
    }

    fn get(&self, path: &Path) -> Option<&OpenDocument> {
        self.active.get(path)
    }

    fn get_for_session(&self, path: &Path, session: SessionId) -> Option<&OpenDocument> {
        self.per_session
            .get(path)
            .and_then(|sessions| sessions.get(&session))
    }

    fn contains_key(&self, path: &Path) -> bool {
        self.active.contains_key(path)
    }

    fn open(&mut self, path: PathBuf, doc: OpenDocument) {
        self.per_session
            .entry(path.clone())
            .or_default()
            .insert(doc.session, doc.clone());
        Arc::make_mut(&mut self.active).insert(path, doc);
    }

    fn update_for_session(
        &mut self,
        path: &Path,
        session: SessionId,
        text: Arc<str>,
        version: Option<i32>,
    ) {
        if let Some(doc) = self
            .per_session
            .get_mut(path)
            .and_then(|sessions| sessions.get_mut(&session))
        {
            doc.version = version;
            doc.text = text;
            let updated = doc.clone();
            Arc::make_mut(&mut self.active).insert(path.to_path_buf(), updated);
        }
    }

    fn update_active(&mut self, path: &Path, text: Arc<str>, version: Option<i32>) {
        if let Some(doc) = Arc::make_mut(&mut self.active).get_mut(path) {
            doc.version = version;
            doc.text = Arc::clone(&text);
            let owner = doc.session;
            if let Some(session_doc) = self
                .per_session
                .get_mut(path)
                .and_then(|sessions| sessions.get_mut(&owner))
            {
                session_doc.version = version;
                session_doc.text = text;
            }
        }
    }

    fn close_for_session(&mut self, path: &Path, session: SessionId) -> CloseOverlayOutcome {
        let Some(sessions) = self.per_session.get_mut(path) else {
            return CloseOverlayOutcome::NotOpen;
        };
        if sessions.remove(&session).is_none() {
            return CloseOverlayOutcome::NotOpen;
        }
        if sessions.is_empty() {
            self.per_session.remove(path);
            return CloseOverlayOutcome::LastClosed;
        }
        if self
            .active
            .get(path)
            .is_some_and(|active| active.session == session)
        {
            let survivor = sessions
                .iter()
                .next_back()
                .expect("non-empty sessions map")
                .1
                .clone();
            Arc::make_mut(&mut self.active).insert(path.to_path_buf(), survivor.clone());
            CloseOverlayOutcome::Survived(Some(survivor))
        } else {
            CloseOverlayOutcome::Survived(None)
        }
    }

    fn close_all_for_session(
        &mut self,
        session: SessionId,
    ) -> (Vec<(PathBuf, OpenDocument)>, Vec<PathBuf>) {
        let paths: Vec<PathBuf> = self
            .per_session
            .iter()
            .filter(|(_, sessions)| sessions.contains_key(&session))
            .map(|(path, _)| path.clone())
            .collect();
        let mut promoted = Vec::new();
        let mut closed = Vec::new();
        for path in paths {
            match self.close_for_session(&path, session) {
                CloseOverlayOutcome::Survived(Some(survivor)) => promoted.push((path, survivor)),
                CloseOverlayOutcome::LastClosed => closed.push(path),
                CloseOverlayOutcome::Survived(None) | CloseOverlayOutcome::NotOpen => {}
            }
        }
        (promoted, closed)
    }

    fn remove_path(&mut self, path: &Path) -> bool {
        self.per_session.remove(path);
        Arc::make_mut(&mut self.active).remove(path).is_some()
    }

    fn relocate(&mut self, from: &Path, to: PathBuf) {
        if let Some(doc) = Arc::make_mut(&mut self.active).remove(from) {
            Arc::make_mut(&mut self.active).insert(to.clone(), doc);
        }
        if let Some(sessions) = self.per_session.remove(from) {
            self.per_session.insert(to, sessions);
        }
    }
}

pub(crate) trait ClientSender: Send + Sync {
    fn send_notification(&self, method: &str, params: serde_json::Value) -> Result<(), LspError>;
}

pub(crate) struct SessionState {
    pub(crate) sender: Arc<dyn ClientSender>,
    pub(crate) encoding: Option<PositionEncoding>,
    pub(crate) snippet_support: bool,
    pub(crate) workspace_folders: Vec<PathBuf>,
    /// Semantic-token delta baselines, keyed by database path.
    ///
    /// `Arc`-shared so a snapshot carries an immutable view of what this
    /// session was last served (the owner writes through `Arc::make_mut`);
    /// there is no lock, and the owner records a new baseline *before* the
    /// response carrying its result id leaves.
    pub(crate) semantic_tokens: Arc<HashMap<PathBuf, TokenBaseline>>,
}

pub(crate) struct BaselineCommit {
    pub path: PathBuf,
    pub baseline: TokenBaseline,
}

#[derive(Debug, Clone)]
pub(crate) struct TokenBaseline {
    pub result_id: SourceRevision,
    pub tokens: Arc<[lsp_types::SemanticToken]>,
}

/// What the last admitted publication said for one file, for change
/// detection: a hash of the text the spans were converted against, and the
/// diagnostics themselves. Positions are text-dependent, so a text change
/// alone forces a resend even when the diagnostic set is identical.
#[derive(Debug)]
pub(crate) struct PublishedFile {
    pub text_hash: u64,
    pub diagnostics: Vec<baml_db::baml_compiler_diagnostics::Diagnostic>,
}

pub(crate) fn published_text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Per-root publication fence.
///
/// A computed candidate carries the revision it saw; the owner admits it
/// only if no newer mutation touched the root since. Because every mutation
/// re-arms the debounce timer, a discarded candidate is always followed by
/// a fresh one, so nothing is lost.
#[derive(Debug, Default)]
pub(crate) struct DiagnosticsFence {
    dirty: Option<SourceRevision>,
    last_published: HashMap<PathBuf, PublishedFile>,
}

impl DiagnosticsFence {
    pub(crate) fn mark_dirty(&mut self, revision: SourceRevision) {
        self.dirty = Some(self.dirty.map_or(revision, |d| d.max(revision)));
    }

    pub(crate) fn admit(&mut self, candidate: SourceRevision, current: SourceRevision) -> bool {
        if candidate < current {
            return false;
        }
        if let Some(dirty) = self.dirty {
            if candidate < dirty {
                return false;
            }
            self.dirty = None;
        }
        true
    }

    pub(crate) fn is_unchanged(
        &self,
        path: &Path,
        text_hash: u64,
        diagnostics: &[baml_db::baml_compiler_diagnostics::Diagnostic],
    ) -> bool {
        self.last_published.get(path).is_some_and(|previous| {
            previous.text_hash == text_hash && previous.diagnostics == diagnostics
        })
    }

    pub(crate) fn record_publication(
        &mut self,
        current: HashMap<PathBuf, PublishedFile>,
    ) -> Vec<PathBuf> {
        let vanished = self
            .last_published
            .keys()
            .filter(|path| !current.contains_key(*path))
            .cloned()
            .collect();
        self.last_published = current;
        vanished
    }

    pub(crate) fn last_published(&self) -> &HashMap<PathBuf, PublishedFile> {
        &self.last_published
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.dirty.is_some()
    }
}

#[derive(Debug, Default)]
pub(crate) struct RootState {
    pub fence: DiagnosticsFence,
    pub last_mutated: SourceRevision,
    pub diagnostics_due: Option<Instant>,
    pub diagnostics_in_flight: bool,
    /// The running diagnostics job, until an edit makes it useless.
    pub(crate) diagnostics_pass: Option<CancelOnDrop>,
    /// Sessions that have received the fence's `last_published` state. A
    /// session outside this set gets a full publication (every file), one
    /// inside it only the files that changed.
    pub(crate) published_sessions: HashSet<SessionId>,
}

/// One computed pass over a workspace root, produced on a snapshot.
///
/// Fully owned: publication converts it with each session's position codec
/// and never touches the database, so it carries the text of every file a
/// span can point into.
#[derive(Debug)]
pub(crate) struct DiagnosticCandidate {
    pub root: SourceRoot,
    pub revision: SourceRevision,
    pub files: Vec<CandidateFile>,
    pub referenced: Vec<ReferencedFile>,
}

#[derive(Debug)]
pub(crate) struct CandidateFile {
    pub file_id: baml_base::FileId,
    pub path: PathBuf,
    pub text: Arc<str>,
    pub diagnostics: Vec<baml_db::baml_compiler_diagnostics::Diagnostic>,
}

#[derive(Debug)]
pub(crate) struct ReferencedFile {
    pub file_id: baml_base::FileId,
    pub path: PathBuf,
    pub text: Arc<str>,
}

pub(crate) type Responder = Box<dyn FnOnce(Result<serde_json::Value, LspError>) + Send + 'static>;

/// What a diagnostics job found.
#[derive(Debug)]
pub(crate) enum DiagnosticsPass {
    Done(DiagnosticCandidate),
    /// The root uses macros, which a second job runs without a snapshot.
    RunMacros(ProjectCopy),
}

pub(crate) enum OwnerEvent {
    RequestDone {
        respond: Responder,
        outcome: ReadOutcome<serde_json::Value>,
    },
    DiagnosticsDue {
        root: SourceRoot,
    },
    DiagnosticsResult {
        root: SourceRoot,
        outcome: ReadOutcome<DiagnosticsPass>,
    },
    RootsLoaded {
        folder: PathBuf,
        run: u64,
        roots: Vec<LoadedRoot>,
        problems: Vec<LayoutProblem>,
        missing: BTreeSet<PathBuf>,
    },
    FilesReloaded {
        files: Vec<(PathBuf, Option<String>)>,
    },
    Call(Box<dyn FnOnce(&mut GlobalState) + Send + 'static>),
}

/// A `Send + Sync` handle for posting [`OwnerEvent`]s to the owner thread.
///
/// The only thing a pool job or a host may hold that reaches the owner: it
/// can post, never wait, so no job can deadlock the owner's `set_*`.
#[derive(Clone)]
pub(crate) struct OwnerHandle {
    tx: crossbeam_channel::Sender<OwnerEvent>,
}

impl OwnerHandle {
    pub(crate) fn post(&self, event: OwnerEvent) {
        if self.tx.send(event).is_err() {
            tracing::debug!("owner loop has stopped; dropping event");
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Applied {
    pub revision: SourceRevision,
    pub touched: Vec<SourceRoot>,
    pub cleared: Vec<PathBuf>,
    pub rejected: Vec<(SourceMutation, LspError)>,
    pub unlinked: Vec<String>,
    pub skipped: Vec<String>,
    pub roots_changed: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Folder {
    of_host: bool,
    is_provisional_root: bool,
    run: Option<u64>,
    pub(crate) found: Option<Found>,
}

impl Folder {
    pub(crate) fn is_running(&self) -> bool {
        self.run.is_some()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Found {
    pub(crate) roots: HashSet<PathBuf>,
    pub(crate) problems: Vec<LayoutProblem>,
    pub(crate) missing: BTreeSet<PathBuf>,
}

pub(crate) struct GlobalState {
    db: ProjectDatabase,
    revision: SourceRevision,
    roots: Arc<RootsView>,
    stdlib_dir: Option<PathBuf>,
    overlays: OverlayStore,
    root_state: HashMap<SourceRoot, RootState>,
    folders: BTreeMap<PathBuf, Folder>,
    discoveries: u64,
    pub(crate) problem_manifests: BTreeSet<PathBuf>,
    sessions: HashMap<SessionId, SessionState>,
    scheduler: Arc<Mutex<IngressScheduler>>,
    executors: Executors,
    fs: Arc<dyn ProjectFs>,
    /// Runs macros. Without it each `#[...]` is an error that says so.
    macros: Option<MacroExpander>,
    handle: OwnerHandle,
    events: crossbeam_channel::Receiver<OwnerEvent>,
}

impl GlobalState {
    #[cfg(test)]
    pub(crate) fn new(executors: Executors, stdlib_dir: Option<PathBuf>) -> Self {
        Self::with_fs(executors, stdlib_dir, Arc::new(crate::discovery::NoFs))
    }

    pub(crate) fn with_fs(
        executors: Executors,
        stdlib_dir: Option<PathBuf>,
        fs: Arc<dyn ProjectFs>,
    ) -> Self {
        let scheduler = Arc::new(Mutex::new(
            IngressScheduler::new(IngressLimits::runtime_default())
                .expect("default ingress limits are valid"),
        ));
        Self::with_fs_and_scheduler(executors, stdlib_dir, fs, scheduler)
    }

    pub(crate) fn with_fs_and_scheduler(
        executors: Executors,
        stdlib_dir: Option<PathBuf>,
        fs: Arc<dyn ProjectFs>,
        scheduler: Arc<Mutex<IngressScheduler>>,
    ) -> Self {
        let (tx, events) = crossbeam_channel::unbounded();
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut state = Self {
            db,
            revision: SourceRevision(0),
            roots: Arc::default(),
            stdlib_dir: stdlib_dir.map(|dir| paths::canonical_physical_path(&dir)),
            overlays: OverlayStore::default(),
            root_state: HashMap::new(),
            folders: BTreeMap::new(),
            discoveries: 0,
            problem_manifests: BTreeSet::new(),
            sessions: HashMap::new(),
            scheduler,
            executors,
            fs,
            macros: None,
            handle: OwnerHandle { tx },
            events,
        };
        state.rebuild_roots_view();
        state
    }

    pub(crate) fn scheduler(&self) -> Arc<Mutex<IngressScheduler>> {
        Arc::clone(&self.scheduler)
    }

    pub(crate) fn set_stdlib_dir(&mut self, stdlib_dir: Option<PathBuf>) {
        self.stdlib_dir = stdlib_dir.map(|dir| paths::canonical_physical_path(&dir));
        self.rebuild_roots_view();
    }

    /// Run macros with `expander` before a package that uses them is checked.
    pub(crate) fn set_macro_expander(&mut self, expander: MacroExpander) {
        self.macros = Some(expander);
    }

    pub(crate) fn macro_expander(&self) -> Option<&MacroExpander> {
        self.macros.as_ref()
    }

    pub(crate) fn fs(&self) -> &Arc<dyn ProjectFs> {
        &self.fs
    }

    pub(crate) fn snapshot(&self, cx: RequestCx) -> Snapshot {
        Snapshot::mint(
            &self.db,
            self.revision,
            Arc::clone(&self.roots),
            Arc::clone(self.overlays.active()),
            cx,
        )
    }

    pub(crate) fn request_cx(&self, session: SessionId) -> Result<RequestCx, LspError> {
        let state = self.session(session)?;
        let encoding = state
            .encoding
            .ok_or_else(|| LspError::ServerNotInitialized("initialize has not run".into()))?;
        Ok(RequestCx {
            encoding,
            token_baselines: Arc::clone(&state.semantic_tokens),
            snippet_support: state.snippet_support,
        })
    }

    pub(crate) fn request_executor(&self) -> &dyn Executor {
        self.executors.requests.as_ref()
    }

    pub(crate) fn diagnostics_executor(&self) -> &dyn Executor {
        self.executors.diagnostics.as_ref()
    }

    /// The lane for diagnostics that run macros. Jobs here never hold a snapshot.
    pub(crate) fn macros_executor(&self) -> &dyn Executor {
        self.executors.macros.as_ref()
    }

    pub(crate) fn io_executor(&self) -> &dyn Executor {
        self.executors.io.as_ref()
    }

    pub(crate) fn handle(&self) -> OwnerHandle {
        self.handle.clone()
    }

    pub(crate) fn events(&self) -> &crossbeam_channel::Receiver<OwnerEvent> {
        &self.events
    }

    pub(crate) fn roots(&self) -> &Arc<RootsView> {
        &self.roots
    }

    pub(crate) fn open_documents(&self) -> &OpenDocuments {
        self.overlays.active()
    }

    pub(crate) fn open_document(&self, path: &Path) -> Option<&OpenDocument> {
        self.overlays.get(path)
    }

    pub(crate) fn open_document_for_session(
        &self,
        path: &Path,
        session: SessionId,
    ) -> Option<&OpenDocument> {
        self.overlays.get_for_session(path, session)
    }

    /// Input reads on the owner are fine (no tracked query runs).
    pub(crate) fn file_text(&self, path: &Path) -> Option<String> {
        self.db
            .get_file(path)
            .map(|file| file.text(&self.db).clone())
    }

    pub(crate) fn open_session(&mut self, id: SessionId, sender: Arc<dyn ClientSender>) {
        self.sessions.insert(
            id,
            SessionState {
                sender,
                encoding: None,
                snippet_support: false,
                workspace_folders: Vec::new(),
                semantic_tokens: Arc::new(HashMap::new()),
            },
        );
    }

    /// Tear down a session on the owner thread. Idempotent: a second call for
    /// an already-closed session is a no-op.
    pub(crate) fn close_session(&mut self, id: SessionId) -> Vec<PathBuf> {
        if self.sessions.remove(&id).is_none() {
            return Vec::new();
        }
        for root_state in self.root_state.values_mut() {
            root_state.published_sessions.remove(&id);
        }
        let (promoted, closed) = self.overlays.close_all_for_session(id);
        if !promoted.is_empty() {
            let mut batch = Vec::with_capacity(promoted.len());
            for (path, survivor) in promoted {
                self.evict_token_baselines(&path);
                batch.push(SourceMutation::SetOverlay {
                    path,
                    text: survivor.text.to_string(),
                    version: survivor.version,
                });
            }
            let applied = self.apply(batch);
            for (mutation, error) in &applied.rejected {
                tracing::warn!(session = id.get(), %mutation, %error, "restoring surviving overlay");
            }
        }
        for path in &closed {
            self.evict_token_baselines(path);
            self.close_document(path);
        }
        self.release_roots("session closed");
        self.follow_open_documents();
        closed
    }

    pub(crate) fn initialized_sessions(&self) -> Vec<SessionId> {
        let scheduler = self.scheduler.lock();
        self.sessions
            .keys()
            .copied()
            .filter(|&id| scheduler.lifecycle(id) == Some(LifecycleState::Initialized))
            .collect()
    }

    pub(crate) fn notify_all(&self, method: &str, params: &serde_json::Value) {
        for id in self.initialized_sessions() {
            if let Ok(session) = self.session(id)
                && let Err(error) = session.sender.send_notification(method, params.clone())
            {
                tracing::warn!(?id, method, %error, "notification not delivered");
            }
        }
    }

    pub(crate) fn session(&self, id: SessionId) -> Result<&SessionState, LspError> {
        self.sessions
            .get(&id)
            .ok_or_else(|| LspError::Internal(format!("unknown session {id:?}")))
    }

    pub(crate) fn store_token_baseline(
        &mut self,
        session: SessionId,
        path: PathBuf,
        baseline: TokenBaseline,
    ) {
        if let Ok(state) = self.session_mut(session) {
            Arc::make_mut(&mut state.semantic_tokens).insert(path, baseline);
        }
    }

    pub(crate) fn evict_token_baselines(&mut self, path: &Path) {
        for state in self.sessions.values_mut() {
            if state.semantic_tokens.contains_key(path) {
                Arc::make_mut(&mut state.semantic_tokens).remove(path);
            }
        }
    }

    pub(crate) fn session_mut(&mut self, id: SessionId) -> Result<&mut SessionState, LspError> {
        self.sessions
            .get_mut(&id)
            .ok_or_else(|| LspError::Internal(format!("unknown session {id:?}")))
    }

    pub(crate) fn track_open_document(&mut self, path: PathBuf, doc: OpenDocument) {
        self.overlays.open(path, doc);
    }

    pub(crate) fn update_session_overlay(
        &mut self,
        path: &Path,
        session: SessionId,
        text: Arc<str>,
        version: Option<i32>,
    ) {
        self.overlays
            .update_for_session(path, session, text, version);
    }

    pub(crate) fn close_overlay_for_session(
        &mut self,
        path: &Path,
        session: SessionId,
    ) -> CloseOverlayOutcome {
        self.overlays.close_for_session(path, session)
    }

    /// Key every open document by what its URI names now. A new package can
    /// change that: a document opened through a link is the link's target until
    /// the package that holds the link is known, and then a file of it. In a
    /// package that stays, the file it was before is read from disk again.
    fn relocate_open_documents(&mut self) {
        let moved: Vec<(PathBuf, PathBuf)> = self
            .overlays
            .active()
            .iter()
            .filter_map(|(path, doc)| {
                let now = paths::canonical_document_path(&self.roots, &doc.uri).ok()?;
                (now != *path && !self.overlays.contains_key(&now)).then(|| (path.clone(), now))
            })
            .collect();
        for (before, now) in &moved {
            self.overlays.relocate(before, now.clone());
            self.evict_token_baselines(before);
        }
        let stays = |path: &PathBuf| {
            self.roots
                .root_for_path(path)
                .is_some_and(|entry| !self.is_provisional_root(&entry.path))
        };
        self.spawn_reload(
            moved
                .into_iter()
                .map(|(before, _)| before)
                .filter(stays)
                .collect(),
        );
    }

    pub(crate) fn open_documents_under<'a>(
        &'a self,
        root_path: &'a Path,
    ) -> impl Iterator<Item = (&'a Path, &'a OpenDocument)> + 'a {
        self.overlays
            .active()
            .iter()
            .filter(move |(path, _)| path.starts_with(root_path))
            .map(|(path, doc)| (path.as_path(), doc))
    }

    pub(crate) fn mark_provisional_root(&mut self, path: PathBuf) {
        self.folders.entry(path).or_default().is_provisional_root = true;
    }

    pub(crate) fn unmark_provisional_root(&mut self, path: &Path) {
        if let Some(folder) = self.folders.get_mut(path) {
            folder.is_provisional_root = false;
        }
    }

    pub(crate) fn is_provisional_root(&self, path: &Path) -> bool {
        self.folders
            .get(path)
            .is_some_and(|folder| folder.is_provisional_root)
    }

    pub(crate) fn provisional_roots(&self) -> impl Iterator<Item = &Path> + '_ {
        self.folders
            .iter()
            .filter(|(_, folder)| folder.is_provisional_root)
            .map(|(path, _)| path.as_path())
    }

    pub(crate) fn add_host_folder(&mut self, folder: &Path) {
        let folder = paths::canonical_physical_path(folder);
        let record = self.folders.entry(folder.clone()).or_default();
        if std::mem::replace(&mut record.of_host, true) {
            return;
        }
        tracing::info!(path = %folder.display(), "discovering host folder");
        self.spawn_discovery(folder);
    }

    pub(crate) fn start_discovery(&mut self, folder: &Path) -> u64 {
        self.discoveries += 1;
        let record = self.folders.entry(folder.to_path_buf()).or_default();
        record.run = Some(self.discoveries);
        self.discoveries
    }

    pub(crate) fn finish_discovery(&mut self, folder: &Path, run: u64) -> bool {
        self.folders
            .get_mut(folder)
            .is_some_and(|record| record.run.take_if(|latest| *latest == run).is_some())
    }

    pub(crate) fn set_found(&mut self, folder: PathBuf, found: Found) -> Option<Found> {
        self.folders.entry(folder).or_default().found.replace(found)
    }

    pub(crate) fn live_folders<'a>(
        &'a self,
        closing: Option<&'a Path>,
    ) -> impl Iterator<Item = (&'a PathBuf, &'a Folder)> + 'a {
        self.folders
            .iter()
            .filter(move |(path, _)| self.folder_is_live(path, closing))
    }

    fn roots_of_live_folders(&self, closing: Option<&Path>) -> HashSet<PathBuf> {
        self.live_folders(closing)
            .filter_map(|(_, folder)| folder.found.as_ref())
            .flat_map(|found| found.roots.iter().cloned())
            .collect()
    }

    pub(crate) fn drop_dead_folders(&mut self) {
        let live: BTreeSet<PathBuf> = self
            .live_folders(None)
            .map(|(path, _)| path.clone())
            .collect();
        self.folders.retain(|path, _| live.contains(path));
    }

    pub(crate) fn folder_is_live(&self, folder: &Path, closing: Option<&Path>) -> bool {
        self.folders
            .get(folder)
            .is_some_and(|record| record.of_host)
            || self
                .sessions
                .values()
                .any(|session| session.workspace_folders.iter().any(|live| live == folder))
            || self
                .overlays
                .active()
                .keys()
                .filter(|open| Some(open.as_path()) != closing)
                .any(|open| {
                    open.parent() == Some(folder)
                        || (self.is_provisional_root(folder) && open.starts_with(folder))
                })
    }

    /// The `Workspace` roots that have no reason to be served once `closing`
    /// (a document about to close, if any) is no longer open. A root is kept
    /// by an open document under it, by a live folder that led to it, and by
    /// a kept root that depends on it. A provisional root exists only for its
    /// documents.
    pub(crate) fn unretained_roots(&self, closing: Option<&Path>) -> Vec<PathBuf> {
        let live = self.roots_of_live_folders(closing);
        let mut kept: HashSet<SourceRoot> = HashSet::new();
        let mut pending: Vec<SourceRoot> = self
            .roots
            .workspace_roots()
            .filter(|entry| {
                self.open_documents_under(&entry.path)
                    .any(|(open, _)| Some(open) != closing)
                    || (!self.is_provisional_root(&entry.path) && live.contains(&entry.path))
            })
            .map(|entry| entry.root)
            .collect();
        while let Some(root) = pending.pop() {
            if kept.insert(root) {
                pending.extend(root.dependencies(&self.db).iter().map(|edge| edge.root));
            }
        }
        self.roots
            .workspace_roots()
            .filter(|entry| !kept.contains(&entry.root))
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// A project that only its open documents keep is discovered from their
    /// folders, so that a change to its manifest is still seen.
    pub(crate) fn follow_open_documents(&mut self) {
        let followed = self.roots_of_live_folders(None);
        let folders: BTreeSet<PathBuf> = self
            .overlays
            .active()
            .keys()
            .filter(|path| {
                self.roots.root_for_path(path).is_some_and(|entry| {
                    !followed.contains(&entry.path) && !self.is_provisional_root(&entry.path)
                })
            })
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .filter(|folder| {
                self.folders
                    .get(folder)
                    .is_none_or(|record| !record.is_running())
            })
            .collect();
        for folder in folders {
            self.spawn_discovery(folder);
        }
    }

    pub(crate) fn root_state(&self, root: SourceRoot) -> Option<&RootState> {
        self.root_state.get(&root)
    }

    pub(crate) fn root_state_mut(&mut self, root: SourceRoot) -> Option<&mut RootState> {
        self.root_state.get_mut(&root)
    }

    /// Apply a batch on the owner thread. Bumps the revision once, marks
    /// touched workspace roots dirty, re-arms their diagnostics debounce,
    /// and clears the publications of removed roots. An empty batch is a
    /// no-op (no revision bump).
    ///
    /// Salsa's `set_*` blocks until every live [`Snapshot`] unwinds.
    pub(crate) fn apply(&mut self, batch: Vec<SourceMutation>) -> Applied {
        if batch.is_empty() {
            return Applied {
                revision: self.revision,
                ..Applied::default()
            };
        }
        let started = Instant::now();
        let mut applied = Applied::default();
        let mut touched: HashSet<SourceRoot> = HashSet::new();

        let mut declared: Vec<(SourceRoot, Vec<(Name, PathBuf)>)> = Vec::new();
        for mutation in batch {
            match self.apply_one(&mutation, &mut applied) {
                Ok(roots) => {
                    if let SourceMutation::UpsertRoot { spec, .. } = mutation {
                        declared
                            .extend(roots.iter().map(|root| (*root, spec.dependencies.clone())));
                    }
                    touched.extend(roots);
                }
                Err(error) => applied.rejected.push((mutation, error)),
            }
        }
        applied.unlinked = self.link(declared);
        self.add_dependents(&mut touched);

        if applied.roots_changed {
            self.rebuild_roots_view();
        }
        self.revision = SourceRevision(self.revision.0 + 1);
        applied.revision = self.revision;
        applied.touched = touched.into_iter().collect();

        for &root in &applied.touched {
            if let Some(state) = self.root_state.get_mut(&root) {
                state.last_mutated = self.revision;
                state.diagnostics_pass = None;
                state.fence.mark_dirty(self.revision);
                state.diagnostics_due = Some(Instant::now() + DIAGNOSTICS_DEBOUNCE);
            }
        }
        let shared_touched = applied
            .touched
            .iter()
            .any(|root| root.kind(&self.db) != SourceRootKind::Workspace);
        if shared_touched {
            let revision = self.revision;
            for state in self.root_state.values_mut() {
                state.last_mutated = revision;
                state.diagnostics_pass = None;
                state.fence.mark_dirty(revision);
                state.diagnostics_due = Some(Instant::now() + DIAGNOSTICS_DEBOUNCE);
            }
        }

        let waited = started.elapsed();
        if waited > Duration::from_millis(50) {
            tracing::info!(
                "apply blocked {}ms waiting for in-flight snapshots",
                waited.as_millis()
            );
        }
        diagnostics::publish_cleared(self, &applied.cleared);
        applied
    }

    fn link(&mut self, declared: Vec<(SourceRoot, Vec<(Name, PathBuf)>)>) -> Vec<String> {
        let edges = declared
            .into_iter()
            .map(|(root, dependencies)| {
                let edges = dependencies
                    .into_iter()
                    .filter_map(|(name, path)| {
                        let path = baml_db::canonicalize_lossy(&path);
                        let target = self.db.source_root_for_path(&path)?;
                        (self.db.root_directory(target) == path)
                            .then_some(Dependency { name, root: target })
                    })
                    .collect();
                (root, edges)
            })
            .collect();
        self.db
            .replace_dependencies(edges)
            .into_iter()
            .map(|(root, error)| format!("{}: {error}", self.db.root_directory(root).display()))
            .collect()
    }

    fn add_dependents(&self, touched: &mut HashSet<SourceRoot>) {
        loop {
            let before = touched.len();
            for root in self.root_state.keys() {
                if root
                    .dependencies(&self.db)
                    .iter()
                    .any(|edge| touched.contains(&edge.root))
                {
                    touched.insert(*root);
                }
            }
            if touched.len() == before {
                return;
            }
        }
    }

    fn apply_one(
        &mut self,
        mutation: &SourceMutation,
        applied: &mut Applied,
    ) -> Result<Vec<SourceRoot>, LspError> {
        match mutation {
            SourceMutation::UpsertRoot { spec, files } => {
                let root_path = baml_db::canonicalize_lossy(&spec.path);
                let root = match self.db.source_root_for_path(&root_path) {
                    Some(existing) if self.db.root_directory(existing) == root_path => existing,
                    _ => {
                        let root = self
                            .db
                            .add_source_root(SourceRootSpec {
                                path: root_path.clone(),
                                kind: spec.kind,
                                self_name: spec.self_name.clone(),
                                interface: None,
                                dependencies: Vec::new(),
                                claim: spec.claim.clone(),
                            })
                            .map_err(|e| LspError::RequestFailed(e.to_string()))?;
                        applied.roots_changed = true;
                        if spec.kind == SourceRootKind::Workspace {
                            self.root_state.entry(root).or_default();
                        }
                        self.rebuild_roots_view();
                        self.relocate_open_documents();
                        root
                    }
                };
                if spec.self_name != root.self_name(&self.db) {
                    self.db.set_self_name(root, spec.self_name.clone());
                    applied.roots_changed = true;
                }
                self.db.set_package_claim(root, spec.claim.clone());
                // Open overlays are authoritative over the disk text. A
                // BTreeMap keeps the root's file order deterministic (path
                // order — the same order CLI discovery loads), so the emitted
                // program layout cannot vary run to run. A document in a root
                // further in belongs to that one.
                let open_documents = Arc::clone(self.overlays.active());
                let mut merged: BTreeMap<PathBuf, &str> = files
                    .iter()
                    .map(|(path, text)| {
                        let path = baml_db::locate_under(path, |path| path == root_path);
                        (path, text.as_str())
                    })
                    .collect();
                for (path, doc) in open_documents
                    .iter()
                    .filter(|(path, _)| self.db.source_root_for_path(path) == Some(root))
                {
                    merged.insert(path.clone(), &doc.text);
                }
                let mut refused: Vec<PathBuf> = Vec::new();
                merged.retain(|path, _| {
                    let within = path.strip_prefix(&root_path).unwrap_or(path);
                    match baml_base::SourcePath::from_relative(within) {
                        Ok(_) => true,
                        Err(error) => {
                            applied
                                .skipped
                                .push(format!("{} was not loaded: {error}", path.display()));
                            refused.push(path.clone());
                            false
                        }
                    }
                });
                self.db
                    .set_root_files(
                        root,
                        merged.iter().map(|(path, text)| (path.as_path(), *text)),
                    )
                    .map_err(|error| LspError::RequestFailed(error.to_string()))?;
                for path in refused {
                    if self.overlays.remove_path(&path) {
                        self.evict_token_baselines(&path);
                    }
                }
                Ok(vec![root])
            }
            SourceMutation::RemoveRoot { path } => {
                let Some(root) = self.db.source_root_for_path(path) else {
                    return Ok(Vec::new());
                };
                if self.db.root_directory(root) != path {
                    return Ok(Vec::new());
                }
                if let Some(state) = self.root_state.remove(&root) {
                    applied
                        .cleared
                        .extend(state.fence.last_published().keys().cloned());
                }
                self.unmark_provisional_root(path);
                self.db.remove_source_root(root);
                applied.roots_changed = true;
                Ok(Vec::new())
            }
            SourceMutation::SetOverlay {
                path,
                text,
                version,
            } => {
                let root = self
                    .db
                    .source_root_for_path(path)
                    .ok_or_else(|| LspError::NoRootForPath(path.clone()))?;
                self.db
                    .add_or_update_file_in(root, path, text)
                    .map_err(|error| LspError::InvalidPath {
                        path: path.clone(),
                        message: error.to_string(),
                    })?;
                self.overlays
                    .update_active(path, Arc::from(text.as_str()), *version);
                Ok(vec![root])
            }
            SourceMutation::SetDisk { path, text } => {
                if self.overlays.contains_key(path) {
                    return Ok(Vec::new());
                }
                let root = self
                    .db
                    .source_root_for_path(path)
                    .ok_or_else(|| LspError::NoRootForPath(path.clone()))?;
                let root_path = self.db.root_directory(root);
                if path.starts_with(baml_db::project_source_root(root_path))
                    || self.is_provisional_root(root_path)
                {
                    self.db
                        .add_or_update_file_in(root, path, text)
                        .map_err(|error| LspError::InvalidPath {
                            path: path.clone(),
                            message: error.to_string(),
                        })?;
                } else {
                    self.db.remove_file(path);
                }
                Ok(vec![root])
            }
            SourceMutation::RemoveFile { path } => {
                if self.overlays.contains_key(path) {
                    return Ok(Vec::new());
                }
                let root = self.db.source_root_for_path(path);
                self.db.remove_file(path);
                Ok(root.into_iter().collect())
            }
            SourceMutation::CloseDocument { path } => {
                self.overlays.remove_path(path);
                Ok(Vec::new())
            }
        }
    }

    fn rebuild_roots_view(&mut self) {
        let entries: Vec<RootEntry> = self
            .db
            .source_roots()
            .into_iter()
            .map(|root| RootEntry {
                root,
                path: self.db.root_directory(root).to_path_buf(),
                self_name: root.self_name(&self.db),
                kind: root.kind(&self.db),
            })
            .collect();
        self.roots = RootsView::new(entries, self.stdlib_dir.clone());
    }

    /// Schedule a diagnostics pass for every root whose current published
    /// state `session` has not received (a session that initialized after
    /// the state settled would otherwise never see standing diagnostics —
    /// publication is push-on-change and per-file diffing skips unchanged
    /// files for sessions that already have them).
    pub(crate) fn schedule_publications_for(&mut self, session: SessionId) {
        let revision = self.revision;
        for root_state in self.root_state.values_mut() {
            if !root_state.published_sessions.contains(&session) {
                root_state.fence.mark_dirty(revision);
                root_state.diagnostics_due = Some(Instant::now());
            }
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.root_state
            .values()
            .filter_map(|state| state.diagnostics_due)
            .min()
    }

    pub(crate) fn on_tick(&mut self, now: Instant) {
        let due: Vec<SourceRoot> = self
            .root_state
            .iter()
            .filter(|(_, state)| state.diagnostics_due.is_some_and(|at| at <= now))
            .map(|(root, _)| *root)
            .collect();
        for root in due {
            if let Some(state) = self.root_state.get_mut(&root) {
                state.diagnostics_due = None;
            }
            self.handle.post(OwnerEvent::DiagnosticsDue { root });
        }
    }
}
