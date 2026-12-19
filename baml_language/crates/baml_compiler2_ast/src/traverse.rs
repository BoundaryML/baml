use std::collections::HashSet;

use crate::ast::{Expr, ExprBody, ExprId, Stmt, StmtId, TemplateSegment, TemplateTag};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyNode {
    Expr(ExprId),
    Stmt(StmtId),
}

impl ExprBody {
    pub fn expr_children(&self, id: ExprId, out: &mut Vec<BodyNode>) {
        match &self.exprs[id] {
            Expr::Literal(_)
            | Expr::ByteStringLiteral(_)
            | Expr::Null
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

    pub fn stmt_children(&self, id: StmtId, out: &mut Vec<BodyNode>) {
        match &self.stmts[id] {
            Stmt::Break | Stmt::Continue | Stmt::Missing | Stmt::HeaderComment { .. } => {}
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

    pub fn reachable_excluding_lambdas(&self, root: ExprId) -> Vec<BodyNode> {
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
            match node {
                BodyNode::Expr(id) => self.expr_children(id, &mut children),
                BodyNode::Stmt(id) => self.stmt_children(id, &mut children),
            }
            stack.extend(children.iter().rev().copied());
        }
        visited
    }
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
