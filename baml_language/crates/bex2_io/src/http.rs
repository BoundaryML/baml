//! Async HTTP client builtins (`baml.http._fetch`, `baml.http._send`,
//! `baml.http.Response.{text, bytes, new}`) backed by a shared lazy
//! `reqwest::Client` (rustls) and zero-copy `ExternalStringObject`/`BytesObject`.

use std::{ffi::c_void, str::FromStr, sync::Arc, time::Duration};

use bex2_heap::{EXTERNAL_STRING_THRESHOLD, OSWorker};
use bex2_heap_types::{
    object::{ClassObject, OSWorkerHeader},
    value::Value,
};
use bex2_scheduler::{extract_delay_nanos, extract_owned_arc};

use crate::{
    operation::{ErrorClasses, IoError, IoPayload, fail_start, start_operation},
    reactor::http_client,
    value_conv::{extract_bytes_arc, extract_string, extract_string_map, read_instance_slot},
};

/// State of a `baml.http.Response._body` handle.
pub enum ResponseBodyState {
    Live(reqwest::Response),
    Buffered(Arc<[u8]>),
    Consumed,
}

/// Native handle stored in slot 3 (`_body`) of `baml.http.Response`.
pub struct HttpResponseBody {
    pub state: tokio::sync::Mutex<ResponseBodyState>,
    pub deadline: Option<tokio::time::Instant>,
}

impl HttpResponseBody {
    pub fn from_live(resp: reqwest::Response, deadline: Option<tokio::time::Instant>) -> Arc<Self> {
        Arc::new(Self {
            state: tokio::sync::Mutex::new(ResponseBodyState::Live(resp)),
            deadline,
        })
    }

    pub fn from_buffered(bytes: Arc<[u8]>) -> Arc<Self> {
        Arc::new(Self {
            state: tokio::sync::Mutex::new(ResponseBodyState::Buffered(bytes)),
            deadline: None,
        })
    }
}

fn optional_duration_from_nanos(val: Value) -> Option<Duration> {
    let nanos = extract_delay_nanos(val);
    if nanos == 0 {
        None
    } else {
        Some(Duration::from_nanos(nanos))
    }
}

fn collect_response_headers(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    let mut grouped: Vec<(String, String)> = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let key = name.as_str().to_lowercase();
        let val = value.to_str().unwrap_or("").to_string();
        if let Some(existing) = grouped.iter_mut().find(|(k, _)| k == &key) {
            existing.1.push_str(", ");
            existing.1.push_str(&val);
        } else {
            grouped.push((key, val));
        }
    }
    grouped
}

async fn execute_http_request(
    method: reqwest::Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
    resp_cls_addr: usize,
) -> Result<IoPayload, IoError> {
    let client = http_client();
    let mut builder = client.request(method, &url);
    for (k, v) in headers {
        builder = builder.header(&k, &v);
    }
    if let Some(b) = body
        && !b.is_empty()
    {
        builder = builder.body(b);
    }
    let request = builder
        .build()
        .map_err(|e| IoError::Io(format!("Failed to build HTTP request for '{url}': {e}")))?;

    let deadline = timeout.map(|d| tokio::time::Instant::now() + d);
    let effective_open_timeout = match (timeout, connect_timeout) {
        (Some(t), Some(c)) => Some((t.min(c), if c < t { "connect_timeout" } else { "timeout" })),
        (Some(t), None) => Some((t, "timeout")),
        (None, Some(c)) => Some((c, "connect_timeout")),
        (None, None) => None,
    };

    let response = if let Some((limit, kind)) = effective_open_timeout {
        match tokio::time::timeout(limit, client.execute(request)).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => {
                if e.is_timeout() {
                    return Err(IoError::Timeout {
                        message: format!("HTTP request to '{url}' timed out: {e}"),
                        timeout_type: kind,
                    });
                }
                return Err(IoError::Io(format!("HTTP request to '{url}' failed: {e}")));
            }
            Err(_) => {
                return Err(IoError::Timeout {
                    message: format!("HTTP request to '{url}' timed out"),
                    timeout_type: kind,
                });
            }
        }
    } else {
        client
            .execute(request)
            .await
            .map_err(|e| IoError::Io(format!("HTTP request to '{url}' failed: {e}")))?
    };

    let status_code = i64::from(response.status().as_u16());
    let final_url = response.url().to_string();
    let resp_headers = collect_response_headers(response.headers());
    let body_handle = HttpResponseBody::from_live(response, deadline);

    Ok(IoPayload::HttpResponse {
        class: resp_cls_addr as *const ClassObject,
        status_code,
        headers: resp_headers,
        url: final_url,
        body: body_handle,
    })
}

/// `baml.http._fetch(url: string, timeout_nanos: bigint, connect_timeout_nanos: bigint) -> Response`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_http_fetch_start(
    worker_header: *mut OSWorkerHeader,
    resp_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    url_hdr: usize,
    url_pay: usize,
    timeout_hdr: usize,
    timeout_pay: usize,
    connect_timeout_hdr: usize,
    connect_timeout_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        ..ErrorClasses::default()
    };
    let Some(url) = extract_string(Value::from_parts(url_hdr, url_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.http.fetch: url must be a string".to_string()),
        );
    };
    let timeout = optional_duration_from_nanos(Value::from_parts(timeout_hdr, timeout_pay));
    let connect_timeout =
        optional_duration_from_nanos(Value::from_parts(connect_timeout_hdr, connect_timeout_pay));
    let resp_cls_addr = resp_cls as usize;

    start_operation(worker, classes, async move {
        execute_http_request(
            reqwest::Method::GET,
            url,
            Vec::new(),
            None,
            timeout,
            connect_timeout,
            resp_cls_addr,
        )
        .await
    })
}

/// `baml.http._send(request: Request, timeout_nanos: bigint, connect_timeout_nanos: bigint) -> Response`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_http_send_start(
    worker_header: *mut OSWorkerHeader,
    resp_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    invalid_arg_cls: *const ClassObject,
    req_hdr: usize,
    req_pay: usize,
    timeout_hdr: usize,
    timeout_pay: usize,
    connect_timeout_hdr: usize,
    connect_timeout_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        invalid_arg: invalid_arg_cls,
        ..ErrorClasses::default()
    };
    let req_val = Value::from_parts(req_hdr, req_pay);
    let Some(method_str) = extract_string(read_instance_slot(req_val, 0)) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.http.send: Request.method must be a string".to_string()),
        );
    };
    if method_str.is_empty() {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.http.send: Request.method cannot be empty".to_string()),
        );
    }
    let Ok(method) = reqwest::Method::from_str(&method_str) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument(format!(
                "baml.http.send: invalid HTTP method `{method_str}`"
            )),
        );
    };
    let Some(url) = extract_string(read_instance_slot(req_val, 1)) else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.http.send: Request.url must be a string".to_string()),
        );
    };
    let headers = extract_string_map(read_instance_slot(req_val, 2));
    let body = extract_string(read_instance_slot(req_val, 3));
    let timeout = optional_duration_from_nanos(Value::from_parts(timeout_hdr, timeout_pay));
    let connect_timeout =
        optional_duration_from_nanos(Value::from_parts(connect_timeout_hdr, connect_timeout_pay));
    let resp_cls_addr = resp_cls as usize;

    start_operation(worker, classes, async move {
        execute_http_request(
            method,
            url,
            headers,
            body,
            timeout,
            connect_timeout,
            resp_cls_addr,
        )
        .await
    })
}

fn extract_response_body_handle(resp_val: Value) -> Option<Arc<HttpResponseBody>> {
    // Response slots: 0=status_code, 1=headers, 2=url, 3=_body.
    let body_slot = read_instance_slot(resp_val, 3);
    extract_owned_arc::<HttpResponseBody>(body_slot)
}

async fn consume_response_bytes(
    body_handle: &Arc<HttpResponseBody>,
) -> Result<(Arc<[u8]>, bool), IoError> {
    let mut guard = body_handle.state.lock().await;
    let state = std::mem::replace(&mut *guard, ResponseBodyState::Consumed);
    match state {
        ResponseBodyState::Buffered(arc) => Ok((arc, true)),
        ResponseBodyState::Consumed => Err(IoError::Io(
            "HTTP response body has already been consumed".to_string(),
        )),
        ResponseBodyState::Live(resp) => {
            let raw_bytes = if let Some(deadline) = body_handle.deadline {
                match tokio::time::timeout_at(deadline, resp.bytes()).await {
                    Ok(Ok(b)) => b,
                    Ok(Err(e)) => {
                        return Err(IoError::Io(format!(
                            "Failed to read HTTP response body: {e}"
                        )));
                    }
                    Err(_) => {
                        return Err(IoError::Timeout {
                            message: "HTTP response body read timed out".to_string(),
                            timeout_type: "timeout",
                        });
                    }
                }
            } else {
                resp.bytes()
                    .await
                    .map_err(|e| IoError::Io(format!("Failed to read HTTP response body: {e}")))?
            };
            let arc: Arc<[u8]> = Arc::from(raw_bytes.as_ref());
            Ok((arc, false))
        }
    }
}

/// `baml.http.Response.text(self) -> string`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_http_response_text_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    resp_hdr: usize,
    resp_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        ..ErrorClasses::default()
    };
    let Some(body_handle) = extract_response_body_handle(Value::from_parts(resp_hdr, resp_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.http.Response.text: invalid response handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let (bytes, is_buffered) = consume_response_bytes(&body_handle).await?;
        if is_buffered {
            std::str::from_utf8(&bytes).map_err(|e| {
                IoError::Io(format!(
                    "Buffered HTTP response body is not valid UTF-8: {e}"
                ))
            })?;
            if bytes.len() >= EXTERNAL_STRING_THRESHOLD {
                Ok(IoPayload::ExternalUtf8(bytes))
            } else {
                let s = std::str::from_utf8(&bytes).unwrap_or("").to_string();
                Ok(IoPayload::String(s))
            }
        } else {
            // Live client responses: zero-copy when valid UTF-8 and >= 4 KiB, else lossy UTF-8.
            match std::str::from_utf8(&bytes) {
                Ok(s) if bytes.len() >= EXTERNAL_STRING_THRESHOLD => {
                    let _ = s;
                    Ok(IoPayload::ExternalUtf8(bytes))
                }
                Ok(s) => Ok(IoPayload::String(s.to_string())),
                Err(_) => {
                    let lossy = String::from_utf8_lossy(&bytes).into_owned();
                    Ok(IoPayload::String(lossy))
                }
            }
        }
    })
}

/// `baml.http.Response.bytes(self) -> uint8array`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_http_response_bytes_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    resp_hdr: usize,
    resp_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        ..ErrorClasses::default()
    };
    let Some(body_handle) = extract_response_body_handle(Value::from_parts(resp_hdr, resp_pay))
    else {
        return fail_start(
            worker,
            classes,
            IoError::Io("baml.http.Response.bytes: invalid response handle".to_string()),
        );
    };

    start_operation(worker, classes, async move {
        let (bytes, _) = consume_response_bytes(&body_handle).await?;
        Ok(IoPayload::Bytes(bytes))
    })
}

/// `baml.http.Response.new(status_code: int, headers: map<string, string>, body: uint8array) -> Response`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_http_response_new_start(
    worker_header: *mut OSWorkerHeader,
    resp_cls: *const ClassObject,
    status_code: i64,
    headers_hdr: usize,
    headers_pay: usize,
    body_hdr: usize,
    body_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let headers = extract_string_map(Value::from_parts(headers_hdr, headers_pay));
    let body_bytes = extract_bytes_arc(Value::from_parts(body_hdr, body_pay))
        .unwrap_or_else(|| Arc::from(&[][..]));
    let resp_cls_addr = resp_cls as usize;

    start_operation(worker, ErrorClasses::default(), async move {
        Ok(IoPayload::HttpResponse {
            class: resp_cls_addr as *const ClassObject,
            status_code,
            headers,
            url: String::new(),
            body: HttpResponseBody::from_buffered(body_bytes),
        })
    })
}
