//! Incremental SSE (Server-Sent Events) parser.
//!
//! Parses raw bytes into SSE events per the W3C spec:
//! - Fields: `event`, `data`, `id`, `retry`
//! - Events are delimited by blank lines (double newline)
//! - Lines starting with `:` are comments (ignored)

/// A single Server-Sent Event.
#[derive(Debug, Clone)]
pub struct SseEvent {
    /// Event type (e.g., "message", "error").
    pub event: String,
    /// Event data payload.
    pub data: String,
    /// Optional event ID.
    pub id: Option<String>,
}

impl SseEvent {
    /// Bytes the event holds beyond its own size.
    pub fn retained_bytes(&self) -> usize {
        self.event.capacity() + self.data.capacity() + self.id.as_ref().map_or(0, String::capacity)
    }
}

/// Incremental SSE parser that buffers incomplete lines.
pub struct SseParser {
    /// Buffered bytes from incomplete lines.
    buffer: Vec<u8>,
    /// Current event being assembled.
    event_type: String,
    data_lines: Vec<String>,
    id: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            event_type: String::new(),
            data_lines: Vec::new(),
            id: None,
        }
    }

    /// Feed raw bytes into the parser and return any complete events.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);

        let mut events = Vec::new();

        // Process complete lines (terminated by \n or \r\n or \r)
        loop {
            let line_end = self.find_line_end();
            let Some((end_pos, skip)) = line_end else {
                break;
            };

            let line = String::from_utf8_lossy(&self.buffer[..end_pos]).into_owned();
            self.buffer.drain(..end_pos + skip);

            if line.is_empty() {
                // Blank line = dispatch event if we have data
                if !self.data_lines.is_empty() {
                    let data = self.data_lines.join("\n");
                    events.push(SseEvent {
                        event: if self.event_type.is_empty() {
                            "message".to_string()
                        } else {
                            std::mem::take(&mut self.event_type)
                        },
                        data,
                        id: self.id.clone(),
                    });
                    self.data_lines.clear();
                }
                self.event_type.clear();
            } else if line.starts_with(':') {
                // Comment, ignore
            } else if let Some(colon_pos) = line.find(':') {
                let field = &line[..colon_pos];
                // Skip optional space after colon
                let value_start = if line.as_bytes().get(colon_pos + 1) == Some(&b' ') {
                    colon_pos + 2
                } else {
                    colon_pos + 1
                };
                let value = &line[value_start..];

                match field {
                    "event" => self.event_type = value.to_string(),
                    "data" => self.data_lines.push(value.to_string()),
                    "id" if !value.contains('\0') => {
                        self.id = Some(value.to_string());
                    }
                    "id" => {}    // NUL-containing IDs ignored per WHATWG spec
                    "retry" => {} // Ignored for now
                    _ => {}       // Unknown fields ignored per spec
                }
            } else {
                // Field with no value (e.g., "data" alone = "data:")
                match line.as_str() {
                    "data" => self.data_lines.push(String::new()),
                    "event" => self.event_type.clear(),
                    "id" => self.id = Some(String::new()),
                    _ => {}
                }
            }
        }

        events
    }

    /// Flush any pending event at end-of-stream.
    ///
    /// Per the WHATWG SSE spec, when the stream closes the parser should
    /// behave as if a final newline was received: a partial trailing line is
    /// processed, then any buffered event is dispatched even without the
    /// usual trailing blank line.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        // Treat any remaining bytes as a complete line by appending a newline,
        // then run the standard parser to consume it.
        if !self.buffer.is_empty() {
            self.buffer.push(b'\n');
        }
        let mut events = self.feed(&[]);

        // After processing the last line, an event may still be buffered in
        // `data_lines` if no terminating blank line was seen.
        if !self.data_lines.is_empty() {
            let data = self.data_lines.join("\n");
            events.push(SseEvent {
                event: if self.event_type.is_empty() {
                    "message".to_string()
                } else {
                    std::mem::take(&mut self.event_type)
                },
                data,
                id: self.id.clone(),
            });
            self.data_lines.clear();
        }
        self.event_type.clear();
        events
    }

    /// Find the end of the next line in the buffer.
    /// Returns `(end_position, bytes_to_skip_for_delimiter)`.
    fn find_line_end(&self) -> Option<(usize, usize)> {
        let bytes = self.buffer.as_slice();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                return Some((i, 1));
            }
            if b == b'\r' {
                // Hold a trailing '\r' so a split CRLF can be recognized correctly.
                if i + 1 == bytes.len() {
                    return None;
                }

                // \r\n or bare \r
                let skip = if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                return Some((i, skip));
            }
        }
        None
    }
}

impl Default for SseParser {
    fn default() -> Self {
        Self::new()
    }
}

/// The content type of a binary AWS event stream (Bedrock `ConverseStream`).
pub const AWS_EVENTSTREAM_CONTENT_TYPE: &str = "application/vnd.amazon.eventstream";

const EVENTSTREAM_PRELUDE_LEN: usize = 12;
const EVENTSTREAM_MESSAGE_CRC_LEN: usize = 4;
const EVENTSTREAM_MIN_FRAME_LEN: usize = EVENTSTREAM_PRELUDE_LEN + EVENTSTREAM_MESSAGE_CRC_LEN;
const MAX_EVENTSTREAM_FRAME_BYTES: usize = 16 * 1024 * 1024;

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

fn crc32_ieee(bytes: &[u8]) -> u32 {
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

fn skip_header_bytes(headers: &[u8], pos: &mut usize, n: usize) -> Result<(), StreamDecodeError> {
    if headers.len() - *pos < n {
        return Err(StreamDecodeError("invalid header value".to_string()));
    }
    *pos += n;
    Ok(())
}

fn parse_eventstream_prelude(bytes: &[u8]) -> Result<(usize, usize), StreamDecodeError> {
    let total_len = read_be_u32(bytes, 0);
    let headers_len = read_be_u32(bytes, 4);
    let actual_crc = read_be_u32(bytes, 8);
    let expected_crc = crc32_ieee(&bytes[..8]);
    if expected_crc != actual_crc {
        return Err(StreamDecodeError(format!(
            "prelude checksum 0x{actual_crc:X} didn't match expected checksum 0x{expected_crc:X}"
        )));
    }
    let total_len = usize::try_from(total_len)
        .map_err(|_| StreamDecodeError("invalid message length".to_string()))?;
    let headers_len = usize::try_from(headers_len)
        .map_err(|_| StreamDecodeError("invalid headers length".to_string()))?;
    if !(EVENTSTREAM_MIN_FRAME_LEN..=MAX_EVENTSTREAM_FRAME_BYTES).contains(&total_len) {
        return Err(StreamDecodeError(format!(
            "invalid message length: {total_len}"
        )));
    }
    let max_headers_len = total_len - EVENTSTREAM_MIN_FRAME_LEN;
    if headers_len == 1 || headers_len > max_headers_len {
        return Err(StreamDecodeError(format!(
            "invalid headers length: {headers_len}"
        )));
    }
    Ok((total_len, headers_len))
}

fn decode_eventstream_frame(
    frame: &[u8],
    headers_len: usize,
) -> Result<SseEvent, StreamDecodeError> {
    let crc_offset = frame.len() - EVENTSTREAM_MESSAGE_CRC_LEN;
    let actual_crc = read_be_u32(frame, crc_offset);
    let expected_crc = crc32_ieee(&frame[..crc_offset]);
    if expected_crc != actual_crc {
        return Err(StreamDecodeError(format!(
            "message checksum 0x{actual_crc:X} didn't match expected checksum 0x{expected_crc:X}"
        )));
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
        if headers.len() - pos < name_len + 1 {
            return Err(StreamDecodeError("invalid header name length".to_string()));
        }
        let name = std::str::from_utf8(&headers[pos..pos + name_len])
            .map_err(|_| StreamDecodeError("encountered invalid UTF-8 string".to_string()))?;
        pos += name_len;

        let value_type = headers[pos];
        pos += 1;
        match value_type {
            0 | 1 => {}
            2 => skip_header_bytes(headers, &mut pos, 1)?,
            3 => skip_header_bytes(headers, &mut pos, 2)?,
            4 => skip_header_bytes(headers, &mut pos, 4)?,
            5 | 8 => skip_header_bytes(headers, &mut pos, 8)?,
            9 => skip_header_bytes(headers, &mut pos, 16)?,
            6 | 7 => {
                if headers.len() - pos < 2 {
                    return Err(StreamDecodeError("invalid header value".to_string()));
                }
                let len = usize::from(u16::from_be_bytes([headers[pos], headers[pos + 1]]));
                pos += 2;
                if headers.len() - pos < len {
                    return Err(StreamDecodeError("invalid header value".to_string()));
                }
                let val_bytes = &headers[pos..pos + len];
                pos += len;
                if value_type == 7 {
                    let val = std::str::from_utf8(val_bytes).map_err(|_| {
                        StreamDecodeError("encountered invalid UTF-8 string".to_string())
                    })?;
                    match name {
                        ":message-type" if message_type.is_none() => message_type = Some(val),
                        ":event-type" if event_type.is_none() => event_type = Some(val),
                        ":exception-type" if exception_type.is_none() => {
                            exception_type = Some(val);
                        }
                        ":error-code" if error_code.is_none() => error_code = Some(val),
                        ":error-message" if error_message.is_none() => error_message = Some(val),
                        _ => {}
                    }
                }
            }
            other => {
                return Err(StreamDecodeError(format!(
                    "invalid header value type: {other}"
                )));
            }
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
        other => {
            return Err(StreamDecodeError(format!(
                "unrecognized :message-type {other:?}"
            )));
        }
    };
    Ok(SseEvent {
        event,
        data,
        id: None,
    })
}

/// Incremental decoder for binary AWS `EventStream` frames
/// (`application/vnd.amazon.eventstream`).
#[derive(Debug, Default)]
pub struct AwsEventStreamDecoder {
    buffer: Vec<u8>,
}

impl AwsEventStreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes and return any complete events.
    ///
    /// If any frame in the chunk fails prelude or message validation, the
    /// entire `feed` call returns `Err` without emitting events from the
    /// corrupted chunk — preventing a terminal event (e.g. Bedrock `metadata`)
    /// from committing turn completion before the framing error is observed.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, StreamDecodeError> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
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
                    return Err(err);
                }
            };
            if available.len() < total_len {
                break;
            }
            let event = match decode_eventstream_frame(&available[..total_len], headers_len) {
                Ok(event) => event,
                Err(err) => {
                    self.buffer.clear();
                    return Err(err);
                }
            };
            events.push(event);
            offset += total_len;
        }
        if offset > 0 {
            self.buffer.drain(..offset);
        }
        Ok(events)
    }

    pub fn finish(&mut self) -> Result<Vec<SseEvent>, StreamDecodeError> {
        if self.buffer.is_empty() {
            Ok(Vec::new())
        } else {
            let leftover = self.buffer.len();
            self.buffer.clear();
            Err(StreamDecodeError(format!(
                "event stream ended inside a frame ({leftover} trailing bytes)"
            )))
        }
    }
}

/// A streaming body that could not be decoded. Only an AWS event stream can
/// be malformed: text SSE has no invalid input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDecodeError(pub String);

impl std::fmt::Display for StreamDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "malformed AWS event stream: {}", self.0)
    }
}

impl std::error::Error for StreamDecodeError {}

/// Decodes a streaming response body into events, chosen by the response's
/// `content-type`: an AWS event stream is decoded frame by frame, anything else
/// as text SSE.
///
/// An event-stream message becomes one [`SseEvent`], so it flows through the
/// same buffer, handle and `SseStream.next()` batches as text SSE:
///
/// * `:message-type` `event` → `event` is the `:event-type` header
///   (`contentBlockDelta`, `messageStop`, …), `data` the payload.
/// * `:message-type` `exception` → `event` is `exception:` plus the
///   `:exception-type` header (`exception:throttlingException`), `data` the
///   payload (a JSON `{"message": …}` object).
/// * `:message-type` `error` → `event` is `error:` plus the `:error-code`
///   header, `data` the `:error-message` header.
pub enum StreamDecoder {
    Sse(SseParser),
    AwsEventStream(AwsEventStreamDecoder),
}

impl StreamDecoder {
    pub fn for_content_type(content_type: Option<&str>) -> Self {
        let is_eventstream = content_type.is_some_and(|ct| {
            ct.split(';').next().is_some_and(|mime| {
                mime.trim()
                    .eq_ignore_ascii_case(AWS_EVENTSTREAM_CONTENT_TYPE)
            })
        });
        if is_eventstream {
            Self::AwsEventStream(AwsEventStreamDecoder::new())
        } else {
            Self::Sse(SseParser::new())
        }
    }

    /// Feed raw bytes and return any complete events.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, StreamDecodeError> {
        match self {
            Self::Sse(parser) => Ok(parser.feed(chunk)),
            Self::AwsEventStream(decoder) => decoder.feed(chunk),
        }
    }

    /// Flush at end of stream.
    pub fn finish(&mut self) -> Result<Vec<SseEvent>, StreamDecodeError> {
        match self {
            Self::Sse(parser) => Ok(parser.finish()),
            Self::AwsEventStream(decoder) => decoder.finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_event() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: hello world\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "message");
        assert_eq!(events[0].data, "hello world");
    }

    #[test]
    fn test_named_event() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"event: update\ndata: {\"key\": \"value\"}\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "update");
        assert_eq!(events[0].data, "{\"key\": \"value\"}");
    }

    #[test]
    fn test_multi_line_data() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: line1\ndata: line2\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "line1\nline2");
    }

    #[test]
    fn test_incremental_parsing() {
        let mut parser = SseParser::new();
        let events1 = parser.feed(b"data: hel");
        assert_eq!(events1.len(), 0); // Incomplete line

        let events2 = parser.feed(b"lo\n\n");
        assert_eq!(events2.len(), 1);
        assert_eq!(events2[0].data, "hello");
    }

    #[test]
    fn test_multiple_events() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: first\n\ndata: second\n\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].data, "first");
        assert_eq!(events[1].data, "second");
    }

    #[test]
    fn test_comment_ignored() {
        let mut parser = SseParser::new();
        let events = parser.feed(b": this is a comment\ndata: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_done_event() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: [DONE]\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "[DONE]");
    }

    #[test]
    fn test_event_with_id() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 42\ndata: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, Some("42".to_string()));
    }

    #[test]
    fn test_split_utf8_multibyte() {
        let mut parser = SseParser::new();
        let events1 = parser.feed(b"data: \xE2\x82");
        assert!(events1.is_empty());

        let events2 = parser.feed(b"\xAC\n\n");
        assert_eq!(events2.len(), 1);
        assert_eq!(events2[0].data, "€");
    }

    #[test]
    fn test_split_crlf_across_chunks() {
        let mut parser = SseParser::new();
        let events1 = parser.feed(b"data: hello\r");
        assert!(events1.is_empty());

        let events2 = parser.feed(b"\n\r\n");
        assert_eq!(events2.len(), 1);
        assert_eq!(events2[0].data, "hello");
    }

    #[test]
    fn test_empty_named_event_resets_event_type() {
        let mut parser = SseParser::new();
        let events1 = parser.feed(b"event: update\n\n");
        assert!(events1.is_empty());

        let events2 = parser.feed(b"data: hello\n\n");
        assert_eq!(events2.len(), 1);
        assert_eq!(events2[0].event, "message");
        assert_eq!(events2[0].data, "hello");
    }

    #[test]
    fn test_bare_cr_line_endings() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: hello\r\r");
        assert!(events.is_empty());

        let events = parser.feed(b"\r");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_crlf_line_endings() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: hello\r\n\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_mixed_line_endings() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"event: x\ndata: a\r\ndata: b\r\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "x");
        assert_eq!(events[0].data, "a\nb");
    }

    #[test]
    fn test_field_no_space_after_colon() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data:no-space\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "no-space");
    }

    #[test]
    fn test_field_multiple_colons() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: key:value:extra\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "key:value:extra");
    }

    #[test]
    fn test_field_value_with_leading_spaces() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data:  two spaces\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, " two spaces");
    }

    #[test]
    fn test_field_name_only_no_colon() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "");
    }

    #[test]
    fn test_unknown_field_ignored() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"foo: bar\ndata: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_retry_field_parsed_but_ignored() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"retry: 3000\ndata: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
        assert_eq!(events[0].event, "message");
    }

    #[test]
    fn test_empty_data_field() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data:\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "");
    }

    #[test]
    fn test_empty_data_field_with_space() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: \n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "");
    }

    #[test]
    fn test_comment_only_no_event() {
        let mut parser = SseParser::new();
        let events = parser.feed(b": comment\n\n");
        assert!(events.is_empty());
    }

    #[test]
    fn test_comment_between_data_lines() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: a\n: comment\ndata: b\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "a\nb");
    }

    #[test]
    fn test_empty_comment() {
        let mut parser = SseParser::new();
        let events = parser.feed(b":\n\n");
        assert!(events.is_empty());
    }

    #[test]
    fn test_event_type_cleared_after_dispatch() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"event: custom\ndata: first\n\ndata: second\n\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event, "custom");
        assert_eq!(events[0].data, "first");
        assert_eq!(events[1].event, "message");
        assert_eq!(events[1].data, "second");
    }

    #[test]
    fn test_event_type_set_then_overridden() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"event: first\nevent: second\ndata: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "second");
    }

    #[test]
    fn test_id_sticky_across_events() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 1\ndata: a\n\ndata: b\n\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].id, Some("1".to_string()));
        // Per WHATWG spec, id persists until next id: field.
        assert_eq!(events[1].id, Some("1".to_string()));
    }

    #[test]
    fn test_id_sticky_overridden_by_new_id() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 1\ndata: a\n\nid: 2\ndata: b\n\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].id, Some("1".to_string()));
        assert_eq!(events[1].id, Some("2".to_string()));
    }

    #[test]
    fn test_id_with_null_byte_ignored() {
        let mut parser = SseParser::new();
        // NUL-containing id: field is ignored per WHATWG spec.
        let events = parser.feed(b"id: abc\x00def\ndata: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, None);
    }

    #[test]
    fn test_event_split_across_many_chunks() {
        let mut parser = SseParser::new();
        let input = b"data: hello\n\n";
        let mut all_events = Vec::new();
        for &byte in input {
            all_events.extend(parser.feed(&[byte]));
        }
        assert_eq!(all_events.len(), 1);
        assert_eq!(all_events[0].data, "hello");
    }

    #[test]
    fn test_multiple_blank_lines_between_events() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: a\n\n\n\ndata: b\n\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].data, "a");
        assert_eq!(events[1].data, "b");
    }

    #[test]
    fn test_no_trailing_blank_line() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: hello\n");
        assert!(events.is_empty());

        let events = parser.feed(b"\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_empty_chunk() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"");
        assert!(events.is_empty());
    }

    #[test]
    fn test_large_data_payload() {
        let mut parser = SseParser::new();
        let payload = "x".repeat(100_000);
        let input = format!("data: {payload}\n\n");
        let events = parser.feed(input.as_bytes());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data.len(), 100_000);
        assert_eq!(events[0].data, payload);
    }

    #[test]
    fn test_finish_flushes_pending_event_with_trailing_newline() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: hello\n");
        assert!(events.is_empty());

        let events = parser.finish();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
        assert_eq!(events[0].event, "message");
    }

    #[test]
    fn test_finish_flushes_pending_event_without_trailing_newline() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: hello");
        assert!(events.is_empty());

        let events = parser.finish();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_finish_with_no_pending_event_is_empty() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: a\n\n");
        assert_eq!(events.len(), 1);

        let events = parser.finish();
        assert!(events.is_empty());
    }

    #[test]
    fn test_finish_preserves_event_type_and_id() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 42\nevent: custom\ndata: hello\n");
        assert!(events.is_empty());

        let events = parser.finish();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "custom");
        assert_eq!(events[0].data, "hello");
        assert_eq!(events[0].id, Some("42".to_string()));
    }

    #[test]
    fn test_finish_with_partial_unterminated_line() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: line1\ndata: line2");
        assert!(events.is_empty());

        let events = parser.finish();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "line1\nline2");
    }

    fn eventstream_frame(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
        let mut hdr_bytes = Vec::new();
        for &(name, value) in headers {
            hdr_bytes.push(u8::try_from(name.len()).expect("header name fits u8"));
            hdr_bytes.extend_from_slice(name.as_bytes());
            hdr_bytes.push(7); // String
            let val_len = u16::try_from(value.len()).expect("header value fits u16");
            hdr_bytes.extend_from_slice(&val_len.to_be_bytes());
            hdr_bytes.extend_from_slice(value.as_bytes());
        }
        let total_len =
            u32::try_from(EVENTSTREAM_MIN_FRAME_LEN + hdr_bytes.len() + payload.len()).unwrap();
        let headers_len = u32::try_from(hdr_bytes.len()).unwrap();
        let mut out = Vec::with_capacity(total_len as usize);
        out.extend_from_slice(&total_len.to_be_bytes());
        out.extend_from_slice(&headers_len.to_be_bytes());
        out.extend_from_slice(&crc32_ieee(&out).to_be_bytes());
        out.extend_from_slice(&hdr_bytes);
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc32_ieee(&out).to_be_bytes());
        out
    }

    #[test]
    fn stream_decoder_picks_the_framing_from_the_content_type() {
        let frame = eventstream_frame(
            &[(":event-type", "messageStop"), (":message-type", "event")],
            b"{}",
        );
        for ct in [
            "application/vnd.amazon.eventstream",
            "Application/VND.Amazon.EventStream; charset=utf-8",
        ] {
            let mut decoder = StreamDecoder::for_content_type(Some(ct));
            let events = decoder.feed(&frame).unwrap();
            assert_eq!(events[0].event, "messageStop", "{ct}");
            assert_eq!(events[0].data, "{}", "{ct}");
        }
        for ct in [None, Some("text/event-stream")] {
            let mut decoder = StreamDecoder::for_content_type(ct);
            let events = decoder.feed(b"event: ping\ndata: 1\n\n").unwrap();
            assert_eq!(events[0].event, "ping", "{ct:?}");
        }
    }

    #[test]
    fn eventstream_exceptions_and_errors_become_named_events() {
        let mut bytes = eventstream_frame(
            &[
                (":exception-type", "throttlingException"),
                (":message-type", "exception"),
            ],
            br#"{"message":"slow down"}"#,
        );
        bytes.extend(eventstream_frame(
            &[
                (":message-type", "error"),
                (":error-code", "InternalFailure"),
                (":error-message", "boom"),
            ],
            b"",
        ));
        let mut decoder = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
        let events = decoder.feed(&bytes).unwrap();
        assert_eq!(events[0].event, "exception:throttlingException");
        assert_eq!(events[0].data, r#"{"message":"slow down"}"#);
        assert_eq!(events[1].event, "error:InternalFailure");
        assert_eq!(events[1].data, "boom");
    }

    #[test]
    fn malformed_eventstreams_are_errors() {
        let mut decoder = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
        let err = decoder.feed(b"data: {\"a\":1}\n\n").unwrap_err();
        assert!(err.0.contains("prelude checksum"), "{err}");

        let frame = eventstream_frame(&[(":event-type", "metadata")], b"{}");
        let mut decoder = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
        assert!(decoder.feed(&frame[..frame.len() - 1]).unwrap().is_empty());
        assert!(decoder.finish().is_err());

        let odd = eventstream_frame(&[(":message-type", "weird")], b"");
        let mut decoder = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
        assert!(decoder.feed(&odd).is_err());

        // Valid frame followed by malformed prelude or malformed message in the
        // same chunk fails the feed immediately rather than committing a
        // terminal event from a corrupted chunk.
        let mut combined = frame.clone();
        combined.extend_from_slice(b"data: {\"a\":1}\n\n");
        let mut decoder = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
        let err = decoder.feed(&combined).unwrap_err();
        assert!(err.0.contains("prelude checksum"), "{err}");

        let mut combined = frame;
        combined.extend_from_slice(&odd);
        let mut decoder = StreamDecoder::for_content_type(Some(AWS_EVENTSTREAM_CONTENT_TYPE));
        let err = decoder.feed(&combined).unwrap_err();
        assert!(err.0.contains("unrecognized :message-type"), "{err}");
    }
}
