//! Recording ownership for native hosts. Install before BAML initialization
//! and finish after the host has drained or cancelled its scheduler.

use std::{path::Path, sync::Arc};

use bex2_abi::telemetry::{RuntimeTelemetry, TraceOutcome};

use crate::{Runtime, output};

#[derive(Clone, Copy, Default)]
pub struct NativeTelemetryOptions<'a> {
    /// BAML workspace data directory. Omit this for the user's default.
    pub recording_root: Option<&'a Path>,
    /// Encoded launch metadata supplied by the executable or library.
    pub artifact: Option<&'a [u8]>,
    pub app_version: Option<&'a str>,
    /// Host-supplied launch context. Otherwise read `BAML_CONTEXT`.
    pub context_json: Option<&'a str>,
}

#[derive(Debug, thiserror::Error)]
pub enum TelemetryStartError {
    #[error("invalid BAML_CONTEXT: {0}")]
    Context(#[source] std::io::Error),
    #[error("telemetry recording failed: {0}")]
    Recording(String),
    #[error("this native runtime already has a telemetry session")]
    AlreadyStarted,
}

pub struct NativeTelemetrySession {
    observer: Option<Arc<dyn RuntimeTelemetry>>,
}

impl NativeTelemetrySession {
    pub fn start(
        runtime: &Arc<Runtime>,
        options: NativeTelemetryOptions<'_>,
    ) -> Result<(Self, Option<String>), TelemetryStartError> {
        let context = bex2_telemetry::launch_context(options.app_version, options.context_json)
            .map_err(TelemetryStartError::Context)?;
        let mut started = false;
        let mut error = None;
        let mut warning = None;
        let observer = runtime.telemetry.get_or_init(|| {
            started = true;
            let _ = runtime
                .launch_trace_context
                .set(bex2_telemetry::export_context(&context));
            match bex2_telemetry::Recording::start(
                options.recording_root,
                options.artifact,
                context.clone(),
            ) {
                Ok(Some(recording)) => {
                    let weak = Arc::downgrade(runtime);
                    runtime
                        .safepoint
                        .install_gc_observer(move |start, end, stats| {
                            if let Some(runtime) = weak.upgrade() {
                                runtime.observe_telemetry(|sink| sink.gc(start, end, stats));
                            }
                        });
                    recording
                }
                Ok(None) => bex2_telemetry::context_only(context),
                Err(failure) => {
                    if failure.abort {
                        error = Some(TelemetryStartError::Recording(
                            failure
                                .warning
                                .unwrap_or_else(|| "startup was cancelled".to_owned()),
                        ));
                    } else {
                        warning = failure.warning;
                    }
                    bex2_telemetry::context_only(context)
                }
            }
        });
        if !started {
            return Err(TelemetryStartError::AlreadyStarted);
        }
        if let Some(error) = error {
            return Err(error);
        }
        Ok((
            Self {
                observer: Some(Arc::clone(observer)),
            },
            warning,
        ))
    }

    /// Seal and drain the recording. SDK hosts can pass `None` when they
    /// have no process outcome to report.
    pub fn finish(mut self, outcome: Option<TraceOutcome>) -> Option<String> {
        self.close(outcome)
    }

    pub(crate) fn close(&mut self, outcome: Option<TraceOutcome>) -> Option<String> {
        let observer = self.observer.take()?;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observer.finish(outcome)))
            .unwrap_or_else(|_| {
                Some("the native telemetry recorder panicked during shutdown".to_owned())
            })
    }
}

impl Drop for NativeTelemetrySession {
    fn drop(&mut self) {
        let outcome = std::thread::panicking().then_some(TraceOutcome::Panic);
        if let Some(warning) = self.close(outcome) {
            write_warning(&warning);
        }
    }
}

pub(crate) fn write_warning(warning: &str) {
    output::write_line(
        output::OutputStream::Stderr,
        format!("Warning: telemetry recording failed: {warning}").as_bytes(),
    );
}
