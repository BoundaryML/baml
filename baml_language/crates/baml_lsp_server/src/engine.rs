use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use baml_compiler2_visualization::control_flow::ControlFlowGraph;
use baml_lsp::SourceRevision;
use bex_project::{BexEngine, Handle, RuntimeError};
use parking_lot::Mutex;

#[derive(Clone)]
pub struct InstalledEngine {
    pub source_revision: SourceRevision,
    pub generation: u64,
    pub engine: Arc<BexEngine>,
}

pub struct EngineCandidate {
    pub source_revision: SourceRevision,
    engine: BexEngine,
}

impl EngineCandidate {
    pub fn into_engine(self) -> BexEngine {
        self.engine
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitReceipt {
    pub source_revision: SourceRevision,
    pub generation: u64,
}

pub enum CommitOutcome {
    Committed {
        receipt: CommitReceipt,
        retired: Option<Arc<BexEngine>>,
    },
    Superseded { current_revision: SourceRevision },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PrepareRunError {
    #[error("engine is not current with the latest sources; wait for the rebuild")]
    NeedsCurrentBuild,
}

#[derive(Clone)]
pub struct RunSnapshot {
    pub generation: u64,
    pub engine: Arc<BexEngine>,
}

pub struct CollectionTicket {
    pub generation: u64,
    collection_epoch: u64,
    pub engine: Arc<BexEngine>,
    pub cancel: sys_types::CancellationToken,
}

pub struct RegistryLease {
    pub generation: u64,
    collection_epoch: u64,
    pub engine: Arc<BexEngine>,
    pub handle: Handle,
    pub cancel: sys_types::CancellationToken,
    pub expansion_gate: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RegistryLeaseError {
    #[error("engine is not current with the latest sources; wait for the rebuild")]
    NeedsCurrentBuild,
    #[error("tests have not been collected for this build yet")]
    NoRegistry,
    #[error("the project has no tests")]
    NoTests,
}

struct RuntimeState {
    installed: Option<InstalledEngine>,
    next_generation: u64,
    derived_cancel: sys_types::CancellationToken,
    collection_epoch: u64,
    registry: Option<InstalledRegistry>,
}

struct InstalledRegistry {
    generation: u64,
    collection_epoch: u64,
    handle: Option<Handle>,
    expansion_gate: Arc<tokio::sync::Mutex<()>>,
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            installed: None,
            next_generation: 1,
            derived_cancel: sys_types::CancellationToken::new(),
            collection_epoch: 0,
            registry: None,
        }
    }

    fn supersede_derived(&mut self) {
        self.derived_cancel.cancel();
        self.derived_cancel = sys_types::CancellationToken::new();
    }
}

const RETAINED_RUN_CFGS: usize = 64;

#[derive(Default)]
struct RunCfgCache {
    order: VecDeque<(u64, String)>,
    graphs: HashMap<(u64, String), Arc<ControlFlowGraph>>,
}

impl RunCfgCache {
    fn insert(&mut self, generation: u64, function_name: &str, graph: Arc<ControlFlowGraph>) {
        let key = (generation, function_name.to_string());
        if self.graphs.insert(key.clone(), graph).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > RETAINED_RUN_CFGS {
            if let Some(evicted) = self.order.pop_front() {
                self.graphs.remove(&evicted);
            }
        }
    }

    fn graph(&self, generation: u64, function_name: &str) -> Option<Arc<ControlFlowGraph>> {
        self.graphs
            .get(&(generation, function_name.to_string()))
            .cloned()
    }
}

pub struct ProjectRuntime {
    state: Mutex<RuntimeState>,
    run_cfgs: Mutex<RunCfgCache>,
}

impl Default for ProjectRuntime {
    fn default() -> Self {
        Self {
            state: Mutex::new(RuntimeState::new()),
            run_cfgs: Mutex::new(RunCfgCache::default()),
        }
    }
}

impl ProjectRuntime {
    pub fn commit_if_current(
        &self,
        candidate: EngineCandidate,
        current_revision: SourceRevision,
    ) -> CommitOutcome {
        if candidate.source_revision != current_revision {
            return CommitOutcome::Superseded { current_revision };
        }

        let engine = Arc::new(candidate.engine);

        let (receipt, retired) = {
            let mut state = self.state.lock();
            let generation = state.next_generation;
            state.next_generation += 1;
            let retired = state
                .installed
                .replace(InstalledEngine {
                    source_revision: candidate.source_revision,
                    generation,
                    engine,
                })
                .map(|installed| installed.engine);
            state.supersede_derived();
            state.collection_epoch += 1;
            state.registry = None;
            (
                CommitReceipt {
                    source_revision: candidate.source_revision,
                    generation,
                },
                retired,
            )
        };
        CommitOutcome::Committed { receipt, retired }
    }

    pub fn on_source_changed(&self) {
        self.state.lock().supersede_derived();
    }

    pub fn prepare_function_run(
        &self,
        current_revision: SourceRevision,
    ) -> Result<RunSnapshot, PrepareRunError> {
        let state = self.state.lock();
        let Some(installed) = state.installed.as_ref() else {
            return Err(PrepareRunError::NeedsCurrentBuild);
        };
        if installed.source_revision != current_revision {
            return Err(PrepareRunError::NeedsCurrentBuild);
        }
        Ok(RunSnapshot {
            generation: installed.generation,
            engine: Arc::clone(&installed.engine),
        })
    }

    pub fn engine_for_generation(&self, generation: u64) -> Option<Arc<BexEngine>> {
        let state = self.state.lock();
        state
            .installed
            .as_ref()
            .filter(|installed| installed.generation == generation)
            .map(|installed| Arc::clone(&installed.engine))
    }

    pub fn begin_test_collection(
        &self,
        current_revision: SourceRevision,
    ) -> Option<CollectionTicket> {
        let mut state = self.state.lock();
        let installed = state.installed.clone()?;
        if installed.source_revision != current_revision {
            return None;
        }
        state.supersede_derived();
        state.collection_epoch += 1;
        Some(CollectionTicket {
            generation: installed.generation,
            collection_epoch: state.collection_epoch,
            engine: installed.engine,
            cancel: state.derived_cancel.clone(),
        })
    }

    pub fn install_collected_registry(
        &self,
        ticket: &CollectionTicket,
        handle: Option<Handle>,
    ) -> bool {
        let mut state = self.state.lock();
        if !Self::ticket_is_current(&state, ticket) {
            return false;
        }
        state.registry = Some(InstalledRegistry {
            generation: ticket.generation,
            collection_epoch: ticket.collection_epoch,
            handle,
            expansion_gate: Arc::new(tokio::sync::Mutex::new(())),
        });
        true
    }

    pub fn collection_ticket_is_current(&self, ticket: &CollectionTicket) -> bool {
        Self::ticket_is_current(&self.state.lock(), ticket)
    }

    fn ticket_is_current(state: &RuntimeState, ticket: &CollectionTicket) -> bool {
        state
            .installed
            .as_ref()
            .is_some_and(|installed| installed.generation == ticket.generation)
            && state.collection_epoch == ticket.collection_epoch
    }

    pub fn lease_registry(
        &self,
        generation: u64,
        current_revision: SourceRevision,
    ) -> Result<RegistryLease, RegistryLeaseError> {
        let state = self.state.lock();
        let Some(installed) = state.installed.as_ref() else {
            return Err(RegistryLeaseError::NeedsCurrentBuild);
        };
        if installed.generation != generation || installed.source_revision != current_revision {
            return Err(RegistryLeaseError::NeedsCurrentBuild);
        }
        let Some(registry) = state.registry.as_ref() else {
            return Err(RegistryLeaseError::NoRegistry);
        };
        debug_assert_eq!(
            registry.generation, generation,
            "the registry is cleared with every engine swap, so an installed one always \
             belongs to the installed generation"
        );
        let Some(handle) = registry.handle.clone() else {
            return Err(RegistryLeaseError::NoTests);
        };
        Ok(RegistryLease {
            generation,
            collection_epoch: registry.collection_epoch,
            engine: Arc::clone(&installed.engine),
            handle,
            cancel: state.derived_cancel.clone(),
            expansion_gate: Arc::clone(&registry.expansion_gate),
        })
    }

    pub fn registry_lease_is_current(&self, lease: &RegistryLease) -> bool {
        let state = self.state.lock();
        state
            .installed
            .as_ref()
            .is_some_and(|installed| installed.generation == lease.generation)
            && state.registry.as_ref().is_some_and(|registry| {
                registry.generation == lease.generation
                    && registry.collection_epoch == lease.collection_epoch
            })
    }

    pub fn pin_overlay_graph(
        &self,
        generation: u64,
        function_name: &str,
        graph: Arc<ControlFlowGraph>,
    ) {
        self.run_cfgs
            .lock()
            .insert(generation, function_name, graph);
    }

    pub fn overlay_graph(
        &self,
        generation: u64,
        function_name: &str,
    ) -> Option<Arc<ControlFlowGraph>> {
        self.run_cfgs.lock().graph(generation, function_name)
    }

    pub fn installed_source_snapshot(&self) -> Option<[u8; 32]> {
        self.state
            .lock()
            .installed
            .as_ref()
            .and_then(|installed| installed.engine.source_snapshot_id())
    }

    pub fn installed(&self) -> Option<CommitReceipt> {
        self.state
            .lock()
            .installed
            .as_ref()
            .map(|installed| CommitReceipt {
                source_revision: installed.source_revision,
                generation: installed.generation,
            })
    }
}

#[derive(Default)]
pub struct RuntimeRegistry {
    runtimes: Mutex<HashMap<PathBuf, Arc<ProjectRuntime>>>,
}

impl RuntimeRegistry {
    pub fn runtime(&self, root: &Path) -> Arc<ProjectRuntime> {
        Arc::clone(self.runtimes.lock().entry(root.to_path_buf()).or_default())
    }

    pub fn existing(&self, root: &Path) -> Option<Arc<ProjectRuntime>> {
        self.runtimes.lock().get(root).cloned()
    }

    pub fn for_each(&self, f: impl Fn(&ProjectRuntime)) {
        let runtimes: Vec<Arc<ProjectRuntime>> = self.runtimes.lock().values().cloned().collect();
        for runtime in &runtimes {
            f(runtime);
        }
    }

    pub fn retain(&self, keep: &[PathBuf]) -> Vec<Arc<BexEngine>> {
        let mut runtimes = self.runtimes.lock();
        let removed: Vec<Arc<ProjectRuntime>> = runtimes
            .keys()
            .filter(|root| !keep.contains(root))
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|root| runtimes.remove(&root))
            .collect();
        drop(runtimes);
        removed
            .into_iter()
            .filter_map(|runtime| runtime.state.lock().installed.take())
            .map(|installed| installed.engine)
            .collect()
    }
}

pub fn construct_engine_candidate(
    program: bex_vm_types::Program,
    sys_ops: Arc<sys_ops::SysOps>,
    source_revision: SourceRevision,
    recording_root: Option<&std::path::Path>,
) -> Result<EngineCandidate, RuntimeError> {
    let engine = match recording_root {
        Some(root) => BexEngine::new_with_telemetry_recording(
            program,
            sys_ops,
            Vec::new(),
            Some(bex_project::runtime_compiler()),
            btel_settings::clock::DEFAULT_MODE,
            bex_engine::TelemetryRecording::local_files(
                root,
                btel_settings::publisher::RecordingConfig::default(),
            )
            .with_host("lsp"),
        ),
        None => BexEngine::new_with_runtime_compiler(
            program,
            sys_ops,
            Vec::new(),
            bex_project::runtime_compiler(),
        ),
    }
    .map_err(RuntimeError::Engine)?;
    engine.set_unhandled_spawn_error_handler(Some(Arc::new(|error| {
        let cancelled = error.cancelled;
        let error = error.into_engine_error();
        if cancelled {
            tracing::warn!("cancelled spawned task failed: {error}");
        } else {
            tracing::error!("unhandled spawned task failed: {error}");
        }
    })));
    Ok(EngineCandidate {
        source_revision,
        engine,
    })
}

pub fn spawn_engine_shutdown(engine: Arc<BexEngine>) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            engine.shutdown().await;
        });
    } else {
        drop(engine);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate_at(revision: SourceRevision) -> EngineCandidate {
        use sys_native::SysOpsExt as _;

        let mut db = baml_db::ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let package = db
            .add_source_root(baml_db::SourceRootSpec::new(
                PathBuf::from("/pg-test"),
                baml_db::SourceRootKind::Workspace,
            ))
            .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
        let program = db
            .get_bytecode(package)
            .unwrap_or_else(|e| unreachable!("empty workspace emits: {e}"));
        construct_engine_candidate(
            program,
            Arc::new(sys_native::SysOps::native()),
            revision,
            None,
        )
        .unwrap_or_else(|e| unreachable!("empty program constructs an engine: {e}"))
    }

    #[test]
    fn superseded_candidate_changes_nothing() {
        let runtime = ProjectRuntime::default();
        let outcome = runtime.commit_if_current(candidate_at(SourceRevision(1)), SourceRevision(2));
        assert!(matches!(
            outcome,
            CommitOutcome::Superseded {
                current_revision: SourceRevision(2)
            }
        ));
        assert!(runtime.installed().is_none());
        assert!(matches!(
            runtime.prepare_function_run(SourceRevision(2)),
            Err(PrepareRunError::NeedsCurrentBuild)
        ));
    }

    #[test]
    fn winning_commits_allocate_generations_and_prepare_validates_revision() {
        let runtime = ProjectRuntime::default();

        let CommitOutcome::Committed {
            receipt: first,
            retired,
        } = runtime.commit_if_current(candidate_at(SourceRevision(1)), SourceRevision(1))
        else {
            panic!("matching revisions must commit");
        };
        assert_eq!(first.generation, 1);
        assert!(retired.is_none(), "the first commit retires nothing");

        let snapshot = runtime
            .prepare_function_run(SourceRevision(1))
            .expect("current engine serves runs");
        assert_eq!(snapshot.generation, 1);

        assert!(matches!(
            runtime.prepare_function_run(SourceRevision(2)),
            Err(PrepareRunError::NeedsCurrentBuild)
        ));

        let CommitOutcome::Committed {
            receipt: second,
            retired,
        } = runtime.commit_if_current(candidate_at(SourceRevision(2)), SourceRevision(2))
        else {
            panic!("matching revisions must commit");
        };
        assert_eq!(second.generation, 2);
        assert!(
            retired.is_some(),
            "the replaced engine comes back for the caller to drain"
        );
        assert!(runtime.engine_for_generation(1).is_none(), "gen 1 retired");
        assert!(runtime.engine_for_generation(2).is_some());
    }

    #[test]
    fn registry_creates_per_root_and_remove_drops() {
        let registry = RuntimeRegistry::default();
        let a = PathBuf::from("/ws-a");
        let b = PathBuf::from("/ws-b");
        let runtime_a = registry.runtime(&a);
        assert!(
            Arc::ptr_eq(&runtime_a, &registry.runtime(&a)),
            "one runtime per root"
        );
        assert!(!Arc::ptr_eq(&runtime_a, &registry.runtime(&b)));

        assert!(
            registry.retain(std::slice::from_ref(&b)).is_empty(),
            "no engine to drain"
        );
        assert!(registry.existing(&a).is_none());
        assert!(registry.existing(&b).is_some(), "kept roots stay");
        assert!(runtime_a.installed().is_none());
    }
}
