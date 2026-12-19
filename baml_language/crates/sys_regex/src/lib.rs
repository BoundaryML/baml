#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Syntax,
    Unsupported,
    TooLarge,
}

impl ErrorKind {
    #[must_use]
    pub const fn variant_name(self) -> &'static str {
        match self {
            ErrorKind::Syntax => "Syntax",
            ErrorKind::Unsupported => "Unsupported",
            ErrorKind::TooLarge => "TooLarge",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BuildError {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug)]
pub struct SearchAborted {
    pub reason: &'static str,
}

#[derive(Clone, Debug)]
pub struct RawMatch {
    pub groups: Vec<Option<(usize, usize)>>,
}

impl RawMatch {
    #[must_use]
    pub fn span(&self) -> (usize, usize) {
        self.groups.first().copied().flatten().unwrap_or((0, 0))
    }
}

enum Engine {
    Safe(Box<regex::Regex>),
    Backtracking(Box<fancy_regex::Regex>),
}

pub struct Program {
    engine: Engine,
    anchored: Engine,
    names: Vec<Option<String>>,
    pattern: String,
    backtracking: bool,
}

impl PartialEq for Program {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern && self.backtracking == other.backtracking
    }
}

impl Eq for Program {}

impl std::hash::Hash for Program {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.pattern.hash(state);
        self.backtracking.hash(state);
    }
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "neither engine's compiled program has a readable representation"
)]
impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program")
            .field("pattern", &self.pattern)
            .field("backtracking", &self.backtracking)
            .finish()
    }
}

impl Program {
    pub fn retained_bytes(&self) -> usize {
        self.pattern.capacity()
            + self.names.capacity() * size_of::<Option<String>>()
            + self
                .names
                .iter()
                .flatten()
                .map(String::capacity)
                .sum::<usize>()
    }

    pub fn compile(pattern: &str, backtracking: bool) -> Result<Self, BuildError> {
        let engine = build_engine(pattern, backtracking)?;
        if backtracking && let Some(start) = whole_pattern_recursion(pattern) {
            return Err(BuildError {
                kind: ErrorKind::Unsupported,
                message: "whole-pattern recursion (`\\g<0>`) is not supported".to_owned(),
                span: Some((start, start + r"\g<0>".len())),
            });
        }
        let wrapped = format!("\\A(?:{pattern}(?x)\n)\\z");
        let anchored = build_engine(&wrapped, backtracking).map_err(|mut err| {
            err.span = None;
            err
        })?;
        let names = capture_names(&engine);
        Ok(Program {
            engine,
            anchored,
            names,
            pattern: pattern.to_owned(),
            backtracking,
        })
    }

    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    #[must_use]
    pub fn names(&self) -> &[Option<String>] {
        &self.names
    }

    pub fn is_match(&self, subject: &str) -> Result<bool, SearchAborted> {
        match &self.engine {
            Engine::Safe(re) => Ok(re.is_match(subject)),
            Engine::Backtracking(re) => re.is_match(subject).map_err(|err| runtime_abort(&err)),
        }
    }

    pub fn find_first(&self, subject: &str) -> Result<Option<RawMatch>, SearchAborted> {
        find_first_with(&self.engine, subject)
    }

    pub fn find_exact(&self, subject: &str) -> Result<Option<RawMatch>, SearchAborted> {
        Ok(
            find_first_with(&self.anchored, subject)?
                .filter(|raw| raw.span() == (0, subject.len())),
        )
    }

    pub fn find_all(&self, subject: &str) -> Result<Vec<RawMatch>, SearchAborted> {
        match &self.engine {
            Engine::Safe(re) => Ok(re
                .captures_iter(subject)
                .map(|caps| raw_from_safe(&caps))
                .collect()),
            Engine::Backtracking(re) => re
                .captures_iter(subject)
                .map(|caps| {
                    caps.map(|caps| raw_from_fancy(&caps))
                        .map_err(|err| runtime_abort(&err))
                })
                .collect(),
        }
    }

    pub fn replacen<'t>(
        &self,
        subject: &'t str,
        limit: usize,
        template: &str,
    ) -> Result<std::borrow::Cow<'t, str>, SearchAborted> {
        match &self.engine {
            Engine::Safe(re) => Ok(re.replacen(subject, limit, template)),
            Engine::Backtracking(re) => re
                .try_replacen(subject, limit, template)
                .map_err(|err| runtime_abort(&err)),
        }
    }

    pub fn split(&self, subject: &str) -> Result<Vec<(usize, usize)>, SearchAborted> {
        let matches = self.find_all(subject)?;
        let mut pieces: Vec<(usize, usize)> = Vec::with_capacity(matches.len() * 2 + 1);
        let mut cut = 0usize;
        for raw in &matches {
            let Some((start, end)) = raw.groups.first().copied().flatten() else {
                continue;
            };
            pieces.push((cut, start));
            pieces.extend(raw.groups.iter().skip(1).flatten().copied());
            cut = end;
        }
        pieces.push((cut, subject.len()));
        Ok(pieces)
    }
}

#[must_use]
pub fn escape(literal: &str) -> String {
    regex::escape(literal)
}

fn whole_pattern_recursion(pattern: &str) -> Option<usize> {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            i += 1;
            continue;
        }
        if bytes.get(i + 1) == Some(&b'\\') {
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(br"\g<0>") {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[must_use]
pub fn char_offsets(s: &str, bytes: &[usize]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..bytes.len()).collect();
    order.sort_unstable_by_key(|&i| bytes[i]);

    let mut out = vec![0usize; bytes.len()];
    let mut chars = s.char_indices();
    let mut scanned_bytes = 0usize;
    let mut scanned_chars = 0usize;

    for i in order {
        let target = bytes[i];
        while scanned_bytes < target {
            match chars.next() {
                Some((offset, c)) => {
                    scanned_bytes = offset + c.len_utf8();
                    scanned_chars += 1;
                }
                None => {
                    scanned_bytes = s.len();
                    break;
                }
            }
        }
        out[i] = scanned_chars;
    }
    out
}

fn build_engine(pattern: &str, backtracking: bool) -> Result<Engine, BuildError> {
    if backtracking {
        fancy_regex::Regex::new(pattern)
            .map(|re| Engine::Backtracking(Box::new(re)))
            .map_err(fancy_build_error)
    } else {
        match regex::Regex::new(pattern) {
            Ok(re) => Ok(Engine::Safe(Box::new(re))),
            Err(err) => Err(safe_build_error(pattern, &err)),
        }
    }
}

fn safe_build_error(pattern: &str, err: &regex::Error) -> BuildError {
    if let regex::Error::CompiledTooBig(limit) = err {
        return BuildError {
            kind: ErrorKind::TooLarge,
            message: format!("compiled pattern exceeds the {limit}-byte size limit"),
            span: None,
        };
    }
    let reason = condense(&err.to_string());
    let (kind, message) = if fancy_regex::Regex::new(pattern).is_ok() {
        (
            ErrorKind::Unsupported,
            format!(
                "{reason}; `backtracking = true` enables lookahead, lookbehind, \
                 backreferences, and subroutine calls, at the cost of the default \
                 dialect's matching-time bound"
            ),
        )
    } else {
        (ErrorKind::Syntax, reason)
    };
    BuildError {
        kind,
        message,
        span: syntax_span(pattern),
    }
}

fn condense(message: &str) -> String {
    message
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("error: "))
        .unwrap_or_else(|| message.trim())
        .to_owned()
}

fn syntax_span(pattern: &str) -> Option<(usize, usize)> {
    let err = regex_syntax::parse(pattern).err()?;
    let span = match err {
        regex_syntax::Error::Parse(e) => *e.span(),
        regex_syntax::Error::Translate(e) => *e.span(),
        _ => return None,
    };
    Some((span.start.offset, span.end.offset))
}

fn fancy_build_error(err: fancy_regex::Error) -> BuildError {
    match err {
        fancy_regex::Error::ParseError(pos, inner) => BuildError {
            kind: ErrorKind::Syntax,
            message: condense(&inner.to_string()),
            span: Some((pos, pos.saturating_add(1))),
        },
        fancy_regex::Error::CompileError(inner) => {
            let kind = match inner.as_ref() {
                fancy_regex::CompileError::InnerError(err) if err.size_limit().is_some() => {
                    ErrorKind::TooLarge
                }
                fancy_regex::CompileError::FeatureNotYetSupported(_)
                | fancy_regex::CompileError::VariableLookBehindRequiresFeature => {
                    ErrorKind::Unsupported
                }
                _ => ErrorKind::Syntax,
            };
            BuildError {
                kind,
                message: condense(&inner.to_string()),
                span: None,
            }
        }
        other => BuildError {
            kind: ErrorKind::Syntax,
            message: condense(&other.to_string()),
            span: None,
        },
    }
}

fn capture_names(engine: &Engine) -> Vec<Option<String>> {
    match engine {
        Engine::Safe(re) => re.capture_names().map(|n| n.map(str::to_owned)).collect(),
        Engine::Backtracking(re) => re.capture_names().map(|n| n.map(str::to_owned)).collect(),
    }
}

fn find_first_with(engine: &Engine, subject: &str) -> Result<Option<RawMatch>, SearchAborted> {
    match engine {
        Engine::Safe(re) => Ok(re.captures(subject).map(|caps| raw_from_safe(&caps))),
        Engine::Backtracking(re) => re
            .captures(subject)
            .map(|caps| caps.map(|caps| raw_from_fancy(&caps)))
            .map_err(|err| runtime_abort(&err)),
    }
}

fn raw_from_safe(caps: &regex::Captures<'_>) -> RawMatch {
    RawMatch {
        groups: caps
            .iter()
            .map(|g| g.map(|m| (m.start(), m.end())))
            .collect(),
    }
}

fn raw_from_fancy(caps: &fancy_regex::Captures<'_, str>) -> RawMatch {
    RawMatch {
        groups: caps
            .iter()
            .map(|g| g.map(|m| (m.start(), m.end())))
            .collect(),
    }
}

fn runtime_abort(err: &fancy_regex::Error) -> SearchAborted {
    let reason = match err {
        fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::BacktrackLimitExceeded) => {
            "backtracking limit exceeded"
        }
        fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::StackOverflow) => {
            "backtracking stack exhausted"
        }
        _ => "regex engine failure",
    };
    SearchAborted { reason }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_dialect_rejects_lookaround_as_unsupported() {
        let err = Program::compile("\\d+(?= USD)", false).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert!(Program::compile("\\d+(?= USD)", true).is_ok());
    }

    #[test]
    fn engine_message_is_reduced_to_one_line() {
        let err = Program::compile("(", false).unwrap_err();
        assert_eq!(err.message, "unclosed group");
        assert!(!err.message.contains('\n'));
    }

    #[test]
    fn malformed_pattern_is_syntax_in_both_dialects() {
        assert_eq!(
            Program::compile("(", false).unwrap_err().kind,
            ErrorKind::Syntax
        );
        assert_eq!(
            Program::compile("(", true).unwrap_err().kind,
            ErrorKind::Syntax
        );
    }

    #[test]
    fn unbounded_recursion_is_rejected_at_compile_time() {
        let err = Program::compile("(?<expr>\\g<expr>a|a)", true).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Syntax);
        assert!(
            !err.message.starts_with("Error compiling regex"),
            "{}",
            err.message
        );
    }

    #[test]
    fn whole_pattern_recursion_is_rejected_before_anchoring() {
        let err = Program::compile(r"a\g<0>?", true).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert_eq!(err.span, Some((1, 6)));

        let escaped = Program::compile(r"\\g<0>", true).unwrap();
        assert!(escaped.find_exact(r"\g<0>").unwrap().is_some());

        let malformed = Program::compile(r"(a\g<0>?", true).unwrap_err();
        assert_eq!(malformed.kind, ErrorKind::Syntax);
    }

    #[test]
    fn exact_match_preserves_comments_flags_and_captures() {
        for backtracking in [false, true] {
            for pattern in ["(?x)(?<letter>a) # trailing comment", "(?<letter>a)"] {
                let re = Program::compile(pattern, backtracking).unwrap();
                let found = re.find_exact("a").unwrap().unwrap();
                assert_eq!(found.groups, vec![Some((0, 1)), Some((0, 1))]);
                assert_eq!(re.names()[1].as_deref(), Some("letter"));
                assert!(re.find_exact("a\n").unwrap().is_none());
            }
            let re = Program::compile("(?x)a(?-x) ", backtracking).unwrap();
            assert!(re.find_exact("a ").unwrap().is_some());
            assert!(re.find_exact("a").unwrap().is_none());
            let re = Program::compile("a|ab", backtracking).unwrap();
            assert_eq!(re.find_exact("ab").unwrap().unwrap().span(), (0, 2));
        }
    }

    #[test]
    fn oversized_pattern_has_the_same_error_kind_in_both_dialects() {
        for backtracking in [false, true] {
            let err = Program::compile(r"\w{10000}", backtracking).unwrap_err();
            assert_eq!(err.kind, ErrorKind::TooLarge, "{err:?}");
        }
    }

    #[test]
    fn exact_match_requires_the_reported_span_to_cover_the_subject() {
        let re = Program::compile(r"a\Kb", true).unwrap();
        assert_eq!(re.find_first("ab").unwrap().unwrap().span(), (1, 2));
        assert!(re.find_exact("ab").unwrap().is_none());
    }

    #[test]
    fn char_offsets_handles_unsorted_multibyte_input() {
        let s = "😀hé";
        assert_eq!(char_offsets(s, &[7, 0, 5, 4]), vec![3, 0, 2, 1]);
    }
}
