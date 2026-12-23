use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use crate::{GlobPattern, GlobPlatform, ScanConfig, ScanErr};

pub(crate) struct Os;

impl GlobPlatform for Os {
    async fn scan(pattern: Arc<GlobPattern>, cfg: ScanConfig) -> Result<Vec<String>, ScanErr> {
        BlockingFuture::spawn(move || run_scan(&pattern, &cfg))
            .await
            .map_err(ScanErr::Io)
    }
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
