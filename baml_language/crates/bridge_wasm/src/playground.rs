use std::{rc::Rc, sync::Arc};

use baml_lsp::{
    GlobalState, SourceRevision, diagnostics::collect_root_candidate, executor::spawn_read,
    position_codec::PositionEncoding, snapshot::Snapshot,
};
use bex_project::BexEngine;

use crate::playground_notify::{
    FunctionInfo, FunctionKind, FunctionOrigin, FunctionSourcePosition, LlmCapabilities,
    ProjectDiagnostic, ProjectUpdate,
};

pub(crate) struct InstalledEngine {
    pub(crate) source_revision: SourceRevision,
    pub(crate) generation: u64,
    pub(crate) engine: Arc<BexEngine>,
}

#[derive(Default)]
pub(crate) struct PlaygroundState {
    pub(crate) installed: Option<InstalledEngine>,
    next_generation: u64,
    build_failure: Option<(SourceRevision, String)>,
    collection_epoch: u64,
    registry: Option<InstalledRegistry>,
}

impl PlaygroundState {
    pub(crate) fn shutdown(&mut self) {
        let Some(installed) = self.installed.take() else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            bex_project::Bex::shutdown(installed.engine, None).await;
        });
    }

    fn install(&mut self, source_revision: SourceRevision, engine: BexEngine) {
        self.shutdown();

        self.next_generation += 1;
        self.installed = Some(InstalledEngine {
            source_revision,
            generation: self.next_generation,
            engine: Arc::new(engine),
        });
        self.collection_epoch += 1;
        self.registry = None;
        self.build_failure = None;
    }
}

struct RootCheck {
    revision: SourceRevision,
    diagnostics: Vec<ProjectDiagnostic>,
    program: Option<Box<bex_project::Program>>,
    emit_error: Option<String>,
}

fn read<R: Send + 'static>(
    state: &GlobalState,
    job: impl FnOnce(&Snapshot) -> R + Send + 'static,
) -> Option<R> {
    let slot: Arc<std::sync::Mutex<Option<R>>> = Arc::new(std::sync::Mutex::new(None));
    let sink = Arc::clone(&slot);
    spawn_read(
        state.request_executor(),
        state.snapshot(baml_lsp::RequestCx::default()),
        move |snap| Ok(job(snap)),
        move |outcome| {
            if let Ok(Ok(value)) = outcome {
                *sink
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
            }
        },
    );
    let mut slot = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    slot.take()
}

fn check_workspace_root(state: &GlobalState) -> Option<RootCheck> {
    read(state, |snap| {
        let entry = snap.roots().workspace_roots().next()?;
        let candidate = collect_root_candidate(snap, entry.root).ok()?;
        let documents = baml_lsp::diagnostics::candidate_to_publishable(
            &candidate,
            PositionEncoding::UTF16,
            snap.roots(),
        );
        let mut check = RootCheck {
            revision: snap.revision(),
            diagnostics: flatten_diagnostics(&documents),
            program: None,
            emit_error: None,
        };
        if candidate.has_errors() {
            return Some(check);
        }
        match snap.db().get_bytecode(entry.root) {
            Ok(program) => check.program = Some(Box::new(program)),
            Err(error) => check.emit_error = Some(error.describe(snap.db())),
        }
        Some(check)
    })
    .flatten()
}

pub(crate) fn rebuild(
    state: &GlobalState,
    playground: &mut PlaygroundState,
    sys_ops: &Arc<sys_ops::SysOps>,
) {
    let Some(check) = check_workspace_root(state) else {
        return;
    };
    let Some(program) = check.program else {
        if let Some(message) = check.emit_error {
            log::warn!(
                "playground build: emit failed at {}: {message}",
                check.revision
            );
            playground.build_failure = Some((check.revision, message));
        } else {
            playground.build_failure = None;
        }
        return;
    };
    match BexEngine::new_with_runtime_compiler(
        *program,
        Arc::clone(sys_ops),
        Vec::new(),
        bex_project::runtime_compiler(),
    ) {
        Ok(engine) => {
            engine.set_unhandled_spawn_error_handler(Some(Arc::new(|error| {
                let cancelled = error.cancelled;
                let error = error.into_engine_error();
                if cancelled {
                    log::warn!("cancelled spawned task failed: {error}");
                } else {
                    log::error!("unhandled spawned task failed: {error}");
                }
            })));
            playground.install(check.revision, engine);
        }
        Err(error) => {
            let message = error.to_string();
            log::warn!("playground build: engine construction failed: {message}");
            playground.build_failure = Some((check.revision, message));
        }
    }
}

pub(crate) fn project_update(
    state: &GlobalState,
    playground: &PlaygroundState,
) -> Option<(String, ProjectUpdate)> {
    let check = check_workspace_root(state)?;

    let mut diagnostics = check.diagnostics;
    if let Some((revision, message)) = &playground.build_failure
        && *revision == check.revision
    {
        diagnostics.push(ProjectDiagnostic {
            severity: "error".to_string(),
            message: format!("Current build failed: {message}"),
        });
    }
    let is_bex_current = playground
        .installed
        .as_ref()
        .is_some_and(|installed| installed.source_revision == check.revision);
    let generation = playground
        .installed
        .as_ref()
        .map_or(0, |installed| installed.generation);

    read(state, move |snap| {
        let entry = snap.roots().workspace_roots().next()?;
        let project = entry.path.to_string_lossy().into_owned();
        let db = snap.db();
        let listing = baml_ide::list_functions_with_metadata(db, entry.root);
        let functions = listing
            .functions
            .into_iter()
            .map(|function| FunctionInfo {
                name: function.name,
                kind: if function.is_llm {
                    FunctionKind::Llm
                } else {
                    FunctionKind::Expr
                },
                origin: match function.origin {
                    baml_ide::FunctionOrigin::UserDefined => FunctionOrigin::UserDefined,
                    baml_ide::FunctionOrigin::Companion => FunctionOrigin::Companion,
                    baml_ide::FunctionOrigin::Internal => FunctionOrigin::Internal,
                    baml_ide::FunctionOrigin::AutoDerive => FunctionOrigin::AutoDerive,
                },
                signature: function.signature,
                source_position: FunctionSourcePosition {
                    file: function.source_position.file,
                    line: function.source_position.line,
                    column: function.source_position.column,
                },
                capabilities: function.is_llm.then_some(LlmCapabilities {
                    render_prompt: true,
                    build_request: true,
                    client_name: function.client_name,
                }),
                params: function
                    .params
                    .map(|params| params.into_iter().map(Into::into).collect()),
            })
            .collect();
        let update = ProjectUpdate {
            is_bex_current,
            generation,
            functions,
            types: Some(
                listing
                    .types
                    .into_iter()
                    .map(|(name, schema)| (name, schema.into()))
                    .collect(),
            ),
            diagnostics,
        };
        Some((project, update))
    })
    .flatten()
}

fn flatten_diagnostics(
    documents: &[baml_lsp::diagnostics::PublishableDocument],
) -> Vec<ProjectDiagnostic> {
    let mut out: Vec<_> = baml_lsp::diagnostics::playground_diagnostics(documents)
        .map(|(severity, message)| ProjectDiagnostic {
            severity: severity.to_owned(),
            message,
        })
        .collect();
    out.sort_by(|a, b| a.message.cmp(&b.message));
    out
}

#[cfg(test)]
mod tests {
    use baml_lsp::{SourceMutation, discovery::workspace_root_spec, executor::Executors};
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;

    const FIXTURE: &str = "function stamp() -> bool throws never {\n    \
                           let start = baml.time.Instant.now();\n    \
                           start.elapsed().to_milliseconds() >= 0n\n}\n";

    fn inert_callbacks() -> crate::WasmCallbacks {
        js_sys::eval(
            "({ fetch: () => {}, env: () => {}, input: () => {}, exec: () => {}, \
              shell: () => {}, host_dispatch: () => {}, lsp_send_notification: () => {}, \
              lsp_send_response: () => {}, playground_send_notification: () => {} })",
        )
        .expect("the callback bundle evaluates")
        .unchecked_into()
    }

    #[wasm_bindgen_test]
    async fn the_browser_platform_runs_a_program_that_reads_the_clock() {
        let vfs: Arc<crate::wasm_vfs::WasmVfs> = Arc::new(
            js_sys::eval("({})")
                .expect("an empty object evaluates")
                .unchecked_into(),
        );
        let callbacks = inert_callbacks();
        let run_store = Arc::new(bex_events::run::InMemoryRunStore::default());
        let sys_ops = Arc::new(crate::build_wasm_sys_ops(
            &callbacks,
            &run_store,
            &sys_wasm::SendWrapper::new(js_sys::Function::new_no_args("")),
            &vfs,
        ));

        let mut state = GlobalState::new(Executors::inline(), None);
        let applied = state.apply(vec![SourceMutation::UpsertRoot {
            spec: workspace_root_spec(std::path::PathBuf::from("/browser-test")),
            files: vec![(
                std::path::PathBuf::from("/browser-test/main.baml"),
                FIXTURE.to_string(),
            )],
        }]);
        assert!(applied.rejected.is_empty(), "{:?}", applied.rejected);

        let mut playground = PlaygroundState::default();
        rebuild(&state, &mut playground, &sys_ops);
        let installed = playground
            .installed
            .as_ref()
            .expect("a clean project builds an engine");
        assert_eq!(installed.source_revision, applied.revision);
        assert_eq!(installed.generation, 1);

        let context =
            bex_project::FunctionCallContextBuilder::new(sys_types::CallId::next()).build();
        let value = installed
            .engine
            .call_function("stamp", Vec::new(), context, true)
            .await
            .expect("a timed function runs on the browser platform");
        assert_eq!(value, bex_project::BexExternalValue::Bool(true));
    }
}

struct InstalledRegistry {
    generation: u64,
    collection_epoch: u64,
    handle: Option<bex_project::Handle>,
    expansion_gate: Rc<futures::lock::Mutex<()>>,
}

pub(crate) struct CollectionTicket {
    pub(crate) generation: u64,
    collection_epoch: u64,
    pub(crate) engine: Arc<BexEngine>,
}

pub(crate) struct RegistryLease {
    generation: u64,
    collection_epoch: u64,
    pub(crate) engine: Arc<BexEngine>,
    pub(crate) handle: bex_project::Handle,
    pub(crate) expansion_gate: Rc<futures::lock::Mutex<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegistryLeaseError {
    NeedsCurrentBuild,
    NoRegistry,
    NoTests,
}

impl std::fmt::Display for RegistryLeaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::NeedsCurrentBuild => {
                "the engine is not current with the sources; wait for the rebuild"
            }
            Self::NoRegistry => "tests have not been collected for this build yet",
            Self::NoTests => "the project has no tests",
        };
        f.write_str(message)
    }
}

impl PlaygroundState {
    pub(crate) fn begin_test_collection(
        &mut self,
        revision: SourceRevision,
    ) -> Option<CollectionTicket> {
        let installed = self.installed.as_ref()?;
        if installed.source_revision != revision {
            return None;
        }
        self.collection_epoch += 1;
        Some(CollectionTicket {
            generation: installed.generation,
            collection_epoch: self.collection_epoch,
            engine: Arc::clone(&installed.engine),
        })
    }

    pub(crate) fn install_collected_registry(
        &mut self,
        ticket: &CollectionTicket,
        handle: Option<bex_project::Handle>,
    ) -> bool {
        if !self.ticket_is_current(ticket) {
            return false;
        }
        self.registry = Some(InstalledRegistry {
            generation: ticket.generation,
            collection_epoch: ticket.collection_epoch,
            handle,
            expansion_gate: Rc::new(futures::lock::Mutex::new(())),
        });
        true
    }

    pub(crate) fn ticket_is_current(&self, ticket: &CollectionTicket) -> bool {
        self.installed
            .as_ref()
            .is_some_and(|installed| installed.generation == ticket.generation)
            && self.collection_epoch == ticket.collection_epoch
    }

    pub(crate) fn lease_registry(
        &self,
        generation: u64,
        revision: SourceRevision,
    ) -> Result<RegistryLease, RegistryLeaseError> {
        let Some(installed) = self.installed.as_ref() else {
            return Err(RegistryLeaseError::NeedsCurrentBuild);
        };
        if installed.generation != generation || installed.source_revision != revision {
            return Err(RegistryLeaseError::NeedsCurrentBuild);
        }
        let Some(registry) = self.registry.as_ref() else {
            return Err(RegistryLeaseError::NoRegistry);
        };
        let Some(handle) = registry.handle.clone() else {
            return Err(RegistryLeaseError::NoTests);
        };
        Ok(RegistryLease {
            generation,
            collection_epoch: registry.collection_epoch,
            engine: Arc::clone(&installed.engine),
            handle,
            expansion_gate: Rc::clone(&registry.expansion_gate),
        })
    }

    pub(crate) fn lease_is_current(&self, lease: &RegistryLease) -> bool {
        self.installed
            .as_ref()
            .is_some_and(|installed| installed.generation == lease.generation)
            && self.registry.as_ref().is_some_and(|registry| {
                registry.generation == lease.generation
                    && registry.collection_epoch == lease.collection_epoch
            })
    }
}

pub(crate) struct RunSnapshot {
    pub(crate) generation: u64,
    pub(crate) engine: Arc<BexEngine>,
}

impl PlaygroundState {
    pub(crate) fn prepare_run(&self, revision: SourceRevision) -> Option<RunSnapshot> {
        let installed = self.installed.as_ref()?;
        (installed.source_revision == revision).then(|| RunSnapshot {
            generation: installed.generation,
            engine: Arc::clone(&installed.engine),
        })
    }

    pub(crate) fn engine_for_generation(&self, generation: u64) -> Option<Arc<BexEngine>> {
        self.installed
            .as_ref()
            .filter(|installed| installed.generation == generation)
            .map(|installed| Arc::clone(&installed.engine))
    }
}

pub(crate) fn bex_value_to_json(value: &bex_project::BexExternalValue) -> serde_json::Value {
    use bex_project::BexExternalValue as V;
    match value {
        V::Null => serde_json::Value::Null,
        V::Int(i) => serde_json::json!(i),
        V::Bigint(b) => serde_json::json!(b.to_string()),
        V::Float(f) => serde_json::json!(f),
        V::Bool(b) => serde_json::json!(b),
        V::String(s) => serde_json::json!(s.as_str()),
        V::Array { items, .. } => {
            serde_json::Value::Array(items.iter().map(bex_value_to_json).collect())
        }
        V::Map { entries, .. } => serde_json::Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), bex_value_to_json(value)))
                .collect(),
        ),
        V::Instance {
            class_name, fields, ..
        } => {
            let mut map = serde_json::Map::new();
            map.insert("$type".to_string(), serde_json::json!(class_name));
            for (key, value) in fields {
                map.insert(key.clone(), bex_value_to_json(value));
            }
            serde_json::Value::Object(map)
        }
        V::Variant {
            enum_name,
            variant_name,
        } => serde_json::json!({ "$enum": enum_name, "value": variant_name }),
        V::Union { value, .. } => bex_value_to_json(value),
        _ => serde_json::Value::Null,
    }
}

pub(crate) fn workspace_root(state: &GlobalState) -> Option<String> {
    read(state, |snap| {
        snap.roots()
            .workspace_roots()
            .next()
            .map(|entry| entry.path.to_string_lossy().into_owned())
    })
    .flatten()
}

pub(crate) fn control_flow_graph(
    state: &GlobalState,
    function_name: &str,
) -> Option<serde_json::Value> {
    let function_name = function_name.to_owned();
    let graph = read(state, move |snap| {
        let db = snap.db();
        let files = db.workspace_files();
        baml_ide::ast_control_flow_graph(db, &files, &function_name)
    })
    .flatten()?;
    let prepared =
        baml_compiler2_visualization::control_flow::prepare_control_flow_graph_for_visualization(
            &graph,
        );
    serde_json::to_value(prepared).ok()
}

pub(crate) fn cursor_context(
    state: &GlobalState,
    file: &str,
    line: u32,
    column: u32,
) -> Option<serde_json::Value> {
    let file = file.to_owned();
    let context = read(state, move |snap| {
        let db = snap.db();
        let files = db.workspace_files();
        let source_file = baml_ide::find_source_file(db, &files, &file)?;
        let codec = baml_lsp::position_codec::PositionCodec::new(
            source_file.text(db),
            PositionEncoding::UTF16,
        );
        let offset = codec
            .position_to_offset(lsp_types::Position {
                line,
                character: column,
            })
            .map_or(0, u32::from);
        Some(baml_ide::playground_cursor_context(
            db, &files, &file, offset,
        ))
    })
    .flatten()?;
    serde_json::to_value(context).ok()
}
