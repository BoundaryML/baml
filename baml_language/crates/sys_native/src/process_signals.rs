//! Per-child forwarding driven by the executable host's signal dispatcher.

use sys_ops::io::VmBamlError;
use sys_types::process_signals::ForwardingGuard;

pub(crate) struct ForwardSignals {
    _guard: ForwardingGuard,
    receiver: tokio::sync::mpsc::UnboundedReceiver<i32>,
}

impl ForwardSignals {
    pub(crate) fn new(enabled: bool, detached: bool) -> Result<Option<Self>, VmBamlError> {
        if !enabled {
            return Ok(None);
        }
        if cfg!(windows) && detached {
            return Err(VmBamlError::InvalidArgument {
                message: "Signal forwarding requires an attached Windows console child".into(),
            });
        }
        let (guard, receiver) = ForwardingGuard::subscribe().ok_or_else(|| VmBamlError::InvalidArgument {
            message: "Signal forwarding requires an executable host with a signal dispatcher (baml run or a packed executable)".into(),
        })?;
        Ok(Some(Self {
            _guard: guard,
            receiver,
        }))
    }

    /// With no forwarding registration, this branch stays pending forever.
    pub(crate) async fn recv(forwarding: &mut Option<Self>) -> i32 {
        match forwarding {
            Some(forwarding) => forwarding
                .receiver
                .recv()
                .await
                .expect("signal forwarding registration owns a sender"),
            None => std::future::pending().await,
        }
    }
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "kill and getpgid use a live, unreaped child's PID"
)]
pub(crate) fn forward(child: &tokio::process::Child, signal: i32) {
    use std::io::IsTerminal as _;

    let Some(pid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) else {
        return;
    };
    // The terminal already delivers SIGINT to the foreground group. Follow
    // uv's stdin-TTY heuristic so a child's graceful shutdown isn't escalated
    // by delivering the same Ctrl-C twice. Detached children still need it.
    // SAFETY: getpgrp/getpgid only query process groups; pid is the live child.
    if signal == libc::SIGINT
        && std::io::stdin().is_terminal()
        && unsafe { libc::getpgid(pid) == libc::getpgrp() }
    {
        return;
    }
    // SAFETY: the reaper has not waited on this child yet, so its PID cannot
    // have been reused. The signal came from the executable host dispatcher.
    if unsafe { libc::kill(pid, signal) } == -1 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            tracing::warn!(%error, pid, signal, "Failed to forward signal to child");
        }
    }
}

#[cfg(windows)]
pub(crate) fn forward(_child: &tokio::process::Child, _signal: i32) {
    // Windows broadcasts console Ctrl-C/Break to attached children already.
    // The host only needs to stay alive until the child has handled the event.
}
