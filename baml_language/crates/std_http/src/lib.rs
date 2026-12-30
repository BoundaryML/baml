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

// The exported natives use hyper on native targets (and delegate to `fetch`
// when `SysopPolicy::HostDelegated` is active) and the host's fetch on wasm.
#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
pub use native::{Natives, http};

#[cfg_attr(not(target_family = "wasm"), allow(unreachable_pub, dead_code))]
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

/// A body, or a batch of events, about to be returned to the program: an error
/// if the heap cannot hold it (see [`baml_native_rt::host::payload_fits`]).
pub(crate) fn check_fits(len: usize) -> Result<(), String> {
    if baml_native_rt::host::payload_fits(len) {
        return Ok(());
    }
    Err(format!(
        "Failed to read HTTP response body: its {len} bytes do not fit in the heap; raise the \
         `maxHeapBytes` option"
    ))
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

    // ── AWS EventStream (`application/vnd.amazon.eventstream`) ───────────────

    /// The MIME type of a binary AWS event stream (Bedrock `ConverseStream`).
    pub(crate) const AWS_EVENTSTREAM_CONTENT_TYPE: &str = "application/vnd.amazon.eventstream";
    const EVENTSTREAM_PRELUDE_LEN: usize = 12;
    const EVENTSTREAM_MESSAGE_CRC_LEN: usize = 4;
    const EVENTSTREAM_MIN_FRAME_LEN: usize = EVENTSTREAM_PRELUDE_LEN + EVENTSTREAM_MESSAGE_CRC_LEN;
    /// `EventStream` spec frame ceiling (16 MiB). Larger frames are rejected on
    /// prelude validation before buffering the body.
    pub(crate) const MAX_EVENTSTREAM_FRAME_BYTES: usize = 16 * 1024 * 1024;

    const CRC32_TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0u32;
        while i < 256 {
            let mut crc = i;
            let mut j = 0;
            while j < 8 {
                crc = if (crc & 1) != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
                j += 1;
            }
            table[i as usize] = crc;
            i += 1;
        }
        table
    };

    /// Standard IEEE 802.3 CRC-32 (`0xEDB88320` reflected polynomial).
    pub(crate) fn crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            let idx = usize::from(crc.to_le_bytes()[0] ^ b);
            crc = (crc >> 8) ^ CRC32_TABLE[idx];
        }
        !crc
    }

    fn read_be_u32(bytes: &[u8], at: usize) -> u32 {
        u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    fn skip_header_bytes(headers: &[u8], pos: &mut usize, n: usize) -> Result<(), String> {
        if headers.len() - *pos < n {
            return Err("invalid header value".to_string());
        }
        *pos += n;
        Ok(())
    }

    fn parse_eventstream_prelude(bytes: &[u8]) -> Result<(usize, usize), String> {
        let total_len = read_be_u32(bytes, 0);
        let headers_len = read_be_u32(bytes, 4);
        let actual_crc = read_be_u32(bytes, 8);
        let expected_crc = crc32_ieee(&bytes[..8]);
        if expected_crc != actual_crc {
            return Err(format!(
                "prelude checksum 0x{actual_crc:X} didn't match expected checksum 0x{expected_crc:X}"
            ));
        }
        let total_len =
            usize::try_from(total_len).map_err(|_| "invalid message length".to_string())?;
        let headers_len =
            usize::try_from(headers_len).map_err(|_| "invalid headers length".to_string())?;
        if !(EVENTSTREAM_MIN_FRAME_LEN..=MAX_EVENTSTREAM_FRAME_BYTES).contains(&total_len) {
            return Err(format!("invalid message length: {total_len}"));
        }
        let max_headers_len = total_len - EVENTSTREAM_MIN_FRAME_LEN;
        // A header needs at least 2 bytes (1-byte name length + 1-byte value type),
        // so `headers_len` can be 0 or >= 2, never 1.
        if headers_len == 1 || headers_len > max_headers_len {
            return Err(format!("invalid headers length: {headers_len}"));
        }
        Ok((total_len, headers_len))
    }

    fn decode_eventstream_frame(frame: &[u8], headers_len: usize) -> Result<SseEvent, String> {
        let crc_offset = frame.len() - EVENTSTREAM_MESSAGE_CRC_LEN;
        let actual_crc = read_be_u32(frame, crc_offset);
        let expected_crc = crc32_ieee(&frame[..crc_offset]);
        if expected_crc != actual_crc {
            return Err(format!(
                "message checksum 0x{actual_crc:X} didn't match expected checksum 0x{expected_crc:X}"
            ));
        }

        let headers = &frame[EVENTSTREAM_PRELUDE_LEN..EVENTSTREAM_PRELUDE_LEN + headers_len];
        let payload = &frame[EVENTSTREAM_PRELUDE_LEN + headers_len..crc_offset];

        let mut message_type: Option<&str> = None;
        let mut event_type: Option<&str> = None;
        let mut exception_type: Option<&str> = None;
        let mut error_code: Option<&str> = None;
        let mut error_message: Option<&str> = None;

        let mut pos = 0usize;
        while pos < headers.len() {
            let name_len = usize::from(headers[pos]);
            pos += 1;
            // Need `name_len` bytes for the header name plus 1 byte for the value type tag.
            if headers.len() - pos < name_len + 1 {
                return Err("invalid header name length".to_string());
            }
            let name = std::str::from_utf8(&headers[pos..pos + name_len])
                .map_err(|_| "encountered invalid UTF-8 string".to_string())?;
            pos += name_len;

            let value_type = headers[pos];
            pos += 1;
            match value_type {
                0 | 1 => {}                                        // Bool(true) / Bool(false): 0 bytes
                2 => skip_header_bytes(headers, &mut pos, 1)?,     // Byte
                3 => skip_header_bytes(headers, &mut pos, 2)?,     // Int16
                4 => skip_header_bytes(headers, &mut pos, 4)?,     // Int32
                5 | 8 => skip_header_bytes(headers, &mut pos, 8)?, // Int64 / Timestamp
                9 => skip_header_bytes(headers, &mut pos, 16)?,    // Uuid
                6 | 7 => {
                    // ByteArray (6) / String (7): u16 BE length + value bytes
                    if headers.len() - pos < 2 {
                        return Err("invalid header value".to_string());
                    }
                    let len = usize::from(u16::from_be_bytes([headers[pos], headers[pos + 1]]));
                    pos += 2;
                    if headers.len() - pos < len {
                        return Err("invalid header value".to_string());
                    }
                    let val_bytes = &headers[pos..pos + len];
                    pos += len;
                    if value_type == 7 {
                        let val = std::str::from_utf8(val_bytes)
                            .map_err(|_| "encountered invalid UTF-8 string".to_string())?;
                        match name {
                            ":message-type" if message_type.is_none() => message_type = Some(val),
                            ":event-type" if event_type.is_none() => event_type = Some(val),
                            ":exception-type" if exception_type.is_none() => {
                                exception_type = Some(val);
                            }
                            ":error-code" if error_code.is_none() => error_code = Some(val),
                            ":error-message" if error_message.is_none() => {
                                error_message = Some(val);
                            }
                            _ => {}
                        }
                    }
                }
                other => return Err(format!("invalid header value type: {other}")),
            }
        }

        let payload_str = || String::from_utf8_lossy(payload).into_owned();
        let (event, data) = match message_type.unwrap_or("event") {
            "event" => (event_type.unwrap_or_default().to_owned(), payload_str()),
            "exception" => (
                format!("exception:{}", exception_type.unwrap_or_default()),
                payload_str(),
            ),
            "error" => (
                format!("error:{}", error_code.unwrap_or_default()),
                error_message.unwrap_or_default().to_owned(),
            ),
            other => return Err(format!("unrecognized :message-type {other:?}")),
        };

        Ok(SseEvent {
            event,
            data,
            id: None,
        })
    }

    /// Incremental decoder for binary AWS `EventStream` frames
    /// (`application/vnd.amazon.eventstream`), producing [`SseEvent`]s.
    #[derive(Default)]
    pub(crate) struct AwsEventStreamDecoder {
        buffer: Vec<u8>,
        /// Prefix of `buffer` whose complete frames have already been validated
        /// during an earlier batch pause, avoiding quadratic re-validation on
        /// subsequent `drain_batch` calls.
        validated_len: usize,
    }

    impl AwsEventStreamDecoder {
        pub(crate) fn reset(&mut self) {
            self.buffer.clear();
            self.buffer.shrink_to_fit();
            self.validated_len = 0;
        }

        pub(crate) fn feed_chunk(&mut self, chunk: &[u8], eof: bool) -> SseFeedResult {
            self.buffer.extend_from_slice(chunk);
            self.parse_batch(eof)
        }

        pub(crate) fn drain_batch(&mut self, eof: bool) -> SseFeedResult {
            self.parse_batch(eof)
        }

        pub(crate) fn finish(&mut self) -> SseFeedResult {
            self.parse_batch(true)
        }

        /// Validates every remaining complete frame (and any EOF tail) from
        /// `start` onward so a batch pause never releases earlier events (such
        /// as a Bedrock `metadata` terminal event) ahead of a framing error in
        /// the same feed.
        fn validate_remaining(&mut self, start: usize, eof: bool) -> Result<(), String> {
            let mut scan = start.max(self.validated_len);
            loop {
                let available = &self.buffer[scan..];
                if available.len() < EVENTSTREAM_PRELUDE_LEN {
                    break;
                }
                let (total_len, headers_len) = parse_eventstream_prelude(available)
                    .map_err(|err| format!("malformed AWS event stream: {err}"))?;
                if available.len() < total_len {
                    break;
                }
                let event = decode_eventstream_frame(&available[..total_len], headers_len)
                    .map_err(|err| format!("malformed AWS event stream: {err}"))?;
                let id_len = event.id.as_deref().map_or(0, str::len);
                let event_cost = event
                    .event
                    .len()
                    .saturating_add(event.data.len())
                    .saturating_add(id_len)
                    .saturating_add(SSE_EVENT_OVERHEAD_BYTES);
                if event_cost > MAX_SSE_BATCH_BYTES {
                    return Err(format!(
                        "SSE event exceeded maximum size of {MAX_SSE_BATCH_BYTES} bytes"
                    ));
                }
                scan += total_len;
            }
            if eof && scan < self.buffer.len() {
                let leftover = self.buffer.len() - scan;
                return Err(format!(
                    "malformed AWS event stream: event stream ended inside a frame ({leftover} trailing bytes)"
                ));
            }
            self.validated_len = scan;
            Ok(())
        }

        fn parse_batch(&mut self, eof: bool) -> SseFeedResult {
            let mut events = Vec::new();
            let mut batch_bytes = 0usize;
            let mut offset = 0usize;

            loop {
                let available = &self.buffer[offset..];
                if available.len() < EVENTSTREAM_PRELUDE_LEN {
                    break;
                }
                let (total_len, headers_len) = match parse_eventstream_prelude(available) {
                    Ok(lens) => lens,
                    Err(err) => {
                        self.buffer.clear();
                        self.validated_len = 0;
                        return SseFeedResult {
                            events: Vec::new(),
                            error: Some(format!("malformed AWS event stream: {err}")),
                            has_more: false,
                        };
                    }
                };
                if available.len() < total_len {
                    break;
                }
                let event = match decode_eventstream_frame(&available[..total_len], headers_len) {
                    Ok(event) => event,
                    Err(err) => {
                        self.buffer.clear();
                        self.validated_len = 0;
                        return SseFeedResult {
                            events: Vec::new(),
                            error: Some(format!("malformed AWS event stream: {err}")),
                            has_more: false,
                        };
                    }
                };
                let id_len = event.id.as_deref().map_or(0, str::len);
                let event_cost = event
                    .event
                    .len()
                    .saturating_add(event.data.len())
                    .saturating_add(id_len)
                    .saturating_add(SSE_EVENT_OVERHEAD_BYTES);
                if event_cost > MAX_SSE_BATCH_BYTES {
                    self.buffer.clear();
                    self.validated_len = 0;
                    return SseFeedResult {
                        events: Vec::new(),
                        error: Some(format!(
                            "SSE event exceeded maximum size of {MAX_SSE_BATCH_BYTES} bytes"
                        )),
                        has_more: false,
                    };
                }
                let next_batch = batch_bytes.saturating_add(event_cost);
                if !events.is_empty() && next_batch > MAX_SSE_BATCH_BYTES {
                    if let Err(err) = self.validate_remaining(offset + total_len, eof) {
                        self.buffer.clear();
                        self.validated_len = 0;
                        return SseFeedResult {
                            events: Vec::new(),
                            error: Some(err),
                            has_more: false,
                        };
                    }
                    if offset > 0 {
                        self.buffer.drain(..offset);
                        self.validated_len = self.validated_len.saturating_sub(offset);
                    }
                    return SseFeedResult {
                        events,
                        error: None,
                        has_more: true,
                    };
                }
                batch_bytes = next_batch;
                events.push(event);
                offset += total_len;
            }

            if offset > 0 {
                self.buffer.drain(..offset);
                self.validated_len = self.validated_len.saturating_sub(offset);
            }

            if eof && !self.buffer.is_empty() {
                let leftover = self.buffer.len();
                self.buffer.clear();
                self.validated_len = 0;
                return SseFeedResult {
                    events: Vec::new(),
                    error: Some(format!(
                        "malformed AWS event stream: event stream ended inside a frame ({leftover} trailing bytes)"
                    )),
                    has_more: false,
                };
            }

            SseFeedResult {
                events,
                error: None,
                has_more: false,
            }
        }
    }

    /// Returns the `content-type` response header value (case-insensitive), if present.
    pub(crate) fn content_type_header(headers: &[(String, String)]) -> Option<&str> {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.as_str())
    }

    /// Decodes a streaming response body into [`SseEvent`]s, selecting binary
    /// AWS `EventStream` framing when `Content-Type` is
    /// `application/vnd.amazon.eventstream` (ignoring parameters) and WHATWG
    /// text SSE otherwise.
    pub(crate) enum StreamDecoder {
        Sse(SseParser),
        AwsEventStream(AwsEventStreamDecoder),
    }

    impl StreamDecoder {
        pub(crate) fn for_content_type(content_type: Option<&str>) -> Self {
            let is_eventstream = content_type.is_some_and(|ct| {
                ct.split(';').next().is_some_and(|mime| {
                    mime.trim()
                        .eq_ignore_ascii_case(AWS_EVENTSTREAM_CONTENT_TYPE)
                })
            });
            if is_eventstream {
                Self::AwsEventStream(AwsEventStreamDecoder::default())
            } else {
                Self::Sse(SseParser::default())
            }
        }

        pub(crate) fn reset(&mut self) {
            match self {
                Self::Sse(p) => p.reset(),
                Self::AwsEventStream(d) => d.reset(),
            }
        }

        #[cfg(test)]
        pub(crate) fn feed(&mut self, chunk: &[u8]) -> SseFeedResult {
            self.feed_chunk(chunk, false)
        }

        pub(crate) fn feed_chunk(&mut self, chunk: &[u8], eof: bool) -> SseFeedResult {
            match self {
                Self::Sse(p) => p.feed_chunk(chunk, eof),
                Self::AwsEventStream(d) => d.feed_chunk(chunk, eof),
            }
        }

        pub(crate) fn drain_batch(&mut self, eof: bool) -> SseFeedResult {
            match self {
                Self::Sse(p) => p.drain_batch(eof),
                Self::AwsEventStream(d) => d.drain_batch(eof),
            }
        }

        pub(crate) fn finish(&mut self) -> SseFeedResult {
            match self {
                Self::Sse(p) => p.finish(),
                Self::AwsEventStream(d) => d.finish(),
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn encode_test_eventstream_frame(
        headers: &[(&str, &str)],
        payload: &[u8],
    ) -> Vec<u8> {
        let mut hdr_bytes = Vec::new();
        for &(name, value) in headers {
            hdr_bytes.push(u8::try_from(name.len()).expect("header name fits u8"));
            hdr_bytes.extend_from_slice(name.as_bytes());
            hdr_bytes.push(7); // String
            let val_len = u16::try_from(value.len()).expect("header value fits u16");
            hdr_bytes.extend_from_slice(&val_len.to_be_bytes());
            hdr_bytes.extend_from_slice(value.as_bytes());
        }
        encode_raw_eventstream_frame(&hdr_bytes, payload)
    }

    #[cfg(test)]
    pub(crate) fn encode_raw_eventstream_frame(hdr_bytes: &[u8], payload: &[u8]) -> Vec<u8> {
        let total_len =
            u32::try_from(EVENTSTREAM_MIN_FRAME_LEN + hdr_bytes.len() + payload.len()).unwrap();
        let headers_len = u32::try_from(hdr_bytes.len()).unwrap();
        let mut out = Vec::with_capacity(total_len as usize);
        out.extend_from_slice(&total_len.to_be_bytes());
        out.extend_from_slice(&headers_len.to_be_bytes());
        out.extend_from_slice(&crc32_ieee(&out).to_be_bytes());
        out.extend_from_slice(hdr_bytes);
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc32_ieee(&out).to_be_bytes());
        out
    }

    #[cfg(test)]
    mod eventstream_tests {
        use super::*;

        #[test]
        fn crc32_matches_ieee_standard_vectors() {
            assert_eq!(crc32_ieee(b""), 0x0000_0000);
            assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        }

        #[test]
        fn content_type_dispatch_selects_eventstream_or_sse() {
            let frame = encode_test_eventstream_frame(
                &[(":event-type", "messageStop"), (":message-type", "event")],
                br#"{"stopReason":"end_turn"}"#,
            );
            for ct in [
                "application/vnd.amazon.eventstream",
                "Application/VND.Amazon.EventStream; charset=utf-8",
                "  application/vnd.amazon.eventstream ; version=1 ",
            ] {
                let mut dec = StreamDecoder::for_content_type(Some(ct));
                let res = dec.feed_chunk(&frame, true);
                assert!(res.error.is_none(), "{ct}: {:?}", res.error);
                assert_eq!(res.events.len(), 1, "{ct}");
                assert_eq!(res.events[0].event, "messageStop");
                assert_eq!(res.events[0].data, r#"{"stopReason":"end_turn"}"#);
                assert_eq!(res.events[0].id, None);
            }
            for ct in [None, Some("text/event-stream"), Some("application/json")] {
                let mut dec = StreamDecoder::for_content_type(ct);
                let res = dec.feed_chunk(b"event: ping\ndata: 1\n\n", true);
                assert!(res.error.is_none(), "{ct:?}: {:?}", res.error);
                assert_eq!(res.events.len(), 1, "{ct:?}");
                assert_eq!(res.events[0].event, "ping");
                assert_eq!(res.events[0].data, "1");
            }
        }

        #[test]
        fn decodes_event_exception_error_and_default_message_types() {
            let mut stream = Vec::new();
            // Explicit :message-type = "event"
            stream.extend(encode_test_eventstream_frame(
                &[
                    (":event-type", "contentBlockDelta"),
                    (":content-type", "application/json"),
                    (":message-type", "event"),
                ],
                br#"{"delta":{"text":"hi"}}"#,
            ));
            // Omitted :message-type defaults to "event"
            stream.extend(encode_test_eventstream_frame(
                &[(":event-type", "metadata")],
                br#"{"usage":{"inputTokens":1}}"#,
            ));
            // :message-type = "exception"
            stream.extend(encode_test_eventstream_frame(
                &[
                    (":exception-type", "throttlingException"),
                    (":message-type", "exception"),
                ],
                br#"{"message":"slow down"}"#,
            ));
            // :message-type = "error" (with empty :error-message at end of headers)
            stream.extend(encode_test_eventstream_frame(
                &[
                    (":message-type", "error"),
                    (":error-code", "InternalFailure"),
                    (":error-message", "boom"),
                ],
                b"",
            ));
            stream.extend(encode_test_eventstream_frame(
                &[
                    (":message-type", "error"),
                    (":error-code", "EmptyMsg"),
                    (":error-message", ""),
                ],
                b"",
            ));

            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&stream, true);
            assert!(res.error.is_none(), "{:?}", res.error);
            assert_eq!(
                res.events,
                vec![
                    SseEvent {
                        event: "contentBlockDelta".into(),
                        data: r#"{"delta":{"text":"hi"}}"#.into(),
                        id: None,
                    },
                    SseEvent {
                        event: "metadata".into(),
                        data: r#"{"usage":{"inputTokens":1}}"#.into(),
                        id: None,
                    },
                    SseEvent {
                        event: "exception:throttlingException".into(),
                        data: r#"{"message":"slow down"}"#.into(),
                        id: None,
                    },
                    SseEvent {
                        event: "error:InternalFailure".into(),
                        data: "boom".into(),
                        id: None,
                    },
                    SseEvent {
                        event: "error:EmptyMsg".into(),
                        data: String::new(),
                        id: None,
                    },
                ]
            );
        }

        #[test]
        fn skips_all_non_string_header_value_types_0_through_9() {
            let mut hdrs = Vec::new();
            let push_name = |buf: &mut Vec<u8>, name: &str| {
                buf.push(u8::try_from(name.len()).unwrap());
                buf.extend_from_slice(name.as_bytes());
            };
            // 0: Bool(true)
            push_name(&mut hdrs, "t");
            hdrs.push(0);
            // 1: Bool(false)
            push_name(&mut hdrs, "f");
            hdrs.push(1);
            // 2: Byte (1 byte)
            push_name(&mut hdrs, "b");
            hdrs.push(2);
            hdrs.push(0x7F);
            // 3: Int16 (2 bytes)
            push_name(&mut hdrs, "i16");
            hdrs.push(3);
            hdrs.extend_from_slice(&(-300i16).to_be_bytes());
            // 4: Int32 (4 bytes)
            push_name(&mut hdrs, "i32");
            hdrs.push(4);
            hdrs.extend_from_slice(&70_000i32.to_be_bytes());
            // 5: Int64 (8 bytes)
            push_name(&mut hdrs, "i64");
            hdrs.push(5);
            hdrs.extend_from_slice(&(-5_000_000_000i64).to_be_bytes());
            // 6: ByteArray (u16 len + bytes)
            push_name(&mut hdrs, "bin");
            hdrs.push(6);
            hdrs.extend_from_slice(&3u16.to_be_bytes());
            hdrs.extend_from_slice(&[0xDE, 0xAD, 0xBE]);
            // 8: Timestamp (8 bytes)
            push_name(&mut hdrs, "ts");
            hdrs.push(8);
            hdrs.extend_from_slice(&1_700_000_000_000i64.to_be_bytes());
            // 9: Uuid (16 bytes)
            push_name(&mut hdrs, "uuid");
            hdrs.push(9);
            hdrs.extend_from_slice(&[0xAB; 16]);
            // 7: String headers placed AFTER all non-string headers
            push_name(&mut hdrs, ":event-type");
            hdrs.push(7);
            hdrs.extend_from_slice(&11u16.to_be_bytes());
            hdrs.extend_from_slice(b"messageStop");
            push_name(&mut hdrs, ":message-type");
            hdrs.push(7);
            hdrs.extend_from_slice(&5u16.to_be_bytes());
            hdrs.extend_from_slice(b"event");

            let frame = encode_raw_eventstream_frame(&hdrs, br#"{"ok":true}"#);
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&frame, true);
            assert!(res.error.is_none(), "{:?}", res.error);
            assert_eq!(res.events.len(), 1);
            assert_eq!(res.events[0].event, "messageStop");
            assert_eq!(res.events[0].data, r#"{"ok":true}"#);
        }

        #[test]
        fn decodes_across_every_chunk_split_boundary() {
            let f1 = encode_test_eventstream_frame(
                &[(":event-type", "messageStart"), (":message-type", "event")],
                br#"{"role":"assistant"}"#,
            );
            let f2 = encode_test_eventstream_frame(
                &[
                    (":event-type", "contentBlockDelta"),
                    (":message-type", "event"),
                ],
                r#"{"delta":{"text":"hello €"}}"#.as_bytes(),
            );
            let mut stream = Vec::new();
            stream.extend_from_slice(&f1);
            stream.extend_from_slice(&f2);

            for chunk_size in 1..=stream.len() {
                let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
                let mut got = Vec::new();
                for chunk in stream.chunks(chunk_size) {
                    let res = dec.feed(chunk);
                    assert!(
                        res.error.is_none(),
                        "chunk_size={chunk_size}: {:?}",
                        res.error
                    );
                    got.extend(res.events);
                }
                let fin = dec.finish();
                assert!(
                    fin.error.is_none(),
                    "chunk_size={chunk_size}: {:?}",
                    fin.error
                );
                got.extend(fin.events);
                assert_eq!(got.len(), 2, "chunk_size={chunk_size}");
                assert_eq!(got[0].event, "messageStart");
                assert_eq!(got[1].event, "contentBlockDelta");
                assert_eq!(got[1].data, r#"{"delta":{"text":"hello €"}}"#);
            }
        }

        #[test]
        fn rejects_bad_prelude_crc_and_bad_message_crc() {
            // Non-eventstream text fails fast on first 12 bytes
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(b"data: {\"a\":1}\n\n");
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("prelude checksum")),
                "{:?}",
                res.error
            );

            // Corrupt prelude CRC in a valid frame
            let mut bad_prelude =
                encode_test_eventstream_frame(&[(":event-type", "metadata")], b"{}");
            bad_prelude[11] ^= 0xFF;
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&bad_prelude);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("prelude checksum")),
                "{:?}",
                res.error
            );

            // Corrupt message CRC in a valid frame
            let mut bad_msg = encode_test_eventstream_frame(&[(":event-type", "metadata")], b"{}");
            let last = bad_msg.len() - 1;
            bad_msg[last] ^= 0xFF;
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&bad_msg);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("message checksum")),
                "{:?}",
                res.error
            );
        }

        #[test]
        fn rejects_invalid_lengths_headers_and_unrecognized_message_type() {
            let make_prelude = |total_len: u32, headers_len: u32| {
                let mut buf = Vec::with_capacity(12);
                buf.extend_from_slice(&total_len.to_be_bytes());
                buf.extend_from_slice(&headers_len.to_be_bytes());
                buf.extend_from_slice(&crc32_ieee(&buf).to_be_bytes());
                buf
            };

            // total_len < 16
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&make_prelude(15, 0));
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("invalid message length")),
                "{:?}",
                res.error
            );

            // total_len > MAX_EVENTSTREAM_FRAME_BYTES
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let oversized = u32::try_from(MAX_EVENTSTREAM_FRAME_BYTES + 1).unwrap();
            let res = dec.feed(&make_prelude(oversized, 0));
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("invalid message length")),
                "{:?}",
                res.error
            );

            // headers_len == 1
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&make_prelude(20, 1));
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("invalid headers length")),
                "{:?}",
                res.error
            );

            // headers_len > total_len - 16
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&make_prelude(20, 5));
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("invalid headers length")),
                "{:?}",
                res.error
            );

            // Unknown header value type (0x60) with valid CRCs
            let bad_type_hdr = [1u8, b'x', 0x60];
            let frame = encode_raw_eventstream_frame(&bad_type_hdr, b"{}");
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&frame);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("invalid header value type: 96")),
                "{:?}",
                res.error
            );

            // Unrecognized :message-type
            let odd = encode_test_eventstream_frame(&[(":message-type", "weird")], b"");
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed(&odd);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("unrecognized :message-type")),
                "{:?}",
                res.error
            );
        }

        #[test]
        fn rejects_truncated_and_malformed_frames_atomically() {
            let valid = encode_test_eventstream_frame(&[(":event-type", "metadata")], b"{}");

            // Truncated inside prelude
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            assert!(dec.feed(&valid[..5]).events.is_empty());
            let fin = dec.finish();
            assert!(
                fin.error
                    .as_deref()
                    .is_some_and(|e| e.contains("ended inside a frame (5 trailing bytes)")),
                "{:?}",
                fin.error
            );

            // Valid `metadata` frame followed by a truncated frame in the same EOF
            // chunk must fail atomically without emitting the `metadata` event
            // ahead of the framing error (otherwise TurnStream closes on TurnDone).
            let mut combined = valid.clone();
            combined.extend_from_slice(&valid[..valid.len() - 1]);
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&combined, true);
            assert!(
                res.events.is_empty(),
                "expected atomic failure with no emitted events, got {:?}",
                res.events
            );
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("ended inside a frame")),
                "{:?}",
                res.error
            );

            // Valid `metadata` frame followed by a malformed frame (corrupted CRC)
            // in the same batch must also fail atomically without emitting `metadata`.
            let mut corrupted = encode_test_eventstream_frame(
                &[(":event-type", "contentBlockDelta")],
                br#"{"delta":{"text":"x"}}"#,
            );
            let last = corrupted.len() - 1;
            corrupted[last] ^= 0xFF;
            let mut batch = valid.clone();
            batch.extend_from_slice(&corrupted);
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&batch, false);
            assert!(
                res.events.is_empty(),
                "expected atomic failure with no emitted events, got {:?}",
                res.events
            );
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("message checksum")),
                "{:?}",
                res.error
            );

            // Chunk-atomic validation must also hold across a batch pause:
            // [9 MiB delta, metadata, 9 MiB delta, corrupted CRC frame] in one
            // chunk must fail atomically instead of emitting `metadata` first.
            let big_payload = vec![b'a'; 9 * 1024 * 1024];
            let big_delta = encode_test_eventstream_frame(
                &[
                    (":event-type", "contentBlockDelta"),
                    (":message-type", "event"),
                ],
                &big_payload,
            );
            let mut paused_bad =
                Vec::with_capacity(big_delta.len() * 2 + valid.len() + corrupted.len());
            paused_bad.extend_from_slice(&big_delta);
            paused_bad.extend_from_slice(&valid);
            paused_bad.extend_from_slice(&big_delta);
            paused_bad.extend_from_slice(&corrupted);
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&paused_bad, false);
            assert!(
                res.events.is_empty(),
                "expected atomic failure across batch pause, got {:?}",
                res.events
            );
            assert!(!res.has_more);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("message checksum")),
                "{:?}",
                res.error
            );

            // Same batch-pause check for a trailing truncated frame at EOF.
            let mut paused_trunc = Vec::with_capacity(big_delta.len() * 2 + valid.len() * 2);
            paused_trunc.extend_from_slice(&big_delta);
            paused_trunc.extend_from_slice(&valid);
            paused_trunc.extend_from_slice(&big_delta);
            paused_trunc.extend_from_slice(&valid[..valid.len() - 1]);
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&paused_trunc, true);
            assert!(res.events.is_empty());
            assert!(!res.has_more);
            assert!(
                res.error
                    .as_deref()
                    .is_some_and(|e| e.contains("ended inside a frame")),
                "{:?}",
                res.error
            );

            // Empty stream finishes cleanly
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let fin = dec.finish();
            assert!(fin.error.is_none() && fin.events.is_empty());

            // Frame with no headers (headers_len == 0) and empty payload
            let empty_frame = encode_raw_eventstream_frame(&[], b"");
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let res = dec.feed_chunk(&empty_frame, true);
            assert!(res.error.is_none(), "{:?}", res.error);
            assert_eq!(res.events.len(), 1);
            assert_eq!(res.events[0].event, "");
            assert_eq!(res.events[0].data, "");
        }

        #[test]
        fn pauses_and_drains_large_multi_frame_batches() {
            // Two 9 MiB frames in one chunk exceed `MAX_SSE_BATCH_BYTES` (16 MiB)
            // together, so the decoder pauses cleanly at the frame boundary and
            // delivers the second frame via `drain_batch`.
            let payload = vec![b'a'; 9 * 1024 * 1024];
            let frame = encode_test_eventstream_frame(
                &[
                    (":event-type", "contentBlockDelta"),
                    (":message-type", "event"),
                ],
                &payload,
            );
            let mut combined = Vec::with_capacity(frame.len() * 2);
            combined.extend_from_slice(&frame);
            combined.extend_from_slice(&frame);

            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let r1 = dec.feed_chunk(&combined, true);
            assert!(r1.error.is_none(), "{:?}", r1.error);
            assert!(r1.has_more);
            assert_eq!(r1.events.len(), 1);
            assert_eq!(r1.events[0].data.len(), payload.len());

            let r2 = dec.drain_batch(true);
            assert!(r2.error.is_none(), "{:?}", r2.error);
            assert!(!r2.has_more);
            assert_eq!(r2.events.len(), 1);
            assert_eq!(r2.events[0].data.len(), payload.len());
        }

        #[test]
        fn charges_decoded_utf8_size_against_batch_and_event_limits() {
            // Each 3 MiB payload of invalid UTF-8 (0xFF) expands 3x to 9 MiB
            // via String::from_utf8_lossy. Two frames total 6 MiB on the wire
            // but 18 MiB decoded, so the decoder must pause after the first.
            let payload = vec![0xFFu8; 3 * 1024 * 1024];
            let frame = encode_test_eventstream_frame(
                &[
                    (":event-type", "contentBlockDelta"),
                    (":message-type", "event"),
                ],
                &payload,
            );
            let mut combined = Vec::with_capacity(frame.len() * 2);
            combined.extend_from_slice(&frame);
            combined.extend_from_slice(&frame);

            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let r1 = dec.feed_chunk(&combined, true);
            assert!(r1.error.is_none(), "{:?}", r1.error);
            assert!(r1.has_more);
            assert_eq!(r1.events.len(), 1);
            assert_eq!(r1.events[0].data.len(), payload.len() * 3);

            let r2 = dec.drain_batch(true);
            assert!(r2.error.is_none(), "{:?}", r2.error);
            assert!(!r2.has_more);
            assert_eq!(r2.events.len(), 1);
            assert_eq!(r2.events[0].data.len(), payload.len() * 3);

            // A single 6 MiB payload of 0xFF expands to 18 MiB decoded,
            // exceeding MAX_SSE_BATCH_BYTES (16 MiB) and must be rejected.
            let oversized = vec![0xFFu8; 6 * 1024 * 1024];
            let oversized_frame = encode_test_eventstream_frame(
                &[
                    (":event-type", "contentBlockDelta"),
                    (":message-type", "event"),
                ],
                &oversized,
            );
            let mut dec = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
            let r = dec.feed_chunk(&oversized_frame, true);
            assert!(r.events.is_empty());
            assert!(!r.has_more);
            assert!(
                r.error
                    .as_deref()
                    .is_some_and(|e| e.contains("exceeded maximum size")),
                "{:?}",
                r.error
            );
        }
    }
}
