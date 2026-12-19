use std::sync::Arc;

use bex_resource_types::HostValueArc;

use crate::BexExternalValue;

#[derive(Debug, Clone, PartialEq)]
pub struct HostException {
    pub message: String,
    pub class_name: String,
    pub language: String,
    pub traceback: Option<String>,
    pub handle: Arc<HostValueArc>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostOutcome {
    Thrown(Box<BexExternalValue>),
    Raised(Box<HostException>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostCallCompletion {
    Returned(Box<BexExternalValue>),
    Host(HostOutcome),
    ContractViolation(String),
    BridgeFailure(String),
}
