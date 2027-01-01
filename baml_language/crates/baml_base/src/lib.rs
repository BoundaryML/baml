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

pub use core_types::*;
pub use expansion::*;
pub use files::*;
pub use lang::*;
pub use language::*;
pub use source_path::{InvalidSourcePath, SourcePath};

pub const DROP_METHOD: &str = "drop";

pub const DROP_INTERFACE: LangItem = lang_item!(Baml: Drop);

pub const PANIC_INTERFACE: LangItem = lang_item!(Baml: panics.Panic);
