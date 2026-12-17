//! Rust `Clone` as BAML copies. BAML classes and arrays are shared
//! references, so a clone that contains one builds a new value; scalars,
//! strings and optionals of them are copied by assignment already.
use hir::def::{DefKind, Res};
use rustc_middle::ty::{self, Instance, TypingEnv};
use rustc_span::{Span, sym};

use crate::{
    Adt, Lower, Result,
    builtins::immutable_value,
    encode,
    ir::{ArmBody, Expr, Function, Kind, MatchArm, Pattern, Stmt, Type},
    local,
};

/// `ToOwned::to_owned` clones: through the blanket impl for `Clone` types,
/// and as `to_vec` and `to_string` for slices and `str`.
pub fn register(tcx: rustc_middle::ty::TyCtxt<'_>, ids: &mut crate::Builtins) {
    let Some(owner) = tcx.get_diagnostic_item(rustc_span::Symbol::intern("ToOwned")) else {
        return;
    };
    if let Some(item) = tcx
        .associated_items(owner)
        .in_definition_order()
        .find(|item| item.opt_name() == Some(rustc_span::Symbol::intern("to_owned")))
    {
        ids.calls.insert(item.def_id, crate::Builtin::CloneValue);
    }
}

impl<'tcx> Lower<'_, 'tcx> {
    /// `x.clone()` for a value `x` of the Rust type `t`, or `None` when its
    /// `Clone` impl has no BAML lowering.
    pub(crate) fn value_clone(
        &self,
        t: ty::Ty<'tcx>,
        x: Expr,
        span: Span,
    ) -> Result<Option<Expr>> {
        let t = self.specialize(t, span)?;
        if self.instances.borrow().opaque.contains_key(&t) {
            return Ok(None);
        }
        // `Clone` for `&T` copies the reference.
        if let ty::Ref(_, _, hir::Mutability::Not) = t.kind() {
            return Ok(Some(x));
        }
        let lowered = self.ty(t, span)?;
        if immutable_value(&lowered) {
            return Ok(Some(x));
        }
        let helper = match t.kind() {
            ty::Adt(def, args) => match self.builtins.types.get(&def.did()) {
                Some(Adt::Box) => return self.value_clone(args.type_at(0), x, span),
                // Immutable BAML classes; see `time`.
                Some(Adt::Duration | Adt::Instant) => return Ok(Some(x)),
                Some(Adt::Option) => self.option_clone_helper(args.type_at(0), &lowered, span)?,
                Some(Adt::Vec) => return self.sequence_clone(args.type_at(0), x, &lowered, span),
                Some(_) => None,
                None => return self.adt_clone(t, x, &lowered, span),
            },
            ty::Slice(item) | ty::Array(item, _) => {
                return self.sequence_clone(*item, x, &lowered, span);
            }
            _ => None,
        };
        Ok(helper.map(|name| Expr {
            ty: lowered,
            kind: Kind::Call(name, vec![x]),
        }))
    }

    /// A user ADT: its derived deep copy, or its transpiled `Clone` impl.
    fn adt_clone(
        &self,
        t: ty::Ty<'tcx>,
        x: Expr,
        lowered: &Type,
        span: Span,
    ) -> Result<Option<Expr>> {
        if let Some(name) = self.derived_clone_helper(t, span)? {
            return Ok(Some(Expr {
                ty: lowered.clone(),
                kind: Kind::Call(name, vec![x]),
            }));
        }
        let Some(method) = self.tcx.lang_items().clone_trait().and_then(|owner| {
            self.tcx
                .associated_item_def_ids(owner)
                .iter()
                .copied()
                .find(|&id| self.tcx.item_name(id) == sym::clone)
        }) else {
            return Ok(None);
        };
        let Ok(Some(instance)) = Instance::try_resolve(
            self.tcx,
            TypingEnv::fully_monomorphized(),
            method,
            self.tcx.mk_args(&[t.into()]),
        ) else {
            return Ok(None);
        };
        if !self.transpiled(instance) {
            return Ok(None);
        }
        Ok(Some(Expr {
            ty: lowered.clone(),
            kind: self.call(instance, vec![x])?,
        }))
    }

    /// A copy of a sequence of `item`: a shallow copy when elements copy by
    /// assignment, otherwise a generated function cloning each element.
    fn sequence_clone(
        &self,
        item: ty::Ty<'tcx>,
        x: Expr,
        lowered: &Type,
        span: Span,
    ) -> Result<Option<Expr>> {
        let element = match lowered {
            Type::Bytes | Type::IntVec => Type::Int,
            Type::Array(element) => (**element).clone(),
            _ => return Ok(None),
        };
        let probe = local("x", element.clone());
        let Some(copy) = self.value_clone(item, probe, span)? else {
            return Ok(None);
        };
        if matches!(&copy.kind, Kind::Local(n) if n == "x") {
            return Ok(Some(Expr {
                ty: lowered.clone(),
                kind: Kind::Slice(Box::new(x), None, None),
            }));
        }
        let name = format!("__port_clone_{}", encode::digest(&lowered.baml().to_string()));
        if !self.instances.borrow().helpers.contains_key(&name) {
            let body = vec![
                Stmt::Let(
                    "out".into(),
                    Expr {
                        ty: lowered.clone(),
                        kind: Kind::Array(Vec::new()),
                    },
                ),
                Stmt::For {
                    index: None,
                    item: "x".into(),
                    items: local("a", lowered.clone()),
                    body: vec![Stmt::Push(local("out", lowered.clone()), copy)],
                },
                Stmt::Return(local("out", lowered.clone())),
            ];
            self.instances.borrow_mut().helpers.insert(
                name.clone(),
                Function {
                    name: name.clone(),
                    params: vec![("a".into(), lowered.clone())],
                    result: lowered.clone(),
                    body,
                },
            );
        }
        Ok(Some(Expr {
            ty: lowered.clone(),
            kind: Kind::Call(name, vec![x]),
        }))
    }

    /// A generated function cloning an `Option<inner>` lowered to `lowered`.
    fn option_clone_helper(
        &self,
        inner: ty::Ty<'tcx>,
        lowered: &Type,
        span: Span,
    ) -> Result<Option<String>> {
        let Type::Optional(payload_ty) = lowered else {
            return Ok(None);
        };
        let name = format!("__port_clone_{}", encode::digest(&lowered.baml().to_string()));
        if self.instances.borrow().helpers.contains_key(&name) {
            return Ok(Some(name));
        }
        let present = local("a", (**payload_ty).clone());
        // Nested options box their payload in a class; see `some_class`.
        let some = match self.some_payload(lowered) {
            // An empty class has nothing to copy.
            Some((_, Type::Unit)) => {
                self.identity_helper(&name, lowered);
                return Ok(Some(name));
            }
            Some((class, payload)) => {
                let field = Expr {
                    ty: payload,
                    kind: Kind::Field(Box::new(present), "value".into()),
                };
                let Some(copy) = self.value_clone(inner, field, span)? else {
                    return Ok(None);
                };
                Expr {
                    ty: (**payload_ty).clone(),
                    kind: Kind::Construct(class, vec![("value".into(), copy)]),
                }
            }
            None => match self.value_clone(inner, present, span)? {
                Some(copy) => copy,
                None => return Ok(None),
            },
        };
        let none = || Expr {
            ty: lowered.clone(),
            kind: Kind::Null,
        };
        let is_none = Expr {
            ty: Type::Bool,
            kind: Kind::Binary("==", Box::new(local("a", lowered.clone())), Box::new(none())),
        };
        self.instances.borrow_mut().helpers.insert(
            name.clone(),
            Function {
                name: name.clone(),
                params: vec![("a".into(), lowered.clone())],
                result: lowered.clone(),
                body: vec![
                    Stmt::If(is_none, vec![Stmt::Return(none())]),
                    Stmt::Return(some),
                ],
            },
        );
        Ok(Some(name))
    }

    /// A generated deep copy of the ADT `t` when its `Clone` impl is
    /// derived: each stored field is cloned into a new instance of the same
    /// variant. One function per type lets recursive types copy recursively.
    pub(crate) fn derived_clone_helper(
        &self,
        t: ty::Ty<'tcx>,
        span: Span,
    ) -> Result<Option<String>> {
        let ty::Adt(def, args) = t.kind() else {
            return Ok(None);
        };
        let Some(clone_trait) = self.tcx.lang_items().clone_trait() else {
            return Ok(None);
        };
        if !def.did().is_local() || !self.derives(def.did(), clone_trait) {
            return Ok(None);
        }
        let lowered = self.ty(t, span)?;
        if !matches!(lowered, Type::Named(_)) {
            return Ok(None);
        }
        let name = format!("__port_clone_{}", encode::digest(&lowered.baml().to_string()));
        if self.instances.borrow().helpers.contains_key(&name) {
            return Ok(Some(name));
        }
        self.identity_helper(&name, &lowered);
        let body = (|| -> Result<Option<Expr>> {
            let rebuild = |variant: &ty::VariantDef,
                           class: String,
                           field: &dyn Fn(&str, &Type) -> Expr|
             -> Result<Option<Expr>> {
                let mut fields = Vec::new();
                for (f, rust, field_ty) in self.stored_fields(variant, args, span)? {
                    let Some(copy) = self.value_clone(rust, field(&f, &field_ty), span)? else {
                        return Ok(None);
                    };
                    fields.push((f, copy));
                }
                Ok(Some(Expr {
                    ty: lowered.clone(),
                    kind: Kind::Construct(class, fields),
                }))
            };
            if def.is_struct() {
                let class = self.class(t, Res::Def(DefKind::Struct, def.did()), span)?;
                return rebuild(def.non_enum_variant(), class, &|f, field_ty| Expr {
                    ty: field_ty.clone(),
                    kind: Kind::Field(Box::new(local("a", lowered.clone())), f.into()),
                });
            }
            let mut arms = Vec::new();
            for variant in def.variants() {
                let class = self.class(t, Res::Def(DefKind::Variant, variant.def_id), span)?;
                let bindings = self
                    .stored_fields(variant, args, span)?
                    .into_iter()
                    .map(|(f, _, _)| (f.clone(), Pattern::Binding(format!("v_{f}"), None)))
                    .collect();
                let Some(copy) = rebuild(variant, class.clone(), &|f, field_ty| {
                    local(&format!("v_{f}"), field_ty.clone())
                })?
                else {
                    return Ok(None);
                };
                arms.push(MatchArm {
                    pattern: Pattern::Class(class, bindings),
                    guard: None,
                    body: ArmBody::Value(copy),
                });
            }
            Ok(Some(Expr {
                ty: lowered.clone(),
                kind: Kind::Match(Box::new(local("a", lowered.clone())), arms),
            }))
        })();
        let mut instances = self.instances.borrow_mut();
        match body {
            Ok(Some(body)) => {
                instances.helpers.insert(
                    name.clone(),
                    Function {
                        name: name.clone(),
                        params: vec![("a".into(), lowered.clone())],
                        result: lowered,
                        body: vec![Stmt::Return(body)],
                    },
                );
                Ok(Some(name))
            }
            other => {
                instances.helpers.remove(&name);
                other.map(|_| None)
            }
        }
    }

    /// The body of a derived `Clone::clone` impl being transpiled: a call to
    /// the type's deep copy, which agrees with the derived field-wise clone
    /// and, for `Copy` types, with the derived `*self`.
    pub(crate) fn derived_clone_body(&self, params: &[(String, Type)]) -> Result<Option<Vec<Stmt>>> {
        let id = self.instance.def_id();
        let Some(clone_trait) = self.tcx.lang_items().clone_trait() else {
            return Ok(None);
        };
        let Some(owner) = self.tcx.impl_of_assoc(id) else {
            return Ok(None);
        };
        if self.tcx.item_name(id) != sym::clone
            || self.tcx.impl_opt_trait_id(owner) != Some(clone_trait)
            || !self.tcx.is_automatically_derived(owner)
        {
            return Ok(None);
        }
        let [(receiver, receiver_ty)] = params else {
            return Ok(None);
        };
        let span = self.tcx.def_span(id);
        let t = self.specialize(
            self.tcx.type_of(owner).instantiate_identity().skip_normalization(),
            span,
        )?;
        let Some(helper) = self.derived_clone_helper(t, span)? else {
            return Ok(None);
        };
        Ok(Some(vec![Stmt::Return(Expr {
            ty: receiver_ty.clone(),
            kind: Kind::Call(helper, vec![local(receiver, receiver_ty.clone())]),
        })]))
    }

    /// Reserves `name` for a helper copying `t` by assignment; recursive
    /// helpers replace it once their bodies are built.
    fn identity_helper(&self, name: &str, t: &Type) {
        self.instances.borrow_mut().helpers.insert(
            name.into(),
            Function {
                name: name.into(),
                params: vec![("a".into(), t.clone())],
                result: t.clone(),
                body: vec![Stmt::Return(local("a", t.clone()))],
            },
        );
    }
}
