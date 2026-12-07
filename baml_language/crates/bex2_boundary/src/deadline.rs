//! Deadlines (`timeout_ms`): one timer thread that cancels a call with
//! cause `TimedOut` (`engine::CallCtl::cancel(engine, CAUSE_TIMED_OUT)`).
//!
//! **Seam.** Track B owns this file. The old `deadline.rs` (2d7a79548e)
//! ports unchanged except that it fires `CallCtl` instead of a raw cancel
//! token. Phase 0 ignores `timeout_ms`.

use std::{sync::Arc, time::Duration};

use crate::engine::{CallCtl, Engine};

pub struct DeadlineTimer {
    _private: (),
}

impl DeadlineTimer {
    pub fn new(_engine: &Arc<Engine>) -> Arc<Self> {
        Arc::new(Self { _private: () })
    }

    /// Cancels `ctl` with cause timed-out `after` from now, unless the call
    /// finished first.
    pub fn arm(&self, _ctl: &Arc<CallCtl>, _after: Duration) -> Result<(), String> {
        Err("deadlines are not in the phase 0 skeleton".to_string())
    }

    /// Calls whose deadline is armed (`baml_lib_stats` "deadlines").
    pub fn armed(&self) -> usize {
        0
    }

    pub fn shutdown(&self) {}
}
