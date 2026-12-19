pub(crate) use std::sync::TryLockError;
#[cfg(not(baml_loom))]
pub(crate) use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    thread,
};

#[cfg(baml_loom)]
pub(crate) use loom::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    thread,
};

#[inline]
pub(crate) fn spin() {
    #[cfg(not(baml_loom))]
    std::hint::spin_loop();
    #[cfg(baml_loom)]
    thread::yield_now();
}

#[derive(Debug)]
pub struct Wait {
    #[cfg(not(baml_loom))]
    started: web_time::Instant,
    probes: usize,
}

impl Wait {
    #[inline]
    pub fn begin() -> Self {
        Self {
            #[cfg(not(baml_loom))]
            started: web_time::Instant::now(),
            probes: 0,
        }
    }

    #[inline]
    pub fn past(&self, threshold: std::time::Duration) -> bool {
        #[cfg(not(baml_loom))]
        {
            self.started.elapsed() >= threshold
        }
        #[cfg(baml_loom)]
        {
            let _ = threshold;
            self.probes >= btel_settings::overage::MODEL_PROBES
        }
    }

    #[inline]
    pub fn pause(&mut self) {
        let probe = self.probes;
        self.probes = probe.saturating_add(1);
        #[cfg(all(not(baml_loom), not(target_arch = "wasm32")))]
        {
            if probe < btel_settings::overage::SPIN_PROBES {
                std::hint::spin_loop();
            } else if probe < btel_settings::overage::YIELD_PROBES {
                thread::yield_now();
            } else {
                thread::sleep(btel_settings::overage::SLEEP_PROBE_DURATION);
            }
        }
        #[cfg(all(not(baml_loom), target_arch = "wasm32"))]
        std::hint::spin_loop();
        #[cfg(baml_loom)]
        thread::yield_now();
    }
}

pub(crate) use btel_settings::layout::Padded;
