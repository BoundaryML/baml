use std::{collections::HashMap, sync::Arc};

use baml_base::SourceFile;
use baml_compiler2_ast::{Expr, ExprBody, ExprId};
use baml_compiler2_hir::{
    resolve::{ResolvedName, resolve_name_at, resolve_namespace_prefix, resolve_path_at},
    scope::{ScopeId, ScopeKind},
};
use baml_compiler2_hir_ty::{ide::scope_body, infer::InferenceResult};
use text_size::{TextRange, TextSize};

use super::{ModifierSet, SemanticTokenType, classify};

pub(super) type ResolutionIndex = HashMap<TextRange, (SemanticTokenType, ModifierSet)>;

fn record(index: &mut ResolutionIndex, span: TextRange, class: (SemanticTokenType, ModifierSet)) {
    if !span.is_empty() {
        index.entry(span).or_insert(class);
    }
}

pub(super) fn resolve_token_class(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    range: TextRange,
) -> Option<(SemanticTokenType, ModifierSet)> {
    let sem_index = baml_compiler2_hir::file_semantic_index(db, file);
    let mut fsi = sem_index.scope_at_offset(range.start(), None);
    loop {
        let mut owner_fsi = fsi;
        loop {
            let scope = &sem_index.scopes[owner_fsi.index() as usize];
            let stops = match scope.kind {
                ScopeKind::Function | ScopeKind::Let => true,
                ScopeKind::Lambda => !scope.is_template_body,
                _ => false,
            };
            if stops {
                break;
            }
            let Some(parent) = scope.parent else {
                break;
            };
            owner_fsi = parent;
        }
        let owner = sem_index.scope_ids[owner_fsi.index() as usize];
        if let Some(class) = scope_resolution_index(db, owner).get(&range).copied() {
            return Some(class);
        }
        fsi = sem_index.scopes[fsi.index() as usize].parent?;
    }
}

#[salsa::tracked(returns(clone))]
pub(super) fn scope_resolution_index(
    db: &dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'_>,
) -> Arc<ResolutionIndex> {
    let mut index = ResolutionIndex::new();
    if let Some(body) = scope_body(db, scope_id) {
        let inference = baml_compiler2_hir_ty::infer::infer_body(db, body.owner);
        index_function(
            db,
            scope_id.file(db),
            body.root,
            &body.expr_body,
            &body.source_map,
            inference,
            &mut index,
        );
    }
    Arc::new(index)
}

pub(super) fn build(db: &dyn baml_compiler2_hir::Db, file: SourceFile) -> ResolutionIndex {
    let mut index = ResolutionIndex::new();
    let sem_index = baml_compiler2_hir::file_semantic_index(db, file);
    for (i, scope) in sem_index.scopes.iter().enumerate() {
        if scope.is_template_body
            || !matches!(
                scope.kind,
                ScopeKind::Function | ScopeKind::Lambda | ScopeKind::Let
            )
        {
            continue;
        }
        for (&span, &class) in scope_resolution_index(db, sem_index.scope_ids[i]).iter() {
            record(&mut index, span, class);
        }
    }
    index
}

fn index_function(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    root: Option<baml_compiler2_ast::ExprId>,
    expr_body: &ExprBody,
    source_map: &baml_compiler2_ast::AstSourceMap,
    inference: &InferenceResult<'_>,
    index: &mut ResolutionIndex,
) {
    let nodes = root
        .map(|root| expr_body.reachable_excluding_lambdas(root))
        .unwrap_or_default();
    for node in nodes {
        let baml_compiler2_ast::BodyNode::Expr(expr_id) = node else {
            continue;
        };
        let expr = &expr_body.exprs[expr_id];
        match expr {
            Expr::Path(segments)
                if inference
                    .global_roots
                    .get(&expr_id)
                    .is_some_and(|root| root.segments > 1) =>
            {
                let root = inference.global_roots[&expr_id];
                let foreign = match root.binding {
                    baml_compiler2_hir::loc::DeclRef::Source(binding) => {
                        baml_compiler2_hir::file_package::file_package(db, binding.file(db)).root
                            != baml_compiler2_hir::file_package::file_package(db, file).root
                    }
                    baml_compiler2_hir::loc::DeclRef::External(_) => true,
                };
                for k in 0..root.segments {
                    let span = source_map.path_segment_span(expr_id, k);
                    let class = if k + 1 == root.segments {
                        (SemanticTokenType::Variable, ModifierSet::READONLY)
                    } else {
                        classify::namespace_class(foreign)
                    };
                    record(index, span, class);
                }
                if segments.len() > root.segments {
                    index_path_tail(db, file, expr_id, segments, source_map, inference, index);
                }
            }
            Expr::Path(segments) if !segments.is_empty() => {
                let seg_span = source_map.path_segment_span(expr_id, 0);
                let root_span = TextRange::at(seg_span.start(), TextSize::of(segments[0].as_str()));
                let resolved_root = resolve_name_at(db, file, root_span.start(), &segments[0]);
                match classify::classify_resolved(&resolved_root) {
                    Some(class) => record(index, root_span, class),
                    None if classify::classify_primitive(segments[0].as_str()).is_some() => {
                        if let Some(class) = classify::classify_primitive(segments[0].as_str()) {
                            record(index, root_span, class);
                        }
                    }
                    None if segments.len() > 1 => {
                        if let Some(builtin) = resolve_namespace_prefix(db, file, &segments[0..1]) {
                            record(index, root_span, classify::namespace_class(builtin));
                        }
                    }
                    None => {}
                }

                if segments.len() > 1 {
                    index_path_tail(db, file, expr_id, segments, source_map, inference, index);
                }
            }

            Expr::MemberAccess { .. }
            | Expr::OptionalMemberAccess { .. }
            | Expr::QualifiedPath { .. } => {
                if let Some(span) = source_map.member_name_span(expr_id)
                    && let Some(res) = inference.member_resolutions.get(&expr_id)
                {
                    record(index, span, classify::classify_member(res));
                }
            }

            _ => {}
        }
    }
}

fn index_path_tail(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    expr_id: ExprId,
    segments: &[baml_base::Name],
    source_map: &baml_compiler2_ast::AstSourceMap,
    inference: &InferenceResult<'_>,
    index: &mut ResolutionIndex,
) {
    let root_span = source_map.path_segment_span(expr_id, 0);
    let local_root = matches!(
        resolve_name_at(db, file, root_span.start(), &segments[0]),
        ResolvedName::Local { .. }
    );
    let members = inference.path_resolutions.get(&expr_id);
    let leaf = segments.len() - 1;
    let first_member = inference.path_root_qualifiers(expr_id) + 1;

    for k in first_member..segments.len() {
        let span = source_map.path_segment_span(expr_id, k);
        if let Some(res) = inference
            .path_segment_at_written(expr_id, k)
            .and_then(|s| s.resolution.as_ref())
        {
            record(index, span, classify::classify_member(res));
            continue;
        }
        if k == leaf
            && members.is_none()
            && let Some(res) = inference.member_resolutions.get(&expr_id)
        {
            record(index, span, classify::classify_member(res));
            continue;
        }
        if local_root {
            continue;
        }
        let resolved = resolve_path_at(db, file, span.start(), &segments[0..=k], None);
        match classify::classify_resolved(&resolved) {
            Some(class) => record(index, span, class),
            None => {
                if let Some(builtin) = resolve_namespace_prefix(db, file, &segments[0..=k]) {
                    record(index, span, classify::namespace_class(builtin));
                }
            }
        }
    }
}
