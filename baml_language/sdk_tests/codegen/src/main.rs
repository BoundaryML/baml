//! Command-line driver for native sdk-test codegen.

use std::{env, path::Path, process::ExitCode};

use sdk_test_codegen::CodegenCtx;

type RunAll = fn(&CodegenCtx);

const GENERATORS: &[(&str, RunAll)] = &[
    ("go", sdk_test_codegen::go::run_all),
    (
        "python_pydantic2",
        sdk_test_codegen::python_pydantic2::run_all,
    ),
    ("rust", sdk_test_codegen::rust::run_all),
    ("typescript", sdk_test_codegen::typescript::run_all),
];

const USAGE: &str = "\
usage: sdk_test_codegen <generator>...

Generate every shared fixture's native SDK and shared library for each named
generator (`go`, `python_pydantic2`, `rust`, `typescript`), installing the
result into `sdk_tests/crates/<generator>/`.
";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("sdk_test_codegen: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(_) => generate(args),
    }
}

fn generate(names: &[String]) -> Result<(), String> {
    let selected = names
        .iter()
        .map(|name| {
            GENERATORS
                .iter()
                .find(|(generator, _)| generator == name)
                .ok_or_else(|| {
                    let known: Vec<&str> =
                        GENERATORS.iter().map(|(generator, _)| *generator).collect();
                    format!(
                        "unknown generator `{name}` (generators: {})\n\n{USAGE}",
                        known.join(", ")
                    )
                })
        })
        .collect::<Result<Vec<_>, _>>()?;

    for (generator, run_all) in selected {
        let ctx = CodegenCtx::new(&sdk_tests_root(), generator);
        run_all(&ctx);
    }
    Ok(())
}

fn sdk_tests_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| unreachable!("the codegen crate is not inside sdk_tests"))
        .to_path_buf()
}
