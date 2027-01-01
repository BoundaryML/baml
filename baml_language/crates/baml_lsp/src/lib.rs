//! `baml_lsp` — the BAML language server.
//!
//! One deep crate owning the full server stack:
//!
//! - **Transport** ([`stdio`]): bounded stdio framing in and a budgeted writer
//!   thread out, plus an in-memory LSP channel ([`LspServer`] / [`LspChannel`])
//!   for tests and embedding.
//! - **Admission** (`lsp_ingress`): single per-session lifecycle FSM, bounded
//!   queues, `$/cancelRequest` control path, and response ownership.
//! - **Owner loop** (`lsp_runtime`, `state`, `dispatch`): one owner thread
//!   holds `GlobalState` (the unique `ProjectDatabase` handle plus session,
//!   multi-session overlay, and diagnostics fence bookkeeping) and applies
//!   every mutation; reads run on a bounded `ThreadPool` against Salsa
//!   `Snapshot`s inside a panic/cancellation guard.
//! - **Seams**: filesystem access goes through [`ProjectFs`] (backed by
//!   [`NativeFs`] in production or [`NoFs`] without disk); macro expansion goes
//!   through [`MacroExpander`].

#![warn(clippy::disallowed_methods)]

#[cfg(feature = "deadlock-watchdog")]
mod deadlock_watchdog;
mod diagnostics;
mod discovery;
mod dispatch;
mod error;
mod executor;
mod lsp_ingress;
mod lsp_runtime;
mod macros;
mod mutation;
mod native_lsp_sender;
mod paths;
mod position_codec;
mod roots;
mod snapshot;
mod state;
mod stdio;

#[cfg(test)]
mod protocol_tests;
#[cfg(test)]
mod substrate_tests;

pub use discovery::{DiscoveredRoot, Discovery, LayoutProblem, NativeFs, NoFs, ProjectFs};
pub use error::ServerError;
pub use lsp_runtime::{LspChannel, LspServer, ServerConfig, SubmitResult};
pub use macros::MacroExpander;
pub use mutation::RootSpec;
pub use stdio::{run_server, version};
