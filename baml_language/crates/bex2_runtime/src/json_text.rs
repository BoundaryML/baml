//! Reading JSON text into a [`Tape`]: one pass over the text, no allocation
//! per value, strings copied once into one buffer.
//!
//! The scanner accepts exactly what `serde_json::from_str` accepts (RFC 8259,
//! with `serde_json`'s nesting limit). Text it does not take is left to the
//! `serde_json` path, which has always produced the errors (and their line and
//! column): a syntax error, an integral number past the bigint limit, a number
//! with a fraction or exponent past `f64` (`1e400`), and an object that repeats
//! a key (`serde_json` keeps the first position and the last value).

use num_bigint::BigInt;

use crate::json::{parse_decimal_bigint, word_needs_escape};

/// How deep arrays and objects may nest: an array or object 128 levels deep is
/// a syntax error. `serde_json`'s limit, which `parse` has always had.
const MAX_DEPTH: u32 = 128;

/// A decimal integer with at most this many digits always fits the bigint
/// limit (a decimal digit needs fewer than 4 bits), so only longer ones are
/// checked by parsing.
#[cfg(test)]
const BIGINT_SAFE_DIGITS: usize = (baml_type::MAX_BIGINT_BITS / 4) as usize;

/// The text is not valid JSON, or does not fit what the reader was asked for.
#[derive(Debug)]
pub(crate) struct Stop;

/// A cursor over JSON text.
pub(crate) struct Reader<'a> {
    src: &'a str,
    pos: usize,
    depth: u32,
    /// The decoded text of the last string that held an escape.
    scratch: String,
}

/// A number token, as written.
#[derive(Clone, Copy)]
pub(crate) struct Number<'a> {
    pub(crate) text: &'a str,
    /// No fraction and no exponent.
    pub(crate) integral: bool,
}

impl Number<'_> {
    /// The integer the token writes, when it is integral and fits `i64`.
    pub(crate) fn as_i64(self) -> Option<i64> {
        if !self.integral {
            return None;
        }
        let digits = self.text.strip_prefix('-').unwrap_or(self.text);
        // Up to 18 digits always fit, so they skip the checked parse.
        if digits.len() <= 18 {
            let magnitude = digits
                .bytes()
                .fold(0i64, |acc, digit| acc * 10 + i64::from(digit - b'0'));
            return Some(if digits.len() == self.text.len() {
                magnitude
            } else {
                -magnitude
            });
        }
        self.text.parse().ok()
    }

    /// The number as a finite `f64`, or `None` when it overflows.
    pub(crate) fn as_f64(self) -> Option<f64> {
        self.text
            .parse::<f64>()
            .ok()
            .filter(|float| float.is_finite())
    }

    /// Whether `parse` accepts the token: an integral one must fit the bigint
    /// limit, and any other must be a finite `f64`.
    #[cfg(test)]
    fn within_limits(self) -> bool {
        if !self.integral {
            return self.as_f64().is_some();
        }
        self.text.len() <= BIGINT_SAFE_DIGITS || parse_decimal_bigint(self.text).is_some()
    }
}

impl<'a> Reader<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
            scratch: String::new(),
        }
    }

    fn bytes(&self) -> &'a [u8] {
        self.src.as_bytes()
    }

    fn skip_ws(&mut self) {
        let bytes = self.bytes();
        while let Some(b' ' | b'\n' | b'\t' | b'\r') = bytes.get(self.pos) {
            self.pos += 1;
        }
    }

    /// The next byte after whitespace, not consumed.
    pub(crate) fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes().get(self.pos).copied()
    }

    /// The end of the document: only whitespace may follow.
    pub(crate) fn finish(&mut self) -> Result<(), Stop> {
        self.skip_ws();
        if self.pos == self.src.len() {
            Ok(())
        } else {
            Err(Stop)
        }
    }

    /// Consume `word` (`true`, `false`, or `null`) at the cursor.
    fn literal(&mut self, word: &str) -> Result<(), Stop> {
        if self.src[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(())
        } else {
            Err(Stop)
        }
    }

    pub(crate) fn null(&mut self) -> Result<(), Stop> {
        match self.peek() {
            Some(b'n') => self.literal("null"),
            _ => Err(Stop),
        }
    }

    pub(crate) fn bool(&mut self) -> Result<bool, Stop> {
        match self.peek() {
            Some(b't') => self.literal("true").map(|()| true),
            Some(b'f') => self.literal("false").map(|()| false),
            _ => Err(Stop),
        }
    }

    /// Consume the `[` or `{` at the cursor.
    fn open(&mut self) -> Result<(), Stop> {
        self.depth += 1;
        if self.depth >= MAX_DEPTH {
            return Err(Stop);
        }
        self.pos += 1;
        Ok(())
    }

    /// Consume the `[` that opens an array.
    pub(crate) fn open_array(&mut self) -> Result<(), Stop> {
        match self.peek() {
            Some(b'[') => self.open(),
            _ => Err(Stop),
        }
    }

    /// Whether another element follows, consuming the `,` before it or the
    /// closing `]`. `first` is whether no element has been read yet.
    pub(crate) fn next_element(&mut self, first: bool) -> Result<bool, Stop> {
        match self.peek() {
            Some(b']') => {
                self.pos += 1;
                self.depth -= 1;
                Ok(false)
            }
            Some(b',') if !first => {
                self.pos += 1;
                Ok(true)
            }
            Some(_) if first => Ok(true),
            _ => Err(Stop),
        }
    }

    /// Consume the `{` that opens an object.
    pub(crate) fn open_object(&mut self) -> Result<(), Stop> {
        match self.peek() {
            Some(b'{') => self.open(),
            _ => Err(Stop),
        }
    }

    /// The next key and its `:`, or `None` at the closing `}`. `first` is
    /// whether no entry has been read yet.
    pub(crate) fn next_key(&mut self, first: bool) -> Result<Option<&str>, Stop> {
        match self.peek() {
            Some(b'}') => {
                self.pos += 1;
                self.depth -= 1;
                return Ok(None);
            }
            Some(b',') if !first => self.pos += 1,
            Some(b'"') if first => {}
            _ => return Err(Stop),
        }
        if self.peek() != Some(b'"') {
            return Err(Stop);
        }
        let start = self.string_span()?;
        if self.peek() != Some(b':') {
            return Err(Stop);
        }
        self.pos += 1;
        Ok(Some(self.span_str(start)))
    }

    /// The string at the cursor, decoded.
    pub(crate) fn string(&mut self) -> Result<&str, Stop> {
        if self.peek() != Some(b'"') {
            return Err(Stop);
        }
        let start = self.string_span()?;
        Ok(self.span_str(start))
    }

    /// Consume the string at the cursor (its opening quote is at the cursor).
    /// Returns where its text began, or `None` when it held an escape and its
    /// decoded text is in `scratch`.
    fn string_span(&mut self) -> Result<Option<(usize, usize)>, Stop> {
        let bytes = self.bytes();
        self.pos += 1;
        let start = self.pos;
        while let Some(chunk) = bytes.get(self.pos..self.pos + 8)
            && let Ok(chunk) = <[u8; 8]>::try_from(chunk)
            && !word_needs_escape(u64::from_le_bytes(chunk))
        {
            self.pos += 8;
        }
        loop {
            match bytes.get(self.pos) {
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(Some((start, self.pos - 1)));
                }
                Some(b'\\') => break,
                Some(0..=0x1f) | None => return Err(Stop),
                Some(_) => self.pos += 1,
            }
        }
        self.scratch.clear();
        self.scratch.push_str(&self.src[start..self.pos]);
        loop {
            match bytes.get(self.pos) {
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(None);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    self.escape()?;
                }
                Some(0..=0x1f) | None => return Err(Stop),
                Some(_) => {
                    let run = self.pos;
                    while let Some(byte) = bytes.get(self.pos)
                        && !matches!(byte, b'"' | b'\\' | 0..=0x1f)
                    {
                        self.pos += 1;
                    }
                    self.scratch.push_str(&self.src[run..self.pos]);
                }
            }
        }
    }

    fn span_str(&self, span: Option<(usize, usize)>) -> &str {
        match span {
            Some((start, end)) => &self.src[start..end],
            None => &self.scratch,
        }
    }

    /// Decode the escape after a `\`.
    fn escape(&mut self) -> Result<(), Stop> {
        let byte = *self.bytes().get(self.pos).ok_or(Stop)?;
        self.pos += 1;
        let decoded = match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => match self.hex4()? {
                0xDC00..=0xDFFF => return Err(Stop),
                lead @ 0xD800..=0xDBFF => {
                    if !self.src[self.pos..].starts_with("\\u") {
                        return Err(Stop);
                    }
                    self.pos += 2;
                    let trail = self.hex4()?;
                    if !(0xDC00..=0xDFFF).contains(&trail) {
                        return Err(Stop);
                    }
                    char::from_u32(0x1_0000 + ((lead - 0xD800) << 10 | (trail - 0xDC00)))
                        .ok_or(Stop)?
                }
                code => char::from_u32(code).ok_or(Stop)?,
            },
            _ => return Err(Stop),
        };
        self.scratch.push(decoded);
        Ok(())
    }

    fn hex4(&mut self) -> Result<u32, Stop> {
        let digits = self.bytes().get(self.pos..self.pos + 4).ok_or(Stop)?;
        let mut code = 0;
        for &digit in digits {
            code = code * 16 + char::from(digit).to_digit(16).ok_or(Stop)?;
        }
        self.pos += 4;
        Ok(code)
    }

    /// The number at the cursor.
    pub(crate) fn number(&mut self) -> Result<Number<'a>, Stop> {
        self.skip_ws();
        let bytes = self.bytes();
        let start = self.pos;
        let digits = |reader: &mut Self| {
            let from = reader.pos;
            while let Some(b'0'..=b'9') = bytes.get(reader.pos) {
                reader.pos += 1;
            }
            reader.pos > from
        };
        if bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match bytes.get(self.pos) {
            Some(b'0') => {
                self.pos += 1;
                // One leading zero, and only alone.
                if let Some(b'0'..=b'9') = bytes.get(self.pos) {
                    return Err(Stop);
                }
            }
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return Err(Stop),
        }
        let mut integral = true;
        if bytes.get(self.pos) == Some(&b'.') {
            integral = false;
            self.pos += 1;
            if !digits(self) {
                return Err(Stop);
            }
        }
        if let Some(b'e' | b'E') = bytes.get(self.pos) {
            integral = false;
            self.pos += 1;
            if let Some(b'+' | b'-') = bytes.get(self.pos) {
                self.pos += 1;
            }
            if !digits(self) {
                return Err(Stop);
            }
        }
        Ok(Number {
            text: &self.src[start..self.pos],
            integral,
        })
    }

    /// Consume one value without building it, checking it as `parse` would.
    #[cfg(test)]
    fn skip_value(&mut self) -> Result<(), Stop> {
        match self.peek().ok_or(Stop)? {
            b'"' => {
                self.string_span()?;
            }
            b'[' => {
                self.open()?;
                let mut first = true;
                while self.next_element(first)? {
                    first = false;
                    self.skip_value()?;
                }
            }
            b'{' => {
                self.open()?;
                let mut first = true;
                while self.next_key(first)?.is_some() {
                    first = false;
                    self.skip_value()?;
                }
            }
            b't' => self.literal("true")?,
            b'f' => self.literal("false")?,
            b'n' => self.literal("null")?,
            _ => {
                if !self.number()?.within_limits() {
                    return Err(Stop);
                }
            }
        }
        Ok(())
    }
}

// ─── Tape ────────────────────────────────────────────────────────────────────

/// One value of a [`Tape`]. A container is followed by its subtree (an
/// object's as key, value, key, value, ...) and records where it ends.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TapeNode {
    Null,
    Bool(bool),
    Int(i64),
    /// An integral number past `i64`, by index into [`Tape::bigints`].
    BigInt(u32),
    Float(f64),
    /// A string or object key, by byte range in [`Tape::text`].
    Str {
        start: u32,
        len: u32,
    },
    /// `len` elements, then the next value at index `end`.
    Array {
        len: u32,
        end: u32,
    },
    /// `len` key/value pairs, then the next value at index `end`.
    Object {
        len: u32,
        end: u32,
    },
}

/// A parsed JSON document: nodes in document order, root at index 0. Objects
/// never repeat a key.
#[derive(Default)]
pub(crate) struct Tape {
    pub(crate) nodes: Vec<TapeNode>,
    /// Every string and key, decoded, back to back.
    pub(crate) text: String,
    pub(crate) bigints: Vec<BigInt>,
    /// Key ranges of the objects being read, innermost last.
    keys: Vec<(u32, u32)>,
    /// The text outgrew `u32` offsets; the tape is not usable.
    overflowed: bool,
}

impl Tape {
    pub(crate) const fn new() -> Self {
        Self {
            nodes: Vec::new(),
            text: String::new(),
            bigints: Vec::new(),
            keys: Vec::new(),
            overflowed: false,
        }
    }
}

/// Keys an object holds before a repeat is looked for by sorting.
const KEYS_SCANNED: usize = 16;

impl Tape {
    /// Reads `src` as one JSON document, replacing what the tape held. `false`
    /// when the `serde_json` path must read it (see the module docs).
    pub(crate) fn parse(&mut self, src: &str) -> bool {
        self.clear();
        if u32::try_from(src.len()).is_err() {
            return false;
        }
        let mut reader = Reader::new(src);
        self.value(&mut reader).is_ok() && reader.finish().is_ok() && !self.overflowed()
    }

    pub(crate) fn clear(&mut self) {
        self.nodes.clear();
        self.text.clear();
        self.bigints.clear();
        self.keys.clear();
        self.overflowed = false;
    }

    /// Whether a string pushed did not fit `u32` offsets, so the tape must not
    /// be read. Never for parsed text, which fits by the length check.
    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed || u32::try_from(self.nodes.len()).is_err()
    }

    /// Appends `s` to [`Tape::text`] and returns its range, or marks the tape
    /// [`Tape::overflowed`] when the range does not fit `u32`.
    pub(crate) fn push_text(&mut self, s: &str) -> (u32, u32) {
        let start = self.text.len();
        match (u32::try_from(start), u32::try_from(start + s.len())) {
            (Ok(start32), Ok(_)) => {
                self.text.push_str(s);
                (start32, u32::try_from(s.len()).unwrap_or(0))
            }
            _ => {
                self.overflowed = true;
                (0, 0)
            }
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn next_index(&self) -> u32 {
        self.nodes.len() as u32
    }

    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn push_bigint(&mut self, bigint: BigInt) -> TapeNode {
        self.bigints.push(bigint);
        TapeNode::BigInt((self.bigints.len() - 1) as u32)
    }

    pub(crate) fn str_at(&self, start: u32, len: u32) -> &str {
        &self.text[start as usize..(start + len) as usize]
    }

    fn value(&mut self, reader: &mut Reader<'_>) -> Result<(), Stop> {
        match reader.peek().ok_or(Stop)? {
            b'"' => {
                let (start, len) = self.push_text(reader.string()?);
                self.nodes.push(TapeNode::Str { start, len });
            }
            b'[' => {
                reader.open_array()?;
                let at = self.nodes.len();
                self.nodes.push(TapeNode::Null);
                let mut len = 0u32;
                while reader.next_element(len == 0)? {
                    self.value(reader)?;
                    len += 1;
                }
                let end = self.next_index();
                self.nodes[at] = TapeNode::Array { len, end };
            }
            b'{' => {
                reader.open_object()?;
                let at = self.nodes.len();
                self.nodes.push(TapeNode::Null);
                let first_key = self.keys.len();
                let mut len = 0u32;
                while let Some(key) = reader.next_key(len == 0)? {
                    let (start, key_len) = self.push_text(key);
                    self.nodes.push(TapeNode::Str {
                        start,
                        len: key_len,
                    });
                    self.keys.push((start, key_len));
                    self.value(reader)?;
                    len += 1;
                }
                if self.repeats_a_key(first_key) {
                    return Err(Stop);
                }
                self.keys.truncate(first_key);
                let end = self.next_index();
                self.nodes[at] = TapeNode::Object { len, end };
            }
            b't' | b'f' => {
                let b = reader.bool()?;
                self.nodes.push(TapeNode::Bool(b));
            }
            b'n' => {
                reader.null()?;
                self.nodes.push(TapeNode::Null);
            }
            _ => {
                let number = reader.number()?;
                let node = if !number.integral {
                    TapeNode::Float(number.as_f64().ok_or(Stop)?)
                } else if let Some(int) = number.as_i64() {
                    TapeNode::Int(int)
                } else {
                    let bigint = parse_decimal_bigint(number.text).ok_or(Stop)?;
                    self.push_bigint(bigint)
                };
                self.nodes.push(node);
            }
        }
        Ok(())
    }

    /// Whether the keys from `first_key` on (one object's) hold a repeat.
    fn repeats_a_key(&self, first_key: usize) -> bool {
        let keys = &self.keys[first_key..];
        if keys.len() <= KEYS_SCANNED {
            return keys.iter().enumerate().any(|(i, &(start, len))| {
                let key = self.str_at(start, len);
                keys[..i]
                    .iter()
                    .any(|&(s, l)| l == len && self.str_at(s, l) == key)
            });
        }
        let mut sorted: Vec<&str> = keys.iter().map(|&(s, l)| self.str_at(s, l)).collect();
        sorted.sort_unstable();
        sorted.windows(2).any(|pair| pair[0] == pair[1])
    }
}

#[cfg(test)]
mod tests {
    use super::{Number, Reader, Tape};
    use crate::json::JsonNode;

    /// Whether the scanner accepts `text` as one JSON document.
    fn scans(text: &str) -> bool {
        let mut reader = Reader::new(text);
        reader.skip_value().is_ok() && reader.finish().is_ok()
    }

    /// Whether every number in `value` with a fraction or exponent is a
    /// finite `f64`: what the scanner asks on top of `serde_json`.
    fn finite(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Number(number) => {
                let text = number.to_string();
                !text.contains(['.', 'e', 'E']) || number.as_f64().is_some()
            }
            serde_json::Value::Array(items) => items.iter().all(finite),
            serde_json::Value::Object(entries) => entries.values().all(finite),
            _ => true,
        }
    }

    fn agrees(text: &str) {
        let serde = serde_json::from_str::<serde_json::Value>(text);
        assert_eq!(
            scans(text),
            serde.as_ref().is_ok_and(finite),
            "scanner and serde_json disagree on {text:?}"
        );
        tape_agrees(text, serde.ok());
    }

    /// The tape holds exactly the tree the `serde_json` path builds, or is
    /// refused where that path must decide (an error or a repeated key).
    fn tape_agrees(text: &str, serde: Option<serde_json::Value>) {
        let mut tape = Tape::new();
        let read = tape.parse(text);
        let old = serde.and_then(|value| JsonNode::from_serde(value).ok());
        match (read, old) {
            (true, Some(old)) => assert_eq!(
                format!("{:?}", crate::json::TapeRef::root(&tape).to_node()),
                format!("{old:?}"),
                "tape and serde_json trees differ on {text:?}"
            ),
            (true, None) => panic!("tape read {text:?}, which serde_json refuses"),
            (false, _) => assert!(
                !scans(text) || repeats_a_key(text),
                "tape refused {text:?}, which the scanner takes and has no repeated key"
            ),
        }
    }

    /// Whether some object in `text` (valid JSON) repeats a key.
    fn repeats_a_key(text: &str) -> bool {
        fn walk(reader: &mut Reader<'_>) -> bool {
            match reader.peek() {
                Some(b'[') => {
                    reader.open_array().ok();
                    let mut first = true;
                    let mut repeat = false;
                    while reader.next_element(first).unwrap_or(false) {
                        first = false;
                        repeat |= walk(reader);
                    }
                    repeat
                }
                Some(b'{') => {
                    reader.open_object().ok();
                    let mut keys = Vec::new();
                    let mut repeat = false;
                    while let Ok(Some(key)) = reader.next_key(keys.is_empty()) {
                        let key = key.to_owned();
                        repeat |= keys.contains(&key);
                        keys.push(key);
                        repeat |= walk(reader);
                    }
                    repeat
                }
                _ => {
                    reader.skip_value().ok();
                    false
                }
            }
        }
        walk(&mut Reader::new(text))
    }

    #[test]
    fn tape_refuses_repeated_keys_at_any_size() {
        let mut tape = Tape::new();
        assert!(!tape.parse(r#"{"a":1,"b":2,"a":3}"#));
        assert!(!tape.parse(r#"[{"x":{"k":1,"k":1}}]"#));
        let many: Vec<String> = (0..40).map(|i| format!("\"k{i}\":{i}")).collect();
        assert!(tape.parse(&format!("{{{}}}", many.join(","))));
        assert!(!tape.parse(&format!("{{{},\"k7\":0}}", many.join(","))));
    }

    #[test]
    fn accepts_what_serde_json_accepts() {
        let cases = [
            "null",
            "true",
            "false",
            "0",
            "-0",
            "1",
            "-1",
            "1.5",
            "1e5",
            "1E+5",
            "1e-5",
            "-0.0e0",
            "1.0e+100",
            "123456789012345678901234567890",
            "\"\"",
            "\"a\"",
            "\"\\u00e9\"",
            "\"\\ud83d\\ude00\"",
            "\"\\\"\\\\\\/\\b\\f\\n\\r\\t\"",
            "\"é\"",
            "[]",
            "[1,2]",
            "{}",
            "{\"a\":1}",
            " [ 1 , { \"a\" : [ ] } ] ",
            "{\"a\":1,\"a\":2}",
            "\u{7f}",
            "\"\u{7f}\"",
            "",
            " ",
            "01",
            "-",
            "+1",
            "1.",
            ".5",
            "1e",
            "1e+",
            "--1",
            "[1,]",
            "[,1]",
            "{,}",
            "{\"a\":1,}",
            "{\"a\"}",
            "{\"a\":}",
            "{a:1}",
            "[1 2]",
            "\"\\x\"",
            "\"\\u12\"",
            "\"\\ud800\"",
            "\"\\udc00\"",
            "\"\\ud800\\u0041\"",
            "\"\\ud800x\"",
            "\"\u{1}\"",
            "\"\t\"",
            "tru",
            "nul",
            "true false",
            "[1]]",
            "{\"a\":1}}",
            "NaN",
            "Infinity",
            "'a'",
            "\"abc",
            "[",
            "{",
            "{\"a\":1",
            "\"\\",
            "\u{feff}1",
            "1 ",
            "\n1\n",
            "[\"a\"\n,\n\"b\"]",
            "-01",
            "0.0",
            "00",
            "1e01",
            "[{\"a\":[{\"b\":null}]}]",
            "{\"\":\"\"}",
            "[true,false,null]",
            "[-]",
            "[1e]",
        ];
        for case in cases {
            agrees(case);
        }
    }

    #[test]
    fn nests_as_deep_as_serde_json() {
        for depth in [126, 127, 128, 129] {
            agrees(&format!("{}{}", "[".repeat(depth), "]".repeat(depth)));
            agrees(&format!(
                "{}1{}",
                "{\"a\":".repeat(depth),
                "}".repeat(depth)
            ));
        }
    }

    /// Random documents and their one-byte mutations, from a seeded LCG.
    #[test]
    fn agrees_on_generated_documents() {
        const PIECES: &[&str] = &[
            "[",
            "]",
            "{",
            "}",
            ",",
            ":",
            " ",
            "\n",
            "\"",
            "\"k\"",
            "\"v\"",
            "\\",
            "\\n",
            "\\u",
            "00e9",
            "d83d",
            "1",
            "0",
            "-",
            ".",
            "e",
            "E",
            "+",
            "true",
            "false",
            "null",
            "7",
            "\"a\\\"b\"",
            "12345678901234567890",
        ];
        let mut seed: u64 = 7;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            usize::try_from(seed >> 33).unwrap_or(0) % n
        };
        for _ in 0..20_000 {
            let length = 1 + next(12);
            let text: String = (0..length).map(|_| PIECES[next(PIECES.len())]).collect();
            agrees(&text);
        }
        let documents = [
            "{\"a\":[1,2.5,-3e2,{\"b\":\"c\\n\"}],\"d\":null,\"e\":true}",
            "[\"\\ud83d\\ude00\",0,-0.5,{\"\":[]}]",
        ];
        for document in documents {
            for i in 0..document.len() {
                if !document.is_char_boundary(i) {
                    continue;
                }
                let deleted = format!("{}{}", &document[..i], &document[i + 1..]);
                agrees(&deleted);
                for piece in ["\"", ",", "]", "}", "x", "0", "\\"] {
                    agrees(&format!("{}{piece}{}", &document[..i], &document[i..]));
                }
            }
        }
    }

    /// The scanner reads a number token as `serde_json`'s arbitrary-precision
    /// `Number` does.
    #[test]
    fn numbers_read_as_serde_json_reads_them() {
        let tokens = [
            "0",
            "-0",
            "1",
            "-1",
            "9223372036854775807",
            "-9223372036854775808",
            "9223372036854775808",
            "4611686018427387903",
            "4611686018427387904",
            "123456789012345678",
            "1234567890123456789",
            "1.5",
            "1e5",
            "-2.5E-3",
            "1e400",
            "-1e400",
            "0.1",
            "100000000000000000000000",
        ];
        for token in tokens {
            let mut reader = Reader::new(token);
            let number: Number<'_> = reader.number().expect("a number token");
            let serde: serde_json::Number = token.parse().expect("serde reads the token");
            assert_eq!(number.as_i64(), serde.as_i64(), "as_i64 of {token}");
            assert_eq!(number.as_f64(), serde.as_f64(), "as_f64 of {token}");
        }
    }
}
