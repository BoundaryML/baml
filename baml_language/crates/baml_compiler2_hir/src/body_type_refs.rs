//! Per-body type references: every type expression written inside a body,
//! lowered once into a span-free [`TypeRefStore`] - the body-side analog of
//! the per-item stores in [`crate::item_data`], and the rust-analyzer shape
//! (bodies own their type refs; consumers see ids, never syntax).
//!
//! The collection walks the body's arenas in allocation order, so ids are a
//! pure function of body shape, stable under whitespace edits. Spans stay in
//! the lockstep [`BodyTypeRefSourceMap`].

use std::sync::Arc;

use baml_base::Name;
use baml_compiler2_ast::{Expr, ExprBody, ExprId, PatId, Pattern, Stmt, StmtId, TypeExpr};
use rustc_hash::FxHashMap;

use crate::{
    body::{BodyOwnerId, body},
    loc::{ClassLoc, EnumLoc, FunctionLoc, LetLoc},
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

/// Identity of a type reference in a body-owned arena.
///
/// This is intentionally distinct from declaration [`TypeRefId`]s. Converting
/// back to the raw arena index requires the owning [`BodyTypeRefs`], keeping
/// body-relative diagnostic anchors out of signature lowering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BodyTypeRefId(TypeRefId);

/// Spans for one body's type-reference arena.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyTypeRefSourceMap(TypeRefSourceMap);

impl BodyTypeRefSourceMap {
    pub fn span(&self, id: BodyTypeRefId) -> text_size::TextRange {
        self.0.span(id.0)
    }
}

/// All type references written in one body, keyed by the nodes that carry
/// them. A missing key means the position had no written annotation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BodyTypeRefs {
    pub store: TypeRefStore,
    /// `Pattern::Type` nodes: `let x: T` ascriptions (as the bind's
    /// sub-pattern) and bare type patterns in match arms.
    pub pattern_types: FxHashMap<PatId, BodyTypeRefId>,
    /// Array-pattern `[...]: T` ascriptions.
    pub array_ascriptions: FxHashMap<PatId, BodyTypeRefId>,
    /// Class-destructure generic args (`Box<int> { v }` patterns), in
    /// written order. Never empty when present.
    pub pattern_class_args: FxHashMap<PatId, Box<[BodyTypeRefId]>>,
    /// Destructure-head associated bindings (`Source<Item = int> { v }`
    /// patterns), in written order. Never empty when present.
    pub pattern_assoc_bindings: FxHashMap<PatId, Box<[(Name, BodyTypeRefId)]>>,
    /// Explicit expression-position type arguments (`Call`, `GenericApply`,
    /// and `Object` constructors), in written order. Never empty when
    /// present.
    pub expr_type_args: FxHashMap<ExprId, Box<[BodyTypeRefId]>>,
    /// The written bounds of `let type T extends A & B = …` bindings, in
    /// written order. Never empty when present: an unbounded binding has no
    /// entry (its operand is an expression in the body arena).
    pub stmt_type_binding_bounds: FxHashMap<StmtId, Box<[BodyTypeRefId]>>,
    /// Written annotations on match scrutinees (`match (value: T)`).
    pub match_scrutinee_types: FxHashMap<ExprId, BodyTypeRefId>,
    /// `.upcast<T>()` targets.
    pub upcast_targets: FxHashMap<ExprId, BodyTypeRefId>,
    /// The two written halves of a `(Base as Interface).item` reference.
    pub qualified_path_anchors: FxHashMap<ExprId, QualifiedPathTypeRefs>,
    /// Lambda signature slots, keyed by the lambda expression.
    pub lambda_signatures: FxHashMap<ExprId, LambdaTypeRefs>,
}

/// The written halves of a fully-qualified item reference. Both are always
/// present — the parser builds the node only when it saw both — which is what
/// distinguishes this form from the two path spellings that leave one half to
/// inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualifiedPathTypeRefs {
    /// The `Self` type: `Base` in `(Base as Interface).item`.
    pub qself: BodyTypeRefId,
    /// The interface the item is projected through.
    pub interface: BodyTypeRefId,
}

/// A lambda's written signature slots (each optional: lambdas may omit any
/// of them and rely on expectation-driven inference).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaTypeRefs {
    /// Per declared parameter, in order.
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

/// Lowers every type expression in `body` into one store.
fn collect_body_type_refs(body: &ExprBody) -> (BodyTypeRefs, BodyTypeRefSourceMap) {
    let mut builder = TypeRefBuilder::new();
    let mut lower = |ty: &TypeExpr| BodyTypeRefId(builder.lower(ty));
    let mut refs = BodyTypeRefs::default();

    for (pat_id, pattern) in body.patterns.iter() {
        match pattern {
            Pattern::Type(ty) => {
                refs.pattern_types.insert(pat_id, lower(ty));
            }
            Pattern::Array {
                ascription: Some(ty),
                ..
            } => {
                refs.array_ascriptions.insert(pat_id, lower(ty));
            }
            Pattern::Class {
                generic_args,
                associated_type_bindings,
                ..
            } => {
                if !generic_args.is_empty() {
                    let args = generic_args.iter().map(&mut lower).collect();
                    refs.pattern_class_args.insert(pat_id, args);
                }
                if !associated_type_bindings.is_empty() {
                    let bindings = associated_type_bindings
                        .iter()
                        .map(|binding| (binding.name.clone(), lower(&binding.ty)))
                        .collect();
                    refs.pattern_assoc_bindings.insert(pat_id, bindings);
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
                let args = type_args.iter().map(&mut lower).collect();
                refs.expr_type_args.insert(expr_id, args);
            }
            Expr::Upcast { target, .. } => {
                refs.upcast_targets.insert(expr_id, lower(target));
            }
            Expr::QualifiedPath {
                qself, interface, ..
            } => {
                let anchors = QualifiedPathTypeRefs {
                    qself: lower(qself),
                    interface: lower(interface),
                };
                refs.qualified_path_anchors.insert(expr_id, anchors);
            }
            Expr::Lambda(def) => {
                let signature = LambdaTypeRefs {
                    params: def
                        .params
                        .iter()
                        .map(|param| param.type_expr.as_ref().map(&mut lower))
                        .collect(),
                    return_type: def.return_type.as_ref().map(&mut lower),
                    throws: def.throws.as_ref().map(&mut lower),
                };
                refs.lambda_signatures.insert(expr_id, signature);
            }
            Expr::Match {
                scrutinee_type: Some(type_id),
                ..
            } => {
                let scrutinee = lower(&body.type_annotations[*type_id]);
                refs.match_scrutinee_types.insert(expr_id, scrutinee);
            }
            _ => {}
        }
    }

    for (stmt_id, stmt) in body.stmts.iter() {
        if let Stmt::TypeBinding { bounds, .. } = stmt
            && !bounds.is_empty()
        {
            let bounds = bounds.iter().map(&mut lower).collect();
            refs.stmt_type_binding_bounds.insert(stmt_id, bounds);
        }
    }

    let (store, source_map) = builder.finish();
    refs.store = store;
    (refs, BodyTypeRefSourceMap(source_map))
}

/// The type references of any body owner. Memoized per owner, so downstream
/// type queries depend on structure only.
pub fn body_type_refs<'db>(db: &'db dyn crate::Db, owner: BodyOwnerId<'db>) -> Arc<BodyTypeRefs> {
    match owner {
        BodyOwnerId::Function(function) => function_type_refs(db, function),
        BodyOwnerId::Let(let_binding) => let_type_refs(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => parameter_defaults_type_refs(db, function),
        BodyOwnerId::ClassTags(class) => class_tags_type_refs(db, class),
        BodyOwnerId::EnumTags(enm) => enum_tags_type_refs(db, enm),
    }
}

// One query per kind of owner: a tracked function is keyed by one salsa struct,
// and `salsa::Supertype` cannot make `BodyOwnerId` one, because two of its
// variants hold a `FunctionLoc`.

#[salsa::tracked(returns(clone))]
fn function_type_refs<'db>(db: &'db dyn crate::Db, loc: FunctionLoc<'db>) -> Arc<BodyTypeRefs> {
    owner_type_refs(db, BodyOwnerId::Function(loc))
}

#[salsa::tracked(returns(clone))]
fn let_type_refs<'db>(db: &'db dyn crate::Db, loc: LetLoc<'db>) -> Arc<BodyTypeRefs> {
    owner_type_refs(db, BodyOwnerId::Let(loc))
}

#[salsa::tracked(returns(clone))]
fn parameter_defaults_type_refs<'db>(
    db: &'db dyn crate::Db,
    loc: FunctionLoc<'db>,
) -> Arc<BodyTypeRefs> {
    owner_type_refs(db, BodyOwnerId::ParameterDefaults(loc))
}

#[salsa::tracked(returns(clone))]
fn class_tags_type_refs<'db>(db: &'db dyn crate::Db, loc: ClassLoc<'db>) -> Arc<BodyTypeRefs> {
    owner_type_refs(db, BodyOwnerId::ClassTags(loc))
}

#[salsa::tracked(returns(clone))]
fn enum_tags_type_refs<'db>(db: &'db dyn crate::Db, loc: EnumLoc<'db>) -> Arc<BodyTypeRefs> {
    owner_type_refs(db, BodyOwnerId::EnumTags(loc))
}

fn owner_type_refs(db: &dyn crate::Db, owner: BodyOwnerId<'_>) -> Arc<BodyTypeRefs> {
    let body = body(db, owner);
    Arc::new(
        body.expr_body()
            .map(|body| collect_body_type_refs(body).0)
            .unwrap_or_default(),
    )
}

/// The spans of [`body_type_refs`]; `None` when `owner` has no expression body.
///
/// Not a query: equality of the body it reads ignores the spans in it, so a
/// memoized map would go stale on a whitespace edit.
pub fn body_type_ref_spans(
    db: &dyn crate::Db,
    owner: BodyOwnerId<'_>,
) -> Option<BodyTypeRefSourceMap> {
    let body = body(db, owner);
    body.expr_body().map(|body| collect_body_type_refs(body).1)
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
