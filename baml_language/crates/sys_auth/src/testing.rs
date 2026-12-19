use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use indexmap::IndexMap;
use sys_types::{
    OpOutput,
    generated::owned::http::Response,
    resource::HttpBodyResource,
    runtime_io::{RuntimeIo, RuntimeIoError},
};

#[derive(Default)]
pub(crate) struct Calls {
    env: AtomicUsize,
    fs: AtomicUsize,
    http: AtomicUsize,
}

impl Calls {
    pub(crate) fn total(&self) -> usize {
        self.env.load(Ordering::SeqCst)
            + self.fs.load(Ordering::SeqCst)
            + self.http.load(Ordering::SeqCst)
    }
}

pub(crate) struct StubIo {
    env: HashMap<String, String>,
    files: HashMap<String, String>,
    http_status: i64,
    http_body: String,
    calls: Arc<Calls>,
}

impl StubIo {
    pub(crate) fn new() -> Self {
        Self {
            env: HashMap::new(),
            files: HashMap::new(),
            http_status: 404,
            http_body: String::new(),
            calls: Arc::new(Calls::default()),
        }
    }

    pub(crate) fn env(mut self, key: &str, value: &str) -> Self {
        self.env.insert(key.to_string(), value.to_string());
        self
    }

    pub(crate) fn file(mut self, path: &str, contents: &str) -> Self {
        self.files.insert(path.to_string(), contents.to_string());
        self
    }

    pub(crate) fn http(mut self, status: i64, body: &str) -> Self {
        self.http_status = status;
        self.http_body = body.to_string();
        self
    }

    pub(crate) fn call_counter(&self) -> Arc<Calls> {
        self.calls.clone()
    }

    pub(crate) fn arc(self) -> Arc<dyn RuntimeIo> {
        Arc::new(self)
    }
}

impl RuntimeIo for StubIo {
    fn env_get(
        &self,
        key: String,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, RuntimeIoError>> + Send + '_>> {
        self.calls.env.fetch_add(1, Ordering::SeqCst);
        let value = self.env.get(&key).cloned();
        Box::pin(async move { Ok(value) })
    }

    fn fs_read(
        &self,
        path: String,
    ) -> Pin<Box<dyn Future<Output = Result<String, RuntimeIoError>> + Send + '_>> {
        self.calls.fs.fetch_add(1, Ordering::SeqCst);
        let contents = self.files.get(&path).cloned();
        Box::pin(async move {
            contents.ok_or_else(|| RuntimeIoError::Other(format!("no such file: {path}")))
        })
    }

    fn http__send(
        &self,
        _request: sys_types::generated::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
    ) -> Pin<Box<dyn Future<Output = Result<Response, RuntimeIoError>> + Send + '_>> {
        self.calls.http.fetch_add(1, Ordering::SeqCst);
        let status_code = self.http_status;
        let body = self.http_body.clone();
        Box::pin(async move {
            Ok(Response {
                status_code,
                headers: IndexMap::new(),
                url: String::new(),
                _body: Arc::new(StubBody(body)),
            })
        })
    }
}

fn read_only_body() -> sys_types::VmBamlError {
    sys_types::VmBamlError::Io {
        message: "a received response's body is read-only".to_string(),
    }
}

struct StubBody(String);

impl HttpBodyResource for StubBody {
    fn text(self: Arc<Self>) -> OpOutput<String> {
        OpOutput::ok(self.0.clone())
    }

    fn bytes(self: Arc<Self>) -> OpOutput<Vec<u8>> {
        OpOutput::ok(self.0.clone().into_bytes())
    }

    fn write(self: Arc<Self>, _data: Vec<u8>) -> OpOutput<()> {
        OpOutput::err(read_only_body())
    }

    fn end(self: Arc<Self>) -> OpOutput<()> {
        OpOutput::err(read_only_body())
    }

    fn measure(&self, _meter: &mut sys_types::Meter) {}
}

pub(crate) fn token_response(access_token: &str) -> String {
    serde_json::json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": 3600,
    })
    .to_string()
}

pub(crate) fn authorized_user_json(tag: &str) -> String {
    serde_json::json!({
        "type": "authorized_user",
        "client_id": format!("{tag}-client-id"),
        "client_secret": format!("{tag}-client-secret"),
        "refresh_token": format!("{tag}-refresh-token"),
        "token_uri": "https://fake-oauth.example.com/token",
    })
    .to_string()
}
