//! Calls of a trait object's methods. Charon makes each a read of the
//! method's pointer from the object's vtable and a call through it; a BAML
//! interface value dispatches itself, so this makes them trait method calls
//! again.

use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    Body, BodyVisitable, FnOperand, FnPtr, FnPtrKind, GenericArgs, IndexVec, LocalId, Operand,
    Rvalue, TraitDeclId, TraitDeclRef, TraitMethodId, TraitRef, TraitRefKind, TranslatedCrate, Ty,
    TyKind, TypeDeclId, TypeDeclRef, TypeSource, UnOp, VTableField,
};
use std::collections::BTreeMap;

/// The trait each vtable type is of, and how many type arguments it takes
/// besides `Self`.
type VTables = BTreeMap<TypeDeclId, (TraitDeclId, usize)>;

pub(crate) fn restore(k: &mut TranslatedCrate) {
    let vtables: VTables = k
        .type_decls
        .iter()
        .filter_map(|d| {
            let TypeSource::VTable { dyn_predicate, .. } = &d.src else {
                return None;
            };
            let principal = dyn_predicate.binder.params.trait_clauses.iter().next()?;
            let id = principal.trait_.skip_binder.id;
            let args = k.trait_decls.get(id)?.generics.types.len() - 1;
            Some((d.def_id, (id, args)))
        })
        .collect();
    for d in k.fun_decls.iter_mut() {
        if let Body::Structured(body) = &mut d.body {
            restore_body(body, &vtables);
        }
    }
}

fn restore_body(body: &mut ExprBody, vtables: &VTables) {
    let mut methods: BTreeMap<LocalId, (TypeDeclRef, TraitMethodId)> = BTreeMap::new();
    body.body.dyn_visit_in_body_mut(|s: &mut Statement| {
        if let StatementKind::Assign(dest, value) = &s.kind
            && let Rvalue::UnaryOp(UnOp::VTableLookup(vtable, field), _) = &**value
            && let Some(local) = dest.as_local()
            && vtables.contains_key(&vtable.id)
        {
            match field {
                VTableField::Method(m, _) => {
                    methods.insert(local, (vtable.clone(), *m));
                }
                VTableField::SuperTrait(_) => {}
                VTableField::Size | VTableField::Align | VTableField::Drop => return,
            }
            s.kind = StatementKind::Nop;
        }
    });
    body.body.dyn_visit_in_body_mut(|s: &mut Statement| {
        if let StatementKind::Call { call, .. } = &mut s.kind
            && let FnOperand::Dynamic(f, _) = &call.func
            && let Operand::Read(f) | Operand::Copy(f, _) | Operand::Move(f) = &**f
            && let Some((vtable, method)) = f.as_local().and_then(|l| methods.get(&l))
            && let Some(object) = call.args.first().map(|a| pointee(a.ty()))
        {
            let (id, n) = vtables[&vtable.id];
            let types: IndexVec<_, Ty> = std::iter::once(object)
                .chain(vtable.generics.types.iter().take(n).cloned())
                .collect();
            let of = TraitDeclRef {
                id,
                generics: Box::new(GenericArgs::new_types(types)),
            };
            let kind = FnPtrKind::Trait(TraitRef::new(TraitRefKind::Dyn, of), *method);
            call.func = FnOperand::Regular(FnPtr::new(kind, GenericArgs::empty()));
        }
    });
}

fn pointee(t: &Ty) -> Ty {
    match t.kind() {
        TyKind::Ref(_, t, _) | TyKind::RawPtr(t, _) => t.clone(),
        _ => t.clone(),
    }
}
