use baml_base::{Name, SourceFile};
use baml_compiler2_ast::Expr;
use baml_compiler2_hir::{
    contributions::Definition,
    item_data,
    loc::{DeclRef, FunctionLoc, InterfaceLoc},
    resolve::{ResolvedName, resolve_name_at},
    scope::{FileScopeId, ScopeKind},
    semantic_index::{BindingId, BindingKind, FileSemanticIndex},
};
use baml_compiler2_hir_ty::extern_loc::{DefinitionRef, ExternDefinition, extern_definition_named};
use baml_syntax::token::{KindSet, TokenIdx, TokenKind};
use text_size::{TextRange, TextSize};

use crate::syntax;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub file: SourceFile,
    pub range: TextRange,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SymbolTarget<'db> {
    Item(DefinitionRef<'db>),
    Local {
        owner: baml_compiler2_hir::body::BodyOwnerId<'db>,
        owner_scope: FileScopeId,
        binding: BindingId,
    },
    Field {
        class: baml_compiler2_hir_ty::extern_loc::ClassRef<'db>,
        field_index: usize,
    },
    Variant {
        enum_loc: baml_compiler2_hir_ty::extern_loc::EnumRef<'db>,
        variant_index: usize,
    },
    Method {
        func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
    },
    InterfaceField {
        iface: baml_compiler2_hir_ty::extern_loc::InterfaceRef<'db>,
        field_index: usize,
    },
    AssociatedType {
        iface: InterfaceLoc<'db>,
        assoc_index: usize,
    },
}

pub fn symbol_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<SymbolTarget<'_>> {
    let token = syntax::find_token_at_offset(db, file, offset)?;

    let (operator_offset, operator_kind) = operator_head(&token, offset);
    if let Some(target) = operator_target_at(db, file, operator_offset, operator_kind) {
        return Some(target);
    }

    if !token.is_ident() && !token.kind().is_keyword() {
        return None;
    }

    let name_text = token.text();
    let name = Name::new(name_text);

    if let Some(member) = member_position_at(db, file, offset) {
        return member.target;
    }

    if let Some(target) = declaration_name_at(db, file, offset) {
        return Some(target);
    }

    if let Some(position) = template_position_at(db, file, offset) {
        return match position {
            TemplatePosition::Driver(func) => Some(SymbolTarget::Item(DeclRef::Source(
                Definition::Function(func),
            ))),
            TemplatePosition::DefaultText => None,
        };
    }

    if let Some(target) = local_at(db, file, offset, &name) {
        return Some(target);
    }

    match resolve_name_at(db, file, offset, &name) {
        ResolvedName::Item(def) | ResolvedName::Builtin(def) => {
            Some(SymbolTarget::Item(DeclRef::Source(def)))
        }
        ResolvedName::Local { .. } => None,
        ResolvedName::Unknown => member_at(db, file, offset, name_text)
            .or_else(|| qualified_item_at(db, file, offset, &token)),
    }
}

fn qualified_item_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    token: &crate::syntax::TokenRef,
) -> Option<SymbolTarget<'db>> {
    let chain = crate::syntax::dotted_chain_to(token);
    if chain.len() < 2 {
        return None;
    }
    match baml_compiler2_hir::resolve::resolve_path_at(db, file, offset, &chain, None) {
        ResolvedName::Item(def) | ResolvedName::Builtin(def) => {
            Some(SymbolTarget::Item(DeclRef::Source(def)))
        }
        ResolvedName::Local { .. } => None,
        ResolvedName::Unknown => served_item_at(db, file, &chain),
    }
}

fn served_item_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    chain: &[Name],
) -> Option<SymbolTarget<'db>> {
    let namespace = &baml_compiler2_hir::file_package::file_package(db, file).namespace_path;
    let (baml_compiler2_hir::package::PathHead::Package(root)
    | baml_compiler2_hir::package::PathHead::Lang(root)) =
        baml_compiler2_hir::package::path_head(db, file.source_root(db), namespace, chain)
    else {
        return None;
    };
    let (name, namespace) = chain[1..].split_last()?;
    let definition = extern_definition_named(db, root, namespace, name)?;
    Some(SymbolTarget::Item(DeclRef::External(definition)))
}

struct MemberPosition<'db> {
    target: Option<SymbolTarget<'db>>,
}

type Claim<'db> = (
    baml_compiler2_hir::body::BodyOwnerId<'db>,
    baml_compiler2_hir::scope::ScopeId<'db>,
    baml_compiler2_ast::ExprId,
    TextRange,
    Option<usize>,
);

fn member_position_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<MemberPosition<'_>> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);

    let text = file.text(db);
    let spells =
        |span: TextRange, name: &str| usize::from(span.end()) <= text.len() && &text[span] == name;

    let mut claim: Option<Claim<'_>> = None;
    let mut seen: Vec<baml_compiler2_hir::body::BodyOwnerId<'_>> = Vec::new();
    for scope_id in scope_candidates_at(db, file, index, offset) {
        let Some(owner_scope) = enclosing_body_scope(index, scope_id) else {
            continue;
        };
        let func_owner = index.scope_ids[owner_scope.index() as usize];
        let Some(func_loc) = scope_body_owner(db, index, owner_scope) else {
            continue;
        };
        if seen.contains(&func_loc) {
            continue;
        }
        seen.push(func_loc);
        let body = baml_compiler2_hir::body::body(db, func_loc);
        let Some(expr_body) = body.expr_body() else {
            continue;
        };
        let Some(source_map) = baml_compiler2_hir::body::body_source_map(db, func_loc) else {
            continue;
        };
        let mut push_claim =
            |expr_id: baml_compiler2_ast::ExprId, span: TextRange, seg: Option<usize>| {
                if claim
                    .as_ref()
                    .is_none_or(|(_, _, _, previous, _)| span.len() < previous.len())
                {
                    claim = Some((func_loc, func_owner, expr_id, span, seg));
                }
            };
        for (expr_id, expr) in expr_body.exprs.iter() {
            match expr {
                Expr::MemberAccess { member, .. }
                | Expr::OptionalMemberAccess { member, .. }
                | Expr::QualifiedPath { member, .. } => {
                    if let Some(member_span) = source_map.member_name_span(expr_id)
                        && (member_span.contains(offset) || member_span.end() == offset)
                        && spells(member_span, member.as_str())
                    {
                        push_claim(expr_id, member_span, None);
                    }
                }
                Expr::Path(segments) if segments.len() >= 2 => {
                    for (segment_idx, segment) in segments.iter().enumerate().skip(1) {
                        let span = source_map.path_segment_span(expr_id, segment_idx);
                        if (span.contains(offset) || span.end() == offset)
                            && spells(span, segment.as_str())
                        {
                            push_claim(expr_id, span, Some(segment_idx));
                        }
                    }
                }
                Expr::Object { fields, .. } => {
                    for field in fields {
                        let span = source_map.object_field_name_span(expr_id, field.value);
                        if (span.contains(offset) || span.end() == offset)
                            && spells(span, field.name.as_str())
                        {
                            push_claim(expr_id, span, None);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let (func_loc, func_owner, expr_id, _, segment_idx) = claim?;
    let body = baml_compiler2_hir::body::body(db, func_loc);
    let expr_body = body.expr_body()?;
    let source_map = baml_compiler2_hir::body::body_source_map(db, func_loc)?;
    let inference = baml_compiler2_hir_ty::ide::infer_for_scope(db, func_owner);
    let target = match &expr_body.exprs[expr_id] {
        Expr::Object { .. } => constructor_field_at(db, offset, expr_body, &source_map, inference?),
        Expr::MemberAccess { .. }
        | Expr::OptionalMemberAccess { .. }
        | Expr::QualifiedPath { .. }
        | Expr::Path(_) => {
            let inference = inference?;
            if let Some(idx) = segment_idx
                && let Some(root) = inference.global_roots.get(&expr_id)
                && idx < root.segments
            {
                return Some(MemberPosition {
                    target: match root.binding {
                        DeclRef::Source(binding) if idx + 1 == root.segments => Some(
                            SymbolTarget::Item(DeclRef::Source(Definition::Let(binding))),
                        ),
                        _ => None,
                    },
                });
            }
            let resolution = match segment_idx {
                Some(idx) => inference
                    .path_segment_at_written(expr_id, idx)
                    .and_then(|step| step.resolution.as_ref())
                    .or_else(|| inference.member_resolutions.get(&expr_id)),
                None => inference.member_resolutions.get(&expr_id),
            };
            match resolution {
                Some(resolution) => member_resolution_target(db, resolution),
                None => {
                    let (Expr::Path(segments), Some(idx)) =
                        (&expr_body.exprs[expr_id], segment_idx)
                    else {
                        return Some(MemberPosition { target: None });
                    };
                    match baml_compiler2_hir::resolve::resolve_path_at(
                        db,
                        file,
                        offset,
                        &segments[..=idx],
                        None,
                    ) {
                        ResolvedName::Item(def) | ResolvedName::Builtin(def) => {
                            Some(SymbolTarget::Item(DeclRef::Source(def)))
                        }
                        ResolvedName::Local { .. } => None,
                        ResolvedName::Unknown => served_item_at(db, file, &segments[..=idx]),
                    }
                }
            }
        }
        _ => None,
    };

    Some(MemberPosition { target })
}

pub fn receiver_at_dot<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    dot: TextSize,
) -> Option<(baml_compiler2_hir::body::BodyOwnerId<'db>, baml_type::Ty)> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let text = file.text(db);
    let reaches = |end: TextSize| {
        end <= dot
            && text
                .get(usize::from(end)..usize::from(dot))
                .is_some_and(|between| between.chars().all(|c| c.is_whitespace() || c == '?'))
    };
    let mut seen: Vec<baml_compiler2_hir::body::BodyOwnerId<'db>> = Vec::new();
    let mut best: Option<(
        baml_compiler2_hir::body::BodyOwnerId<'db>,
        baml_type::Ty,
        TextRange,
    )> = None;
    for scope_id in scope_candidates_at(db, file, index, dot) {
        let Some(owner_scope) = enclosing_body_scope(index, scope_id) else {
            continue;
        };
        let func_owner = index.scope_ids[owner_scope.index() as usize];
        let Some(func_loc) = scope_body_owner(db, index, owner_scope) else {
            continue;
        };
        if seen.contains(&func_loc) {
            continue;
        }
        seen.push(func_loc);
        let body = baml_compiler2_hir::body::body(db, func_loc);
        let Some(expr_body) = body.expr_body() else {
            continue;
        };
        let Some(source_map) = baml_compiler2_hir::body::body_source_map(db, func_loc) else {
            continue;
        };
        let Some(inference) = baml_compiler2_hir_ty::ide::infer_for_scope(db, func_owner) else {
            continue;
        };
        for (expr_id, expr) in expr_body.exprs.iter() {
            let found = match expr {
                Expr::MemberAccess { base, .. } => reaches(source_map.expr_span(*base).end())
                    .then(|| {
                        inference
                            .type_of_expr
                            .get(base)
                            .map(|ty| (ty.clone(), source_map.expr_span(*base)))
                    })
                    .flatten(),
                Expr::OptionalMemberAccess { base, .. } => {
                    reaches(source_map.expr_span(*base).end())
                        .then(|| {
                            inference
                                .type_of_expr
                                .get(base)
                                .map(|ty| (ty.strip_null(), source_map.expr_span(*base)))
                        })
                        .flatten()
                }
                Expr::Path(segments) => (0..segments.len()).find_map(|segment_idx| {
                    let span = source_map.path_segment_span(expr_id, segment_idx);
                    if !reaches(span.end()) {
                        return None;
                    }
                    let step = inference.path_segment_at_written(expr_id, segment_idx)?;
                    Some((step.ty.clone(), span))
                }),
                _ => None,
            };
            if let Some((ty, span)) = found
                && let Some(owner) = baml_compiler2_hir_ty::ide::owner_for_scope(db, func_owner)
                && best
                    .as_ref()
                    .is_none_or(|(_, _, previous)| span.len() < previous.len())
            {
                best = Some((owner, ty, span));
            }
        }
    }
    best.filter(|(_, ty, _)| !matches!(ty, baml_type::Ty::Error))
        .map(|(owner, ty, _)| (owner, ty))
}

fn visit_bodies_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    mut visit: impl FnMut(
        baml_compiler2_hir::body::BodyOwnerId<'db>,
        &baml_compiler2_ast::ExprBody,
        &baml_compiler2_ast::AstSourceMap,
        &'db baml_compiler2_hir_ty::infer::InferenceResult<'db>,
    ),
) {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let mut seen: Vec<baml_compiler2_hir::body::BodyOwnerId<'db>> = Vec::new();
    for scope_id in scope_candidates_at(db, file, index, offset) {
        let Some(owner_scope) = enclosing_body_scope(index, scope_id) else {
            continue;
        };
        let Some(owner) = scope_body_owner(db, index, owner_scope) else {
            continue;
        };
        if seen.contains(&owner) {
            continue;
        }
        seen.push(owner);
        let body = baml_compiler2_hir::body::body(db, owner);
        let (Some(expr_body), Some(source_map), Some(inference)) = (
            body.expr_body(),
            baml_compiler2_hir::body::body_source_map(db, owner),
            baml_compiler2_hir_ty::ide::infer_for_scope(
                db,
                index.scope_ids[owner_scope.index() as usize],
            ),
        ) else {
            continue;
        };
        visit(owner, expr_body, &source_map, inference);
    }
}

pub(crate) fn tuple_slots(
    db: &dyn baml_compiler2_hir::Db,
    ty: &baml_type::Ty,
) -> Option<Vec<baml_type::Ty>> {
    let mut ty = ty.clone();
    for _ in 0..32 {
        match ty {
            baml_type::Ty::Tuple(elements) => return Some(elements.into_vec()),
            baml_type::Ty::TypeAlias(ref name) => {
                let alias = baml_compiler2_hir_ty::layout::alias_ref_of(db, name)?;
                ty = baml_compiler2_hir_ty::layout::alias_value(db, alias);
            }
            _ => return None,
        }
    }
    None
}

pub struct TupleAccess {
    pub access: String,
    pub ty: baml_type::Ty,
}

pub fn tuple_access_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<TupleAccess> {
    let nullable = |ty: &baml_type::Ty| {
        let mut ty = ty.clone();
        for _ in 0..32 {
            if let baml_type::Ty::TypeAlias(ref name) = ty {
                let Some(alias) = baml_compiler2_hir_ty::layout::alias_ref_of(db, name) else {
                    return false;
                };
                ty = baml_compiler2_hir_ty::layout::alias_value(db, alias);
            } else {
                return ty.is_null() || ty.is_nullable_union();
            }
        }
        false
    };
    let mut best: Option<(TextSize, TupleAccess)> = None;
    visit_bodies_at(db, file, offset, |_, body, source_map, inference| {
        for (id, expr) in body.exprs.iter() {
            let (Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. }) =
                expr
            else {
                continue;
            };
            if member.as_str().parse::<u32>().is_err() {
                continue;
            }
            let Some(span) = source_map.member_name_span(id) else {
                continue;
            };
            let before = &file.text(db)[..usize::from(span.start())];
            let dot_start = before.trim_end().strip_suffix('.').map(|prefix| {
                let prefix = prefix.strip_suffix('?').unwrap_or(prefix);
                TextSize::of(prefix)
            });
            if !TextRange::new(dot_start.unwrap_or(span.start()), span.end()).contains(offset) {
                continue;
            }
            let Some(ty) = inference
                .type_of_expr
                .get(&id)
                .filter(|ty| !matches!(ty, baml_type::Ty::Error))
            else {
                continue;
            };
            if best.as_ref().is_none_or(|(len, _)| span.len() < *len) {
                let mut link = id;
                let mut optional = false;
                loop {
                    match &body.exprs[link] {
                        Expr::OptionalMemberAccess { base, .. }
                        | Expr::OptionalIndex { base, .. }
                        | Expr::OptionalCall { callee: base, .. } => {
                            optional |= inference.type_of_expr.get(base).is_some_and(&nullable);
                            link = *base;
                        }
                        Expr::MemberAccess { base, .. } | Expr::Index { base, .. } => link = *base,
                        Expr::Call { callee, .. } => link = *callee,
                        _ => break,
                    }
                }
                best = Some((
                    span.len(),
                    TupleAccess {
                        access: body.display_expr(id),
                        ty: if optional {
                            baml_type::Ty::optional(ty.clone())
                        } else {
                            ty.clone()
                        },
                    },
                ));
            }
        }
    });
    best.map(|(_, access)| access)
}

pub fn type_qualifier_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    segments: &[Name],
) -> Option<Definition<'db>> {
    if let [only] = segments
        && let Some(
            builtin @ (baml_type::BuiltinTypeName::Primitive(_)
            | baml_type::BuiltinTypeName::Media(_)),
        ) = baml_type::BuiltinTypeName::from_alias(only.as_str())
    {
        let path: Vec<Name> = builtin
            .builtin_definition_path()?
            .iter()
            .map(Name::new)
            .collect();
        let (name, namespace) = path.split_last()?;
        let baml = baml_compiler2_hir::package::lang_roots(db).get(baml_base::LangPackage::Baml)?;
        return baml_compiler2_hir::package::package_items(db, baml).lookup_type(namespace, name);
    }

    let definition = baml_compiler2_hir::resolve::qualified_type_at(db, file, segments)?;
    matches!(
        definition,
        Definition::Class(_) | Definition::Enum(_) | Definition::Interface(_)
    )
    .then_some(definition)
}

pub struct CallPosition {
    pub callee: baml_type::Ty,
    pub written: Vec<Name>,
}

pub fn call_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    open_paren: TextSize,
) -> Option<CallPosition> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let mut seen: Vec<baml_compiler2_hir::body::BodyOwnerId<'_>> = Vec::new();
    for scope_id in scope_candidates_at(db, file, index, open_paren) {
        let Some((body, source_map, inference)) = body_at(db, index, scope_id, &mut seen) else {
            continue;
        };
        let Some(expr_body) = body.expr_body() else {
            continue;
        };
        for expr in expr_body.exprs.values() {
            let Expr::Call { callee, args, .. } = expr else {
                continue;
            };
            if source_map.expr_span(*callee).end() != open_paren {
                continue;
            }
            let ty = inference.type_of_expr.get(callee)?;
            return Some(CallPosition {
                callee: ty.clone(),
                written: args.iter().filter_map(|arg| arg.label.clone()).collect(),
            });
        }
    }
    None
}

pub struct ObjectLiteralPosition<'db> {
    pub class: baml_compiler2_hir::loc::ClassLoc<'db>,
    pub written: Vec<Name>,
}

pub fn object_literal_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<ObjectLiteralPosition<'db>> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let mut seen: Vec<baml_compiler2_hir::body::BodyOwnerId<'db>> = Vec::new();
    let mut best: Option<(ObjectLiteralPosition<'db>, TextRange)> = None;
    for scope_id in scope_candidates_at(db, file, index, offset) {
        let Some((body, source_map, inference)) = body_at(db, index, scope_id, &mut seen) else {
            continue;
        };
        let Some(expr_body) = body.expr_body() else {
            continue;
        };
        for (expr_id, expr) in expr_body.exprs.iter() {
            let Expr::Object { fields, .. } = expr else {
                continue;
            };
            let span = source_map.expr_span(expr_id);
            if !(span.contains(offset) || span.end() == offset) {
                continue;
            }
            let Some(baml_type::Ty::Class(qtn, ..)) = inference.type_of_expr.get(&expr_id) else {
                continue;
            };
            let facts = baml_compiler2_hir_ty::facts::Facts::judging(
                db,
                std::collections::HashMap::default(),
            );
            let Some(Definition::Class(class)) = facts.definition_of(qtn) else {
                continue;
            };
            if best
                .as_ref()
                .is_none_or(|(_, previous)| span.len() < previous.len())
            {
                best = Some((
                    ObjectLiteralPosition {
                        class,
                        written: fields.iter().map(|field| field.name.clone()).collect(),
                    },
                    span,
                ));
            }
        }
    }
    best.map(|(position, _)| position)
}

fn body_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    index: &'db FileSemanticIndex<'db>,
    scope_id: FileScopeId,
    seen: &mut Vec<baml_compiler2_hir::body::BodyOwnerId<'db>>,
) -> Option<(
    baml_compiler2_hir::body::OwnerBody,
    baml_compiler2_ast::AstSourceMap,
    &'db baml_compiler2_hir_ty::infer::InferenceResult<'db>,
)> {
    let owner_scope = enclosing_body_scope(index, scope_id)?;
    let owner = scope_body_owner(db, index, owner_scope)?;
    if seen.contains(&owner) {
        return None;
    }
    seen.push(owner);
    let body = baml_compiler2_hir::body::body(db, owner);
    let source_map = baml_compiler2_hir::body::body_source_map(db, owner)?;
    let inference = baml_compiler2_hir_ty::ide::infer_for_scope(
        db,
        index.scope_ids[owner_scope.index() as usize],
    )?;
    Some((body, source_map, inference))
}

fn local_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    name: &Name,
) -> Option<SymbolTarget<'db>> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    for scope_id in scope_candidates_at(db, file, index, offset) {
        if let Some(target) = local_in_scope(db, index, scope_id, offset, name) {
            return Some(target);
        }
    }
    None
}

fn local_in_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    index: &FileSemanticIndex<'db>,
    scope_id: FileScopeId,
    offset: TextSize,
    name: &Name,
) -> Option<SymbolTarget<'db>> {
    let declaration = index
        .ancestor_scopes(scope_id)
        .into_iter()
        .find_map(|ancestor_id| {
            let bindings = &index.scope_bindings[ancestor_id.index() as usize];
            bindings
                .bindings
                .iter()
                .enumerate()
                .rev()
                .find(|(_, binding)| {
                    binding.name == *name
                        && (binding.name_range.contains(offset)
                            || binding.name_range.start() == offset)
                })
                .map(|(binding_idx, _)| BindingId::local(ancestor_id, binding_idx))
        });

    let binding = declaration.or_else(|| index.visible_binding_at(scope_id, offset, name))?;

    let owner_scope = enclosing_body_scope(index, scope_id)?;
    let owner = scope_body_owner(db, index, owner_scope)?;

    Some(SymbolTarget::Local {
        owner,
        owner_scope,
        binding,
    })
}

fn scope_candidates_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    index: &FileSemanticIndex<'_>,
    offset: TextSize,
) -> Vec<FileScopeId> {
    let mut out = vec![index.scope_at_offset(offset, None)];
    for func in item_data::file_functions(db, file) {
        let span = item_data::function_source_map(db, *func).span;
        if !(span.contains(offset) || span.end() == offset) {
            continue;
        }
        if let Some(scope) = index.item_scope(baml_compiler2_hir::scope::ItemScopeOwner::Function(
            func.id(db),
        )) && !out.contains(&scope)
        {
            out.push(scope);
        }
    }
    out
}

pub(crate) fn enclosing_body_scope(
    index: &FileSemanticIndex<'_>,
    scope_id: FileScopeId,
) -> Option<FileScopeId> {
    index
        .ancestor_scopes(scope_id)
        .into_iter()
        .find(|ancestor_id| {
            matches!(
                index.scopes[ancestor_id.index() as usize].kind,
                ScopeKind::Function | ScopeKind::Let
            )
        })
}

pub(crate) fn scope_body_owner<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    index: &FileSemanticIndex<'db>,
    owner_scope: FileScopeId,
) -> Option<baml_compiler2_hir::body::BodyOwnerId<'db>> {
    use baml_compiler2_hir::body::BodyOwnerId;
    match item_data::scope_owner(db, index.scope_ids[owner_scope.index() as usize])? {
        item_data::ScopeOwner::Function(function) => Some(BodyOwnerId::Function(function)),
        item_data::ScopeOwner::Let(binding) => Some(BodyOwnerId::Let(binding)),
        _ => None,
    }
}

pub(crate) fn enclosing_function_scope(
    index: &FileSemanticIndex<'_>,
    scope_id: FileScopeId,
) -> Option<FileScopeId> {
    index
        .ancestor_scopes(scope_id)
        .into_iter()
        .find(|ancestor_id| {
            matches!(
                index.scopes[ancestor_id.index() as usize].kind,
                ScopeKind::Function
            )
        })
}

fn member_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    token_text: &str,
) -> Option<SymbolTarget<'db>> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(offset, None);
    let scope = &index.scopes[scope_id.index() as usize];
    let owner_scope = index.scope_ids[scope_id.index() as usize];

    match scope.kind {
        ScopeKind::Class => {
            let item_data::ScopeOwner::Class(class) = item_data::scope_owner(db, owner_scope)?
            else {
                return None;
            };
            let field_index = item_data::class_data(db, class)
                .fields
                .iter()
                .position(|field| field.name.as_str() == token_text)?;
            Some(SymbolTarget::Field {
                class: DeclRef::Source(class),
                field_index,
            })
        }
        ScopeKind::Enum => {
            let item_data::ScopeOwner::Enum(enum_loc) = item_data::scope_owner(db, owner_scope)?
            else {
                return None;
            };
            let variant_index = item_data::enum_data(db, enum_loc)
                .variants
                .iter()
                .position(|variant| variant.name.as_str() == token_text)?;
            Some(SymbolTarget::Variant {
                enum_loc: DeclRef::Source(enum_loc),
                variant_index,
            })
        }
        _ => {
            let owner_scope = enclosing_body_scope(index, scope_id)?;
            let func_owner = index.scope_ids[owner_scope.index() as usize];
            let owner = scope_body_owner(db, index, owner_scope)?;

            let inference = baml_compiler2_hir_ty::ide::infer_for_scope(db, func_owner)?;
            let body = baml_compiler2_hir::body::body(db, owner);
            let expr_body = body.expr_body()?;
            let source_map = baml_compiler2_hir::body::body_source_map(db, owner)?;

            member_access_at(db, offset, token_text, expr_body, &source_map, inference)
                .or_else(|| constructor_field_at(db, offset, expr_body, &source_map, inference))
        }
    }
}

pub(crate) enum TemplatePosition<'db> {
    Driver(FunctionLoc<'db>),
    DefaultText,
}

pub(crate) fn template_position_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<TemplatePosition<'_>> {
    use baml_compiler2_ast::{Expr, TemplateSegment, TemplateTag};

    fn in_code(
        segments: &[TemplateSegment],
        source_map: &baml_compiler2_ast::AstSourceMap,
        hit: &dyn Fn(TextRange) -> bool,
    ) -> bool {
        segments.iter().any(|segment| match segment {
            TemplateSegment::Text(_) => false,
            TemplateSegment::Interp(expr) | TemplateSegment::Effect { block: expr, .. } => {
                hit(source_map.expr_span(*expr))
            }
            TemplateSegment::For {
                binding,
                collection,
                body,
            } => {
                hit(source_map.pattern_span(*binding))
                    || hit(source_map.expr_span(*collection))
                    || in_code(body, source_map, hit)
            }
            TemplateSegment::CStyleFor {
                init,
                cond,
                step,
                body,
            } => {
                hit(source_map.stmt_span(*init))
                    || hit(source_map.expr_span(*cond))
                    || step.is_some_and(|step| hit(source_map.stmt_span(step)))
                    || in_code(body, source_map, hit)
            }
            TemplateSegment::If {
                branches,
                else_body,
            } => {
                branches.iter().any(|branch| {
                    hit(source_map.expr_span(branch.condition))
                        || in_code(&branch.body, source_map, hit)
                }) || else_body
                    .as_ref()
                    .is_some_and(|body| in_code(body, source_map, hit))
            }
        })
    }

    let hit = |span: TextRange| span.contains(offset) || span.end() == offset;

    let mut innermost: Option<(
        baml_compiler2_hir::loc::FunctionLoc<'_>,
        baml_compiler2_ast::ExprId,
        TextRange,
    )> = None;
    for func in item_data::file_functions(db, file) {
        if !hit(item_data::function_source_map(db, *func).span) {
            continue;
        }
        let body = baml_compiler2_hir::body::function_body(db, *func);
        let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() else {
            continue;
        };
        let Some(source_map) = baml_compiler2_hir::body::function_body_source_map(db, *func) else {
            continue;
        };
        for (expr_id, expr) in expr_body.exprs.iter() {
            if !matches!(expr, Expr::Template { .. }) {
                continue;
            }
            let span = source_map.expr_span(expr_id);
            if hit(span)
                && innermost
                    .as_ref()
                    .is_none_or(|(_, _, previous)| span.len() < previous.len())
            {
                innermost = Some((*func, expr_id, span));
            }
        }
    }
    let Some((func_loc, template_id, _)) = innermost else {
        return llm_prompt_position_at(db, file, offset);
    };

    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() else {
        return None;
    };
    let source_map = baml_compiler2_hir::body::function_body_source_map(db, func_loc)?;
    let Expr::Template { tag, segments } = &expr_body.exprs[template_id] else {
        return None;
    };

    if in_code(segments, &source_map, &hit) {
        return None;
    }

    match tag {
        TemplateTag::Custom { tag, .. } => {
            if hit(source_map.expr_span(*tag)) {
                return None;
            }
            let func_owner = item_data::function_scope(db, func_loc)?;
            let inference = baml_compiler2_hir_ty::ide::infer_for_scope(db, func_owner)?;
            match inference.member_resolutions.get(tag) {
                Some(baml_compiler2_hir_ty::infer::MemberResolution::Free {
                    func: baml_compiler2_hir::loc::DeclRef::Source(func),
                }) => Some(TemplatePosition::Driver(*func)),
                _ => Some(TemplatePosition::DefaultText),
            }
        }
        TemplateTag::Default { .. } => Some(TemplatePosition::DefaultText),
    }
}

pub(crate) fn template_driver_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'_>> {
    use baml_compiler2_ast::{Expr, TemplateTag};

    let hit = |span: TextRange| span.contains(offset) || span.end() == offset;
    if item_data::file_functions(db, file).iter().any(|func| {
        item_data::llm_prompt_spans(db, *func)
            .as_ref()
            .is_some_and(|spans| hit(spans.literal))
    }) {
        if let Some(package) =
            baml_compiler2_hir::package::lang_roots(db).get(baml_base::LangPackage::Ai)
            && let Some(Definition::Function(func)) =
                baml_compiler2_hir::package::package_items(db, package)
                    .lookup_value(&[], &Name::new("prompt"))
        {
            return Some(func);
        }
        return None;
    }
    for func in item_data::file_functions(db, file) {
        if !hit(item_data::function_source_map(db, *func).span) {
            continue;
        }
        let body = baml_compiler2_hir::body::function_body(db, *func);
        let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() else {
            continue;
        };
        let Some(source_map) = baml_compiler2_hir::body::function_body_source_map(db, *func) else {
            continue;
        };
        for (expr_id, expr) in expr_body.exprs.iter() {
            let Expr::Template {
                tag: TemplateTag::Custom { tag, .. },
                ..
            } = expr
            else {
                continue;
            };
            if !hit(source_map.expr_span(expr_id)) {
                continue;
            }
            let func_owner = item_data::function_scope(db, *func)?;
            let inference = baml_compiler2_hir_ty::ide::infer_for_scope(db, func_owner)?;
            if let Some(baml_compiler2_hir_ty::infer::MemberResolution::Free {
                func: baml_compiler2_hir::loc::DeclRef::Source(func),
            }) = inference.member_resolutions.get(tag)
            {
                return Some(*func);
            }
        }
    }
    None
}

fn llm_prompt_position_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<TemplatePosition<'_>> {
    let hit = |span: TextRange| span.contains(offset) || span.end() == offset;
    let spans = item_data::file_functions(db, file)
        .iter()
        .find_map(|func| {
            item_data::llm_prompt_spans(db, *func)
                .as_ref()
                .filter(|spans| hit(spans.literal))
        })?;
    if spans.code.iter().any(|&span| hit(span)) {
        return None;
    }

    match baml_compiler2_hir::package::lang_roots(db)
        .get(baml_base::LangPackage::Ai)
        .and_then(|package| {
            baml_compiler2_hir::package::package_items(db, package)
                .lookup_value(&[], &Name::new("prompt"))
        }) {
        Some(Definition::Function(func)) => Some(TemplatePosition::Driver(func)),
        _ => Some(TemplatePosition::DefaultText),
    }
}

fn operator_head(token: &syntax::TokenRef, offset: TextSize) -> (TextSize, TokenKind) {
    use baml_syntax::ops::{AnyOperator, OpTok};
    let tokens = token.tree().tokens();
    for back in 1..=2u32 {
        let Some(start) = token.idx().0.checked_sub(back) else {
            break;
        };
        let start = TokenIdx(start);
        if let Some(op) = OpTok::<AnyOperator>::at(tokens, start)
            && op.tokens().any(|t| t == token.idx())
        {
            return (tokens.range(start).start(), tokens.kind(start));
        }
    }
    (offset, token.kind())
}

fn operator_target_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    kind: TokenKind,
) -> Option<SymbolTarget<'_>> {
    use baml_compiler2_ast::Expr;
    use baml_compiler2_hir_ty::ops;

    const OPERATOR_START: KindSet = KindSet::new(&[
        TokenKind::Plus,
        TokenKind::Minus,
        TokenKind::Star,
        TokenKind::Slash,
        TokenKind::Percent,
        TokenKind::And,
        TokenKind::Pipe,
        TokenKind::Caret,
        TokenKind::LessLess,
        TokenKind::EqualsEquals,
        TokenKind::NotEquals,
        TokenKind::Less,
        TokenKind::Greater,
        TokenKind::LessEquals,
        TokenKind::PlusEquals,
        TokenKind::MinusEquals,
        TokenKind::StarEquals,
        TokenKind::SlashEquals,
        TokenKind::PercentEquals,
        TokenKind::AndEquals,
        TokenKind::PipeEquals,
        TokenKind::CaretEquals,
        TokenKind::LessLessEquals,
        TokenKind::LBracket,
        TokenKind::RBracket,
    ]);
    if !OPERATOR_START.contains(kind) {
        return None;
    }

    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let scope_id = index.scope_at_offset(offset, None);
    let func_scope = enclosing_function_scope(index, scope_id)?;
    let func_owner = index.scope_ids[func_scope.index() as usize];
    let item_data::ScopeOwner::Function(func_loc) = item_data::scope_owner(db, func_owner)? else {
        return None;
    };
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() else {
        return None;
    };
    let source_map = baml_compiler2_hir::body::function_body_source_map(db, func_loc)?;

    let mut claim: Option<(
        TextRange,
        ops::OperatorDispatch,
        baml_compiler2_ast::ExprId,
        Option<baml_compiler2_ast::ExprId>,
    )> = None;
    let mut narrower = |span: TextRange,
                        dispatch: ops::OperatorDispatch,
                        lhs: baml_compiler2_ast::ExprId,
                        rhs: Option<baml_compiler2_ast::ExprId>| {
        if claim.is_none_or(|(previous, ..)| span.len() < previous.len()) {
            claim = Some((span, dispatch, lhs, rhs));
        }
    };
    let inside = |operand: baml_compiler2_ast::ExprId| {
        let span = source_map.expr_span(operand);
        span.contains(offset) && span.end() != offset
    };
    for (expr_id, expr) in expr_body.exprs.iter() {
        let span = source_map.expr_span(expr_id);
        if !(span.contains(offset) || span.end() == offset) {
            continue;
        }
        match expr {
            Expr::Binary { op, lhs, rhs } => {
                if let Some(dispatch) = ops::binary_operator(*op)
                    && !inside(*lhs)
                    && !inside(*rhs)
                {
                    narrower(span, dispatch, *lhs, Some(*rhs));
                }
            }
            Expr::Unary { op, expr: operand } => {
                if let Some(dispatch) = ops::unary_operator(*op)
                    && !inside(*operand)
                {
                    narrower(span, dispatch, *operand, None);
                }
            }
            Expr::Index { base, index } if !inside(*base) && !inside(*index) => {
                narrower(span, ops::INDEX_DISPATCH, *base, Some(*index));
            }
            _ => {}
        }
    }

    for (stmt_id, stmt) in expr_body.stmts.iter() {
        let baml_compiler2_ast::Stmt::AssignOp { target, op, value } = stmt else {
            continue;
        };
        let span = source_map.stmt_span(stmt_id);
        if (span.contains(offset) || span.end() == offset) && !inside(*target) && !inside(*value) {
            narrower(span, ops::assign_operator(*op), *target, Some(*value));
        }
    }

    let (_, dispatch, lhs, rhs) = claim?;
    let inference = baml_compiler2_hir_ty::ide::infer_for_scope(db, func_owner)?;
    if dispatch == ops::INDEX_DISPATCH
        && tuple_slots(db, inference.type_of_expr.get(&lhs)?).is_some()
    {
        return None;
    }
    let lhs_ty = baml_type::interned::Ty::from_plain(inference.type_of_expr.get(&lhs)?);
    let rhs_ty = rhs
        .and_then(|rhs| inference.type_of_expr.get(&rhs))
        .map(baml_type::interned::Ty::from_plain);
    let func = ops::operator_method(db, dispatch, &lhs_ty, rhs_ty.as_ref())?;
    Some(SymbolTarget::Method {
        func: DeclRef::Source(func),
    })
}

fn declaration_name_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<SymbolTarget<'_>> {
    let hit = |span: TextRange| span.contains(offset) || span.end() == offset;

    for func in item_data::file_functions(db, file) {
        if hit(item_data::function_source_map(db, *func).name_span)
            && item_data::method_owner(db, *func).is_some()
        {
            return Some(SymbolTarget::Method {
                func: DeclRef::Source(*func),
            });
        }
    }

    for iface in item_data::file_interfaces(db, file) {
        let source_map = item_data::interface_source_map(db, *iface);
        if !hit(source_map.span) {
            continue;
        }
        for (assoc_index, assoc) in source_map.associated_type_spans.iter().enumerate() {
            if hit(assoc.name_span) {
                return Some(SymbolTarget::AssociatedType {
                    iface: *iface,
                    assoc_index,
                });
            }
        }
        for (field_index, span) in source_map.field_name_spans.iter().enumerate() {
            if hit(*span) {
                return Some(SymbolTarget::InterfaceField {
                    iface: DeclRef::Source(*iface),
                    field_index,
                });
            }
        }
    }

    for block in item_data::file_impls(db, file) {
        let source_map = item_data::impl_block_source_map(db, *block);
        if !hit(source_map.span) {
            continue;
        }
        let binding_index = source_map
            .associated_type_bindings
            .iter()
            .position(|binding| hit(binding.name_span))?;
        let data = item_data::impl_block_data(db, *block);
        let bound_name = &data.associated_type_bindings.get(binding_index)?.name;
        let facts = baml_compiler2_hir_ty::impls::impl_facts(db, *block).resolved()?;
        let interface = &facts.interface.name;
        let package = interface.root();
        let Some(Definition::Interface(iface)) =
            baml_compiler2_hir::package::package_items(db, package)
                .lookup_type(interface.namespace(), interface.name())
        else {
            return None;
        };
        let assoc_index = item_data::interface_data(db, iface)
            .associated_types
            .iter()
            .position(|assoc| &assoc.name == bound_name)?;
        return Some(SymbolTarget::AssociatedType { iface, assoc_index });
    }

    None
}

fn member_access_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    offset: TextSize,
    token_text: &str,
    expr_body: &baml_compiler2_ast::ExprBody,
    source_map: &baml_compiler2_ast::AstSourceMap,
    inference: &baml_compiler2_hir_ty::infer::InferenceResult<'db>,
) -> Option<SymbolTarget<'db>> {
    use baml_compiler2_ast::Expr;

    let mut best: Option<(baml_compiler2_ast::ExprId, TextRange, Option<usize>)> = None;
    for (expr_id, expr) in expr_body.exprs.iter() {
        match expr {
            Expr::MemberAccess { member, .. } => {
                if member.as_str() != token_text {
                    continue;
                }
                let span = source_map.expr_span(expr_id);
                if !span.contains(offset) && span.end() != offset {
                    continue;
                }
                if best.is_none_or(|(_, prev_span, _)| span.len() < prev_span.len()) {
                    best = Some((expr_id, span, None));
                }
            }
            Expr::Path(segments) if segments.len() >= 2 => {
                let segment_idx = segments[1..]
                    .iter()
                    .enumerate()
                    .find(|(idx, seg)| {
                        if seg.as_str() != token_text {
                            return false;
                        }
                        let seg_span = source_map.path_segment_span(expr_id, *idx + 1);
                        seg_span.contains(offset) || seg_span.end() == offset
                    })
                    .map(|(idx, _)| idx + 1);
                if segment_idx.is_none() {
                    continue;
                }
                let span = source_map.expr_span(expr_id);
                if best.is_none_or(|(_, prev_span, _)| span.len() < prev_span.len()) {
                    best = Some((expr_id, span, segment_idx));
                }
            }
            _ => {}
        }
    }

    let (expr_id, _, path_seg_idx) = best?;

    let resolution = if let Some(seg_idx) = path_seg_idx {
        inference
            .path_segment_at_written(expr_id, seg_idx)
            .and_then(|step| step.resolution.as_ref())
            .or_else(|| inference.member_resolutions.get(&expr_id))
    } else {
        inference.member_resolutions.get(&expr_id)
    };

    member_resolution_target(db, resolution?)
}

pub(crate) fn member_resolution_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    resolution: &baml_compiler2_hir_ty::infer::MemberResolution<'db>,
) -> Option<SymbolTarget<'db>> {
    use baml_compiler2_hir_ty::{
        extern_loc::{extern_class_row, extern_enum_row, extern_interface_method},
        infer::{MemberResolution, MethodCallee},
    };

    match resolution {
        MemberResolution::Field { class, field } => {
            let field_index = match class {
                DeclRef::Source(class) => item_data::class_data(db, *class)
                    .fields
                    .iter()
                    .position(|f| f.name == *field)?,
                DeclRef::External(class) => extern_class_row(db, *class)
                    .body
                    .fields()
                    .iter()
                    .position(|(name, ..)| name == field)?,
            };
            Some(SymbolTarget::Field {
                class: *class,
                field_index,
            })
        }
        MemberResolution::Variant { enum_loc, variant } => {
            let variant_index = match enum_loc {
                DeclRef::Source(enum_loc) => item_data::enum_data(db, *enum_loc)
                    .variants
                    .iter()
                    .position(|v| v.name == *variant)?,
                DeclRef::External(enum_loc) => extern_enum_row(db, *enum_loc)
                    .variants
                    .iter()
                    .position(|name| name == variant)?,
            };
            Some(SymbolTarget::Variant {
                enum_loc: *enum_loc,
                variant_index,
            })
        }
        MemberResolution::Free {
            func: DeclRef::Source(func),
        } => Some(SymbolTarget::Item(DeclRef::Source(Definition::Function(
            *func,
        )))),
        MemberResolution::Free {
            func: DeclRef::External(func),
        } => Some(SymbolTarget::Item(DeclRef::External(
            ExternDefinition::Function(*func),
        ))),
        MemberResolution::Method {
            callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
            ..
        } => Some(SymbolTarget::Method { func: *func }),
        MemberResolution::Method {
            callee: MethodCallee::Virtual {
                interface, method, ..
            },
            ..
        } => {
            let func = match interface {
                DeclRef::Source(interface) => DeclRef::Source(
                    *item_data::interface_data(db, *interface)
                        .methods
                        .iter()
                        .find(|&&fn_loc| item_data::function_data(db, fn_loc).name == *method)?,
                ),
                DeclRef::External(interface) => {
                    DeclRef::External(extern_interface_method(db, interface.head(db), method)?)
                }
            };
            Some(SymbolTarget::Method { func })
        }
        MemberResolution::InterfaceVirtualField {
            interface,
            field_index,
            ..
        } => Some(SymbolTarget::InterfaceField {
            iface: *interface,
            field_index: *field_index as usize,
        }),
    }
}

fn constructor_field_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    offset: TextSize,
    expr_body: &baml_compiler2_ast::ExprBody,
    source_map: &baml_compiler2_ast::AstSourceMap,
    inference: &baml_compiler2_hir_ty::infer::InferenceResult<'db>,
) -> Option<SymbolTarget<'db>> {
    use baml_compiler2_ast::Expr;
    use baml_type::Ty;

    for (expr_id, expr) in expr_body.exprs.iter() {
        let Expr::Object { fields, .. } = expr else {
            continue;
        };
        let span = source_map.expr_span(expr_id);
        if !span.contains(offset) && span.end() != offset {
            continue;
        }

        let field = fields.iter().find(|field| {
            let name_span = source_map.object_field_name_span(expr_id, field.value);
            name_span.contains(offset) || name_span.end() == offset
        })?;

        let obj_ty = inference.type_of_expr.get(&expr_id)?.clone();
        let Ty::Class(ref qtn, _) = obj_ty else {
            return None;
        };
        let class = constructed_class(db, qtn)?;
        let field_index = match class {
            DeclRef::Source(class) => item_data::class_data(db, class)
                .fields
                .iter()
                .position(|f| f.name == field.name)?,
            DeclRef::External(class) => {
                baml_compiler2_hir_ty::extern_loc::extern_class_row(db, class)
                    .body
                    .fields()
                    .iter()
                    .position(|(name, _, _)| *name == field.name)?
            }
        };
        return Some(SymbolTarget::Field { class, field_index });
    }
    None
}

pub(crate) fn constructed_class<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &baml_type::DeclName,
) -> Option<baml_compiler2_hir_ty::extern_loc::ClassRef<'db>> {
    if let Some(class) = baml_compiler2_hir_ty::extern_loc::mounted_class_loc(db, qtn) {
        return Some(DeclRef::External(class));
    }
    let pkg_items = baml_compiler2_hir::package::package_items(db, qtn.root());
    match pkg_items.lookup_type(qtn.namespace(), qtn.name())? {
        Definition::Class(class) => Some(DeclRef::Source(class)),
        _ => None,
    }
}

pub fn target_definition<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: SymbolTarget<'db>,
) -> Option<Location> {
    match target {
        SymbolTarget::Item(DeclRef::Source(def)) => {
            let (file, range) = syntax::definition_span(db, def)?;
            Some(Location { file, range })
        }
        SymbolTarget::Item(DeclRef::External(_)) => None,
        SymbolTarget::Local { owner, binding, .. } => {
            let file = owner.file(db);
            match binding.kind {
                BindingKind::Local(idx) => {
                    let index = baml_compiler2_hir::file_semantic_index(db, file);
                    let local = index.scope_bindings[binding.scope.index() as usize]
                        .bindings
                        .get(idx as usize)?;
                    let range = baml_compiler2_hir::body::body_source_map(db, owner)
                        .and_then(|source_map| source_map.bind_name_span(local.bind_pattern))
                        .unwrap_or(local.name_range);
                    Some(Location { file, range })
                }
                BindingKind::Parameter(idx) => {
                    let baml_compiler2_hir::body::BodyOwnerId::Function(func) = owner else {
                        return None;
                    };
                    let sig_map =
                        baml_compiler2_hir::signature::function_signature_source_map(db, func);
                    let range = sig_map.param_name_spans.get(idx).copied()?;
                    Some(Location { file, range })
                }
            }
        }
        SymbolTarget::Field {
            class: DeclRef::Source(class),
            field_index,
        } => {
            let range = *item_data::class_source_map(db, class)
                .field_name_spans
                .get(field_index)?;
            Some(Location {
                file: class.file(db),
                range,
            })
        }
        SymbolTarget::Variant {
            enum_loc: DeclRef::Source(enum_loc),
            variant_index,
        } => {
            let range = *item_data::enum_source_map(db, enum_loc)
                .variant_name_spans
                .get(variant_index)?;
            Some(Location {
                file: enum_loc.file(db),
                range,
            })
        }
        SymbolTarget::Method {
            func: DeclRef::Source(func),
        } => Some(Location {
            file: func.file(db),
            range: item_data::function_source_map(db, func).name_span,
        }),
        SymbolTarget::InterfaceField {
            iface: DeclRef::Source(iface),
            field_index,
        } => {
            let range = *item_data::interface_source_map(db, iface)
                .field_name_spans
                .get(field_index)?;
            Some(Location {
                file: iface.file(db),
                range,
            })
        }
        SymbolTarget::AssociatedType { iface, assoc_index } => {
            let range = item_data::interface_source_map(db, iface)
                .associated_type_spans
                .get(assoc_index)?
                .name_span;
            Some(Location {
                file: iface.file(db),
                range,
            })
        }
        SymbolTarget::Field {
            class: DeclRef::External(_),
            ..
        }
        | SymbolTarget::Variant {
            enum_loc: DeclRef::External(_),
            ..
        }
        | SymbolTarget::Method {
            func: DeclRef::External(_),
        }
        | SymbolTarget::InterfaceField {
            iface: DeclRef::External(_),
            ..
        } => None,
    }
}
