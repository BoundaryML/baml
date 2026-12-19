use std::sync::Arc;

use baml_base::Name;
use baml_compiler2_ast::{Expr, ExprBody, ExprId, PatId, Pattern, Stmt, StmtId};
use rustc_hash::FxHashMap;

use crate::type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BodyTypeRefId(TypeRefId);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyTypeRefSourceMap(TypeRefSourceMap);

impl BodyTypeRefSourceMap {
    pub fn span(&self, id: BodyTypeRefId) -> text_size::TextRange {
        self.0.span(id.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BodyTypeRefs {
    pub store: TypeRefStore,
    pub pattern_types: FxHashMap<PatId, BodyTypeRefId>,
    pub array_ascriptions: FxHashMap<PatId, BodyTypeRefId>,
    pub pattern_class_args: FxHashMap<PatId, Box<[BodyTypeRefId]>>,
    pub pattern_assoc_bindings: FxHashMap<PatId, Box<[(Name, BodyTypeRefId)]>>,
    pub expr_type_args: FxHashMap<ExprId, Box<[BodyTypeRefId]>>,
    pub stmt_type_binding_bounds: FxHashMap<StmtId, Box<[BodyTypeRefId]>>,
    pub match_scrutinee_types: FxHashMap<ExprId, BodyTypeRefId>,
    pub upcast_targets: FxHashMap<ExprId, BodyTypeRefId>,
    pub qualified_path_anchors: FxHashMap<ExprId, QualifiedPathTypeRefs>,
    pub lambda_signatures: FxHashMap<ExprId, LambdaTypeRefs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualifiedPathTypeRefs {
    pub qself: BodyTypeRefId,
    pub interface: BodyTypeRefId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaTypeRefs {
    pub params: Box<[Option<BodyTypeRefId>]>,
    pub return_type: Option<BodyTypeRefId>,
    pub throws: Option<BodyTypeRefId>,
}

impl BodyTypeRefs {
    pub fn raw_id(&self, id: BodyTypeRefId) -> TypeRefId {
        id.0
    }

    pub fn diagnostic_id(&self, id: TypeRefId) -> BodyTypeRefId {
        let _ = &self.store[id];
        BodyTypeRefId(id)
    }
}

pub fn collect_body_type_refs(body: &ExprBody) -> (BodyTypeRefs, BodyTypeRefSourceMap) {
    let mut builder = TypeRefBuilder::new();
    let mut refs = BodyTypeRefs::default();

    for (pat_id, pattern) in body.patterns.iter() {
        match pattern {
            Pattern::Type(type_expr) => {
                refs.pattern_types
                    .insert(pat_id, BodyTypeRefId(builder.lower(type_expr)));
            }
            Pattern::Array {
                ascription: Some(type_expr),
                ..
            } => {
                refs.array_ascriptions
                    .insert(pat_id, BodyTypeRefId(builder.lower(type_expr)));
            }
            Pattern::Class {
                generic_args,
                associated_type_bindings,
                ..
            } if !generic_args.is_empty() || !associated_type_bindings.is_empty() => {
                if !generic_args.is_empty() {
                    refs.pattern_class_args.insert(
                        pat_id,
                        generic_args
                            .iter()
                            .map(|arg| BodyTypeRefId(builder.lower(arg)))
                            .collect(),
                    );
                }
                if !associated_type_bindings.is_empty() {
                    refs.pattern_assoc_bindings.insert(
                        pat_id,
                        associated_type_bindings
                            .iter()
                            .map(|binding| {
                                (
                                    binding.name.clone(),
                                    BodyTypeRefId(builder.lower(&binding.ty)),
                                )
                            })
                            .collect(),
                    );
                }
            }
            _ => {}
        }
    }

    for (expr_id, expr) in body.exprs.iter() {
        match expr {
            Expr::Call { type_args, .. }
            | Expr::GenericApply { type_args, .. }
            | Expr::Object { type_args, .. }
                if !type_args.is_empty() =>
            {
                refs.expr_type_args.insert(
                    expr_id,
                    type_args
                        .iter()
                        .map(|arg| BodyTypeRefId(builder.lower(arg)))
                        .collect(),
                );
            }
            Expr::Upcast { target, .. } => {
                refs.upcast_targets
                    .insert(expr_id, BodyTypeRefId(builder.lower(target)));
            }
            Expr::QualifiedPath {
                qself, interface, ..
            } => {
                refs.qualified_path_anchors.insert(
                    expr_id,
                    QualifiedPathTypeRefs {
                        qself: BodyTypeRefId(builder.lower(qself)),
                        interface: BodyTypeRefId(builder.lower(interface)),
                    },
                );
            }
            Expr::Lambda(def) => {
                refs.lambda_signatures.insert(
                    expr_id,
                    LambdaTypeRefs {
                        params: def
                            .params
                            .iter()
                            .map(|param| {
                                param
                                    .type_expr
                                    .as_ref()
                                    .map(|ty| BodyTypeRefId(builder.lower(ty)))
                            })
                            .collect(),
                        return_type: def
                            .return_type
                            .as_ref()
                            .map(|ty| BodyTypeRefId(builder.lower(ty))),
                        throws: def
                            .throws
                            .as_ref()
                            .map(|ty| BodyTypeRefId(builder.lower(ty))),
                    },
                );
            }
            Expr::Match {
                scrutinee_type: Some(type_id),
                ..
            } => {
                refs.match_scrutinee_types.insert(
                    expr_id,
                    BodyTypeRefId(builder.lower(&body.type_annotations[*type_id])),
                );
            }
            _ => {}
        }
    }

    for (stmt_id, stmt) in body.stmts.iter() {
        if let Stmt::TypeBinding { bounds, .. } = stmt
            && !bounds.is_empty()
        {
            refs.stmt_type_binding_bounds.insert(
                stmt_id,
                bounds
                    .iter()
                    .map(|bound| BodyTypeRefId(builder.lower(bound)))
                    .collect(),
            );
        }
    }

    let (store, source_map) = builder.finish();
    refs.store = store;
    (refs, BodyTypeRefSourceMap(source_map))
}

#[cfg(test)]
mod tests {
    use baml_compiler2_ast::{Expr, ExprBody, Stmt, TypeExprKind};
    use text_size::{TextRange, TextSize};

    use super::*;
    use crate::type_ref::TypeRefKind;

    #[test]
    fn expression_type_arguments_preserve_order_and_identity() {
        let mut body = ExprBody::default();
        let callee = body
            .exprs
            .alloc(Expr::Path(baml_base::Path::bare(Name::new("f"))));
        let int_span = TextRange::new(TextSize::from(10), TextSize::from(13));
        let string_span = TextRange::new(TextSize::from(15), TextSize::from(21));
        let call = body.exprs.alloc(Expr::Call {
            callee,
            type_args: vec![
                TypeExprKind::Int.at(int_span),
                TypeExprKind::String.at(string_span),
            ],
            args: Vec::new(),
        });

        let (refs, source_map) = collect_body_type_refs(&body);
        let slots = refs.expr_type_args.get(&call).expect("call type slots");
        let [first, second] = slots.as_ref() else {
            panic!("expected two ordered slots, got {slots:?}");
        };
        assert_eq!(source_map.span(*first), int_span);
        assert_eq!(source_map.span(*second), string_span);
        assert!(matches!(
            refs.store.get(refs.raw_id(*second)).kind,
            TypeRefKind::String
        ));
    }

    #[test]
    fn only_type_binding_bounds_are_type_references() {
        let mut body = ExprBody::default();
        let unbounded_operand = body
            .exprs
            .alloc(Expr::Path(baml_base::Path::bare(Name::new("runtime_type"))));
        let unbounded = body.stmts.alloc(Stmt::TypeBinding {
            name: Name::new("R"),
            operand: unbounded_operand,
            bounds: Vec::new(),
            else_branch: None,
        });
        let bounded_operand = body
            .exprs
            .alloc(Expr::Path(baml_base::Path::bare(Name::new("runtime_type"))));
        let first_span = TextRange::new(TextSize::from(30), TextSize::from(31));
        let second_span = TextRange::new(TextSize::from(34), TextSize::from(35));
        let bound =
            |name: &str, span| TypeExprKind::named(baml_base::Path::bare(Name::new(name))).at(span);
        let bounded = body.stmts.alloc(Stmt::TypeBinding {
            name: Name::new("S"),
            operand: bounded_operand,
            bounds: vec![bound("A", first_span), bound("B", second_span)],
            else_branch: None,
        });

        let (refs, source_map) = collect_body_type_refs(&body);
        assert!(
            !refs.stmt_type_binding_bounds.contains_key(&unbounded),
            "an unbounded binding has no type references; its operand is a body expression"
        );
        let slots = refs
            .stmt_type_binding_bounds
            .get(&bounded)
            .expect("bounded binding type references");
        let [first, second] = slots.as_ref() else {
            panic!("expected two ordered bounds, got {slots:?}");
        };
        assert_eq!(source_map.span(*first), first_span);
        assert_eq!(source_map.span(*second), second_span);
    }
}

fn collect_owner_body<'db, T>(
    db: &'db dyn crate::Db,
    owner: crate::body::BodyOwnerId<'db>,
    half: impl FnOnce((BodyTypeRefs, BodyTypeRefSourceMap)) -> T,
) -> Option<T> {
    crate::body::body(db, owner)
        .expr_body()
        .map(|body| half(collect_body_type_refs(body)))
}

fn owner_body_type_refs<'db>(
    db: &'db dyn crate::Db,
    owner: crate::body::BodyOwnerId<'db>,
) -> Arc<BodyTypeRefs> {
    Arc::new(collect_owner_body(db, owner, |refs| refs.0).unwrap_or_default())
}

#[salsa::tracked(returns(clone))]
pub fn function_body_type_refs<'db>(
    db: &'db dyn crate::Db,
    function: crate::loc::FunctionLoc<'db>,
) -> Arc<BodyTypeRefs> {
    owner_body_type_refs(db, crate::body::BodyOwnerId::Function(function))
}

pub fn body_type_ref_spans(
    db: &dyn crate::Db,
    owner: crate::body::BodyOwnerId<'_>,
) -> Option<BodyTypeRefSourceMap> {
    collect_owner_body(db, owner, |refs| refs.1)
}

#[salsa::tracked(returns(clone))]
pub fn let_body_type_refs<'db>(
    db: &'db dyn crate::Db,
    let_binding: crate::loc::LetLoc<'db>,
) -> Arc<BodyTypeRefs> {
    owner_body_type_refs(db, crate::body::BodyOwnerId::Let(let_binding))
}

pub fn body_type_refs<'db>(
    db: &'db dyn crate::Db,
    owner: crate::body::BodyOwnerId<'db>,
) -> Arc<BodyTypeRefs> {
    use crate::body::BodyOwnerId;
    match owner {
        BodyOwnerId::Function(function) => function_body_type_refs(db, function),
        BodyOwnerId::Let(let_binding) => let_body_type_refs(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => parameter_defaults_type_refs(db, function),
    }
}

#[salsa::tracked(returns(clone))]
pub fn parameter_defaults_type_refs<'db>(
    db: &'db dyn crate::Db,
    function: crate::loc::FunctionLoc<'db>,
) -> Arc<BodyTypeRefs> {
    owner_body_type_refs(db, crate::body::BodyOwnerId::ParameterDefaults(function))
}
