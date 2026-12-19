use std::sync::Arc;

use bex_project::{
    HostDefinition, HostInvocation, RustDataArc as _, TraceControl, TraceOptionsData,
};
use bridge_ctypes::{CffiHandleTableEntry, HANDLE_TABLE, InvocationStateHandle, TableKey};

use crate::BridgeError;

fn invalid(message: &str) -> BridgeError {
    BridgeError::InvocationProtocol(message.into())
}

pub fn options(key: u64) -> Result<TraceOptionsData, BridgeError> {
    let Some(key) = TableKey::new(key) else {
        return Ok(TraceOptionsData {
            output: Some(true),
            error: Some(true),
            ..Default::default()
        });
    };
    let runtime = crate::get_runtime()?;
    match crate::control_projection::trace_control(&*runtime, key.get(), "host trace options")? {
        TraceControl::Options(options) => Ok(TraceOptionsData::clone(&options)),
        TraceControl::Reservation(_) => Err(invalid(
            "instrument accepts generated trace.Options only; reservations are unsupported",
        )),
    }
}

pub fn begin(
    definition: &HostDefinition,
    inherited_key: u64,
    trace_options: &TraceOptionsData,
    caller: &bex_project::HostCallSite,
    inputs: Option<&bex_project::HostCapture>,
) -> Result<(HostInvocation, u64), BridgeError> {
    let owner = crate::get_runtime()?;
    let inherited = match TableKey::new(inherited_key) {
        None => None,
        Some(inherited_key) => {
            let entry = HANDLE_TABLE
                .resolve(inherited_key)
                .ok_or_else(|| invalid("host context is no longer live"))?;
            let CffiHandleTableEntry::InvocationState(state) = &*entry else {
                return Err(invalid("expected an invocation-state handle"));
            };
            if !Arc::ptr_eq(&owner, &state.owner) {
                return Err(invalid("host context belongs to a different runtime"));
            }
            Some(state.state.clone())
        }
    };
    let execution = Arc::clone(&owner).begin_host_invocation(
        definition,
        inherited.as_ref(),
        trace_options,
        caller,
        inputs,
    )?;
    let key = HANDLE_TABLE.insert(CffiHandleTableEntry::InvocationState(
        InvocationStateHandle {
            owner,
            state: execution.inherited_state(),
        },
    ));
    Ok((execution, key.get()))
}

pub fn define_marker(
    definition: HostDefinition,
    options_key: u64,
) -> Result<Arc<bex_project::HostMarker>, BridgeError> {
    Ok(Arc::new(bex_project::HostMarker {
        definition,
        options: options(options_key)?,
    }))
}

pub fn registration_marker(
    marker: Option<&Arc<bex_project::HostMarker>>,
    language: &str,
) -> Arc<bex_project::HostMarker> {
    marker.map_or_else(
        || {
            Arc::new(bex_project::HostMarker {
                definition: HostDefinition {
                    language: language.into(),
                    module: "<host>".into(),
                    qualified_name: "<unmarked-callback>".into(),
                    source_file: "<native>".into(),
                    definition_line: 0,
                    wrapper_line: 0,
                    display_name: "<callback>".into(),
                },
                options: TraceOptionsData::default(),
            })
        },
        Arc::clone,
    )
}

pub fn callback(call_id: u32) -> Option<Arc<bex_project::CallbackHostInvocation>> {
    let capture = sys_native::host_dispatch::execution_capture(call_id)?;
    capture
        .downcast_payload::<bex_project::InvocationCapture>()
        .ok()?
        .host
        .clone()
}

pub fn cancel_token(execution: &HostInvocation) -> Result<Vec<u8>, BridgeError> {
    use prost::Message as _;

    let token = execution
        .cancel_token()
        .map_err(bex_project::RuntimeError::from)?;
    Ok(bridge_ctypes::external_to_outbound(
        &token,
        &bridge_ctypes::CffiHandleTableOptions::for_wire(),
    )?
    .encode_to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_instrumentation_requests_outputs_and_errors_but_not_inputs() {
        let resolved = options(0).unwrap();
        assert_eq!(resolved.inputs, None);
        assert_eq!(resolved.output, Some(true));
        assert_eq!(resolved.error, Some(true));
    }
}
