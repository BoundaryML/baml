//! A read-only walk over accepted bytes that finds what they name without
//! building anything: handles (to pin), host value tokens and host function
//! ids (to report dropped exactly once, README "Host values").
//!
//! **Seam.** Track B owns this file (it is outer-half bookkeeping); it
//! reads types through `program.rs` only. The old `scan.rs` (2d7a79548e) is
//! the reference and ports onto [`Ty`] directly.

use crate::program::{FnTy, FuncId, Program};

/// What a walk found, in byte order. Ids after the point where the bytes
/// stopped parsing are not reported.
#[derive(Default, Debug)]
pub struct Found {
    pub handles: Vec<u64>,
    pub host_values: Vec<u64>,
    pub host_fns: Vec<u64>,
}

/// The argument bytes of export `func`.
pub fn export_args(_program: &Program, _func: FuncId, _bytes: &[u8]) -> Found {
    Found::default()
}

/// The argument bytes of a call through a function value of type `fn_ty`.
pub fn callable_args(_program: &Program, _fn_ty: &FnTy, _bytes: &[u8]) -> Found {
    Found::default()
}

/// A host reply with `status` to a host function of type `fn_ty`.
pub fn reply(_program: &Program, _fn_ty: &FnTy, _status: u32, _bytes: &[u8]) -> Found {
    Found::default()
}
