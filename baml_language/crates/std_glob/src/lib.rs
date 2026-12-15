#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::glob::Glob {
        type Marker = crate::bindings::glob::Glob::Instance;
    }
}

use std::{future::Future, sync::Arc};
#[cfg(not(target_family = "wasm"))]
use std::{
    path::PathBuf,
    pin::Pin,
    sync::{Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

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

#[cfg(not(target_family = "wasm"))]
struct BlockingFuture<T> {
    state: Arc<Mutex<(Option<T>, Option<Waker>)>>,
}

#[cfg(not(target_family = "wasm"))]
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

#[cfg(not(target_family = "wasm"))]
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
        #[cfg(not(target_family = "wasm"))]
        let res = BlockingFuture::spawn(move || run_scan(&pattern, &cfg))
            .await
            .map_err(ScanErr::Io);
        #[cfg(target_family = "wasm")]
        let res = run_scan_host(&pattern, &cfg).await;

        match res {
            Ok(paths) => Ok(cx.with_gc(|gc| gc.alloc_async(paths))),
            Err(ScanErr::Io(message)) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            )),
            #[cfg(target_family = "wasm")]
            Err(ScanErr::NotFound(message)) => Err(AsyncGcThrow::Error(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            )),
            #[cfg(target_family = "wasm")]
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
struct ScanConfig {
    cwd: String,
    dot: bool,
    absolute: bool,
    follow_symlinks: bool,
    throw_on_broken: bool,
    only_files: bool,
}

enum ScanErr {
    Io(String),
    #[cfg(target_family = "wasm")]
    NotFound(String),
    #[cfg(target_family = "wasm")]
    Unavailable(String),
}

#[cfg(not(target_family = "wasm"))]
fn run_scan(pattern: &GlobPattern, cfg: &ScanConfig) -> Result<Vec<String>, String> {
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

#[cfg(target_family = "wasm")]
async fn host_fs_call(kind: u32, req: &[u8]) -> Result<Vec<u8>, ScanErr> {
    use baml_native_rt::host::{self, Status, fs_proto};

    let Some(mut op) = host::fs_op(kind, req) else {
        return Err(ScanErr::Unavailable(
            "baml.glob.Glob.scan is not available without a host filesystem provider".to_string(),
        ));
    };
    let Some(msg) = op.next_message().await else {
        return Err(ScanErr::Io("Walk error: host closed operation".to_string()));
    };
    match msg.status {
        Status::End => Ok(msg.data),
        Status::Error | Status::Timeout | Status::Data => {
            let (code, detail) = fs_proto::decode_error(&msg.data);
            if code == fs_proto::ERR_UNSUPPORTED {
                Err(ScanErr::Unavailable(detail))
            } else if code == fs_proto::ERR_NOT_FOUND {
                Err(ScanErr::NotFound(detail))
            } else {
                Err(ScanErr::Io(detail))
            }
        }
    }
}

#[cfg(target_family = "wasm")]
fn is_windows_style_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.starts_with(b"\\\\") || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// True for Windows drive-absolute (`C:\...`, `C:/...`) or UNC (`\\...`) paths.
/// Drive-relative paths like `C:logs` return `false`.
#[cfg(target_family = "wasm")]
fn is_windows_abs_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.starts_with(b"\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

#[cfg(target_family = "wasm")]
fn trim_trailing_seps(p: &str, windows_host: bool) -> String {
    if windows_host && is_windows_style_path(p) {
        let trimmed = p.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            "\\".to_owned()
        } else if trimmed.len() == 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && p.len() > 2
        {
            format!("{trimmed}/")
        } else {
            trimmed.to_owned()
        }
    } else {
        let trimmed = p.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_owned()
        } else {
            trimmed.to_owned()
        }
    }
}

#[cfg(target_family = "wasm")]
async fn run_scan_host(pattern: &GlobPattern, cfg: &ScanConfig) -> Result<Vec<String>, ScanErr> {
    use baml_native_rt::host::fs_proto;

    // Follow the host's path rules so POSIX names like `C:logs` resolve
    // relative to the host's working directory and Windows root-relative paths
    // like `\src` or `/src` resolve against the host's drive root.
    let cwd_bytes = host_fs_call(fs_proto::CWD, &[]).await?;
    let base_raw = String::from_utf8_lossy(&cwd_bytes);
    let win = is_windows_style_path(&base_raw);
    let (root, windows_root) = if !win && cfg.cwd.starts_with('/') {
        (trim_trailing_seps(&cfg.cwd, false), false)
    } else if win
        && (cfg.cwd.starts_with('/') || cfg.cwd.starts_with('\\'))
        && !is_windows_abs_path(&cfg.cwd)
        && base_raw.as_bytes().get(1) == Some(&b':')
    {
        let rooted = format!("{}{}", &base_raw[..2], cfg.cwd);
        (trim_trailing_seps(&rooted, true), true)
    } else if win && is_windows_abs_path(&cfg.cwd) {
        (trim_trailing_seps(&cfg.cwd, true), true)
    } else if win
        && cfg.cwd.len() >= 2
        && cfg.cwd.as_bytes()[0].is_ascii_alphabetic()
        && cfg.cwd.as_bytes()[1] == b':'
    {
        // Windows drive-relative path (e.g. `C:other`): if it matches the host
        // CWD's drive, resolve against host CWD; if it names another drive,
        // pass it directly to the Windows host without prepending `base`.
        let same_drive = base_raw.len() >= 2
            && base_raw.as_bytes()[1] == b':'
            && base_raw.as_bytes()[0].eq_ignore_ascii_case(&cfg.cwd.as_bytes()[0]);
        if same_drive {
            let base = base_raw.trim_end_matches(['/', '\\']);
            let rest = cfg.cwd[2..]
                .trim_start_matches("./")
                .trim_start_matches(".\\");
            let resolved = if rest.is_empty() || rest == "." {
                base.to_owned()
            } else {
                trim_trailing_seps(&format!("{base}/{rest}"), true)
            };
            (resolved, true)
        } else {
            (trim_trailing_seps(&cfg.cwd, true), true)
        }
    } else {
        let base = if win {
            base_raw.trim_end_matches(['/', '\\'])
        } else {
            base_raw.trim_end_matches('/')
        };
        let resolved = if cfg.cwd == "." || cfg.cwd.is_empty() {
            if base.is_empty() {
                "/".to_owned()
            } else {
                base.to_owned()
            }
        } else {
            let rel = if win {
                cfg.cwd.trim_start_matches("./").trim_start_matches(".\\")
            } else {
                cfg.cwd.trim_start_matches("./")
            };
            trim_trailing_seps(&format!("{base}/{rel}"), win)
        };
        (resolved, win)
    };

    // Match native `walkdir` root semantics:
    // - Missing/inaccessible non-link root propagates the error.
    // - Root symlink is ALWAYS followed (even when `follow_symlinks == false`),
    //   and a dangling root symlink honors `throw_on_broken`.
    // - An existing regular file (or symlink to one) returns `[]`.
    let mut root_lstat_req = Vec::with_capacity(5 + root.len());
    fs_proto::push_str(&mut root_lstat_req, &root);
    root_lstat_req.push(0); // lstat
    let root_lstat = host_fs_call(fs_proto::STAT, &root_lstat_req).await?;
    let root_kind = match root_lstat.first().copied() {
        Some(fs_proto::KIND_SYMLINK) => {
            let mut follow_req = Vec::with_capacity(5 + root.len());
            fs_proto::push_str(&mut follow_req, &root);
            follow_req.push(1); // follow root symlink
            match host_fs_call(fs_proto::STAT, &follow_req).await {
                Ok(stat_bytes) => stat_bytes.first().copied(),
                Err(ScanErr::NotFound(msg)) => {
                    if cfg.throw_on_broken {
                        return Err(ScanErr::Io(format!("Broken symlink: {msg}")));
                    }
                    return Ok(Vec::new());
                }
                Err(e) => return Err(e),
            }
        }
        other => other,
    };
    if root_kind != Some(fs_proto::KIND_DIR) {
        return Ok(Vec::new());
    }

    let root_canon = if cfg.follow_symlinks {
        let mut req = Vec::with_capacity(4 + root.len());
        fs_proto::push_str(&mut req, &root);
        let bytes = host_fs_call(fs_proto::CANONICALIZE, &req).await?;
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        root.clone()
    };

    let mut results = Vec::new();
    // Stack of `(abs_dir, rel_prefix, ancestor_canonical_paths)` frames.
    // Tracking ancestors along each DFS path prevents exponential blowup on
    // symlink cycles while keeping non-cyclic directory aliases traversable.
    let mut stack: Vec<(String, String, Vec<String>)> =
        vec![(root, String::new(), vec![root_canon])];
    while let Some((dir_abs, rel_prefix, ancestors)) = stack.pop() {
        let mut req = Vec::with_capacity(4 + dir_abs.len());
        fs_proto::push_str(&mut req, &dir_abs);
        let data = host_fs_call(fs_proto::READ_DIR, &req).await?;
        let mut cur = data.as_slice();
        let count = fs_proto::read_u32(&mut cur)
            .ok_or_else(|| ScanErr::Io("truncated read_dir response".to_owned()))?
            as usize;
        let mut children = Vec::with_capacity(count);
        for _ in 0..count {
            let name = fs_proto::read_str(&mut cur)
                .ok_or_else(|| ScanErr::Io("truncated read_dir entry".to_owned()))?;
            let kind = fs_proto::read_u8(&mut cur)
                .ok_or_else(|| ScanErr::Io("truncated read_dir kind".to_owned()))?;
            children.push((name, kind));
        }

        for (name, mut kind) in children {
            if !cfg.dot && name.starts_with('.') {
                continue;
            }
            let entry_abs = if dir_abs.ends_with('/') || (windows_root && dir_abs.ends_with('\\')) {
                format!("{dir_abs}{name}")
            } else {
                format!("{dir_abs}/{name}")
            };
            let entry_rel = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };

            let was_symlink = kind == fs_proto::KIND_SYMLINK;
            if was_symlink && cfg.follow_symlinks {
                let mut stat_req = Vec::with_capacity(5 + entry_abs.len());
                fs_proto::push_str(&mut stat_req, &entry_abs);
                stat_req.push(1); // follow symlinks
                match host_fs_call(fs_proto::STAT, &stat_req).await {
                    Ok(stat_bytes) => {
                        if let Some(&target_kind) = stat_bytes.first() {
                            kind = target_kind;
                        }
                    }
                    Err(ScanErr::NotFound(msg)) => {
                        if cfg.throw_on_broken {
                            return Err(ScanErr::Io(format!("Broken symlink: {msg}")));
                        }
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }

            let is_dir = kind == fs_proto::KIND_DIR;
            let is_file = kind == fs_proto::KIND_FILE;
            if is_dir {
                if cfg.follow_symlinks {
                    let mut canon_req = Vec::with_capacity(4 + entry_abs.len());
                    fs_proto::push_str(&mut canon_req, &entry_abs);
                    let canon = match host_fs_call(fs_proto::CANONICALIZE, &canon_req).await {
                        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                        Err(ScanErr::NotFound(msg)) if was_symlink => {
                            if cfg.throw_on_broken {
                                return Err(ScanErr::Io(format!("Broken symlink: {msg}")));
                            }
                            continue;
                        }
                        Err(e) => return Err(e),
                    };
                    if ancestors.iter().any(|a| a == &canon) {
                        return Err(ScanErr::Io(format!(
                            "Symbolic link loop detected: {entry_abs}"
                        )));
                    }
                    let mut next_ancestors = ancestors.clone();
                    next_ancestors.push(canon);
                    stack.push((entry_abs.clone(), entry_rel.clone(), next_ancestors));
                } else {
                    stack.push((entry_abs.clone(), entry_rel.clone(), Vec::new()));
                }
            }
            if cfg.only_files && !is_file {
                continue;
            }
            let match_abs = if windows_root {
                entry_abs.replace('\\', "/")
            } else {
                entry_abs
            };
            if pattern.is_match_entry(&entry_rel, &match_abs) {
                if cfg.absolute {
                    results.push(match_abs);
                } else {
                    results.push(entry_rel);
                }
            }
        }
    }
    Ok(results)
}
