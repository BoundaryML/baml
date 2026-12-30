use std::fmt::Write as _;

/// Appends `s` to `out` as a JSON string.
pub fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    let mut plain = 0;
    for (i, b) in s.bytes().enumerate() {
        if b >= 0x20 && b != b'"' && b != b'\\' {
            continue;
        }
        out.push_str(&s[plain..i]);
        plain = i + 1;
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ => {
                let _ = write!(out, "\\u{b:04x}");
            }
        }
    }
    out.push_str(&s[plain..]);
    out.push('"');
}

/// Reads JSON whose shape is known. `serde_json` would do, but links tables for
/// parsing floats that are larger than all of the HTTP client's policy.
pub struct JsonReader<'a> {
    rest: &'a str,
}

impl<'a> JsonReader<'a> {
    #[must_use]
    pub fn new(json: &'a str) -> Self {
        Self { rest: json }
    }

    /// The next character that is not white space.
    pub fn peek(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
        self.rest.chars().next()
    }

    /// Whether `punctuation` came next, which is then read.
    pub fn eat(&mut self, punctuation: char) -> bool {
        let found = self.peek() == Some(punctuation);
        if found {
            self.rest = &self.rest[punctuation.len_utf8()..];
        }
        found
    }

    /// Calls `item` at each item of a list or object that opens with `open`.
    pub fn each(
        &mut self,
        open: char,
        close: char,
        mut item: impl FnMut(&mut Self) -> Option<()>,
    ) -> Option<()> {
        if !self.eat(open) {
            return None;
        }
        if self.eat(close) {
            return Some(());
        }
        loop {
            item(self)?;
            if self.eat(close) {
                return Some(());
            }
            if !self.eat(',') {
                return None;
            }
        }
    }

    /// An object's key and the colon after it.
    pub fn key(&mut self) -> Option<String> {
        self.string().filter(|_| self.eat(':'))
    }

    pub fn string(&mut self) -> Option<String> {
        if !self.eat('"') {
            return None;
        }
        let mut out = String::new();
        loop {
            let at = self.rest.find(['"', '\\'])?;
            out.push_str(&self.rest[..at]);
            let quote = self.rest[at..].starts_with('"');
            self.rest = &self.rest[at + 1..];
            if quote {
                return Some(out);
            }
            let escape = self.rest.chars().next()?;
            self.rest = &self.rest[escape.len_utf8()..];
            out.push(match escape {
                '"' | '\\' | '/' => escape,
                'b' => '\u{8}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'u' => {
                    let mut units = vec![self.hex4()?];
                    if (0xd800..0xdc00).contains(&units[0]) {
                        self.rest = self.rest.strip_prefix("\\u")?;
                        units.push(self.hex4()?);
                    }
                    char::decode_utf16(units).next()?.ok()?
                }
                _ => return None,
            });
        }
    }

    fn hex4(&mut self) -> Option<u16> {
        let digits = self.rest.get(..4)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.rest = &self.rest[4..];
        u16::from_str_radix(digits, 16).ok()
    }

    /// A number, `true`, `false` or `null`, as it is spelled.
    pub fn word(&mut self) -> Option<&'a str> {
        self.peek()?;
        let end = self
            .rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.')))
            .unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        (!word.is_empty()).then_some(word)
    }

    /// Reads past any value, at most `depth` levels deep.
    pub fn skip(&mut self, depth: usize) -> Option<()> {
        let depth = depth.checked_sub(1)?;
        match self.peek()? {
            '"' => self.string().map(drop),
            '[' => self.each('[', ']', |json| json.skip(depth)),
            '{' => self.each('{', '}', |json| {
                json.key()?;
                json.skip(depth)
            }),
            _ => self.word().map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{JsonReader, write_json_str};

    #[test]
    fn reads_the_strings_it_writes_and_every_escape() {
        let read = |json: &str| JsonReader::new(json).string();
        let text = "a\"b\\c/\n\r\t\u{8}\u{c}\u{1}é✓😀";
        let mut json = String::new();
        write_json_str(&mut json, text);
        assert_eq!(read(&json).as_deref(), Some(text));
        assert_eq!(
            read(r#" "\/\b\f\u00E9\ud83d\ude00" "#).as_deref(),
            Some("/\u{8}\u{c}é😀")
        );
        for bad in [
            r#""a"#,
            r#""\x""#,
            r#""\u12"#,
            r#""\u+123""#,
            r#""\ud83d""#,
            r#""\ud83d\u0041""#,
            r#""\ude00""#,
            "a",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn skips_values_of_any_kind() {
        let rest = |json: &'static str, depth| {
            let mut reader = JsonReader::new(json);
            reader.skip(depth).map(|()| reader.rest)
        };
        assert_eq!(
            rest(r#"{"a": [1, -2.5e+3, {}], "b": [null, "]"]},"#, 3),
            Some(",")
        );
        assert_eq!(rest("[[[1]]]", 3), None);
        for bad in ["[1", "[1 2]", "{1:2}", r#"{"a" 1}"#, "[,]", ""] {
            assert_eq!(rest(bad, 9), None, "{bad}");
        }
    }

    #[test]
    fn escapes_what_json_requires_and_nothing_else() {
        let mut out = String::new();
        write_json_str(&mut out, "a\"b\\c\n\r\t\u{1}\u{7f}é✓");
        assert_eq!(out, "\"a\\\"b\\\\c\\n\\r\\t\\u0001\u{7f}é✓\"");
    }
}
