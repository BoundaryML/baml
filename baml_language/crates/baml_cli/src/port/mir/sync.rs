//! `std`'s `Once`, under `OnceLock`, `LazyLock` and `Once`: its state is an
//! atomic pointer whose low bits rustc's platforms encode as below, and a
//! queue of waiting threads. BAML code here is single-threaded, so a `Once`
//! is a class holding that state alone, which the leaves in `leaf.rs` read.

use super::{Ctx, Result};
use crate::baml_codegen::{Expr as E, Item, Ty as B};
use rustc_middle::mir::ConstValue;
use rustc_middle::mir::interpret::Scalar;
use rustc_middle::ty::Ty;

const ONCE: &str = "Sys__Once";

pub const INCOMPLETE: u128 = 3;
pub const POISONED: u128 = 2;
pub const COMPLETE: u128 = 0;
const STATE_MASK: u128 = 3;

impl<'tcx> Ctx<'tcx> {
    pub fn once_class(&mut self) -> String {
        if !self.decls.contains_key(ONCE) {
            self.decls.insert(ONCE.into(), Item::Class(ONCE.into(), vec![("state".into(), B::Int)]));
        }
        ONCE.into()
    }

    pub fn once(&mut self, state: E) -> E {
        E::Construct(self.once_class(), vec![("state".into(), state)])
    }

    /// A constant `Once`: its state is the low bits of the atomic.
    pub fn once_const(&mut self, value: ConstValue, t: Ty<'tcx>) -> Result<E> {
        let Some(Scalar::Int(bits)) = self.scalar(value, t, false) else {
            return self.error(format!("constant of `{t}`"));
        };
        Ok(self.once(E::Integer(bits.to_bits_unchecked() & STATE_MASK)))
    }
}
