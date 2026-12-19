#![warn(clippy::disallowed_methods)]
use std::io::Write as _;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    rayon::ThreadPoolBuilder::new()
        .stack_size(16 << 20)
        .build_global()
        .unwrap_or_else(|error| unreachable!("the global pool is built once, first: {error}"));

    if let Err(error) = warn_if_direct_invocation() {
        let _ = writeln!(std::io::stderr(), "error: {error}");
        std::process::exit(baml_cli::ExitCode::Failure.into());
    }

    let argv: Vec<String> = std::env::args().collect();

    let exit_code = match baml_cli::run_cli(argv) {
        Ok(code) => code,
        Err(e) => {
            baml_cli::reporter::print_anyhow_error(&e);
            baml_cli::ExitCode::for_error(&e)
        }
    };
    std::process::exit(exit_code.into());
}

fn warn_if_direct_invocation() -> Result<(), baml_env::EnvError> {
    if baml_env::bool_var("BAML_CLI_ALLOW_DIRECT")? == Some(true) {
        return Ok(());
    }
    let _ = writeln!(
        std::io::stderr(),
        "warning: using the internal BAML toolchain binary directly is not recommended. Use `baml` instead."
    );
    Ok(())
}
