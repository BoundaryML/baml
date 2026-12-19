use baml_syntax::{
    ops::BinaryOp,
    token::{Ident, KindSet, TokenKind, TokenSet as _, sets::StringToken},
};

use crate::{cursor::Cursor, expr::at_expression_start};

pub(crate) const PATH_SEGMENT: KindSet = Ident::KINDS.union(KindSet::new(&[
    TokenKind::Spawn,
    TokenKind::Await,
    TokenKind::Class,
    TokenKind::Enum,
    TokenKind::Interface,
    TokenKind::Function,
]));

const NUMBER: KindSet = KindSet::new(&[TokenKind::Bigint, TokenKind::Integer, TokenKind::Float]);

const IN_TYPE_ARGS: KindSet =
    PATH_SEGMENT
        .union(StringToken::KINDS)
        .union(NUMBER)
        .union(KindSet::new(&[
            TokenKind::Dot,
            TokenKind::Comma,
            TokenKind::Equals,
            TokenKind::Question,
            TokenKind::Pipe,
            TokenKind::Minus,
            TokenKind::Colon,
            TokenKind::Arrow,
            TokenKind::FatArrow,
        ]));

const CONTINUES_AFTER_BRACE: KindSet = KindSet::new(&[
    TokenKind::LBrace,
    TokenKind::Dot,
    TokenKind::Dollar,
    TokenKind::QuestionDot,
    TokenKind::LBracket,
    TokenKind::LParen,
]);

pub(crate) fn at_binding_intro(cur: Cursor<'_>) -> bool {
    binding_intro_at(cur, 0)
}

pub(crate) fn binding_intro_at(cur: Cursor<'_>, n: usize) -> bool {
    cur.nth_is(n, TokenKind::Let)
        || (cur.nth_is(n, TokenKind::Const)
            && (cur.nth_is_ident(n + 1)
                || cur.nth_is(n + 1, TokenKind::LBracket)
                || cur.nth_is(n + 1, TokenKind::LParen)))
}

pub(crate) fn at_catch_clause_start(cur: Cursor<'_>) -> bool {
    matches!(
        cur.kind(0),
        Some(TokenKind::Catch | TokenKind::CatchAll | TokenKind::CatchAllPanics)
    )
}

pub(crate) fn matching_close(cur: Cursor<'_>, open: usize) -> Option<usize> {
    let mut stack: Vec<TokenKind> = Vec::new();
    let mut i = open;
    loop {
        let kind = cur.kind_at_sig(i)?;
        match kind {
            TokenKind::LParen => stack.push(TokenKind::RParen),
            TokenKind::LBracket => stack.push(TokenKind::RBracket),
            TokenKind::LBrace | TokenKind::DollarLBrace => stack.push(TokenKind::RBrace),
            TokenKind::BacktickStart => stack.push(TokenKind::BacktickEnd),
            TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::BacktickEnd => {
                if stack.pop() != Some(kind) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
}

pub(crate) fn generic_args_close(cur: Cursor<'_>, open: usize) -> Option<usize> {
    debug_assert_eq!(cur.kind_at_sig(open), Some(TokenKind::Less));
    let mut depth = 1u32;
    let mut i = open + 1;
    loop {
        let kind = cur.kind_at_sig(i)?;
        match kind {
            TokenKind::Unreflect if cur.kind_at_sig(i + 1) == Some(TokenKind::LParen) => {
                i = matching_close(cur, i + 1)? + 1;
                continue;
            }
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                i = matching_close(cur, i)? + 1;
                continue;
            }
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => return None,
            TokenKind::Less => depth += 1,
            TokenKind::Greater => {
                let idx = cur.sig(i)?;
                match BinaryOp::at(cur.tokens(), idx) {
                    Some(BinaryOp::Gt) => depth -= 1,
                    Some(BinaryOp::Shr) if depth >= 2 => {
                        depth -= 2;
                        i += 1;
                    }
                    _ => return None,
                }
                if depth == 0 {
                    return Some(i);
                }
            }
            kind if IN_TYPE_ARGS.contains(kind) => {}
            _ => return None,
        }
        i += 1;
    }
}

pub(crate) fn looks_like_generic_args(cur: Cursor<'_>) -> bool {
    let Some(close) = generic_args_close(cur, cur.pos()) else {
        return false;
    };
    let follow = close + 1;
    match cur.kind_at_sig(follow) {
        Some(TokenKind::LParen | TokenKind::LBrace | TokenKind::Dot) => true,
        Some(
            TokenKind::Less
            | TokenKind::LessLess
            | TokenKind::Greater
            | TokenKind::Plus
            | TokenKind::Minus,
        ) => false,
        None => true,
        Some(kind) => {
            cur.newline_between_sig(close, follow)
                || cur
                    .sig(follow)
                    .is_some_and(|idx| BinaryOp::at(cur.tokens(), idx).is_some())
                || !at_expression_start(at_sig(cur, follow))
                || kind == TokenKind::Comma
        }
    }
}

fn at_sig(cur: Cursor<'_>, i: usize) -> Cursor<'_> {
    let mut at = cur;
    at.set_pos(i);
    at
}

pub(crate) fn looks_like_generic_lambda(cur: Cursor<'_>) -> bool {
    if !cur.at(TokenKind::Less) || !cur.nth_is_ident(1) {
        return false;
    }
    match cur.kind(2) {
        Some(TokenKind::Greater) => cur.nth_is(3, TokenKind::LParen),
        Some(TokenKind::Comma) => {
            let mut i = cur.pos() + 3;
            loop {
                match cur.kind_at_sig(i) {
                    Some(TokenKind::Greater) => {
                        return cur.kind_at_sig(i + 1) == Some(TokenKind::LParen);
                    }
                    Some(_) => i += 1,
                    None => return false,
                }
            }
        }
        _ => false,
    }
}

pub(crate) fn looks_like_lambda(cur: Cursor<'_>) -> bool {
    debug_assert!(cur.at(TokenKind::LParen));
    if cur.nth_is_ident(1) && cur.nth_is(2, TokenKind::Colon) {
        return true;
    }
    matching_close(cur, cur.pos()).is_some_and(|close| {
        matches!(
            cur.kind_at_sig(close + 1),
            Some(TokenKind::Arrow | TokenKind::FatArrow)
        )
    })
}

pub(crate) fn looks_like_function_type_paren(cur: Cursor<'_>) -> bool {
    debug_assert!(cur.at(TokenKind::LParen));
    matching_close(cur, cur.pos())
        .is_some_and(|close| cur.kind_at_sig(close + 1) == Some(TokenKind::Arrow))
}

pub(crate) fn looks_like_paren_type_suffix(cur: Cursor<'_>) -> bool {
    debug_assert!(cur.at(TokenKind::LParen));
    matching_close(cur, cur.pos()).is_some_and(|close| {
        matches!(
            cur.kind_at_sig(close + 1),
            Some(TokenKind::LBracket | TokenKind::Question)
        )
    })
}

pub(crate) const PLAIN_WORD: KindSet = KindSet::new(&[TokenKind::Word, TokenKind::Upcast]);

const ENDS_PROJECTION_SELF: KindSet = PATH_SEGMENT.union(KindSet::new(&[
    TokenKind::Greater,
    TokenKind::RBracket,
    TokenKind::Question,
    TokenKind::RParen,
]));

pub(crate) fn looks_like_qualified_projection(cur: Cursor<'_>) -> bool {
    if !cur.at(TokenKind::LParen) {
        return false;
    }
    let mut i = cur.pos() + 1;
    let mut paren_depth = 1u32;
    let mut angle_depth = 0u32;
    let mut saw_as = false;
    let mut previous: Option<TokenKind> = None;
    let close = loop {
        let Some(kind) = cur.kind_at_sig(i) else {
            return false;
        };
        match kind {
            TokenKind::LParen => paren_depth += 1,
            TokenKind::RParen => {
                if paren_depth == 1 {
                    if angle_depth != 0 {
                        return false;
                    }
                    break i;
                }
                paren_depth -= 1;
            }
            TokenKind::Less => angle_depth += 1,
            TokenKind::Greater => angle_depth = angle_depth.saturating_sub(1),
            TokenKind::As
                if paren_depth == 1
                    && angle_depth == 0
                    && previous.is_some_and(|k| ENDS_PROJECTION_SELF.contains(k)) =>
            {
                saw_as = true;
            }
            _ => {}
        }
        previous = Some(kind);
        i += 1;
    };
    saw_as
        && cur.kind_at_sig(close + 1) == Some(TokenKind::Dot)
        && cur
            .kind_at_sig(close + 2)
            .is_some_and(|k| crate::types::MEMBER_NAME.contains(k))
}

pub(crate) fn looks_like_upcast(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Dot)
        && (cur.nth_is(1, TokenKind::Upcast) || cur.nth_is(1, TokenKind::As))
        && cur.nth_is(2, TokenKind::Less)
        && looks_like_generic_args(at_sig(cur, cur.pos() + 2))
}

pub(crate) fn looks_like_map(cur: Cursor<'_>) -> bool {
    debug_assert!(cur.at(TokenKind::LBrace));
    if cur.nth_is(1, TokenKind::HeaderComment) {
        return false;
    }
    if cur.nth_is(1, TokenKind::RBrace) || cur.nth_is(1, TokenKind::DotDotDot) {
        return true;
    }
    let mut stack: Vec<TokenKind> = Vec::new();
    let mut i = cur.pos() + 1;
    while let Some(kind) = cur.kind_at_sig(i) {
        if kind == TokenKind::Less
            && stack.is_empty()
            && let Some(close) = generic_args_close(cur, i)
        {
            i = close + 1;
            continue;
        }
        match kind {
            TokenKind::Colon if stack.is_empty() => return true,
            TokenKind::Comma | TokenKind::Semicolon if stack.is_empty() => return false,
            TokenKind::Let | TokenKind::While | TokenKind::For if stack.is_empty() => {
                return false;
            }
            TokenKind::LParen => stack.push(TokenKind::RParen),
            TokenKind::LBracket => stack.push(TokenKind::RBracket),
            TokenKind::LBrace | TokenKind::DollarLBrace => stack.push(TokenKind::RBrace),
            TokenKind::BacktickStart => stack.push(TokenKind::BacktickEnd),
            TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::BacktickEnd
                if stack.pop() != Some(kind) =>
            {
                return false;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

pub(crate) fn destructure_brace(cur: Cursor<'_>) -> Option<usize> {
    debug_assert!(cur.at_ident());
    let mut i = cur.pos() + 1;
    loop {
        match cur.kind_at_sig(i) {
            Some(TokenKind::Dot)
                if cur
                    .kind_at_sig(i + 1)
                    .is_some_and(|k| PATH_SEGMENT.contains(k)) =>
            {
                i += 2;
            }
            Some(TokenKind::LBrace) => return Some(i),
            Some(TokenKind::Less) => {
                let close = generic_args_close(cur, i)?;
                return (cur.kind_at_sig(close + 1) == Some(TokenKind::LBrace))
                    .then_some(close + 1);
            }
            _ => return None,
        }
    }
}

pub(crate) fn brace_looks_like_fields(cur: Cursor<'_>, open: usize) -> bool {
    debug_assert_eq!(cur.kind_at_sig(open), Some(TokenKind::LBrace));
    match cur.kind_at_sig(open + 1) {
        Some(TokenKind::DotDotDot | TokenKind::RBrace) => true,
        Some(kind) if StringToken::KINDS.contains(kind) => {
            cur.kind_at_sig(open + 2) == Some(TokenKind::Colon)
        }
        Some(TokenKind::BacktickStart) => matching_close(cur, open + 1)
            .is_some_and(|close| cur.kind_at_sig(close + 1) == Some(TokenKind::Colon)),
        Some(kind) if Ident::KINDS.contains(kind) => {
            let mut i = open + 2;
            while cur.kind_at_sig(i) == Some(TokenKind::Dot) && cur.nth_is_ident_at(i + 1) {
                i += 2;
            }
            match cur.kind_at_sig(i) {
                Some(TokenKind::Colon) => true,
                Some(TokenKind::Comma | TokenKind::RBrace) => i == open + 2,
                _ => false,
            }
        }
        _ => false,
    }
}

pub(crate) fn brace_literal_before_body(cur: Cursor<'_>, open: usize) -> bool {
    matching_close(cur, open).is_some_and(|close| {
        cur.kind_at_sig(close + 1)
            .is_some_and(|k| CONTINUES_AFTER_BRACE.contains(k))
    })
}

pub(crate) fn looks_like_for_in(cur: Cursor<'_>) -> bool {
    debug_assert!(at_binding_intro(cur));
    let mut stack: Vec<TokenKind> = Vec::new();
    let mut i = cur.pos() + 1;
    loop {
        let Some(kind) = cur.kind_at_sig(i) else {
            return false;
        };
        match kind {
            TokenKind::LParen => stack.push(TokenKind::RParen),
            TokenKind::LBracket => stack.push(TokenKind::RBracket),
            TokenKind::LBrace => stack.push(TokenKind::RBrace),
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if stack.pop() != Some(kind) {
                    return false;
                }
            }
            TokenKind::In if stack.is_empty() => return true,
            TokenKind::Equals | TokenKind::Semicolon if stack.is_empty() => return false,
            _ => {}
        }
        i += 1;
    }
}

pub(crate) fn looks_like_catch_arm_ahead(cur: Cursor<'_>) -> bool {
    (cur.pos()..cur.pos() + 64)
        .map_while(|i| cur.kind_at_sig(i))
        .find(|kind| {
            matches!(
                kind,
                TokenKind::RBrace | TokenKind::Comma | TokenKind::Semicolon | TokenKind::FatArrow
            )
        })
        == Some(TokenKind::FatArrow)
}
