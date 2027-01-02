pub mod bcu;
mod borrow_ctx;
mod builder;
mod dispatch;
mod elaborate;
mod escape;
mod impl_rules;
mod inference_provider;
mod ir;
mod lower;
pub mod memory;
mod optimize;
pub mod parse;
pub mod pretty;
mod reducible;
mod signature;

pub use baml_type::ResolvedAliases;
pub use bcu::{
    BcuLookup, BcuResolveError, BcuResolver, ModuleInterner, ResolvedFunc,
    export_inline_mir_for_bmeta, func_id_for_function, lower_package,
};
pub use borrow_ctx::{check_body_borrows, check_body_pre_mir};
pub use impl_rules::bound_sort_key_decl;
pub use ir::*;
pub use lower::{
    RuntimeLowering, class_display_name, definition_display_name, enum_display_name,
    function_display_name, global_display_name, global_runtime_type, is_io_function,
    is_model_invoke, native_key_for, package_name_token, resolved_aliases_for_package,
    tir2_to_template,
};
pub use optimize::{
    contract::{Report, Rule, Site, Subject, Violation, count_violations, operand_kind},
    resolve_dispatches, verify, verify_linked,
};
pub use signature::function_layout;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CompilerFlags {
    /// A running program may replace any user function with another body
    /// (BEP-087), so no caller is compiled to depend on one.
    pub hot_swap: bool,
    /// Go on compiling past MIR the verifier refuses, which can run as a
    /// wrong answer or a crash.
    pub unsafe_compilation: bool,
}

#[salsa::input]
pub struct CompilerFlagsInput {
    pub flags: CompilerFlags,
}

#[salsa::db]
pub trait Db: baml_compiler2_hir::Db {
    fn compiler_flags(&self) -> CompilerFlags {
        CompilerFlags::default()
    }

    /// Mint an owned database handle that shares this database's storage, for
    /// moving into a worker thread.
    ///
    /// Parallel package lowering (`build_package_local`) clones one handle per
    /// worker thread on the calling thread — the database type is expected to
    /// be `Send` but not `Sync`, so workers can never share `&db`. All clones share one salsa memo table, so a query computed by one
    /// worker is a cache hit for the rest.
    ///
    /// The default returns `None`, which keeps MIR lowering serial
    /// on the calling thread. `ProjectDatabase` overrides this with `Clone` (an
    /// `Arc` bump).
    fn parallel_mir_db_handle(&self) -> Option<Box<dyn Db + Send>> {
        None
    }
}
