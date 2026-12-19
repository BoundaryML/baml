use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_db::{ProjectDatabase, SourceRootSpec};
use lsp_types::Url;
use web_time::Instant;

use crate::{
    diagnostics,
    discovery::{LayoutProblem, LoadedRoot, NoFs, ProjectFs},
    error::LspError,
    executor::{Executor, Executors, ReadOutcome},
    mutation::SourceMutation,
    paths,
    position_codec::PositionEncoding,
    roots::{RootEntry, RootsView},
    snapshot::{RequestCx, Snapshot},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SourceRevision(pub u64);

impl std::fmt::Display for SourceRevision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "r{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionKey(pub u64);

pub const DIAGNOSTICS_DEBOUNCE: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
pub struct OpenDocument {
    pub uri: Url,
    pub version: Option<i32>,
    pub session: SessionKey,
    pub text: Arc<str>,
}

pub type OpenDocuments = HashMap<PathBuf, OpenDocument>;

pub trait ClientSender: Send + Sync {
    fn send_notification(&self, method: &str, params: serde_json::Value) -> Result<(), LspError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLifecycle {
    Uninitialized,
    Initialized,
    ShuttingDown,
}

pub struct SessionState {
    pub sender: Arc<dyn ClientSender>,
    pub encoding: Option<PositionEncoding>,
    pub snippet_support: bool,
    pub workspace_folders: Vec<PathBuf>,
    pub lifecycle: SessionLifecycle,
    pub semantic_tokens: Arc<HashMap<PathBuf, TokenBaseline>>,
}

pub struct BaselineCommit {
    pub path: PathBuf,
    pub baseline: TokenBaseline,
}

#[derive(Debug, Clone)]
pub struct TokenBaseline {
    pub result_id: SourceRevision,
    pub tokens: Arc<Vec<lsp_types::SemanticToken>>,
}

#[derive(Debug)]
pub struct PublishedFile {
    pub text_hash: u64,
    pub diagnostics: Vec<baml_db::baml_compiler_diagnostics::Diagnostic>,
}

pub fn published_text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

#[derive(Debug, Default)]
pub struct DiagnosticsFence {
    dirty: Option<SourceRevision>,
    last_published: HashMap<PathBuf, PublishedFile>,
}

impl DiagnosticsFence {
    pub fn mark_dirty(&mut self, revision: SourceRevision) {
        self.dirty = Some(self.dirty.map_or(revision, |d| d.max(revision)));
    }

    pub fn admit(&mut self, candidate: SourceRevision, current: SourceRevision) -> bool {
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

    pub fn is_unchanged(
        &self,
        path: &Path,
        text_hash: u64,
        diagnostics: &[baml_db::baml_compiler_diagnostics::Diagnostic],
    ) -> bool {
        self.last_published.get(path).is_some_and(|previous| {
            previous.text_hash == text_hash && previous.diagnostics == diagnostics
        })
    }

    pub fn record_publication(&mut self, current: HashMap<PathBuf, PublishedFile>) -> Vec<PathBuf> {
        let vanished = self
            .last_published
            .keys()
            .filter(|path| !current.contains_key(*path))
            .cloned()
            .collect();
        self.last_published = current;
        vanished
    }

    pub fn last_published(&self) -> &HashMap<PathBuf, PublishedFile> {
        &self.last_published
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.is_some()
    }
}

#[derive(Debug, Default)]
pub struct RootState {
    pub fence: DiagnosticsFence,
    pub last_mutated: SourceRevision,
    pub diagnostics_due: Option<Instant>,
    pub diagnostics_in_flight: bool,
    pub published_sessions: HashSet<SessionKey>,
}

#[derive(Debug)]
pub struct DiagnosticCandidate {
    pub root: SourceRoot,
    pub revision: SourceRevision,
    pub files: Vec<CandidateFile>,
    pub referenced: Vec<ReferencedFile>,
}

impl DiagnosticCandidate {
    pub fn has_errors(&self) -> bool {
        self.files
            .iter()
            .flat_map(|file| &file.diagnostics)
            .any(|diagnostic| {
                matches!(
                    diagnostic.severity,
                    baml_db::baml_compiler_diagnostics::Severity::Error
                )
            })
    }
}

#[derive(Debug)]
pub struct CandidateFile {
    pub file_id: baml_base::FileId,
    pub path: PathBuf,
    pub text: Arc<str>,
    pub diagnostics: Vec<baml_db::baml_compiler_diagnostics::Diagnostic>,
}

#[derive(Debug)]
pub struct ReferencedFile {
    pub file_id: baml_base::FileId,
    pub path: PathBuf,
    pub text: Arc<str>,
}

pub type Responder = Box<dyn FnOnce(Result<serde_json::Value, LspError>) + Send + 'static>;

pub enum OwnerEvent {
    RequestDone {
        session: SessionKey,
        request_id: lsp_server::RequestId,
        respond: Responder,
        outcome: ReadOutcome<serde_json::Value>,
    },
    DiagnosticsDue {
        root: SourceRoot,
    },
    DiagnosticsResult {
        root: SourceRoot,
        outcome: ReadOutcome<DiagnosticCandidate>,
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

#[derive(Clone)]
pub struct OwnerHandle {
    tx: crossbeam_channel::Sender<OwnerEvent>,
}

impl OwnerHandle {
    pub fn post(&self, event: OwnerEvent) {
        if self.tx.send(event).is_err() {
            tracing::debug!("owner loop has stopped; dropping event");
        }
    }
}

#[derive(Debug, Default)]
pub struct Applied {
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

pub type SourceObserver = Arc<dyn Fn(&Applied) + Send + Sync>;

pub type OpenPanelHandler = Arc<dyn Fn(&crate::dispatch::OpenPanelRequest) + Send + Sync>;

pub struct GlobalState {
    db: ProjectDatabase,
    revision: SourceRevision,
    roots: Arc<RootsView>,
    stdlib_dir: Option<PathBuf>,
    open_documents: Arc<OpenDocuments>,
    root_state: HashMap<SourceRoot, RootState>,
    folders: BTreeMap<PathBuf, Folder>,
    discoveries: u64,
    pub(crate) problem_manifests: BTreeSet<PathBuf>,
    sessions: HashMap<SessionKey, SessionState>,
    live_snapshots: Arc<AtomicUsize>,
    executors: Executors,
    in_flight_reads: HashMap<(SessionKey, lsp_server::RequestId), salsa::CancellationToken>,
    fs: Arc<dyn ProjectFs>,
    source_observer: Option<SourceObserver>,
    open_panel_handler: Option<OpenPanelHandler>,
    handle: OwnerHandle,
    events: crossbeam_channel::Receiver<OwnerEvent>,
}

impl GlobalState {
    pub fn new(executors: Executors, stdlib_dir: Option<PathBuf>) -> Self {
        Self::with_fs(executors, stdlib_dir, Arc::new(NoFs))
    }

    pub fn with_fs(
        executors: Executors,
        stdlib_dir: Option<PathBuf>,
        fs: Arc<dyn ProjectFs>,
    ) -> Self {
        let (tx, events) = crossbeam_channel::unbounded();
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut state = Self {
            db,
            revision: SourceRevision(0),
            roots: Arc::default(),
            stdlib_dir: stdlib_dir.map(|dir| paths::canonical_physical_path(&dir)),
            open_documents: Arc::default(),
            root_state: HashMap::new(),
            folders: BTreeMap::new(),
            discoveries: 0,
            problem_manifests: BTreeSet::new(),
            sessions: HashMap::new(),
            live_snapshots: Arc::new(AtomicUsize::new(0)),
            executors,
            in_flight_reads: HashMap::new(),
            fs,
            source_observer: None,
            open_panel_handler: None,
            handle: OwnerHandle { tx },
            events,
        };
        state.rebuild_roots_view();
        state
    }

    pub fn set_stdlib_dir(&mut self, stdlib_dir: Option<PathBuf>) {
        self.stdlib_dir = stdlib_dir.map(|dir| paths::canonical_physical_path(&dir));
        self.rebuild_roots_view();
    }

    pub fn fs(&self) -> &Arc<dyn ProjectFs> {
        &self.fs
    }

    pub fn set_source_observer(&mut self, observer: SourceObserver) {
        self.source_observer = Some(observer);
    }

    pub fn set_open_panel_handler(&mut self, handler: OpenPanelHandler) {
        self.open_panel_handler = Some(handler);
    }

    pub fn open_panel_handler(&self) -> Option<&OpenPanelHandler> {
        self.open_panel_handler.as_ref()
    }

    pub fn snapshot(&self, cx: RequestCx) -> Snapshot {
        Snapshot::mint(
            &self.db,
            self.revision,
            Arc::clone(&self.roots),
            Arc::clone(&self.open_documents),
            cx,
            Arc::clone(&self.live_snapshots),
        )
    }

    pub fn request_cx(&self, session: SessionKey) -> Result<RequestCx, LspError> {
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

    pub fn request_executor(&self) -> &dyn Executor {
        self.executors.requests.as_ref()
    }

    pub fn diagnostics_executor(&self) -> &dyn Executor {
        self.executors.diagnostics.as_ref()
    }

    pub fn io_executor(&self) -> &dyn Executor {
        self.executors.io.as_ref()
    }

    pub fn handle(&self) -> OwnerHandle {
        self.handle.clone()
    }

    pub(crate) fn register_read(
        &mut self,
        session: SessionKey,
        request_id: lsp_server::RequestId,
        token: salsa::CancellationToken,
    ) {
        self.in_flight_reads.insert((session, request_id), token);
    }

    pub(crate) fn finish_read(&mut self, session: SessionKey, request_id: &lsp_server::RequestId) {
        self.in_flight_reads.remove(&(session, request_id.clone()));
    }

    pub fn cancel_read(&self, session: SessionKey, request_id: &lsp_server::RequestId) -> bool {
        match self.in_flight_reads.get(&(session, request_id.clone())) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    pub fn events(&self) -> &crossbeam_channel::Receiver<OwnerEvent> {
        &self.events
    }

    pub fn revision(&self) -> SourceRevision {
        self.revision
    }

    pub fn roots(&self) -> &Arc<RootsView> {
        &self.roots
    }

    pub fn open_documents(&self) -> &OpenDocuments {
        &self.open_documents
    }

    pub fn open_document(&self, path: &Path) -> Option<&OpenDocument> {
        self.open_documents.get(path)
    }

    pub fn file_text(&self, path: &Path) -> Option<String> {
        self.db
            .get_file(path)
            .map(|file| file.text(&self.db).clone())
    }

    pub fn open_session(&mut self, key: SessionKey, sender: Arc<dyn ClientSender>) {
        self.sessions.insert(
            key,
            SessionState {
                sender,
                encoding: None,
                snippet_support: false,
                workspace_folders: Vec::new(),
                lifecycle: SessionLifecycle::Uninitialized,
                semantic_tokens: Arc::new(HashMap::new()),
            },
        );
    }

    pub fn close_session(&mut self, key: SessionKey) -> Vec<PathBuf> {
        self.sessions.remove(&key);
        self.in_flight_reads.retain(|(session, _), token| {
            if *session == key {
                token.cancel();
                false
            } else {
                true
            }
        });
        for root_state in self.root_state.values_mut() {
            root_state.published_sessions.remove(&key);
        }
        let paths: Vec<PathBuf> = self
            .open_documents
            .iter()
            .filter(|(_, doc)| doc.session == key)
            .map(|(path, _)| path.clone())
            .collect();
        for path in &paths {
            self.close_document(path);
        }
        self.release_roots("session closed");
        self.follow_open_documents();
        paths
    }

    pub fn initialized_sessions(&self) -> impl Iterator<Item = (SessionKey, &SessionState)> + '_ {
        self.sessions()
            .filter(|(_, state)| state.lifecycle == SessionLifecycle::Initialized)
    }

    pub fn notify_all(&self, method: &str, params: &serde_json::Value) {
        for (key, session) in self.initialized_sessions() {
            if let Err(error) = session.sender.send_notification(method, params.clone()) {
                tracing::warn!(?key, method, %error, "notification not delivered");
            }
        }
    }

    pub fn session(&self, key: SessionKey) -> Result<&SessionState, LspError> {
        self.sessions
            .get(&key)
            .ok_or_else(|| LspError::Internal(format!("unknown session {key:?}")))
    }

    pub fn store_token_baseline(
        &mut self,
        session: SessionKey,
        path: PathBuf,
        baseline: TokenBaseline,
    ) {
        if let Ok(state) = self.session_mut(session) {
            Arc::make_mut(&mut state.semantic_tokens).insert(path, baseline);
        }
    }

    pub fn evict_token_baselines(&mut self, path: &Path) {
        for state in self.sessions.values_mut() {
            if state.semantic_tokens.contains_key(path) {
                Arc::make_mut(&mut state.semantic_tokens).remove(path);
            }
        }
    }

    pub fn session_mut(&mut self, key: SessionKey) -> Result<&mut SessionState, LspError> {
        self.sessions
            .get_mut(&key)
            .ok_or_else(|| LspError::Internal(format!("unknown session {key:?}")))
    }

    pub fn sessions(&self) -> impl Iterator<Item = (SessionKey, &SessionState)> + '_ {
        self.sessions.iter().map(|(key, state)| (*key, state))
    }

    pub fn track_open_document(&mut self, path: PathBuf, doc: OpenDocument) {
        Arc::make_mut(&mut self.open_documents).insert(path, doc);
    }

    fn relocate_open_documents(&mut self) {
        let moved: Vec<(PathBuf, PathBuf)> = self
            .open_documents
            .iter()
            .filter_map(|(path, doc)| {
                let now = paths::canonical_document_path(&self.roots, &doc.uri).ok()?;
                (now != *path && !self.open_documents.contains_key(&now))
                    .then(|| (path.clone(), now))
            })
            .collect();
        for (before, now) in &moved {
            let documents = Arc::make_mut(&mut self.open_documents);
            if let Some(doc) = documents.remove(before) {
                documents.insert(now.clone(), doc);
            }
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

    pub fn open_documents_under<'a>(
        &'a self,
        root_path: &'a Path,
    ) -> impl Iterator<Item = (&'a Path, &'a OpenDocument)> + 'a {
        self.open_documents
            .iter()
            .filter(move |(path, _)| path.starts_with(root_path))
            .map(|(path, doc)| (path.as_path(), doc))
    }

    pub fn mark_provisional_root(&mut self, path: PathBuf) {
        self.folders.entry(path).or_default().is_provisional_root = true;
    }

    pub fn unmark_provisional_root(&mut self, path: &Path) {
        if let Some(folder) = self.folders.get_mut(path) {
            folder.is_provisional_root = false;
        }
    }

    pub fn is_provisional_root(&self, path: &Path) -> bool {
        self.folders
            .get(path)
            .is_some_and(|folder| folder.is_provisional_root)
    }

    pub fn provisional_roots(&self) -> impl Iterator<Item = &Path> + '_ {
        self.folders
            .iter()
            .filter(|(_, folder)| folder.is_provisional_root)
            .map(|(path, _)| path.as_path())
    }

    pub fn add_host_folder(&mut self, folder: &Path) {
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
                .open_documents
                .keys()
                .filter(|open| Some(open.as_path()) != closing)
                .any(|open| {
                    open.parent() == Some(folder)
                        || (self.is_provisional_root(folder) && open.starts_with(folder))
                })
    }

    pub fn unretained_roots(&self, closing: Option<&Path>) -> Vec<PathBuf> {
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

    pub(crate) fn follow_open_documents(&mut self) {
        let followed = self.roots_of_live_folders(None);
        let folders: BTreeSet<PathBuf> = self
            .open_documents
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

    pub fn root_state(&self, root: SourceRoot) -> Option<&RootState> {
        self.root_state.get(&root)
    }

    pub fn root_state_mut(&mut self, root: SourceRoot) -> Option<&mut RootState> {
        self.root_state.get_mut(&root)
    }

    pub fn apply(&mut self, batch: Vec<SourceMutation>) -> Applied {
        if batch.is_empty() {
            return Applied {
                revision: self.revision,
                ..Applied::default()
            };
        }
        #[cfg(target_arch = "wasm32")]
        assert_eq!(
            self.live_snapshots
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a snapshot outlived its task across a mutation (would hang the single-threaded owner)"
        );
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
        if let Some(observer) = &self.source_observer {
            observer(&applied);
        }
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
                let open_documents = Arc::clone(&self.open_documents);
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
                    if Arc::make_mut(&mut self.open_documents)
                        .remove(&path)
                        .is_some()
                    {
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
                if let Some(doc) = Arc::make_mut(&mut self.open_documents).get_mut(path) {
                    doc.version = *version;
                    doc.text = Arc::from(text.as_str());
                }
                Ok(vec![root])
            }
            SourceMutation::SetDisk { path, text } => {
                if self.open_documents.contains_key(path) {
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
                if self.open_documents.contains_key(path) {
                    return Ok(Vec::new());
                }
                let root = self.db.source_root_for_path(path);
                self.db.remove_file(path);
                Ok(root.into_iter().collect())
            }
            SourceMutation::CloseDocument { path } => {
                Arc::make_mut(&mut self.open_documents).remove(path);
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

    pub fn schedule_publications_for(&mut self, session: SessionKey) {
        let revision = self.revision;
        for root_state in self.root_state.values_mut() {
            if !root_state.published_sessions.contains(&session) {
                root_state.fence.mark_dirty(revision);
                root_state.diagnostics_due = Some(Instant::now());
            }
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.root_state
            .values()
            .filter_map(|state| state.diagnostics_due)
            .min()
    }

    pub fn on_tick(&mut self, now: Instant) {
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
