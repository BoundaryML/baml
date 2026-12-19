use std::path::PathBuf;

use baml_base::SourceFile;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorContext {
    pub function_name: Option<String>,
    pub is_workflow: bool,
    pub workflow_memberships: Vec<String>,
    pub source_expr_id: Option<u32>,
    #[serde(default)]
    pub source_expr_candidates: Vec<u32>,
    #[serde(default)]
    pub source_expr_function_name: Option<String>,
    pub test_name: Option<String>,
    #[serde(default)]
    pub cursor_offset: Option<u32>,
}

fn func_origin_rank(origin: baml_compiler2_ast::ast::FunctionOrigin) -> u8 {
    use baml_compiler2_ast::ast::FunctionOrigin;
    match origin {
        FunctionOrigin::UserDefined => 0,
        FunctionOrigin::Companion => 1,
        FunctionOrigin::Internal | FunctionOrigin::TestInitializer => 2,
        FunctionOrigin::AutoDerive => 3,
    }
}

pub fn playground_cursor_context(
    db: &dyn baml_db::LocatedDb,
    files: &[SourceFile],
    file_path: &str,
    byte_offset: u32,
) -> CursorContext {
    let empty = CursorContext {
        function_name: None,
        is_workflow: false,
        workflow_memberships: vec![],
        source_expr_id: None,
        source_expr_candidates: vec![],
        source_expr_function_name: None,
        test_name: None,
        cursor_offset: Some(byte_offset),
    };

    let Some(source_file) = find_source_file(db, files, file_path) else {
        return empty;
    };

    let offset = text_size::TextSize::from(byte_offset);

    let Some(token) = crate::syntax::find_token_at_offset(db, source_file, offset) else {
        return empty;
    };

    if token.kind() == baml_syntax::token::TokenKind::HeaderComment {
        return cursor_context_positional(db, files, source_file, offset);
    }

    if token.is_ident() {
        let name = baml_base::Name::from(token.text().to_string());

        let resolved = baml_compiler2_hir::resolve::resolve_name_at(db, source_file, offset, &name);

        match resolved {
            baml_compiler2_hir::resolve::ResolvedName::Item(def)
            | baml_compiler2_hir::resolve::ResolvedName::Builtin(def) => {
                use baml_compiler2_hir::contributions::Definition;
                match &def {
                    Definition::Function(_) => {
                        return cursor_context_for_definition(db, files, source_file, offset, def);
                    }
                    _ => {
                    }
                }
            }
            baml_compiler2_hir::resolve::ResolvedName::Local { .. } => {
                return cursor_context_for_local(db, files, source_file, offset);
            }
            baml_compiler2_hir::resolve::ResolvedName::Unknown => {
            }
        }
    }

    cursor_context_positional(db, files, source_file, offset)
}

fn cursor_context_positional(
    db: &dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
    source_file: SourceFile,
    offset: text_size::TextSize,
) -> CursorContext {
    let (func_name, is_workflow) = match find_enclosing_function(db, source_file, offset) {
        Some((name, workflow)) => (Some(name), workflow),
        None => (None, false),
    };

    let workflow_memberships = func_name
        .as_ref()
        .map(|n| find_workflow_memberships(db, files, n))
        .unwrap_or_default();

    let (source_expr_id, source_expr_candidates) = find_source_expr_ids_at(db, source_file, offset);

    CursorContext {
        function_name: func_name.clone(),
        is_workflow,
        workflow_memberships,
        source_expr_id,
        source_expr_candidates,
        source_expr_function_name: func_name,
        test_name: None,
        cursor_offset: Some(u32::from(offset)),
    }
}

fn cursor_context_for_definition(
    db: &dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
    source_file: SourceFile,
    offset: text_size::TextSize,
    def: baml_compiler2_hir::contributions::Definition<'_>,
) -> CursorContext {
    use baml_compiler2_hir::contributions::Definition;

    match def {
        Definition::Function(func_loc) => {
            let sig = baml_compiler2_hir::signature::function_signature(db, func_loc);
            let body = baml_compiler2_hir::body::function_body(db, func_loc);
            let is_workflow = matches!(
                body.as_ref(),
                baml_compiler2_hir::body::FunctionBody::Expr(_)
            );

            let func_name =
                crate::symbols::playground_function_name_for_file(db, func_loc.file(db), &sig.name);
            let workflow_memberships = find_workflow_memberships(db, files, &func_name);

            let (source_expr_id, source_expr_candidates) =
                find_source_expr_ids_at(db, source_file, offset);
            let source_expr_function_name =
                find_enclosing_function(db, source_file, offset).map(|(name, _)| name);

            CursorContext {
                function_name: Some(func_name),
                is_workflow,
                workflow_memberships,
                source_expr_id,
                source_expr_candidates,
                source_expr_function_name,
                test_name: None,
                cursor_offset: Some(u32::from(offset)),
            }
        }
        _ => {
            CursorContext {
                function_name: None,
                is_workflow: false,
                workflow_memberships: vec![],
                source_expr_id: None,
                source_expr_candidates: vec![],
                source_expr_function_name: None,
                test_name: None,
                cursor_offset: Some(u32::from(offset)),
            }
        }
    }
}

fn cursor_context_for_local(
    db: &dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
    source_file: SourceFile,
    offset: text_size::TextSize,
) -> CursorContext {
    let (func_name, is_workflow) = match find_enclosing_function(db, source_file, offset) {
        Some((name, workflow)) => (Some(name), workflow),
        None => (None, false),
    };

    let workflow_memberships = func_name
        .as_ref()
        .map(|n| find_workflow_memberships(db, files, n))
        .unwrap_or_default();

    let (source_expr_id, source_expr_candidates) = find_source_expr_ids_at(db, source_file, offset);

    CursorContext {
        function_name: func_name.clone(),
        is_workflow,
        workflow_memberships,
        source_expr_id,
        source_expr_candidates,
        source_expr_function_name: func_name,
        test_name: None,
        cursor_offset: Some(u32::from(offset)),
    }
}

pub fn find_source_file(
    db: &dyn baml_db::LocatedDb,
    files: &[SourceFile],
    file_path: &str,
) -> Option<SourceFile> {
    let path = PathBuf::from(file_path);
    if let Some(&sf) = files.iter().find(|&&sf| db.file_location(sf) == path) {
        return Some(sf);
    }
    files
        .iter()
        .find(|&&sf| {
            let stored = db.file_location(sf);
            stored.ends_with(file_path) || file_path.ends_with(stored.to_string_lossy().as_ref())
        })
        .copied()
}

fn find_enclosing_function(
    db: &dyn baml_compiler2_hir::Db,
    source_file: SourceFile,
    offset: text_size::TextSize,
) -> Option<(String, bool)> {
    use baml_compiler2_hir::scope::ScopeKind;

    let index = baml_compiler2_hir::file_semantic_index(db, source_file);
    let scope_id = index.scope_at_offset(offset, None);
    let ancestors = index.ancestor_scopes(scope_id);

    let func_scope_id = ancestors.iter().find(|&&ancestor_id| {
        let scope = &index.scopes[ancestor_id.index() as usize];
        matches!(scope.kind, ScopeKind::Function)
    })?;

    let func_scope_range = index.scopes[func_scope_id.index() as usize].range;

    let func_loc = baml_compiler2_hir::item_data::file_functions(db, source_file)
        .iter()
        .copied()
        .filter(|&loc| {
            baml_compiler2_hir::item_data::function_source_map(db, loc).span == func_scope_range
        })
        .min_by_key(|&loc| {
            func_origin_rank(
                baml_compiler2_hir::item_data::function_data(db, loc)
                    .metadata
                    .origin,
            )
        })?;
    let sig = baml_compiler2_hir::signature::function_signature(db, func_loc);
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let is_workflow = matches!(
        body.as_ref(),
        baml_compiler2_hir::body::FunctionBody::Expr(_)
    );
    Some((
        crate::symbols::playground_function_name_for_file(db, source_file, &sig.name),
        is_workflow,
    ))
}

fn find_workflow_memberships(
    db: &dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
    target_function_name: &str,
) -> Vec<String> {
    let mut memberships = Vec::new();

    for &source_file in files {
        for &func_loc in baml_compiler2_hir::item_data::file_functions(db, source_file) {
            let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
            let func_name =
                crate::symbols::playground_function_name_for_file(db, source_file, &func_data.name);
            if func_data.name.as_str() == target_function_name || func_name == target_function_name
            {
                continue;
            }

            let body = baml_compiler2_hir::body::function_body(db, func_loc);

            if let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() {
                if expr_body_calls_function(expr_body, target_function_name) {
                    memberships.push(func_name);
                }
            }
        }
    }

    memberships
}

fn expr_body_calls_function(body: &baml_compiler2_ast::ExprBody, target_name: &str) -> bool {
    use baml_compiler2_ast::Expr;
    let target_leaf_name = target_name.rsplit('.').next().unwrap_or(target_name);
    for (_id, expr) in body.exprs.iter() {
        if let Expr::Call { callee, .. } = expr {
            if let Expr::Path(segments) = &body.exprs[*callee] {
                let callee_name = segments
                    .iter()
                    .map(AsRef::<str>::as_ref)
                    .collect::<Vec<_>>()
                    .join(".");
                if callee_name == target_name
                    || (segments.len() == 1 && segments[0].as_str() == target_leaf_name)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn expr_span_entry(
    source_map: &baml_compiler2_ast::AstSourceMap,
    expr_id: baml_compiler2_ast::ExprId,
) -> Option<(u32, text_size::TextSize)> {
    let raw = expr_id.into_raw();
    let idx = raw.into_u32() as usize;
    if idx >= source_map.expr_spans.len() {
        return None;
    }
    let span_idx = la_arena::Idx::<text_size::TextRange>::from_raw(raw);
    let range = &source_map.expr_spans[span_idx];
    Some((raw.into_u32(), range.len()))
}

fn find_source_expr_ids_at(
    db: &dyn baml_compiler2_hir::Db,
    source_file: SourceFile,
    offset: text_size::TextSize,
) -> (Option<u32>, Vec<u32>) {
    use baml_compiler2_hir::scope::ScopeKind;

    let index = baml_compiler2_hir::file_semantic_index(db, source_file);
    let scope_id = index.scope_at_offset(offset, None);
    let ancestors = index.ancestor_scopes(scope_id);

    let Some(func_scope_id) = ancestors.iter().find(|&&ancestor_id| {
        let scope = &index.scopes[ancestor_id.index() as usize];
        matches!(scope.kind, ScopeKind::Function)
    }) else {
        return (None, vec![]);
    };

    let func_scope_range = index.scopes[func_scope_id.index() as usize].range;
    if let Some(func_loc) = baml_compiler2_hir::item_data::file_functions(db, source_file)
        .iter()
        .copied()
        .filter(|&loc| {
            baml_compiler2_hir::item_data::function_source_map(db, loc).span == func_scope_range
        })
        .min_by_key(|&loc| {
            func_origin_rank(
                baml_compiler2_hir::item_data::function_data(db, loc)
                    .metadata
                    .origin,
            )
        })
    {
        let Some(source_map) = baml_compiler2_hir::body::function_body_source_map(db, func_loc)
        else {
            return (None, vec![]);
        };
        let body = baml_compiler2_hir::body::function_body(db, func_loc);
        let expr_body = match body.as_ref() {
            baml_compiler2_hir::body::FunctionBody::Expr(eb) => Some(eb),
            _ => None,
        };

        let mut containing: Vec<(u32, text_size::TextSize)> = Vec::new();
        #[allow(clippy::cast_possible_truncation)]
        for (idx, (_id, range)) in source_map.expr_spans.iter().enumerate() {
            if range.contains(offset) || range.end() == offset {
                containing.push((idx as u32, range.len()));
            }
        }

        #[allow(clippy::cast_possible_truncation)]
        if let Some(eb) = expr_body {
            for (idx, (_id, range)) in source_map.stmt_spans.iter().enumerate() {
                if !(range.contains(offset) || range.end() == offset) {
                    continue;
                }
                let idx_u32 = idx as u32;
                let stmt_id = la_arena::Idx::<baml_compiler2_ast::Stmt>::from_raw(
                    la_arena::RawIdx::from_u32(idx_u32),
                );
                let injected_expr = match &eb.stmts[stmt_id] {
                    baml_compiler2_ast::Stmt::HeaderComment { .. } => {
                        let tagged =
                            baml_compiler2_visualization::control_flow::STMT_SOURCE_EXPR_TAG
                                | idx_u32;
                        Some((tagged, range.len()))
                    }
                    baml_compiler2_ast::Stmt::Let {
                        initializer: Some(init),
                        ..
                    } => expr_span_entry(&source_map, *init),
                    baml_compiler2_ast::Stmt::Return(Some(expr_id)) => {
                        expr_span_entry(&source_map, *expr_id)
                    }
                    baml_compiler2_ast::Stmt::Expr(expr_id) => {
                        expr_span_entry(&source_map, *expr_id)
                    }
                    _ => None,
                };
                if let Some(entry) = injected_expr {
                    containing.push(entry);
                }
            }
        }

        #[allow(clippy::cast_possible_truncation)]
        if let Some(eb) = expr_body {
            let mut governing: Option<(u32, text_size::TextSize)> = None;
            for (idx, (_id, range)) in source_map.stmt_spans.iter().enumerate() {
                let idx_u32 = idx as u32;
                let stmt_id = la_arena::Idx::<baml_compiler2_ast::Stmt>::from_raw(
                    la_arena::RawIdx::from_u32(idx_u32),
                );
                if !matches!(
                    &eb.stmts[stmt_id],
                    baml_compiler2_ast::Stmt::HeaderComment { .. }
                ) {
                    continue;
                }
                if range.start() > offset {
                    continue;
                }
                let header_scope = index.scope_at_offset(range.start(), None);
                let header_scope_range = index.scopes[header_scope.index() as usize].range;
                if !(header_scope_range.contains(offset) || header_scope_range.end() == offset) {
                    continue;
                }
                let take = match governing {
                    None => true,
                    Some((_, start)) => range.start() > start,
                };
                if take {
                    governing = Some((idx_u32, range.start()));
                }
            }
            if let Some((idx_u32, _)) = governing {
                let tagged =
                    baml_compiler2_visualization::control_flow::STMT_SOURCE_EXPR_TAG | idx_u32;
                containing.push((tagged, func_scope_range.len()));
            }
        }

        containing.sort_by_key(|&(_, len)| len);
        let mut seen = std::collections::HashSet::new();
        let candidates: Vec<u32> = containing
            .iter()
            .filter_map(|&(id, _)| if seen.insert(id) { Some(id) } else { None })
            .collect();

        let best = candidates.first().copied();
        return (best, candidates);
    }

    (None, vec![])
}
