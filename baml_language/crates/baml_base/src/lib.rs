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
pub use qualified_name::{BAML_STD_PREFIX, Namespace, QualifiedName};
pub use source_path::{InvalidSourcePath, SourcePath};

/// The method name of the `baml.Cleanup` finalizer interface (BEP-042 / BEP-093).
pub const CLEANUP_METHOD: &str = "cleanup";

/// The `baml.Cleanup` finalizer interface language item (BEP-093). Any class
/// declaring an in-body `implements baml.Cleanup { function cleanup(self) -> void throws never { ... } }`
/// registers that `cleanup` method as its run-once destructor and GC finalizer.
pub const CLEANUP_INTERFACE: LangItem = lang_item!(Baml: Cleanup);

/// The `baml.panics.Panic` marker interface language item. Any class declaring
/// an in-body `implements baml.panics.Panic {}` is a panic class.
pub const PANIC_INTERFACE: LangItem = lang_item!(Baml: panics.Panic);
