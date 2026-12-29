//! `baml __compile-unit`: compile one package from one encoded
//! [`UnitInput`].
//!
//! A shell over [`baml_db::unit::compile_unit`] for whoever builds packages
//! for a cache, and no more: the input file is the whole input. It reads no
//! project, no manifest, no configuration and no environment, and records no
//! telemetry.

use std::{io::Write as _, path::PathBuf};

use anyhow::{Context as _, Result};
use baml_db::unit::{UnitDiagnostic, UnitInput, compile_unit};
use clap::Args;

use crate::ExitCode;

/// The name of each artifact within `--out`.
const BMETA: &str = "package.bmeta";
const BCU: &str = "package.bcu";

/// Compile one package from an encoded unit input.
#[derive(Args, Debug)]
pub(crate) struct CompileUnitArgs {
    /// The encoded input: what `UnitInput::encode` gives.
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// The directory to write `package.bmeta` and `package.bcu` to.
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,
}

impl CompileUnitArgs {
    /// Prints the compile's diagnostics on stderr, and nothing else: the
    /// caller that encoded the input has its key ([`UnitInput::key`]).
    pub(crate) fn run(&self) -> Result<ExitCode> {
        let bytes = std::fs::read(&self.input)
            .with_context(|| format!("cannot read {}", self.input.display()))?;
        let input = match UnitInput::decode(&bytes) {
            Ok(input) => input,
            Err(error) => {
                writeln!(std::io::stderr(), "{}: {error}", self.input.display())?;
                return Ok(ExitCode::Usage);
            }
        };
        let show = |diagnostics: &[UnitDiagnostic]| -> std::io::Result<()> {
            let mut stderr = std::io::stderr().lock();
            diagnostics
                .iter()
                .try_for_each(|diagnostic| writeln!(stderr, "{}", line(diagnostic)))
        };
        let output = match compile_unit(&input) {
            Ok(output) => output,
            Err(diagnostics) => {
                show(&diagnostics)?;
                return Ok(ExitCode::Failure);
            }
        };
        show(&output.warnings)?;
        std::fs::create_dir_all(&self.out)
            .with_context(|| format!("cannot create {}", self.out.display()))?;
        for (name, bytes) in [(BMETA, &output.bmeta), (BCU, &output.bcu)] {
            let path = self.out.join(name);
            std::fs::write(&path, bytes)
                .with_context(|| format!("cannot write {}", path.display()))?;
        }
        Ok(ExitCode::Success)
    }
}

/// One diagnostic on one line: where, how severe, which, and what.
fn line(diagnostic: &UnitDiagnostic) -> String {
    let severity = diagnostic.severity;
    let place = match (&diagnostic.file, diagnostic.start, diagnostic.end) {
        (Some(file), Some(start), Some(end)) => format!("{file}:{start}..{end}: "),
        (Some(file), _, _) => format!("{file}: "),
        (None, _, _) => String::new(),
    };
    format!(
        "{place}{severity}[{}]: {}",
        diagnostic.code, diagnostic.message
    )
}
