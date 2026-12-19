use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Once},
};

use baml_lsp::{GlobalState, LspError, SessionKey, executor::Executors};
use js_sys::Function;
use wasm_bindgen::prelude::*;

use crate::{
    lsp_wire::WasmClientSender,
    wasm_vfs::{WasmProjectFs, WasmVfs},
};

mod handle;
mod host_value {
    pub(crate) use sys_wasm::WasmHost;
}
mod lsp_wire;
mod playground;
mod playground_notify;
mod registry;
mod runs;
mod send_wrapper {
    pub(crate) use sys_wasm::{SendFuture, SendWrapper};
}
mod wasm_env;
mod wasm_http;
mod wasm_io;
mod wasm_io_fs;
mod wasm_io_glob;
mod wasm_random;
mod wasm_sys;
mod wasm_time;
mod wasm_vfs;

pub use lsp_wire::{LspNotification, LspRequest, LspResponse, LspResponseError};

static LOGGER_INIT: Once = Once::new();

#[wasm_bindgen(start)]
pub fn start() {
    #[cfg(feature = "console_error_panic")]
    console_error_panic_hook::set_once();
    LOGGER_INIT.call_once(|| {
        let level = if cfg!(debug_assertions) {
            log::Level::Debug
        } else {
            log::Level::Info
        };
        wasm_logger::init(wasm_logger::Config::new(level));
    });
}

#[wasm_bindgen]
pub fn version() -> String {
    baml_version::CANONICAL_VERSION.to_string()
}

#[wasm_bindgen(js_name = commitHash)]
pub fn commit_hash() -> String {
    let git_sha = env!("BRIDGE_WASM_GIT_SHA");
    if git_sha.is_empty() {
        String::new()
    } else {
        git_sha.to_owned()
    }
}

#[wasm_bindgen(js_name = getBuildTime)]
pub fn get_build_time() -> String {
    env!("BRIDGE_WASM_BUILD_TS").to_string()
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = r#"{
        fetch: (request: any) => Promise<any>;
        env: (name: string) => Promise<string | undefined>;
        input: (prompt: string) => Promise<string>;
        exec: (command: string, args: string[]) => Promise<any>;
        shell: (command: string) => Promise<any>;
        host_dispatch: (call: any) => void;
        lsp_send_notification: (notification: LspNotification) => void;
        lsp_send_response: (response: LspResponse) => void;
        playground_send_notification: (notification: PlaygroundNotification) => void;
    }"#)]
    pub type WasmCallbacks;

    #[wasm_bindgen(method, getter, structural)]
    fn fetch(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "env")]
    fn env(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "input")]
    fn input(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "exec")]
    fn exec(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "shell")]
    fn shell(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "host_dispatch")]
    fn host_dispatch(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "lsp_send_notification")]
    fn lsp_send_notification(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "lsp_send_response")]
    fn lsp_send_response(this: &WasmCallbacks) -> Function;

    #[wasm_bindgen(method, getter, structural, js_name = "playground_send_notification")]
    fn playground_send_notification(this: &WasmCallbacks) -> Function;
}

fn build_wasm_sys_ops(
    callbacks: &WasmCallbacks,
    run_store: &Arc<bex_events::run::InMemoryRunStore>,
    playground: &send_wrapper::SendWrapper<Function>,
    vfs: &Arc<wasm_vfs::WasmVfs>,
) -> sys_ops::SysOps {
    sys_ops::SysOpsBuilder::new()
        .with_http_instance(Arc::new(wasm_http::WasmHttp::new(
            callbacks.fetch(),
            run_store.clone(),
            playground.clone(),
        )))
        .with_env_instance(Arc::new(wasm_env::WasmEnv::new(
            callbacks.env(),
            run_store.clone(),
            playground.clone(),
        )))
        .with_io_instance(Arc::new(wasm_io::WasmIo::new(
            callbacks.input(),
            run_store.clone(),
            playground.clone(),
        )))
        .with_sys_instance(Arc::new(wasm_sys::WasmSys::new(
            callbacks.exec(),
            callbacks.shell(),
        )))
        .with_fs_instance(Arc::new(wasm_io_fs::WasmIoFs::new(Arc::clone(vfs))))
        .with_glob_instance(Arc::new(wasm_io_glob::WasmIoGlob::new(Arc::clone(vfs))))
        .with_time_instance(Arc::new(wasm_time::WasmTime))
        .with_random_instance(Arc::new(wasm_random::WasmRandom))
        .with_host_instance(Arc::new(host_value::WasmHost::new(
            callbacks.host_dispatch(),
            false,
        )))
        .build()
}

#[wasm_bindgen]
pub struct BamlWasmRuntime {
    state: Rc<RefCell<GlobalState>>,
    sender: Arc<WasmClientSender>,
    session: SessionKey,
    playground: Rc<RefCell<playground::PlaygroundState>>,
    playground_sender: playground_notify::WasmPlaygroundSender,
    sys_ops: Arc<sys_ops::SysOps>,
    pub(crate) run_store: Arc<bex_events::run::InMemoryRunStore>,
    pub(crate) history_store: runs::WasmHistoryStore,
    pub(crate) value_store: runs::WasmLiveValueStore,
    pub(crate) playground_callback: send_wrapper::SendWrapper<Function>,
    build_owed: Arc<std::sync::atomic::AtomicBool>,
    unavailable_reported: std::cell::Cell<bool>,
}

const UNAVAILABLE_MESSAGE: &str = "BAML internal error: the language server for this tab hit a bug \
     and can no longer analyze your code. Reload the page to restart it. Please report this at \
     https://github.com/BoundaryML/baml/issues — including what you were editing — so we can fix it.";

const BROWSER_SESSION: SessionKey = SessionKey(1);

#[wasm_bindgen]
impl BamlWasmRuntime {
    #[wasm_bindgen]
    pub fn create(callbacks: &WasmCallbacks, vfs: WasmVfs) -> Self {
        let sender = Arc::new(WasmClientSender::new(
            callbacks.lsp_send_notification(),
            callbacks.lsp_send_response(),
        ));
        let playground_sender =
            playground_notify::WasmPlaygroundSender::new(callbacks.playground_send_notification());
        let run_store = Arc::new(bex_events::run::InMemoryRunStore::default());
        let playground_callback =
            send_wrapper::SendWrapper::new(callbacks.playground_send_notification());
        let history_store = runs::new_history_store();
        let value_store = runs::new_value_store();
        let vfs = Arc::new(vfs);
        let sys_ops = Arc::new(build_wasm_sys_ops(
            callbacks,
            &run_store,
            &playground_callback,
            &vfs,
        ));
        let mut state = GlobalState::with_fs(
            Executors::inline(),
            None,
            Arc::new(WasmProjectFs::new(Arc::clone(&vfs))),
        );
        state.open_session(
            BROWSER_SESSION,
            Arc::clone(&sender) as Arc<dyn baml_lsp::ClientSender>,
        );
        let build_owed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observer = Arc::clone(&build_owed);
        state.set_source_observer(Arc::new(move |_applied| {
            observer.store(true, std::sync::atomic::Ordering::Relaxed);
        }));
        Self {
            state: Rc::new(RefCell::new(state)),
            sender,
            session: BROWSER_SESSION,
            playground: Rc::new(RefCell::new(playground::PlaygroundState::default())),
            playground_sender,
            sys_ops,
            run_store,
            history_store,
            value_store,
            playground_callback,
            build_owed,
            unavailable_reported: std::cell::Cell::new(false),
        }
    }

    fn is_unavailable(&self) -> bool {
        if self.state.try_borrow_mut().is_ok() {
            self.unavailable_reported.set(false);
            return false;
        }
        if !self.unavailable_reported.replace(true) {
            log::error!(
                "the BAML language server is unavailable: an earlier internal error left its \
                 state unrecoverable (wasm cannot unwind, so the owner borrow was never released)"
            );
            let params = lsp_types::ShowMessageParams {
                typ: lsp_types::MessageType::ERROR,
                message: UNAVAILABLE_MESSAGE.to_owned(),
            };
            if let Ok(params) = serde_json::to_value(params) {
                let _ = baml_lsp::ClientSender::send_notification(
                    self.sender.as_ref(),
                    "window/showMessage",
                    params,
                );
            }
        }
        true
    }

    #[wasm_bindgen(js_name = handleLspRequest)]
    pub fn handle_lsp_request(&self, request: LspRequest) {
        let request: lsp_server::Request = request.into();
        let id = request.id.clone();
        if self.is_unavailable() {
            self.sender
                .respond(id, Err(LspError::Internal(UNAVAILABLE_MESSAGE.to_owned())));
            return;
        }
        let sender = Arc::clone(&self.sender);
        self.state.borrow_mut().dispatch_request(
            self.session,
            request,
            Box::new(move |result| sender.respond(id, result)),
        );
        self.pump();
    }

    #[wasm_bindgen(js_name = handleLspNotification)]
    pub fn handle_lsp_notification(&self, notification: LspNotification) {
        if self.is_unavailable() {
            return;
        }
        let notification: lsp_server::Notification = notification.into();
        let method = notification.method.clone();
        if let Err(error) = self
            .state
            .borrow_mut()
            .dispatch_notification(self.session, notification)
        {
            log::debug!("notification {method} not applied: {error}");
        }
        self.pump();
    }

    #[wasm_bindgen(js_name = requestPlaygroundState)]
    pub fn request_playground_state(&self) {
        if self.is_unavailable() {
            return;
        }
        let state = self.state.borrow();
        let playground = self.playground.borrow();
        let Some((project, update)) = playground::project_update(&state, &playground) else {
            return;
        };
        drop(playground);
        drop(state);
        self.playground_sender
            .send(&playground_notify::PlaygroundNotification::ListProjects {
                projects: vec![project.clone()],
            });
        self.playground_sender
            .send(&playground_notify::PlaygroundNotification::UpdateProject { project, update });
    }

    #[wasm_bindgen(js_name = requestControlFlowGraph)]
    pub fn request_control_flow_graph(
        &self,
        project: &str,
        function_name: &str,
        request_id: Option<u32>,
    ) {
        if self.is_unavailable() {
            return;
        }
        if !self.serves(project) {
            return;
        }
        let graph = playground::control_flow_graph(&self.state.borrow(), function_name);
        self.playground_sender.send(
            &playground_notify::PlaygroundNotification::ControlFlowGraphResult {
                function_name: function_name.to_owned(),
                graph,
                request_id,
            },
        );
    }

    #[wasm_bindgen(js_name = handleCursorPosition)]
    pub fn handle_cursor_position(&self, file: &str, line: u32, column: u32) {
        if self.is_unavailable() {
            return;
        }
        let Some(context) = playground::cursor_context(&self.state.borrow(), file, line, column)
        else {
            return;
        };
        self.playground_sender
            .send(&playground_notify::PlaygroundNotification::CursorContext { context });
    }

    #[wasm_bindgen(js_name = requestCollectTests)]
    pub fn request_collect_tests(&self, project: &str) {
        if self.is_unavailable() {
            return;
        }
        if !self.serves(project) {
            return;
        }
        let Some(project) = playground::workspace_root(&self.state.borrow()) else {
            return;
        };
        let revision = self.state.borrow().revision();
        let ticket = self.playground.borrow_mut().begin_test_collection(revision);
        let Some(ticket) = ticket else {
            log::debug!("collect_tests: no engine current with the sources");
            return;
        };
        let playground = Rc::clone(&self.playground);
        let sender = self.playground_sender.clone();
        wasm_bindgen_futures::spawn_local(async move {
            collect_tests(&playground, &sender, ticket, project).await;
        });
    }

    #[wasm_bindgen(js_name = expandTestSet)]
    pub fn expand_test_set(&self, project: String, generation: u32, testset_name: String) {
        if self.is_unavailable() {
            return;
        }
        if !self.serves(&project) {
            return;
        }
        let generation = u64::from(generation);
        let revision = self.state.borrow().revision();
        let lease = self
            .playground
            .borrow()
            .lease_registry(generation, revision);
        let lease = match lease {
            Ok(lease) => lease,
            Err(error) => {
                log::info!("not expanding '{testset_name}': {error}");
                return;
            }
        };
        let playground = Rc::clone(&self.playground);
        let sender = self.playground_sender.clone();
        wasm_bindgen_futures::spawn_local(async move {
            expand_test_set(
                &playground,
                &sender,
                lease,
                project,
                generation,
                testset_name,
            )
            .await;
        });
    }

    #[wasm_bindgen(js_name = closeSession)]
    pub fn close_session(&self) {
        if self.is_unavailable() {
            return;
        }
        self.state.borrow_mut().close_session(self.session);
        self.playground.borrow_mut().shutdown();
    }
}

impl BamlWasmRuntime {
    fn serves(&self, project: &str) -> bool {
        let Some(root) = playground::workspace_root(&self.state.borrow()) else {
            return false;
        };
        if root == project {
            return true;
        }
        log::warn!("ignoring a playground request for {project}; this runtime hosts {root}");
        false
    }

    fn pump(&self) {
        loop {
            let event = self.state.borrow().events().try_recv();
            match event {
                Ok(event) => {
                    self.state.borrow_mut().handle_event(event);
                    continue;
                }
                Err(_) => {
                    let Some(deadline) = self.state.borrow().next_deadline() else {
                        break;
                    };
                    self.state.borrow_mut().on_tick(deadline);
                }
            }
        }
        if self
            .build_owed
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            playground::rebuild(
                &self.state.borrow(),
                &mut self.playground.borrow_mut(),
                &self.sys_ops,
            );
        }
    }
}

async fn collect_tests(
    playground: &Rc<RefCell<playground::PlaygroundState>>,
    sender: &playground_notify::WasmPlaygroundSender,
    ticket: playground::CollectionTicket,
    project: String,
) {
    let call_id = sys_types::CallId::next();
    let generation = ticket.generation;
    let send_tree = |data: Vec<u8>, expand_error| {
        sender.send(
            &playground_notify::PlaygroundNotification::TestCollectionResult {
                project: project.clone(),
                generation,
                call_id: call_id.0,
                data,
                expand_error,
            },
        );
    };

    let registry = match ticket
        .engine
        .call_function_bound_args(
            "testing.registry",
            vec![bex_project::BexCallArg::OmittedDefault],
            bex_project::FunctionCallContextBuilder::new(call_id).build(),
            false,
        )
        .await
    {
        Ok(registry) => registry,
        Err(error) => {
            log::error!("collect_tests failed: {error}");
            if playground.borrow().ticket_is_current(&ticket) {
                send_tree(empty_tree(), None);
            }
            return;
        }
    };

    let handle = match &registry {
        bex_project::BexExternalValue::Handle(handle) => Some(handle.clone()),
        bex_project::BexExternalValue::Null => None,
        other => {
            log::error!("collect_tests returned an unexpected value: {other:?}");
            return;
        }
    };
    let has_tests = handle.is_some();
    if !playground
        .borrow_mut()
        .install_collected_registry(&ticket, handle)
    {
        log::debug!("collect_tests: discarding a stale result (generation {generation})");
        return;
    }
    if !has_tests {
        send_tree(empty_tree(), None);
        return;
    }

    let data = serialize_registry(&ticket.engine, registry).await;
    if playground.borrow().ticket_is_current(&ticket) {
        send_tree(data, None);
    }
}

async fn expand_test_set(
    playground: &Rc<RefCell<playground::PlaygroundState>>,
    sender: &playground_notify::WasmPlaygroundSender,
    lease: playground::RegistryLease,
    project: String,
    generation: u64,
    testset_name: String,
) {
    let _mutation_owner = lease.expansion_gate.lock().await;

    let call_id = sys_types::CallId::next();
    let registry_value = bex_project::BexExternalValue::Handle(lease.handle.clone());
    let context = bex_project::FunctionCallContextBuilder::new(call_id).build();
    let expand_error = match lease
        .engine
        .call_function(
            "testing.TestRegistry.expand_set",
            vec![registry_value.clone(), testset_name.as_str().into()],
            context,
            true,
        )
        .await
    {
        Ok(_) => None,
        Err(error) => {
            log::error!("expanding testset '{testset_name}' failed: {error}");
            Some(playground_notify::TestExpandError {
                testset_name: testset_name.clone(),
                message: error.to_string(),
            })
        }
    };

    let data = serialize_registry(&lease.engine, registry_value).await;
    if playground.borrow().lease_is_current(&lease) {
        sender.send(
            &playground_notify::PlaygroundNotification::TestCollectionResult {
                project,
                generation,
                call_id: call_id.0,
                data,
                expand_error,
            },
        );
    }
}

async fn serialize_registry(
    engine: &Arc<bex_project::BexEngine>,
    registry: bex_project::BexExternalValue,
) -> Vec<u8> {
    let context = bex_project::FunctionCallContextBuilder::new(sys_types::CallId::next()).build();
    match engine
        .call_function(
            "testing.TestRegistry.serialize",
            vec![registry],
            context,
            true,
        )
        .await
    {
        Ok(serialized) => serde_json::to_vec(&playground::bex_value_to_json(&serialized))
            .unwrap_or_else(|_| empty_tree()),
        Err(error) => {
            log::error!("serializing the test tree failed: {error}");
            empty_tree()
        }
    }
}

fn empty_tree() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!([])).unwrap_or_default()
}
