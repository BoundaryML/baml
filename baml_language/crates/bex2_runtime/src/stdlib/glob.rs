//! Native BEP-092 C-ABI implementations for `baml.glob` (3 async functions).
//!
//! Self-contained port of `sys_glob` + `sys_native`'s `Glob.scan` using
//! `regex::Regex` and `walkdir::WalkDir` with zero Tokio and zero `sys_*`
//! dependencies.

use std::{ffi::c_void, path::PathBuf};

use baml_heap2_types::Value;
use bex2_heap::OSWorker;
use regex::Regex;

use super::{
    alloc_baml_rust_class, alloc_string_array, arg, read_baml_rust_class, read_bool_opt,
    read_instance_field_by_name, read_str_opt, read_str_owned, start_blocking_async,
    start_ready_async, throw_baml_error, throw_baml_panic,
};

// =============================================================================
// Bun-Compatible Glob Compiler (ported from `sys_glob`)
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchTarget {
    Relative,
    DotRelative,
    Absolute,
}

struct GlobPattern {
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

// =============================================================================
// Scan Implementation
// =============================================================================

#[allow(clippy::struct_excessive_bools)]
struct ScanConfig {
    cwd: String,
    dot: bool,
    absolute: bool,
    follow_symlinks: bool,
    throw_on_broken: bool,
    only_files: bool,
}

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

// =============================================================================
// Exported BEP-092 C-ABI Symbols (3 ASYNC functions)
// =============================================================================

/// `baml.glob.new(pattern: string) -> Glob throws root.errors.ParseError`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_glob_3_new")]
pub unsafe extern "C" fn baml_glob_new(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let pattern = unsafe { read_str_owned(arg(argv, 0)) };
    unsafe {
        start_ready_async(w, move |w| match GlobPattern::new(&pattern) {
            Ok(compiled) => Ok(alloc_baml_rust_class(w, "glob.Glob", compiled)),
            Err(msg) => {
                throw_baml_error(w, "errors.ParseError", &msg);
                Err(())
            }
        })
    }
}

/// `baml.glob.Glob.matches(self, path: string) -> bool throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_glob_4_Glob_7_matches")]
pub unsafe extern "C" fn baml_glob_matches(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let Some(glob) = (unsafe { read_baml_rust_class::<GlobPattern>(arg(argv, 0)) }) else {
        return unsafe {
            start_ready_async(w, |w| {
                throw_baml_panic(w, "baml.glob.Glob.matches: invalid Glob receiver");
                Err(())
            })
        };
    };
    let path = unsafe { read_str_owned(arg(argv, 1)) };
    unsafe { start_ready_async(w, move |_w| Ok(Value::bool(glob.is_match(&path)))) }
}

/// `baml.glob.Glob.scan(self, start: string | ScanOptions) -> string[] throws root.errors.Io`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_4_glob_4_Glob_4_scan")]
pub unsafe extern "C" fn baml_glob_scan(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let Some(glob) = (unsafe { read_baml_rust_class::<GlobPattern>(arg(argv, 0)) }) else {
        return unsafe {
            start_ready_async(w, |w| {
                throw_baml_panic(w, "baml.glob.Glob.scan: invalid Glob receiver");
                Err(())
            })
        };
    };
    let start_val = unsafe { arg(argv, 1) };
    let cfg = if start_val.is_string() {
        ScanConfig {
            cwd: unsafe { read_str_owned(start_val) },
            dot: false,
            absolute: false,
            follow_symlinks: false,
            throw_on_broken: false,
            only_files: true,
        }
    } else {
        let cwd = unsafe { read_instance_field_by_name(start_val, "cwd") }
            .filter(|v| v.is_string())
            .and_then(|v| unsafe { read_str_opt(v) })
            .unwrap_or_else(|| ".".to_owned());
        let dot = unsafe { read_instance_field_by_name(start_val, "dot") }
            .and_then(read_bool_opt)
            .unwrap_or(false);
        let absolute = unsafe { read_instance_field_by_name(start_val, "absolute") }
            .and_then(read_bool_opt)
            .unwrap_or(false);
        let follow_symlinks = unsafe { read_instance_field_by_name(start_val, "follow_symlinks") }
            .and_then(read_bool_opt)
            .unwrap_or(false);
        let throw_on_broken =
            unsafe { read_instance_field_by_name(start_val, "throw_error_on_broken_symlink") }
                .and_then(read_bool_opt)
                .unwrap_or(false);
        let only_files = unsafe { read_instance_field_by_name(start_val, "only_files") }
            .and_then(read_bool_opt)
            .unwrap_or(true);
        ScanConfig {
            cwd,
            dot,
            absolute,
            follow_symlinks,
            throw_on_broken,
            only_files,
        }
    };

    unsafe {
        start_blocking_async(
            w,
            move || run_scan(&glob, &cfg),
            |w, result| match result {
                Ok(paths) => Ok(alloc_string_array(w, &paths)),
                Err(msg) => {
                    throw_baml_error(w, "errors.Io", &msg);
                    Err(())
                }
            },
        )
    }
}
