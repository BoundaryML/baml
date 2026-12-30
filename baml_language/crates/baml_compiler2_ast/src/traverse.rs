//! Structural traversal of an [`ExprBody`] arena.
//!
//! An `ExprBody` is a flat arena, but the nodes in it form a tree rooted at
//! [`ExprBody::root_expr`]. Iterating the arena directly and iterating the tree
//! are *not* the same thing, and the difference is load-bearing: a lambda's
//! body hangs off its `Expr::Lambda` node, so a flat scan sees a `throw` written
//! inside a lambda as though the enclosing function wrote it.
//!
//! These helpers enumerate a node's *direct children* and leave descent to the
//! caller, because whether to enter a lambda body is a per-analysis decision —
//! scope building enters it, effect analysis must not. A caller that stops at
//! lambdas checks the node itself before recursing:
//!
//! ```ignore
//! if matches!(body.exprs[id], Expr::Lambda(_)) {
//!     return; // a lambda's effects belong to the lambda, not to us
//! }
//! ```

use std::collections::HashSet;

use crate::ast::{Expr, ExprBody, ExprId, Stmt, StmtId, TemplateSegment, TemplateTag};

/// A direct child of an expression or statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyNode {
    Expr(ExprId),
    Stmt(StmtId),
}

impl ExprBody {
    /// Append the direct children of `id` to `out`, in source order.
    ///
    /// A lambda's body is deliberately *not* a child. It is an `ExprId` in this
    /// same arena, reachable through [`crate::ast::LambdaDef::body`] — but a
    /// lambda is a value, so what its body does belongs to the lambda. Callers
    /// that want it ask for it explicitly.
    pub fn expr_children(&self, id: ExprId, out: &mut Vec<BodyNode>) {
        match &self.exprs[id] {
            Expr::Literal(_)
            | Expr::SiteToken(_)
            | Expr::ByteStringLiteral(_)
            | Expr::Null(_)
            | Expr::Path(_)
            | Expr::QualifiedPath { .. }
            | Expr::Lambda(_)
            | Expr::Missing => {}
            Expr::GenericApply { base, .. }
            | Expr::MemberAccess { base, .. }
            | Expr::OptionalMemberAccess { base, .. }
            | Expr::Upcast { base, .. } => {
                out.push(BodyNode::Expr(*base));
            }
            Expr::Unary { expr, .. } | Expr::OptionalChain { expr } => {
                out.push(BodyNode::Expr(*expr));
            }
            Expr::Throw { value } => out.push(BodyNode::Expr(*value)),
            Expr::Await { future } => out.push(BodyNode::Expr(*future)),
            Expr::Return { value } => out.extend(value.map(BodyNode::Expr)),
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                out.push(BodyNode::Expr(*condition));
                out.push(BodyNode::Expr(*then_branch));
                out.extend(else_branch.map(BodyNode::Expr));
            }
            Expr::IfLet {
                scrutinee,
                then_branch,
                else_branch,
                ..
            } => {
                out.push(BodyNode::Expr(*scrutinee));
                out.push(BodyNode::Expr(*then_branch));
                out.extend(else_branch.map(BodyNode::Expr));
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                out.push(BodyNode::Expr(*scrutinee));
                for arm in arms {
                    let arm = &self.match_arms[*arm];
                    out.extend(arm.guard.map(BodyNode::Expr));
                    out.push(BodyNode::Expr(arm.body));
                }
            }
            Expr::Is { scrutinee, .. } => out.push(BodyNode::Expr(*scrutinee)),
            Expr::Catch { base, clause } => {
                out.push(BodyNode::Expr(*base));
                for arm in &clause.arms {
                    let arm = &self.catch_arms[*arm];
                    out.push(BodyNode::Expr(arm.body));
                }
            }
            Expr::Binary { lhs, rhs, .. } => {
                out.push(BodyNode::Expr(*lhs));
                out.push(BodyNode::Expr(*rhs));
            }
            Expr::Index { base, index } | Expr::OptionalIndex { base, index } => {
                out.push(BodyNode::Expr(*base));
                out.push(BodyNode::Expr(*index));
            }
            Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args } => {
                out.push(BodyNode::Expr(*callee));
                out.extend(args.iter().map(|arg| BodyNode::Expr(arg.expr)));
            }
            Expr::Object {
                fields, spreads, ..
            } => {
                out.extend(fields.iter().map(|field| BodyNode::Expr(field.value)));
                out.extend(spreads.iter().map(|s| BodyNode::Expr(s.expr)));
            }
            Expr::Array { elements } => {
                out.extend(
                    elements
                        .iter()
                        .map(|element| BodyNode::Expr(element.expr())),
                );
            }
            Expr::Tuple { elements } => {
                out.extend(elements.iter().copied().map(BodyNode::Expr));
            }
            Expr::Map { members } => {
                for member in members {
                    out.extend(member.exprs().map(BodyNode::Expr));
                }
            }
            Expr::Block { stmts, tail_expr } => {
                out.extend(stmts.iter().copied().map(BodyNode::Stmt));
                out.extend(tail_expr.map(BodyNode::Expr));
            }
            Expr::Template { tag, segments } => {
                // Both representations, because they carry different things and
                // HIR/TIR each read only one: `segments` holds the user's
                // `${…}` expressions (what diagnostics and name resolution
                // point at), while the tag payload holds the desugared
                // realization — the concat chain, its `.to_string()` calls, the
                // `${for}` accumulators. Effect and call-graph analysis need the
                // latter. The two share `ExprId`s by construction, which is why
                // `reachable_excluding_lambdas` must de-duplicate.
                match tag {
                    TemplateTag::Default { elaborated } => out.push(BodyNode::Expr(*elaborated)),
                    TemplateTag::Custom { tag, body } => {
                        out.push(BodyNode::Expr(*tag));
                        out.push(BodyNode::Expr(*body));
                    }
                }
                for segment in segments {
                    template_segment_children(segment, out);
                }
            }
        }
    }

    /// Append the direct children of `id` to `out`, in source order.
    /// Patterns are not body nodes and hide no expressions, so only the
    /// statement's own expression slots contribute.
    pub fn stmt_children(&self, id: StmtId, out: &mut Vec<BodyNode>) {
        match &self.stmts[id] {
            Stmt::Break | Stmt::Continue | Stmt::Missing => {}
            Stmt::Expr(expr) | Stmt::Throw { value: expr } | Stmt::Defer { body: expr } => {
                out.push(BodyNode::Expr(*expr));
            }
            Stmt::TypeBinding {
                operand,
                else_branch,
                ..
            } => {
                out.push(BodyNode::Expr(*operand));
                out.extend(else_branch.map(BodyNode::Expr));
            }
            Stmt::Return(expr) => out.extend(expr.map(BodyNode::Expr)),
            Stmt::Let {
                initializer,
                else_branch,
                ..
            } => {
                out.extend(initializer.map(BodyNode::Expr));
                out.extend(else_branch.map(BodyNode::Expr));
            }
            Stmt::While {
                condition,
                body,
                after,
                ..
            } => {
                out.push(BodyNode::Expr(*condition));
                out.push(BodyNode::Expr(*body));
                out.extend(after.map(BodyNode::Stmt));
            }
            Stmt::WhileLet {
                scrutinee, body, ..
            } => {
                out.push(BodyNode::Expr(*scrutinee));
                out.push(BodyNode::Expr(*body));
            }
            Stmt::For {
                collection, body, ..
            } => {
                out.push(BodyNode::Expr(*collection));
                out.push(BodyNode::Expr(*body));
            }
            Stmt::Assign { target, value } | Stmt::AssignOp { target, value, .. } => {
                out.push(BodyNode::Expr(*target));
                out.push(BodyNode::Expr(*value));
            }
        }
    }

    /// Every node reachable from `root`, in pre-order, without entering nested
    /// lambda bodies.
    ///
    /// This is the traversal an effect analysis wants: a lambda is a *value*, so
    /// what its body throws or calls belongs to the lambda, not to the code that
    /// defines it. Only invoking it transfers those effects.
    pub fn reachable_excluding_lambdas(&self, root: ExprId) -> Vec<BodyNode> {
        // The arena is a DAG, not a tree: a template's `segments` and its
        // desugared tag payload are built from the *same* `ExprId`s, so a
        // subtree is reachable by more than one path. Without this set the walk
        // re-visits shared nodes once per path — exponential in template
        // nesting — and callers that push per visit (find-references,
        // call-site collection) report duplicates.
        let mut seen: HashSet<BodyNode> = HashSet::new();
        let mut stack = vec![BodyNode::Expr(root)];
        let mut visited = Vec::new();
        let mut children = Vec::new();
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            visited.push(node);
            children.clear();
            // `expr_children` yields nothing for a lambda, so a lambda node is
            // visited but its body is not descended into.
            match node {
                BodyNode::Expr(id) => self.expr_children(id, &mut children),
                BodyNode::Stmt(id) => self.stmt_children(id, &mut children),
            }
            stack.extend(children.iter().rev().copied());
        }
        visited
    }
}

/// The expressions a template interpolates, in written order, through its
/// nested `for` and `if` segments.
pub fn interpolated(segments: &[TemplateSegment]) -> Vec<ExprId> {
    segments
        .iter()
        .flat_map(|segment| match segment {
            TemplateSegment::Interp(expr) => vec![*expr],
            TemplateSegment::For { body, .. } | TemplateSegment::CStyleFor { body, .. } => {
                interpolated(body)
            }
            TemplateSegment::If {
                branches,
                else_body,
            } => branches
                .iter()
                .map(|branch| branch.body.as_slice())
                .chain(else_body.as_deref())
                .flat_map(interpolated)
                .collect(),
            TemplateSegment::Text(_) | TemplateSegment::Effect { .. } => Vec::new(),
        })
        .collect()
}

fn template_segment_children(segment: &TemplateSegment, out: &mut Vec<BodyNode>) {
    match segment {
        TemplateSegment::Text(_) => {}
        TemplateSegment::Interp(expr) => out.push(BodyNode::Expr(*expr)),
        TemplateSegment::Effect { stmts, .. } => {
            out.extend(stmts.iter().copied().map(BodyNode::Stmt));
        }
        TemplateSegment::For {
            collection, body, ..
        } => {
            out.push(BodyNode::Expr(*collection));
            for inner in body {
                template_segment_children(inner, out);
            }
        }
        TemplateSegment::CStyleFor {
            init,
            cond,
            step,
            body,
        } => {
            out.push(BodyNode::Stmt(*init));
            out.push(BodyNode::Expr(*cond));
            out.extend(step.map(BodyNode::Stmt));
            for inner in body {
                template_segment_children(inner, out);
            }
        }
        TemplateSegment::If {
            branches,
            else_body,
        } => {
            for branch in branches {
                out.push(BodyNode::Expr(branch.condition));
                for inner in &branch.body {
                    template_segment_children(inner, out);
                }
            }
            for inner in else_body.iter().flatten() {
                template_segment_children(inner, out);
            }
        }
    }
}
