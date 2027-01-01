//! Pure native and WebAssembly build, link, and boundary-manifest pipeline.
//!
//! Extracted from `baml_cli` so both the CLI and integration test suites
//! (`baml_tests`) can compile, link, and emit typed boundary manifests without
//! pulling in the CLI's command parser, LSP server, or SDK generators.

#![allow(clippy::pedantic, clippy::nursery, clippy::empty_structs_with_brackets)]

pub mod boundary_manifest;
pub mod error;
pub mod native_build;
pub mod native_link;
pub mod wasm_build;

pub use error::{BuildError, Result};

/// The Rust toolchain version that BAML's prebuilt runtime was compiled with.
/// Code from another version may not link with it.
pub const RUST_VERSION: &str = "1.100.1";
