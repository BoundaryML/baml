//! Declaration-structural parameter-default rules: required-after-default
//! ordering, `self` defaults, and references from a default to its own or a
//! later parameter, which have no value yet when it runs. The default's TYPE check rides the `ParameterDefaults`
//! body inference.

use baml_compiler2_ast::{BodyNode, Expr, ExprBody, ExprId};
use baml_compiler2_hir::{
    item_data::{function_data, function_scope, function_source_map},
    loc::FunctionLoc,
    scope::FileScopeId,
    semantic_index::{
        BindingId, BindingKind, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        PathResolution,
    },
    signature::function_parameter_defaults,
};
use text_size::TextRange;

use crate::diagnostics::TirTypeError;

/// The structural default rules for one function, spans resolved against
/// the parameter spans and the defaults arena's own source map.
pub fn parameter_default_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<(TextRange, TirTypeError)> {
    let defaults = function_parameter_defaults(db, function);
    if defaults.params.iter().all(Option::is_none) {
        return Vec::new();
    }
    let data = function_data(db, function);
    let source_map = function_source_map(db, function);
    let index = baml_compiler2_hir::file_semantic_index(db, function.file(db));
    let scope = function_scope(db, function)
        .expect("a function that can declare defaults opens a scope")
        .file_scope_id(db);
    let mut out = Vec::new();
    let mut seen_default = false;
    for (position, param) in data.params.iter().enumerate() {
        let Some(default_ref) = defaults.param_default(position) else {
            if seen_default {
                out.push((
                    source_map.param_spans[position],
                    TirTypeError::RequiredParamAfterDefault {
                        name: param.name.clone(),
                    },
                ));
            }
            continue;
        };
        seen_default = true;
        let default_expr = default_ref.expr.expr();
        let default_span = defaults.defaults.source_map.expr_span(default_expr);
        if param.name.as_str() == "self" {
            out.push((default_span, TirTypeError::SelfParamDefault));
            continue;
        }
        let mut mentioned = Vec::new();
        collect_mentioned_params(
            index,
            scope,
            ExprMetadataScope::ParameterDefault(scope),
            &defaults.defaults.exprs,
            default_expr,
            &mut mentioned,
        );
        let unset = mentioned.into_iter().filter(|&other| other >= position);
        out.extend(unset.map(|referenced| {
            (
                default_span,
                TirTypeError::DefaultParamForwardReference {
                    param: param.name.clone(),
                    referenced: data.params[referenced].name.clone(),
                },
            )
        }));
    }
    out
}

/// Append to `mentioned` the position of each parameter bound in the scope
/// `function` that the expression at `root` refers to, first mention first.
/// `arena` is the namespace HIR recorded `root` under.
fn collect_mentioned_params(
    index: &FileSemanticIndex<'_>,
    function: FileScopeId,
    arena: ExprMetadataScope,
    body: &ExprBody,
    root: ExprId,
    mentioned: &mut Vec<usize>,
) {
    for node in body.reachable_excluding_lambdas(root) {
        let BodyNode::Expr(expr) = node else {
            continue;
        };
        let key = ExprMetadataKey::new(arena, expr);
        match &body.exprs[expr] {
            Expr::Path(_) => {
                if let Some(PathResolution::Local(BindingId {
                    scope,
                    kind: BindingKind::Parameter(param),
                })) = index.path_resolution(key)
                    && scope == function
                    && !mentioned.contains(&param)
                {
                    mentioned.push(param);
                }
            }
            // A lambda's defaults have an arena of their own; its body shares
            // `body` but is recorded under the lambda's scope.
            Expr::Lambda(lambda) => {
                let Some(scope) = index.lambda_scope(key) else {
                    continue;
                };
                for default in lambda.params.iter().filter_map(|param| param.default) {
                    collect_mentioned_params(
                        index,
                        function,
                        ExprMetadataScope::ParameterDefault(scope),
                        &lambda.defaults.exprs,
                        default.expr(),
                        mentioned,
                    );
                }
                if let Some(lambda_body) = lambda.body {
                    collect_mentioned_params(
                        index,
                        function,
                        ExprMetadataScope::Body(scope),
                        body,
                        lambda_body,
                        mentioned,
                    );
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The later parameters `default` is reported to reference, as the default
    /// of a parameter that `later` and `last` follow.
    fn forward_references(default: &str) -> Vec<String> {
        forward_references_of(&format!(
            "function f(a: int = {default}, later: int = 1, last: int = 2) -> int {{ a }}"
        ))
    }

    /// The parameters the defaults of the function `f` are reported to
    /// reference too early.
    fn forward_references_of(source: &str) -> Vec<String> {
        let (db, root) = crate::test_heads::make_test_db(source);
        let function = crate::lower::test_find_function(&db, root, "f");
        parameter_default_diagnostics(&db, function)
            .into_iter()
            .map(|(_, error)| match error {
                TirTypeError::DefaultParamForwardReference { referenced, .. } => {
                    referenced.to_string()
                }
                other => panic!("unexpected diagnostic {other:?}"),
            })
            .collect()
    }

    #[test]
    fn each_later_parameter_is_reported_once_in_first_mention_order() {
        assert_eq!(forward_references("last + later + last"), ["last", "later"]);
    }

    #[test]
    fn a_type_binding_operand_participates_in_default_forward_references() {
        assert_eq!(forward_references("{ let type T = later; 1 }"), ["later"]);
    }

    #[test]
    fn a_local_shadows_a_later_parameter_from_its_declaration_on() {
        assert!(forward_references("{ let later = 2; later }").is_empty());
        assert_eq!(
            forward_references("{ let later = later; later }"),
            ["later"]
        );
    }

    #[test]
    fn a_lambda_body_refers_to_a_later_parameter_unless_its_own_shadows_it() {
        assert_eq!(
            forward_references("{ let g = () -> int { later }; g() }"),
            ["later"]
        );
        assert!(forward_references("{ let g = (later: int) -> int { later }; g(1) }").is_empty());
    }

    #[test]
    fn a_lambda_parameter_default_participates_in_default_forward_references() {
        assert_eq!(
            forward_references("{ let g = (x: int = later) -> int { x }; g() }"),
            ["later"]
        );
        assert!(
            forward_references("{ let g = (later: int, x: int = later) -> int { x }; g(1) }")
                .is_empty()
        );
    }

    #[test]
    fn a_template_local_shadows_a_later_parameter() {
        assert!(forward_references("`${ let later = 1; }${later}`").is_empty());
    }

    #[test]
    fn the_step_of_a_template_for_participates_in_default_forward_references() {
        assert_eq!(
            forward_references("`${for (let i = 0; i < 6; i += later)}${i}${endfor}`"),
            ["later"]
        );
    }

    #[test]
    fn a_path_the_compiler_wrote_is_not_a_later_parameter() {
        let source = "function f(a: int = await spawn { 1 }, baml: int = 2) -> int { a }";
        assert!(forward_references_of(source).is_empty());
    }

    #[test]
    fn a_default_cannot_reference_its_own_parameter() {
        assert_eq!(forward_references("a"), ["a"]);
        assert_eq!(
            forward_references("{ let read = () -> int { a }; read() }"),
            ["a"]
        );
        assert!(forward_references("{ let a = 1; a }").is_empty());
    }
}
