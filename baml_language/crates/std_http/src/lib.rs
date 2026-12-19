#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::http::_ResponseBody {
        type Marker = crate::bindings::http::_ResponseBody::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_SseState {
        type Marker = crate::bindings::http::_SseState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_ServerState {
        type Marker = crate::bindings::http::_ServerState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::http::_TlsKeys {
        type Marker = crate::bindings::http::_TlsKeys::Instance;
    }

    #[cfg(not(target_family = "wasm"))]
    mod fetch_backing {
        use crate::{bindings::http, fetch::http as fetch};

        impl ::baml_native_rt::RustClassBacking for fetch::_ResponseBody {
            type Marker = http::_ResponseBody::Instance;
        }
        impl ::baml_native_rt::RustClassBacking for fetch::_SseState {
            type Marker = http::_SseState::Instance;
        }
        impl ::baml_native_rt::RustClassBacking for fetch::_ServerState {
            type Marker = http::_ServerState::Instance;
        }
        impl ::baml_native_rt::RustClassBacking for fetch::_TlsKeys {
            type Marker = http::_TlsKeys::Instance;
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
pub use native::{Natives, http};

#[cfg(any(test, target_family = "wasm"))]
#[cfg_attr(not(target_family = "wasm"), allow(unreachable_pub))]
mod fetch;
use std::time::Duration;

use baml_native_rt::BigInt;
#[cfg(target_family = "wasm")]
pub use fetch::{Natives, http};

use crate::bindings::time::Duration as BamlDuration;

pub(crate) fn optional_timeout_from_le_bytes(bytes: &[u8]) -> Option<Duration> {
    let &last = bytes.last()?;
    if (last & 0x80) != 0 {
        return None;
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Some(Duration::from_nanos(u64::MAX));
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    let val = u64::from_le_bytes(buf);
    (val > 0).then(|| Duration::from_nanos(val))
}

pub(crate) fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

pub(crate) fn collect_response_headers<'a>(
    headers: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<(String, String)> {
    let mut grouped: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        let key = name.to_lowercase();
        let val = value.to_string();
        if let Some(existing) = grouped.iter_mut().find(|(k, _)| k == &key) {
            existing.1.push_str(", ");
            existing.1.push_str(&val);
        } else {
            grouped.push((key, val));
        }
    }
    grouped
}

pub(crate) mod messages {
    pub(crate) const BODY_CONSUMED: &str = "Response body has already been consumed";

    pub(crate) const NO_METHOD: &str = "Invalid HTTP method '': the request has no method set";

    pub(crate) const SSE_ERROR_BODY_LIMIT: usize = 8 * 1024;

    pub(crate) fn sse_status_error(status: i64, body: &str) -> String {
        format!("SSE request failed with status {status}: {body}")
    }
}

pub(crate) mod sse {
    use std::{fmt::Write as _, sync::Arc};

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct SseEvent {
        pub(crate) event: String,
        pub(crate) data: String,
        pub(crate) id: Option<Arc<str>>,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(crate) struct SseFeedResult {
        pub(crate) events: Vec<SseEvent>,
        pub(crate) error: Option<String>,
        pub(crate) has_more: bool,
    }

    const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
    pub(crate) const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;
    pub(crate) const MAX_SSE_EVENT_BYTES: usize = 16 * 1024 * 1024;
    pub(crate) const MAX_SSE_BATCH_BYTES: usize = 16 * 1024 * 1024;
    const SSE_EVENT_OVERHEAD_BYTES: usize = 64;

    #[derive(Default)]
    pub(crate) struct SseParser {
        buffer: Vec<u8>,
        scan_pos: usize,
        bom_checked: bool,
        event_type: String,
        data: String,
        has_data: bool,
        event_bytes: usize,
        id: Option<Arc<str>>,
    }

    enum DispatchOutcome {
        Done,
        PauseForNextBatch,
        Overflow(String),
    }

    impl SseParser {
        pub(crate) fn reset(&mut self) {
            *self = Self::default();
        }

        fn clear_on_overflow(&mut self) {
            self.buffer.clear();
            self.scan_pos = 0;
            self.event_type.clear();
            self.data.clear();
            self.has_data = false;
            self.event_bytes = 0;
        }

        #[cfg(test)]
        pub(crate) fn feed(&mut self, chunk: &[u8]) -> SseFeedResult {
            self.feed_chunk(chunk, false)
        }

        pub(crate) fn feed_chunk(&mut self, chunk: &[u8], eof: bool) -> SseFeedResult {
            self.buffer.extend_from_slice(chunk);
            if eof {
                self.mark_eof();
            }
            self.parse_batch(eof)
        }

        pub(crate) fn mark_eof(&mut self) {
            if !self.buffer.is_empty() && self.buffer.last() != Some(&b'\n') {
                self.buffer.push(b'\n');
            }
        }

        pub(crate) fn drain_batch(&mut self, eof: bool) -> SseFeedResult {
            self.parse_batch(eof)
        }

        pub(crate) fn finish(&mut self) -> SseFeedResult {
            self.mark_eof();
            self.parse_batch(true)
        }

        fn parse_batch(&mut self, eof: bool) -> SseFeedResult {
            if !self.bom_checked {
                if self.buffer.starts_with(&UTF8_BOM) {
                    self.buffer.drain(..3);
                    self.scan_pos = 0;
                    self.bom_checked = true;
                } else if !eof && self.buffer.len() < 3 && UTF8_BOM.starts_with(&self.buffer) {
                    return SseFeedResult::default();
                } else if eof || !self.buffer.is_empty() {
                    self.bom_checked = true;
                }
            }

            let mut events = Vec::new();
            let mut batch_bytes = 0usize;
            let mut pos = 0;
            let mut scan = self.scan_pos.min(self.buffer.len());
            while let Some((rel_end, skip)) = find_line_end(&self.buffer[scan..]) {
                let line_end = scan + rel_end;
                if line_end - pos > MAX_SSE_LINE_BYTES {
                    self.clear_on_overflow();
                    return SseFeedResult {
                        events,
                        error: Some(format!(
                            "SSE line exceeded maximum length of {MAX_SSE_LINE_BYTES} bytes"
                        )),
                        has_more: false,
                    };
                }
                if pos == line_end {
                    match self.try_dispatch(&mut events, &mut batch_bytes) {
                        DispatchOutcome::Done => {
                            pos = line_end + skip;
                            scan = pos;
                            continue;
                        }
                        DispatchOutcome::PauseForNextBatch => {
                            if pos > 0 {
                                self.buffer.drain(..pos);
                            }
                            self.scan_pos = 0;
                            return SseFeedResult {
                                events,
                                error: None,
                                has_more: true,
                            };
                        }
                        DispatchOutcome::Overflow(err) => {
                            return SseFeedResult {
                                events,
                                error: Some(err),
                                has_more: false,
                            };
                        }
                    }
                }
                let line = String::from_utf8_lossy(&self.buffer[pos..line_end]).into_owned();
                pos = line_end + skip;
                scan = pos;
                if let Err(err) = self.process_field_line(&line) {
                    return SseFeedResult {
                        events,
                        error: Some(err),
                        has_more: false,
                    };
                }
            }
            if pos > 0 {
                self.buffer.drain(..pos);
            }
            let effective_len = self.buffer.len() - usize::from(self.buffer.last() == Some(&b'\r'));
            if effective_len > MAX_SSE_LINE_BYTES {
                self.clear_on_overflow();
                return SseFeedResult {
                    events,
                    error: Some(format!(
                        "SSE incomplete line exceeded maximum length of {MAX_SSE_LINE_BYTES} bytes"
                    )),
                    has_more: false,
                };
            }
            self.scan_pos = if self.buffer.last() == Some(&b'\r') {
                self.buffer.len() - 1
            } else {
                self.buffer.len()
            };
            if eof {
                match self.try_dispatch(&mut events, &mut batch_bytes) {
                    DispatchOutcome::Done => {}
                    DispatchOutcome::PauseForNextBatch => {
                        return SseFeedResult {
                            events,
                            error: None,
                            has_more: true,
                        };
                    }
                    DispatchOutcome::Overflow(err) => {
                        return SseFeedResult {
                            events,
                            error: Some(err),
                            has_more: false,
                        };
                    }
                }
            }
            SseFeedResult {
                events,
                error: None,
                has_more: false,
            }
        }

        fn try_dispatch(
            &mut self,
            events: &mut Vec<SseEvent>,
            batch_bytes: &mut usize,
        ) -> DispatchOutcome {
            if !self.has_data {
                self.event_type.clear();
                self.event_bytes = 0;
                return DispatchOutcome::Done;
            }
            let event_len = if self.event_type.is_empty() {
                "message".len()
            } else {
                self.event_type.len()
            };
            let id_len = self.id.as_deref().map_or(0, str::len);
            let event_cost = event_len
                .saturating_add(self.data.len())
                .saturating_add(id_len)
                .saturating_add(SSE_EVENT_OVERHEAD_BYTES);
            if event_cost > MAX_SSE_BATCH_BYTES {
                self.clear_on_overflow();
                return DispatchOutcome::Overflow(format!(
                    "SSE event exceeded maximum size of {MAX_SSE_BATCH_BYTES} bytes"
                ));
            }
            let next_batch = batch_bytes.saturating_add(event_cost);
            if !events.is_empty() && next_batch > MAX_SSE_BATCH_BYTES {
                return DispatchOutcome::PauseForNextBatch;
            }
            *batch_bytes = next_batch;
            events.push(SseEvent {
                event: if self.event_type.is_empty() {
                    "message".to_string()
                } else {
                    std::mem::take(&mut self.event_type)
                },
                data: std::mem::take(&mut self.data),
                id: self.id.clone(),
            });
            self.has_data = false;
            self.event_type.clear();
            self.event_bytes = 0;
            DispatchOutcome::Done
        }

        fn process_field_line(&mut self, line: &str) -> Result<(), String> {
            if line.starts_with(':') {
                return Ok(());
            }
            let (field, value) = match line.split_once(':') {
                Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                None => (line, ""),
            };
            match field {
                "event" => {
                    self.event_bytes = self
                        .event_bytes
                        .saturating_sub(self.event_type.len())
                        .saturating_add(value.len());
                    if self.event_bytes > MAX_SSE_EVENT_BYTES {
                        self.clear_on_overflow();
                        return Err(format!(
                            "SSE event exceeded maximum size of {MAX_SSE_EVENT_BYTES} bytes"
                        ));
                    }
                    value.clone_into(&mut self.event_type);
                }
                "data" => {
                    let added = value.len().saturating_add(usize::from(self.has_data));
                    self.event_bytes = self.event_bytes.saturating_add(added);
                    if self.event_bytes > MAX_SSE_EVENT_BYTES {
                        self.clear_on_overflow();
                        return Err(format!(
                            "SSE event exceeded maximum size of {MAX_SSE_EVENT_BYTES} bytes"
                        ));
                    }
                    if self.has_data {
                        self.data.push('\n');
                    }
                    self.data.push_str(value);
                    self.has_data = true;
                }
                "id" if !value.contains('\0') => self.id = Some(Arc::<str>::from(value)),
                _ => {}
            }
            Ok(())
        }
    }

    pub(crate) fn write_json_str(out: &mut String, s: &str) {
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\u{08}' => out.push_str("\\b"),
                '\u{0C}' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }

    pub(crate) fn encode_sse_batch(events: &[SseEvent]) -> String {
        let mut out = String::from("[");
        for (i, e) in events.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(r#"{"event":"#);
            write_json_str(&mut out, &e.event);
            out.push_str(r#","data":"#);
            write_json_str(&mut out, &e.data);
            out.push_str(r#","id":"#);
            match e.id.as_deref() {
                Some(id) => write_json_str(&mut out, id),
                None => out.push_str("null"),
            }
            out.push('}');
        }
        out.push(']');
        out
    }

    fn find_line_end(bytes: &[u8]) -> Option<(usize, usize)> {
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                return Some((i, 1));
            }
            if b == b'\r' {
                if i + 1 == bytes.len() {
                    return None;
                }
                let skip = if bytes[i + 1] == b'\n' { 2 } else { 1 };
                return Some((i, skip));
            }
        }
        None
    }
}
