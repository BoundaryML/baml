//! The stand-in for OS threads in stackless builds, which have one thread.
use std::sync::Arc;

/// The one thread of a stackless build. Tasks pinned to it use the normal run queue.
pub struct OsThreadHandle(());

impl OsThreadHandle {
    #[inline]
    #[allow(clippy::unused_self)]
    pub fn is_current(&self) -> bool {
        true
    }
}

/// Always `Some`: the host's thread is the main thread.
pub fn main_thread() -> Option<Arc<OsThreadHandle>> {
    let main = super::MAIN_THREAD.get_or_init(|| Arc::new(OsThreadHandle(())));
    Some(Arc::clone(main))
}

#[allow(clippy::unnecessary_wraps)]
pub(super) fn spawn(
    _name: Option<&str>,
    _stack_size: Option<usize>,
) -> std::io::Result<Arc<OsThreadHandle>> {
    Ok(main_thread().expect("a stackless build always has a main thread"))
}
