//! Walks expression bodies: which scope owns each expression, which names each
//! scope binds, how each path starts, and what each lambda captures.

use super::*;

impl SemanticIndexBuilder<'_> {
    /// Walk an `ExprBody` arena in source order, recording expression ownership
    /// and local bindings in the lexical scope that owns each expression.
    pub(super) fn walk_expr_body(&mut self, body: &ast::ExprBody, source_map: &ast::AstSourceMap) {
        let metadata_scope = ExprMetadataScope::Body(self.current_scope_id());
        self.expr_metadata_scope_stack.push(metadata_scope);
        if let Some(root_expr) = body.root_expr {
            self.walk_expr(root_expr, body, source_map, false);
        }
        let popped = self.expr_metadata_scope_stack.pop();
        debug_assert_eq!(popped, Some(metadata_scope));
    }

    /// Takes the parameter list and default arena separately so it serves both
    /// declared functions and lambdas, which no longer share a type.
    pub(super) fn walk_parameter_defaults(
        &mut self,
        params: &[ast::Param],
        defaults: &ast::FunctionDefaults,
    ) {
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

    /// Walk all tag argument expressions attached to a class/enum and its
    /// fields/variants, recording expression ownership and path resolutions
    /// under `ExprMetadataScope::TagArg` at the item's scope.
    pub(super) fn walk_tag_exprs<'a>(
        &mut self,
        item_tags: &'a [ast::TagAttr],
        member_tags: impl IntoIterator<Item = &'a [ast::TagAttr]>,
        tag_exprs: &ast::TagExprs,
    ) {
        let metadata_scope = ExprMetadataScope::TagArg(self.current_scope_id());
        self.expr_metadata_scope_stack.push(metadata_scope);
        for tag in item_tags.iter().chain(member_tags.into_iter().flatten()) {
            for arg in &tag.args {
                self.walk_expr(arg.expr, &tag_exprs.exprs, &tag_exprs.source_map, true);
            }
        }
        let popped = self.expr_metadata_scope_stack.pop();
        debug_assert_eq!(popped, Some(metadata_scope));
    }

    /// Walk an expression, recording its `FileScopeId` and (for `Block`s)
    /// optionally pushing a `ScopeKind::Block` scope around the contents.
    ///
    /// `push_block_scope`: pass `true` for nested expressions; pass `false`
    /// when walking the root body of a function/lambda (the function/lambda
    /// scope is already on the stack — pushing another `Block` scope would
    /// double-wrap the body).
    pub(super) fn walk_expr(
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

    pub(super) fn walk_block_contents(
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

    pub(super) fn walk_stmt(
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
                // The operand and the `else` block are ordinary expressions
                // in the enclosing scope (`T` is not yet in scope in either).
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
                    // `let … else { … }` — the else block runs in the
                    // enclosing scope BEFORE the pattern's names are
                    // registered, so walk it before `register_local_pattern`.
                    // The block-expr's own push_scope/pop_scope keeps any
                    // inner bindings from leaking out.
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
                // Push a Block scope around the body and the C-style for
                // `after` step, mirroring `Stmt::For`. While the body is
                // itself an `Expr::Block` (which pushes its own scope), the
                // wrapping scope here gives the while-statement its own
                // identity in the scope tree, so downstream consumers (LSP
                // find-references, capture analysis, MIR `binding_locals`
                // lookup) can anchor on the while-statement boundary
                // symmetrically with for-statements.
                //
                // The `after` step (set by C-style `for (init; cond; after)`
                // desugaring) runs at the same level as the body, not inside
                // it — it must be able to see the surrounding-scope locals
                // declared by the for-init, so it stays within this wrapping
                // scope but outside the body's own block scope.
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
                // Scrutinee is evaluated in the enclosing scope (re-evaluated
                // each iteration, but lexically outside the loop body) —
                // mirrors `Stmt::While`'s condition and `Stmt::For`'s
                // collection. Walk it BEFORE pushing the body scope so its
                // paths don't falsely resolve to the loop's own bindings.
                self.walk_expr(*scrutinee, body, source_map, true);

                // Push ONE Block scope spanning the whole while-let statement,
                // mirroring `Stmt::While` / `Stmt::For`. The pattern bindings
                // live in THIS scope and are visible to the body (which adds
                // its own nested block scope); they vanish after the loop.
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
                // The defer body is an inline `Expr::Block` in this same
                // `ExprBody`; walk it so its references/bindings are recorded.
                // The block's own push_scope/pop_scope contains inner bindings.
                self.walk_expr(*defer_body, body, source_map, true);
            }
            ast::Stmt::Break | ast::Stmt::Continue | ast::Stmt::Missing => {}
        }
    }

    pub(super) fn walk_expr_children(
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
                // Scrutinee is evaluated in the enclosing scope.
                self.walk_expr(*scrutinee, body, source_map, true);

                // Then-branch sees pattern bindings; push a fresh scope and
                // register them before walking. Mirrors `walk_match_arm`.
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
                    // Else-branch never sees pattern bindings.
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
                // Tagged (`Custom`): the tag is an ordinary value reference in
                // the ENCLOSING scope, and the template body is its own lambda
                // scope so references to enclosing locals inside `${...}` are
                // computed as captures (BEP-049 §10 — MIR hand-rolls the body
                // closure off these captures).
                ast::TemplateTag::Custom {
                    tag,
                    body: flatten_body,
                } => {
                    self.walk_expr(*tag, body, source_map, true);
                    self.walk_template_lambda_body(expr_id, *flatten_body, body, source_map);
                }
                // Untagged (`Default`): no closure. The template is realized by
                // the desugared `elaborated` concat in the ENCLOSING scope, so
                // we walk that directly — it contains the same `${…}` exprs and
                // any `${for}` bindings (in normal loop scopes), with no capture
                // boundary. The structured `segments` are diagnostics-only.
                ast::TemplateTag::Default { elaborated } => {
                    self.walk_expr(*elaborated, body, source_map, true);
                }
            },
            ast::Expr::Object {
                fields, spreads, ..
            } => {
                // A field named twice explicitly is an error. A field that also
                // comes from a `...spread` is not: explicit fields override
                // whatever the spread supplies.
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
                    // A compiler-written path names its package by identity
                    // or an item of this namespace: its first segment refers
                    // to nothing in scope, so a lambda it sits in captures no
                    // binding spelled like it.
                    if matches!(path.origin(), baml_base::PathOrigin::Written) {
                        self.record_path_root_reference(root, use_scope, use_offset);
                    }
                    self.resolve_path_expr(expr_id, path, use_scope, use_offset);
                }
            }
            // Every other node opens no scope and checks nothing: walk its
            // children (`Block` and `Lambda` never reach here, see `walk_expr`).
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

    /// Walk a *tagged* template's segments inside a fresh `ScopeKind::Lambda`
    /// scope spanning the whole template expression (BEP-049 §10). This makes
    /// the body a capture boundary: interpolation references to enclosing
    /// locals are recorded as captures (consumed by MIR when it hand-rolls the
    /// body closure). Untagged templates do NOT use this — they walk segments
    /// inline (no closure, no captures).
    ///
    /// The lambda's parameters (the tag's `body: (...) -> baml.TaggedString`
    /// params) are NOT registered here: the tag is a cross-file item whose
    /// signature cannot be resolved during the semantic-index walk (it would
    /// cycle `file_semantic_index` -> `package_items`), so MIR (and TIR) inject
    /// the params instead. `${for}` bindings still nest in their own block
    /// scopes via `walk_template_segment`.
    pub(super) fn walk_template_lambda_body(
        &mut self,
        expr_id: ast::ExprId,
        flatten_body: ast::ExprId,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
    ) {
        // The enclosing real lambda (if any) — captured BEFORE we push the
        // template's synthetic lambda. See the transitive-capture propagation
        // at the end of this function.
        let enclosing_lambda = self.lambda_stack.last().copied();

        // Span-free scope join, keyed by the template expression — the same
        // registration `walk_lambda_expr` does for real lambdas, so type
        // inference can enter this scope without spans.
        let key = self.current_expr_metadata_key(expr_id);
        self.push_scope(ScopeKind::Lambda, None, source_map.expr_span(expr_id));
        let scope_id = self.current_scope_id();
        self.lambda_scopes.push((key, scope_id));
        // Mark this as a synthetic template body: it is a Lambda scope for
        // capture-analysis purposes, but TIR types its body inline in the
        // enclosing scope, so `inference_owner_scope` must climb past it.
        self.scopes[scope_id.index() as usize].is_template_body = true;
        self.lambda_stack.push(scope_id);
        // Walk the desugared flatten block's CONTENTS inline in THIS synthetic
        // Lambda scope: its `${…}` exprs referencing enclosing locals become
        // captures, its synthetic accumulator `let`s register as lambda-locals,
        // and any `${for}` binding nests in a child block scope. The Lambda scope
        // range stays == the template-expr span, which MIR matches to find these
        // captures.
        //
        // `push_block_scope = false` keeps a block body's contents in this scope
        // (no child block scope) while still recording the block's own `ExprId`
        // in `expr_scopes`, so MIR/TIR scope lookups for the synthetic body
        // resolve. For a non-block body this matches the old `walk_expr(.., true)`
        // — `push_block_scope` is consulted only for `Expr::Block`.
        self.walk_expr(flatten_body, body, source_map, false);
        self.analyze_lambda_captures(scope_id);

        // BEP-049 §10 — transitive capture through a *synthetic* lambda. When a
        // tagged template sits inside a user lambda `f`, every var the template
        // body captures from *beyond* `f` must also be captured BY `f`: TIR types
        // the template body inline in `f`'s scope, and MIR forwards the template
        // closure's captures up through `f`. A real nested lambda gets this for
        // free (its references attribute to it AND its captures thread up); the
        // template's references attribute only to *this* synthetic lambda, so we
        // re-record each capture as a reference owned by `f`. Without this, `f`
        // never learns it must capture the var → TIR reports it unresolved
        // (`[E0003]`) and MIR cannot forward it.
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

    pub(super) fn register_local_pattern(
        &mut self,
        pat_id: ast::PatId,
        site: DefinitionSite,
        body: &ast::ExprBody,
        source_map: &ast::AstSourceMap,
        visible_from: TextSize,
    ) {
        // Walk the pattern structurally. `collect_pattern_names` returns the
        // set of names introduced and emits diagnostics for duplicate names
        // and Or-alternative mismatches as it goes.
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

    /// Recursively walk a pattern and return the set of names it introduces
    /// into scope, paired with the source range of each binding's first
    /// occurrence. Emits diagnostics in two situations:
    ///
    /// 1. **Duplicate names within a single pattern.** Within `Class { a, a }`
    ///    or a chain like `let Foo { x }: let x = ...`, the same name binding
    ///    appears twice — illegal.
    ///
    /// 2. **`Or` alternatives that don't bind the same names.** Each `Or`
    ///    alternative is its own scope, so duplicates *across* alternatives
    ///    are fine. But if alternatives bind *different* names, the arm body
    ///    would only sometimes see a given name — illegal.
    pub(super) fn collect_pattern_names(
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
                // Each alternative is its own branch. Collect them
                // independently; duplicates are checked per-branch (already
                // done by the recursive call), and across-branch parity is
                // checked here.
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
                        // Tighten the span to cover just the Or's branches
                        // rather than the whole containing pattern (which can
                        // pull in surrounding trivia and span multiple lines).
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
                    // On mismatch, suppress the Or's bindings entirely so
                    // downstream scopes don't depend on branch order
                    // (`let x | _` vs `_ | let x` would otherwise behave
                    // differently). The primary diagnostic above captures
                    // the error.
                    PatternNames::default()
                } else {
                    // Every branch introduces the same set, so the first
                    // branch's contribution is representative.
                    branch_sets.into_iter().next().unwrap_or_default()
                }
            }
        }
    }

    /// Merge `source` into `target`. Any name already present in `target`
    /// produces a `DuplicatePatternBinding` diagnostic.
    pub(super) fn merge_with_dup_check(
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

    pub(super) fn walk_match_arm(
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

    pub(super) fn walk_catch_clause(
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

    pub(super) fn walk_catch_arm(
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

    pub(super) fn catch_clause_scope_span(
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

    pub(super) fn walk_lambda_expr(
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
            // The body shares this arena, but it still gets its own metadata
            // namespace keyed by the lambda's scope. That keeps HIR agreeing
            // with TIR's `infer_lambda_body` and MIR's `lower_lambda`, both of
            // which look expression metadata up under the lambda scope. A
            // mismatch here does not fail loudly: `path_resolution` simply
            // misses, flow narrowing silently stops inside every lambda, and
            // reconstructed closure signatures silently degrade to `unknown`.
            self.walk_expr(lambda_body, body, source_map, false);
            self.analyze_lambda_captures(scope_id);
        }
        let popped = self.expr_metadata_scope_stack.pop();
        debug_assert_eq!(popped, Some(metadata_scope));
        self.lambda_stack.pop();
        self.pop_scope();
    }

    pub(super) fn analyze_lambda_captures(&mut self, lambda_scope: FileScopeId) {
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

    pub(super) fn visible_binding_at(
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

    pub(super) fn scope_is_descendant_or_self(
        &self,
        scope_id: FileScopeId,
        ancestor_id: FileScopeId,
    ) -> bool {
        let mut current = Some(scope_id);
        while let Some(id) = current {
            if id == ancestor_id {
                return true;
            }
            current = self.scopes[id.index() as usize].parent;
        }
        false
    }

    /// Record how the path's first segment reads here. A path source wrote
    /// starts at a binding in scope, else at the package it names or a plain
    /// name ([`crate::package::path_head`]). A path the compiler wrote names
    /// a language package by identity or an item of this namespace, whatever
    /// the scope binds ([`crate::package::compiler_path_head`]).
    pub(super) fn resolve_path_expr(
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

    pub(super) fn record_path_root_reference(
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
}
