//! Iterator pipelines over sequences that a consumer drains completely.
//! Rust adapters are lazy and interleave with their consumer; a consumer
//! without effects that visits every element observes the same values when
//! the adapted elements are computed first, so such pipelines lower to BAML
//! array operations. Adapters elsewhere, such as a `for` loop head, stay
//! unsupported because the interleaving would be visible.
use rustc_middle::ty::TyCtxt;
use rustc_span::Symbol;

use crate::{
    Builtin, Builtins, E, Lower, Result,
    ir::{Expr, Kind, Stmt, Type},
    local,
};

pub fn register(tcx: TyCtxt<'_>, ids: &mut Builtins) {
    let Some(iterator) = tcx.lang_items().iterator_trait() else {
        return;
    };
    for (name, op) in [
        ("max", Builtin::IterMax),
        ("min", Builtin::IterMin),
        ("sum", Builtin::IterSum),
        ("take", Builtin::IterTake),
    ] {
        if let Some(item) = tcx
            .associated_items(iterator)
            .in_definition_order()
            .find(|item| item.opt_name() == Some(Symbol::intern(name)))
        {
            ids.calls.insert(item.def_id, op);
        }
    }
}

impl<'tcx> Lower<'_, 'tcx> {
    /// The elements an iterator expression yields, as a BAML array, when it
    /// is a sequence or a chain of `map` and `take` over one.
    pub(crate) fn drained_elements(&self, iter: &hir::Expr<'_>) -> Result<Option<Expr>> {
        if let Some(items) = self.owned_sequence(iter)? {
            return Ok(Some(items));
        }
        let (inner, rest) = match iter.kind {
            E::MethodCall(_, inner, rest, _) => (inner, rest),
            _ => return Ok(None),
        };
        let op = self.builtin(iter);
        if !matches!(op, Some(Builtin::IterMap | Builtin::IterTake)) {
            return Ok(None);
        }
        let Some(items) = self.drained_elements(inner)? else {
            return Ok(None);
        };
        let mapper = match (op, rest) {
            // BAML's `slice` clamps its end, as `take` stops at the end.
            (Some(Builtin::IterTake), [count]) => {
                let count = self.expr(count)?;
                return Ok(Some(Expr {
                    ty: items.ty.clone(),
                    kind: Kind::Method(
                        Box::new(items),
                        "slice",
                        vec![
                            Expr {
                                ty: Type::Int,
                                kind: Kind::Integer(0),
                            },
                            count,
                        ],
                    ),
                }));
            }
            (Some(Builtin::IterMap), [mapper]) => mapper,
            _ => return Ok(None),
        };
        let element = match &items.ty {
            Type::Array(element) => (**element).clone(),
            Type::Bytes => Type::Byte,
            Type::IntVec => Type::Int,
            Type::Chars => Type::Char,
            _ => return Ok(None),
        };
        let param = format!("__port_element_{}", iter.hir_id.local_id.as_u32());
        let mapped = self.apply_callable(mapper, local(&param, element.clone()), &Type::Unit)?;
        let output = mapped.ty.clone();
        Ok(Some(Expr {
            ty: Type::Array(Box::new(output.clone())),
            kind: Kind::Method(
                Box::new(items),
                "map",
                vec![Expr {
                    ty: Type::Function(vec![element], Box::new(output)),
                    kind: Kind::Lambda(vec![param], vec![Stmt::Return(mapped)]),
                }],
            ),
        }))
    }

    /// `max`, `min` and `sum` of integers over a drained pipeline.
    pub(crate) fn drain(
        &self,
        op: Builtin,
        iter: &hir::Expr<'_>,
        result: &Type,
    ) -> Result<Option<Kind>> {
        let Some(items) = self.drained_elements(iter)? else {
            return Ok(None);
        };
        let integers = matches!(&items.ty, Type::IntVec | Type::Bytes)
            || matches!(&items.ty, Type::Array(element) if matches!(**element, Type::Int | Type::Byte));
        let tag = iter.hir_id.local_id.as_u32();
        let name = format!("__port_drained_{tag}");
        let items_ty = items.ty.clone();
        let all = || local(&name, items_ty.clone());
        let int = |value| Expr {
            ty: Type::Int,
            kind: Kind::Integer(value),
        };
        let kind = match op {
            Builtin::IterSum if integers => Kind::Method(Box::new(items), "sum", vec![]),
            Builtin::IterMax | Builtin::IterMin if integers => {
                let (acc, x) = (format!("__port_acc_{tag}"), format!("__port_x_{tag}"));
                let pick = if op == Builtin::IterMax {
                    Kind::Max(Box::new(local(&acc, Type::Int)), Box::new(local(&x, Type::Int)))
                } else {
                    Kind::Min(Box::new(local(&acc, Type::Int)), Box::new(local(&x, Type::Int)))
                };
                let first = Expr {
                    ty: Type::Int,
                    kind: Kind::Index(Box::new(all()), Box::new(int(0))),
                };
                let folded = Expr {
                    ty: Type::Int,
                    kind: Kind::Method(
                        Box::new(all()),
                        "reduce",
                        vec![
                            Expr {
                                ty: Type::Function(
                                    vec![Type::Int, Type::Int],
                                    Box::new(Type::Int),
                                ),
                                kind: Kind::Lambda(
                                    vec![acc, x],
                                    vec![Stmt::Return(Expr { ty: Type::Int, kind: pick })],
                                ),
                            },
                            first,
                        ],
                    ),
                };
                let empty = Expr {
                    ty: Type::Bool,
                    kind: Kind::Binary(
                        "==",
                        Box::new(Expr {
                            ty: Type::Int,
                            kind: Kind::Length(Box::new(all())),
                        }),
                        Box::new(int(0)),
                    ),
                };
                Kind::Block(
                    vec![Stmt::Let(name.clone(), items)],
                    Box::new(Expr {
                        ty: result.clone(),
                        kind: Kind::Select(
                            Box::new(empty),
                            Box::new(Expr {
                                ty: result.clone(),
                                kind: Kind::Null,
                            }),
                            Box::new(folded),
                        ),
                    }),
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(kind))
    }
}
