pub mod auto_cli;
mod call_context;
pub mod clap_target;
pub mod diag_print;
pub mod dispatch;
pub mod envelope;
#[cfg(not(target_arch = "wasm32"))]
pub mod interrupt;
pub mod json_coerce;
pub mod launch_context;
pub mod log_output;
pub mod output;
mod pack_env;
pub mod pack_gc;
pub mod pack_log;

pub use auto_cli::{is_auto_cli_primitive, parse_cli_value};
pub use call_context::HelperCallContext;
pub use clap_target::{CLAP_STYLING, ParsedTargetArgs, parse_multi_target_argv, parse_target_argv};
pub use diag_print::{print_anyhow_error, print_error, print_warning};

pub mod clap_reexport {
    pub use clap::{Error, error::ErrorKind};
}
pub use dispatch::{
    DispatchResult, build_args_from_signature, clamp_exit_code, dispatch_target_with_context,
    validate_help_param, validate_help_param_names,
};
pub use envelope::{PACK_SECTION_NAME, PackEnvelope, PackMode, TargetEntry};
#[cfg(not(target_arch = "wasm32"))]
pub use interrupt::{Interrupt, InterruptReport, Interrupts};
pub use json_coerce::load_json_source;
pub use launch_context::{
    CONTEXT_ENV, context_source_from_env, ensure_single_stdin_consumer, load_launch_context,
};
pub use output::{OutputFormat, format_value, write_output_with_context};
pub use pack_gc::{PackGc, PackGcError};
pub use pack_log::{PackLog, PackLogError};
