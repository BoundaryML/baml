#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::regex::Regex {
        type Marker = crate::bindings::regex::Regex::Instance;
    }
}

use std::borrow::Cow;

use baml_native_rt::Array;
use indexmap::IndexMap;

use crate::bindings::{
    Gc, GcThrow, Panic, Root, Str,
    panics::UserPanic,
    regex::{Error, ErrorKind, Group, Match},
};

pub struct Natives;

pub mod regex {
    use super::Program;

    pub struct Regex(pub(crate) Program);
    impl PartialEq for Regex {
        fn eq(&self, other: &Self) -> bool {
            self.0.pattern == other.0.pattern
                && matches!(
                    (&self.0.engine, &other.0.engine),
                    (super::Engine::Safe(_), super::Engine::Safe(_))
                        | (
                            super::Engine::Backtracking(_),
                            super::Engine::Backtracking(_)
                        )
                )
        }
    }

    impl Eq for Regex {}

    impl std::hash::Hash for Regex {
        fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
            self.0.pattern.hash(state);
            matches!(self.0.engine, super::Engine::Backtracking(_)).hash(state);
        }
    }
}

#[derive(Clone, Debug)]
struct BuildError {
    kind: ErrorKind,
    message: String,
    span: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug)]
struct SearchAborted {
    reason: &'static str,
}

#[derive(Clone, Debug)]
struct RawMatch {
    groups: Vec<Option<(usize, usize)>>,
}

impl RawMatch {
    fn span(&self) -> (usize, usize) {
        self.groups.first().copied().flatten().unwrap_or((0, 0))
    }
}

enum Engine {
    Safe(Box<::regex::Regex>),
    Backtracking(Box<fancy_regex::Regex>),
}

pub(crate) struct Program {
    engine: Engine,
    anchored: Engine,
    names: Vec<Option<String>>,
    pattern: String,
}

impl Program {
    fn compile(pattern: &str, backtracking: bool) -> Result<Self, BuildError> {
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
        Ok(Self {
            engine,
            anchored,
            names,
            pattern: pattern.to_owned(),
        })
    }

    fn pattern(&self) -> &str {
        &self.pattern
    }

    fn names(&self) -> &[Option<String>] {
        &self.names
    }

    fn is_match(&self, subject: &str) -> Result<bool, SearchAborted> {
        match &self.engine {
            Engine::Safe(re) => Ok(re.is_match(subject)),
            Engine::Backtracking(re) => re.is_match(subject).map_err(|err| runtime_abort(&err)),
        }
    }

    fn find_first(&self, subject: &str) -> Result<Option<RawMatch>, SearchAborted> {
        find_first_with(&self.engine, subject)
    }

    fn find_exact(&self, subject: &str) -> Result<Option<RawMatch>, SearchAborted> {
        Ok(
            find_first_with(&self.anchored, subject)?
                .filter(|raw| raw.span() == (0, subject.len())),
        )
    }

    fn find_all(&self, subject: &str) -> Result<Vec<RawMatch>, SearchAborted> {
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

    fn replacen<'t>(
        &self,
        subject: &'t str,
        limit: usize,
        template: &str,
    ) -> Result<Cow<'t, str>, SearchAborted> {
        match &self.engine {
            Engine::Safe(re) => Ok(re.replacen(subject, limit, template)),
            Engine::Backtracking(re) => re
                .try_replacen(subject, limit, template)
                .map_err(|err| runtime_abort(&err)),
        }
    }

    fn split(&self, subject: &str) -> Result<Vec<(usize, usize)>, SearchAborted> {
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

/// Converts a batch of byte offsets into `s` to codepoint offsets in one pass.
fn char_offsets(s: &str, bytes: &[usize]) -> Vec<usize> {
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
        match ::regex::Regex::new(pattern) {
            Ok(re) => Ok(Engine::Safe(Box::new(re))),
            Err(err) => Err(safe_build_error(pattern, &err)),
        }
    }
}

fn safe_build_error(pattern: &str, err: &::regex::Error) -> BuildError {
    if let ::regex::Error::CompiledTooBig(limit) = err {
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

fn raw_from_safe(caps: &::regex::Captures<'_>) -> RawMatch {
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

#[allow(clippy::cast_possible_wrap)]
const fn offset_int(chars: usize) -> i64 {
    chars as i64
}

fn abort_panic<'s>(gc: &mut Gc<'s>, prog: &Program, abort: SearchAborted) -> Panic<'s> {
    let message = format!(
        "baml.regex: {} while matching /{}/ — this pattern was compiled with \
         `backtracking = true`, whose matching time is not bounded",
        abort.reason,
        prog.pattern()
    );
    Panic::UserPanic(gc.alloc_owned(UserPanic::Owned { message }))
}

fn build_match_owned(
    hay: &str,
    raw: &RawMatch,
    names: &[Option<String>],
    chars: &[usize],
) -> Match::Owned {
    let mut cursor = 0usize;
    let mut groups: Vec<Option<Group::Owned>> = Vec::with_capacity(raw.groups.len());
    for span in &raw.groups {
        match *span {
            Some((start, end)) => {
                let start_cp = chars[cursor];
                let end_cp = chars[cursor + 1];
                cursor += 2;
                groups.push(Some(Group::Owned {
                    text: hay[start..end].to_owned(),
                    start: offset_int(start_cp),
                    end: offset_int(end_cp),
                }));
            }
            None => groups.push(None),
        }
    }

    let (start_byte, end_byte) = raw.span();
    let (start_cp, end_cp) = if raw.groups.first().is_some_and(Option::is_some) {
        (chars[0], chars[1])
    } else {
        (0, 0)
    };

    let mut named_map: IndexMap<&str, Option<Group::Owned>> = IndexMap::new();
    for (idx, name) in names.iter().enumerate() {
        if let Some(name) = name {
            let group = groups.get(idx).cloned().flatten();
            named_map.insert(name.as_str(), group);
        }
    }
    let named: Vec<(String, Option<Group::Owned>)> = named_map
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();

    Match::Owned {
        text: hay[start_byte..end_byte].to_owned(),
        start: offset_int(start_cp),
        end: offset_int(end_cp),
        groups,
        named,
    }
}

fn build_single_match_owned(hay: &str, raw: &RawMatch, names: &[Option<String>]) -> Match::Owned {
    let spans: Vec<usize> = raw
        .groups
        .iter()
        .flatten()
        .flat_map(|&(start, end)| [start, end])
        .collect();
    let chars = char_offsets(hay, &spans);
    build_match_owned(hay, raw, names, &chars)
}

fn build_matches_owned(
    hay: &str,
    matches: &[RawMatch],
    names: &[Option<String>],
) -> Vec<Match::Owned> {
    let spans: Vec<usize> = matches
        .iter()
        .flat_map(|raw| &raw.groups)
        .flatten()
        .flat_map(|&(start, end)| [start, end])
        .collect();
    let chars = char_offsets(hay, &spans);
    let mut remaining = chars.as_slice();
    let mut out = Vec::with_capacity(matches.len());
    for raw in matches {
        let count = raw.groups.iter().flatten().count() * 2;
        let (offsets, rest) = remaining.split_at(count);
        remaining = rest;
        out.push(build_match_owned(hay, raw, names, offsets));
    }
    out
}

fn build_error_owned(pattern: &str, err: &BuildError) -> Error::Owned {
    let (span_start, span_end) = match err.span {
        Some((start, end)) => {
            let chars = char_offsets(pattern, &[start, end]);
            (Some(offset_int(chars[0])), Some(offset_int(chars[1])))
        }
        None => (None, None),
    };
    Error::Owned {
        kind: err.kind,
        message: err.message.clone(),
        pattern: pattern.to_owned(),
        span_start,
        span_end,
    }
}

fn index_of_from(haystack: &str, search: &str, start: i64) -> Option<i64> {
    let start = usize::try_from(start).ok()?;
    let byte_start = if start == 0 {
        0
    } else {
        let mut count = 0usize;
        let mut found = None;
        for (b, _) in haystack.char_indices() {
            if count == start {
                found = Some(b);
                break;
            }
            count += 1;
        }
        match found {
            Some(b) => b,
            None if count == start => haystack.len(),
            None => return None,
        }
    };
    let relative = haystack[byte_start..].find(search)?;
    let char_offset = start + haystack[byte_start..byte_start + relative].chars().count();
    Some(offset_int(char_offset))
}

fn replace_template<'s>(
    prog: &Program,
    gc: &mut Gc<'s>,
    haystack: Root<'s, Str>,
    template: &Root<'s, Str>,
    limit: usize,
) -> Result<Root<'s, Str>, Panic<'s>> {
    let replaced = {
        let hay = gc.str(&haystack);
        let tmpl = gc.str(template);
        prog.replacen(hay, limit, tmpl).map(|cow| match cow {
            Cow::Borrowed(_) => None,
            Cow::Owned(s) => Some(s),
        })
    };
    match replaced {
        Ok(None) => Ok(haystack),
        Ok(Some(s)) => Ok(gc.alloc_str(&s)),
        Err(abort) => Err(abort_panic(gc, prog, abort)),
    }
}

impl crate::bindings::regex::Rust for Natives {
    fn _compile<'s>(
        gc: &mut Gc<'s>,
        pattern: Root<'s, Str>,
        backtracking: bool,
    ) -> Result<
        Root<'s, crate::bindings::regex::Regex::Instance>,
        GcThrow<'s, Root<'s, Error::Instance>>,
    > {
        let pat = gc.str(&pattern).to_owned();
        match Program::compile(&pat, backtracking) {
            Ok(prog) => Ok(crate::bindings::regex::Regex::instance_eq(
                gc,
                crate::regex::Regex(prog),
            )),
            Err(err) => Err(GcThrow::Error(
                gc.alloc_owned(build_error_owned(&pat, &err)),
            )),
        }
    }

    fn escape(literal: &str) -> String {
        ::regex::escape(literal)
    }

    fn _index_of_from(haystack: &str, search: &str, start: i64) -> Option<i64> {
        index_of_from(haystack, search, start)
    }
}

impl crate::bindings::regex::Regex::Rust for crate::regex::Regex {
    fn has_match<'s>(&self, gc: &mut Gc<'s>, haystack: Root<'s, Str>) -> Result<bool, Panic<'s>> {
        let res = self.0.is_match(gc.str(&haystack));
        res.map_err(|abort| abort_panic(gc, &self.0, abort))
    }

    fn match_once<'s>(
        &self,
        gc: &mut Gc<'s>,
        haystack: Root<'s, Str>,
    ) -> Result<Option<Root<'s, Match::Instance>>, Panic<'s>> {
        let hay = gc.str(&haystack).to_owned();
        match self.0.find_first(&hay) {
            Ok(Some(raw)) => {
                let m = build_single_match_owned(&hay, &raw, self.0.names());
                Ok(Some(gc.alloc_owned(m)))
            }
            Ok(None) => Ok(None),
            Err(abort) => Err(abort_panic(gc, &self.0, abort)),
        }
    }

    fn match_all<'s>(
        &self,
        gc: &mut Gc<'s>,
        haystack: Root<'s, Str>,
    ) -> Result<Root<'s, Array<Match::Instance>>, Panic<'s>> {
        let hay = gc.str(&haystack).to_owned();
        match self.0.find_all(&hay) {
            Ok(matches) => {
                let owned = build_matches_owned(&hay, &matches, self.0.names());
                Ok(gc.alloc_owned(owned))
            }
            Err(abort) => Err(abort_panic(gc, &self.0, abort)),
        }
    }

    fn match_full<'s>(
        &self,
        gc: &mut Gc<'s>,
        haystack: Root<'s, Str>,
    ) -> Result<Option<Root<'s, Match::Instance>>, Panic<'s>> {
        let hay = gc.str(&haystack).to_owned();
        match self.0.find_exact(&hay) {
            Ok(Some(raw)) => {
                let m = build_single_match_owned(&hay, &raw, self.0.names());
                Ok(Some(gc.alloc_owned(m)))
            }
            Ok(None) => Ok(None),
            Err(abort) => Err(abort_panic(gc, &self.0, abort)),
        }
    }

    fn split<'s>(
        &self,
        gc: &mut Gc<'s>,
        haystack: Root<'s, Str>,
    ) -> Result<Root<'s, Array<Str>>, Panic<'s>> {
        let hay = gc.str(&haystack).to_owned();
        match self.0.split(&hay) {
            Ok(pieces) => {
                let parts: Vec<String> = pieces
                    .into_iter()
                    .map(|(start, end)| hay[start..end].to_owned())
                    .collect();
                Ok(gc.alloc_owned(parts))
            }
            Err(abort) => Err(abort_panic(gc, &self.0, abort)),
        }
    }

    fn _replace_template<'s>(
        &self,
        gc: &mut Gc<'s>,
        haystack: Root<'s, Str>,
        template: Root<'s, Str>,
    ) -> Result<Root<'s, Str>, Panic<'s>> {
        replace_template(&self.0, gc, haystack, &template, 1)
    }

    fn _replace_all_template<'s>(
        &self,
        gc: &mut Gc<'s>,
        haystack: Root<'s, Str>,
        template: Root<'s, Str>,
    ) -> Result<Root<'s, Str>, Panic<'s>> {
        replace_template(&self.0, gc, haystack, &template, 0)
    }
}
