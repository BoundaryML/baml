mod builder;
pub mod escape;
mod inference_provider;
mod ir;
pub mod iteration;
mod lower;
pub mod memory;
mod optimize;
pub mod pretty;
mod reducible;

pub use baml_type::ResolvedAliases;
pub use ir::*;
pub use lower::{
    LoweredLetBody, RuntimeLowering, class_display_name, definition_display_name,
    enum_display_name, function_display_name, function_is_interface_body, global_display_name,
    interface_body_link_bounds_suffix, is_model_invoke, lower_function, lower_let_body,
    native_key_for, resolved_aliases_for_package, tir2_to_template,
};
pub use optimize::{
    contract::{
        OperandKind, Report, Rule, Site, Subject, Violation, count_violations, operand_kind,
    },
    live_in_precise, verify,
};

/// Database trait for compiler2 MIR queries.
#[salsa::db]
pub trait Db: baml_compiler2_hir::Db {}
