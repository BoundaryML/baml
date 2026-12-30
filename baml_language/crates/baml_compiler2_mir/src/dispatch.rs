//! The function a dispatch reaches, named in MIR wherever the type of what it
//! dispatches on decides it.
//!
//! A `virtual_call`, `make_virtual_bound_method` or `make_virtual_function`
//! asks the run time to pick an implementation from a value's run-time type
//! (or, for `make_virtual_function`, from a type). [`decide`] says what such a
//! dispatch becomes, from the declared type of what it dispatches on and the
//! frame of the body it is in: a direct use of one function, one arm per
//! member of a union, or a dispatch that stays, because the set of types is
//! open or is not shown to be decided. It is the only judgement
//! ([`decide`], in `decide.rs`). The rewrite ([`resolve_dispatches`], in
//! `rewrite.rs`) applies it, and the verifier's `dispatch-operand` rule
//! reports a dispatch exactly when it does not say "stays", so the two
//! cannot disagree.
//!
//! Optimization runs the rewrite last on every body it produces, at every
//! level (`optimize::optimize_function` for functions and lambdas,
//! `optimize::optimize_function_body` for global initializers), after every
//! pass that can sharpen a dispatch operand's type. The inliner also runs it
//! on each block it scans, so a dispatch its copies make decidable becomes a
//! direct call that can itself be inlined.

mod decide;
mod rewrite;

pub(crate) use decide::{
    Decision, decide, decide_dispatch, decide_found_class, decide_type_keyed,
    default_impl_fallback, frame_params, operand_ty, place_ty,
};
pub(crate) use rewrite::{
    Frame, arguments_for_callee, direct_call, never_continuation, resolve_block,
    resolve_dispatches, returns_never,
};
