#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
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

// The exported natives use hyper on native targets and the host's fetch on
// wasm. Native test builds compile both backends and test the host-fetch
// backend against an in-process host, without changing what a native build
// exports.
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

/// Converts signed little-endian two's-complement nanosecond bytes into an
/// optional timeout duration. Non-positive values mean "no timeout" (`None`).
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

/// Lower-cases header names and joins repeated headers with `", "`.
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

/// Errors and limits the native and host-fetch backends share, so both raise
/// the same message for the same mistake.
pub(crate) mod messages {
    /// Reading a response body a second time.
    pub(crate) const BODY_CONSUMED: &str = "Response body has already been consumed";

    /// A request whose method is empty.
    pub(crate) const NO_METHOD: &str = "Invalid HTTP method '': the request has no method set";

    /// How much of a non-2xx body `send_sse` quotes in its error.
    pub(crate) const SSE_ERROR_BODY_LIMIT: usize = 8 * 1024;

    /// The error `send_sse` raises for a non-2xx response, quoting its body.
    pub(crate) fn sse_status_error(status: i64, body: &str) -> String {
        format!("SSE request failed with status {status}: {body}")
    }
}

/// Shared WHATWG-compliant incremental Server-Sent Events parser.
pub(crate) mod sse {
    use std::{fmt::Write as _, sync::Arc};

    /// One parsed Server-Sent Event.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct SseEvent {
        pub(crate) event: String,
        pub(crate) data: String,
        pub(crate) id: Option<Arc<str>>,
    }

    /// Result of parsing up to one bounded batch from [`SseParser`].
    ///
    /// - Complete events parsed before a size limit was exceeded are returned in
    ///   `events` alongside `error = Some(...)` so callers can deliver all valid
    ///   preceding events before surfacing the terminal error.
    /// - When a chunk contains multiple valid events whose combined size exceeds
    ///   [`MAX_SSE_BATCH_BYTES`], parsing pauses cleanly at the event boundary and
    ///   returns `has_more = true` so the caller can deliver the current batch and
    ///   resume into a fresh batch via [`SseParser::drain_batch`] without erroring.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(crate) struct SseFeedResult {
        pub(crate) events: Vec<SseEvent>,
        pub(crate) error: Option<String>,
        pub(crate) has_more: bool,
    }

    const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
    /// Maximum retained byte length of a single incomplete or complete SSE line.
    pub(crate) const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;
    /// Maximum accumulated byte size of one pending SSE event before dispatch.
    pub(crate) const MAX_SSE_EVENT_BYTES: usize = 16 * 1024 * 1024;
    /// Maximum cumulative byte size of all dispatched events returned in one batch.
    /// Guards against CWE-400 amplification (e.g. a large sticky `id:` repeated
    /// across thousands of tiny events in a single chunk) by splitting into
    /// bounded batches rather than aborting valid multi-event chunks.
    pub(crate) const MAX_SSE_BATCH_BYTES: usize = 16 * 1024 * 1024;
    /// Fixed per-event overhead charged against `MAX_SSE_BATCH_BYTES` so bursts
    /// of empty `data:\n\n` events remain bounded in memory as well.
    const SSE_EVENT_OVERHEAD_BYTES: usize = 64;

    /// Incremental WHATWG `text/event-stream` parser:
    /// - Strips a single leading UTF-8 BOM (even when split across chunks).
    /// - Scans buffered lines in `O(N)` time per chunk (single trailing drain).
    /// - Handles `\n`, `\r\n`, and standalone `\r` line endings.
    /// - Joins `data:` lines into one buffer (`data: String`) instead of retaining
    ///   a `Vec<String>` per line (prevents CWE-400 per-line header amplification).
    /// - Enforces bounded incomplete-line, pending-event, and per-batch memory limits.
    #[derive(Default)]
    pub(crate) struct SseParser {
        buffer: Vec<u8>,
        /// First byte in `buffer` not yet scanned for a line terminator.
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
        /// Current batch is full; pause before consuming this event boundary so
        /// the next `drain_batch` call delivers it in a fresh batch.
        PauseForNextBatch,
        Overflow(String),
    }

    impl SseParser {
        /// Releases all buffered bytes, pending event storage, and sticky `id`.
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

        /// Appends `chunk`, optionally marks EOF (flushing any partial final line),
        /// and parses up to one bounded batch.
        pub(crate) fn feed_chunk(&mut self, chunk: &[u8], eof: bool) -> SseFeedResult {
            self.buffer.extend_from_slice(chunk);
            if eof {
                self.mark_eof();
            }
            self.parse_batch(eof)
        }

        /// Marks EOF on the internal buffer so any partial final line is terminated
        /// once before parsing remaining batches (preserving leading BOM detection
        /// so a single-chunk EOF payload starting with a UTF-8 BOM still strips it).
        pub(crate) fn mark_eof(&mut self) {
            if !self.buffer.is_empty() && self.buffer.last() != Some(&b'\n') {
                self.buffer.push(b'\n');
            }
        }

        /// Resumes parsing buffered bytes into a fresh batch after a previous
        /// call returned `has_more = true`.
        pub(crate) fn drain_batch(&mut self, eof: bool) -> SseFeedResult {
            self.parse_batch(eof)
        }

        /// Ends the stream cleanly on EOF: a partial last line is processed and
        /// any pending event is dispatched even without a closing blank line.
        /// Must NOT be called on mid-stream errors or timeouts.
        pub(crate) fn finish(&mut self) -> SseFeedResult {
            self.mark_eof();
            self.parse_batch(true)
        }

        fn parse_batch(&mut self, eof: bool) -> SseFeedResult {
            // WHATWG HTML §9.2.6: strip one leading UTF-8 BOM (U+FEFF) from the stream.
            if !self.bom_checked {
                if self.buffer.starts_with(&UTF8_BOM) {
                    self.buffer.drain(..3);
                    self.scan_pos = 0;
                    self.bom_checked = true;
                } else if !eof && self.buffer.len() < 3 && UTF8_BOM.starts_with(&self.buffer) {
                    // Could still be a partial BOM across chunk boundary; wait for more bytes.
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
                            // Keep this blank line at the head of `self.buffer` so the
                            // next `drain_batch` dispatches the pending event first.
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
            // Exclude a single trailing `\r` held across a chunk boundary for CRLF
            // detection so an exact `MAX_SSE_LINE_BYTES` line ending in `\r\n` does
            // not spuriously overflow.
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
            // Hold a trailing `\r` unscanned so the next chunk determines whether `\n` follows.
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
                    // Account for the joining `\n` between data lines as well.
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

    /// Encodes a batch of events as the JSON array `SseStream.next()` returns:
    /// `[{"event": ..., "data": ..., "id": ...}, ...]`, keys in that order.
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
                // Hold a trailing '\r' until the next chunk shows whether "\n" follows.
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
