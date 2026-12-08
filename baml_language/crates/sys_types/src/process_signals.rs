//! Coordinate the CLI/pack host's signal handling with opted-in children.
//!
//! A single host dispatcher routes each OS event before deciding whether to
//! cancel BAML. Independent OS listeners would race a fast-exiting child and
//! could both forward a signal and cancel the root call for the same event.

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// A host termination event with the origin needed to avoid duplicating a
/// terminal's delivery to the foreground process group. Embedders should set
/// `from_kernel` only when confirmed by OS signal metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub number: i32,
    pub from_kernel: bool,
}

static HOSTS: AtomicUsize = AtomicUsize::new(0);
static FORWARDERS: Mutex<Vec<UnboundedSender<Signal>>> = Mutex::new(Vec::new());

/// Called after the executable host has installed its OS signal listeners.
/// Embedders must route their own signal events through [`forward`].
pub fn host_installed() -> HostSignals {
    HOSTS.fetch_add(1, Ordering::AcqRel);
    HostSignals(())
}

/// Keep support advertised only while the executable's dispatcher is alive.
#[must_use = "keep the guard alive for the signal dispatcher's lifetime"]
pub struct HostSignals(());

impl Drop for HostSignals {
    fn drop(&mut self) {
        HOSTS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// An opted-in child's registration, owned by its OS reaper rather than its
/// BAML handle. Dropping it restores the host's ordinary termination policy.
#[must_use = "keep the registration alive until the child exits"]
pub struct ForwardingGuard(UnboundedSender<Signal>);

impl ForwardingGuard {
    /// Subscribe to the executable host's termination signals. Returns `None`
    /// when the embedding host has not installed a signal dispatcher.
    pub fn subscribe() -> Option<(Self, UnboundedReceiver<Signal>)> {
        if HOSTS.load(Ordering::Acquire) == 0 {
            return None;
        }
        let (tx, rx) = unbounded_channel();
        FORWARDERS
            .lock()
            .expect("signal forwarding lock poisoned")
            .push(tx.clone());
        Some((Self(tx), rx))
    }
}

impl Drop for ForwardingGuard {
    fn drop(&mut self) {
        FORWARDERS
            .lock()
            .expect("signal forwarding lock poisoned")
            .retain(|tx| !tx.same_channel(&self.0));
    }
}

/// Deliver one signal to every opted-in child. `true` means the host should
/// keep waiting for their exit statuses instead of cancelling the root call.
pub fn forward(signal: Signal) -> bool {
    let mut delivered = false;
    FORWARDERS
        .lock()
        .expect("signal forwarding lock poisoned")
        .retain(|tx| {
            let live = tx.send(signal).is_ok();
            delivered |= live;
            live
        });
    delivered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn forwarding_fans_out_and_releases_closed_children() {
        assert!(ForwardingGuard::subscribe().is_none());
        let host = host_installed();
        let (first, mut first_rx) = ForwardingGuard::subscribe().unwrap();
        let (second, mut second_rx) = ForwardingGuard::subscribe().unwrap();
        let term = Signal {
            number: 15,
            from_kernel: false,
        };
        let interrupt = Signal {
            number: 2,
            from_kernel: false,
        };
        assert!(forward(term));
        assert_eq!(first_rx.recv().await, Some(term));
        assert_eq!(second_rx.recv().await, Some(term));
        drop(first);
        assert_eq!(first_rx.recv().await, None);
        assert!(forward(interrupt));
        assert_eq!(second_rx.recv().await, Some(interrupt));
        // A stopped monitor must not swallow the host's next signal, even if
        // its guard hasn't been dropped yet.
        drop(second_rx);
        assert!(!forward(term));
        drop(second);
        drop(host);
        assert!(ForwardingGuard::subscribe().is_none());
    }
}
