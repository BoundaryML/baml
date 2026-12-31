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
pub mod ownership;
pub mod package_order;
pub mod qualified_name;
pub mod source_path;

pub use core_types::*;
pub use expansion::*;
pub use files::*;
pub use lang::*;
pub use language::*;
pub use ownership::*;
pub use source_path::{InvalidSourcePath, SourcePath};

pub const DROP_INTERFACE: LangItem = LangItem::new(LangPackage::Baml, {
    const PATH: &[Name] = &[Name::new_static(baml_words::DROP_INTERFACE)];
    PATH
});

pub const CLONE_INTERFACE: LangItem = LangItem::new(LangPackage::Baml, {
    const PATH: &[Name] = &[Name::new_static(baml_words::CLONE_INTERFACE)];
    PATH
});

pub const COMPARE_INTERFACE: LangItem = lang_item!(Baml: ops.Compare);

pub const PANIC_INTERFACE: LangItem = lang_item!(Baml: panics.Panic);
