#![warn(clippy::disallowed_methods)]

#[cfg(feature = "deadlock-watchdog")]
mod deadlock_watchdog;
pub mod engine;
pub mod lsp_ingress;
pub mod lsp_runtime;
pub mod native_lsp_sender;
pub mod playground_btel;
pub mod playground_env;
pub mod playground_http;
pub mod playground_io;
pub mod playground_notify;
pub mod playground_runs;
pub mod playground_seam;
pub mod playground_sender;
pub mod playground_server;
pub mod playground_session;
pub mod playground_ws;

use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Context as _;
use baml_lsp::{GlobalState, OwnerEvent, discovery::NativeFs, executor::Executors};

use crate::{
    lsp_runtime::{LspRuntime, SubmitResult},
    playground_env::{PlaygroundEnv, PlaygroundEnvState},
    playground_http::{PlaygroundHttp, PlaygroundHttpState},
    playground_io::{PlaygroundIo, PlaygroundIoState},
    playground_seam::PlaygroundSeam,
    playground_session::PlaygroundSessionStore,
    playground_ws::WsOutMessage,
};

const OUTBOUND_QUEUE_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_OUTBOUND_FRAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct OutboundFrame {
    bytes: Arc<[u8]>,
    is_response: bool,
    _charge: Arc<OutboundCharge>,
}

impl OutboundFrame {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn is_response(&self) -> bool {
        self.is_response
    }
}

#[derive(Debug)]
pub struct OutboundBudget {
    used: std::sync::atomic::AtomicUsize,
    limit: usize,
    max_frame: usize,
}

#[derive(Debug)]
struct OutboundCharge {
    budget: Arc<OutboundBudget>,
    bytes: usize,
}

impl Drop for OutboundCharge {
    fn drop(&mut self) {
        self.budget
            .used
            .fetch_sub(self.bytes, std::sync::atomic::Ordering::AcqRel);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboundReserveError {
    Serialization,
    Oversized,
    Saturated,
}

impl OutboundBudget {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            used: std::sync::atomic::AtomicUsize::new(0),
            limit: OUTBOUND_QUEUE_BYTES,
            max_frame: MAX_OUTBOUND_FRAME_BYTES,
        })
    }

    pub fn try_message(
        self: &Arc<Self>,
        message: &lsp_server::Message,
    ) -> Result<OutboundFrame, OutboundReserveError> {
        let is_response = matches!(message, lsp_server::Message::Response(_));
        let bytes =
            serialize_jsonrpc_message(message).map_err(|_| OutboundReserveError::Serialization)?;
        self.try_reserve(bytes, is_response)
    }

    fn try_raw(self: &Arc<Self>, value: &serde_json::Value) -> Option<OutboundFrame> {
        let bytes = serde_json::to_vec(value).ok()?;
        self.try_reserve(bytes, true).ok()
    }

    fn try_reserve(
        self: &Arc<Self>,
        bytes: Vec<u8>,
        is_response: bool,
    ) -> Result<OutboundFrame, OutboundReserveError> {
        let len = bytes.len();
        if len > self.max_frame {
            return Err(OutboundReserveError::Oversized);
        }
        let mut used = self.used.load(std::sync::atomic::Ordering::Acquire);
        loop {
            if used.saturating_add(len) > self.limit {
                return Err(OutboundReserveError::Saturated);
            }
            match self.used.compare_exchange_weak(
                used,
                used + len,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => used = observed,
            }
        }
        Ok(OutboundFrame {
            bytes: bytes.into(),
            is_response,
            _charge: Arc::new(OutboundCharge {
                budget: self.clone(),
                bytes: len,
            }),
        })
    }
}

fn serialize_jsonrpc_message(message: &lsp_server::Message) -> serde_json::Result<Vec<u8>> {
    let mut value = serde_json::to_value(message)?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "jsonrpc".to_string(),
            serde_json::Value::String("2.0".to_string()),
        );
    }
    serde_json::to_vec(&value)
}

fn write_frame(output: &mut impl Write, frame: &OutboundFrame) -> std::io::Result<()> {
    write!(output, "Content-Length: {}\r\n\r\n", frame.bytes().len())?;
    output.write_all(frame.bytes())?;
    output.flush()
}

const MAX_STDIO_FRAME_BYTES: usize = 8 * 1024 * 1024;

const MAX_STDIO_HEADER_BYTES: u64 = 16 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum StdioReadError {
    Parse(String),
    InvalidRequest(String),
    Framing(String),
    OversizedBody {
        content_length: usize,
    },
}

fn decode_lsp_message(value: serde_json::Value) -> Result<lsp_server::Message, String> {
    let Some(object) = value.as_object() else {
        return Err("JSON-RPC envelope must be an object".to_string());
    };
    if object.get("jsonrpc").and_then(serde_json::Value::as_str) != Some("2.0") {
        return Err("JSON-RPC envelope must contain jsonrpc: \"2.0\"".to_string());
    }
    let has_method = object
        .get("method")
        .is_some_and(serde_json::Value::is_string);
    let has_result = object.contains_key("result");
    let has_error = object.contains_key("error");
    if has_method {
        if has_result || has_error {
            return Err("JSON-RPC request/notification cannot contain result or error".to_string());
        }
        if object
            .get("id")
            .is_some_and(|id| !(id.is_string() || id.as_i64().is_some() || id.as_u64().is_some()))
        {
            return Err("JSON-RPC request id must be a string or integer".to_string());
        }
    } else {
        if has_result == has_error {
            return Err(
                "JSON-RPC response must contain exactly one of result or error".to_string(),
            );
        }
        let Some(id) = object.get("id") else {
            return Err("JSON-RPC response is missing id".to_string());
        };
        if !(id.is_string() || id.as_i64().is_some() || id.as_u64().is_some()) {
            return Err("JSON-RPC response id must be a string or integer".to_string());
        }
    }
    serde_json::from_value(value).map_err(|error| format!("Invalid request: {error}"))
}

fn read_lsp_message(
    input: &mut impl BufRead,
) -> Result<Option<lsp_server::Message>, StdioReadError> {
    let mut content_length = None;
    let mut header = String::new();
    let mut read_any_header = false;
    let mut remaining_header_bytes = MAX_STDIO_HEADER_BYTES;
    loop {
        header.clear();
        let read = std::io::Read::take(&mut *input, remaining_header_bytes)
            .read_line(&mut header)
            .map_err(|error| StdioReadError::Framing(error.to_string()))?;
        remaining_header_bytes -= read as u64;
        if read == 0 {
            return if read_any_header {
                Err(StdioReadError::Framing(if remaining_header_bytes == 0 {
                    format!("LSP header block exceeds {MAX_STDIO_HEADER_BYTES} bytes")
                } else {
                    "unexpected EOF in LSP headers".to_string()
                }))
            } else {
                Ok(None)
            };
        }
        read_any_header = true;
        let Some(line) = header.strip_suffix("\r\n") else {
            return Err(StdioReadError::Framing(if remaining_header_bytes == 0 {
                format!("LSP header block exceeds {MAX_STDIO_HEADER_BYTES} bytes")
            } else {
                "LSP header must end in CRLF".to_string()
            }));
        };
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(": ") else {
            return Err(StdioReadError::Framing(format!(
                "malformed LSP header: {line}"
            )));
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            let parsed = value
                .parse::<usize>()
                .map_err(|_| StdioReadError::Framing("invalid Content-Length".to_string()))?;
            content_length = Some(parsed);
        }
    }
    let content_length = content_length
        .ok_or_else(|| StdioReadError::Framing("missing Content-Length".to_string()))?;
    if content_length > MAX_STDIO_FRAME_BYTES {
        discard_exact(input, content_length)?;
        return Err(StdioReadError::OversizedBody { content_length });
    }
    let mut body = vec![0; content_length];
    input
        .read_exact(&mut body)
        .map_err(|error| StdioReadError::Framing(error.to_string()))?;
    let value: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|error| StdioReadError::Parse(format!("Parse error: {error}")))?;
    decode_lsp_message(value)
        .map(Some)
        .map_err(StdioReadError::InvalidRequest)
}

fn discard_exact(input: &mut impl BufRead, mut remaining: usize) -> Result<(), StdioReadError> {
    let mut chunk = [0u8; 64 * 1024];
    while remaining > 0 {
        let take = remaining.min(chunk.len());
        input
            .read_exact(&mut chunk[..take])
            .map_err(|error| StdioReadError::Framing(error.to_string()))?;
        remaining -= take;
    }
    Ok(())
}

pub fn version() -> &'static str {
    baml_version::CANONICAL_VERSION
}

fn resolve_stdlib_dir() -> Option<PathBuf> {
    let checkout = PathBuf::from(baml_builtins2::BAML_STD_DIR);
    checkout
        .is_dir()
        .then(|| std::fs::canonicalize(&checkout).unwrap_or(checkout))
}

pub struct PlaygroundPlatform {
    broadcast_tx: tokio::sync::broadcast::Sender<WsOutMessage>,
    run_store: Arc<bex_events::run::InMemoryRunStore>,
    env_state: Arc<PlaygroundEnvState>,
    io_state: Arc<PlaygroundIoState>,
}

impl PlaygroundPlatform {
    pub fn new(
        broadcast_tx: tokio::sync::broadcast::Sender<WsOutMessage>,
        run_store: Arc<bex_events::run::InMemoryRunStore>,
        env_state: Arc<PlaygroundEnvState>,
        io_state: Arc<PlaygroundIoState>,
    ) -> Self {
        Self {
            broadcast_tx,
            run_store,
            env_state,
            io_state,
        }
    }

    pub fn for_root(&self, root: &Path) -> sys_ops::SysOps {
        use sys_native::SysOpsExt as _;

        let http_state = Arc::new(PlaygroundHttpState::new(
            self.broadcast_tx.clone(),
            self.run_store.clone(),
        ));
        sys_ops::SysOpsBuilder::from_ops(sys_ops::SysOps::native_in(root.to_path_buf()))
            .with_http_instance(Arc::new(PlaygroundHttp(http_state)))
            .with_env_instance(Arc::new(PlaygroundEnv(self.env_state.clone())))
            .with_io_instance(Arc::new(PlaygroundIo(self.io_state.clone())))
            .build()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaygroundOpenTarget {
    LspClient,
    Browser,
}

#[derive(Default)]
pub struct PlaygroundServerOptions {
    pub port: Option<u16>,
    pub open_browser: bool,
    pub on_listening: Option<Box<dyn FnOnce(u16) + Send>>,
}

impl std::fmt::Debug for PlaygroundServerOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaygroundServerOptions")
            .field("port", &self.port)
            .field("open_browser", &self.open_browser)
            .field("on_listening", &self.on_listening.is_some())
            .finish()
    }
}

pub fn run_server(workspace_roots: Vec<PathBuf>) -> anyhow::Result<()> {
    run_server_inner(
        PlaygroundOpenTarget::LspClient,
        workspace_roots,
        None,
        PlaygroundServerOptions::default(),
    )
}

pub fn run_playground_server(
    workspace_roots: Vec<PathBuf>,
    playground_dir_override: Option<PathBuf>,
    options: PlaygroundServerOptions,
) -> anyhow::Result<()> {
    run_server_inner(
        PlaygroundOpenTarget::Browser,
        workspace_roots,
        playground_dir_override,
        options,
    )
}

fn run_server_inner(
    open_target: PlaygroundOpenTarget,
    workspace_roots: Vec<PathBuf>,
    playground_dir_override: Option<PathBuf>,
    options: PlaygroundServerOptions,
) -> anyhow::Result<()> {
    let workspace_roots = absolutize_workspace_roots(workspace_roots)?;

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,salsa=warn")),
        )
        .with_ansi(false)
        .init();

    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!(
            panic = %info,
            thread = std::thread::current().name().unwrap_or("<unnamed>"),
            %backtrace,
            "panic"
        );
    }));

    tracing::info!("baml-lsp v{} starting", version());
    #[cfg(feature = "deadlock-watchdog")]
    deadlock_watchdog::spawn();

    let stdlib_dir = resolve_stdlib_dir();
    if let Some(dir) = &stdlib_dir {
        tracing::info!(path = %dir.display(), "stdlib stubs directory");
    }
    let state = GlobalState::with_fs(Executors::native_default(), stdlib_dir, Arc::new(NativeFs));
    let runtime = LspRuntime::new(state)?;
    let tokio_runtime = tokio::runtime::Runtime::new()?;

    let (writer_tx, writer_rx) = crossbeam_channel::bounded::<OutboundFrame>(512);
    let writer_tx = Arc::new(writer_tx);
    let writer_budget = OutboundBudget::new();
    let lsp_sender = Arc::new(native_lsp_sender::NativeLspSender::new(
        &writer_tx,
        &writer_budget,
    ));

    let (broadcast_tx, _) = tokio::sync::broadcast::channel::<WsOutMessage>(64);
    let run_store = Arc::new(bex_events::run::InMemoryRunStore::new(
        bex_events::run::RunRetentionPolicy {
            max_terminal_runs: Some(100),
            ..Default::default()
        },
    ));
    let env_state = Arc::new(PlaygroundEnvState::new(
        broadcast_tx.clone(),
        run_store.clone(),
        Arc::new(PlaygroundSessionStore::default()),
    ));
    let io_state = Arc::new(PlaygroundIoState::new(
        broadcast_tx.clone(),
        run_store.clone(),
    ));
    let platform = Arc::new(PlaygroundPlatform::new(
        broadcast_tx.clone(),
        run_store.clone(),
        env_state.clone(),
        io_state.clone(),
    ));

    let (playground_listener, playground_port) = match tokio_runtime.block_on(async {
        match options.port {
            Some(port) => playground_server::bind_exact_port(port)
                .await
                .map(|listener| (listener, port)),
            None => playground_server::pick_port(4265, 100).await,
        }
    }) {
        Ok((listener, port)) => (Some(listener), port),
        Err(error) => {
            if open_target == PlaygroundOpenTarget::Browser {
                return Err(error);
            }
            tracing::error!("Could not find a playground port: {error}");
            (None, 0)
        }
    };
    if let Some(announce) = options.on_listening {
        announce(playground_port);
    }

    let current_open_target: playground_sender::SharedOpenTarget =
        Arc::new(std::sync::Mutex::new(None));
    let playground_sender = Arc::new(playground_sender::NativePlaygroundSender::new(
        broadcast_tx.clone(),
        lsp_sender.clone(),
        playground_port,
        open_target == PlaygroundOpenTarget::Browser,
        current_open_target.clone(),
    ));

    let runtimes = Arc::new(engine::RuntimeRegistry::default());
    let seam = PlaygroundSeam::new(
        runtime.clone(),
        runtimes,
        playground_sender.clone(),
        env_state.clone(),
        platform,
    );
    {
        let _enter = tokio_runtime.enter();
        seam.spawn_source_pipeline();
    }

    let panel_sender = playground_sender.clone();
    runtime
        .owner()
        .post(OwnerEvent::Call(Box::new(move |state| {
            state.set_open_panel_handler(Arc::new(move |request: &baml_lsp::OpenPanelRequest| {
                panel_sender.send_playground_notification(
                    &playground_notify::PlaygroundNotification::OpenPlayground {
                        project: request.project.to_string_lossy().into_owned(),
                        function_name: request.function_name.clone(),
                        test_name: request.test_name.clone(),
                        testset_name: request.testset_name.clone(),
                    },
                );
            }));
        })));

    let doc_mirror: playground_server::DocMirror =
        Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let (lsp_out_tx, _lsp_out_rx) = tokio::sync::broadcast::channel::<OutboundFrame>(256);

    {
        let roots = workspace_roots.clone();
        runtime
            .owner()
            .post(OwnerEvent::Call(Box::new(move |state| {
                for root in &roots {
                    state.add_host_folder(root);
                }
            })));
    }

    let Some(listener) = playground_listener else {
        anyhow::ensure!(
            open_target == PlaygroundOpenTarget::LspClient,
            "could not start the playground server"
        );
        return run_stdio_loop(&runtime, &writer_tx, &writer_budget, writer_rx, &lsp_sender);
    };

    if open_target == PlaygroundOpenTarget::Browser {
        let lsp_out_tx_bridge = lsp_out_tx.clone();
        std::thread::Builder::new()
            .name("lsp-ws-bridge".into())
            .spawn(move || {
                while let Ok(frame) = writer_rx.recv() {
                    let _ = lsp_out_tx_bridge.send(frame);
                }
            })?;

        if options.open_browser
            && let Some(project) = workspace_roots.first()
        {
            playground_sender.send_playground_notification(
                &playground_notify::PlaygroundNotification::OpenPlayground {
                    project: project.to_string_lossy().into_owned(),
                    function_name: None,
                    test_name: None,
                    testset_name: None,
                },
            );
        }

        let _disk_watcher = playground_server::spawn_disk_watcher(
            &workspace_roots,
            lsp_out_tx.clone(),
            writer_budget,
            doc_mirror.clone(),
            runtime.owner().clone(),
        );

        return tokio_runtime.block_on(playground_server::run(
            listener,
            seam,
            broadcast_tx,
            env_state,
            io_state,
            run_store,
            playground_dir_override,
            lsp_out_tx,
            runtime,
            doc_mirror,
            workspace_roots,
            current_open_target,
        ));
    }

    tokio_runtime.spawn(playground_host_task(
        listener,
        seam,
        broadcast_tx,
        env_state,
        io_state,
        run_store,
        playground_dir_override,
        lsp_out_tx,
        runtime.clone(),
        doc_mirror,
        workspace_roots,
        current_open_target,
    ));

    run_stdio_loop(&runtime, &writer_tx, &writer_budget, writer_rx, &lsp_sender)
}

#[allow(clippy::too_many_arguments)]
async fn playground_host_task(
    listener: tokio::net::TcpListener,
    seam: Arc<PlaygroundSeam>,
    broadcast_tx: tokio::sync::broadcast::Sender<WsOutMessage>,
    env_state: Arc<PlaygroundEnvState>,
    io_state: Arc<PlaygroundIoState>,
    run_store: Arc<bex_events::run::InMemoryRunStore>,
    playground_dir_override: Option<PathBuf>,
    lsp_out_tx: tokio::sync::broadcast::Sender<OutboundFrame>,
    runtime: Arc<LspRuntime>,
    doc_mirror: playground_server::DocMirror,
    workspace_roots: Vec<PathBuf>,
    current_open_target: playground_sender::SharedOpenTarget,
) {
    let Err(error) = playground_server::run(
        listener,
        seam,
        broadcast_tx,
        env_state,
        io_state,
        run_store,
        playground_dir_override,
        lsp_out_tx,
        runtime,
        doc_mirror,
        workspace_roots,
        current_open_target,
    )
    .await
    else {
        return;
    };
    if error.is::<playground_server::PlaygroundNotConfigured>() {
        tracing::info!("Playground assets are not configured; running without it: {error}");
    } else {
        tracing::error!("Playground server exited: {error}");
    }
}

fn run_stdio_loop(
    runtime: &Arc<LspRuntime>,
    writer_tx: &Arc<crossbeam_channel::Sender<OutboundFrame>>,
    writer_budget: &Arc<OutboundBudget>,
    writer_rx: crossbeam_channel::Receiver<OutboundFrame>,
    lsp_sender: &Arc<native_lsp_sender::NativeLspSender>,
) -> anyhow::Result<()> {
    let stdio_closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stdio_sender = lsp_sender.clone();
    let stdio_sink: lsp_runtime::Sink = Arc::new(move |message| stdio_sender.deliver(&message));
    let stdio_closed_for_endpoint = stdio_closed.clone();
    let stdio_close: lsp_runtime::Close = Arc::new(move || {
        stdio_closed_for_endpoint.store(true, std::sync::atomic::Ordering::Release);
    });
    let stdio_session = runtime
        .open_session(
            lsp_ingress::TransportKind::Stdio,
            stdio_sink,
            stdio_close,
            None,
        )
        .session_id;

    std::thread::Builder::new()
        .name("lsp-stdout-writer".into())
        .spawn(move || {
            let stdout = std::io::stdout();
            let mut stdout = stdout.lock();
            while let Ok(frame) = writer_rx.recv() {
                if write_frame(&mut stdout, &frame).is_err() {
                    break;
                }
            }
        })?;

    let stdin = std::io::stdin();
    let mut stdin = stdin.lock();

    let mut abnormal_exit = false;
    loop {
        let msg = match read_lsp_message(&mut stdin) {
            Ok(Some(msg)) => msg,
            Ok(None) => break,
            Err(error) => {
                let (code, message, recoverable) = match error {
                    StdioReadError::Parse(message) => (-32700, message, true),
                    StdioReadError::InvalidRequest(message) => (-32600, message, true),
                    StdioReadError::OversizedBody { content_length } => (
                        -32803,
                        format!(
                            "dropped LSP frame of {content_length} bytes \
                             (limit {MAX_STDIO_FRAME_BYTES}); session stays open"
                        ),
                        true,
                    ),
                    StdioReadError::Framing(message) => (-32700, message, false),
                };
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": { "code": code, "message": message },
                });
                let queued = writer_budget
                    .try_raw(&response)
                    .is_some_and(|frame| writer_tx.try_send(frame).is_ok());
                if !queued || !recoverable {
                    break;
                }
                continue;
            }
        };

        let mut terminate = false;
        loop {
            match runtime.submit(stdio_session, msg.clone()) {
                SubmitResult::Accepted | SubmitResult::Dropped => break,
                SubmitResult::Backpressure => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                SubmitResult::Exited { normal } => {
                    abnormal_exit = !normal;
                    terminate = true;
                    break;
                }
                SubmitResult::Closed => {
                    terminate = true;
                    break;
                }
            }
        }
        if terminate || stdio_closed.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
    }

    runtime.close_session(stdio_session);

    if abnormal_exit {
        anyhow::bail!("LSP client sent exit before completing shutdown");
    }

    tracing::info!("LSP server shutting down");
    Ok(())
}

fn absolutize_workspace_roots(workspace_roots: Vec<PathBuf>) -> anyhow::Result<Vec<PathBuf>> {
    if workspace_roots.iter().all(|root| root.is_absolute()) {
        return Ok(workspace_roots);
    }

    let cwd = std::env::current_dir().context("Failed to read current directory")?;
    Ok(workspace_roots
        .into_iter()
        .map(|root| {
            if root.is_absolute() {
                root
            } else {
                cwd.join(root)
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn playground_sys_ops_provide_the_whole_native_platform() {
        let (broadcast_tx, _rx) = tokio::sync::broadcast::channel(8);
        let run_store = Arc::new(bex_events::run::InMemoryRunStore::new(
            bex_events::run::RunRetentionPolicy::default(),
        ));
        let env_state = Arc::new(PlaygroundEnvState::new(
            broadcast_tx.clone(),
            run_store.clone(),
            Arc::new(PlaygroundSessionStore::default()),
        ));
        let io_state = Arc::new(PlaygroundIoState::new(
            broadcast_tx.clone(),
            run_store.clone(),
        ));
        let platform = PlaygroundPlatform::new(broadcast_tx, run_store, env_state, io_state);
        let project = if cfg!(windows) {
            PathBuf::from(r"C:\sysops-test")
        } else {
            PathBuf::from("/sysops-test")
        };
        let sys_ops = Arc::new(platform.for_root(&project));

        let mut db = baml_db::ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db
            .add_source_root(baml_db::SourceRootSpec::new(
                project.clone(),
                baml_db::SourceRootKind::Workspace,
            ))
            .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
        db.add_or_update_file_in(
            root,
            &project.join("main.baml"),
            "function stamp() -> bool throws never {\n    \
             let start = baml.time.Instant.now();\n    \
             start.elapsed().to_milliseconds() >= 0n\n}\n",
        )
        .unwrap();
        let program = db
            .get_bytecode(root)
            .unwrap_or_else(|e| unreachable!("the fixture compiles: {e}"));

        let engine = Arc::new(
            engine::construct_engine_candidate(program, sys_ops, baml_lsp::SourceRevision(1), None)
                .unwrap_or_else(|e| unreachable!("the engine constructs: {e}"))
                .into_engine(),
        );
        let context =
            bex_project::FunctionCallContextBuilder::new(sys_types::CallId::next()).build();
        let value = engine
            .call_function("stamp", Vec::new(), context, true)
            .await
            .expect("a timed function runs on the playground platform");
        assert_eq!(value, bex_project::BexExternalValue::Bool(true));
        bex_project::Bex::shutdown(engine, None).await;
    }

    fn framed(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn stdio_parser_distinguishes_parse_and_invalid_request() {
        let mut malformed = std::io::Cursor::new(framed("{"));
        assert!(matches!(
            read_lsp_message(&mut malformed),
            Err(StdioReadError::Parse(_))
        ));

        let mut invalid = std::io::Cursor::new(framed(r#"{"jsonrpc":"2.0","wat":true}"#));
        assert!(matches!(
            read_lsp_message(&mut invalid),
            Err(StdioReadError::InvalidRequest(_))
        ));

        let mut request = std::io::Cursor::new(framed(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        ));
        assert!(matches!(
            read_lsp_message(&mut request),
            Ok(Some(lsp_server::Message::Request(_)))
        ));
    }

    #[test]
    fn stdio_header_block_is_capped() {
        let mut endless = std::io::Cursor::new(vec![b'X'; 64 * 1024]);
        let error = read_lsp_message(&mut endless).unwrap_err();
        let StdioReadError::Framing(message) = error else {
            panic!("expected a framing error, got {error:?}");
        };
        assert!(message.contains("header block exceeds"), "{message}");

        let mut headers = String::new();
        for index in 0..2000 {
            std::fmt::Write::write_fmt(&mut headers, format_args!("X-Filler-{index}: value\r\n"))
                .unwrap();
        }
        headers.push_str("\r\n");
        let mut many = std::io::Cursor::new(headers.into_bytes());
        assert!(matches!(
            read_lsp_message(&mut many),
            Err(StdioReadError::Framing(_))
        ));
    }

    #[test]
    fn oversized_stdio_body_is_recoverable_per_message() {
        let huge_length = MAX_STDIO_FRAME_BYTES + 1;
        let mut stream = format!("Content-Length: {huge_length}\r\n\r\n").into_bytes();
        stream.extend(std::iter::repeat_n(b'x', huge_length));
        stream.extend(framed(
            r#"{"jsonrpc":"2.0","id":7,"method":"shutdown","params":null}"#,
        ));
        let mut input = std::io::Cursor::new(stream);

        assert!(matches!(
            read_lsp_message(&mut input),
            Err(StdioReadError::OversizedBody { content_length }) if content_length == huge_length
        ));
        let Ok(Some(lsp_server::Message::Request(request))) = read_lsp_message(&mut input) else {
            panic!("the frame after an oversized body must parse");
        };
        assert_eq!(request.method, "shutdown");
    }

    #[test]
    fn outbound_frames_share_bytes_and_one_budget_charge() {
        let budget = OutboundBudget::new();
        let frame = budget
            .try_message(&lsp_server::Message::Notification(
                lsp_server::Notification::new(
                    "window/logMessage".to_string(),
                    serde_json::json!({ "type": 3, "message": "hello" }),
                ),
            ))
            .unwrap();
        let used_with_one = budget.used.load(std::sync::atomic::Ordering::Acquire);
        assert_eq!(used_with_one, frame.bytes().len());
        assert!(!frame.is_response());
        let value: serde_json::Value = serde_json::from_slice(frame.bytes()).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");

        let clone = frame.clone();
        assert_eq!(
            budget.used.load(std::sync::atomic::Ordering::Acquire),
            used_with_one
        );
        drop(frame);
        assert_eq!(
            budget.used.load(std::sync::atomic::Ordering::Acquire),
            used_with_one
        );
        drop(clone);
        assert_eq!(budget.used.load(std::sync::atomic::Ordering::Acquire), 0);
    }

    #[test]
    fn oversized_outbound_frame_is_rejected_by_the_budget() {
        let budget = OutboundBudget::new();
        let oversized = lsp_server::Message::Notification(lsp_server::Notification::new(
            "test/oversized".to_string(),
            serde_json::Value::String("x".repeat(MAX_OUTBOUND_FRAME_BYTES + 1)),
        ));
        assert_eq!(
            budget.try_message(&oversized).unwrap_err(),
            OutboundReserveError::Oversized
        );
        assert_eq!(budget.used.load(std::sync::atomic::Ordering::Acquire), 0);
    }

    #[test]
    fn raw_stdio_error_uses_null_id_and_content_length() {
        let value = serde_json::json!({
            "jsonrpc": "2.0",
            "id": serde_json::Value::Null,
            "error": { "code": -32700, "message": "Parse error" },
        });
        let budget = OutboundBudget::new();
        let frame = budget.try_raw(&value).unwrap();
        let mut output = Vec::new();
        write_frame(&mut output, &frame).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.starts_with("Content-Length: "));
        assert!(output.contains("\r\n\r\n"));
        assert!(output.contains(r#""id":null"#));
        assert!(output.contains(r#""code":-32700"#));
    }

    #[test]
    fn absolutize_workspace_roots_makes_relative_paths_absolute() {
        let cwd = std::env::current_dir().expect("cwd should be available");
        let absolute = cwd.join("already-absolute");

        let roots =
            absolutize_workspace_roots(vec![PathBuf::from("relative-workspace"), absolute.clone()])
                .expect("workspace roots should absolutize");

        assert_eq!(roots, vec![cwd.join("relative-workspace"), absolute]);
    }

    #[tokio::test]
    async fn playground_engines_resolve_paths_against_their_own_project() {
        let (broadcast_tx, _rx) = tokio::sync::broadcast::channel(8);
        let run_store = Arc::new(bex_events::run::InMemoryRunStore::new(
            bex_events::run::RunRetentionPolicy::default(),
        ));
        let env_state = Arc::new(PlaygroundEnvState::new(
            broadcast_tx.clone(),
            run_store.clone(),
            Arc::new(PlaygroundSessionStore::default()),
        ));
        let io_state = Arc::new(PlaygroundIoState::new(
            broadcast_tx.clone(),
            run_store.clone(),
        ));
        let platform = PlaygroundPlatform::new(broadcast_tx, run_store, env_state, io_state);

        let process_dir = std::env::current_dir().expect("cwd should be available");
        let mut engines = Vec::new();
        for note in ["first", "second"] {
            let project = tempfile::tempdir().expect("temp project");
            let root = project
                .path()
                .canonicalize()
                .expect("temp project canonicalizes");
            std::fs::write(root.join("note.txt"), note).expect("note written");

            let mut db = baml_db::ProjectDatabase::new();
            db.ensure_stdlib_sources();
            let package = db
                .add_source_root(baml_db::SourceRootSpec::new(
                    root.clone(),
                    baml_db::SourceRootKind::Workspace,
                ))
                .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
            db.add_or_update_file_in(
                package,
                &root.join("main.baml"),
                "function note() -> string throws baml.errors.Io | baml.errors.ParseError {\n    \
                 baml.fs.read(\"note.txt\")\n}\n",
            )
            .unwrap();
            let program = db
                .get_bytecode(package)
                .unwrap_or_else(|e| unreachable!("the fixture compiles: {e}"));
            let engine = engine::construct_engine_candidate(
                program,
                Arc::new(platform.for_root(&root)),
                baml_lsp::SourceRevision(1),
                None,
            )
            .unwrap_or_else(|e| unreachable!("the engine constructs: {e}"))
            .into_engine();
            engines.push((project, Arc::new(engine), note));
        }

        for (_project, engine, note) in &engines {
            let context =
                bex_project::FunctionCallContextBuilder::new(sys_types::CallId::next()).build();
            let value = engine
                .call_function("note", Vec::new(), context, true)
                .await
                .unwrap_or_else(|e| unreachable!("the note reads: {e:?}"));
            let bex_engine::BexExternalValue::String(read) = value else {
                unreachable!("note() returns a string, got {value:?}");
            };
            assert_eq!(read.to_string(), *note);
        }
        assert_eq!(
            std::env::current_dir().expect("cwd should be available"),
            process_dir,
            "serving a project must not change the process's directory"
        );
    }
}
