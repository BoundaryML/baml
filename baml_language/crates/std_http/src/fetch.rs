//! Sends requests through the host (`baml_native_rt::host::http_start`): the
//! page's or Node's `fetch` on wasm, or what an SDK installed where
//! `SysopPolicy::HostDelegated` is set. [`crate::client`] makes the requests.

use std::{
    fmt::Write as _,
    task::{Context, Poll},
};

use baml_native_rt::host::{self, HostOp, Status};
use std_net_policy::{JsonReader, Url, duration_ms, header_text, write_json_str};

use crate::client::{Blob, BodyStream, Hop, HopResponse, SendError, StreamError, Transport};

pub(crate) struct HostTransport;

impl Transport for HostTransport {
    /// Whether a proxy is in between is up to the host.
    type Proxy = std::convert::Infallible;

    fn proxy(&self, _url: &Url) -> Result<Option<Self::Proxy>, String> {
        Ok(None)
    }

    async fn send(&self, hop: Hop<'_, Self::Proxy>) -> Result<HopResponse, SendError> {
        let mut op = host::http_start(&encode_request(&hop));
        let failed =
            |reason: &str| SendError::Io(format!("HTTP request to '{}' failed: {reason}", hop.url));
        let Some(message) = op.next_message().await else {
            return Err(failed("the host ended the request without a response"));
        };
        match message.status {
            Status::Data => {
                let head = decode_response_head(&message.data)
                    .ok_or_else(|| failed("invalid response head"))?;
                Ok(HopResponse {
                    status: head.status,
                    url: head.url,
                    headers: head.headers,
                    body: HostBody {
                        op: Some(op),
                        pulled: false,
                    }
                    .into(),
                })
            }
            Status::Error => Err(failed(&message.text())),
            Status::Timeout if message.data == b"connect_timeout" => Err(SendError::ConnectTimeout),
            Status::Timeout => Err(SendError::Timeout),
            Status::End => Err(failed("the host ended the request without a response")),
        }
    }
}

/// Encodes a request for the host: a little-endian `u32` length, that many
/// bytes of JSON (`method`, `url`, `headers` as `[name, value]` pairs,
/// `timeout_ms`, `connect_timeout_ms`), then the body.
fn encode_request(hop: &Hop<'_, std::convert::Infallible>) -> Vec<u8> {
    let mut json = String::from(r#"{"method":"#);
    write_json_str(&mut json, hop.method);
    json.push_str(r#","url":"#);
    write_json_str(&mut json, &hop.url.request_target());
    json.push_str(r#","headers":["#);
    for (i, (name, value)) in hop.headers.iter().enumerate() {
        json.push_str(if i == 0 { "[" } else { ",[" });
        write_json_str(&mut json, name);
        json.push(',');
        write_json_str(&mut json, value);
        json.push(']');
    }
    json.push(']');
    for (key, limit) in [
        ("timeout_ms", hop.timeout),
        ("connect_timeout_ms", hop.connect_timeout),
    ] {
        let _ = match limit.map(duration_ms) {
            Some(ms) => write!(json, r#","{key}":{ms}"#),
            None => write!(json, r#","{key}":null"#),
        };
    }
    json.push('}');
    let mut request = Vec::with_capacity(4 + json.len() + hop.body.len());
    request.extend_from_slice(&u32::try_from(json.len()).unwrap_or(u32::MAX).to_le_bytes());
    request.extend_from_slice(json.as_bytes());
    request.extend_from_slice(hop.body);
    request
}

struct ResponseHead {
    status: u16,
    url: Option<String>,
    headers: Vec<(String, String)>,
}

/// Decodes `{"status": 200, "url": "...", "headers": [[name, value], ...]}`.
fn decode_response_head(head: &[u8]) -> Option<ResponseHead> {
    let mut json = JsonReader::new(std::str::from_utf8(head).ok()?);
    let (mut status, mut url, mut headers) = (None, None, Vec::new());
    json.each('{', '}', |json| {
        match json.key()?.as_str() {
            "status" => status = json.word()?.parse().ok(),
            "url" if json.peek() == Some('"') => url = Some(json.string()?),
            "headers" if json.peek() != Some('n') => json.each('[', ']', |json| {
                let name = json.eat('[').then(|| json.string())??;
                let value = json.eat(',').then(|| json.string())??;
                headers.push((name, received_text(&value)));
                json.eat(']').then_some(())
            })?,
            _ => json.skip(64)?,
        }
        Some(())
    })?;
    if json.peek().is_some() {
        return None;
    }
    Some(ResponseHead {
        status: status.filter(|status| (100..=999).contains(status))?,
        url: url.filter(|url: &String| !url.is_empty()),
        headers,
    })
}

/// `fetch` shows the bytes of a header value as the characters of the same
/// numbers. A value with others is text the host decoded itself.
fn received_text(value: &str) -> String {
    let bytes: Result<Vec<u8>, _> = value.chars().map(u8::try_from).collect();
    bytes.map_or_else(|_| value.to_string(), |bytes| header_text(&bytes))
}

/// A response body the host holds until it is pulled.
pub(crate) struct HostBody {
    /// `None` once the body ended. Dropping it aborts the request.
    op: Option<HostOp>,
    /// A chunk was asked for and has not arrived.
    pulled: bool,
}

impl BodyStream for HostBody {
    fn poll_chunk(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Blob, StreamError>>> {
        loop {
            let Some(op) = &mut self.op else {
                return Poll::Ready(None);
            };
            if !self.pulled {
                self.pulled = true;
                host::http_pull(op.id(), 1);
            }
            let Poll::Ready(message) = op.poll_message(cx) else {
                return Poll::Pending;
            };
            self.pulled = false;
            let Some(message) = message else {
                self.op = None;
                continue;
            };
            if message.status != Status::Data {
                self.op = None;
            }
            match message.status {
                Status::Error => {
                    return Poll::Ready(Some(Err(StreamError::Io(message.text()))));
                }
                Status::Timeout => return Poll::Ready(Some(Err(StreamError::Timeout))),
                Status::Data | Status::End if message.data.is_empty() => {}
                Status::Data | Status::End => {
                    return Poll::Ready(Some(Ok(Blob::from(message.data))));
                }
            }
        }
    }

    fn is_done(&self) -> bool {
        self.op.is_none()
    }

    fn len_hint(&self) -> Option<u64> {
        None
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "fetch_test_client.rs"]
mod test_client;

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "fetch_tests.rs"]
mod tests;

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "fetch_adversarial_tests.rs"]
mod adversarial_tests;
