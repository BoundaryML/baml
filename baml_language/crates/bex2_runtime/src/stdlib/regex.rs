//! Native BEP-092 C-ABI implementations for `baml.regex` (10 sync functions).
//!
//! Self-contained port of `sys_regex` + `bex_vm`'s `baml.regex` marshalling
//! layer with zero `baml_*` / `bex_*` / `sys_*` dependencies.

use std::borrow::Cow;

use baml_heap2_types::Value;
use bex2_heap::OSWorker;
use indexmap::IndexMap;

use super::{
    alloc_baml_enum, alloc_baml_instance, alloc_baml_rust_class, alloc_string_array,
    alloc_string_keyed_map, alloc_value_array, arg, read_baml_rust_class, read_bool, read_int,
    read_str_owned, throw_baml_instance, throw_baml_panic, write_out,
};
use crate::ops::read_str;

// =============================================================================
// Regex Engine & Error Classification (ported from `sys_regex`)
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErrorKind {
    Syntax,
    Unsupported,
    TooLarge,
}

impl ErrorKind {
    const fn discriminant(self) -> i64 {
        match self {
            Self::Syntax => 0,
            Self::Unsupported => 1,
            Self::TooLarge => 2,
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
    Safe(Box<regex::Regex>),
    Backtracking(Box<fancy_regex::Regex>),
}

struct Program {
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

// =============================================================================
// BAML Value Materialization (GC-safe)
// =============================================================================

#[allow(clippy::cast_possible_wrap)]
const fn offset_int(chars: usize) -> i64 {
    chars as i64
}

fn abort_message(prog: &Program, abort: SearchAborted) -> String {
    format!(
        "baml.regex: {} while matching /{}/ — this pattern was compiled with \
         `backtracking = true`, whose matching time is not bounded",
        abort.reason,
        prog.pattern()
    )
}

fn alloc_group(w: &mut OSWorker, hay: &str, span: (usize, usize), chars: (usize, usize)) -> Value {
    let text = w.alloc_string(&hay[span.0..span.1]);
    alloc_baml_instance(
        w,
        "regex.Group",
        &[
            text,
            Value::int(offset_int(chars.0)),
            Value::int(offset_int(chars.1)),
        ],
    )
}

fn alloc_match(
    w: &mut OSWorker,
    hay: &str,
    raw: &RawMatch,
    names: &[Option<String>],
    chars: &[usize],
) -> Value {
    let mark = w.root_mark();

    let mut cursor = 0usize;
    let mut group_roots: Vec<Option<usize>> = Vec::with_capacity(raw.groups.len());
    for span in &raw.groups {
        match *span {
            Some(span) => {
                let offsets = (chars[cursor], chars[cursor + 1]);
                cursor += 2;
                let g = alloc_group(w, hay, span, offsets);
                group_roots.push(Some(w.push_root(g)));
            }
            None => group_roots.push(None),
        }
    }

    // Whole match text and codepoint offsets (group 0).
    let (start_byte, end_byte) = raw.span();
    let text_val = w.alloc_string(&hay[start_byte..end_byte]);
    let r_text = w.push_root(text_val);
    let (start_cp, end_cp) = if raw.groups.first().is_some_and(Option::is_some) {
        (chars[0], chars[1])
    } else {
        (0, 0)
    };

    // Materialize `groups: Group?[]`.
    let group_vals: Vec<Value> = group_roots
        .iter()
        .map(|slot| slot.map_or(Value::NULL, |r| w.get_root(r)))
        .collect();
    let groups_arr = alloc_value_array(w, &group_vals);
    let r_groups_arr = w.push_root(groups_arr);

    // Materialize `named: map<string, Group?>` (all named groups present, null if non-participating).
    let mut named_slots: IndexMap<&str, Option<usize>> = IndexMap::new();
    for (idx, name) in names.iter().enumerate() {
        if let Some(name) = name {
            let slot = group_roots.get(idx).copied().flatten();
            named_slots.insert(name.as_str(), slot);
        }
    }
    let named_pairs: Vec<(String, Value)> = named_slots
        .into_iter()
        .map(|(k, slot)| (k.to_owned(), slot.map_or(Value::NULL, |r| w.get_root(r))))
        .collect();
    let named_map = alloc_string_keyed_map(w, named_pairs);
    let r_named_map = w.push_root(named_map);

    let match_val = alloc_baml_instance(
        w,
        "regex.Match",
        &[
            w.get_root(r_text),
            Value::int(offset_int(start_cp)),
            Value::int(offset_int(end_cp)),
            w.get_root(r_groups_arr),
            w.get_root(r_named_map),
        ],
    );
    w.pop_roots_to(mark);
    match_val
}

fn alloc_matches_array(
    w: &mut OSWorker,
    hay: &str,
    matches: &[RawMatch],
    names: &[Option<String>],
) -> Value {
    let spans: Vec<usize> = matches
        .iter()
        .flat_map(|raw| &raw.groups)
        .flatten()
        .flat_map(|&(start, end)| [start, end])
        .collect();
    let chars = char_offsets(hay, &spans);
    let mut remaining = chars.as_slice();

    let mark = w.root_mark();
    let mut match_roots = Vec::with_capacity(matches.len());
    for raw in matches {
        let count = raw.groups.iter().flatten().count() * 2;
        let (offsets, rest) = remaining.split_at(count);
        remaining = rest;
        let m = alloc_match(w, hay, raw, names, offsets);
        match_roots.push(w.push_root(m));
    }

    let match_vals: Vec<Value> = match_roots.into_iter().map(|r| w.get_root(r)).collect();
    let arr = alloc_value_array(w, &match_vals);
    w.pop_roots_to(mark);
    arr
}

fn alloc_single_match(
    w: &mut OSWorker,
    hay: &str,
    raw: &RawMatch,
    names: &[Option<String>],
) -> Value {
    let spans: Vec<usize> = raw
        .groups
        .iter()
        .flatten()
        .flat_map(|&(start, end)| [start, end])
        .collect();
    let chars = char_offsets(hay, &spans);
    alloc_match(w, hay, raw, names, &chars)
}

fn throw_build_error(w: &mut OSWorker, pattern: &str, err: &BuildError) {
    let kind = alloc_baml_enum("regex.ErrorKind", err.kind.discriminant());
    let (span_start, span_end) = match err.span {
        Some((start, end)) => {
            let chars = char_offsets(pattern, &[start, end]);
            (
                Value::int(offset_int(chars[0])),
                Value::int(offset_int(chars[1])),
            )
        }
        None => (Value::NULL, Value::NULL),
    };

    let mark = w.root_mark();
    let msg_val = w.alloc_string(&err.message);
    let r_msg = w.push_root(msg_val);
    let pat_val = w.alloc_string(pattern);
    let r_pat = w.push_root(pat_val);

    let fields = [
        kind,
        w.get_root(r_msg),
        w.get_root(r_pat),
        span_start,
        span_end,
    ];
    throw_baml_instance(w, "regex.Error", &fields);
    w.pop_roots_to(mark);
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

unsafe fn replace_template_impl(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
    limit: usize,
) {
    let w = unsafe { &mut *w };
    let Some(prog) = (unsafe { read_baml_rust_class::<Program>(arg(argv, 0)) }) else {
        throw_baml_panic(w, "baml.regex: invalid Regex receiver");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let haystack_val = unsafe { arg(argv, 1) };
    let template_val = unsafe { arg(argv, 2) };
    let haystack_str = unsafe { read_str(haystack_val) }.unwrap_or("");
    let template_str = unsafe { read_str(template_val) }.unwrap_or("");
    match prog.replacen(haystack_str, limit, template_str) {
        Ok(Cow::Borrowed(_)) => unsafe { write_out(out, haystack_val) },
        Ok(Cow::Owned(replaced)) => {
            let res = w.alloc_string(&replaced);
            unsafe { write_out(out, res) };
        }
        Err(abort) => {
            throw_baml_panic(w, &abort_message(&prog, abort));
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

// =============================================================================
// Exported BEP-092 C-ABI Symbols (10 SYNC functions)
// =============================================================================

/// `baml.regex._compile(pattern: string, backtracking: bool) -> Regex throws Error`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_5_regex_9__ucompile")]
pub unsafe extern "C" fn baml_regex_compile(w: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let w = unsafe { &mut *w };
    let pattern = unsafe { read_str_owned(arg(argv, 0)) };
    let backtracking = read_bool(unsafe { arg(argv, 1) });
    match Program::compile(&pattern, backtracking) {
        Ok(prog) => {
            let val = alloc_baml_rust_class(w, "regex.Regex", prog);
            unsafe { write_out(out, val) };
        }
        Err(err) => {
            throw_build_error(w, &pattern, &err);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.regex.escape(literal: string) -> string throws never`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_5_regex_6_escape")]
pub unsafe extern "C" fn baml_regex_escape(w: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let w = unsafe { &mut *w };
    let literal = unsafe { read_str_owned(arg(argv, 0)) };
    let escaped = regex::escape(&literal);
    let val = w.alloc_string(&escaped);
    unsafe { write_out(out, val) };
}

/// `baml.regex._index_of_from(haystack: string, search: string, start: int) -> int? throws never`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_5_regex_17__uindex_uof_ufrom")]
pub unsafe extern "C" fn baml_regex_index_of_from(
    _w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let haystack = unsafe { read_str(arg(argv, 0)) }.unwrap_or("");
    let search = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    let start = read_int(unsafe { arg(argv, 2) });
    let val = index_of_from(haystack, search, start).map_or(Value::NULL, Value::int);
    unsafe { write_out(out, val) };
}

/// `baml.regex.Regex.has_match(self, haystack: string) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_10_has_umatch")]
pub unsafe extern "C" fn baml_regex_has_match(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *w };
    let Some(prog) = (unsafe { read_baml_rust_class::<Program>(arg(argv, 0)) }) else {
        throw_baml_panic(w, "baml.regex: invalid Regex receiver");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let haystack = unsafe { read_str(arg(argv, 1)) }.unwrap_or("");
    match prog.is_match(haystack) {
        Ok(matched) => unsafe { write_out(out, Value::bool(matched)) },
        Err(abort) => {
            throw_baml_panic(w, &abort_message(&prog, abort));
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.regex.Regex.match_once(self, haystack: string) -> Match? throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_11_match_uonce")]
pub unsafe extern "C" fn baml_regex_match_once(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *w };
    let Some(prog) = (unsafe { read_baml_rust_class::<Program>(arg(argv, 0)) }) else {
        throw_baml_panic(w, "baml.regex: invalid Regex receiver");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let haystack = unsafe { read_str_owned(arg(argv, 1)) };
    match prog.find_first(&haystack) {
        Ok(Some(raw)) => {
            let val = alloc_single_match(w, &haystack, &raw, prog.names());
            unsafe { write_out(out, val) };
        }
        Ok(None) => unsafe { write_out(out, Value::NULL) },
        Err(abort) => {
            throw_baml_panic(w, &abort_message(&prog, abort));
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.regex.Regex.match_all(self, haystack: string) -> Match[] throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_10_match_uall")]
pub unsafe extern "C" fn baml_regex_match_all(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *w };
    let Some(prog) = (unsafe { read_baml_rust_class::<Program>(arg(argv, 0)) }) else {
        throw_baml_panic(w, "baml.regex: invalid Regex receiver");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let haystack = unsafe { read_str_owned(arg(argv, 1)) };
    match prog.find_all(&haystack) {
        Ok(matches) => {
            let val = alloc_matches_array(w, &haystack, &matches, prog.names());
            unsafe { write_out(out, val) };
        }
        Err(abort) => {
            throw_baml_panic(w, &abort_message(&prog, abort));
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.regex.Regex.match_full(self, haystack: string) -> Match? throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_11_match_ufull")]
pub unsafe extern "C" fn baml_regex_match_full(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *w };
    let Some(prog) = (unsafe { read_baml_rust_class::<Program>(arg(argv, 0)) }) else {
        throw_baml_panic(w, "baml.regex: invalid Regex receiver");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let haystack = unsafe { read_str_owned(arg(argv, 1)) };
    match prog.find_exact(&haystack) {
        Ok(Some(raw)) => {
            let val = alloc_single_match(w, &haystack, &raw, prog.names());
            unsafe { write_out(out, val) };
        }
        Ok(None) => unsafe { write_out(out, Value::NULL) },
        Err(abort) => {
            throw_baml_panic(w, &abort_message(&prog, abort));
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.regex.Regex.split(self, haystack: string) -> string[] throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_5_split")]
pub unsafe extern "C" fn baml_regex_split(w: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let w = unsafe { &mut *w };
    let Some(prog) = (unsafe { read_baml_rust_class::<Program>(arg(argv, 0)) }) else {
        throw_baml_panic(w, "baml.regex: invalid Regex receiver");
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let haystack = unsafe { read_str_owned(arg(argv, 1)) };
    match prog.split(&haystack) {
        Ok(pieces) => {
            let slices: Vec<&str> = pieces
                .into_iter()
                .map(|(start, end)| &haystack[start..end])
                .collect();
            let val = alloc_string_array(w, &slices);
            unsafe { write_out(out, val) };
        }
        Err(abort) => {
            throw_baml_panic(w, &abort_message(&prog, abort));
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.regex.Regex._replace_template(self, haystack: string, template: string) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_19__ureplace_utemplate")]
pub unsafe extern "C" fn baml_regex_replace_template(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { replace_template_impl(w, argv, out, 1) };
}

/// `baml.regex.Regex._replace_all_template(self, haystack: string, template: string) -> string throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_5_regex_5_Regex_24__ureplace_uall_utemplate")]
pub unsafe extern "C" fn baml_regex_replace_all_template(
    w: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    unsafe { replace_template_impl(w, argv, out, 0) };
}
