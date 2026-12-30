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
use sys_regex::{BuildError, Program, RawMatch, SearchAborted, char_offsets};

use crate::bindings::{
    Gc, GcThrow, Panic, Root, Str,
    panics::UserPanic,
    regex::{Error, ErrorKind, Group, Match},
};

pub struct Natives;

pub mod regex {
    #[derive(PartialEq, Eq, Hash)]
    pub struct Regex(pub(crate) sys_regex::Program);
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
        kind: match err.kind {
            sys_regex::ErrorKind::Syntax => ErrorKind::Syntax,
            sys_regex::ErrorKind::Unsupported => ErrorKind::Unsupported,
            sys_regex::ErrorKind::TooLarge => ErrorKind::TooLarge,
        },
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
        sys_regex::escape(literal)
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
