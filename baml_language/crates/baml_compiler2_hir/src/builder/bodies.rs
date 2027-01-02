//! Walks expression bodies: which scope owns each expression, which names each
//! scope binds, how each path starts, and what each lambda captures.

use std::collections::BTreeSet;

use baml_base::PathOrigin;

use super::{
    BindingId, DefinitionSite, DiagnosticId, ExprMetadataKey, ExprMetadataScope, FileScopeId,
    Hir2Diagnostic, LocalBinding, Name, PathResolution, ScopeKind, SemanticIndexBuilder, TextRange,
    TextSize, ast, repeated_names,
};
use crate::semantic_index::ExplicitCapture;

impl<'db> SemanticIndexBuilder<'db> {
    /// Walk the body of the item whose scope is open.
    pub(super) fn walk_expr_body(&mut self, body: &ast::ExprBody, source_map: &ast::AstSourceMap) {
        if let Some(root) = body.root_expr {
            let namespace = ExprMetadataScope::Body(self.current_scope_id());
            self.body_walker(body, source_map, namespace, None)
                .walk_in_current_scope(root);
        }
    }

    pub(super) fn walk_parameter_defaults(
        &mut self,
        params: &[ast::Param],
        defaults: &ast::FunctionDefaults,
    ) {
        let namespace = ExprMetadataScope::ParameterDefault(self.current_scope_id());
        self.body_walker(&defaults.exprs, &defaults.source_map, namespace, None)
            .walk_defaults(params);
    }

    /// Walk the arguments of every tag attached to a class or enum and to its
    /// fields or variants.
    pub(super) fn walk_tag_exprs<'a>(
        &mut self,
        item_tags: &'a [ast::TagAttr],
        member_tags: impl IntoIterator<Item = &'a [ast::TagAttr]>,
        tag_exprs: &ast::TagExprs,
    ) {
        let namespace = ExprMetadataScope::TagArg(self.current_scope_id());
        let mut walker = self.body_walker(&tag_exprs.exprs, &tag_exprs.source_map, namespace, None);
        for tag in item_tags.iter().chain(member_tags.into_iter().flatten()) {
            for arg in &tag.args {
                walker.walk_expr(arg.expr);
            }
        }
    }

    fn body_walker<'a>(
        &'a mut self,
        body: &'a ast::ExprBody,
        source_map: &'a ast::AstSourceMap,
        namespace: ExprMetadataScope,
        lambda: Option<FileScopeId>,
    ) -> BodyWalker<'a, 'db> {
        BodyWalker {
            builder: self,
            body,
            source_map,
            namespace,
            lambda,
            children: Vec::new(),
        }
    }

    /// Record that code of `lambda` reads `binding`, which that code can see:
    /// a capture when the binding lives outside the lambda.
    fn record_capture(&mut self, lambda: FileScopeId, name: &Name, binding: BindingId) {
        // Both scopes enclose the use and scopes are numbered in pre-order, so
        // the outer of the two is the lower.
        if binding.scope >= lambda {
            return;
        }
        let captures = &mut self.index.scope_bindings[lambda.index() as usize].captures;
        if captures.iter().all(|(_, captured)| *captured != binding) {
            captures.push((name.clone(), binding));
            self.index.scope_bindings[binding.scope.index() as usize]
                .captured_bindings
                .insert(binding);
        }
    }
}

/// Walks the expressions of one arena.
struct BodyWalker<'a, 'db> {
    builder: &'a mut SemanticIndexBuilder<'db>,
    body: &'a ast::ExprBody,
    source_map: &'a ast::AstSourceMap,
    /// What the walked `ExprId`s are keyed under.
    namespace: ExprMetadataScope,
    /// The innermost lambda around the walked code, which captures what the
    /// code reads from outside it.
    lambda: Option<FileScopeId>,
    /// Stack of children still to walk, one run per open node.
    children: Vec<ast::BodyNode>,
}

impl BodyWalker<'_, '_> {
    fn key(&self, expr: ast::ExprId) -> ExprMetadataKey {
        ExprMetadataKey::new(self.namespace, expr)
    }

    fn with_scope(&mut self, kind: ScopeKind, range: TextRange, walk: impl FnOnce(&mut Self)) {
        self.builder.push_scope(kind, None, range);
        walk(self);
        self.builder.pop_scope();
    }

    /// Open the scope of the lambda `expr` creates and walk its code there.
    fn with_lambda_scope(&mut self, expr: ast::ExprId, walk: impl FnOnce(&mut Self, FileScopeId)) {
        let key = self.key(expr);
        self.with_scope(ScopeKind::Lambda, self.source_map.expr_span(expr), |this| {
            let scope = this.builder.current_scope_id();
            this.builder.index.lambda_scopes.push((key, scope));
            walk(this, scope);
        });
    }

    fn walk_defaults(&mut self, params: &[ast::Param]) {
        for default in params.iter().filter_map(|param| param.default) {
            self.walk_expr(default.expr());
        }
    }

    /// Walk an expression; a block opens a scope of its own.
    fn walk_expr(&mut self, expr: ast::ExprId) {
        if matches!(self.body.exprs[expr], ast::Expr::Block { .. }) {
            let span = self.source_map.expr_span(expr);
            self.with_scope(ScopeKind::Block, span, |this| {
                this.walk_in_current_scope(expr);
            });
        } else {
            self.walk_in_current_scope(expr);
        }
    }

    /// Walk an expression whose scope, if it is a block, is already open: a
    /// function or lambda body shares the scope of its parameters.
    fn walk_in_current_scope(&mut self, expr: ast::ExprId) {
        let (body, source_map) = (self.body, self.source_map);
        let owner = (self.key(expr), self.builder.current_scope_id());
        self.builder.index.expr_scopes.push(owner);
        match &body.exprs[expr] {
            ast::Expr::Path(path) => self.resolve_path(expr, path),
            ast::Expr::Lambda(lambda) => self.walk_lambda(expr, lambda),
            ast::Expr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
                ..
            } => {
                self.walk_expr(*scrutinee);
                self.walk_arm(
                    ScopeKind::MatchArm,
                    source_map.expr_span(*then_branch),
                    *pattern,
                    [*then_branch],
                );
                if let Some(else_branch) = else_branch {
                    self.walk_expr(*else_branch);
                }
            }
            ast::Expr::Match {
                scrutinee, arms, ..
            } => {
                self.walk_expr(*scrutinee);
                for &id in arms {
                    let arm = &body.match_arms[id];
                    self.walk_arm(
                        ScopeKind::MatchArm,
                        source_map.match_arm_span(id),
                        arm.pattern,
                        arm.guard.into_iter().chain([arm.body]),
                    );
                }
            }
            ast::Expr::BindingLifetime { target } => {
                // `binding_lifetime x` resolves `x` in `path_resolutions` so
                // borrow checking knows which binding it names, but does not
                // capture `x` at runtime if inside a closure.
                let saved = self.lambda.take();
                self.walk_expr(*target);
                self.lambda = saved;
            }
            ast::Expr::Catch { base, clause } => {
                self.walk_expr(*base);
                self.walk_catch_clause(clause);
            }
            // A template's `segments` are for diagnostics: its realization
            // holds the same expressions, so only that is walked.
            ast::Expr::Template { tag, .. } => match tag {
                ast::TemplateTag::Default { elaborated } => self.walk_expr(*elaborated),
                ast::TemplateTag::Custom {
                    tag,
                    body: template_body,
                } => {
                    self.walk_expr(*tag);
                    self.walk_template_lambda_body(expr, *template_body);
                }
            },
            ast::Expr::Object { members, .. } => {
                for member in members {
                    self.walk_expr(member.expr());
                }
                // Only a field named twice explicitly is an error: a field
                // that a `...spread` also supplies overrides it.
                let sites = ast::ObjectExprMember::fields(members).map(|field| {
                    let site = source_map.object_field_name_span(expr, field.value);
                    (&field.name, site)
                });
                for (name, sites) in repeated_names(sites) {
                    self.builder
                        .index
                        .diagnostics
                        .push(Hir2Diagnostic::DuplicateObjectField { name, sites });
                }
            }
            _ => self.walk_children(ast::BodyNode::Expr(expr)),
        }
    }

    fn walk_children(&mut self, node: ast::BodyNode) {
        let start = self.children.len();
        match node {
            ast::BodyNode::Expr(expr) => self.body.expr_children(expr, &mut self.children),
            ast::BodyNode::Stmt(stmt) => self.body.stmt_children(stmt, &mut self.children),
        }
        for at in start..self.children.len() {
            match self.children[at] {
                ast::BodyNode::Expr(expr) => self.walk_expr(expr),
                ast::BodyNode::Stmt(stmt) => self.walk_stmt(stmt),
            }
        }
        self.children.truncate(start);
    }

    fn walk_stmt(&mut self, stmt: ast::StmtId) {
        let (body, span) = (self.body, self.source_map.stmt_span(stmt));
        match &body.stmts[stmt] {
            ast::Stmt::TypeBinding { name, .. } => {
                if let Some(span) = self.source_map.type_binding_name_span(stmt) {
                    self.builder.reject_root_name(name, span);
                }
                self.walk_children(ast::BodyNode::Stmt(stmt));
            }
            // Neither the initializer nor the `else` block sees the names.
            ast::Stmt::Let { pattern, .. } => {
                self.walk_children(ast::BodyNode::Stmt(stmt));
                self.bind_pattern(*pattern, DefinitionSite::Statement(stmt), span.end());
            }
            // Each loop opens a scope spanning the statement, around the
            // body's own block scope. The scope covers the collection, which
            // does not see the names: they start after it.
            ast::Stmt::For {
                binding: pattern,
                collection: scrutinee,
                body,
                ..
            }
            | ast::Stmt::WhileLet {
                pattern,
                scrutinee,
                body,
                ..
            } => {
                self.walk_expr(*scrutinee);
                let visible_from = self.source_map.expr_span(*scrutinee).end();
                self.with_scope(ScopeKind::Block, span, |this| {
                    this.bind_pattern(*pattern, DefinitionSite::Statement(stmt), visible_from);
                    this.walk_expr(*body);
                });
            }
            ast::Stmt::While {
                condition,
                body,
                after,
                ..
            } => {
                self.walk_expr(*condition);
                self.with_scope(ScopeKind::Block, span, |this| {
                    this.walk_expr(*body);
                    if let Some(after) = after {
                        this.walk_stmt(*after);
                    }
                });
            }
            _ => self.walk_children(ast::BodyNode::Stmt(stmt)),
        }
    }

    /// Walk `exprs` in a new scope that binds the names of `pattern`.
    fn walk_arm(
        &mut self,
        kind: ScopeKind,
        range: TextRange,
        pattern: ast::PatId,
        exprs: impl IntoIterator<Item = ast::ExprId>,
    ) {
        self.with_scope(kind, range, |this| {
            let visible_from = this.source_map.pattern_span(pattern).start();
            this.bind_pattern(
                pattern,
                DefinitionSite::PatternBinding(pattern),
                visible_from,
            );
            for expr in exprs {
                this.walk_expr(expr);
            }
        });
    }

    fn walk_catch_clause(&mut self, clause: &ast::CatchClause) {
        let (body, source_map) = (self.body, self.source_map);
        let bindings = [Some(clause.binding), clause.stack_trace_binding];
        let bindings = bindings.into_iter().flatten();
        let arm_spans = clause
            .arms
            .iter()
            .map(|&arm| source_map.catch_arm_span(arm));
        let span = bindings
            .clone()
            .map(|binding| source_map.pattern_span(binding))
            .chain(arm_spans)
            .reduce(TextRange::cover)
            .expect("a catch clause has a binding");
        self.with_scope(ScopeKind::CatchClause, span, |this| {
            for binding in bindings {
                let visible_from = source_map.pattern_span(binding).start();
                this.bind_pattern(binding, DefinitionSite::CatchBinding(binding), visible_from);
            }
            for &id in &clause.arms {
                let arm = &body.catch_arms[id];
                this.walk_arm(
                    ScopeKind::CatchArm,
                    source_map.catch_arm_span(id),
                    arm.pattern,
                    [arm.body],
                );
            }
        });
    }

    fn walk_lambda(&mut self, expr: ast::ExprId, lambda: &ast::LambdaDef) {
        let (body, source_map) = (self.body, self.source_map);
        // Resolve explicit capture roots (`|mut x, own y|`) in the enclosing
        // scope before pushing the lambda's own scope (so lambda parameters do
        // not shadow the captured bindings).
        let enclosing_scope = self.builder.current_scope_id();
        let enclosing_lambda = self.lambda;
        let explicit_captures: Vec<ExplicitCapture> = lambda
            .captures
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let at = source_map.lambda_capture_span(expr, idx).start();
                let root_binding = item.path.first().and_then(|root| {
                    self.builder
                        .index
                        .visible_binding_at(enclosing_scope, at, root)
                });
                if let (Some(root), Some(binding), Some(outer_lambda)) =
                    (item.path.first(), root_binding, enclosing_lambda)
                {
                    self.builder.record_capture(outer_lambda, root, binding);
                }
                ExplicitCapture {
                    mode: item.mode,
                    path: item.path.clone(),
                    root_binding,
                }
            })
            .collect();

        self.with_lambda_scope(expr, |this, scope| {
            for capture in &explicit_captures {
                if let (Some(root), Some(binding)) = (capture.path.first(), capture.root_binding) {
                    this.builder.record_capture(scope, root, binding);
                }
            }
            this.builder.index.scope_bindings[scope.index() as usize].explicit_captures =
                explicit_captures;

            for param in &lambda.params {
                this.builder.reject_root_name(&param.name, param.name_span);
                this.builder.index.scope_bindings[scope.index() as usize]
                    .params
                    .push(param.name.clone());
            }
            this.builder
                .emit_duplicate_param_diagnostics(&lambda.params);

            // A lambda without a body did not parse, and captures nothing.
            let captures = lambda.body.map(|_| scope);
            let defaults = &lambda.defaults;
            let namespace = ExprMetadataScope::ParameterDefault(scope);
            this.builder
                .body_walker(&defaults.exprs, &defaults.source_map, namespace, captures)
                .walk_defaults(&lambda.params);

            if let Some(root) = lambda.body {
                // The body shares this arena but is keyed by the lambda's own
                // scope, which is what inference and MIR look it up under. A
                // mismatch fails silently: `path_resolution` just misses.
                let namespace = ExprMetadataScope::Body(scope);
                this.builder
                    .body_walker(body, source_map, namespace, captures)
                    .walk_in_current_scope(root);
            }
        });
    }

    /// Walk a tagged template's body in a `Lambda` scope spanning the template
    /// (BEP-049 §10): MIR builds the body closure from the scope's captures.
    ///
    /// The parameters the tag gives the body are not bound here. The tag may
    /// be another file's item, and resolving its signature would cycle
    /// `file_semantic_index` through `package_items`; inference and MIR add
    /// them instead.
    fn walk_template_lambda_body(&mut self, expr: ast::ExprId, template_body: ast::ExprId) {
        self.with_lambda_scope(expr, |this, scope| {
            // Inference types the body inline in the enclosing scope, so this
            // one owns no inference result.
            this.builder.index.scopes[scope.index() as usize].is_template_body = true;
            let enclosing = this.lambda.replace(scope);
            this.walk_in_current_scope(template_body);
            this.lambda = enclosing;

            // For the same reason, a lambda around the template must itself
            // capture whatever the template reads from beyond that lambda.
            if let Some(enclosing) = enclosing {
                let at = this.source_map.expr_span(expr).start();
                let captures = this.builder.index.scope_bindings[scope.index() as usize]
                    .captures
                    .clone();
                for (name, _) in captures {
                    if let Some(binding) =
                        this.builder.index.visible_binding_at(enclosing, at, &name)
                    {
                        this.builder.record_capture(enclosing, &name, binding);
                    }
                }
            }
        });
    }

    /// Record how the path's first segment reads here. A path source wrote
    /// starts at a binding in scope, else at the package it names or a plain
    /// name. A path the compiler wrote names a language package by identity or
    /// an item of this namespace, whatever the scope binds.
    fn resolve_path(&mut self, expr: ast::ExprId, path: &baml_base::Path) {
        let key = self.key(expr);
        let builder = &mut *self.builder;
        let local = if path.origin() == PathOrigin::Written {
            let root = path.first().expect("paths are never empty");
            let at = self.source_map.expr_span(expr).start();
            let binding = builder
                .index
                .visible_binding_at(builder.current_scope_id(), at, root);
            // An unshadowed `default` is the method's `self`.
            let (name, read) = if binding.is_none() && *root == ast::DEFAULT_RECEIVER_KEYWORD {
                let receiver = Name::new_static("self");
                let scope = builder.current_scope_id();
                let read = builder.index.visible_binding_at(scope, at, &receiver);
                (receiver, read)
            } else {
                (root.clone(), binding)
            };
            if let (Some(read), Some(lambda)) = (read, self.lambda) {
                builder.record_capture(lambda, &name, read);
            }
            binding
        } else {
            None
        };
        let resolution = match local {
            Some(binding) => PathResolution::Local(binding),
            None => PathResolution::Item(crate::package::path_head_for(
                builder.db,
                builder.file.source_root(builder.db),
                &builder.namespace_path,
                path.origin(),
                path,
            )),
        };
        builder.index.path_resolutions.push((key, resolution));
    }

    /// Bind the names `pattern` introduces in the current scope.
    fn bind_pattern(&mut self, pattern: ast::PatId, site: DefinitionSite, visible_from: TextSize) {
        let names = self.pattern_names(pattern);
        let scope = self.builder.current_scope_id().index() as usize;
        for (name, bind_pattern) in names {
            let name_range = self.source_map.pattern_span(bind_pattern);
            self.builder.reject_root_name(name, name_range);
            self.builder.index.scope_bindings[scope]
                .bindings
                .push(LocalBinding {
                    name: name.clone(),
                    site,
                    pattern,
                    bind_pattern,
                    name_range,
                    visible_from,
                });
        }
    }
}

/// The names a pattern introduces, in source order, each with the first
/// `Pattern::Bind` that introduces it.
type PatternNames<'a> = Vec<(&'a Name, ast::PatId)>;

impl<'a> BodyWalker<'a, '_> {
    /// Collect the names `pattern` introduces. A name bound twice in one
    /// pattern is an error, except across the alternatives of an or-pattern,
    /// which must instead all bind the same names.
    fn pattern_names(&mut self, pattern: ast::PatId) -> PatternNames<'a> {
        let body = self.body;
        let mut names = PatternNames::new();
        let children: Vec<ast::PatId> = match &body.patterns[pattern] {
            ast::Pattern::Type(_) => return names,
            ast::Pattern::Wildcard { subpat, .. } => subpat.iter().copied().collect(),
            ast::Pattern::Or(alternatives) => return self.or_pattern_names(alternatives),
            ast::Pattern::Bind { name, subpat, .. } => {
                names.push((name, pattern));
                subpat.iter().copied().collect()
            }
            ast::Pattern::Class { fields, .. } => fields.iter().map(|field| field.pat).collect(),
            ast::Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                let rest = rest.iter().filter_map(|rest| rest.pat);
                let prefix = prefix.iter().copied();
                prefix.chain(rest).chain(suffix.iter().copied()).collect()
            }
            ast::Pattern::Tuple { elements, .. } => elements.clone(),
        };
        for child in children {
            for (name, bind) in self.pattern_names(child) {
                match names.iter().find(|(seen, _)| *seen == name) {
                    Some((_, first)) => {
                        let sites = [*first, bind].map(|bind| self.source_map.pattern_span(bind));
                        self.builder.index.diagnostics.push(
                            Hir2Diagnostic::DuplicatePatternBinding {
                                name: name.clone(),
                                sites: sites.to_vec(),
                            },
                        );
                    }
                    None => names.push((name, bind)),
                }
            }
        }
        if let ast::Pattern::Class { fields, .. } = &body.patterns[pattern] {
            let sites = fields.iter().map(|field| (&field.field, field.field_span));
            for (name, sites) in repeated_names(sites) {
                self.builder
                    .index
                    .diagnostics
                    .push(Hir2Diagnostic::DuplicatePatternField { name, sites });
            }
        }
        names
    }

    fn or_pattern_names(&mut self, alternatives: &[ast::PatId]) -> PatternNames<'a> {
        let branches: Vec<_> = alternatives
            .iter()
            .map(|&alternative| self.pattern_names(alternative))
            .collect();
        let bound = |names: &PatternNames<'a>| -> BTreeSet<&'a Name> {
            names.iter().map(|(name, _)| *name).collect()
        };
        let mismatched: BTreeSet<&Name> = branches
            .iter()
            .flat_map(|branch| &bound(&branches[0]) ^ &bound(branch))
            .collect();
        if mismatched.is_empty() {
            return branches.into_iter().next().unwrap_or_default();
        }
        // Cover just the alternatives: the pattern's own span can include
        // surrounding trivia.
        let first = self.source_map.pattern_span(alternatives[0]);
        let last = self
            .source_map
            .pattern_span(alternatives[alternatives.len() - 1]);
        let or_span = TextRange::new(first.start(), last.end());
        let names: Vec<&str> = mismatched.into_iter().map(Name::as_str).collect();
        self.builder.report(
            DiagnosticId::DuplicateBinding,
            format!(
                "or-pattern alternatives must bind the same names. \
                 Inconsistent across branches: {}",
                names.join(", ")
            ),
            or_span,
            "alternatives bind different names",
        );
        // Bind nothing, so that what later code sees does not depend on the
        // order of the alternatives.
        PatternNames::new()
    }
}
