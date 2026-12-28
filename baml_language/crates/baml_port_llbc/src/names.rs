//! Keys the std table and the tokio table match calls on.
//!
//! A key names the callee the way a reader of the Rust source would: an
//! inherent method is `Type::method` (`String::push`, `[T]::len`), a trait
//! impl method is `Trait for Type::method` (`Deref for String::deref`), an
//! unresolved trait method is `Trait::method` (`Iterator::next`), and a free
//! function is its full path (`core::mem::drop`). Generic arguments are left
//! out: the table maps by shape, and types reach it separately.

use charon_lib::ast::{
    BuiltinAdt, FnPtr, FnPtrKind, FunDeclId, FunSource, ImplElem, IntegerTy, Name, PathElem,
    RefKind, ScalarTy, TraitRefKind, Ty, TyKind,
};

use crate::cx::Cx;

/// The function `f` names, when it is one function: a method of a trait
/// that no impl is known for is none.
pub(crate) fn callee(cx: &Cx, f: &FnPtr) -> Option<FunDeclId> {
    match &*f.kind {
        FnPtrKind::Fun(id) => Some(*id),
        FnPtrKind::Trait(tref, mid) => {
            let TraitRefKind::TraitImpl(iref) = &tref.kind else {
                return None;
            };
            let m = cx.k.trait_impls.get(iref.id)?.methods.get(*mid)?;
            Some(m.skip_binder.id)
        }
    }
}

pub(crate) fn std_key(cx: &Cx, f: &FnPtr) -> String {
    if let Some(id) = callee(cx, f) {
        return fn_key(cx, id);
    }
    match &*f.kind {
        FnPtrKind::Fun(id) => fn_key(cx, *id),
        FnPtrKind::Trait(tref, mid) => {
            let tid = tref.trait_decl_ref.id;
            let m =
                cx.k.assoc_item_names
                    .get(tid)
                    .map(|n| n.methods[*mid].0.to_string())
                    .unwrap_or_default();
            format!("{}::{m}", cx.short(tid))
        }
    }
}

pub(crate) fn fn_key(cx: &Cx, id: FunDeclId) -> String {
    match cx.k.fun_decls.get(id).map(|d| &d.src) {
        // A provided trait method keys like a call through the trait.
        Some(FunSource::TraitDefault { trait_ref, .. }) => {
            format!("{}::{}", cx.short(trait_ref.id), cx.short(id))
        }
        _ => {
            let key = name_key(cx, cx.k.item_name(id));
            // Scalars, references and tuples have these of their own, which
            // do what the trait says.
            match key.split_once("::") {
                Some((of, m @ ("lt" | "le" | "gt" | "ge")))
                    if of.starts_with("PartialOrd for ") =>
                {
                    format!("PartialOrd::{m}")
                }
                _ => key,
            }
        }
    }
}

pub(crate) fn name_key(cx: &Cx, n: &Name) -> String {
    let elems: Vec<&PathElem> = n.elems().collect();
    let Some(last_impl) = elems.iter().rposition(|e| matches!(e, PathElem::Impl(_))) else {
        return idents(&elems);
    };
    let PathElem::Impl(imp) = elems[last_impl] else {
        unreachable!()
    };
    let head = match imp {
        ImplElem::Ty(t) => ty_head(cx, &t.skip_binder),
        ImplElem::Trait { impl_trait, .. } => {
            let tref = &impl_trait.0.skip_binder;
            let self_ty = tref
                .generics
                .types
                .iter()
                .next()
                .map(|t| ty_head(cx, t))
                .unwrap_or_default();
            format!("{} for {self_ty}", cx.short(tref.id))
        }
    };
    let rest = idents(&elems[last_impl + 1..]);
    if rest.is_empty() {
        head
    } else {
        format!("{head}::{rest}")
    }
}

fn idents(elems: &[&PathElem]) -> String {
    elems
        .iter()
        .filter_map(|e| match e {
            PathElem::Ident(s, _) => Some(s.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("::")
}

/// The head of a type, without generic arguments: `Vec`, `str`, `[T]`, `&str`.
pub(crate) fn ty_head(cx: &Cx, t: &Ty) -> String {
    match t.kind() {
        TyKind::Adt(r) => match r.builtin {
            Some(BuiltinAdt::Tuple) if r.generics.types.is_empty() => "()".into(),
            Some(BuiltinAdt::Tuple) => "(..)".into(),
            Some(BuiltinAdt::Box) => "Box".into(),
            Some(BuiltinAdt::Str) => "str".into(),
            None => cx.short(r.id),
        },
        TyKind::Scalar(s) => match s {
            ScalarTy::Bool => "bool".into(),
            ScalarTy::Char => "char".into(),
            ScalarTy::Integer(i) => match i {
                IntegerTy::Signed(t) => format!("{t:?}").to_lowercase(),
                IntegerTy::Unsigned(t) => format!("{t:?}").to_lowercase(),
            },
            ScalarTy::Float(f) => format!("{f:?}").to_lowercase(),
        },
        TyKind::Ref(_, t, RefKind::Mut) => format!("&mut {}", ty_head(cx, t)),
        TyKind::Ref(_, t, _) => format!("&{}", ty_head(cx, t)),
        TyKind::Slice(..) => "[T]".into(),
        TyKind::Array(..) => "[T; N]".into(),
        TyKind::TypeVar(_) => "T".into(),
        TyKind::Never => "!".into(),
        TyKind::FnPtr(_) | TyKind::FnDef(_) => "fn".into(),
        TyKind::DynTrait(_) => "dyn".into(),
        _ => "_".into(),
    }
}
