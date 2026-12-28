#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(not(target_family = "wasm"))]
mod os;
mod web;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::glob::Glob {
        type Marker = crate::bindings::glob::Glob::Instance;
    }
}

use std::{future::Future, sync::Arc};

use regex::Regex;

use crate::bindings::{
    Any, AsyncCx, AsyncGcThrow, AsyncRoot, OwnedThrow, Str,
    errors::{Io, ParseError},
    glob::ScanOptions,
};

pub struct Natives;

pub mod glob {
    use std::sync::Arc;

    use super::GlobPattern;

    pub struct Glob(pub(crate) Arc<GlobPattern>);
}

trait GlobPlatform {
    async fn scan(pattern: Arc<GlobPattern>, cfg: ScanConfig) -> Result<Vec<String>, ScanErr>;
}

pub(crate) enum ScanErr {
    Io(String),
    #[allow(dead_code)]
    Unavailable(String),
}

impl crate::bindings::glob::Rust for Natives {
    fn new(
        pattern: String,
    ) -> impl Future<Output = Result<crate::glob::Glob, OwnedThrow<ParseError::Owned>>> + Send {
        std::future::ready(match GlobPattern::new(&pattern) {
            Ok(compiled) => Ok(crate::glob::Glob(Arc::new(compiled))),
            Err(message) => Err(OwnedThrow::Error(ParseError::Owned { message })),
        })
    }
}

impl crate::bindings::glob::Glob::Rust for crate::glob::Glob {
    async fn scan<'s>(
        &self,
        cx: &mut AsyncCx<'s>,
        start: AsyncRoot<'s, Any>,
    ) -> Result<
        AsyncRoot<'s, baml_native_rt::Array<Str>>,
        AsyncGcThrow<'s, AsyncRoot<'s, Io::Instance>>,
    > {
        let cfg = cx.with_gc(|gc| {
            let val = gc.borrow(&start);
            if let Some(cwd) = val.as_str() {
                ScanConfig {
                    cwd: cwd.to_owned(),
                    dot: false,
                    absolute: false,
                    follow_symlinks: false,
                    throw_on_broken: false,
                    only_files: true,
                }
            } else {
                let opts_ref = ScanOptions::downcast(val)
                    .expect("glob.Glob.scan: expected string or ScanOptions");
                let opts: ScanOptions::Owned = gc.decode_ref(opts_ref);
                ScanConfig {
                    cwd: opts.cwd.unwrap_or_else(|| ".".to_owned()),
                    dot: opts.dot.unwrap_or(false),
                    absolute: opts.absolute.unwrap_or(false),
                    follow_symlinks: opts.follow_symlinks.unwrap_or(false),
                    throw_on_broken: opts.throw_error_on_broken_symlink.unwrap_or(false),
                    only_files: opts.only_files.unwrap_or(true),
                }
            }
        });

        let pattern = Arc::clone(&self.0);
        #[cfg(target_family = "wasm")]
        let scan_res = {
            if let Err(message) =
                baml_native_rt::sysop::require(baml_native_rt::sysop::FILESYSTEM, "filesystem")
            {
                return Err(AsyncGcThrow::Panic(
                    crate::bindings::AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
                        gc.alloc_async(crate::bindings::panics::HostUnavailable::Owned {
                            resource: "filesystem".to_string(),
                            message,
                        })
                    })),
                ));
            }
            web::Web::scan(pattern, cfg).await
        };
        #[cfg(not(target_family = "wasm"))]
        let scan_res = match baml_native_rt::sysop::policy(baml_native_rt::sysop::FILESYSTEM) {
            baml_native_rt::sysop::Policy::Native => os::Os::scan(pattern, cfg).await,
            baml_native_rt::sysop::Policy::HostDelegated => web::Web::scan(pattern, cfg).await,
            baml_native_rt::sysop::Policy::Denied => {
                return Err(AsyncGcThrow::Panic(
                    crate::bindings::AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
                        gc.alloc_async(crate::bindings::panics::HostUnavailable::Owned {
                            resource: "filesystem".to_string(),
                            message: "sysop 'filesystem' is disabled by host policy".to_string(),
                        })
                    })),
                ));
            }
        };
        match scan_res {
            Ok(paths) => Ok(cx.with_gc(|gc| gc.alloc_async(paths))),
            Err(ScanErr::Io(message)) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            )),
            Err(ScanErr::Unavailable(message)) => Err(AsyncGcThrow::Panic(
                crate::bindings::AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
                    gc.alloc_async(crate::bindings::panics::HostUnavailable::Owned {
                        resource: "filesystem".to_string(),
                        message,
                    })
                })),
            )),
        }
    }

    fn matches(&self, path: String) -> impl Future<Output = bool> + Send {
        std::future::ready(self.0.is_match(&path))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchTarget {
    Relative,
    DotRelative,
    Absolute,
}

pub(crate) struct GlobPattern {
    re: Regex,
    negated: bool,
    target: MatchTarget,
}

impl GlobPattern {
    fn new(pattern: &str) -> Result<Self, String> {
        let inner = pattern.strip_prefix('!').unwrap_or(pattern);
        let target = if is_absolute(inner) {
            MatchTarget::Absolute
        } else if inner.starts_with("./") {
            MatchTarget::DotRelative
        } else {
            MatchTarget::Relative
        };
        let (re, negated) = glob_to_regex(pattern)?;
        Ok(Self {
            re,
            negated,
            target,
        })
    }

    fn is_match(&self, path: &str) -> bool {
        let matched = self.re.is_match(path);
        if self.negated { !matched } else { matched }
    }

    pub(crate) fn is_match_entry(&self, rel: &str, abs: &str) -> bool {
        let dot_rel;
        let path = match self.target {
            MatchTarget::Relative => rel,
            MatchTarget::DotRelative => {
                dot_rel = format!("./{rel}");
                &dot_rel
            }
            MatchTarget::Absolute => abs,
        };
        let matched = self.re.is_match(path);
        if self.negated { !matched } else { matched }
    }
}

fn is_absolute(pattern: &str) -> bool {
    if pattern.starts_with('/') {
        return true;
    }
    let b = pattern.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

fn glob_to_regex(glob: &str) -> Result<(Regex, bool), String> {
    let (negated, glob) = if let Some(rest) = glob.strip_prefix('!') {
        (true, rest)
    } else {
        (false, glob)
    };

    let mut re = String::from("^");
    let bytes = glob.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                if let Some(ch) = glob[i + 1..].chars().next() {
                    re.push_str(&regex::escape(&ch.to_string()));
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'*' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                // Consume trailing slash after `**` so `**/foo` matches `foo` at root too.
                if i < bytes.len() && bytes[i] == b'/' {
                    re.push_str("(?:.*/)?");
                    i += 1;
                } else {
                    re.push_str(".*");
                }
            }
            b'*' => {
                re.push_str("[^/]*");
                i += 1;
            }
            b'?' => {
                re.push_str("[^/]");
                i += 1;
            }
            b'[' => {
                let start = i;
                i += 1;
                let mut class = String::from("[");
                if i < bytes.len() && (bytes[i] == b'^' || bytes[i] == b'!') {
                    class.push('^');
                    i += 1;
                }
                // Allow `]` as first char in class.
                if i < bytes.len() && bytes[i] == b']' {
                    class.push(']');
                    i += 1;
                }
                while i < bytes.len() && bytes[i] != b']' {
                    if let Some(ch) = glob[i..].chars().next() {
                        class.push(ch);
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if i < bytes.len() {
                    class.push(']');
                    i += 1;
                    re.push_str(&class);
                } else {
                    // Unterminated bracket — treat as literal.
                    re.push_str(&regex::escape(&glob[start..]));
                }
            }
            b'{' => {
                if let Some((alts, next)) = parse_brace_alternation(glob, i + 1) {
                    re.push_str(&alts);
                    i = next;
                } else {
                    re.push_str("\\{");
                    i += 1;
                }
            }
            _ => {
                if let Some(c) = glob[i..].chars().next() {
                    push_regex_literal(&mut re, c);
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
        }
    }
    re.push('$');

    let regex = Regex::new(&re).map_err(|e| format!("Invalid glob pattern '{glob}': {e}"))?;
    Ok((regex, negated))
}

fn parse_brace_alternation(glob: &str, mut i: usize) -> Option<(String, usize)> {
    let bytes = glob.as_bytes();
    let mut alts = String::from("(?:");
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                let ch = glob[i + 1..].chars().next()?;
                push_regex_literal(&mut alts, ch);
                i += 1 + ch.len_utf8();
            }
            b'{' => {
                let (nested, next) = parse_brace_alternation(glob, i + 1)?;
                alts.push_str(&nested);
                i = next;
            }
            b'}' => {
                alts.push(')');
                return Some((alts, i + 1));
            }
            b',' => {
                alts.push('|');
                i += 1;
            }
            _ => {
                let ch = glob[i..].chars().next()?;
                push_regex_literal(&mut alts, ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

fn push_regex_literal(re: &mut String, c: char) {
    if ".+^${}()|[]\\".contains(c) {
        re.push('\\');
    }
    re.push(c);
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct ScanConfig {
    pub(crate) cwd: String,
    pub(crate) dot: bool,
    pub(crate) absolute: bool,
    pub(crate) follow_symlinks: bool,
    pub(crate) throw_on_broken: bool,
    pub(crate) only_files: bool,
}
