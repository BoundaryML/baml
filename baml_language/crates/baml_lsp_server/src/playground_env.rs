use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use bex_events::run::{
    BoundaryId, EnvResolutionStatus, HostCallId, InMemoryRunStore, RequestCommandOutcome,
};
use bex_heap::BexHeap;
use parking_lot::Mutex;
use sys_types::{CallId, SysOpContext, SysOpOutput};
use tokio::sync::{broadcast, oneshot};

use crate::{
    playground_runs::broadcast_run_patch, playground_session::PlaygroundSessionStore,
    playground_ws::WsOutMessage,
};

const ENV_REQUEST_TIMEOUT_SECS: u64 = 120;
const ENV_REQUEST_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(ENV_REQUEST_TIMEOUT_SECS);

pub struct PlaygroundEnvState {
    pending: Mutex<HashMap<u64, PendingEnvRequest>>,
    broadcast_tx: broadcast::Sender<WsOutMessage>,
    run_store: Arc<InMemoryRunStore>,
    session_store: Arc<PlaygroundSessionStore>,
    declared_keys: Mutex<HashSet<String>>,
    next_id: AtomicU64,
}

struct PendingEnvRequest {
    sender: oneshot::Sender<EnvResponse>,
    host_call_id: HostCallId,
}

struct EnvResponse {
    value: Option<String>,
    resolved_by_run_store: bool,
}

impl PlaygroundEnvState {
    pub fn new(
        broadcast_tx: broadcast::Sender<WsOutMessage>,
        run_store: Arc<InMemoryRunStore>,
        session_store: Arc<PlaygroundSessionStore>,
    ) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            broadcast_tx,
            run_store,
            session_store,
            declared_keys: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn set_declared_keys(&self, names: &[String]) {
        *self.declared_keys.lock() = names.iter().cloned().collect();
    }

    fn is_declared(&self, key: &str) -> bool {
        self.declared_keys.lock().contains(key)
    }

    pub fn resolve(&self, id: u64, value: Option<String>) {
        let pending = self.pending.lock().remove(&id);
        if let Some(pending) = pending {
            let _ = pending.sender.send(EnvResponse {
                value,
                resolved_by_run_store: false,
            });
        }
    }

    pub fn resolve_for_run(
        &self,
        boundary_id: BoundaryId,
        id: u64,
        value: Option<String>,
    ) -> &'static str {
        let host_call_id = match self.pending.lock().get(&id) {
            Some(pending) => pending.host_call_id.clone(),
            None => {
                let outcome = self.run_store.env_request_outcome_for_run(boundary_id, id);
                return if outcome == RequestCommandOutcome::Accepted {
                    RequestCommandOutcome::Missing.as_wire_str()
                } else {
                    outcome.as_wire_str()
                };
            }
        };
        if self.run_store.boundary_id_for_host_call(&host_call_id) != Some(boundary_id) {
            return RequestCommandOutcome::RejectedStale.as_wire_str();
        }

        let status = if value.is_some() {
            EnvResolutionStatus::ResolvedFromUser
        } else {
            EnvResolutionStatus::DeclinedMissing
        };
        let result = self
            .run_store
            .resolve_env_request_for_run(boundary_id, id, status, None);
        if result.outcome != RequestCommandOutcome::Accepted {
            return result.outcome.as_wire_str();
        }

        let Some(pending) = self.pending.lock().remove(&id) else {
            return self
                .run_store
                .env_request_outcome_for_run(boundary_id, id)
                .as_wire_str();
        };
        if let Some(patch) = result.patch {
            broadcast_run_patch(&self.broadcast_tx, &patch);
        }
        let _ = pending.sender.send(EnvResponse {
            value,
            resolved_by_run_store: true,
        });
        RequestCommandOutcome::Accepted.as_wire_str()
    }

    pub fn cancel_for_host_call(&self, host_call_id: &HostCallId) {
        let cancelled = {
            let mut pending = self.pending.lock();
            let ids = pending
                .iter()
                .filter_map(|(id, pending)| (&pending.host_call_id == host_call_id).then_some(*id))
                .collect::<Vec<_>>();
            ids.into_iter()
                .filter_map(|id| pending.remove(&id).map(|pending| (id, pending)))
                .collect::<Vec<_>>()
        };
        for (_, pending) in cancelled {
            let _ = pending.sender.send(EnvResponse {
                value: None,
                resolved_by_run_store: true,
            });
        }
    }

    pub fn set_override(&self, key: String, value: String) {
        self.session_store.set_env_override(key, value);
    }

    pub fn remove_override(&self, key: &str) {
        self.session_store.remove_env_override(key);
    }
}

pub struct PlaygroundEnv(pub Arc<PlaygroundEnvState>);

impl sys_ops::io::IoNamespaceEnv for PlaygroundEnv {
    fn get(
        &self,
        _heap: &Arc<BexHeap>,
        call_id: CallId,
        key: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        let host_call_id = HostCallId::Native(call_id);
        let request_id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        if let Some(patch) =
            self.0
                .run_store
                .ingest_env_requested(&host_call_id, request_id, key.clone())
        {
            broadcast_run_patch(&self.0.broadcast_tx, &patch);
        }

        if let Some(value) = self.0.session_store.env_override(&key) {
            if let Some(patch) = self.0.run_store.ingest_env_resolved(
                &host_call_id,
                request_id,
                key,
                EnvResolutionStatus::ResolvedFromOverride,
                None,
            ) {
                broadcast_run_patch(&self.0.broadcast_tx, &patch);
            }
            return SysOpOutput::ok(Some(value));
        }

        if let Some(value) = baml_env::raw_var(&key) {
            let _ = self.0.broadcast_tx.send(WsOutMessage::EnvVarFromShell {
                variable: key.clone(),
                value: value.clone(),
            });
            if let Some(patch) = self.0.run_store.ingest_env_resolved(
                &host_call_id,
                request_id,
                key,
                EnvResolutionStatus::ResolvedFromProcess,
                None,
            ) {
                broadcast_run_patch(&self.0.broadcast_tx, &patch);
            }
            return SysOpOutput::ok(Some(value));
        }

        if !self.0.is_declared(&key) {
            if let Some(patch) = self.0.run_store.ingest_env_resolved(
                &host_call_id,
                request_id,
                key,
                EnvResolutionStatus::DeclinedMissing,
                None,
            ) {
                broadcast_run_patch(&self.0.broadcast_tx, &patch);
            }
            return SysOpOutput::ok(None);
        }

        let state = self.0.clone();
        SysOpOutput::async_op(async move {
            let (tx, rx) = oneshot::channel();
            state.pending.lock().insert(
                request_id,
                PendingEnvRequest {
                    sender: tx,
                    host_call_id: host_call_id.clone(),
                },
            );
            let _ = state.broadcast_tx.send(WsOutMessage::EnvVarRequest {
                id: request_id,
                variable: key.clone(),
            });
            let response = match tokio::time::timeout(ENV_REQUEST_TIMEOUT, rx).await {
                Ok(Ok(response)) => response,
                Ok(Err(_)) | Err(_) => {
                    state.pending.lock().remove(&request_id);
                    EnvResponse {
                        value: None,
                        resolved_by_run_store: false,
                    }
                }
            };
            if response.resolved_by_run_store {
                return Ok(response.value);
            }
            let status = if response.value.is_some() {
                EnvResolutionStatus::ResolvedFromUser
            } else {
                EnvResolutionStatus::DeclinedMissing
            };
            if let Some(patch) =
                state
                    .run_store
                    .ingest_env_resolved(&host_call_id, request_id, key, status, None)
            {
                broadcast_run_patch(&state.broadcast_tx, &patch);
            }
            Ok(response.value)
        })
    }
}

#[cfg(test)]
mod tests {
    use bex_events::run::{
        BoundaryId, ExecutionRequest, ProjectGeneration, ProjectId, RequestId, RunTarget,
    };

    use super::*;

    #[test]
    fn run_scoped_env_response_requires_live_host_waiter() {
        let (broadcast_tx, _) = broadcast::channel(8);
        let run_store = Arc::new(InMemoryRunStore::default());
        let session_store = Arc::new(PlaygroundSessionStore::default());
        let state = PlaygroundEnvState::new(broadcast_tx, run_store.clone(), session_store);
        let start = run_store.create_run(
            BoundaryId::new_random(),
            ExecutionRequest {
                project_id: ProjectId("project".to_string()),
                project_generation: ProjectGeneration(1),
                target: RunTarget::Function {
                    function_name: "main".to_string(),
                },
                args_summary: None,
                options_summary: None,
            },
            RequestId(1),
        );
        let host = HostCallId::Native(CallId(42));
        run_store.attach_host_call(start.boundary_id, host.clone());
        run_store
            .ingest_env_requested(&host, 1, "API_KEY".to_string())
            .unwrap();

        assert_eq!(
            state.resolve_for_run(start.boundary_id, 1, Some("secret".to_string())),
            RequestCommandOutcome::Missing.as_wire_str()
        );
    }

    #[test]
    fn undeclared_key_resolves_to_unset_without_waiting_or_prompting() {
        use sys_ops::io::IoNamespaceEnv;

        let (broadcast_tx, mut rx) = broadcast::channel(8);
        let run_store = Arc::new(InMemoryRunStore::default());
        let session_store = Arc::new(PlaygroundSessionStore::default());
        let state = Arc::new(PlaygroundEnvState::new(
            broadcast_tx,
            run_store,
            session_store,
        ));
        state.set_declared_keys(&["ANTHROPIC_API_KEY".to_string()]);

        let key = "BAMLCODE_MEMORY_DIR_TEST_UNSET";
        assert!(!baml_env::has_var(key), "test key must be unset");

        let heap = Arc::new(BexHeap::build_unsealed_default(Vec::new()));
        let out =
            PlaygroundEnv(state).get(&heap, CallId(42), key.to_string(), &SysOpContext::empty());

        match out {
            SysOpOutput::Ready(Ok(value)) => assert_eq!(value, None),
            SysOpOutput::Ready(Err(_)) => panic!("undeclared key must not fail"),
            SysOpOutput::Async(_) => {
                panic!("undeclared key must resolve synchronously, not park on the UI")
            }
        }

        while let Ok(msg) = rx.try_recv() {
            assert!(
                !matches!(msg, WsOutMessage::EnvVarRequest { .. }),
                "an undeclared key must not prompt the UI"
            );
        }
    }

    #[test]
    fn declared_keys_are_replaced_not_accumulated() {
        let (broadcast_tx, _rx) = broadcast::channel(8);
        let run_store = Arc::new(InMemoryRunStore::default());
        let session_store = Arc::new(PlaygroundSessionStore::default());
        let state = PlaygroundEnvState::new(broadcast_tx, run_store, session_store);

        state.set_declared_keys(&["OLD_KEY".to_string()]);
        state.set_declared_keys(&["NEW_KEY".to_string()]);

        assert!(state.is_declared("NEW_KEY"));
        assert!(
            !state.is_declared("OLD_KEY"),
            "a key the project stopped referencing must stop blocking runs"
        );
    }
}
