//! Native implementations for `namespace baml.host`: a host's own value.

use bex_vm_types::{PayloadState, payload, types::Value};

use super::{PackageBamlImpl, view};
use crate::BexVm;

/// The host's reference behind a `baml.host.Value`.
type HostState = <payload::baml::host::Value as PayloadState>::Target;

impl super::BamlNamespaceHost for PackageBamlImpl {}
impl super::BamlNamespaceHostBaml for PackageBamlImpl {}
impl super::BamlNamespaceHostBamlOps for PackageBamlImpl {}

impl super::BamlClassHostBamlOpsEquals_for_Value for PackageBamlImpl {
    /// The same host value: every arrival of one host registration shares its
    /// state.
    fn eq(vm: &BexVm, value: &view::host::Value<'_>, other: &Value) -> bool {
        std::ptr::eq(
            value.payload(),
            std::sync::Arc::as_ptr(&vm.equals_other::<HostState>(*other)),
        )
    }
}
