use baml_syntax::{
    Token,
    nodes::{
        AnyExpr, AnyForHeader, AnyForInit, AnyForStep, AnyStmt, AssignStmt, Block, CForHeader,
        DeferStmt, EmptyStmt, ExprStmt, ForInHeader, ForStmt, GenericParamBounds, HeaderStmt,
        LetElse, LetStmt, ParenForInHeader, TypeBindingStmt, WhileLetStmt, WhileStmt,
    },
    ops::AssignOp,
    token::{
        Ident, KindSet, TokenKind, TokenSet as _, ctx, doc, kw, punct,
        sets::{DocToken, LetIntroducer, TestKw},
    },
    tree::{Id, Missing},
};

use crate::{
    cursor::{Cursor, Mark},
    error::ParseError,
    expr::{ITEM_KEYWORD, Restrictions, at_expression_start, expr, stmt_expr},
    items::{TestPosition, test_def},
    lookahead::{at_binding_intro, looks_like_for_in},
    parser::{Parse, Parser},
    patterns::pattern_after_introducer,
    types::any_type,
};

pub(crate) fn block(p: &mut Parser<'_, '_>, l: Token!["{"]) -> Id<Block> {
    let (stmts, tail) = match p.enter_nesting("a block") {
        Ok(()) => {
            let lines = body_lines(p, None);
            p.leave_nesting();
            lines
        }
        Err(_) => (Vec::new(), None),
    };
    let stmts = p.out.alloc_list(stmts);
    let r = p.expect::<punct::RBrace>();
    p.alloc(Mark::of(l), Block { l, stmts, tail, r })
}

pub(crate) fn body_block(p: &mut Parser<'_, '_>, expected: &str) -> Result<Id<Block>, Missing> {
    match p.cur.eat::<punct::LBrace>() {
        Some(l) => Ok(block(p, l)),
        None => Err(p.missing(expected)),
    }
}

pub(crate) fn body_lines(
    p: &mut Parser<'_, '_>,
    first: Option<AnyExpr>,
) -> (Vec<AnyStmt>, Option<AnyExpr>) {
    let mut stmts = Vec::new();
    if let Some(expr) = first {
        match expr_line(p, expr) {
            Line::Stmt(stmt) => stmts.push(stmt),
            Line::Tail(expr) => return (stmts, Some(expr)),
        }
    }
    loop {
        header_stmts(p, &mut stmts);
        if p.cur.at(TokenKind::RBrace) || p.cur.at_end() || p.cur.at_set(ITEM_KEYWORD) {
            break;
        }
        match stmt(p) {
            Line::Stmt(stmt) => stmts.push(stmt),
            Line::Tail(expr) => return (stmts, Some(expr)),
        }
    }
    (stmts, None)
}

fn header_stmts(p: &mut Parser<'_, '_>, stmts: &mut Vec<AnyStmt>) {
    while let Some(token) = p.cur.eat::<doc::HeaderComment>() {
        stmts.push(AnyStmt::Header(
            p.alloc(Mark::of(token), HeaderStmt { token }),
        ));
    }
}

enum Line {
    Stmt(AnyStmt),
    Tail(AnyExpr),
}

fn stmt(p: &mut Parser<'_, '_>) -> Line {
    let stmt = if let Some(semi) = p.cur.eat::<punct::Semicolon>() {
        AnyStmt::Empty(p.alloc(Mark::of(semi), EmptyStmt { semi }))
    } else if at_let_type(p.cur)
        && let Some(let_kw) = p.cur.eat::<kw::Let>()
        && let Some(type_kw) = p.cur.eat::<ctx::Type>()
    {
        AnyStmt::TypeBinding(TypeBindingStmt::parse(p, (let_kw, type_kw)))
    } else if at_binding_intro(p.cur)
        && let Some(introducer) = p.cur.eat_in::<LetIntroducer>()
    {
        AnyStmt::Let(let_stmt(p, introducer, Semi::Own))
    } else if at_removed_type_binding(p.cur) {
        AnyStmt::Bogus(removed_type_binding(p))
    } else if let Some(kw) = p.cur.eat::<kw::While>() {
        while_stmt(p, kw)
    } else if let Some(kw) = p.cur.eat::<kw::For>() {
        AnyStmt::For(ForStmt::parse(p, kw))
    } else if let Some(kw) = p.cur.eat::<kw::Defer>() {
        AnyStmt::Defer(DeferStmt::parse(p, kw))
    } else if let Some(kw) = p.cur.eat_in::<TestKw>() {
        AnyStmt::Test(test_def(p, Vec::new(), kw, TestPosition::Stmt))
    } else if p.cur.at_in::<DocToken>() {
        let mark = p.cur.mark();
        let range = p.cur.error_range();
        p.cur.skip();
        AnyStmt::Bogus(p.bogus_since(
            mark,
            ParseError::InvalidDirective {
                message: "`///` doc comments and `//baml:` directives must directly precede the declaration they belong to; use `//` for a plain comment".to_string(),
                range,
            },
        ))
    } else if at_expression_start(p.cur) {
        return match stmt_expr(p, Restrictions::STATEMENT) {
            Ok(expr) => expr_line(p, expr),
            Err(bogus) => Line::Stmt(AnyStmt::Bogus(bogus)),
        };
    } else {
        AnyStmt::Bogus(p.bogus_one("expression"))
    };
    Line::Stmt(stmt)
}

fn expr_line(p: &mut Parser<'_, '_>, expr: AnyExpr) -> Line {
    let mark = p.mark_of_any(&expr);
    if let Some(op) = p.cur.eat_op::<AssignOp>() {
        let stmt = assign_stmt(p, mark, expr, op, Restrictions::STATEMENT, Semi::Own);
        return Line::Stmt(AnyStmt::Assign(stmt));
    }
    let semi = p.cur.eat::<punct::Semicolon>();
    let closes = p.cur.at(TokenKind::RBrace) || p.cur.at_end();
    if semi.is_none() && closes {
        return Line::Tail(expr);
    }
    Line::Stmt(AnyStmt::Expr(p.alloc(mark, ExprStmt { expr, semi })))
}

fn assign_stmt(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    target: AnyExpr,
    op: baml_syntax::ops::AssignOpTok,
    r: Restrictions,
    semi: Semi,
) -> Id<AssignStmt> {
    let value = expr(p, r);
    let semi = match semi {
        Semi::Own => p.cur.eat::<punct::Semicolon>(),
        Semi::Leave => None,
    };
    p.alloc(
        mark,
        AssignStmt {
            target,
            op,
            value,
            semi,
        },
    )
}

pub(crate) fn at_let_type(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Let) && cur.nth_is(1, TokenKind::Type) && cur.nth_is_ident(2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Semi {
    Own,
    Leave,
}

pub(crate) fn let_stmt(
    p: &mut Parser<'_, '_>,
    introducer: Token![LetIntroducer],
    semi: Semi,
) -> Id<LetStmt> {
    let pattern = pattern_after_introducer(p, Restrictions::empty());
    let eq = p.expect_as::<punct::Equals>("initializer (=)");
    let init = match eq {
        Ok(_) => expr(p, Restrictions::STATEMENT),
        Err(missing) => Err(missing),
    };
    let else_branch = p.cur.eat::<kw::Else>().map(|kw| {
        let block = if p.cur.at(TokenKind::If) {
            Err(p.missing("block after 'else' (`else if` is not valid in let-else)"))
        } else {
            body_block(p, "block after 'else'")
        };
        LetElse { kw, block }
    });
    let semi = match semi {
        Semi::Own => p.cur.eat::<punct::Semicolon>(),
        Semi::Leave => None,
    };
    p.alloc(
        Mark::of(introducer),
        LetStmt {
            introducer,
            pattern,
            eq,
            init,
            else_branch,
            semi,
        },
    )
}

impl Parse for TypeBindingStmt {
    type Head = (Token!["let"], Token!["type"]);
    fn parse(p: &mut Parser<'_, '_>, (let_kw, type_kw): Self::Head) -> Id<Self> {
        let name = p.expect_name(Ident::KINDS, "type binding name");
        let bounds = p
            .cur
            .eat::<kw::Extends>()
            .map(|kw| GenericParamBounds::parse(p, kw));
        let eq = p.expect_as::<punct::Equals>("'=' and the runtime type");
        let init = match eq {
            Ok(_) => expr(p, Restrictions::STATEMENT),
            Err(missing) => Err(missing),
        };
        let else_branch = if p.cur.at(TokenKind::Else) && bounds.is_none() {
            p.error_here(
                "`else` runs when the type misses a bound; add `extends` bounds or remove the `else` block",
            );
            None
        } else {
            None
        }
        .or_else(|| {
            p.cur.eat::<kw::Else>().map(|kw| {
                let block = body_block(p, "block after 'else'");
                LetElse { kw, block }
            })
        });
        let semi = p.cur.eat::<punct::Semicolon>();
        p.alloc(
            Mark::of(let_kw),
            TypeBindingStmt {
                let_kw,
                type_kw,
                name,
                bounds,
                eq,
                init,
                else_branch,
                semi,
            },
        )
    }
}

fn at_removed_type_binding(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Type) && cur.nth_is_ident(1) && cur.nth_is(2, TokenKind::Equals)
}

fn removed_type_binding(p: &mut Parser<'_, '_>) -> Id<baml_syntax::tree::Bogus> {
    let mark = p.cur.mark();
    let name = p.cur.text_at(1).unwrap_or_default().to_string();
    let rhs = p.probe(|p| {
        p.cur.skip();
        p.cur.skip();
        p.cur.skip();
        let rhs = p.cur.mark();
        let _extent = any_type(p);
        let rhs = p.cur.range_from(rhs);
        p.cur.eat::<punct::Semicolon>();
        rhs
    });
    let rhs = p.cur.text_of_range(rhs).trim();
    let message = match whole_unreflect_operand(rhs) {
        Some(operand) => format!(
            "body-level `type {name} = …` bindings were removed; write \
             `let type {name} = {operand};` instead"
        ),
        None if rhs.contains("unreflect") => format!(
            "body-level `type {name} = …` bindings were removed; bind each `unreflect` \
             operand with `let type U = <expr>;` first, then write \
             `let type {name} = reflect.Type.of<…>();` naming `U`"
        ),
        None => format!(
            "body-level `type {name} = …` bindings were removed; write \
             `let type {name} = reflect.Type.of<{rhs}>();` instead"
        ),
    };
    let range = p.cur.text_range(p.cur.range_from(mark));
    p.bogus_since(mark, ParseError::RemovedFeature { message, range })
}

fn whole_unreflect_operand(rhs: &str) -> Option<&str> {
    let inner = rhs
        .strip_prefix("unreflect")?
        .trim_start()
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let mut depth = 0_i32;
    for ch in inner.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            _ => {}
        }
    }
    let inner = inner.trim();
    (depth == 0 && !inner.is_empty()).then_some(if inner.contains('\n') { "…" } else { inner })
}

fn while_stmt(p: &mut Parser<'_, '_>, kw: Token!["while"]) -> AnyStmt {
    let r = Restrictions::STATEMENT.before_body();
    if at_binding_intro(p.cur)
        && let Some(introducer) = p.cur.eat_in::<LetIntroducer>()
    {
        let pattern = pattern_after_introducer(p, Restrictions::empty());
        let eq = p.expect_as::<punct::Equals>("'=' after while-let pattern");
        let scrutinee = match eq {
            Ok(_) => expr(p, r),
            Err(missing) => Err(missing),
        };
        let body = body_block(p, "block after while-let scrutinee");
        return AnyStmt::WhileLet(p.alloc(
            Mark::of(kw),
            WhileLetStmt {
                kw,
                introducer,
                pattern,
                eq,
                scrutinee,
                body,
            },
        ));
    }
    let cond = if at_expression_start(p.cur) {
        expr(p, r)
    } else {
        Err(p.missing("expression"))
    };
    let body = body_block(p, "block after while condition");
    AnyStmt::While(p.alloc(Mark::of(kw), WhileStmt { kw, cond, body }))
}

impl Parse for ForStmt {
    type Head = Token!["for"];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
        let header = for_header(p, Restrictions::STATEMENT.before_body());
        let body = body_block(p, "block after for expression");
        p.alloc(
            Mark::of(kw),
            ForStmt {
                kw,
                header: Ok(header),
                body,
            },
        )
    }
}

pub(crate) fn for_header(p: &mut Parser<'_, '_>, bare: Restrictions) -> AnyForHeader {
    if let Some(l) = p.cur.eat::<punct::LParen>() {
        if at_binding_intro(p.cur)
            && looks_like_for_in(p.cur)
            && let Some(introducer) = p.cur.eat_in::<LetIntroducer>()
        {
            let header = for_in_header(p, introducer, Restrictions::empty());
            let r = p.expect::<punct::RParen>();
            return AnyForHeader::ParenIn(p.alloc(Mark::of(l), ParenForInHeader { l, header, r }));
        }
        return AnyForHeader::CStyle(c_for_header(p, Mark::of(l), Ok(l), Restrictions::empty()));
    }
    let mark = p.cur.mark();
    if at_binding_intro(p.cur)
        && looks_like_for_in(p.cur)
        && let Some(introducer) = p.cur.eat_in::<LetIntroducer>()
    {
        return AnyForHeader::In(for_in_header(p, introducer, bare));
    }
    if p.cur.at_ident() && p.cur.nth_is(1, TokenKind::In) {
        let error = p.unexpected_error("'let'");
        p.cur.skip_until_in(
            KindSet::new(&[TokenKind::LBrace, TokenKind::RBrace, TokenKind::RParen]),
            false,
        );
        return AnyForHeader::Bogus(p.bogus_since(mark, error));
    }
    let l = Err(p.missing("'('"));
    AnyForHeader::CStyle(c_for_header(p, mark, l, bare))
}

fn for_in_header(
    p: &mut Parser<'_, '_>,
    introducer: Token![LetIntroducer],
    r: Restrictions,
) -> Id<ForInHeader> {
    let pattern = pattern_after_introducer(p, Restrictions::empty());
    let in_kw = p.expect::<kw::In>();
    let iter = if at_expression_start(p.cur) {
        expr(p, r)
    } else {
        Err(p.missing("expression"))
    };
    p.alloc(
        Mark::of(introducer),
        ForInHeader {
            introducer,
            pattern,
            in_kw,
            iter,
        },
    )
}

fn c_for_header(
    p: &mut Parser<'_, '_>,
    mark: Mark,
    l: Result<Token!["("], Missing>,
    r: Restrictions,
) -> Id<CForHeader> {
    let init = if at_binding_intro(p.cur)
        && let Some(introducer) = p.cur.eat_in::<LetIntroducer>()
    {
        Some(AnyForInit::Let(let_stmt(p, introducer, Semi::Leave)))
    } else if at_expression_start(p.cur) {
        expr(p, r).ok().map(AnyForInit::Expr)
    } else {
        None
    };
    let semi1 = p.expect::<punct::Semicolon>();
    let cond = (!p.cur.at(TokenKind::LBrace) && at_expression_start(p.cur))
        .then(|| expr(p, r).ok())
        .flatten();
    let semi2 = p.expect::<punct::Semicolon>();
    let step =
        (!p.cur.at(TokenKind::LBrace) && at_expression_start(p.cur)).then(|| {
            match stmt_expr(p, r) {
                Err(bogus) => AnyForStep::Bogus(bogus),
                Ok(target) => match p.cur.eat_op::<AssignOp>() {
                    Some(op) => {
                        let mark = p.mark_of_any(&target);
                        AnyForStep::Assign(assign_stmt(p, mark, target, op, r, Semi::Leave))
                    }
                    None => AnyForStep::Expr(target),
                },
            }
        });
    let close = match l {
        Ok(_) => p.expect::<punct::RParen>(),
        Err(missing) => p.cur.eat::<punct::RParen>().ok_or(missing),
    };
    p.alloc(
        mark,
        CForHeader {
            l,
            init,
            semi1,
            cond,
            semi2,
            step,
            r: close,
        },
    )
}

impl Parse for DeferStmt {
    type Head = Token!["defer"];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
        let body = body_block(p, "'{' after defer");
        p.alloc(Mark::of(kw), DeferStmt { kw, body })
    }
}
