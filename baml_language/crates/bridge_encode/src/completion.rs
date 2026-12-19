use bridge_ctypes::{
    HostKey,
    baml_bridge::cffi::{HostCallCompletion, HostException, host_call_completion::Outcome},
};

use crate::{BridgeFault, Completion};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoded {
    Returned,
    Thrown,
}

impl<E> Completion<E> {
    pub fn into_wire(self, encoded: Encoded) -> Result<HostCallCompletion, E> {
        let outcome = match self {
            Completion::Wire(value) => match encoded {
                Encoded::Returned => Outcome::Returned(value),
                Encoded::Thrown => Outcome::Thrown(value),
            },
            Completion::HostError(error) => return Err(error),
            Completion::ContractViolation(error) => Outcome::ContractViolation(format!(
                "the callable's {} does not inhabit its declared type: {error}",
                match encoded {
                    Encoded::Returned => "return value",
                    Encoded::Thrown => "thrown value",
                }
            )),
            Completion::BridgeFailure(fault) => Outcome::BridgeFailure(match fault {
                BridgeFault::Value(error) => error.to_string(),
                BridgeFault::Host(_) => {
                    "the bridge could not carry the callable's value".to_string()
                }
            }),
        };
        Ok(HostCallCompletion {
            outcome: Some(outcome),
        })
    }
}

pub fn raised(
    message: String,
    class_name: String,
    language: &str,
    traceback: Option<String>,
    handle: HostKey,
) -> HostCallCompletion {
    HostCallCompletion {
        outcome: Some(Outcome::Raised(HostException {
            message,
            class_name,
            language: language.to_string(),
            traceback,
            handle: handle.get(),
        })),
    }
}

pub fn bridge_failure(message: String) -> HostCallCompletion {
    HostCallCompletion {
        outcome: Some(Outcome::BridgeFailure(message)),
    }
}
