//! JSON text (RFC 8259) to [`JsonNode`].
//!
//! The only JSON parser of the runtime: every target reads host arguments,
//! `baml.json.parse` and `baml.json.decode` with it. Syntax errors read as
//! `serde_json` words them (`expected value at line 1 column 1`), which is what
//! `baml.json.ParseError` has always said. It links nothing but `core` number
//! parsing, so small wasm32 programs can afford it.

use std::{borrow::Cow, collections::BinaryHeap, ptr};

use bex2_abi::OSWorker;
use bex2_heap_types::{ThinPtr, TypeObject, Value};

use crate::{
    json::{JsonNode, dynamic_json_elem_type},
    native_stack::{on_thread_stack, stack_is_low, with_json_parse_stack},
    ops::{array_extend_local_from_roots, map_set_decoded},
};

/// Arrays and objects may nest this deep, less one (as in `serde_json`).
const MAX_CONTAINERS: usize = 128;

/// A JSON number, classified the way BAML types it.
pub(crate) enum Num<'t> {
    Int(i64),
    /// An integer outside `i64`, as written.
    Big(&'t str),
    Float(f64),
    /// A fraction or exponent form too large for `float`.
    Overflow,
}

/// A cursor over JSON text. Values are read in document order.
pub(crate) struct Scanner<'t> {
    text: &'t str,
    pos: usize,
    containers: usize,
    /// How many keys the last object had that [`Self::baml_json`] read. The
    /// next one likely has as many.
    last_len: usize,
}

/// Most room to make for an object whose size is only a guess.
const MAX_GUESS: usize = 16;

type Scan<T> = Result<T, String>;

const EOF_VALUE: &str = "EOF while parsing a value";
const EOF_STRING: &str = "EOF while parsing a string";
const BAD_NUMBER: &str = "invalid number";

impl<'t> Scanner<'t> {
    pub(crate) fn new(text: &'t str) -> Self {
        Self {
            text,
            pos: 0,
            containers: 0,
            last_len: 0,
        }
    }

    /// `what` at the 1-based line and column (in bytes) of the byte before `end`.
    #[cold]
    fn message_at(&self, what: &str, end: usize) -> String {
        let before = &self.text.as_bytes()[..end.min(self.text.len())];
        let line_start = before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        let line = before.split(|&b| b == b'\n').count();
        let column = before.len() - line_start;
        format!("{what} at line {line} column {column}")
    }

    /// An error about the byte just consumed.
    fn err<T>(&self, what: &str) -> Scan<T> {
        Err(self.message_at(what, self.pos))
    }

    /// An error about the byte that comes next.
    fn err_next<T>(&self, what: &str) -> Scan<T> {
        Err(self.message_at(what, self.pos + 1))
    }

    #[inline]
    fn next_is(&self, byte: u8) -> bool {
        self.byte() == Some(byte)
    }

    #[inline]
    fn byte(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    /// Skips whitespace and returns the next byte without consuming it.
    #[inline]
    pub(crate) fn peek(&mut self) -> Option<u8> {
        loop {
            match self.byte() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                other => return other,
            }
        }
    }

    /// Checks that nothing but whitespace is left.
    pub(crate) fn end(&mut self) -> Scan<()> {
        match self.peek() {
            None => Ok(()),
            Some(_) => self.err_next("trailing characters"),
        }
    }

    /// Consumes a value's first byte and the rest of the word it starts.
    pub(crate) fn word(&mut self, word: &str) -> Scan<()> {
        self.pos += 1;
        for &expected in &word.as_bytes()[1..] {
            let Some(b) = self.byte() else {
                return self.err(EOF_VALUE);
            };
            self.pos += 1;
            if b != expected {
                return self.err("expected ident");
            }
        }
        Ok(())
    }

    fn digits(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.byte(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        self.pos > start
    }

    /// Reads the number that starts at the next byte (`-` or a digit).
    pub(crate) fn number(&mut self) -> Scan<Num<'t>> {
        let start = self.pos;
        if self.next_is(b'-') {
            self.pos += 1;
        }
        match self.byte() {
            None => return self.err(EOF_VALUE),
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.byte(), Some(b'0'..=b'9')) {
                    return self.err_next(BAD_NUMBER);
                }
            }
            Some(b'1'..=b'9') => {
                self.digits();
            }
            Some(_) => return self.err_next(BAD_NUMBER),
        }
        let mut integer = true;
        if self.next_is(b'.') {
            integer = false;
            self.pos += 1;
            if !self.digits() {
                let what = if self.byte().is_some() {
                    BAD_NUMBER
                } else {
                    EOF_VALUE
                };
                return self.err_next(what);
            }
        }
        if matches!(self.byte(), Some(b'e' | b'E')) {
            integer = false;
            self.pos += 1;
            if matches!(self.byte(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.digits() {
                let what = if self.byte().is_some() {
                    BAD_NUMBER
                } else {
                    EOF_VALUE
                };
                return self.err_next(what);
            }
        }
        let raw = &self.text[start..self.pos];
        if integer {
            return Ok(raw.parse().map_or(Num::Big(raw), Num::Int));
        }
        Ok(match raw.parse::<f64>() {
            Ok(f) if f.is_finite() => Num::Float(f),
            _ => Num::Overflow,
        })
    }

    /// The error for the number just read, which no BAML value can hold. The
    /// column counts characters.
    #[cold]
    fn number_err(&self, num: &Num<'_>) -> String {
        if let Num::Big(raw) = num {
            return format!("JSON integer `{raw}` exceeds bigint limit");
        }
        let before = &self.text[..self.pos];
        let line = 1 + before.matches('\n').count();
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        format!("number out of range at line {line} column {column}")
    }

    /// Reads the string whose opening quote is the next byte.
    pub(crate) fn string(&mut self) -> Scan<Cow<'t, str>> {
        self.pos += 1;
        let mut start = self.pos;
        let mut out = String::new();
        loop {
            let rest = &self.text.as_bytes()[self.pos..];
            let run = plain_prefix(rest);
            let Some(&stop) = rest.get(run) else {
                self.pos = self.text.len();
                return self.err(EOF_STRING);
            };
            let chunk = &self.text[start..self.pos + run];
            self.pos += run + 1;
            match stop {
                b'"' if out.is_empty() => return Ok(Cow::Borrowed(chunk)),
                b'"' => {
                    out.push_str(chunk);
                    return Ok(Cow::Owned(out));
                }
                b'\\' => {
                    out.push_str(chunk);
                    out.push(self.escape()?);
                    start = self.pos;
                }
                _ => {
                    return self
                        .err("control character (\\u0000-\\u001F) found while parsing a string");
                }
            }
        }
    }

    /// Reads the rest of an escape whose backslash was consumed.
    fn escape(&mut self) -> Scan<char> {
        let Some(b) = self.byte() else {
            return self.err(EOF_STRING);
        };
        self.pos += 1;
        Ok(match b {
            b'"' | b'\\' | b'/' => char::from(b),
            b'b' => '\u{08}',
            b'f' => '\u{0C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let unit = self.hex4()?;
                let code = if (0xD800..0xDC00).contains(&unit) {
                    for expected in *b"\\u" {
                        let Some(b) = self.byte() else {
                            return self.err(EOF_STRING);
                        };
                        self.pos += 1;
                        if b != expected {
                            return self.err("unexpected end of hex escape");
                        }
                    }
                    match self.hex4()? {
                        low @ 0xDC00..0xE000 => 0x1_0000 + ((unit - 0xD800) << 10) + (low - 0xDC00),
                        // Not a scalar value, so rejected below.
                        _ => unit,
                    }
                } else {
                    unit
                };
                match char::from_u32(code) {
                    Some(c) => c,
                    None => return self.err("lone leading surrogate in hex escape"),
                }
            }
            _ => return self.err("invalid escape"),
        })
    }

    fn hex4(&mut self) -> Scan<u32> {
        let Some(digits) = self.text.as_bytes().get(self.pos..self.pos + 4) else {
            self.pos = self.text.len();
            return self.err(EOF_STRING);
        };
        self.pos += 4;
        let mut unit = 0;
        for &b in digits {
            let Some(digit) = char::from(b).to_digit(16) else {
                return self.err("invalid escape");
            };
            unit = unit << 4 | digit;
        }
        Ok(unit)
    }

    /// Consumes the bracket that opens an array or object.
    pub(crate) fn open(&mut self) -> Scan<()> {
        self.containers += 1;
        if self.containers == MAX_CONTAINERS {
            return self.err_next("recursion limit exceeded");
        }
        self.pos += 1;
        Ok(())
    }

    /// Moves to the next item of the open container, consuming the comma
    /// before it. Consumes the closing bracket and returns `false` at the end.
    fn next_item(&mut self, first: bool, close: u8) -> Scan<bool> {
        let object = close == b'}';
        match self.peek() {
            None if object => return self.err_next("EOF while parsing an object"),
            None => return self.err_next("EOF while parsing a list"),
            Some(b) if b == close => {
                self.pos += 1;
                self.containers -= 1;
                return Ok(false);
            }
            Some(_) if first => return Ok(true),
            Some(b',') => self.pos += 1,
            Some(_) if object => return self.err_next("expected `,` or `}`"),
            Some(_) => return self.err_next("expected `,` or `]`"),
        }
        match self.peek() {
            None => self.err_next(EOF_VALUE),
            Some(b) if b == close => self.err_next("trailing comma"),
            Some(_) => Ok(true),
        }
    }

    /// Moves to the next element of the open array, if there is one.
    pub(crate) fn next_element(&mut self, first: bool) -> Scan<bool> {
        self.next_item(first, b']')
    }

    /// Reads the next key of the open object, and the colon after it.
    pub(crate) fn next_key(&mut self, first: bool) -> Scan<Option<Cow<'t, str>>> {
        if !self.next_item(first, b'}')? {
            return Ok(None);
        }
        if !self.next_is(b'"') {
            return self.err_next("key must be a string");
        }
        let key = self.string()?;
        match self.peek() {
            Some(b':') => self.pos += 1,
            Some(_) => return self.err_next("expected `:`"),
            None => return self.err_next("EOF while parsing an object"),
        }
        Ok(Some(key))
    }

    #[cold]
    pub(crate) fn no_value<T>(&mut self) -> Scan<T> {
        match self.peek() {
            None => self.err_next(EOF_VALUE),
            Some(_) => self.err_next("expected value"),
        }
    }

    /// Reads any value. A number no BAML value can hold becomes a NaN that
    /// indexes its message in `bad`: it only counts if no later duplicate of
    /// its key replaces it.
    fn node(&mut self, bad: &mut Vec<String>) -> Scan<JsonNode> {
        Ok(match self.peek() {
            Some(b'n') => {
                self.word("null")?;
                JsonNode::Null
            }
            Some(b't') => {
                self.word("true")?;
                JsonNode::Bool(true)
            }
            Some(b'f') => {
                self.word("false")?;
                JsonNode::Bool(false)
            }
            Some(b'"') => JsonNode::String(self.string()?.into_owned()),
            Some(b'-' | b'0'..=b'9') => {
                let num = self.number()?;
                match num {
                    Num::Int(i) => return Ok(JsonNode::Int(i)),
                    Num::Float(f) => return Ok(JsonNode::Float(f)),
                    Num::Big(raw) => {
                        if let Some(limbs) = decimal_limbs(raw) {
                            return Ok(JsonNode::BigInt(limbs));
                        }
                    }
                    Num::Overflow => {}
                }
                bad.push(self.number_err(&num));
                JsonNode::Float(f64::from_bits(f64::NAN.to_bits() + bad.len() as u64))
            }
            Some(b'[') => {
                self.open()?;
                let mut items = Vec::new();
                while self.next_element(items.is_empty())? {
                    items.push(self.node(bad)?);
                }
                JsonNode::Array(items)
            }
            Some(b'{') => {
                self.open()?;
                let mut entries = Vec::new();
                while let Some(key) = self.next_key(entries.is_empty())? {
                    entries.push((key.into_owned(), self.node(bad)?));
                }
                last_of_each_key(&mut entries);
                JsonNode::Object(entries)
            }
            _ => return self.no_value(),
        })
    }

    /// Reads any value as in-memory `json`, or `None` where [`Self::whole_node`]
    /// has none. The roots are then left as they are.
    pub(crate) fn baml_json(&mut self, w: &mut OSWorker) -> Option<Value> {
        if stack_is_low(w) {
            let worker = ptr::from_mut(w);
            // SAFETY: `w` is not used until the call returns.
            return on_thread_stack(w, || self.baml_json(unsafe { &mut *worker }));
        }
        Some(match self.peek()? {
            b'"' => w.alloc_string_val(&self.string().ok()?),
            b'[' => {
                self.open().ok()?;
                let ty = dynamic_json_elem_type(w);
                new_list(w, ty, |w, first| {
                    let more = self.next_element(first).ok()?;
                    Some(if more { Some(self.baml_json(w)?) } else { None })
                })?
            }
            b'{' => {
                self.open().ok()?;
                let (string, json) = (w.sentinels().string_type, dynamic_json_elem_type(w));
                let map = w.alloc_map_val(self.last_len.min(MAX_GUESS), string, json);
                let root = w.push_root(map);
                let mut len = 0;
                while let Some(key) = self.next_key(len == 0).ok()? {
                    len += 1;
                    let key = w.alloc_string_val(&key);
                    let r_key = w.push_root(key);
                    let value = self.baml_json(w)?;
                    // SAFETY: `root` holds the map.
                    unsafe { map_set_decoded(w, root, w.get_root(r_key), value) };
                    w.pop_roots_to(r_key);
                }
                self.last_len = len;
                let map = w.get_root(root);
                w.pop_roots_to(root);
                map
            }
            _ => self.whole_node()?.to_baml_json(w),
        })
    }

    /// Reads any value, or `None` if it is malformed or holds a number no BAML
    /// value can.
    pub(crate) fn whole_node(&mut self) -> Option<JsonNode> {
        let mut bad = Vec::new();
        self.node(&mut bad).ok().filter(|_| bad.is_empty())
    }
}

/// How many elements of a list wait on the root stack to be appended together.
const LIST_BATCH: usize = 64;

/// A new list of what `next` returns until it returns `Some(None)`, or `None`
/// if it does. `next` is told whether it is the first call.
pub(crate) fn new_list(
    w: &mut OSWorker,
    ty: ThinPtr<TypeObject>,
    mut next: impl FnMut(&mut OSWorker, bool) -> Option<Option<Value>>,
) -> Option<Value> {
    let list = w.alloc_array_val(0, ty);
    let root = w.push_root(list);
    let mut first = true;
    while let Some(value) = next(w, first)? {
        first = false;
        if w.push_root(value) - root == LIST_BATCH {
            // SAFETY: `root` holds a list that no other thread has seen.
            unsafe { array_extend_local_from_roots(w, root, root + 1) };
        }
    }
    // SAFETY: as above.
    unsafe { array_extend_local_from_roots(w, root, root + 1) };
    let list = w.get_root(root);
    w.pop_roots_to(root);
    Some(list)
}

/// How many bytes come before a quote, a backslash or a control byte.
fn plain_prefix(bytes: &[u8]) -> usize {
    const ONES: u64 = u64::MAX / 255;
    const HIGHS: u64 = ONES << 7;
    let (chunks, rest) = bytes.as_chunks::<8>();
    for (i, chunk) in chunks.iter().enumerate() {
        let word = u64::from_le_bytes(*chunk);
        let quote = word ^ (ONES * u64::from(b'"'));
        let slash = word ^ (ONES * u64::from(b'\\'));
        // Marks the high bit of each byte to stop at. A borrow can mark bytes
        // after the first one wrongly, but only the first counts.
        let stops = (word.wrapping_sub(ONES * 0x20) & !word
            | quote.wrapping_sub(ONES) & !quote
            | slash.wrapping_sub(ONES) & !slash)
            & HIGHS;
        if stops != 0 {
            return i * 8 + stops.trailing_zeros() as usize / 8;
        }
    }
    let stops = |&b: &u8| b < 0x20 || b == b'"' || b == b'\\';
    chunks.len() * 8 + rest.iter().position(stops).unwrap_or(rest.len())
}

/// Keeps one entry per key: the last value, where the key first stood.
fn last_of_each_key(entries: &mut Vec<(String, JsonNode)>) {
    if entries.len() <= 16
        && entries
            .iter()
            .enumerate()
            .all(|(i, (key, _))| entries[..i].iter().all(|(other, _)| other != key))
    {
        return;
    }
    let count = entries.len();
    // A heap sort is much less code than `sort_unstable`, and wasm programs
    // link this for their arguments.
    let order = entries.iter().enumerate();
    let order = BinaryHeap::from_iter(order.map(|(i, (key, _))| (key.as_str(), i)));
    let order: Vec<usize> = order
        .into_sorted_vec()
        .into_iter()
        .map(|(_, i)| i)
        .collect();
    let mut keep = vec![true; count];
    let mut first = order[0];
    for &index in &order[1..] {
        if entries[first].0 == entries[index].0 {
            // In order, so that the last value ends up in the first place.
            entries.swap(first, index);
            keep[index] = false;
        } else {
            first = index;
        }
    }
    if keep.contains(&false) {
        let mut keep = keep.into_iter();
        entries.retain(|_| keep.next() == Some(true));
    }
}

/// The message of the first number in `node` that [`Scanner::node`] marked.
fn first_bad(node: &JsonNode, bad: &mut Vec<String>) -> Option<String> {
    match node {
        JsonNode::Float(f) if f.is_nan() => {
            let index = f.to_bits() - f64::NAN.to_bits() - 1;
            Some(bad.swap_remove(usize::try_from(index).ok()?))
        }
        JsonNode::Array(items) => items.iter().find_map(|item| first_bad(item, bad)),
        JsonNode::Object(entries) => entries.iter().find_map(|(_, v)| first_bad(v, bad)),
        _ => None,
    }
}

/// Parses a whole JSON document.
pub fn parse_json(text: &str) -> Result<JsonNode, String> {
    let mut scanner = Scanner::new(text);
    let mut bad = Vec::new();
    let node = scanner.node(&mut bad)?;
    scanner.end()?;
    if !bad.is_empty()
        && let Some(message) = first_bad(&node, &mut bad)
    {
        return Err(message);
    }
    Ok(node)
}

/// Parses a whole JSON document as in-memory `json`.
pub(crate) fn parse_baml_json(w: &mut OSWorker, text: &str) -> Result<Value, String> {
    let mark = w.root_mark();
    let mut scanner = Scanner::new(text);
    if let Some(value) = scanner.baml_json(w)
        && scanner.end().is_ok()
    {
        return Ok(value);
    }
    w.pop_roots_to(mark);
    // Finds the message, or a later value for the key of the bad number.
    Ok(with_json_parse_stack(w, || parse_json(text))?.to_baml_json(w))
}

/// The integer `text` spells (an optional sign and ASCII digits) as canonical
/// little-endian two's-complement limbs, or `None` if it spells none or one
/// too large for `bigint`.
pub(crate) fn decimal_limbs(text: &str) -> Option<Vec<u64>> {
    /// The most digits a `u64` always holds, and its power of ten.
    const CHUNK: usize = 19;
    const CHUNK_POW: u64 = 10_000_000_000_000_000_000;

    let (negative, digits) = match text.as_bytes() {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        all => (false, all),
    };
    // The digit count comes first: the conversion is quadratic in it.
    if digits.is_empty()
        || digits.len() > baml_type::MAX_BIGINT_DECIMAL_DIGITS
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let mut limbs: Vec<u64> = Vec::new();
    let (head, chunks) = digits.split_at(digits.len() % CHUNK);
    for chunk in std::iter::once(head).chain(chunks.chunks(CHUNK)) {
        let mut carry = chunk.iter().fold(0, |n, d| n * 10 + u64::from(d - b'0'));
        for limb in &mut limbs {
            let wide = u128::from(*limb) * u128::from(CHUNK_POW) + u128::from(carry);
            #[allow(clippy::cast_possible_truncation)]
            {
                *limb = wide as u64;
                carry = (wide >> 64) as u64;
            }
        }
        if carry != 0 {
            limbs.push(carry);
        }
    }
    let bits =
        limbs.len() as u64 * 64 - limbs.last().map_or(0, |top| u64::from(top.leading_zeros()));
    if bits > baml_type::MAX_BIGINT_BITS {
        return None;
    }
    // A clear sign limb, dropped again below if it says nothing.
    limbs.push(0);
    if negative {
        let mut carry = true;
        for limb in &mut limbs {
            (*limb, carry) = (!*limb).overflowing_add(u64::from(carry));
        }
    }
    while let [.., below, top] = *limbs.as_slice()
        && top == if below >> 63 == 1 { u64::MAX } else { 0 }
    {
        limbs.pop();
    }
    Some(limbs)
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::*;

    /// What `serde_json` makes of `text`, with the numbers BAML cannot hold
    /// left to [`parse_json`]'s own tests.
    fn serde(text: &str) -> Result<serde_json::Value, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    fn same(node: &JsonNode, value: &serde_json::Value) -> bool {
        use serde_json::Value as V;
        match (node, value) {
            (JsonNode::Null, V::Null) => true,
            (JsonNode::Bool(a), V::Bool(b)) => a == b,
            (JsonNode::Int(a), V::Number(b)) => b.as_str().parse() == Ok(*a),
            (JsonNode::BigInt(a), V::Number(b)) => {
                b.as_str().parse::<BigInt>().is_ok_and(|b| big(a) == b)
            }
            (JsonNode::Float(a), V::Number(b)) => b.as_str().parse() == Ok(*a),
            (JsonNode::String(a), V::String(b)) => a == b,
            (JsonNode::Array(a), V::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
            }
            (JsonNode::Object(a), V::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|((ka, a), (kb, b))| ka == kb && same(a, b))
            }
            _ => false,
        }
    }

    fn big(limbs: &[u64]) -> BigInt {
        let bytes: Vec<u8> = limbs.iter().flat_map(|l| l.to_le_bytes()).collect();
        BigInt::from_signed_bytes_le(&bytes)
    }

    fn check(text: &str) {
        match (parse_json(text), serde(text)) {
            (Ok(node), Ok(value)) => assert!(same(&node, &value), "{text:?}: {node:?} {value:?}"),
            (Err(ours), Err(theirs)) => assert_eq!(ours, theirs, "{text:?}"),
            (Err(ours), Ok(_)) => assert!(
                ours.starts_with("number out of range") || ours.ends_with("exceeds bigint limit"),
                "{text:?}: {ours}"
            ),
            (Ok(node), Err(theirs)) => panic!("{text:?}: parsed {node:?}, serde: {theirs}"),
        }
    }

    #[test]
    fn agrees_with_serde_json_on_every_prefix_and_edit() {
        let documents = [
            r#"{"a": [1, -2.5e+3, true, false, null], "b": {"c": "x\n\u00e9\ud83d\ude00\"\\\/\b\f\r\t"}}"#,
            "[\n  0, -0, 0.5, 1E5,\n  9223372036854775807, -9223372036854775809\n]",
            r#"{"k":1,"j":2,"k":{"k":[]},"":"","\u006a":3}"#,
            "  \"é\\u0041\u{7f}\"\t\r\n",
        ];
        let bytes = b"\"\\{}[]:,-+.eE09 \nntfu/x\x01\x7f";
        for doc in documents {
            for (at, _) in doc.char_indices().chain([(doc.len(), ' ')]) {
                check(&doc[..at]);
                check(&doc[at..]);
                for &b in bytes {
                    let b = char::from(b);
                    check(&format!("{}{b}{}", &doc[..at], &doc[at..]));
                    if let Some(next) = doc[at..].chars().next() {
                        let rest = &doc[at + next.len_utf8()..];
                        check(&format!("{}{b}{rest}", &doc[..at]));
                        check(&format!("{}{rest}", &doc[..at]));
                    }
                }
            }
        }
    }

    #[test]
    fn agrees_with_serde_json_on_random_text() {
        let pieces = [
            "{", "}", "[", "]", ",", ":", "\"", "\"a\"", "\"b\"", "\"a\":", "1", "-", "0", ".5",
            "e", "E-2", "null", "true", "fals", "\\", "\\u", "d83d", "\\udc00", "\n", " ", "é",
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..200_000 {
            let mut text = String::new();
            loop {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text.push_str(pieces[usize::try_from(seed % 26).unwrap()]);
                if seed >> 60 == 0 {
                    break;
                }
            }
            check(&text);
        }
    }

    #[test]
    fn strings_stop_at_the_same_byte_at_every_offset() {
        for stop in [
            "\"", "\\n", "\x1f", "\0", "\x7f", "\u{a0}", "ÿ", "!", "[", "]", " ",
        ] {
            for before in 0..20 {
                for after in 0..10 {
                    let (before, after) = ("a".repeat(before), "é\"".repeat(after));
                    check(&format!("\"{before}{stop}{after}\""));
                    check(&format!("\"{before}{stop}{after}"));
                }
            }
        }
    }

    #[test]
    fn nesting_limit_is_the_one_serde_json_has() {
        for depth in [126, 127, 128, 129, 200] {
            check(&format!("{}{}", "[".repeat(depth), "]".repeat(depth)));
            check(&format!(
                "{}1{}",
                "{\"a\":".repeat(depth),
                "}".repeat(depth)
            ));
        }
    }

    #[test]
    fn many_keys_keep_first_place_and_last_value() {
        use std::fmt::Write as _;
        let mut text = "{".to_owned();
        for i in 0..500 {
            let _ = write!(text, "\"k{}\": {i},", i * 7 % 40);
        }
        text.push_str("\"end\": 0}");
        check(&text);
    }

    #[test]
    fn a_number_no_value_holds_counts_unless_its_key_repeats() {
        let err = |text: &str| parse_json(text).unwrap_err();
        assert_eq!(err("1e400"), "number out of range at line 1 column 5");
        assert_eq!(
            err("{\"é\":\n [1, -2e999, 3e999]}"),
            "number out of range at line 2 column 11"
        );
        // Syntax errors come first.
        assert!(err("[1e400, x]").starts_with("expected value"));
        let node = parse_json(r#"{"x":1e400,"y":1,"x":0}"#).unwrap();
        let entries = node.as_object().unwrap();
        assert!(matches!(&entries[0], (k, JsonNode::Int(0)) if k == "x"));
        let digits = "9".repeat(baml_type::MAX_BIGINT_DECIMAL_DIGITS + 1);
        assert_eq!(
            err(&digits),
            format!("JSON integer `{digits}` exceeds bigint limit")
        );
    }

    #[test]
    fn decimal_limbs_are_canonical() {
        for power in 0..200 {
            let two: BigInt = BigInt::from(1) << power;
            for near in -2_i32..=2 {
                let near = BigInt::from(near);
                for n in [&near + &two, &near - &two] {
                    let limbs = decimal_limbs(&n.to_string()).unwrap();
                    assert_eq!(big(&limbs), n);
                    assert_eq!(limbs.len(), n.to_signed_bytes_le().len().div_ceil(8), "{n}");
                }
            }
        }
        assert_eq!(decimal_limbs("-0"), Some(vec![0]));
        assert_eq!(decimal_limbs("+007"), Some(vec![7]));
        for bad in ["", "-", "+", "--1", "1.0", " 1", "0x1", "１"] {
            assert_eq!(decimal_limbs(bad), None, "{bad:?}");
        }
    }
}
