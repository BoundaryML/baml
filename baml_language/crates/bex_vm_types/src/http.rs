use std::sync::Mutex;

use rustls_pki_types::{CertificateDer, PrivateKeyDer};

pub struct ServerState {
    slot: Mutex<ListenerSlot>,
}

enum ListenerSlot {
    Idle(std::net::TcpListener),
    Serving,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerUnavailable {
    Serving,
    Lost,
}

impl ServerState {
    pub fn new(listener: std::net::TcpListener) -> Self {
        Self {
            slot: Mutex::new(ListenerSlot::Idle(listener)),
        }
    }

    pub fn take_listener(&self) -> Result<std::net::TcpListener, ListenerUnavailable> {
        let mut slot = self.slot();
        match std::mem::replace(&mut *slot, ListenerSlot::Serving) {
            ListenerSlot::Idle(listener) => Ok(listener),
            ListenerSlot::Serving => Err(ListenerUnavailable::Serving),
            ListenerSlot::Lost => {
                *slot = ListenerSlot::Lost;
                Err(ListenerUnavailable::Lost)
            }
        }
    }

    pub fn return_listener(&self, listener: std::net::TcpListener) {
        let mut slot = self.slot();
        debug_assert!(
            matches!(*slot, ListenerSlot::Serving),
            "only the serve that took the listener returns it"
        );
        *slot = ListenerSlot::Idle(listener);
    }

    pub fn lose_listener(&self) {
        let mut slot = self.slot();
        debug_assert!(
            matches!(*slot, ListenerSlot::Serving),
            "only the serve that took the listener loses it"
        );
        *slot = ListenerSlot::Lost;
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, ListenerSlot> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub struct TlsKeys {
    certificates: Vec<CertificateDer<'static>>,
    private_key: PrivateKeyDer<'static>,
}

impl TlsKeys {
    pub fn new(
        certificates: Vec<CertificateDer<'static>>,
        private_key: PrivateKeyDer<'static>,
    ) -> Self {
        Self {
            certificates,
            private_key,
        }
    }

    pub fn certificates(&self) -> &[CertificateDer<'static>] {
        &self.certificates
    }

    pub fn private_key(&self) -> &PrivateKeyDer<'static> {
        &self.private_key
    }

    pub fn retained_bytes(&self) -> usize {
        self.certificates
            .iter()
            .map(|cert| cert.len())
            .sum::<usize>()
            + 8 * 1024
    }
}

#[derive(Debug)]
pub enum StreamTake {
    Whole,
    Chunks(tokio::sync::mpsc::Receiver<bytes::Bytes>),
    Taken,
}
