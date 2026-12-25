//! Host-overridable system operations (`sysops`) for native Rust SDKs.
//!
//! By default every capability runs in Rust natively (`SysopPolicy::Native`)
//! with a single atomic load on the hot path. Embedders can pass an
//! [`InitConfig`] to `init_with_config(...)` to:
//!
//! - Deny specific capabilities (`SysopPolicy::Denied`, e.g. sandboxing
//!   filesystem or process access).
//! - Provide a fast static environment variable map via
//!   [`InitConfig::with_env_overrides`] (evaluated inside the native runtime
//!   with zero FFI roundtrips).
//! - Intercept HTTP requests, dynamic environment lookups, or raw sysop
//!   events with Rust closures ([`InitConfig::with_http_handler`],
//!   [`InitConfig::with_env_handler`], [`InitConfig::with_raw_sysop_handler`]).

#![allow(unsafe_code)]

use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Flag bit in `baml_lib_config.sysop_flags` indicating `sysop_policy_mask`
/// was explicitly supplied.
pub(crate) const SYSOP_POLICY_SET: u32 = 1;

/// Completion status codes for `baml_lib_sysop_complete`.
pub(crate) const SYSOP_STATUS_DATA: u32 = 0;
pub(crate) const SYSOP_STATUS_END: u32 = 1;
pub(crate) const SYSOP_STATUS_ERROR: u32 = 2;
pub(crate) const SYSOP_STATUS_TIMEOUT: u32 = 3;

pub(crate) type SysopCompleteFn = unsafe extern "C" fn(u32, u32, *const u8, usize) -> i32;

/// Execution policy for a single system capability.
///
/// The numeric values match `baml_lib.h` and `bex2_abi::sysops::SysopPolicy`
/// (2 bits per capability in `sysop_policy_mask`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum SysopPolicy {
    /// Run natively inside the compiled BAML shared library (default).
    #[default]
    Native = 0,
    /// Delegate to a host-supplied handler (or static env override map).
    HostDelegated = 1,
    /// Refuse calls to this capability at runtime.
    Denied = 2,
}

/// System capabilities that can be configured via [`InitConfig`].
///
/// The numeric values match `baml_lib.h` and `bex2_abi::sysops::SysopKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SysopKind {
    Clock = 0,
    Random = 1,
    Output = 2,
    Env = 3,
    Args = 4,
    Filesystem = 5,
    Http = 6,
    WebSocket = 7,
    Net = 8,
    Process = 9,
    RuntimeCompile = 10,
}

impl SysopKind {
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Clock),
            1 => Some(Self::Random),
            2 => Some(Self::Output),
            3 => Some(Self::Env),
            4 => Some(Self::Args),
            5 => Some(Self::Filesystem),
            6 => Some(Self::Http),
            7 => Some(Self::WebSocket),
            8 => Some(Self::Net),
            9 => Some(Self::Process),
            10 => Some(Self::RuntimeCompile),
            _ => None,
        }
    }
}

/// An outgoing HTTP request initiated by BAML code and delegated to the Rust host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// An HTTP response returned by a Rust [`HttpHandler`].
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// Effective response URL (defaults to the request URL when `None`).
    pub url: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Creates an HTTP response with `status` and `body`.
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            url: None,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    /// Appends a response header.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Replaces the response headers.
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.headers = headers;
        self
    }

    /// Sets the effective response URL (for redirects).
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }
}

/// Error returned by a Rust [`HttpHandler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpError {
    pub message: String,
    pub timeout: bool,
}

impl HttpError {
    /// Creates a network or transport error.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            timeout: false,
        }
    }

    /// Creates a timeout error (reported to BAML as a request timeout).
    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            timeout: true,
        }
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HttpError {}

impl From<String> for HttpError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for HttpError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

/// Safe handle passed to a [`RawSysopHandler`] to deliver data or finish an
/// in-flight sysop operation via `baml_lib_sysop_complete`.
#[derive(Clone, Copy)]
pub struct SysopCompleter {
    op_id: u32,
    complete: SysopCompleteFn,
}

impl SysopCompleter {
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn new(op_id: u32, complete: SysopCompleteFn) -> Self {
        Self { op_id, complete }
    }

    /// Returns the operation id assigned by the BAML runtime.
    pub fn op_id(&self) -> u32 {
        self.op_id
    }

    /// Sends a `BAML_LIB_SYSOP_STATUS_DATA` frame.
    pub fn data(&self, bytes: &[u8]) {
        self.send(SYSOP_STATUS_DATA, bytes);
    }

    /// Completes the operation with `BAML_LIB_SYSOP_STATUS_END` and optional final bytes.
    pub fn end(&self, bytes: &[u8]) {
        self.send(SYSOP_STATUS_END, bytes);
    }

    /// Fails the operation with `BAML_LIB_SYSOP_STATUS_ERROR`.
    pub fn error(&self, message: &str) {
        self.send(SYSOP_STATUS_ERROR, message.as_bytes());
    }

    /// Fails the operation with `BAML_LIB_SYSOP_STATUS_TIMEOUT`.
    pub fn timeout(&self, message: &str) {
        self.send(SYSOP_STATUS_TIMEOUT, message.as_bytes());
    }

    fn send(&self, status: u32, bytes: &[u8]) {
        let ptr = if bytes.is_empty() {
            std::ptr::null()
        } else {
            bytes.as_ptr()
        };
        // SAFETY: `ptr` is null when `bytes.len() == 0` or valid for `bytes.len()` bytes
        // for the duration of this FFI call.
        unsafe {
            let _ = (self.complete)(self.op_id, status, ptr, bytes.len());
        }
    }
}

/// Host HTTP client trait for intercepting BAML `baml.http` requests.
///
/// Any `Fn(HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync + 'static`
/// closure implements `HttpClient` automatically via a blanket impl; custom
/// clients (e.g. wrapping `reqwest::blocking::Client` or `ureq::Agent`) can
/// implement this trait directly with zero closure-boxing overhead.
pub trait HttpClient: Send + Sync + 'static {
    /// Executes an HTTP request initiated by BAML code.
    fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError>;
}

impl<F> HttpClient for F
where
    F: Fn(HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync + 'static,
{
    fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        (self)(request)
    }
}

/// Host environment variable provider trait for intercepting BAML `baml.env.get`.
///
/// Any `Fn(&str) -> Option<String> + Send + Sync + 'static` closure implements
/// `EnvProvider` automatically via a blanket impl.
pub trait EnvProvider: Send + Sync + 'static {
    /// Looks up the environment variable named `key`.
    fn get(&self, key: &str) -> Option<String>;
}

impl<F> EnvProvider for F
where
    F: Fn(&str) -> Option<String> + Send + Sync + 'static,
{
    fn get(&self, key: &str) -> Option<String> {
        (self)(key)
    }
}

/// Typed fulfillment mode for `baml.env` (makes `HostDelegated` without a
/// static map or [`EnvProvider`] unrepresentable at compile time).
pub enum EnvMode {
    /// Read directly from the OS environment natively.
    Native,
    /// Read from a static Rust-side override map with zero FFI roundtrips.
    StaticMap(HashMap<String, String>),
    /// Delegate each lookup to a custom [`EnvProvider`].
    Provider(Arc<dyn EnvProvider>),
    /// Deny environment variable access.
    Denied,
}

/// Typed fulfillment mode for `baml.http` (makes `HostDelegated` without an
/// [`HttpClient`] unrepresentable at compile time).
pub enum HttpMode {
    /// Execute HTTP requests natively inside the compiled BAML library.
    Native,
    /// Delegate HTTP requests to a custom [`HttpClient`].
    Client(Arc<dyn HttpClient>),
    /// Deny outbound HTTP requests.
    Denied,
}

/// Typed fulfillment mode for program output (`print` / `eprintln`).
/// Event-loop `HostDelegated` output is intentionally unrepresentable here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    /// Write natively to process stdout / stderr.
    Native,
    /// Deny program output.
    Denied,
}

/// Type-erased handle to a host [`HttpClient`].
pub type HttpHandler = Arc<dyn HttpClient>;

/// Type-erased handle to a host [`EnvProvider`].
pub type EnvHandler = Arc<dyn EnvProvider>;

/// Low-level closure handling raw `BAML_LIB_EVENT_SYSOP` events (for example,
/// `SysopKind::Filesystem` or `SysopKind::WebSocket`).
pub type RawSysopHandler = Arc<dyn Fn(SysopKind, u32, u32, &[u8], SysopCompleter) + Send + Sync>;

/// Configuration passed to `init_with_config` or [`crate::Library::load_with_config`].
#[must_use]
#[derive(Default)]
pub struct InitConfig {
    pub(crate) path: Option<PathBuf>,
    pub(crate) workers: u32,
    pub(crate) max_calls: u32,
    pub(crate) policies: HashMap<SysopKind, SysopPolicy>,
    pub(crate) env_overrides: Option<HashMap<String, String>>,
    pub(crate) env_handler: Option<EnvHandler>,
    pub(crate) http_handler: Option<HttpHandler>,
    pub(crate) raw_handler: Option<RawSysopHandler>,
}

impl fmt::Debug for InitConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitConfig")
            .field("path", &self.path)
            .field("workers", &self.workers)
            .field("max_calls", &self.max_calls)
            .field("policies", &self.policies)
            .field(
                "env_overrides",
                &self.env_overrides.as_ref().map(HashMap::len),
            )
            .field("has_env_handler", &self.env_handler.is_some())
            .field("has_http_handler", &self.http_handler.is_some())
            .field("has_raw_handler", &self.raw_handler.is_some())
            .finish()
    }
}

impl InitConfig {
    /// Creates an empty default configuration (all sysops native, default library path).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the path to the compiled BAML shared library.
    pub fn with_path(mut self, path: impl AsRef<Path>) -> Self {
        self.path = Some(path.as_ref().to_path_buf());
        self
    }

    /// Sets the number of BAML runtime worker threads (`0` = library default).
    pub fn with_workers(mut self, workers: u32) -> Self {
        self.workers = workers;
        self
    }

    /// Sets the maximum number of concurrent BAML calls (`0` = library default).
    pub fn with_max_calls(mut self, max_calls: u32) -> Self {
        self.max_calls = max_calls;
        self
    }

    /// Sets the [`SysopPolicy`] for a single capability.
    pub fn with_sysop_policy(mut self, kind: SysopKind, policy: SysopPolicy) -> Self {
        self.policies.insert(kind, policy);
        self
    }

    /// Sets a static environment variable override map evaluated directly inside
    /// the native runtime (zero FFI roundtrips, no fallback to process env).
    ///
    /// Automatically sets `SysopKind::Env` to `SysopPolicy::HostDelegated`
    /// unless an explicit policy was already configured.
    pub fn with_env_overrides<K, V>(mut self, overrides: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        let map: HashMap<String, String> = overrides
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        self.env_overrides = Some(map);
        self.policies
            .entry(SysopKind::Env)
            .or_insert(SysopPolicy::HostDelegated);
        self
    }

    /// Registers a dynamic environment variable provider implementing [`EnvProvider`].
    ///
    /// Automatically sets `SysopKind::Env` to `SysopPolicy::HostDelegated`.
    pub fn with_env_provider(mut self, provider: impl EnvProvider) -> Self {
        self.env_overrides = None;
        self.env_handler = Some(Arc::new(provider));
        self.policies
            .insert(SysopKind::Env, SysopPolicy::HostDelegated);
        self
    }

    /// Registers a dynamic environment variable lookup closure.
    ///
    /// Automatically sets `SysopKind::Env` to `SysopPolicy::HostDelegated`.
    pub fn with_env_handler(
        self,
        handler: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.with_env_provider(handler)
    }

    /// Configures `baml.env` via a typed [`EnvMode`].
    pub fn with_env_mode(mut self, mode: EnvMode) -> Self {
        match mode {
            EnvMode::Native => {
                self.env_overrides = None;
                self.env_handler = None;
                self.policies.insert(SysopKind::Env, SysopPolicy::Native);
            }
            EnvMode::StaticMap(map) => {
                self.env_handler = None;
                self.env_overrides = Some(map);
                self.policies
                    .insert(SysopKind::Env, SysopPolicy::HostDelegated);
            }
            EnvMode::Provider(provider) => {
                self.env_overrides = None;
                self.env_handler = Some(provider);
                self.policies
                    .insert(SysopKind::Env, SysopPolicy::HostDelegated);
            }
            EnvMode::Denied => {
                self.env_overrides = None;
                self.env_handler = None;
                self.policies.insert(SysopKind::Env, SysopPolicy::Denied);
            }
        }
        self
    }

    /// Registers a host [`HttpClient`] to handle HTTP requests initiated by BAML code.
    ///
    /// Automatically sets `SysopKind::Http` to `SysopPolicy::HostDelegated`.
    pub fn with_http_client(mut self, client: impl HttpClient) -> Self {
        self.http_handler = Some(Arc::new(client));
        self.policies
            .insert(SysopKind::Http, SysopPolicy::HostDelegated);
        self
    }

    /// Registers a Rust closure to handle HTTP requests initiated by BAML code.
    ///
    /// Automatically sets `SysopKind::Http` to `SysopPolicy::HostDelegated`.
    pub fn with_http_handler(
        self,
        handler: impl Fn(HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync + 'static,
    ) -> Self {
        self.with_http_client(handler)
    }

    /// Configures `baml.http` via a typed [`HttpMode`].
    pub fn with_http_mode(mut self, mode: HttpMode) -> Self {
        match mode {
            HttpMode::Native => {
                self.http_handler = None;
                self.policies.insert(SysopKind::Http, SysopPolicy::Native);
            }
            HttpMode::Client(client) => {
                self.http_handler = Some(client);
                self.policies
                    .insert(SysopKind::Http, SysopPolicy::HostDelegated);
            }
            HttpMode::Denied => {
                self.http_handler = None;
                self.policies.insert(SysopKind::Http, SysopPolicy::Denied);
            }
        }
        self
    }

    /// Configures program output (`print` / `eprintln`) via a typed [`OutputMode`].
    pub fn with_output_mode(mut self, mode: OutputMode) -> Self {
        let policy = match mode {
            OutputMode::Native => SysopPolicy::Native,
            OutputMode::Denied => SysopPolicy::Denied,
        };
        self.policies.insert(SysopKind::Output, policy);
        self
    }

    /// Registers a raw sysop event handler for capabilities such as
    /// `SysopKind::Filesystem` or `SysopKind::WebSocket`.
    ///
    /// Combine with [`Self::with_sysop_policy`] to mark the desired capabilities
    /// as [`SysopPolicy::HostDelegated`].
    pub fn with_raw_sysop_handler(
        mut self,
        handler: impl Fn(SysopKind, u32, u32, &[u8], SysopCompleter) + Send + Sync + 'static,
    ) -> Self {
        self.raw_handler = Some(Arc::new(handler));
        self
    }

    /// Returns true if any non-default runtime or sysop option is configured.
    pub(crate) fn has_custom_config(&self) -> bool {
        self.workers != 0
            || self.max_calls != 0
            || !self.policies.is_empty()
            || self.env_overrides.is_some()
            || self.env_handler.is_some()
            || self.http_handler.is_some()
            || self.raw_handler.is_some()
    }

    /// Encodes `(sysop_flags, sysop_policy_mask)` for `baml_lib_config`.
    pub(crate) fn encode_policy(&self) -> (u32, u64) {
        if self.policies.is_empty()
            && self.env_overrides.is_none()
            && self.env_handler.is_none()
            && self.http_handler.is_none()
        {
            return (0, 0);
        }
        let mut mask = 0u64;
        for (&kind, &policy) in &self.policies {
            let shift = u32::from(kind as u8) * 2;
            mask &= !(0b11u64 << shift);
            mask |= u64::from(policy as u8 & 0b11) << shift;
        }
        (SYSOP_POLICY_SET, mask)
    }

    /// Serializes static `env_overrides` as UTF-8 JSON bytes when present.
    pub(crate) fn encode_env_overrides(&self) -> Result<Option<Vec<u8>>, crate::SdkError> {
        let Some(ref map) = self.env_overrides else {
            return Ok(None);
        };
        serde_json::to_vec(map)
            .map(Some)
            .map_err(|e| crate::SdkError::new(format!("cannot encode env_overrides as JSON: {e}")))
    }

    /// Builds the runtime dispatcher state for dynamic host sysop events.
    pub(crate) fn into_runtime(self) -> SysopRuntime {
        let has_host_delegated = self
            .policies
            .values()
            .any(|&p| p == SysopPolicy::HostDelegated)
            && self.env_overrides.is_none();
        let needs_reader = self.env_handler.is_some()
            || self.http_handler.is_some()
            || self.raw_handler.is_some()
            || has_host_delegated;
        SysopRuntime {
            env_handler: self.env_handler,
            http_handler: self.http_handler,
            raw_handler: self.raw_handler,
            needs_reader,
        }
    }
}

/// Dispatcher owned by a loaded library image (`Shared`) for `BAML_LIB_EVENT_SYSOP`.
#[derive(Default)]
pub(crate) struct SysopRuntime {
    env_handler: Option<EnvHandler>,
    http_handler: Option<HttpHandler>,
    raw_handler: Option<RawSysopHandler>,
    needs_reader: bool,
}

impl SysopRuntime {
    /// Whether the event reader thread should start eagerly at library init
    /// so synchronous calls can also have delegated sysops serviced.
    pub(crate) fn needs_reader(&self) -> bool {
        self.needs_reader
    }

    /// Dispatches one `BAML_LIB_EVENT_SYSOP` event without blocking the event thread.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn dispatch(
        &self,
        op_id: u32,
        kind_raw: u32,
        verb: u32,
        bytes: &[u8],
        complete: SysopCompleteFn,
    ) {
        let completer = SysopCompleter::new(op_id, complete);
        let Some(kind) = SysopKind::from_raw(kind_raw) else {
            completer.error(&format!("unknown sysop kind {kind_raw}"));
            return;
        };

        match kind {
            SysopKind::Env => self.dispatch_env(verb, bytes, completer),
            SysopKind::Http => self.dispatch_http(verb, bytes, completer),
            other => self.dispatch_raw(other, verb, bytes, completer),
        }
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn dispatch_env(&self, verb: u32, bytes: &[u8], completer: SysopCompleter) {
        if verb == 0
            && let Some(handler) = self.env_handler.clone()
        {
            let key = String::from_utf8_lossy(bytes).into_owned();
            std::thread::spawn(move || {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.get(&key))) {
                    Ok(Some(val)) => completer.data(val.as_bytes()),
                    Ok(None) => completer.end(&[]),
                    Err(_) => completer.error("Rust host env handler panicked"),
                }
            });
            return;
        }
        self.dispatch_raw(SysopKind::Env, verb, bytes, completer);
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn dispatch_http(&self, verb: u32, bytes: &[u8], completer: SysopCompleter) {
        if let Some(handler) = self.http_handler.clone() {
            match verb {
                // start: u32_le json_len + JSON({method, url, headers}) + body
                0 => {
                    let req = match parse_http_request(bytes) {
                        Ok(req) => req,
                        Err(msg) => {
                            completer.error(&msg);
                            return;
                        }
                    };
                    let req_url = req.url.clone();
                    std::thread::spawn(move || {
                        let outcome =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                handler.send(req)
                            }));
                        match outcome {
                            Ok(Ok(resp)) => {
                                let head = serde_json::json!({
                                    "status": resp.status,
                                    "url": resp.url.as_deref().unwrap_or(&req_url),
                                    "headers": resp.headers,
                                });
                                match serde_json::to_vec(&head) {
                                    Ok(head_bytes) => {
                                        completer.data(&head_bytes);
                                        completer.end(&resp.body);
                                    }
                                    Err(e) => {
                                        completer.error(&format!(
                                            "cannot encode HTTP response head: {e}"
                                        ));
                                    }
                                }
                            }
                            Ok(Err(err)) => {
                                if err.timeout {
                                    completer.timeout(&err.message);
                                } else {
                                    completer.error(&err.message);
                                }
                            }
                            Err(_) => completer.error("Rust host HTTP handler panicked"),
                        }
                    });
                }
                // pull / abort: buffered handler already completed on start.
                1 | 2 => {}
                _ => completer.error(&format!("unknown HTTP sysop verb {verb}")),
            }
            return;
        }
        self.dispatch_raw(SysopKind::Http, verb, bytes, completer);
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn dispatch_raw(&self, kind: SysopKind, verb: u32, bytes: &[u8], completer: SysopCompleter) {
        let Some(handler) = self.raw_handler.clone() else {
            completer.error(&format!(
                "no Rust host sysop handler registered for {kind:?}"
            ));
            return;
        };
        let payload = bytes.to_vec();
        let op_id = completer.op_id();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handler(kind, verb, op_id, &payload, completer);
            }));
            if outcome.is_err() {
                completer.error(&format!("Rust raw sysop handler for {kind:?} panicked"));
            }
        });
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse_http_request(bytes: &[u8]) -> Result<HttpRequest, String> {
    if bytes.len() < 4 {
        return Err("truncated HTTP sysop payload".to_string());
    }
    let json_len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let body_offset = 4usize
        .checked_add(json_len)
        .ok_or_else(|| "HTTP sysop header length overflow".to_string())?;
    if body_offset > bytes.len() {
        return Err("truncated HTTP sysop header JSON".to_string());
    }
    let head: serde_json::Value = serde_json::from_slice(&bytes[4..body_offset])
        .map_err(|e| format!("invalid HTTP sysop header JSON: {e}"))?;
    let method = head["method"].as_str().unwrap_or("GET").to_string();
    let url = head["url"].as_str().unwrap_or_default().to_string();
    let headers = head["headers"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|pair| {
                    let pair = pair.as_array()?;
                    if pair.len() >= 2 {
                        Some((pair[0].as_str()?.to_string(), pair[1].as_str()?.to_string()))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let body = bytes[body_offset..].to_vec();
    Ok(HttpRequest {
        method,
        url,
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_mask_encoding_matches_abi_layout() {
        let cfg = InitConfig::new()
            .with_sysop_policy(SysopKind::Env, SysopPolicy::HostDelegated)
            .with_sysop_policy(SysopKind::Filesystem, SysopPolicy::Denied)
            .with_sysop_policy(SysopKind::Http, SysopPolicy::HostDelegated);
        let (flags, mask) = cfg.encode_policy();
        assert_eq!(flags, SYSOP_POLICY_SET);
        assert_eq!((mask >> (3 * 2)) & 0b11, 1); // Env = HostDelegated
        assert_eq!((mask >> (5 * 2)) & 0b11, 2); // Filesystem = Denied
        assert_eq!((mask >> (6 * 2)) & 0b11, 1); // Http = HostDelegated
        assert_eq!(mask & 0b11, 0); // Clock = Native
    }

    #[test]
    fn default_config_leaves_policy_unset() {
        let cfg = InitConfig::new();
        assert!(!cfg.has_custom_config());
        assert_eq!(cfg.encode_policy(), (0, 0));
        assert_eq!(cfg.encode_env_overrides().unwrap(), None);
    }

    #[test]
    fn env_overrides_auto_enables_host_delegated_without_reader() {
        let cfg = InitConfig::new().with_env_overrides([("API_KEY", "secret")]);
        assert!(cfg.has_custom_config());
        let (flags, mask) = cfg.encode_policy();
        assert_eq!(flags, SYSOP_POLICY_SET);
        assert_eq!((mask >> (3 * 2)) & 0b11, 1);
        let raw = cfg.encode_env_overrides().unwrap().unwrap();
        let parsed: HashMap<String, String> = serde_json::from_slice(&raw).unwrap();
        assert_eq!(parsed.get("API_KEY").map(String::as_str), Some("secret"));
        assert!(!cfg.into_runtime().needs_reader());
    }

    #[test]
    fn parse_http_request_roundtrip() {
        let head = serde_json::json!({
            "method": "POST",
            "url": "https://example.test/v1",
            "headers": [["content-type", "application/json"], ["x-test", "1"]],
        });
        let head_bytes = serde_json::to_vec(&head).unwrap();
        let mut payload = Vec::new();
        payload.extend_from_slice(&u32::try_from(head_bytes.len()).unwrap().to_le_bytes());
        payload.extend_from_slice(&head_bytes);
        payload.extend_from_slice(b"{\"hello\":true}");

        let req = parse_http_request(&payload).unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.url, "https://example.test/v1");
        assert_eq!(
            req.headers,
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("x-test".to_string(), "1".to_string()),
            ]
        );
        assert_eq!(req.body, b"{\"hello\":true}");
    }
}
