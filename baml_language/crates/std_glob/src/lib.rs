#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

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
        match scan_paths(pattern, cfg).await {
            Ok(paths) => Ok(cx.with_gc(|gc| gc.alloc_async(paths))),
            Err(message) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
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

    fn is_match_entry(&self, rel: &str, abs: &str) -> bool {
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
#[cfg_attr(target_family = "wasm", allow(dead_code))]
struct ScanConfig {
    cwd: String,
    dot: bool,
    absolute: bool,
    follow_symlinks: bool,
    throw_on_broken: bool,
    only_files: bool,
}

// The operating system backs the exported natives on native targets and the
// virtual file system backs them on wasm. Native test builds compile both.
#[cfg(not(target_family = "wasm"))]
use os::scan_paths;
#[cfg(target_family = "wasm")]
use vfs::scan_paths;

/// Walks the operating system's file system on a helper thread.
#[cfg(not(target_family = "wasm"))]
mod os {
    use std::{
        future::Future,
        path::PathBuf,
        pin::Pin,
        sync::{Arc, Mutex, PoisonError},
        task::{Context, Poll, Waker},
    };

    use super::{GlobPattern, ScanConfig};

    pub(crate) async fn scan_paths(
        pattern: Arc<GlobPattern>,
        cfg: ScanConfig,
    ) -> Result<Vec<String>, String> {
        BlockingFuture::spawn(move || run_scan(&pattern, &cfg)).await
    }

    struct BlockingFuture<T> {
        state: Arc<Mutex<(Option<T>, Option<Waker>)>>,
    }

    impl<T: Send + 'static> BlockingFuture<T> {
        fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
            let state: Arc<Mutex<(Option<T>, Option<Waker>)>> = Arc::new(Mutex::new((None, None)));
            let shared = Arc::clone(&state);
            std::thread::spawn(move || {
                let result = work();
                let waker = {
                    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.0 = Some(result);
                    guard.1.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
            });
            Self { state }
        }
    }

    impl<T> Future for BlockingFuture<T> {
        type Output = T;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(val) = guard.0.take() {
                Poll::Ready(val)
            } else {
                guard.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    pub(crate) fn run_scan(pattern: &GlobPattern, cfg: &ScanConfig) -> Result<Vec<String>, String> {
        let cwd_path = PathBuf::from(&cfg.cwd);
        let abs_cwd = if cwd_path.is_absolute() {
            cwd_path
        } else {
            std::env::current_dir()
                .map_err(|e| format!("Failed to get cwd: {e}"))?
                .join(cwd_path)
        };

        let dot = cfg.dot;
        let walker = walkdir::WalkDir::new(&abs_cwd)
            .follow_links(cfg.follow_symlinks)
            .into_iter()
            .filter_entry(move |entry| {
                dot || entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
            });

        let mut results = Vec::new();
        for entry in walker {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    let is_broken_symlink = e
                        .io_error()
                        .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::NotFound)
                        && e.path()
                            .and_then(|p| std::fs::symlink_metadata(p).ok())
                            .is_some_and(|m| m.file_type().is_symlink());

                    if is_broken_symlink {
                        if cfg.throw_on_broken {
                            return Err(format!("Broken symlink: {e}"));
                        }
                        continue;
                    }
                    return Err(format!("Walk error: {e}"));
                }
            };

            // Skip the root itself.
            if entry.depth() == 0 {
                continue;
            }

            let ft = entry.file_type();
            if cfg.only_files && !ft.is_file() {
                continue;
            }

            let rel = entry.path().strip_prefix(&abs_cwd).unwrap_or(entry.path());
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let abs_str = entry.path().to_string_lossy().replace('\\', "/");

            if !pattern.is_match_entry(&rel_str, &abs_str) {
                continue;
            }

            if cfg.absolute {
                results.push(abs_str);
            } else {
                results.push(rel_str);
            }
        }
        Ok(results)
    }
}

/// Walks the virtual file system (`baml_native_rt::vfs`). Completes on the
/// first poll.
#[cfg(any(test, target_family = "wasm"))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod vfs {
    use std::sync::Arc;

    use baml_native_rt::vfs::{self, FileType, Vfs};

    use super::{GlobPattern, ScanConfig};

    #[allow(clippy::unused_async)]
    pub(crate) async fn scan_paths(
        pattern: Arc<GlobPattern>,
        cfg: ScanConfig,
    ) -> Result<Vec<String>, String> {
        run_scan(&vfs::global(), &pattern, &cfg)
    }

    /// Same results as the walkdir-based scan: entries in pre-order, the root
    /// itself excluded, dot entries (and everything under them) skipped
    /// unless `cfg.dot`. Entries within a directory come in name order.
    pub(crate) fn run_scan(
        v: &Vfs,
        pattern: &GlobPattern,
        cfg: &ScanConfig,
    ) -> Result<Vec<String>, String> {
        let abs_cwd = v
            .absolute(&cfg.cwd)
            .map_err(|e| format!("Failed to get cwd: {e}"))?;
        let meta = v
            .metadata(&abs_cwd)
            .map_err(|e| format!("Walk error: IO error for operation on {abs_cwd}: {e}"))?;
        let mut results = Vec::new();
        if meta.is_dir() {
            walk(v, &abs_cwd, "", pattern, cfg, &mut results)?;
        }
        Ok(results)
    }

    /// Pre-order walk with an explicit stack, so that a deep tree cannot
    /// overflow the call stack.
    fn walk(
        v: &Vfs,
        dir_abs: &str,
        dir_rel: &str,
        pattern: &GlobPattern,
        cfg: &ScanConfig,
        results: &mut Vec<String>,
    ) -> Result<(), String> {
        // Entries still to visit, `(abs, rel, is_dir)`, the next one last.
        let mut pending: Vec<(String, String, bool)> = Vec::new();
        let push_dir = |pending: &mut Vec<(String, String, bool)>,
                        dir_abs: &str,
                        dir_rel: &str|
         -> Result<(), String> {
            let entries = v
                .read_dir(dir_abs)
                .map_err(|e| format!("Walk error: IO error for operation on {dir_abs}: {e}"))?;
            for entry in entries.into_iter().rev() {
                if !cfg.dot && entry.name.starts_with('.') {
                    continue;
                }
                let abs = if dir_abs.ends_with('/') {
                    format!("{dir_abs}{}", entry.name)
                } else {
                    format!("{dir_abs}/{}", entry.name)
                };
                let rel = if dir_rel.is_empty() {
                    entry.name.clone()
                } else {
                    format!("{dir_rel}/{}", entry.name)
                };
                pending.push((abs, rel, entry.file_type == FileType::Dir));
            }
            Ok(())
        };
        push_dir(&mut pending, dir_abs, dir_rel)?;
        while let Some((abs, rel, is_dir)) = pending.pop() {
            if !(cfg.only_files && is_dir) && pattern.is_match_entry(&rel, &abs) {
                results.push(if cfg.absolute {
                    abs.clone()
                } else {
                    rel.clone()
                });
            }
            if is_dir {
                push_dir(&mut pending, &abs, &rel)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "adversarial_tests.rs"]
mod adversarial_tests;
