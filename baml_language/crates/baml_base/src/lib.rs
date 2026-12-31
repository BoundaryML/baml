//! Core types and traits used throughout the BAML compiler.
//!
//! This crate has NO dependencies on other compiler crates to avoid circular dependencies.

pub mod core_types;
pub mod dedent;
pub mod escape;
pub mod expansion;
pub mod files;
pub mod lang;
pub mod language;
pub mod line_index;
pub mod namespace;
pub mod num_lit;
pub mod package_order;
pub mod qualified_name;
pub mod source_path;

// Re-export everything for convenience
pub use core_types::*;
pub use expansion::*;
pub use files::*;
pub use lang::*;
pub use language::*;
pub use source_path::{InvalidSourcePath, SourcePath};

/// The method name of the `baml.Drop` finalizer interface (BEP-042 / BEP-093).
pub const DROP_METHOD: &str = "drop";

/// The `baml.Drop` finalizer interface language item (BEP-093). Any class
/// declaring an in-body `implements baml.Drop { function drop(self) -> void throws never { ... } }`
/// registers that `drop` method as its run-once destructor and GC finalizer.
pub const DROP_INTERFACE: LangItem = lang_item!(Baml: Drop);

/// The `baml.panics.Panic` marker interface language item. Any class declaring
/// an in-body `implements baml.panics.Panic {}` is a panic class.
pub const PANIC_INTERFACE: LangItem = lang_item!(Baml: panics.Panic);
