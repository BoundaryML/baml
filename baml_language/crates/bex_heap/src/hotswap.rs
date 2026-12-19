use std::sync::Mutex;

use bex_vm_types::{HeapPtr, Object};

use crate::{BexHeap, HeapGuard};

#[derive(Clone, Copy)]
struct Installed {
    target: HeapPtr,
    replacement: HeapPtr,
}

#[derive(Clone, Copy)]
struct Pending {
    target: HeapPtr,
    replacement: Option<HeapPtr>,
}

#[derive(Default)]
struct Entries {
    installed: Vec<Installed>,
    pending: Vec<Pending>,
    clients: Option<HeapPtr>,
    pending_clients: Option<Option<HeapPtr>>,
}

#[derive(Default)]
pub(crate) struct HotswapTable(Mutex<Entries>);

impl HotswapTable {
    fn entries(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn redirect_of(target: HeapPtr) -> &'static bex_vm_types::types::HotswapRedirect {
    match unsafe { target.get() } {
        Object::Function(function) => &function.hotswap_redirect,
        other => unreachable!("a hot swap target is a function, found {other:?}"),
    }
}

impl BexHeap {
    pub fn hotswap_request(&self, target: HeapPtr, replacement: Option<HeapPtr>) {
        self.hotswap.entries().pending.push(Pending {
            target,
            replacement,
        });
    }

    pub fn hotswap_enable(&self) {
        self.hotswap_on
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn hotswap_on(&self) -> bool {
        self.hotswap_on.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn hotswap_clients(&self) -> Option<HeapPtr> {
        self.hotswap.entries().clients
    }

    pub fn hotswap_request_clients(&self, patch: Option<HeapPtr>) {
        self.hotswap.entries().pending_clients = Some(patch);
    }

    pub fn hotswap_cancel_pending(&self) {
        let mut entries = self.hotswap.entries();
        entries.pending.clear();
        entries.pending_clients = None;
    }

    pub fn hotswap_swapped(&self) -> Vec<HeapPtr> {
        let entries = self.hotswap.entries();
        let mut swapped: Vec<HeapPtr> =
            entries.installed.iter().map(|entry| entry.target).collect();
        for entry in &entries.pending {
            if !swapped.contains(&entry.target) {
                swapped.push(entry.target);
            }
        }
        swapped
    }

    pub fn hotswap_apply_pending(&self, _parked: &HeapGuard<'_>) {
        let mut entries = self.hotswap.entries();
        if let Some(clients) = entries.pending_clients.take() {
            entries.clients = clients;
        }
        let pending = std::mem::take(&mut entries.pending);
        for Pending {
            target,
            replacement,
        } in pending
        {
            entries.installed.retain(|entry| entry.target != target);
            if let Some(replacement) = replacement {
                entries.installed.push(Installed {
                    target,
                    replacement,
                });
            }
            redirect_of(target).set(replacement);
        }
    }

    pub fn hotswap_roots(&self) -> Vec<HeapPtr> {
        let entries = self.hotswap.entries();
        let installed = entries
            .installed
            .iter()
            .flat_map(|entry| [entry.target, entry.replacement]);
        let pending = entries
            .pending
            .iter()
            .flat_map(|entry| std::iter::once(entry.target).chain(entry.replacement));
        installed
            .chain(pending)
            .chain(entries.clients)
            .chain(entries.pending_clients.flatten())
            .filter(|ptr| !self.is_compile_time_ptr(*ptr))
            .collect()
    }

    pub fn hotswap_forward(&self, _parked: &HeapGuard<'_>, forwarding: &crate::Forwarding<'_>) {
        let forward = |ptr: HeapPtr| forwarding.get(ptr).unwrap_or(ptr);
        let mut entries = self.hotswap.entries();
        let entries = &mut *entries;
        entries.clients = entries.clients.map(forward);
        entries.pending_clients = entries.pending_clients.map(|clients| clients.map(forward));
        for entry in &mut entries.pending {
            entry.target = forward(entry.target);
            entry.replacement = entry.replacement.map(forward);
        }
        for entry in &mut entries.installed {
            entry.target = forward(entry.target);
            entry.replacement = forward(entry.replacement);
            redirect_of(entry.target).set(Some(entry.replacement));
        }
    }
}
