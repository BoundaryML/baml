use std::{panic::AssertUnwindSafe, sync::Arc};

use bex_project::{
    Bex, BexArgs, BexExternalValue, EngineError, FunctionCallContext, RuntimeError,
    UnhandledSpawnError,
};
use bridge_ctypes::{
    CffiHandleTableEntry, CffiHandleTableOptions, HANDLE_TABLE, InboundOwners, TableKey,
    baml_bridge::cffi::{
        BamlOutboundError, BamlOutboundPanic, BamlOutboundResult, CallFunctionArgs,
        baml_outbound_result, call_function_args::CallTarget,
    },
    external_to_outbound,
};
use futures::future::FutureExt;
use indexmap::IndexMap;
use prost::Message;

use crate::error::BridgeError;

const GENERIC_SDK_ERROR_CLASS: &str = "baml.errors.GenericSdkError";
const INVALID_ARGUMENT_CLASS: &str = "baml.errors.InvalidArgument";
const COMPILATION_ERROR_CLASS: &str = "baml.errors.CompilationError";
const ACCESS_ERROR_CLASS: &str = "baml.errors.AccessError";
const TYPE_MISMATCH_CLASS: &str = "baml.errors.TypeMismatch";
const SDK_PANIC_CLASS: &str = "baml.panics.SdkPanic";
const EXIT_CLASS: &str = "baml.panics.Exit";

fn one_field_instance(class_name: &str, field: &str, value: BexExternalValue) -> BexExternalValue {
    let mut fields = IndexMap::new();
    fields.insert(field.to_string(), value);
    BexExternalValue::Instance {
        class_name: class_name.to_string(),
        type_args: vec![],
        fields,
    }
}

fn message_instance(class_name: &str, message: String) -> BexExternalValue {
    one_field_instance(
        class_name,
        "message",
        BexExternalValue::String(message.into()),
    )
}

fn sdk_panic_arm(
    message: String,
    options: &CffiHandleTableOptions,
) -> baml_outbound_result::Result {
    let value = message_instance(SDK_PANIC_CLASS, message.clone());
    match external_to_outbound(&value, options) {
        Ok(ob) => baml_outbound_result::Result::Panic(BamlOutboundPanic {
            value: Some(ob),
            trace: Vec::new(),
            is_exit_panic: false,
            exit_code: 0,
        }),
        Err(_) => baml_outbound_result::Result::Panic(BamlOutboundPanic {
            value: None,
            trace: vec![message],
            is_exit_panic: false,
            exit_code: 0,
        }),
    }
}

fn infra_error_arm(
    value: BexExternalValue,
    options: &CffiHandleTableOptions,
) -> baml_outbound_result::Result {
    match external_to_outbound(&value, options) {
        Ok(ob) => baml_outbound_result::Result::Error(BamlOutboundError {
            value: Some(ob),
            trace: Vec::new(),
        }),
        Err(e) => sdk_panic_arm(format!("failed to encode error value: {e}"), options),
    }
}

fn thrown_arm(
    value: BexExternalValue,
    trace: Vec<String>,
    is_panic: bool,
    options: &CffiHandleTableOptions,
) -> baml_outbound_result::Result {
    match external_to_outbound(&value, options) {
        Ok(ob) if is_panic => baml_outbound_result::Result::Panic(BamlOutboundPanic {
            value: Some(ob),
            trace,
            is_exit_panic: false,
            exit_code: 0,
        }),
        Ok(ob) => baml_outbound_result::Result::Error(BamlOutboundError {
            value: Some(ob),
            trace,
        }),
        Err(e) => sdk_panic_arm(format!("failed to encode thrown value: {e}"), options),
    }
}

pub fn result_to_outbound(
    result: Result<BexExternalValue, RuntimeError>,
    options: &CffiHandleTableOptions,
) -> BamlOutboundResult {
    let inner = match result {
        Ok(value) => match external_to_outbound(&value, options) {
            Ok(ob) => baml_outbound_result::Result::Ok(ob),
            Err(e) => sdk_panic_arm(format!("failed to encode return value: {e}"), options),
        },

        Err(RuntimeError::Engine(EngineError::Exit { code })) => {
            let value = one_field_instance(EXIT_CLASS, "code", BexExternalValue::Int(code));
            match external_to_outbound(&value, options) {
                Ok(ob) => baml_outbound_result::Result::Panic(BamlOutboundPanic {
                    value: Some(ob),
                    trace: Vec::new(),
                    is_exit_panic: true,
                    exit_code: code,
                }),
                Err(e) => sdk_panic_arm(format!("failed to encode exit value: {e}"), options),
            }
        }

        Err(RuntimeError::Engine(EngineError::UnhandledThrow {
            value,
            trace,
            is_panic,
        })) => {
            let lines = bridge_ctypes::format_traceback_lines(
                trace
                    .iter()
                    .map(|f| (f.file_path.as_str(), f.error_line, f.function_name.as_str())),
            );
            thrown_arm(*value, lines, is_panic, options)
        }

        Err(RuntimeError::Engine(EngineError::TypeMismatch { message })) => {
            infra_error_arm(message_instance(TYPE_MISMATCH_CLASS, message), options)
        }

        Err(RuntimeError::Engine(engine_err)) => sdk_panic_arm(engine_err.to_string(), options),

        Err(RuntimeError::Other(s)) => {
            infra_error_arm(message_instance(GENERIC_SDK_ERROR_CLASS, s), options)
        }
        Err(err @ RuntimeError::InvalidArgument { .. }) => infra_error_arm(
            message_instance(INVALID_ARGUMENT_CLASS, err.to_string()),
            options,
        ),
        Err(RuntimeError::Compilation { message }) => {
            infra_error_arm(message_instance(COMPILATION_ERROR_CLASS, message), options)
        }
        Err(RuntimeError::Access(inner)) => infra_error_arm(
            message_instance(ACCESS_ERROR_CLASS, inner.to_string()),
            options,
        ),
    };

    BamlOutboundResult {
        result: Some(inner),
    }
}

pub fn unhandled_spawn_error_to_outbound(error: UnhandledSpawnError) -> Vec<u8> {
    let options = CffiHandleTableOptions::for_wire();
    let trace = bridge_ctypes::format_traceback_lines(error.trace.iter().map(|frame| {
        (
            frame.file_path.as_str(),
            frame.error_line,
            frame.function_name.as_str(),
        )
    }));
    BamlOutboundResult {
        result: Some(thrown_arm(error.value, trace, error.is_panic, &options)),
    }
    .encode_to_vec()
}

pub fn error_to_outbound(err: BridgeError) -> Vec<u8> {
    let options = CffiHandleTableOptions::for_wire();
    let inner = match err {
        BridgeError::Runtime(rt) => result_to_outbound(Err(rt), &options)
            .result
            .expect("result_to_outbound always sets the result oneof"),

        err @ (BridgeError::Ctypes(_)
        | BridgeError::MissingCallTarget
        | BridgeError::FunctionHandleTypeArgs
        | BridgeError::FunctionNotFound { .. }
        | BridgeError::MissingArgument { .. }
        | BridgeError::InvalidCallId
        | BridgeError::UnknownCallAllocation(_)
        | BridgeError::InvocationProtocol(_)) => infra_error_arm(
            message_instance(INVALID_ARGUMENT_CLASS, err.to_string()),
            &options,
        ),

        err => infra_error_arm(
            message_instance(GENERIC_SDK_ERROR_CLASS, err.to_string()),
            &options,
        ),
    };

    BamlOutboundResult {
        result: Some(inner),
    }
    .encode_to_vec()
}

fn panic_message(panic_info: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic_info.downcast_ref::<&str>() {
        format!("Panic: {s}")
    } else if let Some(s) = panic_info.downcast_ref::<String>() {
        format!("Panic: {s}")
    } else {
        "Panic: unknown".to_string()
    }
}

pub fn panic_to_outbound(panic_info: &(dyn std::any::Any + Send)) -> Vec<u8> {
    let options = CffiHandleTableOptions::for_wire();
    BamlOutboundResult {
        result: Some(sdk_panic_arm(panic_message(panic_info), &options)),
    }
    .encode_to_vec()
}

pub struct InvocationRequest {
    runtime: Arc<dyn Bex>,
    _allocation: crate::call_allocation::SubmittedCall,
    target: InvocationTarget,
    args: BexArgs,
    context: FunctionCallContext,
}

impl InvocationRequest {
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn retain_stream(
        &mut self,
    ) -> Result<(bex_project::HostInvocation, u64), BridgeError> {
        let InvocationTarget::Named(name) = &self.target else {
            return Err(BridgeError::InvocationProtocol(
                "stream entry must be named".into(),
            ));
        };
        if !name.ends_with("@stream") {
            return Err(BridgeError::InvocationProtocol(
                "expected an LLM stream companion".into(),
            ));
        }
        let capture_inputs = self
            .context
            .trace_reservation
            .as_ref()
            .map(|reservation| &reservation.options)
            .or(self.context.trace_options.as_ref())
            .is_some_and(|options| options.inputs == Some(true));
        let inputs = capture_inputs.then(|| {
            bex_project::capture_callback_inputs(&BexExternalValue::Map {
                entries: self
                    .args
                    .required
                    .iter()
                    .chain(&self.args.optional)
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                key_type: bex_project::WireTy::String,
                value_type: bex_project::WireTy::Unknown,
            })
        });
        let execution = Arc::clone(&self.runtime)
            .begin_stream_invocation(name, &self.context, inputs.as_ref())
            .await?;
        self.context.inherited_state = Some(execution.inherited_state());
        self.context.trace_options = Some(bex_project::TraceOptionsData {
            mode: Some(btel_types::InvocationMode::Hidden),
            ..Default::default()
        });
        self.context.trace_reservation = None;
        let key = HANDLE_TABLE.insert(CffiHandleTableEntry::InvocationState(
            bridge_ctypes::InvocationStateHandle {
                owner: Arc::clone(&self.runtime),
                state: execution.inherited_state(),
            },
        ));
        Ok((execution, key.get()))
    }

    pub fn host_call_id(&self) -> u64 {
        self.context.host_call_id.0
    }
}

enum InvocationTarget {
    Named(String),
    Callable(bex_project::Handle),
}

pub fn decode_invocation_request(bytes: &[u8]) -> Result<InvocationRequest, BridgeError> {
    let mut request = CallFunctionArgs::default();
    let decoded = request
        .merge(bytes)
        .map_err(bridge_ctypes::CtypesError::from);
    let mut owners = InboundOwners::new(&HANDLE_TABLE);
    let kwargs_collected = owners.collect_entries(&request.kwargs);
    let type_args_collected = owners.collect_type_args(&request.type_args);
    let cancel_collected = match request.invocation.as_ref().and_then(|o| o.cancel.as_ref()) {
        Some(cancel) => owners.collect(cancel),
        None => Ok(()),
    };
    let collected = kwargs_collected
        .and(type_args_collected)
        .and(cancel_collected);
    if request.call_id == 0 {
        decoded?;
        return Err(BridgeError::InvalidCallId);
    }
    let allocation = crate::CALL_ALLOCATIONS.submit(request.call_id)?;
    decoded?;
    collected?;
    let runtime = allocation.owner().clone();
    let call = crate::invocation_protocol::decode_call(bytes)?;
    let target = call.call_target.ok_or(BridgeError::MissingCallTarget)?;
    if matches!(target, CallTarget::FunctionHandle(_)) && !call.type_args.is_empty() {
        return Err(BridgeError::FunctionHandleTypeArgs);
    }
    let type_args = owners.decode_type_args(&call.type_args)?;
    let mut builder = allocation.context_builder().with_type_args(type_args);
    let controls = call.invocation.expect("validated controls");
    builder = builder.with_host_environment(controls.host_environment);
    if let Some(deadline) = controls.deadline_ns {
        builder = builder.with_deadline_ns(deadline);
    }
    if let Some(inherited_state) = TableKey::new(controls.inherited_state) {
        let entry = HANDLE_TABLE.resolve(inherited_state).ok_or_else(|| {
            BridgeError::InvocationProtocol("inherited state is no longer live".into())
        })?;
        let CffiHandleTableEntry::InvocationState(state) = &*entry else {
            return Err(BridgeError::InvocationProtocol(
                "inherited state needs an invocation-state handle".into(),
            ));
        };
        if !Arc::ptr_eq(&runtime, &state.owner) {
            return Err(BridgeError::InvocationProtocol(
                "inherited state belongs to a different runtime".into(),
            ));
        }
        builder = builder.with_inherited_state(state.state.clone());
    }
    if let Some(cancel) = request
        .invocation
        .as_mut()
        .and_then(|options| options.cancel.take())
    {
        let value = owners.decode(cancel)?;
        builder = builder.with_cancel_values(vec![value]);
    }
    if let Some(trace) = controls.trace {
        use bridge_ctypes::baml_bridge::cffi::{
            TraceMode, trace_metadata_value::Value, trace_selection::Selection,
        };
        match trace.selection.expect("validated trace selection") {
            Selection::Reservation(key) => {
                let entry = TableKey::new(key)
                    .and_then(|key| HANDLE_TABLE.resolve(key))
                    .ok_or_else(|| {
                        BridgeError::InvocationProtocol(
                            "trace reservation is no longer live".into(),
                        )
                    })?;
                let CffiHandleTableEntry::TraceReservation(reservation) = &*entry else {
                    return Err(BridgeError::InvocationProtocol(
                        "trace reservation needs a reservation handle".into(),
                    ));
                };
                if !Arc::ptr_eq(&runtime, &reservation.owner) {
                    return Err(BridgeError::InvocationProtocol(
                        "trace reservation belongs to a different runtime".into(),
                    ));
                }
                builder = builder.with_trace_reservation(reservation.reservation.clone());
            }
            Selection::Options(options) => {
                use btel_types::context::{ContextPatch, ContextValue};
                let patch = ContextPatch {
                    distinct_id: options.distinct_id,
                    metadata: options
                        .metadata
                        .into_iter()
                        .map(|(key, value)| {
                            (
                                key,
                                match value.value.expect("validated metadata") {
                                    Value::StringValue(value) => Some(ContextValue::String(value)),
                                    Value::IntValue(value) => Some(ContextValue::Int(value)),
                                    Value::FloatValue(value) => Some(ContextValue::Float(value)),
                                    Value::BoolValue(value) => Some(ContextValue::Bool(value)),
                                    Value::Remove(_) => None,
                                },
                            )
                        })
                        .collect(),
                };
                builder = builder.with_trace_options(bex_project::TraceOptionsData {
                    mode: options.mode.map(|mode| {
                        match TraceMode::try_from(mode).expect("validated trace mode") {
                            TraceMode::Hidden => btel_types::InvocationMode::Hidden,
                            TraceMode::Timing => btel_types::InvocationMode::Timing,
                            TraceMode::Span => btel_types::InvocationMode::Span,
                            TraceMode::Unspecified => unreachable!("validated trace mode"),
                        }
                    }),
                    inputs: options.inputs,
                    output: options.output,
                    error: options.error,
                    context: (!patch.is_empty()).then(|| Arc::new(patch)),
                });
            }
        }
    }
    let context = runtime.bind_invocation_context(builder.build())?;
    let kwargs = owners.decode_entries(std::mem::take(&mut request.kwargs))?;

    let (target, args) = match target {
        CallTarget::FunctionName(name) => (InvocationTarget::Named(name), kwargs.into()),
        CallTarget::FunctionHandle(key) => {
            let entry = TableKey::new(key)
                .and_then(|key| HANDLE_TABLE.resolve(key))
                .ok_or_else(|| {
                    BridgeError::Internal("callable handle is no longer live".to_string())
                })?;
            let CffiHandleTableEntry::Adt(bridge_ctypes::TableAdt::TaggedHeapHandle {
                kind: bex_project::TaggedHeapHandleKind::Callable,
                ty: bex_project::AnnotationTy::Function { params, .. },
                heap_handle,
            }) = &*entry
            else {
                return Err(BridgeError::Internal(
                    "handle does not reference a BAML callable".to_string(),
                ));
            };
            let params = params.iter().enumerate().map(|(index, parameter)| {
                (
                    parameter
                        .name
                        .as_ref()
                        .map_or_else(|| format!("arg{index}"), ToString::to_string),
                    parameter.is_required(),
                )
            });
            let args = partition_callable_args(key, params, kwargs.into_iter().collect())?;
            (InvocationTarget::Callable(heap_handle.clone()), args)
        }
    };
    Ok(InvocationRequest {
        runtime,
        _allocation: allocation,
        target,
        args,
        context,
    })
}

pub async fn execute_invocation(call: InvocationRequest) -> Vec<u8> {
    let options = CffiHandleTableOptions::for_wire();
    let InvocationRequest {
        runtime,
        _allocation,
        target,
        args,
        context,
    } = call;

    let caught = AssertUnwindSafe(async move {
        match target {
            InvocationTarget::Named(name) => runtime.call_function(&name, args, context).await,
            InvocationTarget::Callable(handle) => {
                runtime.call_callable(handle, args, context).await
            }
        }
    })
    .catch_unwind()
    .await;

    let result = match caught {
        Ok(call_result) => result_to_outbound(call_result, &options),
        Err(panic_info) => BamlOutboundResult {
            result: Some(sdk_panic_arm(panic_message(panic_info.as_ref()), &options)),
        },
    };

    result.encode_to_vec()
}

fn partition_callable_args(
    handle_key: u64,
    params: impl IntoIterator<Item = (String, bool)>,
    mut supplied: IndexMap<String, BexExternalValue>,
) -> Result<BexArgs, BridgeError> {
    let mut required = IndexMap::new();
    let mut optional = IndexMap::new();
    for (name, is_required) in params {
        let value = supplied.shift_remove(&name);
        if !is_required {
            if let Some(value) = value {
                optional.insert(name, value);
            }
            continue;
        }
        let Some(value) = value else {
            return Err(BridgeError::MissingArgument {
                function: format!("function handle {handle_key}"),
                parameter: name,
            });
        };
        required.insert(name, value);
    }
    optional.extend(supplied);
    Ok(BexArgs { required, optional })
}

#[cfg(test)]
mod tests {
    use bex_project::{BexExternalValue, EngineError, RuntimeError};
    use bridge_ctypes::{
        CffiHandleTableOptions,
        baml_bridge::cffi::{BamlOutboundResult, baml_outbound_result, baml_outbound_value},
    };
    use indexmap::IndexMap;
    use prost::Message;

    use super::{error_to_outbound, partition_callable_args, result_to_outbound};
    use crate::BridgeError;

    #[test]
    fn user_defined_panic_encodes_as_outbound_panic_preserving_name_and_fields() {
        let mut fields = IndexMap::new();
        fields.insert("code".to_string(), BexExternalValue::Int(503));
        fields.insert(
            "reason".to_string(),
            BexExternalValue::String("invariant violated".into()),
        );
        let err = RuntimeError::Engine(EngineError::UnhandledThrow {
            value: Box::new(BexExternalValue::Instance {
                class_name: "app.InvariantViolation".to_string(),
                type_args: vec![],
                fields,
            }),
            trace: Vec::new(),
            is_panic: true,
        });
        let envelope = result_to_outbound(Err(err), &CffiHandleTableOptions::for_wire());
        let Some(baml_outbound_result::Result::Panic(panic)) = envelope.result else {
            panic!(
                "expected Panic arm for user-defined panic class, got {:?}",
                envelope.result
            );
        };
        assert!(!panic.is_exit_panic);
        let Some(baml_outbound_value::Value::ClassValue(class)) = panic.value.and_then(|v| v.value)
        else {
            panic!("expected ClassValue payload");
        };
        assert_eq!(class.name, "app.InvariantViolation");
        let code = class
            .fields
            .iter()
            .find(|f| f.key == "code")
            .and_then(|f| f.value.as_ref())
            .and_then(|v| v.value.as_ref());
        assert!(matches!(
            code,
            Some(baml_outbound_value::Value::IntValue(503))
        ));
    }

    #[test]
    fn user_defined_non_panic_error_encodes_as_outbound_error() {
        let mut fields = IndexMap::new();
        fields.insert("code".to_string(), BexExternalValue::Int(404));
        let err = RuntimeError::Engine(EngineError::UnhandledThrow {
            value: Box::new(BexExternalValue::Instance {
                class_name: "app.NotFound".to_string(),
                type_args: vec![],
                fields,
            }),
            trace: Vec::new(),
            is_panic: false,
        });
        let envelope = result_to_outbound(Err(err), &CffiHandleTableOptions::for_wire());
        let Some(baml_outbound_result::Result::Error(error)) = envelope.result else {
            panic!(
                "expected Error arm for non-panic error class, got {:?}",
                envelope.result
            );
        };
        let Some(baml_outbound_value::Value::ClassValue(class)) = error.value.and_then(|v| v.value)
        else {
            panic!("expected ClassValue payload");
        };
        assert_eq!(class.name, "app.NotFound");
    }

    #[test]
    fn engine_exit_encodes_as_exit_panic() {
        let err = RuntimeError::Engine(EngineError::Exit { code: 42 });
        let envelope = result_to_outbound(Err(err), &CffiHandleTableOptions::for_wire());
        let Some(baml_outbound_result::Result::Panic(panic)) = envelope.result else {
            panic!("expected Panic arm for Exit, got {:?}", envelope.result);
        };
        assert!(panic.is_exit_panic);
        assert_eq!(panic.exit_code, 42);
    }

    #[test]
    fn function_handle_type_args_are_classified_as_invalid_argument() {
        let encoded = error_to_outbound(BridgeError::FunctionHandleTypeArgs);
        let envelope = BamlOutboundResult::decode(encoded.as_slice()).unwrap();
        let Some(baml_outbound_result::Result::Error(error)) = envelope.result else {
            panic!("expected an error envelope");
        };
        let Some(baml_outbound_value::Value::ClassValue(class)) =
            error.value.and_then(|value| value.value)
        else {
            panic!("expected a structured error class");
        };
        assert_eq!(class.name, "baml.errors.InvalidArgument");
    }

    #[test]
    fn callable_missing_required_argument_is_classified_as_invalid_argument() {
        let Err(err) =
            partition_callable_args(42, [("required_value".to_string(), true)], IndexMap::new())
        else {
            panic!("omitting a required callable argument must fail");
        };
        let encoded = error_to_outbound(err);
        let envelope = BamlOutboundResult::decode(encoded.as_slice()).unwrap();
        let Some(baml_outbound_result::Result::Error(error)) = envelope.result else {
            panic!("expected an error envelope");
        };
        let Some(baml_outbound_value::Value::ClassValue(class)) =
            error.value.and_then(|value| value.value)
        else {
            panic!("expected a structured error class");
        };
        assert_eq!(class.name, "baml.errors.InvalidArgument");
        let message = class
            .fields
            .iter()
            .find(|field| field.key == "message")
            .and_then(|field| field.value.as_ref())
            .and_then(|value| value.value.as_ref());
        assert!(
            matches!(
                message,
                Some(baml_outbound_value::Value::StringValue(message))
                    if message.contains("required_value")
            ),
            "missing-argument envelope should name the omitted callable parameter"
        );
    }
}
