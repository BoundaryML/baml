//! Requests through [`HostTransport`], as both suites of host tests make them.

#![allow(clippy::needless_pass_by_value)]

pub(super) use std::time::Duration;
use std::{future::Future, sync::Arc};

pub(super) use ::http::Method;

use super::HostTransport;
use crate::client::{self, ClientRequest};
pub(super) use crate::client::{BodyState, ClientResponse, HttpRequestError, SseReader};

/// Held by every test that installs a fake host.
pub(super) static FAKE_HOST_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn request(
    method: &Method,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> ClientRequest {
    ClientRequest {
        method: method.to_string(),
        url,
        headers,
        body,
        timeout,
        connect_timeout,
    }
}

pub(super) fn execute_http_request(
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> impl Future<Output = Result<ClientResponse, HttpRequestError>> {
    let body = body.unwrap_or_default();
    let request = request(&method, url, headers, body, timeout, connect_timeout);
    async { client::execute(&HostTransport, request).await }
}

pub(super) fn open_sse(
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> impl Future<Output = Result<ClientResponse, HttpRequestError>> {
    let request = request(&method, url, headers, body, timeout, connect_timeout);
    async { client::open_sse(&HostTransport, request).await }
}

pub(super) async fn consume_response_bytes(
    state: Arc<std::sync::Mutex<BodyState>>,
) -> Result<(Vec<u8>, bool), HttpRequestError> {
    client::read_body(&state).await
}
