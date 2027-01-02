use baml_base::Literal;
use baml_syntax::{
    nodes::{
        AnyLiteralTypeValue, AnyType, AnyTypeArg, AssocTypeBinding, FunctionType,
        LendsClause as CstLendsClause, LiteralType, PathType, QualifiedPath, UnionType,
    },
    token::TokenKind,
    tree::{AnyNodeId, Id, Missing},
};

use super::View;
use crate::{
    LoweringDiagnostic,
    ast::{
        AssociatedTypeBinding, ClosureKind, FunctionTypeParam, LendsClause, LendsPlace,
        ParamOwnership, TypeExpr, TypeExprKind,
    },
    lower_type_expr::lower_from_type_name_with_generic_args,
};

pub fn lower_type_or_missing(
    cx: View<'_>,
    diags: &mut Vec<LoweringDiagnostic>,
    ty: Result<AnyType, Missing>,
) -> TypeExpr {
    match ty {
        Ok(ty) => lower_type(cx, diags, ty),
        Err(missing) => TypeExprKind::Missing.at(View::missing_range(missing)),
    }
}

pub fn lower_type(cx: View<'_>, diags: &mut Vec<LoweringDiagnostic>, ty: AnyType) -> TypeExpr {
    match ty {
        AnyType::Path(id) => lower_path(cx, diags, id),
        AnyType::Literal(id) => lower_literal(cx, diags, id),
        AnyType::Paren(id) => lower_type_or_missing(cx, diags, cx.node(id).inner),
        AnyType::Tuple(id) => {
            let elements = cx
                .tree
                .list(cx.node(id).elements)
                .iter()
                .map(|element| lower_type(cx, diags, element.item))
                .collect();
            TypeExprKind::Tuple { elements }.at(cx.range_of(id))
        }
        AnyType::Function(id) => lower_function(cx, diags, id),
        AnyType::Optional(id) => {
            let span = cx.range_of(id);
            let inner = lower_type(cx, diags, cx.node(id).inner);
            TypeExprKind::Optional {
                inner: Box::new(inner),
            }
            .at(span)
        }
        AnyType::Array(id) => {
            let span = cx.range_of(id);
            let inner = lower_type(cx, diags, cx.node(id).inner);
            TypeExprKind::List {
                inner: Box::new(inner),
            }
            .at(span)
        }
        AnyType::Union(id) => lower_union(cx, diags, id),
        AnyType::Qualified(id) => lower_qualified(cx, diags, id),
        AnyType::Bogus(id) => TypeExprKind::Error.at(cx.range_of(id)),
    }
}

fn lower_path(cx: View<'_>, diags: &mut Vec<LoweringDiagnostic>, id: Id<PathType>) -> TypeExpr {
    let node = *cx.node(id);
    let span = cx.range_of(id);
    let name = dotted_text(cx, node.head, node.segments);
    let mut generic_args = Vec::new();
    let mut bindings = Vec::new();
    if let Some(args) = node.args {
        for item in cx.tree.list(cx.node(args).args) {
            match item.item {
                AnyTypeArg::Type(ty) => generic_args.push(lower_type(cx, diags, ty)),
                AnyTypeArg::Binding(binding) => bindings.push(lower_binding(cx, diags, binding)),
                AnyTypeArg::Bogus(_) => {}
            }
        }
    }
    lower_from_type_name_with_generic_args(&name, generic_args, bindings, span, diags)
}

fn lower_binding(
    cx: View<'_>,
    diags: &mut Vec<LoweringDiagnostic>,
    id: Id<AssocTypeBinding>,
) -> AssociatedTypeBinding {
    let node = *cx.node(id);
    let ty = lower_type_or_missing(cx, diags, node.ty);
    AssociatedTypeBinding {
        name: cx.name(node.name),
        ty: Box::new(ty),
    }
}

pub(crate) fn dotted_text(
    cx: View<'_>,
    head: Id<baml_syntax::nodes::Name>,
    segments: baml_syntax::tree::List<baml_syntax::nodes::PathSegment>,
) -> String {
    let mut text = cx.name(head).as_str().to_string();
    for segment in cx.tree.list(segments) {
        let Ok(name) = segment.name else { break };
        text.push('.');
        text.push_str(cx.name(name).as_str());
    }
    text
}

fn lower_literal(
    cx: View<'_>,
    diags: &mut Vec<LoweringDiagnostic>,
    id: Id<LiteralType>,
) -> TypeExpr {
    let node = *cx.node(id);
    let span = cx.range_of(id);
    let negated = node.minus.is_some();
    let value = match node.value {
        AnyLiteralTypeValue::Scalar(token) => {
            let text = cx.text(token.idx);
            let range = cx.token_range(token.idx);
            match cx.tree.tokens().kind(token.idx) {
                TokenKind::Integer => Literal::Int(if negated {
                    crate::lower_negated_int_literal(text, range, diags)
                } else {
                    crate::lower_int_literal(text, range, diags)
                }),
                TokenKind::Bigint => {
                    let value = crate::lower_bigint_literal(text, range, diags);
                    Literal::Bigint(if negated { -value } else { value })
                }
                TokenKind::Float => {
                    let text = baml_base::num_lit::normalize_float_literal(text);
                    Literal::Float(if negated { format!("-{text}") } else { text })
                }
                TokenKind::True => Literal::Bool(true),
                TokenKind::False => Literal::Bool(false),
                _ => Literal::String(string_token_value(text)),
            }
        }
        AnyLiteralTypeValue::Backtick(id) => {
            Literal::String(backtick_interior(cx, AnyNodeId::of(id)).to_string())
        }
        AnyLiteralTypeValue::Bogus(id) => return TypeExprKind::Error.at(cx.range_of(id)),
    };
    TypeExprKind::Literal { value }.at(span)
}

pub(crate) fn string_token_value(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        baml_base::escape::unescape_string_literal(&trimmed[1..trimmed.len() - 1])
    } else {
        trimmed.trim_start_matches('"').to_string()
    }
}

fn backtick_interior(cx: View<'_>, id: AnyNodeId) -> &str {
    let text = cx.text_of(id);
    text.trim_start_matches('`').trim_end_matches('`')
}

pub(crate) fn param_ownership(
    cx: View<'_>,
    modifier: Option<baml_syntax::Token![ParamOwnershipKw]>,
) -> ParamOwnership {
    match modifier.map(|tok| cx.tree.tokens().kind(tok.idx)) {
        Some(TokenKind::Own) => ParamOwnership::Own,
        Some(TokenKind::Mut) => ParamOwnership::Mut,
        Some(TokenKind::Last) => ParamOwnership::Last,
        _ => ParamOwnership::Look,
    }
}

pub(crate) fn lower_lends_clause(cx: View<'_>, id: Id<CstLendsClause>) -> LendsClause {
    let node = *cx.node(id);
    let places = cx
        .tree
        .list(node.entries)
        .iter()
        .map(|item| {
            let entry = *cx.node(item.item);
            let dotted = *cx.node(entry.path);
            let root = cx.name(dotted.head);
            let fields = cx
                .tree
                .list(dotted.segments)
                .iter()
                .filter_map(|seg| seg.name.ok().map(|n| cx.name(n)))
                .collect();
            LendsPlace {
                is_mut: entry.mut_kw.is_some(),
                root,
                fields,
            }
        })
        .collect();
    LendsClause {
        ret_mut: node.mut_kw.is_some(),
        places,
    }
}

fn lower_function(
    cx: View<'_>,
    diags: &mut Vec<LoweringDiagnostic>,
    id: Id<FunctionType>,
) -> TypeExpr {
    let node = *cx.node(id);
    let span = cx.range_of(id);
    let kind = match node.modifier.map(|tok| cx.tree.tokens().kind(tok.idx)) {
        Some(TokenKind::Mut) => ClosureKind::Mut,
        Some(TokenKind::Once) => ClosureKind::Once,
        _ => ClosureKind::Shared,
    };
    let params: Vec<_> = cx
        .tree
        .list(node.params)
        .iter()
        .map(|item| item.item)
        .collect();
    let params = params
        .into_iter()
        .map(|param| {
            let param = *cx.node(param);
            let ownership = param_ownership(cx, param.modifier);
            let name = param.name.map(|named| cx.name(named.name));
            let optional = param.name.is_some_and(|named| named.question.is_some());
            let ty = lower_type_or_missing(cx, diags, param.ty);
            FunctionTypeParam {
                ownership,
                name,
                optional,
                ty,
            }
        })
        .collect();
    let ret = lower_type_or_missing(cx, diags, node.ret);
    let lends = node.lends.map(|clause| lower_lends_clause(cx, clause));
    let throws = node
        .throws
        .and_then(|clause| cx.node(clause).ty.ok())
        .map(|ty| Box::new(lower_type(cx, diags, ty)));
    TypeExprKind::Function {
        kind,
        params,
        ret: Box::new(ret),
        lends,
        throws,
    }
    .at(span)
}

fn lower_union(cx: View<'_>, diags: &mut Vec<LoweringDiagnostic>, id: Id<UnionType>) -> TypeExpr {
    let node = *cx.node(id);
    let span = cx.range_of(id);
    let mut variants = vec![lower_type(cx, diags, node.first)];
    let arms: Vec<_> = cx.tree.list(node.arms.as_list()).to_vec();
    for arm in arms {
        if let Ok(ty) = arm.ty {
            variants.push(lower_type(cx, diags, ty));
        }
    }
    TypeExprKind::Union { variants }.at(span)
}

fn lower_qualified(
    cx: View<'_>,
    diags: &mut Vec<LoweringDiagnostic>,
    id: Id<QualifiedPath>,
) -> TypeExpr {
    let node = *cx.node(id);
    let span = cx.range_of(id);
    let Ok(member) = node.member else {
        return TypeExprKind::Missing.at(span);
    };
    let base = lower_type(cx, diags, node.base);
    let interface = lower_type_or_missing(cx, diags, node.iface);
    TypeExprKind::AssociatedTypeProjection {
        base: Box::new(base),
        interface: Some(Box::new(interface)),
        member: cx.name(member),
    }
    .at(span)
}
