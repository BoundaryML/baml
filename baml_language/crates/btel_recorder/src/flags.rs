use btel_core::recording::CompletionFlags;
use btel_types::InvocationOutcome;

use crate::proto;

pub(crate) const fn outcome(value: InvocationOutcome) -> proto::InvocationOutcome {
    match value {
        InvocationOutcome::Ok => proto::InvocationOutcome::Ok,
        InvocationOutcome::Errored | InvocationOutcome::Panicked => {
            proto::InvocationOutcome::Errored
        }
        InvocationOutcome::Cancelled => proto::InvocationOutcome::Cancelled,
    }
}

pub(crate) const fn completed(
    outcome: proto::InvocationOutcome,
    requires_announcement: bool,
) -> u32 {
    match CompletionFlags::completed(outcome, requires_announcement, false) {
        Some(flags) => flags.bits(),
        None => panic!("a completion has an outcome"),
    }
}
