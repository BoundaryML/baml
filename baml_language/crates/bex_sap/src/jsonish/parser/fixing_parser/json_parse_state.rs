use std::iter::Peekable;

use super::json_collection::JsonCollection;
use crate::jsonish::{CompletionState, JsonishError, Value, value::Fixes};

#[derive(Debug, Default, Clone)]
struct StringQuoteTracking {
    trailing_backslashes: usize,
    unescaped_quote_count: usize,
}

#[derive(Debug)]
pub(super) struct JsonParseState<'s> {
    pub(super) collection_stack: Vec<(JsonCollection<'s>, Vec<Fixes>)>,

    pub(super) completed_values: Vec<(&'static str, Value<'s>, Vec<Fixes>)>,

    string_quote_tracking: StringQuoteTracking,
}

#[derive(Clone, Debug)]
enum Pos {
    InNothing,
    Unknown,
    InObjectKey,
    InObjectValue,
    InArray(char),
}

impl<'s> JsonParseState<'s> {
    pub(super) fn new() -> Self {
        JsonParseState {
            collection_stack: vec![],
            completed_values: vec![],
            string_quote_tracking: StringQuoteTracking::default(),
        }
    }

    fn reset_quote_tracking(&mut self) {
        self.string_quote_tracking = StringQuoteTracking::default();
    }

    fn update_quote_tracking(&mut self, token: char) {
        if token == '\\' {
            self.string_quote_tracking.trailing_backslashes += 1;
        } else {
            if token == '"' {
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
                    panic!("Unexpected value: {value:?} in collection stack: {last:?}");
                }
            }
        } else {
            self.completed_values.push((name, value, fixes));
        }
    }

    fn consume(&mut self, token: char) -> Result<usize, JsonishError> {
        let is_quoted_string = matches!(
            self.collection_stack.last(),
            Some((JsonCollection::QuotedString(..), _))
        );
        if is_quoted_string {
            self.update_quote_tracking(token);
        }

        let Some((last, _)) = self.collection_stack.last_mut() else {
            return Err(JsonishError::NoCollectionForToken(token));
        };
        match last {
            JsonCollection::QuotedString(s, _)
            | JsonCollection::TripleQuotedString(s, _)
            | JsonCollection::BlockComment(s, _)
            | JsonCollection::SingleQuotedString(s, _)
            | JsonCollection::BacktickString(s, _)
            | JsonCollection::TripleBacktickString {
                content: (s, _), ..
            }
            | JsonCollection::UnquotedString(s, _)
            | JsonCollection::TrailingComment(s, _) => {
                s.to_mut().push(token);
            }
            JsonCollection::Object(_, _, _) | JsonCollection::Array(_, _, _) => {
                panic!("Unexpected token: {token:?} in: {last:?}");
            }
        }
        Ok(0)
    }

    fn should_close_unescaped_string(
        &mut self,
        mut next: Peekable<impl Iterator<Item = (usize, char)>>,
    ) -> CloseStringResult {
        let pos: Pos = if self.collection_stack.len() >= 2 {
            self.collection_stack
                .get(self.collection_stack.len() - 2)
                .map(|(c, _)| match c {
                    JsonCollection::Object(keys, values, _) => {
                        if keys.len() == values.len() {
                            Pos::InObjectKey
                        } else {
                            Pos::InObjectValue
                        }
                    }
                    JsonCollection::Array(_, _, close) => Pos::InArray(*close),
                    _ => Pos::Unknown,
                })
                .unwrap()
        } else {
            Pos::InNothing
        };
        match pos {
            Pos::InNothing => {
                let mut counter = 0;
                for (idx, c) in next.by_ref() {
                    counter = idx;
                    match c {
                        '{' | '[' => {
                            return CloseStringResult::Close(idx, CompletionState::Complete);
                        }
                        x => {
                            let _ = self.consume(x);
                        }
                    }
                }
                CloseStringResult::Close(counter + 1, CompletionState::Incomplete)
            }
            Pos::Unknown => CloseStringResult::Continue,
            Pos::InObjectKey => {
                let mut counter = 0;
                for (idx, c) in next.by_ref() {
                    counter = idx;
                    match c {
                        ':' => return CloseStringResult::Close(idx, CompletionState::Complete),
                        x => {
                            let _ = self.consume(x);
                        }
                    }
                }
                CloseStringResult::Close(counter + 1, CompletionState::Incomplete)
            }
            Pos::InObjectValue => {
                let mut counter = 0;
                while let Some((idx, c)) = next.next() {
                    counter = idx;
                    match c {
                        ',' => {
                            let Some((JsonCollection::UnquotedString(current_value, _), _)) =
                                self.collection_stack.last()
                            else {
                                return CloseStringResult::Close(idx, CompletionState::Complete);
                            };

                            let is_numeric = current_value.trim().parse::<f64>().is_ok();
                            let is_bool = current_value.trim().eq_ignore_ascii_case("true")
                                || current_value.trim().eq_ignore_ascii_case("false");
                            let is_null = current_value.trim().eq_ignore_ascii_case("null");
                            let is_identifier =
                                !(current_value.contains(' ') || current_value.contains('('));
                            let is_possible_value =
                                is_numeric || is_bool || is_null || is_identifier;

                            if let Some((_, next_c)) = next.peek() {
                                match next_c {
                                    '\n' => {
                                        log::debug!("Closing due to: newline after comma");
                                        return CloseStringResult::Close(
                                            idx,
                                            CompletionState::Complete,
                                        );
                                    }
                                    ' ' => {
                                        log::debug!("Testing for comment after space + comma");
                                        if is_possible_value {
                                            return CloseStringResult::Close(
                                                idx,
                                                CompletionState::Complete,
                                            );
                                        }
                                        let mut buffer = ",".to_string();
                                        let mut anything_but_whitespace = false;
                                        while let Some((_, next_next_c)) = next.next() {
                                            anything_but_whitespace = anything_but_whitespace
                                                || !next_next_c.is_whitespace();
                                            buffer.push(next_next_c);
                                            match next_next_c {
                                                ' ' => {}
                                                '\n' => {
                                                    if anything_but_whitespace {
                                                    } else {
                                                        log::debug!(
                                                            "Closing due to: newline after comma + space"
                                                        );
                                                        return CloseStringResult::Close(
                                                            idx,
                                                            CompletionState::Complete,
                                                        );
                                                    }
                                                }
                                                '/' => match next.peek() {
                                                    Some((_, '/')) => {
                                                        return CloseStringResult::Close(
                                                            idx,
                                                            CompletionState::Complete,
                                                        );
                                                    }
                                                    Some((_, '*')) => {
                                                        return CloseStringResult::Close(
                                                            idx,
                                                            CompletionState::Complete,
                                                        );
                                                    }
                                                    _ => {
                                                    }
                                                },
                                                '"' => {
                                                    log::debug!(
                                                        "Closing due to: new key after space + comma"
                                                    );
                                                    return CloseStringResult::Close(
                                                        idx,
                                                        CompletionState::Complete,
                                                    );
                                                }
                                                _x => {
                                                    break;
                                                }
                                            }
                                        }
                                        for c in buffer.chars() {
                                            let _ = self.consume(c);
                                        }
                                    }
                                    _ => {
                                        let _ = self.consume(c);
                                    }
                                }
                            } else {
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
            Pos::InArray(close) => {
                let mut counter = 0;
                for (idx, c) in next {
                    counter = idx;
                    match c {
                        ',' => return CloseStringResult::Close(idx, CompletionState::Complete),
                        c if c == close => {
                            return CloseStringResult::Close(idx, CompletionState::Complete);
                        }
                        x => {
                            let _ = self.consume(x);
                        }
                    }
                }
                counter += 1;
                CloseStringResult::Close(counter, CompletionState::Incomplete)
            }
        }
    }

    fn should_close_string(
        &mut self,
        mut next: Peekable<impl Iterator<Item = (usize, char)>>,
        closing_char: char,
    ) -> bool {
        let (has_some_object, in_object_key, in_object_value, array_end) =
            if self.collection_stack.len() >= 2 {
                self.collection_stack
                    .get(self.collection_stack.len() - 2)
                    .map(|(c, _)| match c {
                        JsonCollection::Object(keys, values, _) => {
                            if keys.len() == values.len() {
                                (true, false, None)
                            } else {
                                (false, true, None)
                            }
                        }
                        JsonCollection::Array(_, _, close) => (false, false, Some(*close)),
                        _ => (false, false, None),
                    })
                    .map(|(a, b, c)| (true, a, b, c))
                    .unwrap()
            } else {
                (false, false, false, None)
            };
        let in_array = array_end.is_some();
        let closing_char_count = if closing_char == '"' {
            let (last, _) = self.collection_stack.last().unwrap();
            match last {
                JsonCollection::QuotedString(..) => {
                    self.string_quote_tracking.unescaped_quote_count
                }
                _ => 0,
            }
        } else {
            0
        };

        if let Some((_idx, next_char)) = next.peek() {
            match next_char {
                ':' | '}' if in_object_key => {
                    log::debug!("Closing due to: key");
                    true
                }
                ',' if in_object_value || in_array => {
                    if closing_char_count % 2 == 0 {
                        log::debug!("Closing due to: value");
                        true
                    } else {
                        false
                    }
                }
                '}' if in_object_value => {
                    log::debug!("Closing due to: value");
                    true
                }
                c if Some(*c) == array_end => {
                    log::debug!("Closing due to: array");
                    true
                }
                ' ' | '\t' | '\n' => {
                    while let Some((_, c)) = next.next() {
                        match c {
                            ' ' | '\t' | '\n' => {}
                            '}' if in_object_key || in_object_value => return true,
                            ':' if in_object_key => return true,
                            ',' if in_object_value => return true,
                            ',' if in_array => return true,
                            c if Some(c) == array_end => return true,
                            '/' => {
                                match next.peek() {
                                    Some((_, '/')) => {
                                        return true;
                                    }
                                    Some((_, '*')) => {
                                        return true;
                                    }
                                    _ => return false,
                                }
                            }
                            _ => return false,
                        }
                    }
                    true
                }
                x if closing_char == *x => {
                    false
                }
                '{' | '"' | '\'' | '[' => !has_some_object,
                _ => {
                    false
                }
            }
        } else {
            true
        }
    }

    pub(super) fn process_token(
        &mut self,
        token: char,
        mut next: Peekable<impl Iterator<Item = (usize, char)> + Clone>,
    ) -> Result<usize, JsonishError> {
        match self.collection_stack.last() {
            Some((last, _)) => match last {
                JsonCollection::Object(_, _, _) => {
                    match token {
                        '}' => {
                            self.complete_collection(CompletionState::Complete);
                            Ok(0)
                        }
                        ',' | ':' => Ok(0),
                        _ => self.find_any_starting_value(token, next),
                    }
                }
                JsonCollection::Array(_, _, close) => {
                    let close = *close;
                    match token {
                        c if c == close => {
                            self.complete_collection(CompletionState::Complete);
                            Ok(0)
                        }
                        ',' => Ok(0),
                        _ => self.find_any_starting_value(token, next),
                    }
                }
                JsonCollection::TripleQuotedString(_, _) => {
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
                JsonCollection::QuotedString(_, _) => {
                    match token {
                        '"' => {
                            if self.should_close_string(next, '"') {
                                self.complete_collection(CompletionState::Complete);
                                Ok(0)
                            } else {
                                self.consume(token)
                            }
                        }
                        '\\' => {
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
                                    self.consume('"')?;
                                    Ok(1)
                                }
                                Some((_, 'u')) => {
                                    let mut buffer = String::new();
                                    buffer.push(token);
                                    for _ in 0..4 {
                                        if let Some((_, c)) = next.next() {
                                            buffer.push(c);
                                        } else {
                                            break;
                                        }
                                    }
                                    for c in buffer.chars() {
                                        let _ = self.consume(c);
                                    }
                                    Ok(5)
                                }
                                _ => self.consume(token),
                            }
                        }
                        _ => self.consume(token),
                    }
                }
                JsonCollection::TripleBacktickString { .. } => {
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
                JsonCollection::BacktickString(_, _) => {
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
                JsonCollection::SingleQuotedString(_, _) => {
                    match token {
                        '\'' => {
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
                JsonCollection::UnquotedString(_, _) => {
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
                JsonCollection::TrailingComment(_, _) => {
                    match token {
                        '\n' => {
                            self.complete_collection(CompletionState::Complete);
                            Ok(0)
                        }
                        _ => self.consume(token),
                    }
                }
                JsonCollection::BlockComment(_, _) => {
                    match token {
                        '*' => {
                            match next.peek() {
                                Some((_, '/')) => {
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
                let preview = next.peekable();
                self.find_any_starting_value(token, preview)
            }
        }
    }

    #[allow(clippy::unnecessary_wraps)]
    fn find_any_starting_value(
        &mut self,
        token: char,
        mut next: Peekable<impl Iterator<Item = (usize, char)> + Clone>,
    ) -> Result<usize, JsonishError> {
        match token {
            '{' => {
                self.collection_stack.push((
                    JsonCollection::Object(vec![], vec![], CompletionState::Incomplete),
                    Vec::default(),
                ));
            }
            '[' | '(' if token == '[' || super::is_tuple_start(next.clone().map(|(_, c)| c)) => {
                self.collection_stack.push((
                    JsonCollection::Array(
                        vec![],
                        CompletionState::Incomplete,
                        if token == '(' { ')' } else { ']' },
                    ),
                    Vec::default(),
                ));
            }
            '"' => {
                let is_triple_quoted = {
                    next.next_if(|&(_, c)| c == '"')
                        .and_then(|_| next.next_if(|&(_, c)| c == '"'))
                        .is_some()
                };

                if is_triple_quoted {
                    self.collection_stack.push((
                        JsonCollection::TripleQuotedString("".into(), CompletionState::Incomplete),
                        Vec::default(),
                    ));
                    return Ok(2);
                }
                self.reset_quote_tracking();
                self.collection_stack.push((
                    JsonCollection::QuotedString("".into(), CompletionState::Incomplete),
                    Vec::default(),
                ));
            }
            '\'' => {
                self.collection_stack.push((
                    JsonCollection::SingleQuotedString("".into(), CompletionState::Incomplete),
                    Vec::default(),
                ));
            }
            '`' => {
                let is_triple_quoted = {
                    next.next_if(|&(_, c)| c == '`')
                        .and_then(|_| next.next_if(|&(_, c)| c == '`'))
                        .is_some()
                };

                if is_triple_quoted {
                    self.collection_stack.push((
                        JsonCollection::TripleBacktickString {
                            lang: None,
                            path: None,
                            content: ("".into(), CompletionState::Incomplete),
                        },
                        Vec::default(),
                    ));
                    return Ok(2);
                }
                self.collection_stack.push((
                    JsonCollection::BacktickString("".into(), CompletionState::Incomplete),
                    Vec::default(),
                ));
            }
            '/' => {
                match next.peek() {
                    Some((_, '/')) => {
                        self.collection_stack.push((
                            JsonCollection::TrailingComment("".into(), CompletionState::Incomplete),
                            Vec::default(),
                        ));
                        return Ok(1);
                    }
                    Some((_, '*')) => {
                        self.collection_stack.push((
                            JsonCollection::BlockComment("".into(), CompletionState::Incomplete),
                            Vec::default(),
                        ));
                        return Ok(1);
                    }
                    _ => {
                        if matches!(
                            self.collection_stack.last(),
                            Some((JsonCollection::Object(_, _, _), _))
                        ) {
                            self.collection_stack.push((
                                JsonCollection::UnquotedString(
                                    token.to_string().into(),
                                    CompletionState::Incomplete,
                                ),
                                Vec::default(),
                            ));
                            return Ok(0);
                        }
                    }
                }
            }
            x if x.is_whitespace() => {}
            x => {
                self.collection_stack.push((
                    JsonCollection::UnquotedString(
                        x.to_string().into(),
                        CompletionState::Incomplete,
                    ),
                    Vec::default(),
                ));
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

#[derive(Debug, PartialEq)]
enum CloseStringResult {
    Close(usize, CompletionState),
    Continue,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_close_unescaped_string_in_object_value_exhausted() {
        let mut state = JsonParseState::new();
        state.collection_stack.push((
            JsonCollection::Object(vec!["key".into()], vec![], CompletionState::Incomplete),
            Vec::default(),
        ));
        state.collection_stack.push((
            JsonCollection::UnquotedString("hello".into(), CompletionState::Incomplete),
            Vec::default(),
        ));

        let remaining: Vec<(usize, char)> = vec![(0, 'w'), (1, 'o'), (2, 'r'), (3, 'l'), (4, 'd')];
        let result = state.should_close_unescaped_string(remaining.into_iter().peekable());

        assert_eq!(
            result,
            CloseStringResult::Close(5, CompletionState::Incomplete)
        );
    }
}
