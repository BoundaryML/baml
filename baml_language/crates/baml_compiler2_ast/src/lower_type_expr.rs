use baml_base::Name;
use baml_type::NullSpelling;
use text_size::TextRange;

use crate::{
    LoweringDiagnostic,
    ast::{AssociatedTypeBinding, TypeExpr, TypeExprKind},
};

pub(crate) fn lower_from_type_name_with_generic_args(
    name: &str,
    mut generic_args: Vec<TypeExpr>,
    associated_type_bindings: Vec<AssociatedTypeBinding>,
    span: TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) -> TypeExpr {
    use baml_type::{
        PrimitiveType as P,
        compiler_aliases::{self, AliasTarget},
    };
    let path = |generic_args, associated_type_bindings| TypeExprKind::Path {
        path: baml_base::Path::new(name.split('.').map(Name::new).collect()),
        generic_args,
        associated_type_bindings,
    };
    let kind = if let Some(alias) = compiler_aliases::by_spelling(name) {
        if generic_args.len() != alias.arity || !associated_type_bindings.is_empty() {
            diags.push(LoweringDiagnostic::InvalidBuiltinTypeArguments {
                name: name.to_owned(),
                expected: alias.arity,
                got: generic_args.len(),
                associated_bindings: associated_type_bindings.len(),
                span,
            });
            // The syntax parsed successfully. Recover without a second,
            // misleading "could not parse type expression" diagnostic.
            return TypeExprKind::Unknown.at(span);
        }
        match alias.target {
            AliasTarget::Primitive(primitive) => match primitive {
                P::Int => TypeExprKind::Int,
                P::Bigint => TypeExprKind::Bigint,
                P::Float => TypeExprKind::Float,
                P::String => TypeExprKind::String,
                P::Bool => TypeExprKind::Bool,
                P::Null => TypeExprKind::Null(NullSpelling::Null),
                P::Uint8Array => TypeExprKind::Uint8Array,
            },
            AliasTarget::Never => TypeExprKind::Never,
            // `void` is the unit type's second spelling: it denotes `null` in
            // every position, so it lowers to the same node, keeping only
            // which spelling was written.
            AliasTarget::Void => TypeExprKind::Null(NullSpelling::Void),
            AliasTarget::Unknown => TypeExprKind::Unknown,
            AliasTarget::Type => TypeExprKind::Type,
            AliasTarget::Map => {
                let value = generic_args.pop().expect("checked map arity");
                let key = generic_args.pop().expect("checked map arity");
                TypeExprKind::Map {
                    key: Box::new(key),
                    value: Box::new(value),
                }
            }
            AliasTarget::Json | AliasTarget::Media(_) | AliasTarget::Set => {
                let definition = alias
                    .definition
                    .expect("json, media, and set have declarations");
                TypeExprKind::Path {
                    path: definition.source_path(),
                    generic_args,
                    associated_type_bindings,
                }
            }
            AliasTarget::Future => path(generic_args, associated_type_bindings),
            AliasTarget::List => unreachable!("arrays use postfix syntax"),
        }
    } else {
        match name {
            "_" => TypeExprKind::Infer,
            _ => path(generic_args, associated_type_bindings),
        }
    };
    kind.at(span)
}

pub(crate) fn check_throws_wildcard(
    type_expr: &mut TypeExpr,
    span: TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) {
    match &mut type_expr.kind {
        TypeExprKind::Infer => {}
        TypeExprKind::Union { variants, .. } => {
            for v in variants {
                if !matches!(v.kind, TypeExprKind::Infer) {
                    check_wildcard_type(v, "a `throws` clause", span, diags);
                }
            }
        }
        _ => check_wildcard_type(type_expr, "a `throws` clause", span, diags),
    }
}

pub(crate) fn check_wildcard_type(
    type_expr: &mut TypeExpr,
    context: &str,
    span: TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) {
    match &mut type_expr.kind {
        TypeExprKind::Infer => {
            diags.push(LoweringDiagnostic::WildcardTypeNotAllowed {
                context: context.to_string(),
                span,
            });
            type_expr.kind = TypeExprKind::Error;
        }
        TypeExprKind::Tuple { .. } => {}
        kind => {
            for child in kind.children_mut() {
                check_wildcard_type(child, context, span, diags);
            }
        }
    }
}
