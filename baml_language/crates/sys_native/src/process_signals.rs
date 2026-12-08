//! Per-child forwarding driven by the executable host's signal dispatcher.

use sys_ops::io::VmBamlError;
use sys_types::process_signals::{ForwardingGuard, Signal};

pub(crate) struct ForwardSignals {
    _guard: ForwardingGuard,
    receiver: tokio::sync::mpsc::UnboundedReceiver<Signal>,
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
    pub(crate) async fn recv(forwarding: &mut Option<Self>) -> Signal {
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
    reason = "kill, getpgid, getpgrp, getsid, and getpid query or signal a live, unreaped child"
)]
pub(crate) fn forward(child: &tokio::process::Child, signal: Signal) {
    let Some(pid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) else {
        return;
    };
    // Only kernel-generated signals can already have been broadcast to the
    // foreground process group. Process-directed signals (e.g. kill(pid, ...))
    // must always be forwarded.
    // SAFETY: getpgid/getpgrp/getsid/getpid only query process metadata; pid is
    // the live, unreaped child.
    if signal.from_kernel && unsafe { libc::getpgid(pid) == libc::getpgrp() } {
        // Terminal Ctrl-C delivers SIGINT to the entire foreground process group.
        if signal.number == libc::SIGINT {
            return;
        }
        // Session-leader exit delivers SIGHUP to the foreground process group.
        // PTY hangup sends SIGHUP only to the session leader, so a host that is
        // the session leader must still forward it to its child.
        if signal.number == libc::SIGHUP && unsafe { libc::getsid(0) != libc::getpid() } {
            return;
        }
    }
    // SAFETY: the reaper has not waited on this child yet, so its PID cannot
    // have been reused. The signal came from the executable host dispatcher.
    if unsafe { libc::kill(pid, signal.number) } == -1 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            tracing::warn!(%error, pid, signal = signal.number, "Failed to forward signal to child");
        }
    }
}

#[cfg(windows)]
pub(crate) fn forward(_child: &tokio::process::Child, _signal: Signal) {
    // Windows broadcasts console Ctrl-C/Break to attached children already.
    // The host only needs to stay alive until the child has handled the event.
}
