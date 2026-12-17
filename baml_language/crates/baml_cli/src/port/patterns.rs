//! Pattern lowering uses the resolved variant or range definition, never
//! the spelling of a constructor at the use site.
use hir::{PatKind, attrs::lang_items::LangItem, def::DefKind, def_id::DefId};
use rustc_middle::ty::{self, Instance, TypingEnv};
use rustc_span::{Span, sym};

use crate::{
    Builtin, E, LitKind, Lower, Result,
    ir::{ArmBody, Expr, Kind, MatchArm, Pattern, Stmt, Type},
};

pub(super) fn local(name: &str, ty: Type) -> Expr {
    Expr {
        ty,
        kind: Kind::Local(name.to_owned()),
    }
}

/// Splits `stmts` at the first `let ... else`, returning the statements
/// before it, and the binding with the statements after it.
pub(super) fn split_let_else<'a, 'hir>(
    stmts: &'a [hir::Stmt<'hir>],
) -> (
    &'a [hir::Stmt<'hir>],
    Option<(&'hir hir::LetStmt<'hir>, &'a [hir::Stmt<'hir>])>,
) {
    for (i, stmt) in stmts.iter().enumerate() {
        if let hir::StmtKind::Let(local) = stmt.kind
            && local.els.is_some()
        {
            return (&stmts[..i], Some((local, &stmts[i + 1..])));
        }
    }
    (stmts, None)
}

fn boolean(op: &'static str, lhs: Expr, rhs: Expr) -> Expr {
    Expr {
        ty: Type::Bool,
        kind: Kind::Binary(op, Box::new(lhs), Box::new(rhs)),
    }
}

fn present(name: &str, ty: Type) -> Expr {
    boolean(
        "!=",
        local(name, ty.clone()),
        Expr {
            ty,
            kind: Kind::Null,
        },
    )
}

impl<'tcx> Lower<'_, 'tcx> {
    pub(super) fn is_byte_cow(&self, t: ty::Ty<'tcx>) -> bool {
        matches!(t.peel_refs().kind(),ty::Adt(def,args)
            if self.builtins.types.get(&def.did()) == Some(&crate::Adt::Cow)
            && matches!(args.type_at(1).kind(),ty::Slice(t) if *t == self.tcx.types.u8))
    }

    /// Match arms reading the bytes of a byte `Cow` of either variant.
    pub(super) fn cow_byte_arms(&self, cow: ty::Ty<'tcx>, span: Span) -> Result<Vec<MatchArm>> {
        let ty::Adt(def, _) = cow.peel_refs().kind() else {
            return Err(self.error(span, "byte Cow"));
        };
        let name = "__port_bytes";
        def.variants()
            .iter()
            .map(|variant| {
                let tag = self.class(
                    cow,
                    hir::def::Res::Def(DefKind::Variant, variant.def_id),
                    span,
                )?;
                Ok(MatchArm {
                    pattern: Pattern::Class(
                        tag,
                        vec![("item0".into(), Pattern::Binding(name.into(), None))],
                    ),
                    guard: None,
                    body: ArmBody::Value(local(name, Type::Bytes)),
                })
            })
            .collect()
    }

    // Cow preserves its variant for matches, but borrows and equality use
    // the underlying bytes irrespective of whether they are owned.
    pub(super) fn byte_value(&self, e: &hir::Expr<'_>) -> Result<Expr> {
        let value = self.expr(e)?;
        let t = self.specialize(self.types.expr_ty(e), e.span)?.peel_refs();
        let (cow, nullable) = match t.kind() {
            ty::Adt(def, args) if Some(def.did()) == self.tcx.lang_items().option_type() => {
                (args.type_at(0), true)
            }
            _ => (t, false),
        };
        if !self.is_byte_cow(cow) {
            return Ok(value);
        }
        let mut arms = self.cow_byte_arms(cow, e.span)?;
        let ty = if nullable {
            let ty = Type::Optional(Box::new(Type::Bytes));
            let null = || Expr {
                ty: ty.clone(),
                kind: Kind::Null,
            };
            arms.push(MatchArm {
                pattern: Pattern::Literal(null()),
                guard: None,
                body: ArmBody::Value(null()),
            });
            ty
        } else {
            Type::Bytes
        };
        Ok(Expr {
            ty,
            kind: Kind::Match(Box::new(value), arms),
        })
    }

    pub(super) fn result_method(
        &self,
        input: &hir::Expr<'_>,
        op: Builtin,
        result: &Type,
    ) -> Result<Kind> {
        let value = self.expr(input)?;
        let tag = if matches!(op, Builtin::IsErr | Builtin::UnwrapErr) {
            LangItem::ResultErr
        } else {
            LangItem::ResultOk
        };
        let id = self
            .tcx
            .lang_items()
            .get(tag)
            .ok_or_else(|| self.error(input.span, "missing Result variant"))?;
        let class = self.class(
            self.types.expr_ty(input),
            hir::def::Res::Def(DefKind::Variant, id),
            input.span,
        )?;
        let name = "__port_value";
        let (fields, yes, no) = if matches!(op, Builtin::IsErr | Builtin::IsOk) {
            (
                vec![],
                Expr {
                    ty: Type::Bool,
                    kind: Kind::Bool(true),
                },
                Expr {
                    ty: Type::Bool,
                    kind: Kind::Bool(false),
                },
            )
        } else {
            let message = match op {
                Builtin::Unwrap => "unwrap on Err".to_string(),
                Builtin::UnwrapErr => "unwrap_err on Ok".to_string(),
                _ => self.literal_message(input, op)?,
            };
            let (fields, value) = if *result == Type::Unit {
                (
                    vec![],
                    Expr {
                        ty: Type::Unit,
                        kind: Kind::Null,
                    },
                )
            } else {
                (
                    vec![("item0".into(), Pattern::Binding(name.into(), None))],
                    local(name, result.clone()),
                )
            };
            (
                fields,
                value,
                Expr {
                    ty: result.clone(),
                    kind: Kind::Panic(message),
                },
            )
        };
        let arm = |pattern, value| MatchArm {
            pattern,
            guard: None,
            body: ArmBody::Value(value),
        };
        Ok(Kind::Match(
            Box::new(value),
            vec![
                arm(Pattern::Class(class, fields), yes),
                arm(Pattern::Wildcard, no),
            ],
        ))
    }

    /// The message of `expect("...")`, the call `input` is the receiver of.
    fn literal_message(&self, input: &hir::Expr<'_>, op: Builtin) -> Result<String> {
        let parent = self.tcx.parent_hir_node(input.hir_id);
        if op == Builtin::Expect
            && let hir::Node::Expr(call) = parent
            && let E::MethodCall(_, _, [message], _) = call.kind
            && let E::Lit(lit) = message.kind
            && let LitKind::Str(text, _) = lit.node
        {
            return Ok(text.to_string());
        }
        Err(self.error(input.span, "expect message"))
    }

    pub(super) fn range_iter(&self, head: &hir::Expr<'_>) -> Result<Expr> {
        let (lo, hi, inclusive) = match head.kind {
            E::Struct(path, [lo, hi], _)
                if self
                    .types
                    .qpath_res(path, head.hir_id)
                    .opt_def_id()
                    .is_some_and(|id| self.tcx.is_lang_item(id, LangItem::Range))
                    && lo.ident.name == sym::start
                    && hi.ident.name == sym::end =>
            {
                (lo.expr, hi.expr, false)
            }
            E::Call(fun, [lo, hi])
                if let E::Path(ref path) = fun.kind
                    && self
                        .types
                        .qpath_res(path, fun.hir_id)
                        .opt_def_id()
                        .is_some_and(|id| {
                            self.tcx.is_lang_item(id, LangItem::RangeInclusiveNew)
                        }) =>
            {
                (lo, hi, true)
            }
            _ => return Err(self.error(head.span, "non-range iterator")),
        };
        let lo = self.expr(lo)?;
        let hi = self.expr(hi)?;
        if !matches!(lo.ty, Type::Int | Type::Byte) || hi.ty != lo.ty {
            return Err(self.error(head.span, "non-integer range"));
        }
        Ok(Expr {
            ty: Type::Named("baml.iter.Range".into()),
            kind: Kind::RangeIter(Box::new(lo), Box::new(hi), inclusive),
        })
    }

    pub(super) fn variant(&self, id: DefId) -> Option<LangItem> {
        let variant = if matches!(self.tcx.def_kind(id), DefKind::Ctor(..)) {
            self.tcx.parent(id)
        } else {
            id
        };
        self.tcx.lang_items().from_def_id(variant)
    }

    pub(super) fn byte_slice(&self, base: &hir::Expr<'_>, index: &hir::Expr<'_>) -> Result<Kind> {
        let (path, fields) = match index.kind {
            E::Struct(path, fields, _) => (path, fields),
            E::Path(ref path) => (path, &[][..]),
            _ => return Err(self.error(index.span, "byte slice bounds")),
        };
        let id = self.types.qpath_res(path, index.hir_id).opt_def_id();
        let bounds = match (
            id.and_then(|id| self.tcx.lang_items().from_def_id(id)),
            fields,
        ) {
            (Some(LangItem::Range), [start, end])
                if start.ident.name == sym::start && end.ident.name == sym::end =>
            {
                (Some(self.expr(start.expr)?), Some(self.expr(end.expr)?))
            }
            (Some(LangItem::RangeTo), [end]) => (None, Some(self.expr(end.expr)?)),
            (Some(LangItem::RangeFrom), [start]) => (Some(self.expr(start.expr)?), None),
            (Some(LangItem::RangeFull), []) => (None, None),
            _ => return Err(self.error(index.span, "byte slice range")),
        };
        let source = self.expr(base)?;
        let text = source.ty == Type::String;
        let data = if text {
            Expr {
                ty: Type::Bytes,
                kind: Kind::Method(Box::new(source), "to_utf8", vec![]),
            }
        } else {
            source
        };
        let slice = Kind::Slice(
            Box::new(data),
            bounds.0.map(Box::new),
            bounds.1.map(Box::new),
        );
        if text {
            Ok(Kind::StaticCall(
                "string",
                "from_utf8",
                vec![Expr {
                    ty: Type::Bytes,
                    kind: slice,
                }],
            ))
        } else {
            Ok(slice)
        }
    }

    pub(super) fn option_method(
        &self,
        input: &hir::Expr<'_>,
        op: Builtin,
        default: Option<&hir::Expr<'_>>,
        result: &Type,
    ) -> Result<Kind> {
        let value = self.expr(input)?;
        let name = format!("__port_option_{}", input.hir_id.local_id.as_u32());
        let present = present(&name, value.ty.clone());
        let payload = match self.some_payload(&value.ty) {
            Some((_, Type::Unit)) => None,
            Some((class, payload)) => Some(Expr {
                ty: payload,
                kind: Kind::Field(Box::new(local(&name, Type::Named(class))), "value".into()),
            }),
            None => Some(local(&name, result.clone())),
        };
        let mut setup = vec![Stmt::Let(name, value)];
        let fallback = match op {
            Builtin::OptionIsSome => return Ok(Kind::Block(setup, Box::new(present))),
            Builtin::OptionIsNone => {
                let absent = Expr {
                    ty: Type::Bool,
                    kind: Kind::Not(Box::new(present)),
                };
                return Ok(Kind::Block(setup, Box::new(absent)));
            }
            Builtin::OptionUnwrap | Builtin::OptionExpect => Expr {
                ty: result.clone(),
                kind: Kind::Panic(match default.map(|m| &m.kind) {
                    Some(E::Lit(lit)) if let LitKind::Str(message, _) = lit.node => {
                        message.to_string()
                    }
                    _ => "called `Option::unwrap()` on a `None` value".into(),
                }),
            },
            Builtin::OptionUnwrapOrDefault => Expr {
                ty: result.clone(),
                kind: crate::zero_value(result)
                    .ok_or_else(|| self.error(input.span, "default of option payload"))?,
            },
            Builtin::UnwrapOr => {
                // Rust evaluates the default even when the option is Some.
                let default = default.ok_or_else(|| self.error(input.span, "unwrap_or"))?;
                let other = format!("__port_default_{}", input.hir_id.local_id.as_u32());
                setup.push(Stmt::Let(other.clone(), self.expr(default)?));
                local(&other, result.clone())
            }
            _ => return Err(self.error(input.span, "option method")),
        };
        let payload = payload.ok_or_else(|| self.error(input.span, "unit option payload"))?;
        let select = Expr {
            ty: result.clone(),
            kind: Kind::Select(Box::new(present), Box::new(payload), Box::new(fallback)),
        };
        Ok(Kind::Block(setup, Box::new(select)))
    }

    pub(super) fn map_option(
        &self,
        input: &hir::Expr<'_>,
        default: Option<&hir::Expr<'_>>,
        mapper: &hir::Expr<'_>,
        result_ty: &Type,
    ) -> Result<Kind> {
        let value = self.expr(input)?;
        let Type::Optional(inner) = &value.ty else {
            return Err(self.error(input.span, "non-option map_or"));
        };
        let name = format!("__port_some_{}", input.hir_id.local_id.as_u32());
        let arg = match self.some_payload(&value.ty) {
            Some((_, Type::Unit)) => return Err(self.error(input.span, "unit option callback")),
            Some((class, payload)) => Expr {
                ty: payload,
                kind: Kind::Field(Box::new(local(&name, Type::Named(class))), "value".into()),
            },
            None => local(&name, *inner.clone()),
        };
        let mapped = self.apply_callable(mapper, arg, result_ty)?;
        // Rust evaluates the default even when the option is Some.
        let fallback = match default {
            Some(default) => self.expr(default)?,
            None if *result_ty == Type::Bool => Expr {
                ty: Type::Bool,
                kind: Kind::Bool(false),
            },
            None => Expr {
                ty: result_ty.clone(),
                kind: Kind::Null,
            },
        };
        let other = format!("__port_default_{}", input.hir_id.local_id.as_u32());
        let select = Expr {
            ty: result_ty.clone(),
            kind: Kind::Select(
                Box::new(present(&name, value.ty.clone())),
                Box::new(mapped),
                Box::new(local(&other, fallback.ty.clone())),
            ),
        };
        Ok(Kind::Block(
            vec![Stmt::Let(name, value), Stmt::Let(other, fallback)],
            Box::new(select),
        ))
    }

    /// `option.ok_or(error)`, which evaluates `error` first, or
    /// `option.ok_or_else(f)`, which calls `f` only for `None`.
    pub(super) fn option_ok_or(
        &self,
        input: &hir::Expr<'_>,
        error: &hir::Expr<'_>,
        lazy: bool,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let span = call.span;
        let target = self.specialize(self.types.expr_ty(call), span)?;
        let result = self.ty(target, span)?;
        let variant = |item| -> Result<String> {
            let id = self
                .tcx
                .lang_items()
                .get(item)
                .ok_or_else(|| self.error(span, "missing Result variant"))?;
            self.class(target, hir::def::Res::Def(DefKind::Variant, id), span)
        };
        let value = self.expr(input)?;
        let Type::Optional(inner) = value.ty.clone() else {
            return Err(self.error(input.span, "non-option ok_or"));
        };
        let tag = call.hir_id.local_id.as_u32();
        let (name, other) = (format!("__port_some_{tag}"), format!("__port_error_{tag}"));
        let payload = match self.some_payload(&value.ty) {
            Some((_, Type::Unit)) => None,
            Some((class, payload)) => Some(Expr {
                ty: payload,
                kind: Kind::Field(Box::new(local(&name, Type::Named(class))), "value".into()),
            }),
            None => Some(local(&name, *inner)),
        };
        let option_ty = value.ty.clone();
        let mut setup = vec![Stmt::Let(name.clone(), value)];
        let error = if lazy {
            self.call_nullary(error)?
        } else {
            let error = self.expr(error)?;
            let ty = error.ty.clone();
            setup.push(Stmt::Let(other.clone(), error));
            local(&other, ty)
        };
        let error_fields = if matches!(error.ty, Type::Unit) {
            vec![]
        } else {
            vec![("item0".into(), error)]
        };
        let construct = |class, fields| Expr {
            ty: result.clone(),
            kind: Kind::Construct(class, fields),
        };
        let select = Expr {
            ty: result.clone(),
            kind: Kind::Select(
                Box::new(present(&name, option_ty)),
                Box::new(construct(
                    variant(LangItem::ResultOk)?,
                    payload.map(|v| ("item0".into(), v)).into_iter().collect(),
                )),
                Box::new(construct(variant(LangItem::ResultErr)?, error_fields)),
            ),
        };
        Ok(Kind::Block(setup, Box::new(select)))
    }

    /// `f()` for a nullary callback: a closure (inlined) or a callable value.
    pub(super) fn call_nullary(&self, f: &hir::Expr<'_>) -> Result<Expr> {
        if let E::Closure(closure) = f.kind {
            let body = self.tcx.hir_body(closure.body);
            if !body.params.is_empty() {
                return Err(self.error(f.span, "callback parameters"));
            }
            return self.expr(body.value);
        }
        let callee = self.expr(f)?;
        let Type::Function(params, output) = callee.ty.clone() else {
            return Err(self.error(f.span, "callback function"));
        };
        if !params.is_empty() {
            return Err(self.error(f.span, "callback parameters"));
        }
        Ok(Expr {
            ty: *output,
            kind: Kind::Invoke(Box::new(callee), vec![]),
        })
    }

    /// `mapper(arg)` for a callback argument: a closure (inlined), a
    /// function path or a one-field constructor.
    pub(super) fn apply_callable(
        &self,
        mapper: &hir::Expr<'_>,
        arg: Expr,
        result_ty: &Type,
    ) -> Result<Expr> {
        Ok(match mapper.kind {
            E::Path(..)
                if self.builtin(mapper) == Some(Builtin::PathNew) && arg.ty == Type::String =>
            {
                Expr {
                    ty: Type::Bytes,
                    kind: Kind::Utf8Bytes(Box::new(arg)),
                }
            }
            E::Path(ref path)
                if let hir::def::Res::Def(kind @ DefKind::Ctor(_, hir::def::CtorKind::Fn), id) =
                    self.types.qpath_res(path, mapper.hir_id)
                    && self.variant(id).is_none() =>
            {
                // A one-field tuple struct or variant constructor.
                let signature = self
                    .specialize(self.types.expr_ty(mapper), mapper.span)?
                    .fn_sig(self.tcx);
                let output = self
                    .tcx
                    .instantiate_bound_regions_with_erased(signature)
                    .output();
                let class = self.class(output, hir::def::Res::Def(kind, id), mapper.span)?;
                Expr {
                    ty: self.ty(output, mapper.span)?,
                    kind: Kind::Construct(class, vec![("item0".into(), arg)]),
                }
            }
            E::Path(ref path) => {
                let id = self
                    .types
                    .qpath_res(path, mapper.hir_id)
                    .opt_def_id()
                    .filter(|&id| matches!(self.tcx.def_kind(id), DefKind::Fn | DefKind::AssocFn))
                    .ok_or_else(|| self.error(mapper.span, "callback function"))?;
                let instance = self.resolve(id, mapper)?;
                let kind = if self.transpiled(instance) {
                    self.call(instance, vec![arg])?
                } else if matches!(
                    self.builtins.calls.get(&id),
                    Some(Builtin::From | Builtin::Into)
                ) {
                    self.convert_callback(instance, arg, result_ty)
                        .ok_or_else(|| self.error(mapper.span, "callback conversion"))?
                } else {
                    self.builtin_values(instance.def_id(), vec![arg])
                        .ok_or_else(|| self.error(mapper.span, "callback function"))?
                };
                Expr {
                    ty: result_ty.clone(),
                    kind,
                }
            }
            E::Closure(closure) => {
                let body = self.tcx.hir_body(closure.body);
                let [param] = body.params else {
                    return Err(self.error(mapper.span, "callback parameters"));
                };
                let pat = match param.pat.kind {
                    PatKind::Ref(pat, _, hir::Mutability::Not) => pat,
                    _ => param.pat,
                };
                let bind = if matches!(pat.kind, PatKind::Tuple(..)) {
                    let mut guards = Vec::new();
                    let tuple = self.pattern(pat, false, &mut guards)?;
                    if !guards.is_empty() {
                        return Err(self.error(pat.span, "refutable closure pattern"));
                    }
                    Stmt::Destructure(tuple, arg)
                } else {
                    Stmt::Let(self.binding(pat)?, arg)
                };
                let result = self.expr(body.value)?;
                Expr {
                    ty: result.ty.clone(),
                    kind: Kind::Block(vec![bind], Box::new(result)),
                }
            }
            _ => return Err(self.error(mapper.span, "callback")),
        })
    }

    fn lang_item_arg<'hir>(
        &self,
        call: &'hir hir::Expr<'hir>,
        item: LangItem,
    ) -> Result<&'hir hir::Expr<'hir>> {
        if let E::Call(fun, [arg]) = call.kind
            && let E::Path(ref path) = fun.kind
            && let Some(id) = self.types.qpath_res(path, fun.hir_id).opt_def_id()
            && self.tcx.is_lang_item(id, item)
        {
            return Ok(arg);
        }
        Err(self.error(call.span, "unexpected ? desugaring"))
    }

    pub(super) fn try_value(
        &self,
        branch: &hir::Expr<'_>,
        returned: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let input = self.lang_item_arg(branch, LangItem::TryTraitBranch)?;
        self.lang_item_arg(returned, LangItem::TryTraitFromResidual)?;
        let span = branch.span;
        let source = self.specialize(self.types.expr_ty(input), span)?;
        // FromResidual's output identifies the return type even inside a closure.
        let target = self.specialize(self.types.expr_ty(returned), span)?;
        let (ty::Adt(def, args), ty::Adt(out, output)) = (source.kind(), target.kind()) else {
            return Err(self.error(span, "unsupported ? propagation"));
        };
        if def != out {
            return Err(self.error(span, "unsupported residual conversion"));
        }
        match self.builtins.types.get(&def.did()) {
            Some(crate::Adt::Option) => {
                let value = self.expr(input)?;
                match self.some_payload(&value.ty) {
                    Some((class, payload)) if payload != Type::Unit => Ok(Kind::Field(
                        Box::new(Expr {
                            ty: Type::Named(class),
                            kind: Kind::TryOption(Box::new(value)),
                        }),
                        "value".into(),
                    )),
                    _ => Ok(Kind::TryOption(Box::new(value))),
                }
            }
            Some(crate::Adt::Result) => {
                let value = self.expr(input)?;
                let result = self.ty(target, span)?;
                let class = |ty, item| {
                    let id = self
                        .tcx
                        .lang_items()
                        .get(item)
                        .ok_or_else(|| self.error(span, "missing Result variant"))?;
                    self.class(ty, hir::def::Res::Def(DefKind::Variant, id), span)
                };
                // A `()` payload is not stored, so there is nothing to bind.
                let payload = |t: ty::Ty<'tcx>| -> Vec<(String, Pattern)> {
                    if t.is_unit() {
                        vec![]
                    } else {
                        vec![("item0".into(), Pattern::Binding("__port_try".into(), None))]
                    }
                };
                let arm = |tag, fields, body| MatchArm {
                    pattern: Pattern::Class(tag, fields),
                    guard: None,
                    body,
                };
                let ok = if args.type_at(0).is_unit() {
                    Expr {
                        ty: Type::Unit,
                        kind: Kind::Null,
                    }
                } else {
                    local("__port_try", self.ty(args.type_at(0), span)?)
                };
                let err_fields = if args.type_at(1).is_unit() {
                    vec![]
                } else {
                    let error = local("__port_try", self.ty(args.type_at(1), span)?);
                    // `?` converts the error with `From`, which is the
                    // identity between equal types.
                    let error = if args.type_at(1) == output.type_at(1) {
                        error
                    } else {
                        self.convert_error(error, args.type_at(1), output.type_at(1), branch)?
                    };
                    vec![("item0".into(), error)]
                };
                let err = Expr {
                    ty: result,
                    kind: Kind::Construct(class(target, LangItem::ResultErr)?, err_fields),
                };
                Ok(Kind::Match(
                    Box::new(value),
                    vec![
                        arm(
                            class(source, LangItem::ResultOk)?,
                            payload(args.type_at(0)),
                            ArmBody::Value(ok),
                        ),
                        arm(
                            class(source, LangItem::ResultErr)?,
                            payload(args.type_at(1)),
                            ArmBody::Statements(vec![Stmt::Return(err)]),
                        ),
                    ],
                ))
            }
            _ => Err(self.error(span, "unsupported ? propagation")),
        }
    }

    /// `<target as From<source>>::from(error)`.
    fn convert_error(
        &self,
        error: Expr,
        source: ty::Ty<'tcx>,
        target: ty::Ty<'tcx>,
        at: &hir::Expr<'_>,
    ) -> Result<Expr> {
        let span = at.span;
        if self.is_anyhow(target) {
            let message = self.display_value(error, source, span, at.hir_id.local_id.as_u32())?;
            return Ok(Expr {
                ty: self.ty(target, span)?,
                kind: crate::builtins::anyhow_error(message, Vec::new()),
            });
        }
        let instance = self
            .builtins
            .from
            .and_then(|from| {
                Instance::try_resolve(
                    self.tcx,
                    TypingEnv::fully_monomorphized(),
                    from,
                    self.tcx.mk_args(&[target.into(), source.into()]),
                )
                .ok()
                .flatten()
            })
            .filter(|&instance| self.transpiled(instance))
            .ok_or_else(|| self.error(span, "Result error conversion"))?;
        Ok(Expr {
            ty: self.ty(target, span)?,
            kind: self.call(instance, vec![error])?,
        })
    }

    /// Whether a block's value is never produced: its tail, or its last
    /// statement when it has none, diverges. A diverging block coerced to
    /// its context's type does not have type `!` itself.
    pub(super) fn diverges(&self, e: &hir::Expr<'_>) -> bool {
        if self.types.expr_ty(e).is_never() {
            return true;
        }
        let E::Block(block, None) = e.kind else {
            return false;
        };
        match (block.expr, block.stmts.last()) {
            (Some(tail), _) => self.diverges(tail),
            (None, Some(stmt)) => match stmt.kind {
                hir::StmtKind::Expr(x) | hir::StmtKind::Semi(x) => self.diverges(x),
                _ => false,
            },
            (None, None) => false,
        }
    }

    pub(super) fn match_value(&self, input: &hir::Expr<'_>, arms: &[hir::Arm<'_>]) -> Result<Kind> {
        // parse::<u32>() has a nullable BAML equivalent only when the error
        // payload isn't observed. Other Results keep both tagged variants.
        let (value, parsed) = if let E::MethodCall(_, text, [], _) = input.kind
            && self.builtin(input) == Some(Builtin::Parse)
            && let ty::Adt(_, args) = self.types.expr_ty(input).kind()
            && args.type_at(0) == self.tcx.types.u32
        {
            (
                Expr {
                    ty: Type::Optional(Box::new(Type::Int)),
                    kind: Kind::ParseU32(Box::new(self.expr(text)?)),
                },
                true,
            )
        } else {
            (self.expr(input)?, false)
        };
        let mut lowered = Vec::new();
        for arm in arms {
            let mut guards = Vec::new();
            let pattern = self.pattern(arm.pat, parsed, &mut guards)?;
            if let Some(guard) = arm.guard {
                guards.push(self.expr(guard)?);
            }
            let guard = guards.into_iter().reduce(|a, b| boolean("&&", a, b));
            let ty = self.types.expr_ty(arm.body);
            let body = if ty.is_never() || ty.is_unit() || self.diverges(arm.body) {
                ArmBody::Statements(if matches!(arm.body.kind, E::Block(..)) {
                    self.block(arm.body, false)?
                } else {
                    vec![self.statement(arm.body)?]
                })
            } else {
                ArmBody::Value(self.expr(arm.body)?)
            };
            lowered.push(MatchArm {
                pattern,
                guard,
                body,
            });
        }
        Ok(Kind::Match(Box::new(value), lowered))
    }

    /// `let pat = init else { diverge };` as a match whose `pat` arm holds
    /// `matched`, the code that runs with the bindings in scope.
    pub(super) fn let_else(&self, local: &hir::LetStmt<'_>, matched: ArmBody) -> Result<Kind> {
        let (Some(init), Some(els)) = (local.init, local.els) else {
            return Err(self.error(local.span, "let-else"));
        };
        let mut guards = Vec::new();
        let pattern = self.pattern(local.pat, false, &mut guards)?;
        let guard = guards.into_iter().reduce(|a, b| boolean("&&", a, b));
        Ok(Kind::Match(
            Box::new(self.expr(init)?),
            vec![
                MatchArm {
                    pattern,
                    guard,
                    body: matched,
                },
                MatchArm {
                    pattern: Pattern::Wildcard,
                    guard: None,
                    body: ArmBody::Statements(self.block_statements(els, false)?),
                },
            ],
        ))
    }

    pub(super) fn pattern(
        &self,
        pat: &hir::Pat<'_>,
        parsed: bool,
        guards: &mut Vec<Expr>,
    ) -> Result<Pattern> {
        let source_ty = || self.types.node_type(pat.hir_id);
        let mut sub = |p| self.pattern(p, false, guards);
        match pat.kind {
            PatKind::Wild => Ok(Pattern::Wildcard),
            PatKind::Binding(_, _, _, nested) if !parsed => Ok(Pattern::Binding(
                self.binding(pat)?,
                nested.map(|p| sub(p).map(Box::new)).transpose()?,
            )),
            PatKind::TupleStruct(ref path, fields, rest) => {
                let res = self.types.qpath_res(path, pat.hir_id);
                let variant = res.opt_def_id().and_then(|id| self.variant(id));
                if parsed && variant == Some(LangItem::ResultErr) {
                    if !matches!(fields, [p] if matches!(p.kind, PatKind::Wild)) {
                        return Err(self.error(pat.span, "observed parse error"));
                    }
                    return Ok(Pattern::Literal(Expr {
                        ty: Type::Optional(Box::new(Type::Int)),
                        kind: Kind::Null,
                    }));
                }
                if variant == Some(LangItem::OptionSome)
                    && let Some((class, payload)) =
                        self.some_payload(&self.ty(source_ty(), pat.span)?)
                {
                    let [field] = fields else {
                        return Err(self.error(pat.span, "elided option payload"));
                    };
                    if payload != Type::Unit {
                        return Ok(Pattern::Class(class, vec![("value".into(), sub(field)?)]));
                    }
                    if !matches!(field.kind, PatKind::Wild | PatKind::Tuple([], _)) {
                        return Err(self.error(field.span, "bound unit payload"));
                    }
                    return Ok(Pattern::Class(class, vec![]));
                }
                if variant == Some(LangItem::OptionSome)
                    || (parsed && variant == Some(LangItem::ResultOk))
                {
                    let [field] = fields else {
                        return Err(self.error(pat.span, "elided option payload"));
                    };
                    let ty = self.ty(self.types.node_type(field.hir_id), field.span)?;
                    return Ok(match sub(field)? {
                        Pattern::Binding(name, None) => {
                            Pattern::Binding(name, Some(Box::new(Pattern::Type(ty))))
                        }
                        Pattern::Wildcard => Pattern::Type(ty),
                        other => other,
                    });
                }
                let class = self.class(source_ty(), res, pat.span)?;
                let count = match &self.instances.borrow().declarations[&class] {
                    crate::Declaration::Class(fields) => fields.len(),
                    crate::Declaration::Union(_) => {
                        return Err(self.error(pat.span, "union constructor"));
                    }
                };
                let mut lowered = Vec::new();
                for (i, p) in fields.iter().enumerate() {
                    if self.types.node_type(p.hir_id).is_unit() {
                        if !matches!(p.kind, PatKind::Wild | PatKind::Tuple([], _)) {
                            return Err(self.error(p.span, "bound unit field"));
                        }
                        continue;
                    }
                    let offset = if rest.as_opt_usize().is_some_and(|pos| pos <= i) {
                        count - fields.len()
                    } else {
                        0
                    };
                    lowered.push((format!("item{}", i + offset), sub(p)?));
                }
                let fields = lowered;
                Ok(Pattern::Class(class, fields))
            }
            PatKind::Struct(ref path, fields, _) => {
                let class = self.class(
                    source_ty(),
                    self.types.qpath_res(path, pat.hir_id),
                    pat.span,
                )?;
                let fields = fields
                    .iter()
                    .map(|f| Ok((f.ident.to_string(), sub(f.pat)?)))
                    .collect::<Result<_>>()?;
                Ok(Pattern::Class(class, fields))
            }
            PatKind::Expr(p) => match p.kind {
                hir::PatExprKind::Lit { .. } => Ok(Pattern::Literal(self.literal_pattern(p)?)),
                hir::PatExprKind::Path(ref path) => {
                    let res = self.types.qpath_res(path, p.hir_id);
                    if res.opt_def_id().and_then(|id| self.variant(id))
                        == Some(LangItem::OptionNone)
                    {
                        return Ok(Pattern::Literal(Expr {
                            ty: self.ty(source_ty(), pat.span)?,
                            kind: Kind::Null,
                        }));
                    }
                    Ok(Pattern::Class(
                        self.class(source_ty(), res, pat.span)?,
                        vec![],
                    ))
                }
            },
            PatKind::Tuple(items, rest) => {
                let mut patterns = items.iter().map(&mut sub).collect::<Result<Vec<_>>>()?;
                if let Some(pos) = rest.as_opt_usize() {
                    let ty::Tuple(types) = self.specialize(source_ty(), pat.span)?.kind() else {
                        return Err(self.error(pat.span, "tuple rest"));
                    };
                    patterns.splice(
                        pos..pos,
                        (items.len()..types.len()).map(|_| Pattern::Wildcard),
                    );
                }
                // Without a binding or wildcard, BAML reads a tuple of
                // literals as a tuple type test rather than a destructure.
                if !patterns
                    .iter()
                    .any(|p| matches!(p, Pattern::Binding(..) | Pattern::Wildcard))
                    && let Some(p) = patterns
                        .iter_mut()
                        .find(|p| matches!(p, Pattern::Literal(..) | Pattern::Or(..)))
                {
                    let inner = std::mem::replace(p, Pattern::Wildcard);
                    *p = Pattern::Binding(
                        format!("__port_tuple_{}", pat.hir_id.local_id.as_u32()),
                        Some(Box::new(inner)),
                    );
                }
                Ok(Pattern::Tuple(patterns))
            }
            PatKind::Slice(prefix, rest, suffix) => Ok(Pattern::Slice(
                prefix.iter().map(&mut sub).collect::<Result<_>>()?,
                rest.map(|p| match p.kind {
                    PatKind::Binding(_, _, _, Some(inner))
                        if matches!(inner.kind, PatKind::Wild) =>
                    {
                        Ok(Box::new(Pattern::Binding(self.binding(p)?, None)))
                    }
                    _ => sub(p).map(Box::new),
                })
                .transpose()?,
                suffix.iter().map(&mut sub).collect::<Result<_>>()?,
            )),
            PatKind::Ref(p, _, hir::Mutability::Not) => sub(p),
            PatKind::Or(alts) if !alts.iter().any(|p| matches!(p.kind, PatKind::Range(..))) => {
                let mut patterns = Vec::new();
                for alt in alts {
                    let mut nested = Vec::new();
                    patterns.push(self.pattern(alt, parsed, &mut nested)?);
                    if !nested.is_empty() {
                        return Err(self.error(pat.span, "nested range in alternative"));
                    }
                }
                Ok(Pattern::Or(patterns))
            }
            PatKind::Range(..) | PatKind::Or(..) => {
                let name = format!("__port_range_{}", pat.hir_id.local_id.as_u32());
                guards.push(self.range_guard(&name, pat)?);
                Ok(Pattern::Binding(name, None))
            }
            PatKind::Missing
            | PatKind::Never
            | PatKind::Deref(..)
            | PatKind::Guard(..)
            | PatKind::Ref(..)
            | PatKind::Binding(..)
            | PatKind::Err(..) => Err(self.error(pat.span, "pattern")),
        }
    }

    fn literal_pattern(&self, p: &hir::PatExpr<'_>) -> Result<Expr> {
        let hir::PatExprKind::Lit {
            lit,
            negated: false,
        } = p.kind
        else {
            return Err(self.error(p.span, "non-literal pattern bound"));
        };
        let (ty, kind) = match lit.node {
            LitKind::Byte(n) => (Type::Byte, Kind::Integer(n.into())),
            LitKind::Int(n, _) => (Type::Int, Kind::Integer(n.get())),
            LitKind::Bool(b) => (Type::Bool, Kind::Bool(b)),
            LitKind::Str(s, _) => (Type::String, Kind::String(s.to_string())),
            LitKind::Char(c) => (Type::Char, Kind::String(c.to_string())),
            _ => return Err(self.error(p.span, "pattern literal")),
        };
        Ok(Expr { ty, kind })
    }

    fn range_guard(&self, name: &str, pat: &hir::Pat<'_>) -> Result<Expr> {
        let ty = self.ty(self.types.node_type(pat.hir_id), pat.span)?;
        let value = || local(name, ty.clone());
        match pat.kind {
            PatKind::Expr(p) => Ok(boolean("==", value(), self.literal_pattern(p)?)),
            PatKind::Range(lo, hi, end) => {
                let mut bounds = Vec::new();
                if let Some(lo) = lo {
                    bounds.push(boolean(">=", value(), self.literal_pattern(lo)?));
                }
                if let Some(hi) = hi {
                    let op = match end {
                        hir::RangeEnd::Included => "<=",
                        hir::RangeEnd::Excluded => "<",
                    };
                    bounds.push(boolean(op, value(), self.literal_pattern(hi)?));
                }
                bounds
                    .into_iter()
                    .reduce(|a, b| boolean("&&", a, b))
                    .ok_or_else(|| self.error(pat.span, "empty range"))
            }
            PatKind::Or([first, rest @ ..]) => rest
                .iter()
                .try_fold(self.range_guard(name, first)?, |acc, p| {
                    Ok(boolean("||", acc, self.range_guard(name, p)?))
                }),
            PatKind::Or([])
            | PatKind::Wild
            | PatKind::Missing
            | PatKind::Binding(..)
            | PatKind::Struct(..)
            | PatKind::TupleStruct(..)
            | PatKind::Never
            | PatKind::Tuple(..)
            | PatKind::Deref(..)
            | PatKind::Ref(..)
            | PatKind::Guard(..)
            | PatKind::Slice(..)
            | PatKind::Err(..) => Err(self.error(pat.span, "range alternative")),
        }
    }
}
