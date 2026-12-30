use std::iter::Peekable;

use super::json_collection::{JsonCollection, TextKind};
use crate::jsonish::{CompletionState, JsonishError, Value, value::Fixes};

/// Tracks quote and backslash state incrementally for quoted strings
/// to avoid O(n²) rescanning when determining if a quote closes a string.
#[derive(Debug, Default, Clone)]
struct StringQuoteTracking {
    /// Number of consecutive backslashes at the end of the current string content.
    /// Used to determine if a quote is escaped.
    trailing_backslashes: usize,
    /// Count of unescaped quotes (quotes preceded by an even number of backslashes).
    /// Used in `should_close_string` to decide whether to close.
    unescaped_quote_count: usize,
}

/// Incremental JSON parser state machine that assembles JSON values from a
/// stream of characters. Handles malformed JSON commonly produced by LLMs,
/// including unquoted strings, single-quoted strings, trailing commas, and
/// unterminated structures.
#[derive(Debug)]
pub(super) struct JsonParseState<'s> {
    /// The stack of Json collection values being assembled.
    /// The stack-ness is used in order to parse nested values,
    /// e.g. an object with fields of list, or lists of lists.
    pub(super) collection_stack: Vec<(JsonCollection<'s>, Vec<Fixes>)>,

    /// Values for which parsing is completed, and popped off of the
    /// collection stack.
    /// Technically we may find multiple values in a single string
    pub(super) completed_values: Vec<(&'static str, Value<'s>, Vec<Fixes>)>,

    /// Incremental tracking state for the current quoted string being parsed.
    /// Reset when a new string is started, used to avoid O(n²) quote counting.
    string_quote_tracking: StringQuoteTracking,
}

/// The position context of the current string relative to its enclosing
/// collection, which determines which delimiters terminate the string.
#[derive(Clone, Copy, Debug)]
enum Pos {
    InNothing,     // 0
    Unknown,       // 1
    InObjectKey,   // 2
    InObjectValue, // 3
    InArray(char), // 4: closing sequence delimiter
}

impl Pos {
    /// Whether `c` is a structural delimiter that can follow a finished string here.
    fn is_ended_by(self, c: char) -> bool {
        match self {
            Pos::InNothing | Pos::Unknown => false,
            Pos::InObjectKey => matches!(c, ':' | '}'),
            Pos::InObjectValue => matches!(c, ',' | '}'),
            Pos::InArray(close) => c == ',' || c == close,
        }
    }
}

impl<'s> JsonParseState<'s> {
    pub(super) fn new() -> Self {
        JsonParseState {
            collection_stack: vec![],
            completed_values: vec![],
            string_quote_tracking: StringQuoteTracking::default(),
        }
    }

    /// Reset the quote tracking state when starting a new quoted string
    fn reset_quote_tracking(&mut self) {
        self.string_quote_tracking = StringQuoteTracking::default();
    }

    /// Update quote tracking when consuming a character into a quoted string.
    /// Must be called BEFORE the character is added to the string.
    fn update_quote_tracking(&mut self, token: char) {
        if token == '\\' {
            self.string_quote_tracking.trailing_backslashes += 1;
        } else {
            if token == '"' {
                // A quote is "unescaped" if preceded by an even number of backslashes
                if self
                    .string_quote_tracking
                    .trailing_backslashes
                    .is_multiple_of(2)
                {
                    self.string_quote_tracking.unescaped_quote_count += 1;
                }
            }
            self.string_quote_tracking.trailing_backslashes = 0;
        }
    }

    /// Examine the top of the collection stack, popping it off and
    /// adding it to `completed_values` if it is ready.
    ///
    /// The `completion_state` parameter is applied to the value being
    /// completed. If it is `CompletionState::Complete`, we also apply
    /// that state to the children of the value being completed.
    pub(super) fn complete_collection(&mut self, completion_state: CompletionState) {
        let Some((collection, fixes)) = self.collection_stack.pop() else {
            return;
        };

        let name = collection.name();

        let mut value: Value<'s> = match collection.into() {
            Some(value) => value,
            None => return,
        };
        if completion_state == CompletionState::Complete {
            value.complete_deeply();
        }

        if let Some((last, _fixes)) = self.collection_stack.last_mut() {
            match last {
                JsonCollection::Object(keys, values, _) => {
                    if keys.len() == values.len() {
                        match value {
                            Value::String(s, _) => keys.push(s),
                            Value::AnyOf(_, s) => keys.push(s),
                            _ => keys.push(value.to_string().into()),
                        }
                    } else {
                        values.push(value);
                    }
                }
                JsonCollection::Array(values, _, _) => {
                    values.push(value);
                }
                _ => {
                    // TODO: this should never happen as we should only be pushing objects and arrays
                    panic!("Unexpected value: {value:?} in collection stack: {last:?}");
                }
            }
        } else {
            self.completed_values.push((name, value, fixes));
        }
    }

    /// Appends a character to the current string-like collection on top of the stack.
    /// Returns `Ok(0)` on success (no additional characters to skip).
    fn consume(&mut self, token: char) -> Result<usize, JsonishError> {
        if self.in_quoted_string() {
            // Track quote/backslash state incrementally for O(1) quote counting
            self.update_quote_tracking(token);
        }
        self.push_char(token)
    }

    /// Appends a decoded character (e.g. from `\"` or `\uXXXX`) to the current
    /// string-like collection without counting it as a raw source quote delimiter.
    fn consume_decoded(&mut self, token: char) -> Result<usize, JsonishError> {
        if self.in_quoted_string() {
            self.string_quote_tracking.trailing_backslashes = 0;
        }
        self.push_char(token)
    }

    fn in_quoted_string(&self) -> bool {
        matches!(
            self.collection_stack.last(),
            Some((JsonCollection::Text(TextKind::Quoted, ..), _))
        )
    }

    fn push_char(&mut self, token: char) -> Result<usize, JsonishError> {
        match self.collection_stack.last_mut() {
            None => Err(JsonishError::NoCollectionForToken(token)),
            Some((JsonCollection::Text(_, s, _), _)) => {
                s.push(token);
                Ok(0)
            }
            Some((last, _)) => panic!("Unexpected token: {token:?} in: {last:?}"),
        }
    }

    /// The position of the string on top of the stack.
    fn string_position(&self) -> Pos {
        match self.collection_stack.iter().nth_back(1) {
            None => Pos::InNothing,
            Some((JsonCollection::Object(keys, values, _), _)) => {
                if keys.len() == values.len() {
                    Pos::InObjectKey
                } else {
                    Pos::InObjectValue
                }
            }
            Some((JsonCollection::Array(_, _, close), _)) => Pos::InArray(*close),
            Some((JsonCollection::Text(..), _)) => Pos::Unknown,
        }
    }

    /// Determines whether the current unquoted string should be closed based on
    /// upcoming characters. Consumes characters from `next` looking for a
    /// structural delimiter appropriate to the string's context (`:` for object
    /// keys, `,`/`}` for object values, `,`/`]` for arrays, `{`/`[` for
    /// top-level). Returns the number of characters consumed so the caller can
    /// advance the outer iterator accordingly.
    ///
    /// When the iterator is exhausted without finding a delimiter (stream
    /// incomplete), returns `Close(counter, Incomplete)` where `counter` is the
    /// number of characters consumed. The `counter += 1` before each such return
    /// accounts for the last character yielded by the iterator — without it, the
    /// outer loop would re-process that character, causing duplication.
    fn should_close_unescaped_string(
        &mut self,
        mut next: Peekable<impl Iterator<Item = (usize, char)>>,
    ) -> CloseStringResult {
        match self.string_position() {
            // in nothing, so perhaps the first '{' or '[' is the start of a new object or array
            Pos::InNothing => self.consume_until(next, |c| matches!(c, '{' | '[')),
            Pos::Unknown => CloseStringResult::Continue,
            Pos::InObjectKey => self.consume_until(next, |c| c == ':'),
            pos @ Pos::InArray(_) => self.consume_until(next, |c| pos.is_ended_by(c)),
            Pos::InObjectValue => {
                // in object value
                let mut counter = 0;
                while let Some((idx, c)) = next.next() {
                    counter = idx;
                    match c {
                        ',' => {
                            let closes = match next.peek() {
                                // Don't include the comma
                                None | Some((_, '\n')) => true,
                                Some((_, ' ')) if self.is_possible_unquoted_value() => true,
                                Some((_, ' ')) => {
                                    // If after the space we have "//" or "/*" or the beginning of a key, we'll close the string
                                    let mut buffer = ",".to_string();
                                    let closes = comma_ends_value(&mut next, &mut buffer);
                                    if !closes {
                                        for c in buffer.chars() {
                                            let _ = self.consume(c);
                                        }
                                    }
                                    closes
                                }
                                Some(_) => {
                                    let _ = self.consume(c);
                                    false
                                }
                            };
                            if closes {
                                return CloseStringResult::Close(idx, CompletionState::Complete);
                            }
                        }
                        '}' => return CloseStringResult::Close(idx, CompletionState::Complete),
                        x => {
                            let _ = self.consume(x);
                        }
                    }
                }
                CloseStringResult::Close(counter + 1, CompletionState::Incomplete)
            }
        }
    }

    /// Whether the current unquoted string already reads as a whole value: a
    /// number, boolean, null or single identifier.
    fn is_possible_unquoted_value(&self) -> bool {
        let Some((JsonCollection::Text(_, value, _), _)) = self.collection_stack.last() else {
            return true;
        };
        let trimmed = value.trim();
        !value.contains([' ', '('])
            || trimmed.parse::<f64>().is_ok()
            || ["true", "false", "null"]
                .iter()
                .any(|literal| trimmed.eq_ignore_ascii_case(literal))
    }

    /// Consumes characters into the current string up to the first one that
    /// satisfies `is_end`, which is left for the caller.
    fn consume_until(
        &mut self,
        next: impl Iterator<Item = (usize, char)>,
        is_end: impl Fn(char) -> bool,
    ) -> CloseStringResult {
        let mut counter = 0;
        for (idx, c) in next {
            if is_end(c) {
                return CloseStringResult::Close(idx, CompletionState::Complete);
            }
            counter = idx;
            let _ = self.consume(c);
        }
        CloseStringResult::Close(counter + 1, CompletionState::Incomplete)
    }

    /// Determines whether a quoted string (double-quoted, single-quoted, or
    /// backtick) should be closed at the current position by peeking at
    /// upcoming characters and checking for structural delimiters.
    fn should_close_string(
        &self,
        mut next: Peekable<impl Iterator<Item = (usize, char)>>,
        closing_char: char,
    ) -> bool {
        let pos = self.string_position();
        // Use pre-computed quote count from incremental tracking (O(1) instead of O(n²))
        let has_odd_quotes = closing_char == '"'
            && !self
                .string_quote_tracking
                .unescaped_quote_count
                .is_multiple_of(2);

        let Some(&(_, next_char)) = next.peek() else {
            return true;
        };
        match next_char {
            ',' if pos.is_ended_by(',') => !has_odd_quotes,
            c if pos.is_ended_by(c) => true,
            ' ' | '\t' | '\n' => {
                // look ahead and see if we can find a closing bracket or comma
                while let Some((_, c)) = next.next() {
                    match c {
                        ' ' | '\t' | '\n' => {}
                        // Could be a comment
                        '/' => return matches!(next.peek(), Some((_, '/' | '*'))),
                        c => return pos.is_ended_by(c),
                    }
                }
                // If we faile, terminate the string
                true
            }
            // We'll close the string the next time around.
            c if c == closing_char => false,
            // If there's no object yet, we're in a string.
            '{' | '"' | '\'' | '[' => matches!(pos, Pos::InNothing),
            // Almost every other character should not close the string
            _ => false,
        }
    }

    /// Processes a single character token in the context of the current parser
    /// state. Returns the number of additional characters consumed from `next`
    /// that the caller should skip in the outer iteration loop.
    pub(super) fn process_token(
        &mut self,
        token: char,
        mut next: Peekable<impl Iterator<Item = (usize, char)> + Clone>,
    ) -> Result<usize, JsonishError> {
        // println!("Processing: {:?}..{:?}", token, next.peek());
        match self.collection_stack.last() {
            Some((last, _)) => match last {
                JsonCollection::Object(_, _, _) => {
                    match token {
                        '}' => {
                            // We're ready to close the object
                            self.complete_collection(CompletionState::Complete);
                            Ok(0)
                        }
                        // We can safely ignore these tokens
                        ',' | ':' => Ok(0),
                        // look for a new key or value
                        _ => self.find_any_starting_value(token, next),
                    }
                }
                JsonCollection::Array(_, _, close) => {
                    let close = *close;
                    // We could be expecting:
                    // - A value
                    // - a comma
                    // - a closing bracket
                    match token {
                        c if c == close => {
                            // We're ready to close the sequence
                            self.complete_collection(CompletionState::Complete);
                            Ok(0)
                        }
                        // Skip these tokens
                        ',' => Ok(0),
                        _ => self.find_any_starting_value(token, next),
                    }
                }
                JsonCollection::Text(TextKind::TripleQuoted, ..) => {
                    // We should be expecting:
                    if token == '"' {
                        let is_triple_quoted = next
                            .next_if(|&(_, c)| c == '"')
                            .and_then(|_| next.next_if(|&(_, c)| c == '"'))
                            .is_some();

                        if is_triple_quoted {
                            self.complete_collection(CompletionState::Complete);
                            Ok(2)
                        } else {
                            self.consume(token)
                        }
                    } else {
                        self.consume(token)
                    }
                }
                JsonCollection::Text(TextKind::Quoted, ..) => {
                    // We could be expecting:
                    // - A closing quote
                    // - A character
                    match token {
                        '"' => {
                            // It's possible that the LLM messed up the escaping
                            // We'll try to fix it.
                            if self.should_close_string(next, '"') {
                                self.complete_collection(CompletionState::Complete);
                                Ok(0)
                            } else {
                                self.consume(token)
                            }
                        }
                        '\\' => {
                            // Capture escaped characters
                            match next.peek() {
                                Some((_, 'n')) => {
                                    self.consume('\n')?;
                                    Ok(1)
                                }
                                Some((_, 't')) => {
                                    self.consume('\t')?;
                                    Ok(1)
                                }
                                Some((_, 'r')) => {
                                    self.consume('\r')?;
                                    Ok(1)
                                }
                                Some((_, 'b')) => {
                                    self.consume('\x08')?;
                                    Ok(1)
                                }
                                Some((_, 'f')) => {
                                    self.consume('\x0C')?;
                                    Ok(1)
                                }
                                Some((_, '\\')) => {
                                    self.consume('\\')?;
                                    Ok(1)
                                }
                                Some((_, '"')) => {
                                    self.consume_decoded('"')?;
                                    Ok(1)
                                }
                                Some((_, '/')) => {
                                    self.consume_decoded('/')?;
                                    Ok(1)
                                }
                                Some((_, 'u')) => {
                                    // `next.peek()` is 'u'. Consume 'u' and up to 4 hex digits.
                                    next.next();
                                    let mut hex = String::with_capacity(4);
                                    let mut consumed = 1;
                                    for _ in 0..4 {
                                        if let Some(&(_, c)) = next.peek() {
                                            if c.is_ascii_hexdigit() {
                                                next.next();
                                                hex.push(c);
                                                consumed += 1;
                                            } else {
                                                break;
                                            }
                                        } else {
                                            break;
                                        }
                                    }
                                    if hex.len() == 4 {
                                        if let Ok(code) = u16::from_str_radix(&hex, 16) {
                                            if (0xD800..=0xDBFF).contains(&code) {
                                                // High surrogate: look ahead for a `\uXXXX` low surrogate.
                                                #[allow(clippy::unused_peekable)]
                                                let mut look = next.clone();
                                                if matches!(look.next(), Some((_, '\\')))
                                                    && matches!(look.next(), Some((_, 'u')))
                                                {
                                                    let mut low_hex = String::with_capacity(4);
                                                    for _ in 0..4 {
                                                        if let Some((_, c)) = look.next() {
                                                            if c.is_ascii_hexdigit() {
                                                                low_hex.push(c);
                                                            } else {
                                                                break;
                                                            }
                                                        } else {
                                                            break;
                                                        }
                                                    }
                                                    if low_hex.len() == 4 {
                                                        if let Ok(low) =
                                                            u16::from_str_radix(&low_hex, 16)
                                                        {
                                                            if (0xDC00..=0xDFFF).contains(&low) {
                                                                let combined = 0x10000
                                                                    + ((u32::from(code) - 0xD800)
                                                                        << 10)
                                                                    + (u32::from(low) - 0xDC00);
                                                                if let Some(ch) =
                                                                    char::from_u32(combined)
                                                                {
                                                                    self.consume_decoded(ch)?;
                                                                    return Ok(consumed + 6);
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            } else if let Some(ch) = char::from_u32(u32::from(code))
                                            {
                                                self.consume_decoded(ch)?;
                                                return Ok(consumed);
                                            }
                                        }
                                    }
                                    // Incomplete or invalid `\u...` escape: preserve literally and
                                    // advance only by the characters actually consumed.
                                    self.consume(token)?;
                                    self.consume('u')?;
                                    for c in hex.chars() {
                                        self.consume(c)?;
                                    }
                                    Ok(consumed)
                                }
                                _ => self.consume(token),
                            }
                        }
                        _ => self.consume(token),
                    }
                }
                JsonCollection::Text(TextKind::TripleBacktick, ..) => {
                    // We could be expecting:
                    // - A closing backtick
                    // - A character
                    if token == '`' {
                        let is_triple_quoted = next
                            .next_if(|&(_, c)| c == '`')
                            .and_then(|_| next.next_if(|&(_, c)| c == '`'))
                            .is_some();

                        if is_triple_quoted {
                            self.complete_collection(CompletionState::Complete);
                            Ok(2)
                        } else {
                            self.consume(token)
                        }
                    } else {
                        self.consume(token)
                    }
                }
                JsonCollection::Text(TextKind::Backtick, ..) => {
                    // We could be expecting:
                    // - A closing backtick
                    // - A character
                    match token {
                        '`' => {
                            if self.should_close_string(next, '`') {
                                self.complete_collection(CompletionState::Complete);
                                Ok(0)
                            } else {
                                self.consume(token)
                            }
                        }
                        _ => self.consume(token),
                    }
                }
                JsonCollection::Text(TextKind::SingleQuoted, ..) => {
                    // We could be expecting:
                    // - A closing quote
                    // - A character
                    // - A space
                    match token {
                        '\'' => {
                            // It's possible that the LLM messed up the escaping
                            // We'll try to fix it.
                            if self.should_close_string(next, '\'') {
                                self.complete_collection(CompletionState::Complete);
                                Ok(0)
                            } else {
                                self.consume(token)
                            }
                        }
                        _ => self.consume(token),
                    }
                }
                JsonCollection::Text(TextKind::Unquoted, ..) => {
                    // We could be expecting:
                    // - A terminating json character (comma, colon, bracket, space, newline)
                    // - A character
                    let res = self.consume(token);
                    if let CloseStringResult::Close(count, completion) =
                        self.should_close_unescaped_string(next)
                    {
                        self.complete_collection(completion);
                        Ok(count)
                    } else {
                        res
                    }
                }
                JsonCollection::Text(TextKind::TrailingComment, ..) => {
                    // We could be expecting:
                    // - A newline
                    // - A character
                    match token {
                        '\n' => {
                            // We're ready to close the comment
                            self.complete_collection(CompletionState::Complete);
                            Ok(0)
                        }
                        _ => self.consume(token),
                    }
                }
                JsonCollection::Text(TextKind::BlockComment, ..) => {
                    // We could be expecting:
                    // - A closing comment
                    // - A character
                    match token {
                        '*' => {
                            // We could be closing the comment
                            match next.peek() {
                                Some((_, '/')) => {
                                    // We're ready to close the comment
                                    self.complete_collection(CompletionState::Complete);
                                    Ok(1)
                                }
                                _ => Ok(0),
                            }
                        }
                        _ => self.consume(token),
                    }
                }
            },
            None => {
                // We could be expecting:
                // - A value
                // - Any leading whitespace
                let preview = next.peekable();
                self.find_any_starting_value(token, preview)
            }
        }
    }

    fn push_text(&mut self, kind: TextKind, initial: impl Into<String>) {
        self.collection_stack.push((
            JsonCollection::Text(kind, initial.into(), CompletionState::Incomplete),
            Vec::default(),
        ));
    }

    fn push_container(&mut self, container: JsonCollection<'s>) -> Result<(), JsonishError> {
        let open_containers = self
            .collection_stack
            .iter()
            .filter(|(c, _)| !matches!(c, JsonCollection::Text(..)))
            .count();
        if open_containers >= super::MAX_COLLECTION_DEPTH {
            return Err(JsonishError::DepthLimitReached);
        }
        self.collection_stack.push((container, Vec::default()));
        Ok(())
    }

    /// Attempts to start parsing a new JSON value from the given token character.
    /// Pushes the appropriate collection type onto the stack and returns the
    /// number of additional characters consumed from `next`.
    fn find_any_starting_value(
        &mut self,
        token: char,
        mut next: Peekable<impl Iterator<Item = (usize, char)> + Clone>,
    ) -> Result<usize, JsonishError> {
        match token {
            '{' => {
                self.push_container(JsonCollection::Object(
                    vec![],
                    vec![],
                    CompletionState::Incomplete,
                ))?;
            }
            '[' => {
                self.push_container(JsonCollection::Array(
                    vec![],
                    CompletionState::Incomplete,
                    ']',
                ))?;
            }
            '(' => {
                if super::is_tuple_start(next.clone().map(|(_, c)| c))? {
                    self.push_container(JsonCollection::Array(
                        vec![],
                        CompletionState::Incomplete,
                        ')',
                    ))?;
                } else {
                    self.push_text(TextKind::Unquoted, "(");
                    if let CloseStringResult::Close(count, completion) =
                        self.should_close_unescaped_string(next)
                    {
                        self.complete_collection(completion);
                        return Ok(count);
                    }
                }
            }
            '"' => {
                // Peek if next 2 characters are also quotes
                let is_triple_quoted = {
                    next.next_if(|&(_, c)| c == '"')
                        .and_then(|_| next.next_if(|&(_, c)| c == '"'))
                        .is_some()
                };

                if is_triple_quoted {
                    self.push_text(TextKind::TripleQuoted, "");
                    return Ok(2);
                }
                // Reset quote tracking for the new string
                self.reset_quote_tracking();
                self.push_text(TextKind::Quoted, "");
            }
            '\'' => {
                self.push_text(TextKind::SingleQuoted, "");
            }
            '`' => {
                // Peek if next 2 characters are also quotes
                let is_triple_quoted = {
                    next.next_if(|&(_, c)| c == '`')
                        .and_then(|_| next.next_if(|&(_, c)| c == '`'))
                        .is_some()
                };

                if is_triple_quoted {
                    self.push_text(TextKind::TripleBacktick, "");
                    return Ok(2);
                }
                self.push_text(TextKind::Backtick, "");
            }
            '/' => {
                // Could be a comment
                match next.peek() {
                    Some((_, '/')) => {
                        self.push_text(TextKind::TrailingComment, "");
                        return Ok(1);
                    }
                    Some((_, '*')) => {
                        self.push_text(TextKind::BlockComment, "");
                        return Ok(1);
                    }
                    _ => {
                        // if we're in an object, this could be the beginning of a string
                        // say a path?
                        if matches!(
                            self.collection_stack.last(),
                            Some((JsonCollection::Object(_, _, _), _))
                        ) {
                            self.push_text(TextKind::Unquoted, token.to_string());
                            return Ok(0);
                        }
                    }
                }
            }
            x if x.is_whitespace() => {}
            x => {
                self.push_text(TextKind::Unquoted, x.to_string());
                if let CloseStringResult::Close(count, completion) =
                    self.should_close_unescaped_string(next)
                {
                    self.complete_collection(completion);
                    return Ok(count);
                }
            }
        }

        Ok(0)
    }
}

/// Looks past a comma and space inside an unquoted object value for a comment,
/// a new line or a new key, any of which means that the comma ended the value.
/// Every character read is added to `buffer`.
fn comma_ends_value(
    next: &mut Peekable<impl Iterator<Item = (usize, char)>>,
    buffer: &mut String,
) -> bool {
    let mut anything_but_whitespace = false;
    while let Some((_, c)) = next.next() {
        anything_but_whitespace |= !c.is_whitespace();
        buffer.push(c);
        match c {
            ' ' => {}
            // Likely end of the key as the LLM generated a ", " token by mistake instead of a ","
            // so drop the comma
            '\n' if !anything_but_whitespace => return true,
            '\n' => {}
            // This is likely a comment
            '/' if matches!(next.peek(), Some((_, '/' | '*'))) => return true,
            '/' => {}
            // This is likely a new key
            '"' => return true,
            _ => break,
        }
    }
    false
}

/// Result of `should_close_unescaped_string`: either close the string with a
/// character count and completion state, or continue accumulating characters.
#[derive(Debug, PartialEq)]
enum CloseStringResult {
    Close(usize, CompletionState),
    Continue,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test the `InObjectValue` branch of `should_close_unescaped_string` directly.
    ///
    /// The off-by-one bug on this branch only manifests during streaming (multiple
    /// `parse()` calls on successive chunks), not in single-pass parsing. Testing
    /// through the public `parse()` API cannot catch it because the re-processed
    /// character gets absorbed harmlessly. So we test the private function directly
    /// by setting up the collection stack to simulate being inside an object value.
    #[test]
    fn test_should_close_unescaped_string_in_object_value_exhausted() {
        let mut state = JsonParseState::new();
        // Set up stack: Object with one key but no value yet (InObjectValue),
        // then an UnquotedString being accumulated on top.
        state.collection_stack.push((
            JsonCollection::Object(vec!["key".into()], vec![], CompletionState::Incomplete),
            Vec::default(),
        ));
        state.collection_stack.push((
            JsonCollection::Text(
                TextKind::Unquoted,
                "hello".into(),
                CompletionState::Incomplete,
            ),
            Vec::default(),
        ));

        // Remaining chars: "world" — no ',' or '}' to trigger Complete
        let remaining: Vec<(usize, char)> = vec![(0, 'w'), (1, 'o'), (2, 'r'), (3, 'l'), (4, 'd')];
        let result = state.should_close_unescaped_string(remaining.into_iter().peekable());

        // counter should be 5 (last idx=4, +1), not 4
        assert_eq!(
            result,
            CloseStringResult::Close(5, CompletionState::Incomplete)
        );
    }
}
