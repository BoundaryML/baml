use baml_syntax::{
    nodes::{
        AnyExpr, AnyForHeader, AnyForInit, AnyForStep, AnyStmt, AssignStmt, BindingIntroducer,
        Block, CForHeader, DeferStmt, DropStmt, EmptyStmt, ExprStmt, ForInHeader, ForStmt,
        LendStmt, LetElse, LetStmt, ParenForInHeader, TypeBindingStmt, WhileLetStmt, WhileStmt,
    },
    token::TokenIdx,
    tree::{Id, NodeUnion as _},
};

use super::control::statement;
use crate::{
    format::{FormatNode, Formatter, layout::braced},
    ir::Doc,
};

/// A block in expression position: `{ x }` when it is only a tail and fits.
/// One holding nothing but stray `;`s keeps one of them: `{}` there would
/// read as an empty map.
impl FormatNode for Block {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let stmts = f.tree.list(node.stmts);
        if node.tail.is_none()
            && !stmts.is_empty()
            && stmts.iter().all(|stmt| matches!(stmt, AnyStmt::Empty(_)))
        {
            let d = f.docs;
            let comments = d.concat(stmts.iter().map(|&stmt| f.alt(stmt)));
            return d.concat([
                Doc::LINE_SUFFIX_BOUNDARY,
                d.text("{"),
                f.comments_after_opener(node.l.idx),
                d.text(" ;"),
                comments,
                Doc::SPACE,
                f.token(f.tree.present(node.r)),
            ]);
        }
        f.block(id, f.tail_only(id))
    }
}

impl FormatNode for ExprStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let semi = if braced(node.expr.node_id()) {
            node.semi.map_or(Doc::NIL, |semi| f.token(semi))
        } else {
            f.separator(node.semi, ";")
        };
        f.docs.concat([statement(f, node.expr), semi])
    }
}

fn assign<'a>(f: &Formatter<'a>, id: Id<AssignStmt>, semi: Doc<'a>) -> Doc<'a> {
    let node = f.tree.get(id);
    let d = f.docs;
    let mut tokens = node.op.tokens();
    let first = tokens
        .next()
        .unwrap_or_else(|| unreachable!("an operator has a token"));
    d.concat([
        f.alt(node.target),
        f.continuation(
            node.target.node_id(),
            d.concat([
                Doc::SPACE,
                f.spelled(node.op.op().spelling(), first),
                d.concat(tokens.map(|token| f.comments_after(token))),
                f.assigned(node.op.tokens(), f.tree.present(node.value)),
            ]),
        ),
        semi,
    ])
}

impl FormatNode for AssignStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let semi = f.separator(f.tree.get(id).semi, ";");
        assign(f, id, semi)
    }
}

impl FormatNode for EmptyStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        f.comments_after(f.tree.get(id).semi.idx)
    }
}

fn initialiser<'a>(
    f: &Formatter<'a>,
    eq: TokenIdx,
    init: AnyExpr,
    else_branch: Option<LetElse>,
    is_type: bool,
) -> Doc<'a> {
    let d = f.docs;
    match else_branch {
        Some(else_branch) => {
            let else_doc = d.concat([
                f.keyword(else_branch.kw),
                Doc::SPACE,
                f.expanded_block(f.tree.present(else_branch.block)),
            ]);
            let else_doc = d.layouts([
                d.concat([Doc::HANG_LINE, else_doc]).broken(),
                d.concat([Doc::HARD_LINE, else_doc]).into(),
            ]);
            d.concat([
                Doc::SPACE,
                d.group(f.alt(init)),
                f.continuation(init.node_id(), else_doc),
            ])
        }
        None if is_type => f.after_operator([eq], init),
        None => f.assigned([eq], init),
    }
}

pub(super) fn binding_introducer<'a>(f: &Formatter<'a>, intro: BindingIntroducer) -> Doc<'a> {
    f.docs.concat([
        f.token(intro.kw),
        intro.mut_kw.map_or(Doc::NIL, |mut_kw| {
            f.docs.concat([Doc::SPACE, f.token(mut_kw)])
        }),
    ])
}

fn let_stmt<'a>(f: &Formatter<'a>, id: Id<LetStmt>, semi: Doc<'a>) -> Doc<'a> {
    let node = f.tree.get(id);
    let pattern = f.tree.present(node.pattern);
    f.docs.concat([
        binding_introducer(f, node.introducer),
        Doc::SPACE,
        f.alt(pattern),
        f.continuation(
            pattern.node_id(),
            f.docs.concat([
                Doc::SPACE,
                f.token(f.tree.present(node.eq)),
                initialiser(
                    f,
                    f.tree.present(node.eq).idx,
                    f.tree.present(node.init),
                    node.else_branch,
                    false,
                ),
            ]),
        ),
        semi,
    ])
}

impl FormatNode for LetStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let semi = f.separator(f.tree.get(id).semi, ";");
        let_stmt(f, id, semi)
    }
}

impl FormatNode for DropStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.kw),
            Doc::SPACE,
            f.alt(f.tree.present(node.target)),
            f.separator(node.semi, ";"),
        ])
    }
}

impl FormatNode for LendStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.kw),
            Doc::SPACE,
            f.alt(f.tree.present(node.value)),
            f.separator(node.semi, ";"),
        ])
    }
}

impl FormatNode for TypeBindingStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        d.concat([
            f.token(node.let_kw),
            Doc::SPACE,
            f.token(node.type_kw),
            Doc::SPACE,
            f.node(f.tree.present(node.name)),
            node.bounds
                .map_or(Doc::NIL, |bounds| d.concat([Doc::SPACE, f.node(bounds)])),
            Doc::SPACE,
            f.token(f.tree.present(node.eq)),
            initialiser(
                f,
                f.tree.present(node.eq).idx,
                f.tree.present(node.init),
                node.else_branch,
                true,
            ),
            f.separator(node.semi, ";"),
        ])
    }
}

impl FormatNode for DeferStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.keyword(node.kw),
            Doc::SPACE,
            f.node(f.tree.present(node.body)),
        ])
    }
}

/// A loop or `if` condition, or a `match` scrutinee, in its parentheses,
/// added when the source left them out — laid out as a written pair is
/// ([`ParenExpr`](baml_syntax::nodes::ParenExpr)), so that the next pass,
/// which reads them as one, agrees.
pub(super) fn parenthesised<'a>(f: &Formatter<'a>, cond: AnyExpr) -> Doc<'a> {
    let d = f.docs;
    match cond {
        AnyExpr::Paren(_) => f.alt(cond),
        _ => paren_group(f, None, f.alt(cond), d.text(")")),
    }
}

fn paren_group<'a>(f: &Formatter<'a>, l: Option<TokenIdx>, inner: Doc<'a>, r: Doc<'a>) -> Doc<'a> {
    let d = f.docs;
    let (comments, line) = match l {
        Some(l) => (f.comments_inside(l), f.line_after_opener(l)),
        None => (Doc::NIL, Doc::SOFT_LINE),
    };
    d.group(d.concat([
        Doc::LINE_SUFFIX_BOUNDARY,
        d.text("("),
        comments,
        d.indent(d.concat([line, inner])),
        Doc::SOFT_LINE,
        r,
    ]))
}

impl FormatNode for WhileStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            f.token(node.kw),
            Doc::SPACE,
            parenthesised(f, f.tree.present(node.cond)),
            Doc::HANG_LINE,
            f.expanded_block(f.tree.present(node.body)),
        ])
    }
}

impl FormatNode for WhileLetStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let pattern = f.tree.present(node.pattern);
        let header = d.group(d.concat([
            f.token(node.kw),
            Doc::SPACE,
            binding_introducer(f, node.introducer),
            Doc::SPACE,
            f.alt(pattern),
            f.continuation(
                pattern.node_id(),
                d.concat([
                    Doc::SPACE,
                    f.token(f.tree.present(node.eq)),
                    Doc::SPACE,
                    f.alt(f.tree.present(node.scrutinee)),
                ]),
            ),
        ]));
        d.concat([
            header,
            Doc::HANG_LINE,
            f.expanded_block(f.tree.present(node.body)),
        ])
    }
}

impl FormatNode for ForStmt {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let header = match f.tree.present(node.header) {
            AnyForHeader::In(header) => paren_group(f, None, f.node(header), d.text(")")),
            header @ (AnyForHeader::ParenIn(_) | AnyForHeader::CStyle(_)) => f.alt(header),
            AnyForHeader::Bogus(bogus) => f.tree.absent(bogus),
        };
        d.concat([
            f.token(node.kw),
            Doc::SPACE,
            header,
            Doc::HANG_LINE,
            f.expanded_block(f.tree.present(node.body)),
        ])
    }
}

impl FormatNode for ForInHeader {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        f.docs.concat([
            binding_introducer(f, node.introducer),
            Doc::SPACE,
            f.alt(f.tree.present(node.pattern)),
            Doc::SPACE,
            f.token(f.tree.present(node.in_kw)),
            Doc::SPACE,
            f.alt(f.tree.present(node.iter)),
        ])
    }
}

impl FormatNode for ParenForInHeader {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        paren_group(
            f,
            Some(node.l.idx),
            f.node(node.header),
            f.token(f.tree.present(node.r)),
        )
    }
}

impl FormatNode for CForHeader {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a> {
        let node = f.tree.get(id);
        let d = f.docs;
        let init = match node.init {
            Some(AnyForInit::Let(stmt)) => f.with_comments(stmt, let_stmt(f, stmt, Doc::NIL)),
            Some(AnyForInit::Expr(expr)) => f.alt(expr),
            Some(AnyForInit::Bogus(bogus)) => f.tree.absent(bogus),
            None => Doc::NIL,
        };
        let step = match node.step {
            Some(AnyForStep::Let(stmt)) => d.concat([
                Doc::SOFT_LINE_OR_SPACE,
                f.with_comments(stmt, let_stmt(f, stmt, Doc::NIL)),
            ]),
            Some(AnyForStep::Assign(stmt)) => d.concat([
                Doc::SOFT_LINE_OR_SPACE,
                f.with_comments(stmt, assign(f, stmt, Doc::NIL)),
            ]),
            Some(AnyForStep::Expr(expr)) => d.concat([Doc::SOFT_LINE_OR_SPACE, f.alt(expr)]),
            Some(AnyForStep::Bogus(bogus)) => f.tree.absent(bogus),
            None => Doc::NIL,
        };
        let l = f.tree.present(node.l).idx;
        d.group(d.concat([
            Doc::LINE_SUFFIX_BOUNDARY,
            d.text("("),
            f.comments_inside(l),
            d.indent(d.concat([
                f.line_after_opener(l),
                init,
                f.token(f.tree.present(node.semi1)),
                node.cond.map_or(Doc::NIL, |cond| {
                    d.concat([Doc::SOFT_LINE_OR_SPACE, f.alt(cond)])
                }),
                f.token(f.tree.present(node.semi2)),
                step,
            ])),
            Doc::SOFT_LINE,
            f.token(f.tree.present(node.r)),
        ]))
    }
}
