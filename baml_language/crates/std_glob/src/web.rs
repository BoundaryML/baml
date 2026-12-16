#![cfg_attr(not(target_family = "wasm"), allow(dead_code))]

use std::sync::Arc;

use baml_native_rt::host::{self, Status, fs_proto};

use crate::{GlobPattern, GlobPlatform, ScanConfig, ScanErr};

pub(crate) struct Web;

impl GlobPlatform for Web {
    async fn scan(pattern: Arc<GlobPattern>, cfg: ScanConfig) -> Result<Vec<String>, ScanErr> {
        match run_scan_host(&pattern, &cfg).await {
            Ok(paths) => Ok(paths),
            Err(HostErr::Io(msg) | HostErr::NotFound(msg)) => Err(ScanErr::Io(msg)),
            Err(HostErr::Unavailable(msg)) => Err(ScanErr::Unavailable(msg)),
        }
    }
}

enum HostErr {
    Io(String),
    NotFound(String),
    Unavailable(String),
}

async fn host_fs_call(kind: u32, req: &[u8]) -> Result<Vec<u8>, HostErr> {
    let Some(mut op) = host::fs_op(kind, req) else {
        return Err(HostErr::Unavailable(
            "baml.glob.Glob.scan is not available without a host filesystem provider".to_string(),
        ));
    };
    let Some(msg) = op.next_message().await else {
        return Err(HostErr::Io("Walk error: host closed operation".to_string()));
    };
    match msg.status {
        Status::End => Ok(msg.data),
        Status::Error | Status::Timeout | Status::Data => {
            let (code, detail) = fs_proto::decode_error(&msg.data);
            if code == fs_proto::ERR_UNSUPPORTED {
                Err(HostErr::Unavailable(detail))
            } else if code == fs_proto::ERR_NOT_FOUND {
                Err(HostErr::NotFound(detail))
            } else {
                Err(HostErr::Io(detail))
            }
        }
    }
}

fn is_windows_style_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.starts_with(b"\\\\") || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// True for Windows drive-absolute (`C:\...`, `C:/...`) or UNC (`\\...`) paths.
/// Drive-relative paths like `C:logs` return `false`.
fn is_windows_abs_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.starts_with(b"\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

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

async fn run_scan_host(pattern: &GlobPattern, cfg: &ScanConfig) -> Result<Vec<String>, HostErr> {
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
                Err(HostErr::NotFound(msg)) => {
                    if cfg.throw_on_broken {
                        return Err(HostErr::Io(format!("Broken symlink: {msg}")));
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
            .ok_or_else(|| HostErr::Io("truncated read_dir response".to_owned()))?
            as usize;
        let mut children = Vec::with_capacity(count);
        for _ in 0..count {
            let name = fs_proto::read_str(&mut cur)
                .ok_or_else(|| HostErr::Io("truncated read_dir entry".to_owned()))?;
            let kind = fs_proto::read_u8(&mut cur)
                .ok_or_else(|| HostErr::Io("truncated read_dir kind".to_owned()))?;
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
                    Err(HostErr::NotFound(msg)) => {
                        if cfg.throw_on_broken {
                            return Err(HostErr::Io(format!("Broken symlink: {msg}")));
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
                        Err(HostErr::NotFound(msg)) if was_symlink => {
                            if cfg.throw_on_broken {
                                return Err(HostErr::Io(format!("Broken symlink: {msg}")));
                            }
                            continue;
                        }
                        Err(e) => return Err(e),
                    };
                    if ancestors.iter().any(|a| a == &canon) {
                        return Err(HostErr::Io(format!(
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
