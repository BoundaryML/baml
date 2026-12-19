use std::sync::Arc;

use baml_base::{AttributePosition, Name, SourceFile};
use baml_compiler_diagnostics::{diagnostic::DiagnosticId, runtime_type::SerializedKeyContainer};
use baml_compiler2_ast::{self as ast, LoweringDiagnostic};
use rustc_hash::FxHashMap;
use text_size::{TextRange, TextSize};

use crate::{
    contributions::{Contribution, Definition, DefinitionKind, FileSymbolContributions},
    diagnostic::{Hir2Diagnostic, MagicMethod, MemberSite},
    file_package::file_package,
    ids::{ClassMarker, FunctionMarker, LocalItemId},
    item_tree::{ImplBlock, InterfaceFieldLink},
    loc::{ClassLoc, EnumLoc, FunctionLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    scope::{FileScopeId, ItemScopeOwner, Scope, ScopeId, ScopeKind},
    semantic_index::{
        BindingId, DefinitionSite, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        LocalBinding, PathResolution, ScopeBindings, SemanticIndexExtra,
        visible_binding_at_in_scopes,
    },
};

#[derive(Debug, Clone)]
struct PathRootReference {
    name: Name,
    use_scope: FileScopeId,
    use_offset: TextSize,
    owner_lambda: Option<FileScopeId>,
}

type PatternNames = FxHashMap<Name, (TextRange, ast::PatId)>;

fn impl_head_name(te: &ast::TypeExpr) -> Name {
    match &te.kind {
        ast::TypeExprKind::Path { path, .. } => {
            path.last().cloned().unwrap_or_else(|| Name::new("#path"))
        }
        _ => Name::new("#nonpath"),
    }
}

pub struct SemanticIndexBuilder<'db> {
    db: &'db dyn crate::Db,
    file: SourceFile,
    namespace_path: Vec<Name>,

    scopes: Vec<Scope>,
    scope_bindings: Vec<ScopeBindings>,
    item_scopes: FxHashMap<ItemScopeOwner, FileScopeId>,
    scope_stack: Vec<FileScopeId>,
    class_depth: u32,
    last_class: Option<LocalItemId<ClassMarker>>,

    expr_scopes: Vec<(ExprMetadataKey, FileScopeId)>,
    lambda_scopes: Vec<(ExprMetadataKey, FileScopeId)>,

    path_resolutions: Vec<(ExprMetadataKey, PathResolution)>,
    expr_metadata_scope_stack: Vec<ExprMetadataScope>,
    path_root_references: Vec<PathRootReference>,
    lambda_stack: Vec<FileScopeId>,

    item_tree: crate::item_tree::builder::ItemTreeBuilder,
    type_contributions: Vec<(Name, Contribution<'db>)>,
    value_contributions: Vec<(Name, Contribution<'db>)>,
    diagnostics: Vec<Hir2Diagnostic>,
    lowering_diagnostics: Vec<LoweringDiagnostic>,
}

impl<'db> SemanticIndexBuilder<'db> {
    pub fn new(db: &'db dyn crate::Db, file: SourceFile) -> Self {
        Self {
            db,
            file,
            namespace_path: Vec::new(),
            scopes: Vec::new(),
            scope_bindings: Vec::new(),
            item_scopes: FxHashMap::default(),
            scope_stack: Vec::new(),
            class_depth: 0,
            last_class: None,
            expr_scopes: Vec::new(),
            lambda_scopes: Vec::new(),
            path_resolutions: Vec::new(),
            expr_metadata_scope_stack: Vec::new(),
            path_root_references: Vec::new(),
            lambda_stack: Vec::new(),
            item_tree: crate::item_tree::builder::ItemTreeBuilder::new(),
            type_contributions: Vec::new(),
            value_contributions: Vec::new(),
            diagnostics: Vec::new(),
            lowering_diagnostics: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_lowering_diagnostics(mut self, diags: Vec<LoweringDiagnostic>) -> Self {
        self.lowering_diagnostics = diags;
        self
    }

    pub fn build(mut self, items: &[ast::Item], file_range: TextRange) -> FileSemanticIndex<'db> {
        let pkg_info = file_package(self.db, self.file);
        self.namespace_path.clone_from(&pkg_info.namespace_path);

        self.push_scope(ScopeKind::Project, None, file_range);
        self.push_scope(
            ScopeKind::Package,
            pkg_info.root.self_name(self.db),
            file_range,
        );
        for ns in &pkg_info.namespace_path {
            self.push_scope(ScopeKind::Namespace, Some(ns.clone()), file_range);
        }
        let file_name = Name::new(self.file.path(self.db).file_name());
        self.push_scope(ScopeKind::File, Some(file_name), file_range);

        for item in items {
            self.lower_item(item);
        }
        self.validate_phase1_builtin_contracts(items);

        self.pop_scope();
        for _ in &pkg_info.namespace_path {
            self.pop_scope();
        }
        self.pop_scope();
        self.pop_scope();

        self.expr_scopes.sort_by_key(|(key, _)| *key);
        self.lambda_scopes.sort_by_key(|(key, _)| *key);

        self.path_resolutions.sort_by_key(|(key, _)| *key);

        let scope_ids: Vec<ScopeId<'db>> = (0..self.scopes.len())
            .map(|i| {
                #[allow(clippy::cast_possible_truncation)]
                ScopeId::new(self.db, self.file, FileScopeId::new(i as u32))
            })
            .collect();

        let extra = if self.diagnostics.is_empty() && self.lowering_diagnostics.is_empty() {
            None
        } else {
            Some(Box::new(SemanticIndexExtra {
                diagnostics: self.diagnostics,
                lowering_diagnostics: self.lowering_diagnostics,
            }))
        };

        let (item_tree, item_tree_source_map) = self.item_tree.finish();

        FileSemanticIndex {
            scopes: self.scopes,
            expr_scopes: self.expr_scopes,
            lambda_scopes: self.lambda_scopes,
            scope_bindings: self.scope_bindings,
            scope_ids,
            item_scopes: self.item_scopes,
            item_tree: Arc::new(item_tree),
            item_tree_source_map: Arc::new(item_tree_source_map),
            symbol_contributions: Arc::new(FileSymbolContributions {
                types: self.type_contributions,
                values: self.value_contributions,
            }),
            extra,
            path_resolutions: self.path_resolutions,
        }
    }

    fn push_scope(&mut self, kind: ScopeKind, name: Option<Name>, range: TextRange) {
        #[allow(clippy::cast_possible_truncation)]
        let id = FileScopeId::new(self.scopes.len() as u32);
        let parent = self.scope_stack.last().copied();
        self.scopes.push(Scope {
            parent,
            kind,
            name,
            owner: None,
            range,
            descendants: id.next()..id.next(),
            is_template_body: false,
        });
        self.scope_bindings.push(ScopeBindings::new());
        self.scope_stack.push(id);
    }

    fn record_scope_owner(&mut self, scope: FileScopeId, owner: ItemScopeOwner) {
        self.scopes[scope.index() as usize].owner = Some(owner);
        self.item_scopes.insert(owner, scope);
    }

    fn pop_scope(&mut self) {
        let popped = self.scope_stack.pop().expect("scope stack underflow");
        #[allow(clippy::cast_possible_truncation)]
        let children_end = FileScopeId::new(self.scopes.len() as u32);
        self.scopes[popped.index() as usize].descendants.end = children_end;
    }

    fn current_scope_id(&self) -> FileScopeId {
        *self.scope_stack.last().expect("no current scope")
    }

    fn current_expr_metadata_key(&self, expr_id: ast::ExprId) -> ExprMetadataKey {
        let scope = *self
            .expr_metadata_scope_stack
            .last()
            .expect("expression walked without an arena namespace");
        ExprMetadataKey::new(scope, expr_id)
    }

    fn record_expr_scope(&mut self, expr_id: ast::ExprId) {
        let key = self.current_expr_metadata_key(expr_id);
        self.expr_scopes.push((key, self.current_scope_id()));
    }

    fn current_scope_path(&self) -> Option<Name> {
        let parts: Vec<&str> = self
            .scope_stack
            .iter()
            .filter_map(|id| {
                let scope = &self.scopes[id.index() as usize];
                match scope.kind {
                    ScopeKind::Project
                    | ScopeKind::Package
                    | ScopeKind::Namespace
                    | ScopeKind::File => None,
                    _ => scope.name.as_ref().map(Name::as_str),
                }
            })
            .collect();
        if parts.is_empty() {
            None
        } else {
            Some(Name::new(parts.join(".")))
        }
    }

    fn emit_duplicate_param_diagnostics(&mut self, params: &[ast::Param]) {
        self.emit_duplicate_diagnostics(
            params
                .iter()
                .map(|p| (&p.name, p.name_span, DefinitionKind::Parameter)),
        );
    }

    fn reject_root_name(&mut self, name: &Name, span: TextRange) {
        if name.as_str() == crate::package::ROOT_SEGMENT {
            self.diagnostics
                .push(Hir2Diagnostic::RootIsReserved { span });
        }
    }

    fn reject_root_generics(&mut self, generics: &[ast::GenericParam]) {
        for generic in generics {
            self.reject_root_name(&generic.name, generic.name_span);
        }
    }

    fn emit_duplicate_diagnostics<'a>(
        &mut self,
        sites: impl IntoIterator<Item = (&'a Name, TextRange, DefinitionKind)>,
    ) {
        let mut seen: FxHashMap<Name, Vec<MemberSite>> = FxHashMap::default();
        for (name, range, kind) in sites {
            seen.entry(name.clone())
                .or_default()
                .push(MemberSite { range, kind });
        }
        let scope = self.current_scope_path();
        for (name, sites) in seen {
            if sites.len() > 1 {
                self.diagnostics.push(Hir2Diagnostic::DuplicateDefinition {
                    name,
                    scope: scope.clone(),
                    sites,
                });
            }
        }
    }

    fn walk_expr_body(&mut self, body: &ast::ExprBody, source_map: &ast::AstSourceMap) {
        let metadata_scope = ExprMetadataScope::Body(self.current_scope_id());
        self.expr_metadata_scope_stack.push(metadata_scope);
        if let Some(root_expr) = body.root_expr {
            self.walk_expr(root_expr, body, source_map, false);
        }
        let popped = self.expr_metadata_scope_stack.pop();
        debug_assert_eq!(popped, Some(metadata_scope));
    }

    fn walk_parameter_defaults(&mut self, params: &[ast::Param], defaults: &ast::FunctionDefaults) {
        let metadata_scope = ExprMetadataScope::ParameterDefault(self.current_scope_id());
        self.expr_metadata_scope_stack.push(metadata_scope);
        for param in params {
            if let Some(default) = param.default {
                self.walk_expr(default.expr(), &defaults.exprs, &defaults.source_map, true);
            }
        }
        let popped = self.expr_metadata_scope_stack.pop();
        debug_assert_eq!(popped, Some(metadata_scope));
    }

    fn walk_expr(
        &mut self,
        expr_id: ast::ExprId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
        push_block_scope: bool,
    ) {
        match &body.exprs[expr_id] {
            ast::Expr::Block { stmts, tail_expr } => {
                if push_block_scope {
                    self.push_scope(ScopeKind::Block, None, source_map.expr_span(expr_id));
                }
                self.record_expr_scope(expr_id);
                self.walk_block_contents(stmts, *tail_expr, body, source_map);
                if push_block_scope {
                    self.pop_scope();
                }
            }
            ast::Expr::Lambda(func_def) => {
                self.record_expr_scope(expr_id);
                self.walk_lambda_expr(expr_id, func_def, body, source_map);
            }
            _ => {
                self.record_expr_scope(expr_id);
                self.walk_expr_children(expr_id, body, source_map);
            }
        }
    }

    fn walk_block_contents(
        &mut self,
        stmts: &[ast::StmtId],
        tail_expr: Option<ast::ExprId>,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        for &stmt_id in stmts {
            self.walk_stmt(stmt_id, body, source_map);
        }
        if let Some(tail_expr) = tail_expr {
            self.walk_expr(tail_expr, body, source_map, true);
        }
    }

    fn walk_stmt(
        &mut self,
        stmt_id: ast::StmtId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        match &body.stmts[stmt_id] {
            ast::Stmt::Expr(expr) => self.walk_expr(*expr, body, source_map, true),
            ast::Stmt::TypeBinding {
                name,
                operand,
                else_branch,
                ..
            } => {
                if let Some(span) = source_map.type_binding_name_span(stmt_id) {
                    self.reject_root_name(name, span);
                }
                self.walk_expr(*operand, body, source_map, true);
                if let Some(else_branch) = else_branch {
                    self.walk_expr(*else_branch, body, source_map, true);
                }
            }
            ast::Stmt::Let {
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                if let Some(initializer) = initializer {
                    self.walk_expr(*initializer, body, source_map, true);
                }
                if let Some(else_expr) = else_branch {
                    self.walk_expr(*else_expr, body, source_map, true);
                }
                self.register_local_pattern(
                    *pattern,
                    DefinitionSite::Statement(stmt_id),
                    body,
                    source_map,
                    source_map.stmt_span(stmt_id).end(),
                );
            }
            ast::Stmt::For {
                binding,
                collection,
                body: loop_body,
            } => {
                self.walk_expr(*collection, body, source_map, true);
                self.push_scope(ScopeKind::Block, None, source_map.stmt_span(stmt_id));
                self.register_local_pattern(
                    *binding,
                    DefinitionSite::Statement(stmt_id),
                    body,
                    source_map,
                    source_map.pattern_span(*binding).start(),
                );
                self.walk_expr(*loop_body, body, source_map, true);
                self.pop_scope();
            }
            ast::Stmt::While {
                condition,
                body: loop_body,
                after,
                ..
            } => {
                self.walk_expr(*condition, body, source_map, true);
                self.push_scope(ScopeKind::Block, None, source_map.stmt_span(stmt_id));
                self.walk_expr(*loop_body, body, source_map, true);
                if let Some(after) = after {
                    self.walk_stmt(*after, body, source_map);
                }
                self.pop_scope();
            }
            ast::Stmt::WhileLet {
                pattern,
                scrutinee,
                body: loop_body,
            } => {
                self.walk_expr(*scrutinee, body, source_map, true);

                self.push_scope(ScopeKind::Block, None, source_map.stmt_span(stmt_id));
                self.register_local_pattern(
                    *pattern,
                    DefinitionSite::Statement(stmt_id),
                    body,
                    source_map,
                    source_map.pattern_span(*pattern).start(),
                );
                self.walk_expr(*loop_body, body, source_map, true);
                self.pop_scope();
            }
            ast::Stmt::Return(expr) => {
                if let Some(expr) = expr {
                    self.walk_expr(*expr, body, source_map, true);
                }
            }
            ast::Stmt::Throw { value } => {
                self.walk_expr(*value, body, source_map, true);
            }
            ast::Stmt::Assign { target, value } => {
                self.walk_expr(*target, body, source_map, true);
                self.walk_expr(*value, body, source_map, true);
            }
            ast::Stmt::AssignOp { target, value, .. } => {
                self.walk_expr(*target, body, source_map, true);
                self.walk_expr(*value, body, source_map, true);
            }
            ast::Stmt::Defer { body: defer_body } => {
                self.walk_expr(*defer_body, body, source_map, true);
            }
            ast::Stmt::Break
            | ast::Stmt::Continue
            | ast::Stmt::Missing
            | ast::Stmt::HeaderComment { .. } => {}
        }
    }

    fn walk_expr_children(
        &mut self,
        expr_id: ast::ExprId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        match &body.exprs[expr_id] {
            ast::Expr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.walk_expr(*scrutinee, body, source_map, true);

                let then_span = source_map.expr_span(*then_branch);
                self.push_scope(ScopeKind::MatchArm, None, then_span);
                let visible_from = source_map.pattern_span(*pattern).start();
                self.register_local_pattern(
                    *pattern,
                    DefinitionSite::PatternBinding(*pattern),
                    body,
                    source_map,
                    visible_from,
                );
                self.walk_expr(*then_branch, body, source_map, true);
                self.pop_scope();

                if let Some(else_branch) = else_branch {
                    self.walk_expr(*else_branch, body, source_map, true);
                }
            }
            ast::Expr::Match {
                scrutinee, arms, ..
            } => {
                self.walk_expr(*scrutinee, body, source_map, true);
                for &arm_id in arms {
                    self.walk_match_arm(arm_id, body, source_map);
                }
            }
            ast::Expr::Catch { base, clause } => {
                self.walk_expr(*base, body, source_map, true);
                self.walk_catch_clause(
                    clause,
                    body,
                    source_map,
                    Self::catch_clause_scope_span(clause, source_map),
                );
            }
            ast::Expr::Template { tag, .. } => match tag {
                ast::TemplateTag::Custom {
                    tag,
                    body: flatten_body,
                } => {
                    self.walk_expr(*tag, body, source_map, true);
                    self.walk_template_lambda_body(expr_id, *flatten_body, body, source_map);
                }
                ast::TemplateTag::Default { elaborated } => {
                    self.walk_expr(*elaborated, body, source_map, true);
                }
            },
            ast::Expr::Object {
                fields, spreads, ..
            } => {
                let mut seen_fields: FxHashMap<&Name, usize> = FxHashMap::default();
                let mut sites_by_field: Vec<(&Name, Vec<TextRange>)> = Vec::new();
                for field in fields {
                    let site = source_map.object_field_name_span(expr_id, field.value);
                    match seen_fields.entry(&field.name) {
                        std::collections::hash_map::Entry::Occupied(slot) => {
                            sites_by_field[*slot.get()].1.push(site);
                        }
                        std::collections::hash_map::Entry::Vacant(slot) => {
                            slot.insert(sites_by_field.len());
                            sites_by_field.push((&field.name, vec![site]));
                        }
                    }
                    self.walk_expr(field.value, body, source_map, true);
                }
                for (name, sites) in sites_by_field {
                    if sites.len() > 1 {
                        self.diagnostics.push(Hir2Diagnostic::DuplicateObjectField {
                            name: name.clone(),
                            sites,
                        });
                    }
                }
                for spread in spreads {
                    self.walk_expr(spread.expr, body, source_map, true);
                }
            }
            ast::Expr::Path(path) => {
                if let Some(root) = path.first() {
                    let use_scope = self.current_scope_id();
                    let use_offset = source_map.expr_span(expr_id).start();
                    if matches!(path.origin(), baml_base::PathOrigin::Written) {
                        self.record_path_root_reference(root, use_scope, use_offset);
                    }
                    self.resolve_path_expr(expr_id, path, use_scope, use_offset);
                }
            }
            _ => {
                let mut children = Vec::new();
                body.expr_children(expr_id, &mut children);
                for child in children {
                    match child {
                        ast::BodyNode::Expr(child) => {
                            self.walk_expr(child, body, source_map, true);
                        }
                        ast::BodyNode::Stmt(child) => self.walk_stmt(child, body, source_map),
                    }
                }
            }
        }
    }

    fn walk_template_lambda_body(
        &mut self,
        expr_id: ast::ExprId,
        flatten_body: ast::ExprId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        let enclosing_lambda = self.lambda_stack.last().copied();

        let key = self.current_expr_metadata_key(expr_id);
        self.push_scope(ScopeKind::Lambda, None, source_map.expr_span(expr_id));
        let scope_id = self.current_scope_id();
        self.lambda_scopes.push((key, scope_id));
        self.scopes[scope_id.index() as usize].is_template_body = true;
        self.lambda_stack.push(scope_id);
        self.walk_expr(flatten_body, body, source_map, false);
        self.analyze_lambda_captures(scope_id);

        if let Some(enclosing) = enclosing_lambda {
            let at = source_map.expr_span(expr_id).start();
            let captures = self.scope_bindings[scope_id.index() as usize]
                .captures
                .clone();
            for (name, _binding) in captures {
                self.path_root_references.push(PathRootReference {
                    name,
                    use_scope: enclosing,
                    use_offset: at,
                    owner_lambda: Some(enclosing),
                });
            }
        }

        self.lambda_stack.pop();
        self.pop_scope();
    }

    fn register_local_pattern(
        &mut self,
        pat_id: ast::PatId,
        site: DefinitionSite,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
        visible_from: TextSize,
    ) {
        let names =
            Self::collect_pattern_names(&body.patterns, pat_id, source_map, &mut self.diagnostics);

        let scope_id = self.current_scope_id();
        for (name, (name_range, bind_pattern)) in names {
            self.reject_root_name(&name, name_range);
            self.scope_bindings[scope_id.index() as usize]
                .bindings
                .push(LocalBinding {
                    name,
                    site,
                    pattern: pat_id,
                    bind_pattern,
                    name_range,
                    visible_from,
                });
        }
    }

    fn collect_pattern_names(
        patterns: &la_arena::Arena<ast::Pattern>,
        pat_id: ast::PatId,
        source_map: &ast::AstSourceMap,
        diagnostics: &mut Vec<Hir2Diagnostic>,
    ) -> PatternNames {
        match &patterns[pat_id] {
            ast::Pattern::Wildcard | ast::Pattern::Type(_) => PatternNames::default(),
            ast::Pattern::Bind { name, subpat } => {
                let mut result = PatternNames::default();
                result.insert(name.clone(), (source_map.pattern_span(pat_id), pat_id));
                if let Some(sp) = subpat {
                    let inner = Self::collect_pattern_names(patterns, *sp, source_map, diagnostics);
                    Self::merge_with_dup_check(&mut result, inner, diagnostics);
                }
                result
            }
            ast::Pattern::Class { fields, .. } => {
                let mut result = PatternNames::default();
                let mut seen_fields: FxHashMap<Name, Vec<TextRange>> = FxHashMap::default();
                for f in fields {
                    seen_fields
                        .entry(f.field.clone())
                        .or_default()
                        .push(f.field_span);
                    let inner =
                        Self::collect_pattern_names(patterns, f.pat, source_map, diagnostics);
                    Self::merge_with_dup_check(&mut result, inner, diagnostics);
                }
                for (name, sites) in seen_fields {
                    if sites.len() > 1 {
                        diagnostics.push(Hir2Diagnostic::DuplicatePatternField { name, sites });
                    }
                }
                result
            }
            ast::Pattern::Array {
                prefix,
                rest,
                suffix,
                ascription: _,
            } => {
                let mut result = PatternNames::default();
                for id in prefix {
                    let inner = Self::collect_pattern_names(patterns, *id, source_map, diagnostics);
                    Self::merge_with_dup_check(&mut result, inner, diagnostics);
                }
                if let Some(rest) = rest
                    && let Some(id) = rest.pat
                {
                    let inner = Self::collect_pattern_names(patterns, id, source_map, diagnostics);
                    Self::merge_with_dup_check(&mut result, inner, diagnostics);
                }
                for id in suffix {
                    let inner = Self::collect_pattern_names(patterns, *id, source_map, diagnostics);
                    Self::merge_with_dup_check(&mut result, inner, diagnostics);
                }
                result
            }
            ast::Pattern::Tuple(elements) => {
                let mut result = PatternNames::default();
                for id in elements {
                    let inner = Self::collect_pattern_names(patterns, *id, source_map, diagnostics);
                    Self::merge_with_dup_check(&mut result, inner, diagnostics);
                }
                result
            }
            ast::Pattern::Or(parts) => {
                let branch_sets: Vec<PatternNames> = parts
                    .iter()
                    .map(|id| Self::collect_pattern_names(patterns, *id, source_map, diagnostics))
                    .collect();

                let mut has_mismatch = false;
                if let Some(first) = branch_sets.first() {
                    let first_names: std::collections::BTreeSet<&Name> = first.keys().collect();
                    let mut mismatched: std::collections::BTreeSet<Name> =
                        std::collections::BTreeSet::new();
                    for branch in &branch_sets[1..] {
                        let branch_names: std::collections::BTreeSet<&Name> =
                            branch.keys().collect();
                        for n in first_names.symmetric_difference(&branch_names) {
                            mismatched.insert((*n).clone());
                        }
                    }
                    if !mismatched.is_empty() {
                        has_mismatch = true;
                        let or_span = match (parts.first(), parts.last()) {
                            (Some(first), Some(last)) => {
                                let first_range = source_map.pattern_span(*first);
                                let last_range = source_map.pattern_span(*last);
                                TextRange::new(first_range.start(), last_range.end())
                            }
                            _ => source_map.pattern_span(pat_id),
                        };
                        diagnostics.push(Hir2Diagnostic::OrPatternBindingMismatch {
                            or_span,
                            mismatched_names: mismatched.into_iter().collect(),
                        });
                    }
                }

                if has_mismatch {
                    PatternNames::default()
                } else {
                    branch_sets.into_iter().next().unwrap_or_default()
                }
            }
        }
    }

    fn merge_with_dup_check(
        target: &mut PatternNames,
        source: PatternNames,
        diagnostics: &mut Vec<Hir2Diagnostic>,
    ) {
        for (name, (range, bind_pattern)) in source {
            if let Some((prev, _)) = target.get(&name) {
                diagnostics.push(Hir2Diagnostic::DuplicatePatternBinding {
                    name: name.clone(),
                    sites: vec![*prev, range],
                });
            } else {
                target.insert(name, (range, bind_pattern));
            }
        }
    }

    fn walk_match_arm(
        &mut self,
        arm_id: ast::MatchArmId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        let arm = &body.match_arms[arm_id];
        self.push_scope(ScopeKind::MatchArm, None, source_map.match_arm_span(arm_id));
        let visible_from = source_map.pattern_span(arm.pattern).start();
        self.register_local_pattern(
            arm.pattern,
            DefinitionSite::PatternBinding(arm.pattern),
            body,
            source_map,
            visible_from,
        );
        if let Some(guard) = arm.guard {
            self.walk_expr(guard, body, source_map, true);
        }
        self.walk_expr(arm.body, body, source_map, true);
        self.pop_scope();
    }

    fn walk_catch_clause(
        &mut self,
        clause: &ast::CatchClause,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
        catch_span: TextRange,
    ) {
        self.push_scope(ScopeKind::CatchClause, None, catch_span);
        let binding_visible_from = source_map.pattern_span(clause.binding).start();
        self.register_local_pattern(
            clause.binding,
            DefinitionSite::CatchBinding(clause.binding),
            body,
            source_map,
            binding_visible_from,
        );
        if let Some(st_pat) = clause.stack_trace_binding {
            let st_visible_from = source_map.pattern_span(st_pat).start();
            self.register_local_pattern(
                st_pat,
                DefinitionSite::CatchBinding(st_pat),
                body,
                source_map,
                st_visible_from,
            );
        }
        for &arm_id in &clause.arms {
            self.walk_catch_arm(arm_id, body, source_map);
        }
        self.pop_scope();
    }

    fn walk_catch_arm(
        &mut self,
        arm_id: ast::CatchArmId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        let arm = &body.catch_arms[arm_id];
        self.push_scope(ScopeKind::CatchArm, None, source_map.catch_arm_span(arm_id));
        let visible_from = source_map.pattern_span(arm.pattern).start();
        self.register_local_pattern(
            arm.pattern,
            DefinitionSite::PatternBinding(arm.pattern),
            body,
            source_map,
            visible_from,
        );
        self.walk_expr(arm.body, body, source_map, true);
        self.pop_scope();
    }

    fn catch_clause_scope_span(
        clause: &ast::CatchClause,
        source_map: &ast::AstSourceMap,
    ) -> TextRange {
        let binding_span = source_map.pattern_span(clause.binding);
        let mut start = binding_span.start();
        let mut end = binding_span.end();

        if let Some(stack_trace_binding) = clause.stack_trace_binding {
            let span = source_map.pattern_span(stack_trace_binding);
            start = start.min(span.start());
            end = end.max(span.end());
        }

        for &arm_id in &clause.arms {
            let span = source_map.catch_arm_span(arm_id);
            start = start.min(span.start());
            end = end.max(span.end());
        }

        TextRange::new(start, end)
    }

    fn walk_lambda_expr(
        &mut self,
        expr_id: ast::ExprId,
        lambda: &ast::LambdaDef,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        let key = self.current_expr_metadata_key(expr_id);
        self.push_scope(ScopeKind::Lambda, None, source_map.expr_span(expr_id));
        let scope_id = self.current_scope_id();
        self.lambda_scopes.push((key, scope_id));
        for (idx, param) in lambda.params.iter().enumerate() {
            self.reject_root_name(&param.name, param.name_span);
            self.scope_bindings[scope_id.index() as usize]
                .params
                .push((param.name.clone(), idx));
        }
        self.emit_duplicate_param_diagnostics(&lambda.params);
        self.lambda_stack.push(scope_id);
        self.walk_parameter_defaults(&lambda.params, &lambda.defaults);

        let metadata_scope = ExprMetadataScope::Body(scope_id);
        self.expr_metadata_scope_stack.push(metadata_scope);
        if let Some(lambda_body) = lambda.body {
            self.walk_expr(lambda_body, body, source_map, false);
            self.analyze_lambda_captures(scope_id);
        }
        let popped = self.expr_metadata_scope_stack.pop();
        debug_assert_eq!(popped, Some(metadata_scope));
        self.lambda_stack.pop();
        self.pop_scope();
    }

    fn analyze_lambda_captures(&mut self, lambda_scope: FileScopeId) {
        let lambda_idx = lambda_scope.index() as usize;
        let mut captures: Vec<(Name, BindingId)> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for reference in self
            .path_root_references
            .iter()
            .filter(|reference| reference.owner_lambda == Some(lambda_scope))
        {
            if let Some(binding_id) =
                self.visible_binding_at(reference.use_scope, reference.use_offset, &reference.name)
            {
                if !self.scope_is_descendant_or_self(binding_id.scope, lambda_scope)
                    && seen.insert(binding_id)
                {
                    captures.push((reference.name.clone(), binding_id));
                    self.scope_bindings[binding_id.scope.index() as usize]
                        .captured_bindings
                        .insert(binding_id);
                }
            }
        }

        self.scope_bindings[lambda_idx].captures = captures;
    }

    fn visible_binding_at(
        &self,
        scope_id: FileScopeId,
        at_offset: TextSize,
        name: &Name,
    ) -> Option<BindingId> {
        visible_binding_at_in_scopes(
            &self.scopes,
            &self.scope_bindings,
            scope_id,
            at_offset,
            name,
        )
    }

    fn scope_is_descendant_or_self(&self, scope_id: FileScopeId, ancestor_id: FileScopeId) -> bool {
        let mut current = Some(scope_id);
        while let Some(id) = current {
            if id == ancestor_id {
                return true;
            }
            current = self.scopes[id.index() as usize].parent;
        }
        false
    }

    fn resolve_path_expr(
        &mut self,
        expr_id: ast::ExprId,
        path: &baml_base::Path,
        use_scope: FileScopeId,
        use_offset: TextSize,
    ) {
        let root = path.first().expect("paths are never empty");
        let resolution = match path.origin() {
            baml_base::PathOrigin::Compiler => {
                PathResolution::Item(crate::package::compiler_path_head(self.db, path))
            }
            baml_base::PathOrigin::Written => {
                match self.visible_binding_at(use_scope, use_offset, root) {
                    Some(binding) => PathResolution::Local(binding),
                    None => PathResolution::Item(crate::package::path_head(
                        self.db,
                        self.file.source_root(self.db),
                        &self.namespace_path,
                        path,
                    )),
                }
            }
        };
        let key = self.current_expr_metadata_key(expr_id);
        self.path_resolutions.push((key, resolution));
    }

    fn record_path_root_reference(
        &mut self,
        root: &Name,
        use_scope: FileScopeId,
        use_offset: TextSize,
    ) {
        self.path_root_references.push(PathRootReference {
            name: root.clone(),
            use_scope,
            use_offset,
            owner_lambda: self.lambda_stack.last().copied(),
        });
    }

    fn lower_item(&mut self, item: &ast::Item) {
        match item {
            ast::Item::Function(f) => {
                self.lower_function(f);
            }
            ast::Item::Class(c) => self.lower_class(c),
            ast::Item::Enum(e) => self.lower_enum(e),
            ast::Item::TypeAlias(ta) => self.lower_type_alias(ta),
            ast::Item::Let(l) => self.lower_let(l),
            ast::Item::Interface(i) => self.lower_interface(i),
            ast::Item::ImplementsFor(imp) => self.lower_implements_for(imp),
        }
    }

    fn validate_rust_crate_name(&mut self, crate_name: &Name, span: TextRange) {
        let is_stdlib =
            self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib;
        if !Self::is_valid_rust_crate_name(crate_name.as_str())
            || (!is_stdlib && crate_name.as_str() == "baml_runtime")
        {
            self.diagnostics.push(Hir2Diagnostic::InvalidRustCrateName {
                crate_name: crate_name.clone(),
                span,
            });
        }
    }

    fn is_valid_rust_crate_name(name: &str) -> bool {
        let mut bytes = name.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        first.is_ascii_lowercase()
            && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }

    fn lower_function(&mut self, f: &ast::FunctionDef) -> LocalItemId<FunctionMarker> {
        if let Some(ref crate_name) = f.rust_crate {
            self.validate_rust_crate_name(crate_name, f.rust_crate_span.unwrap_or(f.span));
        }
        let local_id = self.item_tree.alloc_function(f);
        let loc = FunctionLoc::new(self.db, self.file, local_id);
        self.reject_root_generics(&f.generic_params);

        if self.class_depth == 0 {
            self.reject_root_name(&f.name, f.name_span);
            self.value_contributions.push((
                f.name.clone(),
                Contribution {
                    name_span: f.name_span,
                    definition: Definition::Function(loc),
                },
            ));
        }

        self.push_scope(ScopeKind::Function, Some(f.name.clone()), f.span);
        let scope_id = self.current_scope_id();
        self.record_scope_owner(scope_id, ItemScopeOwner::Function(local_id));

        for (idx, param) in f.params.iter().enumerate() {
            self.reject_root_name(&param.name, param.name_span);
            self.scope_bindings[scope_id.index() as usize]
                .params
                .push((param.name.clone(), idx));
        }
        self.emit_duplicate_param_diagnostics(&f.params);
        self.walk_parameter_defaults(&f.params, &f.defaults);

        if let Some(ast::FunctionBodyDef::Expr(ref body, ref source_map)) = f.body {
            self.walk_expr_body(body, source_map);
        }

        self.pop_scope();
        local_id
    }

    fn lower_class(&mut self, c: &ast::ClassDef) {
        let attrs: crate::item_tree::ClassAttrs =
            crate::attrs::lower_attributes(&c.attributes, &mut self.diagnostics);
        if c.is_rust {
            if let Some(ref crate_name) = c.rust_crate {
                self.validate_rust_crate_name(crate_name, c.rust_crate_span.unwrap_or(c.span));
            }
            if let Some(first) = c.fields.first() {
                self.diagnostics.push(Hir2Diagnostic::RustClassHasFields {
                    class_name: c.name.clone(),
                    span: first.name_span,
                });
            }
            let class_crate = c.rust_crate.as_deref().unwrap_or("default");
            for method in &c.methods {
                let is_self_method = method
                    .params
                    .first()
                    .is_some_and(|p| p.name.as_str() == "self");
                if is_self_method
                    && let Some(ref method_crate) = method.rust_crate
                    && method_crate.as_str() != class_crate
                {
                    self.diagnostics
                        .push(Hir2Diagnostic::RustMethodCrateMismatch {
                            class_name: c.name.clone(),
                            method_name: method.name.clone(),
                            class_crate: Name::new(class_crate),
                            method_crate: method_crate.clone(),
                            span: method.rust_crate_span.unwrap_or(method.name_span),
                        });
                }
            }
        }
        let field_attrs: Vec<crate::item_tree::ClassFieldAttrs> = c
            .fields
            .iter()
            .map(|f| crate::attrs::lower_attributes(&f.attributes, &mut self.diagnostics))
            .collect();
        let members: Vec<_> = c
            .fields
            .iter()
            .zip(&field_attrs)
            .map(|(f, attrs)| crate::attrs::SerializedMember {
                name: &f.name,
                name_span: f.name_span,
                alias: attrs.schema.alias.as_deref(),
                skip: attrs.skip,
                json_rename: attrs.json_rename.as_deref(),
                has_json_key: !attrs.json_flatten && !attrs.json_fallback,
            })
            .collect();
        crate::attrs::check_member_keys(
            &members,
            SerializedKeyContainer::Class,
            &mut self.diagnostics,
        );
        let local_id = self.item_tree.alloc_class(c, attrs, field_attrs);
        self.last_class = Some(local_id);
        let loc = ClassLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&c.name, c.name_span);
        self.reject_root_generics(&c.generic_params);
        self.type_contributions.push((
            c.name.clone(),
            Contribution {
                name_span: c.name_span,
                definition: Definition::Class(loc),
            },
        ));

        self.push_scope(ScopeKind::Class, Some(c.name.clone()), c.span);
        let class_scope = self.current_scope_id();
        self.record_scope_owner(class_scope, ItemScopeOwner::Class(local_id));

        for method in &c.methods {
            if let Some(method_kind) = MagicMethod::named(method.name.as_str()) {
                self.diagnostics
                    .push(Hir2Diagnostic::MagicMethodMustImplementInterface {
                        method: method_kind,
                        class_name: c.name.clone(),
                        span: method.name_span,
                    });
            }
        }
        self.emit_duplicate_diagnostics(
            c.fields
                .iter()
                .map(|f| (&f.name, f.name_span, DefinitionKind::Field))
                .chain(
                    c.methods
                        .iter()
                        .map(|m| (&m.name, m.name_span, DefinitionKind::Method)),
                ),
        );

        self.class_depth += 1;
        let method_ids: Vec<_> = c.methods.iter().map(|m| self.lower_function(m)).collect();
        self.class_depth -= 1;

        self.item_tree.set_class_methods(local_id, method_ids);
        self.pop_scope();
    }

    fn lower_implements_for(&mut self, imp: &ast::ImplementsForDef) {
        self.class_depth += 1;
        self.reject_root_generics(&imp.generic_params);
        let scope_name = match &imp.for_target.kind {
            baml_compiler2_ast::TypeExprKind::Path { path, .. } => path.first().cloned(),
            _ => None,
        };
        self.push_scope(ScopeKind::Class, scope_name, imp.span);
        let impl_scope = self.current_scope_id();
        let mut method_ids = Vec::new();
        for method in &imp.methods {
            let fid = self.lower_function(method);
            self.item_tree.record_method_interface_target(
                fid,
                imp.interface_target.clone(),
                imp.associated_type_bindings.clone(),
            );
            method_ids.push(fid);
        }
        self.pop_scope();
        self.class_depth -= 1;
        let iface_head = impl_head_name(&imp.interface_target);
        let for_head = impl_head_name(&imp.for_target);
        let owner = match imp.origin {
            baml_compiler2_ast::ImplOrigin::InBody => self.last_class,
            baml_compiler2_ast::ImplOrigin::OutOfBody => None,
        };
        let block = ImplBlock {
            for_target: imp.for_target.clone(),
            generics: imp.generic_params.clone(),
            origin: imp.origin,
            owner,
            interface_target: imp.interface_target.clone(),
            field_links: imp
                .field_links
                .iter()
                .map(InterfaceFieldLink::from_ast)
                .collect(),
            associated_type_bindings: imp.associated_type_bindings.clone(),
            methods: method_ids,
            span: imp.span,
            docstring: imp.docstring.clone(),
        };
        let impl_id = self.item_tree.alloc_impl(&iface_head, &for_head, block);
        self.record_scope_owner(impl_scope, ItemScopeOwner::Impl(impl_id));
    }

    fn lower_interface(&mut self, i: &ast::InterfaceDef) {
        self.push_scope(ScopeKind::Class, Some(i.name.clone()), i.span);
        let interface_scope = self.current_scope_id();

        self.class_depth += 1;
        let mut method_ids: Vec<_> = i
            .default_methods
            .iter()
            .map(|m| self.lower_function(m))
            .collect();
        self.class_depth -= 1;
        method_ids.extend(i.required_methods.iter().map(|m| {
            self.reject_root_generics(&m.generic_params);
            for param in &m.params {
                self.reject_root_name(&param.name, param.name_span);
            }
            self.item_tree.alloc_function_signature(m)
        }));

        crate::attrs::reject_attributes(
            &i.attributes,
            AttributePosition::Interface,
            &mut self.diagnostics,
        );
        for field in &i.fields {
            crate::attrs::reject_attributes(
                &field.attributes,
                AttributePosition::InterfaceField,
                &mut self.diagnostics,
            );
        }

        let local_id = self.item_tree.alloc_interface(i, method_ids);
        self.record_scope_owner(interface_scope, ItemScopeOwner::Interface(local_id));
        let loc = InterfaceLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&i.name, i.name_span);
        self.reject_root_generics(&i.generic_params);
        self.type_contributions.push((
            i.name.clone(),
            Contribution {
                name_span: i.name_span,
                definition: Definition::Interface(loc),
            },
        ));

        let fields = i
            .fields
            .iter()
            .map(|f| (&f.name, f.name_span, DefinitionKind::Field));
        let associated_types = i
            .associated_types
            .iter()
            .map(|a| (&a.name, a.name_span, DefinitionKind::AssociatedType));
        let required = i
            .required_methods
            .iter()
            .map(|m| (&m.name, m.name_span, DefinitionKind::Method));
        let defaults = i
            .default_methods
            .iter()
            .map(|m| (&m.name, m.name_span, DefinitionKind::Method));
        self.emit_duplicate_diagnostics(
            fields
                .chain(associated_types)
                .chain(required)
                .chain(defaults),
        );

        self.pop_scope();
    }

    fn lower_enum(&mut self, e: &ast::EnumDef) {
        let attrs = crate::attrs::lower_attributes(&e.attributes, &mut self.diagnostics);
        let variant_attrs: Vec<crate::item_tree::EnumVariantAttrs> = e
            .variants
            .iter()
            .map(|v| crate::attrs::lower_attributes(&v.attributes, &mut self.diagnostics))
            .collect();
        let members: Vec<_> = e
            .variants
            .iter()
            .zip(&variant_attrs)
            .map(|(v, attrs)| crate::attrs::SerializedMember {
                name: &v.name,
                name_span: v.name_span,
                alias: attrs.schema.alias.as_deref(),
                skip: attrs.skip,
                json_rename: attrs.json_rename.as_deref(),
                has_json_key: true,
            })
            .collect();
        crate::attrs::check_member_keys(
            &members,
            SerializedKeyContainer::Enum,
            &mut self.diagnostics,
        );
        let local_id = self.item_tree.alloc_enum(e, attrs, variant_attrs);
        let loc = EnumLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&e.name, e.name_span);
        self.type_contributions.push((
            e.name.clone(),
            Contribution {
                name_span: e.name_span,
                definition: Definition::Enum(loc),
            },
        ));

        self.push_scope(ScopeKind::Enum, Some(e.name.clone()), e.span);
        let scope = self.current_scope_id();
        self.record_scope_owner(scope, ItemScopeOwner::Enum(local_id));

        self.emit_duplicate_diagnostics(
            e.variants
                .iter()
                .map(|v| (&v.name, v.name_span, DefinitionKind::Variant)),
        );

        self.pop_scope();
    }

    fn lower_type_alias(&mut self, ta: &ast::TypeAliasDef) {
        let local_id = self.item_tree.alloc_type_alias(ta);
        let loc = TypeAliasLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&ta.name, ta.name_span);
        self.type_contributions.push((
            ta.name.clone(),
            Contribution {
                name_span: ta.name_span,
                definition: Definition::TypeAlias(loc),
            },
        ));

        self.push_scope(ScopeKind::TypeAlias, Some(ta.name.clone()), ta.span);
        let scope = self.current_scope_id();
        self.record_scope_owner(scope, ItemScopeOwner::TypeAlias(local_id));
        self.pop_scope();
    }

    fn lower_let(&mut self, l: &ast::LetDef) {
        let local_id = self.item_tree.alloc_let(l);
        let loc = LetLoc::new(self.db, self.file, local_id);
        self.reject_root_name(&l.name, l.name_span);
        self.value_contributions.push((
            l.name.clone(),
            Contribution {
                name_span: l.name_span,
                definition: Definition::Let(loc),
            },
        ));

        self.push_scope(ScopeKind::Let, Some(l.name.clone()), l.span);
        let scope = self.current_scope_id();
        self.record_scope_owner(scope, ItemScopeOwner::Let(local_id));
        if let Some((ref body, ref source_map)) = l.initializer {
            self.walk_expr_body(body, source_map);
        }
        self.pop_scope();
    }

    fn validate_phase1_builtin_contracts(&mut self, items: &[ast::Item]) {
        let is_builtin_file =
            self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib;
        for item in items {
            self.validate_item_phase1(item, is_builtin_file);
        }
    }

    fn validate_item_phase1(&mut self, item: &ast::Item, is_builtin_file: bool) {
        match item {
            ast::Item::Function(function) => {
                self.validate_function_phase1(function, is_builtin_file);
                if Self::is_rust_function(function) {
                    let namespace = file_package(self.db, self.file).namespace_path;
                    if let Some(reserved) = namespace
                        .iter()
                        .find(|segment| Self::is_reserved_rust_name(segment))
                    {
                        self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                            diagnostic_id: DiagnosticId::RustNameReserved,
                            message: format!(
                                "a namespace that declares a rust function cannot be named \
                                 `{reserved}`: the name is reserved for generated Rust code"
                            ),
                            span: function.name_span,
                        });
                    }
                }
            }
            ast::Item::Class(class) => {
                for method in &class.methods {
                    self.validate_function_phase1(method, is_builtin_file);
                }
                if Self::is_reserved_rust_name(&class.name)
                    && let Some(method) = class.methods.iter().find(|m| Self::is_rust_function(m))
                {
                    self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::RustNameReserved,
                        message: format!(
                            "a class that declares a rust function cannot be named `{}`: the \
                             name is reserved for generated Rust code",
                            class.name
                        ),
                        span: method.name_span,
                    });
                }
            }
            ast::Item::ImplementsFor(implements) => {
                for method in &implements.methods {
                    self.validate_function_phase1(method, is_builtin_file);
                }
            }
            _ => {}
        }
    }

    fn is_rust_function(function: &ast::FunctionDef) -> bool {
        matches!(
            function.body,
            Some(ast::FunctionBodyDef::Builtin(
                ast::BuiltinKind::Vm | ast::BuiltinKind::Io
            ))
        )
    }

    fn is_reserved_rust_name(name: &Name) -> bool {
        matches!(name.as_str(), "Rust" | "Natives")
    }

    fn validate_function_phase1(&mut self, function: &ast::FunctionDef, is_builtin_file: bool) {
        let is_stdlib =
            self.file.source_root(self.db).kind(self.db) == baml_base::SourceRootKind::Stdlib;
        if function.metadata.explicit_trace_passthrough && !is_stdlib {
            self.diagnostics.push(Hir2Diagnostic::BuiltinOnlySyntax {
                feature: "//baml:trace_passthrough".to_owned(),
                span: function.span,
            });
        }
        if let Some(ast::FunctionBodyDef::Builtin(kind)) = function.body {
            if !is_builtin_file
                && matches!(kind, ast::BuiltinKind::Intrinsic | ast::BuiltinKind::Spawn)
            {
                self.diagnostics.push(Hir2Diagnostic::BuiltinOnlySyntax {
                    feature: "builtin function".to_string(),
                    span: function.span,
                });
                return;
            }

            if matches!(kind, ast::BuiltinKind::Vm | ast::BuiltinKind::Io) {
                for param in function
                    .params
                    .iter()
                    .filter(|param| param.default.is_some())
                {
                    self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::RustFunctionDefault,
                        message: format!(
                            "`{}` is written in Rust and cannot give `{}` a default: declare \
                             the default on a BAML function that calls it",
                            function.name, param.name
                        ),
                        span: param.span,
                    });
                }
            }

            if is_stdlib && let Some(throws) = &function.throws {
                let mut invalid = Vec::new();
                let generic_param_names: Vec<Name> = function
                    .generic_params
                    .iter()
                    .map(|param| param.name.clone())
                    .collect();
                Self::collect_invalid_builtin_throw_types(
                    throws,
                    &generic_param_names,
                    &mut invalid,
                );
                if !invalid.is_empty() {
                    self.diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::ThrowsContractViolation,
                        message: format!(
                            "Host-bound builtin `{}` may only declare `throws` using builtin error types and function generic vars; invalid entries: {}",
                            function.name,
                            invalid.join(", ")
                        ),
                        span: throws.span,
                    });
                }
            }
        }
    }

    fn collect_invalid_builtin_throw_types(
        type_expr: &ast::TypeExpr,
        allowed_generic_params: &[Name],
        invalid: &mut Vec<String>,
    ) {
        match &type_expr.kind {
            ast::TypeExprKind::Path {
                path, generic_args, ..
            } => {
                let is_core_builtin_error = path.len() >= 3
                    && (path[0].as_str() == "baml" || path[0].as_str() == "root")
                    && (path[1].as_str() == "errors" || path[1].as_str() == "json");
                let is_reflection_error = path.len() >= 3
                    && path[0].as_str() == "reflect"
                    && path[1].as_str() == "errors";
                let is_builtin_error = is_core_builtin_error || is_reflection_error;
                let is_builtin_class_ref = path.len() == 1
                    && generic_args.is_empty()
                    && path[0]
                        .as_str()
                        .chars()
                        .next()
                        .is_some_and(char::is_uppercase);
                let is_allowed_generic = path.len() == 1
                    && generic_args.is_empty()
                    && !is_builtin_class_ref
                    && allowed_generic_params.iter().any(|name| name == &path[0]);
                let is_generic_param_projection = path.len() >= 2
                    && generic_args.is_empty()
                    && allowed_generic_params.iter().any(|name| name == &path[0]);
                if !is_builtin_error
                    && !is_builtin_class_ref
                    && !is_allowed_generic
                    && !is_generic_param_projection
                {
                    invalid.push(Self::render_type_expr(type_expr));
                }
            }
            ast::TypeExprKind::Union { variants, .. } => {
                for ty in variants {
                    Self::collect_invalid_builtin_throw_types(ty, allowed_generic_params, invalid);
                }
            }
            ast::TypeExprKind::AssociatedTypeProjection { base, .. }
                if matches!(
                    &base.kind,
                    ast::TypeExprKind::Path { path, generic_args, .. }
                        if generic_args.is_empty()
                            && path.len() == 1
                            && allowed_generic_params.iter().any(|name| name == &path[0])
                ) => {}
            ast::TypeExprKind::Never | ast::TypeExprKind::Unknown => {}
            _ => invalid.push(Self::render_type_expr(type_expr)),
        }
    }

    fn render_type_expr(type_expr: &ast::TypeExpr) -> String {
        match &type_expr.kind {
            ast::TypeExprKind::Path { path, .. } => {
                path.iter().map(Name::as_str).collect::<Vec<_>>().join(".")
            }
            ast::TypeExprKind::AssociatedTypeProjection { .. } => type_expr.to_string(),
            ast::TypeExprKind::Int => "int".to_string(),
            ast::TypeExprKind::Bigint => "bigint".to_string(),
            ast::TypeExprKind::Float => "float".to_string(),
            ast::TypeExprKind::String => "string".to_string(),
            ast::TypeExprKind::Bool => "bool".to_string(),
            ast::TypeExprKind::Null => "null".to_string(),
            ast::TypeExprKind::Never => "never".to_string(),
            ast::TypeExprKind::Uint8Array => "uint8array".to_string(),
            ast::TypeExprKind::Optional { inner, .. } => {
                format!("{}?", Self::render_type_expr(inner))
            }
            ast::TypeExprKind::List { inner, .. } => format!("{}[]", Self::render_type_expr(inner)),
            ast::TypeExprKind::Map { key, value, .. } => format!(
                "map<{}, {}>",
                Self::render_type_expr(key),
                Self::render_type_expr(value)
            ),
            ast::TypeExprKind::Union { variants, .. } => variants
                .iter()
                .map(Self::render_type_expr)
                .collect::<Vec<_>>()
                .join(" | "),
            ast::TypeExprKind::Tuple { elements } => {
                let trailing = if elements.len() == 1 { "," } else { "" };
                format!(
                    "({}{trailing})",
                    elements
                        .iter()
                        .map(Self::render_type_expr)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            ast::TypeExprKind::Literal { value, .. } => value.to_string(),
            ast::TypeExprKind::Function {
                params,
                ret,
                throws,
                ..
            } => {
                let throws = throws
                    .as_deref()
                    .map(Self::render_type_expr)
                    .map(|throws| format!(" throws {throws}"))
                    .unwrap_or_default();
                format!(
                    "({}) -> {}{}",
                    params
                        .iter()
                        .map(|param| match &param.name {
                            Some(name) => {
                                format!("{}: {}", name, Self::render_type_expr(&param.ty))
                            }
                            None => Self::render_type_expr(&param.ty),
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    Self::render_type_expr(ret),
                    throws
                )
            }
            ast::TypeExprKind::Unknown => "unknown".to_string(),
            ast::TypeExprKind::Type => "reflect.Type".to_string(),
            ast::TypeExprKind::Error => "<error>".to_string(),
            ast::TypeExprKind::Missing => "<unknown>".to_string(),
            ast::TypeExprKind::Infer => "_".to_string(),
        }
    }
}
