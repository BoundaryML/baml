use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub number: i32,
    pub from_kernel: bool,
}

static HOSTS: AtomicUsize = AtomicUsize::new(0);
static FORWARDERS: Mutex<Vec<UnboundedSender<Signal>>> = Mutex::new(Vec::new());

pub fn host_installed() -> HostSignals {
    HOSTS.fetch_add(1, Ordering::AcqRel);
    HostSignals(())
}

#[must_use = "keep the guard alive for the signal dispatcher's lifetime"]
pub struct HostSignals(());

impl Drop for HostSignals {
    fn drop(&mut self) {
        HOSTS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[must_use = "keep the registration alive until the child exits"]
pub struct ForwardingGuard(UnboundedSender<Signal>);

impl ForwardingGuard {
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
        drop(second_rx);
        assert!(!forward(term));
        drop(second);
        drop(host);
        assert!(ForwardingGuard::subscribe().is_none());
    }
}
