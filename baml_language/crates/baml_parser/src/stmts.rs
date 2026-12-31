use baml_syntax::{
    Token,
    nodes::{
        AnyExpr, AnyForHeader, AnyForInit, AnyForStep, AnyStmt, AssignStmt, BindingElse,
        BindingStmt, Block, CForHeader, DeferStmt, DropStmt, EmptyStmt, ExprStmt, ForInHeader,
        ForStmt, GenericParamBounds, ParenForInHeader, TypeBindingStmt, WhileBindingStmt,
        WhileStmt,
    },
    ops::AssignOp,
    token::{
        Ident, KindSet, TokenKind, TokenSet as _, ctx, kw, punct,
        sets::{BindingWord, DocToken, TestKw},
    },
    tree::{Id, Missing},
};
use baml_words::{BORROW, DROP, GLOBAL, OWN};

use crate::{
    cursor::Mark,
    error::ParseError,
    expr::{Restrictions, at_expression_start, at_item_keyword, binding_cond, expr, stmt_expr},
    items::{TestPosition, test_def},
    lookahead::{at_binding, at_type_binding, at_word_with_operand, looks_like_for_in},
    parser::{Parse, Parser},
    patterns::pattern_after_introducer,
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
        if p.cur.at(TokenKind::RBrace) || p.cur.at_end() || at_item_keyword(p.cur) {
            break;
        }
        match stmt(p) {
            Line::Stmt(stmt) => stmts.push(stmt),
            Line::Tail(expr) => return (stmts, Some(expr)),
        }
    }
    (stmts, None)
}

enum Line {
    Stmt(AnyStmt),
    Tail(AnyExpr),
}

fn stmt(p: &mut Parser<'_, '_>) -> Line {
    let stmt = if let Some(semi) = p.cur.eat::<punct::Semicolon>() {
        AnyStmt::Empty(p.alloc(Mark::of(semi), EmptyStmt { semi }))
    } else if at_type_binding(p.cur)
        && let Some(kw) = p.cur.eat::<ctx::Type>()
    {
        AnyStmt::TypeBinding(TypeBindingStmt::parse(p, kw))
    } else if let Some(introducer) = binding_word(p) {
        AnyStmt::Binding(binding_stmt(p, introducer, Semi::Own))
    } else if let Some(kw) = p.cur.eat::<kw::While>() {
        while_stmt(p, kw)
    } else if let Some(kw) = p.cur.eat::<kw::For>() {
        AnyStmt::For(ForStmt::parse(p, kw))
    } else if let Some(kw) = p.cur.eat::<kw::Defer>() {
        AnyStmt::Defer(DeferStmt::parse(p, kw))
    } else if at_word_with_operand(p.cur, KindSet::single(TokenKind::Drop))
        && let Some(kw) = p.cur.eat::<ctx::Drop>()
    {
        let place = expr(p, Restrictions::STATEMENT);
        if let Ok(place) = place
            && !matches!(place, AnyExpr::Path(path) if p.out.get(path).segments.is_empty())
        {
            let range = p.cur.text_range(p.cur.range_from(p.mark_of_any(&place)));
            p.error(format!("`{DROP}` ends one name: `{DROP} x;`"), range);
        }
        let semi = p.cur.eat::<punct::Semicolon>();
        AnyStmt::Drop(p.alloc(Mark::of(kw), DropStmt { kw, place, semi }))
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

/// The word of a binding inside a body, if one starts at the cursor.
pub(crate) fn binding_word(p: &mut Parser<'_, '_>) -> Option<Token![BindingWord]> {
    at_binding(p.cur).then(|| eat_binding_word(p)).flatten()
}

/// Takes the word that starts a binding inside a body, and reports it if it
/// can't be there.
pub(crate) fn eat_binding_word(p: &mut Parser<'_, '_>) -> Option<Token![BindingWord]> {
    if p.cur.at(TokenKind::Let) {
        p.error_here(format!("write `{OWN}` instead of `let`"));
    } else if p.cur.at(TokenKind::Global) {
        p.error_here(format!(
            "`{GLOBAL}` is only allowed outside a function; write `{OWN}` here"
        ));
    }
    p.cur.eat_in::<BindingWord>()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Semi {
    Own,
    Leave,
}

pub(crate) fn binding_stmt(
    p: &mut Parser<'_, '_>,
    introducer: Token![BindingWord],
    semi: Semi,
) -> Id<BindingStmt> {
    let pattern = pattern_after_introducer(p, introducer, Restrictions::empty());
    let eq = p.expect_as::<punct::Equals>("initializer (=)");
    let init = match eq {
        Ok(_) => expr(p, Restrictions::STATEMENT),
        Err(missing) => Err(missing),
    };
    let else_branch = p.cur.eat::<kw::Else>().map(|kw| {
        let block = if p.cur.at(TokenKind::If) {
            Err(p.missing("block after 'else' (`else if` is not valid here)"))
        } else {
            body_block(p, "block after 'else'")
        };
        BindingElse { kw, block }
    });
    let semi = match semi {
        Semi::Own => p.cur.eat::<punct::Semicolon>(),
        Semi::Leave => None,
    };
    p.alloc(
        Mark::of(introducer),
        BindingStmt {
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
    type Head = Token!["type"];
    fn parse(p: &mut Parser<'_, '_>, kw: Self::Head) -> Id<Self> {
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
                BindingElse { kw, block }
            })
        });
        let semi = p.cur.eat::<punct::Semicolon>();
        p.alloc(
            Mark::of(kw),
            TypeBindingStmt {
                kw,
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

fn while_stmt(p: &mut Parser<'_, '_>, kw: Token!["while"]) -> AnyStmt {
    let r = Restrictions::STATEMENT.before_body();
    if let Some(cond) = binding_cond(p, "while", r) {
        let body = body_block(p, "block after while condition");
        return AnyStmt::WhileBinding(p.alloc(Mark::of(kw), WhileBindingStmt { kw, cond, body }));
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
        if at_binding(p.cur)
            && looks_like_for_in(p.cur)
            && let Some(introducer) = eat_binding_word(p)
        {
            let header = for_in_header(p, introducer, Restrictions::empty());
            let r = p.expect::<punct::RParen>();
            return AnyForHeader::ParenIn(p.alloc(Mark::of(l), ParenForInHeader { l, header, r }));
        }
        return AnyForHeader::CStyle(c_for_header(p, Mark::of(l), Ok(l), Restrictions::empty()));
    }
    let mark = p.cur.mark();
    if at_binding(p.cur)
        && looks_like_for_in(p.cur)
        && let Some(introducer) = eat_binding_word(p)
    {
        return AnyForHeader::In(for_in_header(p, introducer, bare));
    }
    if p.cur.at_ident() && p.cur.nth_is(1, TokenKind::In) {
        let error = p.unexpected_error(format!("'{OWN}' or '{BORROW}'"));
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
    introducer: Token![BindingWord],
    r: Restrictions,
) -> Id<ForInHeader> {
    let pattern = pattern_after_introducer(p, introducer, Restrictions::empty());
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
    let init = if let Some(introducer) = binding_word(p) {
        Some(AnyForInit::Binding(binding_stmt(
            p,
            introducer,
            Semi::Leave,
        )))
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
