//! `Default::default` of a type known where it is called.

use baml_codegen::Ty as B;
use charon_lib::ast::{FnPtr, FnPtrKind, Ty, TyKind, TypeVarId};

use crate::cx::{Adt, Support};
use crate::ir::Expr;
use crate::lower::Lower;
use crate::std_table::rstd;

const DEFAULT: &str = "core::default::Default";

/// The value `T::default()` gives for `t`.
pub(crate) fn of(l: &mut Lower, t: &Ty) -> Option<Expr> {
    if let TyKind::Adt(r) = t.kind() {
        match l.cx.adt(r) {
            Adt::Box | Adt::Shared => {
                let inner = r.generics.types[TypeVarId::new(0)].clone();
                return of(l, &inner);
            }
            Adt::Struct(_) | Adt::Scalar | Adt::UnitEnum(_) | Adt::DataEnum(_) => {
                let imp = l.cx.k.trait_impls.iter().find(|imp| {
                    matches!(imp.impl_trait.generics.types.iter().next().map(Ty::kind),
                        Some(TyKind::Adt(of)) if of.id == r.id)
                        && l.cx.item_key(imp.impl_trait.id) == DEFAULT
                })?;
                let f = imp.methods.iter().next()?.skip_binder.id;
                let f = FnPtr::new(FnPtrKind::Fun(f), r.generics.as_ref().clone());
                let id = l.cx.local_callee(&f)?;
                return Some(l.local_call(id, &f, vec![]));
            }
            _ => {}
        }
        let class = l.ty(t);
        if let B::Apply(name, held) = &class
            && let Some(inner) = r.generics.types.iter().next().cloned()
        {
            let value = of(l, &inner);
            match name.as_str() {
                "Cell" => return Some(Expr::Construct(class, vec![("value".into(), value?)])),
                "root.rstd.Lock" => return Some(rstd(l, "lock", held.clone(), vec![value?])),
                _ => {}
            }
        }
    }
    match l.ty(t) {
        B::Map(k, v) => {
            l.cx.need(Support::Std);
            Some(rstd(l, "map_new", vec![*k, *v], vec![]))
        }
        B::Named(n) if n == "baml.time.Duration" => Some(Expr::call(
            "baml.time.Duration.from_nanoseconds",
            vec![Expr::int(0)],
        )),
        t => crate::passes::default_value(&t),
    }
}
