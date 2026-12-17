//! Save rustc's parsed templates before AST lowering encodes them as bytecode.
use crate::{
    E, Lower, Result, Span, StmtKind, TyCtxt,
    ir::{Expr, Kind, Stmt, Type},
    patterns::local,
};
use hir::{attrs::lang_items::LangItem, def::DefKind};
use rustc_middle::ty::{Instance, TypingEnv};
use rustc_ast::{
    self as ast, FormatArgsPiece, FormatTrait,
    visit::{self, Visitor},
};
use std::collections::HashMap;

#[derive(Default)]
pub struct Templates(HashMap<Span, Vec<FormatArgsPiece>>);

impl Templates {
    pub fn collect(&mut self, tcx: TyCtxt<'_>) {
        self.visit_crate(&tcx.resolver_for_lowering().1.borrow());
    }
}

impl<'a> Visitor<'a> for Templates {
    fn visit_expr(&mut self, e: &'a ast::Expr) {
        if let ast::ExprKind::FormatArgs(fmt) = &e.kind {
            self.0
                .insert(e.span.with_parent(None), fmt.template.clone());
        }
        visit::walk_expr(self, e);
    }
}

impl<'tcx> Lower<'_, 'tcx> {
    /// `value`'s `Display` rendering as a BAML string.
    pub(super) fn display_string(&self, value: &hir::Expr<'_>) -> Result<Expr> {
        self.display_value(
            self.expr(value)?,
            self.types.expr_ty(value),
            value.span,
            value.hir_id.local_id.as_u32(),
        )
    }

    /// The `Display` rendering of `lowered`, a value of the Rust type `t`.
    /// `tag` names the temporaries it needs.
    pub(super) fn display_value(
        &self,
        lowered: Expr,
        t: rustc_middle::ty::Ty<'tcx>,
        span: Span,
        tag: u32,
    ) -> Result<Expr> {
        let string = |kind| Expr {
            ty: Type::String,
            kind,
        };
        Ok(match &lowered.ty {
            Type::String | Type::Char => lowered,
            // BAML renders integers in decimal and booleans as `true` or
            // `false`, like Rust's `Display`.
            Type::Int | Type::Bool => string(Kind::Method(Box::new(lowered), "to_string", vec![])),
            Type::Named(name)
                if name == crate::builtins::IO_ERROR || name == crate::builtins::ANYHOW_ERROR =>
            {
                string(Kind::Field(Box::new(lowered), "message".into()))
            }
            _ => {
                let t = self.specialize(t, span)?.peel_refs();
                let instance = self
                    .builtins
                    .display_fmt
                    .and_then(|fmt| {
                        Instance::try_resolve(
                            self.tcx,
                            TypingEnv::fully_monomorphized(),
                            fmt,
                            self.tcx.mk_args(&[t.into()]),
                        )
                        .ok()
                        .flatten()
                    })
                    .filter(|&instance| self.transpiled(instance))
                    .ok_or_else(|| self.error(span, "non-string Display argument"))?;
                // A user `Display` impl writes into a fresh formatter slot.
                let slot = self.string_slot();
                let name = format!("__port_display_{tag}");
                let Type::Named(class) = &slot else {
                    unreachable!("slots are classes")
                };
                string(Kind::Block(
                    vec![
                        Stmt::Let(
                            name.clone(),
                            Expr {
                                ty: slot.clone(),
                                kind: Kind::Construct(
                                    class.clone(),
                                    vec![("value".into(), string(Kind::String(String::new())))],
                                ),
                            },
                        ),
                        // A `Display` impl that fails has nothing to render.
                        Stmt::Eval(Expr {
                            ty: Type::Unit,
                            kind: self.call(instance, vec![lowered, local(&name, slot.clone())])?,
                        }),
                    ],
                    Box::new(string(Kind::Field(
                        Box::new(local(&name, slot)),
                        "value".into(),
                    ))),
                ))
            }
        })
    }

    /// Appends `text` to the formatter `slot`, yielding `Ok(())`.
    pub(super) fn append_to_formatter(
        &self,
        slot: &hir::Expr<'_>,
        text: Expr,
        call: &hir::Expr<'_>,
    ) -> Result<Kind> {
        let formatter = self.expr(slot)?;
        let ty = formatter.ty.clone();
        let name = format!("__port_formatter_{}", call.hir_id.local_id.as_u32());
        let written = || Expr {
            ty: Type::String,
            kind: Kind::Field(Box::new(local(&name, ty.clone())), "value".into()),
        };
        let ok = self
            .tcx
            .lang_items()
            .get(LangItem::ResultOk)
            .ok_or_else(|| self.error(call.span, "missing Result variant"))?;
        let class = self.class(
            self.types.expr_ty(call),
            hir::def::Res::Def(DefKind::Variant, ok),
            call.span,
        )?;
        Ok(Kind::Block(
            vec![
                Stmt::Let(name.clone(), formatter),
                Stmt::Assign(
                    written(),
                    Expr {
                        ty: Type::String,
                        kind: Kind::Binary("+", Box::new(written()), Box::new(text)),
                    },
                ),
            ],
            Box::new(Expr {
                ty: self.ty(self.types.expr_ty(call), call.span)?,
                kind: Kind::Construct(class, Vec::new()),
            }),
        ))
    }

    pub(super) fn format_arguments(&self, args: &hir::Expr<'_>) -> Result<Expr> {
        let unsupported = || self.error(args.span, "format arguments");
        // Literal-only templates become Arguments::from_str.
        if let E::Call(_, [s]) = args.kind
            && matches!(s.kind, E::Lit(_))
        {
            return self.expr(s);
        }
        // The first super let holds the original arguments in evaluation order.
        let E::Block(block, _) = args.kind else {
            return Err(unsupported());
        };
        let Some(StmtKind::Let(binding)) = block.stmts.first().map(|s| s.kind) else {
            return Err(unsupported());
        };
        let Some(E::Tup(values)) = binding.init.map(|e| e.kind) else {
            return Err(unsupported());
        };
        let pieces = self
            .instances
            .borrow()
            .formats
            .0
            .get(&args.span.with_parent(None))
            .cloned()
            .ok_or_else(unsupported)?;
        let mut stmts = Vec::new();
        let mut names = Vec::new();
        for (i, value) in values.iter().enumerate() {
            let E::AddrOf(_, _, inner) = value.kind else {
                return Err(unsupported());
            };
            let expr = self.display_string(inner)?;
            let name = format!("__port_fmt_{}_{i}", args.hir_id.local_id.as_u32());
            stmts.push(Stmt::Let(name.clone(), expr));
            names.push(name);
        }
        let string = |kind| Expr {
            ty: Type::String,
            kind,
        };
        let mut parts = Vec::new();
        for piece in pieces {
            parts.push(string(match piece {
                FormatArgsPiece::Literal(s) => Kind::String(s.to_string()),
                FormatArgsPiece::Placeholder(p)
                    if p.format_trait == FormatTrait::Display
                        && p.format_options == Default::default() =>
                {
                    let index = p.argument.index.map_err(|_| unsupported())?;
                    Kind::Local(names.get(index).ok_or_else(unsupported)?.clone())
                }
                _ => return Err(self.error(args.span, "format specifier")),
            }));
        }
        let value = parts
            .into_iter()
            .reduce(|a, b| string(Kind::Binary("+", Box::new(a), Box::new(b))))
            .ok_or_else(unsupported)?;
        Ok(string(Kind::Block(stmts, Box::new(value))))
    }
}
