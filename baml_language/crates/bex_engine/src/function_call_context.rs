use bex_events::ids::BoundaryId;
use indexmap::IndexMap;
use sys_types::{CallId, CancellationToken};

use crate::{
    invocation::{InvocationClock, InvocationDeadline},
    logger::TraceLogger,
    thread::TaskCancel,
};

#[derive(Clone)]
pub struct InheritedInvocationState {
    pub(crate) engine_id: bex_events::ids::EngineId,
    pub(crate) cancellation: TaskCancel,
    pub(crate) context: btel_types::context::Context,
    pub(crate) ancestry: Option<bex_vm::telemetry::ThreadSpawnContext>,
    pub(crate) host_environment: u64,
    pub(crate) hook_suppression: bool,
    pub(crate) finalizer_id: u64,
}

impl InheritedInvocationState {
    pub fn trace_context(&self) -> &btel_types::context::Context {
        &self.context
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn cancel_token_state(&self) -> bex_vm_types::cancellation::CancelTokenState {
        bex_vm_types::cancellation::CancelTokenState::new(
            self.cancellation.own().clone(),
            vec![bex_vm_types::cancellation::CancellationSource::Observer(
                std::sync::Arc::new(self.cancellation.clone()),
            )],
        )
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    pub async fn cancelled(&self) {
        self.cancellation.cancelled().await;
    }
}

#[derive(Clone)]
pub struct InvocationCapture {
    pub runtime: std::sync::Arc<crate::BexEngine>,
    pub state: InheritedInvocationState,
    pub cancel: Option<bex_external_types::BexExternalValue>,
    #[cfg(not(target_arch = "wasm32"))]
    pub host: Option<std::sync::Arc<crate::host_instrumentation::CallbackHostInvocation>>,
}

impl bex_vm_types::BexRustData for InvocationCapture {
    fn measure(&self, _: &mut bex_vm_types::Meter) {
    }
}

impl InvocationCapture {
    pub fn host_environment(&self) -> u64 {
        self.state.host_environment
    }
    pub fn deadline_ns(&self) -> Option<u64> {
        self.state
            .cancellation
            .deadline()
            .and_then(|deadline| self.runtime.invocation_deadline_ns(deadline))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundaryContext {
    pub boundary_id: BoundaryId,
    pub storage_context: BoundaryStorageContext,
}

impl BoundaryContext {
    #[must_use]
    pub fn new(boundary_id: BoundaryId) -> Self {
        Self {
            boundary_id,
            storage_context: BoundaryStorageContext::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoundaryStorageContext {
    _private: (),
}

pub struct FunctionCallContext {
    pub host_call_id: CallId,
    pub boundary: BoundaryContext,
    pub logger: TraceLogger,
    pub cancel: CancellationToken,
    pub cancel_tokens: Vec<bex_external_types::BexExternalValue>,
    pub inherited_state: Option<InheritedInvocationState>,
    pub trace_options: Option<bex_vm_types::trace::TraceOptionsData>,
    pub trace_reservation: Option<std::sync::Arc<bex_vm_types::trace::ReservedSpanData>>,
    pub host_environment: u64,
    pub(crate) finalizer_id: u64,
    pub(crate) timeout: Option<std::time::Duration>,
    pub(crate) deadline_ns: Option<u64>,
    pub(crate) deadline: Option<InvocationDeadline>,
    pub(crate) bound_runtime: Option<bex_events::ids::EngineId>,
    pub type_args: IndexMap<String, bex_external_types::WireTy>,
}

pub struct FunctionCallContextBuilder {
    host_call_id: CallId,
    boundary: BoundaryContext,
    logger: TraceLogger,
    cancel: Option<CancellationToken>,
    cancel_tokens: Vec<bex_external_types::BexExternalValue>,
    inherited_state: Option<InheritedInvocationState>,
    trace_options: Option<bex_vm_types::trace::TraceOptionsData>,
    trace_reservation: Option<std::sync::Arc<bex_vm_types::trace::ReservedSpanData>>,
    host_environment: u64,
    timeout: Option<std::time::Duration>,
    deadline_ns: Option<u64>,
    type_args: Option<IndexMap<String, bex_external_types::WireTy>>,
}

impl FunctionCallContextBuilder {
    pub fn new(host_call_id: CallId) -> Self {
        let boundary = BoundaryContext::new(BoundaryId::new_random());
        Self {
            host_call_id,
            boundary,
            logger: TraceLogger::disabled(),
            cancel: None,
            cancel_tokens: Vec::new(),
            inherited_state: None,
            trace_options: None,
            trace_reservation: None,
            host_environment: 0,
            timeout: None,
            deadline_ns: None,
            type_args: None,
        }
    }

    #[must_use]
    pub fn build(self) -> FunctionCallContext {
        FunctionCallContext {
            host_call_id: self.host_call_id,
            boundary: self.boundary,
            logger: self.logger,
            cancel: self.cancel.unwrap_or_default(),
            cancel_tokens: self.cancel_tokens,
            inherited_state: self.inherited_state,
            trace_options: self.trace_options,
            trace_reservation: self.trace_reservation,
            host_environment: self.host_environment,
            finalizer_id: 0,
            timeout: self.timeout,
            deadline_ns: self.deadline_ns,
            deadline: None,
            bound_runtime: None,
            type_args: self.type_args.unwrap_or_default(),
        }
    }

    #[must_use]
    pub fn with_boundary_id(mut self, boundary_id: BoundaryId) -> Self {
        self.boundary.boundary_id = boundary_id;
        self
    }

    #[must_use]
    pub fn with_logger(mut self, logger: TraceLogger) -> Self {
        self.logger = logger;
        self
    }

    #[must_use]
    pub fn with_type_args(
        mut self,
        type_args: IndexMap<String, bex_external_types::WireTy>,
    ) -> Self {
        self.type_args = Some(type_args);
        self
    }

    #[must_use]
    pub fn with_cancel_token(mut self, cancel: CancellationToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    #[must_use]
    pub fn with_cancel_tokens(mut self, tokens: Vec<bex_external_types::Handle>) -> Self {
        self.cancel_tokens = tokens
            .into_iter()
            .map(bex_external_types::BexExternalValue::Handle)
            .collect();
        self
    }

    #[must_use]
    pub fn with_cancel_values(mut self, tokens: Vec<bex_external_types::BexExternalValue>) -> Self {
        self.cancel_tokens = tokens;
        self
    }

    #[must_use]
    pub fn with_inherited_state(mut self, state: InheritedInvocationState) -> Self {
        self.inherited_state = Some(state);
        self
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    #[must_use]
    pub fn with_deadline_ns(mut self, deadline_ns: u64) -> Self {
        self.deadline_ns = Some(deadline_ns);
        self
    }

    #[must_use]
    pub fn with_trace_options(mut self, options: bex_vm_types::trace::TraceOptionsData) -> Self {
        self.trace_options = Some(options);
        self.trace_reservation = None;
        self
    }

    #[must_use]
    pub fn with_trace_reservation(
        mut self,
        reservation: std::sync::Arc<bex_vm_types::trace::ReservedSpanData>,
    ) -> Self {
        self.trace_reservation = Some(reservation);
        self.trace_options = None;
        self
    }

    #[must_use]
    pub fn with_host_environment(mut self, environment: u64) -> Self {
        self.host_environment = environment;
        self
    }
}

impl FunctionCallContext {
    pub(crate) fn bind_timeout(
        &mut self,
        runtime: bex_events::ids::EngineId,
        clock: InvocationClock,
    ) -> Result<(), crate::EngineError> {
        if self.bound_runtime.is_some_and(|owner| owner != runtime)
            || self
                .inherited_state
                .as_ref()
                .is_some_and(|state| state.engine_id != runtime)
        {
            return Err(crate::EngineError::TypeMismatch {
                message: "invocation context belongs to a different runtime".into(),
            });
        }
        self.bound_runtime = Some(runtime);
        if let Some(timeout) = self.timeout.take() {
            self.deadline = Some(InvocationDeadline::after(timeout)?);
        }
        if let Some(deadline_ns) = self.deadline_ns.take() {
            let absolute = clock.deadline(deadline_ns)?;
            self.deadline = Some(self.deadline.map_or(absolute, |own| own.earliest(absolute)));
        }
        Ok(())
    }
}
