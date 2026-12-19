use ::std::sync::Arc;
use async_trait::async_trait;
use bex_engine::{BexCallArg, BexEngine, FunctionCallContext, UnhandledSpawnErrorHandler};
use bex_heap::BexExternalValue;
use sys_types::CallId;

use crate::{BexArgs, RuntimeError};

pub struct BexRunResult {
    pub value: Result<BexExternalValue, RuntimeError>,
}

#[async_trait]
pub trait Bex: Send + Sync {
    #[cfg(not(target_arch = "wasm32"))]
    fn begin_host_invocation(
        self: Arc<Self>,
        definition: &crate::HostDefinition,
        inherited: Option<&crate::InheritedInvocationState>,
        options: &crate::TraceOptionsData,
        caller: &crate::HostCallSite,
        inputs: Option<&crate::HostCapture>,
    ) -> Result<crate::HostInvocation, RuntimeError> {
        let _ = (definition, inherited, options, caller, inputs);
        Err(RuntimeError::Other(
            "runtime does not support host instrumentation".into(),
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn begin_stream_invocation(
        self: Arc<Self>,
        function_name: &str,
        context: &FunctionCallContext,
        inputs: Option<&crate::HostCapture>,
    ) -> Result<crate::HostInvocation, RuntimeError> {
        let _ = (function_name, context, inputs);
        Err(RuntimeError::Other(
            "runtime does not support retained stream tracing".into(),
        ))
    }

    fn invocation_clock_ns(&self) -> Result<u64, RuntimeError>;
    fn bind_invocation_context(
        &self,
        context: FunctionCallContext,
    ) -> Result<FunctionCallContext, RuntimeError>;
    async fn call_function(
        self: Arc<Self>,
        function_name: &str,
        args: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexExternalValue, RuntimeError>;

    async fn call_callable(
        self: Arc<Self>,
        handle: bex_external_types::Handle,
        args: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexExternalValue, RuntimeError>;

    async fn call_function_with_outcome(
        self: Arc<Self>,
        function_name: &str,
        args: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexRunResult, RuntimeError>;

    async fn start_run(
        self: Arc<Self>,
        function_name: &str,
        args: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexRunResult, RuntimeError> {
        self.call_function_with_outcome(function_name, args, call_ctx)
            .await
    }

    fn cancel_function_call(&self, call_id: CallId) -> Result<(), RuntimeError>;

    fn release_prepared_call(&self, call_id: CallId);

    fn set_unhandled_spawn_error_handler(&self, handler: Option<UnhandledSpawnErrorHandler>);

    #[cfg(not(target_arch = "wasm32"))]
    fn record_process_exit(&self, status: bex_engine::ProcessStatus);

    async fn shutdown(self: Arc<Self>, grace: Option<std::time::Duration>);

    fn owns_handle(&self, handle: &crate::Handle) -> bool;

    fn cancel_run(&self, host_call_id: CallId) -> Result<(), RuntimeError> {
        self.cancel_function_call(host_call_id)
    }
}

#[async_trait]
impl Bex for BexEngine {
    #[cfg(not(target_arch = "wasm32"))]
    fn begin_host_invocation(
        self: Arc<Self>,
        definition: &crate::HostDefinition,
        inherited: Option<&crate::InheritedInvocationState>,
        options: &crate::TraceOptionsData,
        caller: &crate::HostCallSite,
        inputs: Option<&crate::HostCapture>,
    ) -> Result<crate::HostInvocation, RuntimeError> {
        BexEngine::begin_host_invocation(&self, definition, inherited, options, caller, inputs)
            .map_err(RuntimeError::from)
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn begin_stream_invocation(
        self: Arc<Self>,
        function_name: &str,
        context: &FunctionCallContext,
        inputs: Option<&crate::HostCapture>,
    ) -> Result<crate::HostInvocation, RuntimeError> {
        BexEngine::begin_stream_invocation(&self, function_name, context, inputs)
            .await
            .map_err(RuntimeError::from)
    }

    fn invocation_clock_ns(&self) -> Result<u64, RuntimeError> {
        BexEngine::invocation_clock_ns(self).map_err(RuntimeError::from)
    }
    fn bind_invocation_context(
        &self,
        context: FunctionCallContext,
    ) -> Result<FunctionCallContext, RuntimeError> {
        BexEngine::bind_invocation_context(self, context).map_err(RuntimeError::from)
    }
    async fn call_function(
        self: Arc<Self>,
        function_name: &str,
        args: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexExternalValue, RuntimeError> {
        let result = Bex::call_function_with_outcome(self, function_name, args, call_ctx).await?;
        result.value
    }

    async fn call_callable(
        self: Arc<Self>,
        handle: bex_external_types::Handle,
        BexArgs { required, optional }: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexExternalValue, RuntimeError> {
        BexEngine::call_callable_named(&self, handle, required, optional, call_ctx, true)
            .await
            .map_err(RuntimeError::from)
    }

    async fn call_function_with_outcome(
        self: Arc<Self>,
        function_name: &str,
        BexArgs {
            mut required,
            mut optional,
        }: BexArgs,
        call_ctx: FunctionCallContext,
    ) -> Result<BexRunResult, RuntimeError> {
        let call_ctx = BexEngine::bind_invocation_context(&self, call_ctx)?;
        let params = self
            .function_params(function_name)
            .map_err(RuntimeError::from)?;

        let ordered_args: Vec<BexCallArg> = params
            .into_iter()
            .map(|(name, _ty, has_default)| {
                if let Some(value) = required
                    .shift_remove(name)
                    .or_else(|| optional.shift_remove(name))
                {
                    Ok(BexCallArg::Provided(Box::new(value)))
                } else if has_default {
                    Ok(BexCallArg::OmittedDefault)
                } else {
                    Err(RuntimeError::InvalidArgument {
                        name: name.to_string(),
                    })
                }
            })
            .collect::<Result<_, _>>()?;

        if !required.is_empty() || !optional.is_empty() {
            let extra_args = required
                .keys()
                .chain(optional.keys())
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            return Err(RuntimeError::InvalidArgument {
                name: format!("extra arguments: {extra_args}"),
            });
        }

        let result = BexEngine::call_function_bound_args_with_outcome(
            &self,
            function_name,
            ordered_args,
            call_ctx,
            true,
        )
        .await?;

        let value = result.value.map_err(RuntimeError::from);

        Ok(BexRunResult { value })
    }

    fn cancel_function_call(&self, call_id: CallId) -> Result<(), RuntimeError> {
        BexEngine::cancel_function_call(self, call_id).map_err(RuntimeError::from)
    }

    fn release_prepared_call(&self, call_id: CallId) {
        BexEngine::release_prepared_call(self, call_id);
    }

    fn set_unhandled_spawn_error_handler(&self, handler: Option<UnhandledSpawnErrorHandler>) {
        BexEngine::set_unhandled_spawn_error_handler(self, handler);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn record_process_exit(&self, status: bex_engine::ProcessStatus) {
        BexEngine::record_process_exit(self, status);
    }

    async fn shutdown(self: Arc<Self>, grace: Option<std::time::Duration>) {
        BexEngine::shutdown_with_deadline(&self, grace, BexEngine::report_shutdown_wait, |_| {})
            .await;
    }

    fn owns_handle(&self, handle: &crate::Handle) -> bool {
        BexEngine::owns_handle(self, handle)
    }
}
