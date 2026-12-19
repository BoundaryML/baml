pub mod core_types;
pub mod dedent;
pub mod escape;
pub mod files;
pub mod lang;
pub mod language;
pub mod line_index;
pub mod namespace;
pub mod num_lit;
pub mod package_order;
pub mod qualified_name;
pub mod source_path;

pub use core_types::*;
pub use files::*;
pub use lang::*;
pub use language::*;
pub use qualified_name::{BAML_STD_PREFIX, Namespace, QualifiedName};
pub use source_path::{InvalidSourcePath, SourcePath};

pub const CLEANUP_METHOD: &str = "cleanup";

pub const CLEANUP_INTERFACE: LangItem = lang_item!(Baml: Cleanup);

pub const PANIC_INTERFACE: LangItem = lang_item!(Baml: panics.Panic);
