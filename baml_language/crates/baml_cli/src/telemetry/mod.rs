pub(crate) mod anonymous_meta;
pub(crate) mod events;
pub(crate) mod post;
pub(crate) mod project_id;
pub(crate) mod queue;
pub(crate) mod storage;

pub(crate) use events::TelemetryEvent;
pub(crate) use storage::{InvocationGuard, Telemetry};

pub(crate) const TELEMETRY_URL: &str = "https://boundaryml.com/telemetry";

pub(crate) fn record_invocation(command: &str) -> InvocationGuard {
    let telemetry = Telemetry::global().clone();
    telemetry.notify_once();
    telemetry.record(TelemetryEvent::cli_invocation(command));
    InvocationGuard::new(telemetry)
}

pub(crate) fn run_flush_child() {
    // `load()`, not `global()`: the child needs no rotation timer, and
    // it must re-read the config so an opt-out that happened after the
    // events were queued is honored (backlog gets deleted, not sent).
    let telemetry = Telemetry::load();
    queue::drain(&queue::queue_dir(), !telemetry.is_enabled());
}
