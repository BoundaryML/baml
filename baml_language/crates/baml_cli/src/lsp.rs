use std::path::PathBuf;

use anyhow::Result;
use baml_lsp_server::run_server;
use clap::Args;

use crate::{
    ExitCode,
    output::{CommandContext, RawCommand},
};

#[derive(Args, Debug)]
#[command(after_long_help = "\
Examples:
  Start a language server:
    baml lsp

  Add a workspace root:
    baml lsp --workspace ./my-project")]
pub struct LanguageServerArgs {
    #[clap(long, value_name = "PATH", help_heading = "Workspace options")]
    pub workspace: Vec<PathBuf>,
}

impl RawCommand for LanguageServerArgs {
    fn run(&self, _cx: &CommandContext) -> Result<ExitCode> {
        run_server(self.workspace.clone())?;
        Ok(ExitCode::Success)
    }
}
