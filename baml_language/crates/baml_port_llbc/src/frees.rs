//! `Drop`s that only free memory. `regex_syntax` takes its deep trees apart
//! by hand so that dropping them does not overflow the stack. Where values
//! are garbage collected that does nothing anyone can see, so the port
//! leaves such a `Drop` out.
//!
//! One is when what it can reach is plain data that it owns: no type in it
//! has shared or foreign parts, and it runs only functions of which the same
//! holds, and those of `core` and `alloc`, which touch nothing else.

use crate::cx::{Adt, Cx};
use crate::visit::VisitOnce;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    Body, BodyVisitable, FnOperand, FnPtr, FunDeclId, GlobalDeclId, GlobalKind, Place, PlaceKind,
    TraitImplId, TraitRefKind, Ty, TyKind, TypeDeclId, TypeDeclKind,
};
use std::collections::BTreeSet;

/// The modules of `core` and `alloc` whose types own what they hold and
/// share none of it.
const OWNING: &[&str] = &[
    "alloc::alloc::Global",
    "alloc::borrow::",
    "alloc::boxed::",
    "alloc::collections::",
    "alloc::string::",
    "alloc::vec::",
    "core::array::",
    "core::cmp::",
    "core::iter::",
    "core::mem::",
    "core::ops::control_flow::",
    "core::ops::range::",
    "core::option::",
    "core::result::",
    "core::slice::",
    "core::str::",
];

/// What has been looked at: a thing that reaches itself adds nothing new.
#[derive(Default)]
struct Seen {
    fns: BTreeSet<FunDeclId>,
    types: BTreeSet<TypeDeclId>,
}

impl Cx<'_> {
    /// Whether the `Drop` impl `id` only frees memory. A generic one may do
    /// anything with the values of its type parameters.
    pub(crate) fn only_frees(&self, id: TraitImplId) -> bool {
        let imp = &self.k.trait_impls[id];
        imp.generics.types.is_empty() && self.contained_impl(id, &mut Seen::default())
    }

    fn contained_impl(&self, id: TraitImplId, seen: &mut Seen) -> bool {
        let Some(imp) = self.k.trait_impls.get(id) else {
            return false;
        };
        let mut methods = imp.methods.iter();
        !imp.item_meta.is_local || methods.all(|m| self.contained(m.skip_binder.id, seen))
    }

    fn contained(&self, id: FunDeclId, seen: &mut Seen) -> bool {
        if !seen.fns.insert(id) {
            return true;
        }
        let Some(d) = self.k.fun_decls.get(id) else {
            return false;
        };
        if !d.item_meta.is_local {
            let key = self.item_key(id);
            return key.starts_with("core::") || key.starts_with("alloc::");
        }
        matches!(&d.body, Body::Structured(body) if self.contained_body(body, seen))
    }

    fn contained_body(&self, body: &ExprBody, seen: &mut Seen) -> bool {
        let mut fine = body.locals.locals.iter().all(|l| self.owned(&l.ty, seen));
        body.body.dyn_visit_in_body(|s: &Statement| {
            fine = fine
                && !matches!(
                    s.kind,
                    StatementKind::Panic { .. } | StatementKind::InlineAsm { .. }
                );
        });
        body.body.dyn_visit_in_body(|p: &Place| {
            if let PlaceKind::Global(g) = &p.kind {
                fine = fine && self.is_const(g.id);
            }
        });
        body.body.dyn_visit_in_body(|f: &FnOperand| {
            fine = fine
                && match f {
                    FnOperand::Regular(f) => self.contained_call(f, seen),
                    FnOperand::Dynamic(..) => false,
                };
        });
        fine
    }

    fn is_const(&self, id: GlobalDeclId) -> bool {
        let g = self.k.global_decls.get(id);
        g.is_some_and(|g| !matches!(g.global_kind, GlobalKind::Static { .. }))
    }

    /// Whether `f`, and the methods it is given with its type arguments,
    /// are contained.
    fn contained_call(&self, f: &FnPtr, seen: &mut Seen) -> bool {
        let mut impls = vec![];
        f.visit_once(|k: &TraitRefKind| {
            if let TraitRefKind::TraitImpl(r) = k {
                impls.push(r.id);
            }
        });
        let own = match self.local_callee(f) {
            Some(id) => self.contained(id, seen),
            None => {
                let key = self.callee_key(f);
                key.starts_with("core::") || key.starts_with("alloc::")
            }
        };
        own && impls.into_iter().all(|id| self.contained_impl(id, seen))
    }

    /// Whether `t` is plain data that shares no part with another value, or a
    /// reference to some.
    fn owned(&self, t: &Ty, seen: &mut Seen) -> bool {
        match t.kind() {
            TyKind::Scalar(_) | TyKind::Never => true,
            TyKind::Ref(_, t, _) | TyKind::Array(t, ..) | TyKind::Slice(t, _) => {
                self.owned(t, seen)
            }
            TyKind::FnDef(f) => self.contained_call(&f.skip_binder, seen),
            TyKind::Adt(r) => {
                let args: Vec<Ty> = r.generics.types.iter().cloned().collect();
                if !args.iter().all(|t| self.owned(t, seen)) {
                    return false;
                }
                let Some(d) = self.k.type_decls.get(r.id) else {
                    return matches!(self.adt(r), Adt::Tuple | Adt::Unit | Adt::Str);
                };
                if !d.item_meta.is_local {
                    let key = self.item_key(r.id);
                    return matches!(self.adt(r), Adt::Tuple | Adt::Unit | Adt::Str)
                        || OWNING.iter().any(|m| key.starts_with(m));
                }
                if !seen.types.insert(r.id) {
                    return true;
                }
                let drop = self.written_drops().get(&r.id);
                drop.is_none_or(|id| self.contained_impl(*id, seen))
                    && matches!(d.kind, TypeDeclKind::Struct(_) | TypeDeclKind::Enum(_))
                    && self.field_tys(r.id).all(|t| self.owned(t, seen))
            }
            // What stands for it was looked at where it is given.
            TyKind::TypeVar(_) => true,
            _ => false,
        }
    }
}
