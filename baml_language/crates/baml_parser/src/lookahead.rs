//! Pure lookaheads over the significant tokens: each takes a [`Cursor`] by
//! value and reads ahead without consuming. They decide only what cannot be
//! decided after parsing without re-reading input — whether a `(` opens a
//! lambda, a `<` a generic argument list, a `{` a map — and nothing a later
//! consume has to trust beyond the token it is at.

use baml_syntax::{
    ops::BinaryOp,
    token::{
        Ident, KindSet, TokenKind, TokenSet as _,
        sets::{CaptureModifier, FnTypeModifier, ParamOwnershipKw, PassModifier, StringToken},
    },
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
    match cur.kind(n) {
        Some(TokenKind::Let) => true,
        Some(TokenKind::Const) => {
            cur.nth_is_ident(n + 1)
                || cur.nth_is(n + 1, TokenKind::LBracket)
                || cur.nth_is(n + 1, TokenKind::LParen)
        }
        Some(TokenKind::Own) => binding_target_at(cur, cur.pos() + n),
        Some(TokenKind::Borrow) => {
            let kw_sig = cur.pos() + n;
            if cur.kind_at_sig(kw_sig + 1) == Some(TokenKind::Mut)
                && !cur.newline_between_sig(kw_sig, kw_sig + 1)
                && binding_target_at(cur, kw_sig + 1)
            {
                return true;
            }
            binding_target_at(cur, kw_sig)
        }
        _ => false,
    }
}

/// Whether `cur` is at `mut <pattern>` immediately after `borrow` (so `mut` is
/// the mutability modifier rather than a binding literally named `mut`).
pub(crate) fn at_borrow_mut_pattern(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Mut)
        && !cur.newline_between_sig(cur.pos().saturating_sub(1), cur.pos())
        && binding_target_at(cur, cur.pos())
}

/// Whether the token right after `prev_sig` (on the same line) can start the
/// pattern of an `own` / `borrow` / `borrow mut` binding.
fn binding_target_at(cur: Cursor<'_>, prev_sig: usize) -> bool {
    let target = prev_sig + 1;
    if cur.newline_between_sig(prev_sig, target) {
        return false;
    }
    let Some(kind) = cur.kind_at_sig(target) else {
        return false;
    };
    if Ident::KINDS.contains(kind) {
        return !at_catch_clause_start(at_sig(cur, target));
    }
    if matches!(kind, TokenKind::LBracket | TokenKind::LParen) {
        let adjacent = cur
            .sig(prev_sig)
            .zip(cur.sig(target))
            .is_some_and(|(a, b)| b.0 == a.0 + 1);
        if adjacent {
            return false;
        }
        return matching_close(cur, target).is_some_and(|close| {
            matches!(
                cur.kind_at_sig(close + 1),
                Some(
                    TokenKind::Equals
                        | TokenKind::In
                        | TokenKind::FatArrow
                        | TokenKind::If
                        | TokenKind::Colon
                        | TokenKind::Pipe
                )
            )
        });
    }
    false
}

/// At `lends { ... }` or `lends mut { ... }`.
pub(crate) fn at_lends_clause(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Lends)
        && (cur.nth_is(1, TokenKind::LBrace)
            || (cur.nth_is(1, TokenKind::Mut) && cur.nth_is(2, TokenKind::LBrace)))
}

/// At `mut (...) -> ...` or `once (...) -> ...`.
pub(crate) fn at_fn_type_head(cur: Cursor<'_>) -> bool {
    cur.at_in::<FnTypeModifier>()
        && cur.nth_is(1, TokenKind::LParen)
        && looks_like_function_type_paren(at_sig(cur, cur.pos() + 1))
}

/// Whether `|...| {` at `cur` looks like a lambda capture list (as opposed to a
/// union type pipe `| T`).
pub(crate) fn looks_like_capture_list(cur: Cursor<'_>) -> bool {
    if !cur.at(TokenKind::Pipe) {
        return false;
    }
    let mut i = cur.pos() + 1;
    while let Some(kind) = cur.kind_at_sig(i) {
        if kind == TokenKind::Pipe {
            return cur.kind_at_sig(i + 1) == Some(TokenKind::LBrace);
        }
        if CaptureModifier::KINDS.contains(kind) && cur.nth_is_ident_at(i + 1) {
            i += 1;
        }
        if !cur.nth_is_ident_at(i) {
            return false;
        }
        i += 1;
        while cur.kind_at_sig(i) == Some(TokenKind::Dot) && cur.nth_is_ident_at(i + 1) {
            i += 2;
        }
        match cur.kind_at_sig(i) {
            Some(TokenKind::Comma) => i += 1,
            Some(TokenKind::Pipe) => return cur.kind_at_sig(i + 1) == Some(TokenKind::LBrace),
            _ => return false,
        }
    }
    false
}

/// At `drop <place>` on one line (not `drop(x)`, `drop.x`, `drop = 1`, etc.).
pub(crate) fn at_drop_stmt(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Drop)
        && !cur.newline_between_sig(cur.pos(), cur.pos() + 1)
        && cur.nth_is_ident(1)
        && !at_catch_clause_start(at_sig(cur, cur.pos() + 1))
}

/// At `lend <expr>` on one line (not `lend(x)`, `lend[0]`, `lend = 1`, etc.).
pub(crate) fn at_lend_stmt(cur: Cursor<'_>) -> bool {
    if !cur.at(TokenKind::Lend) || cur.newline_between_sig(cur.pos(), cur.pos() + 1) {
        return false;
    }
    let Some(next_kind) = cur.kind(1) else {
        return false;
    };
    let adjacent = cur
        .nth(0)
        .zip(cur.nth(1))
        .is_some_and(|(a, b)| b.0 == a.0 + 1);
    match next_kind {
        TokenKind::LParen | TokenKind::LBracket if adjacent => false,
        TokenKind::Minus | TokenKind::Less => false,
        _ => at_expression_start(at_sig(cur, cur.pos() + 1)),
    }
}

/// At `binding_lifetime <place>` on one line.
pub(crate) fn at_binding_lifetime(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::BindingLifetime)
        && !cur.newline_between_sig(cur.pos(), cur.pos() + 1)
        && cur.nth_is_ident(1)
        && !at_catch_clause_start(at_sig(cur, cur.pos() + 1))
}

/// At `own <expr>`, `borrow <expr>`, or `borrow mut <expr>` inside `match (...)`.
/// Returns `(is_intro, has_mut)` so `match (own)`, `match (own.x)`, `match (own())`
/// remain ordinary expressions.
pub(crate) fn match_scrutinee_intro(cur: Cursor<'_>) -> Option<bool> {
    let starts_expr_after = |offset: usize| -> bool {
        let kw_sig = cur.pos() + offset;
        let target = kw_sig + 1;
        if cur.newline_between_sig(kw_sig, target) {
            return false;
        }
        let Some(next_kind) = cur.kind_at_sig(target) else {
            return false;
        };
        let adjacent = cur
            .sig(kw_sig)
            .zip(cur.sig(target))
            .is_some_and(|(a, b)| b.0 == a.0 + 1);
        match next_kind {
            TokenKind::LParen | TokenKind::LBracket if adjacent => false,
            TokenKind::Minus | TokenKind::Less => false,
            _ => at_expression_start(at_sig(cur, target)),
        }
    };
    if cur.at(TokenKind::Own) && starts_expr_after(0) {
        return Some(false);
    }
    if cur.at(TokenKind::Borrow) {
        if cur.nth_is(1, TokenKind::Mut)
            && !cur.newline_between_sig(cur.pos(), cur.pos() + 1)
            && starts_expr_after(1)
        {
            return Some(true);
        }
        if starts_expr_after(0) {
            return Some(false);
        }
    }
    None
}

/// At `own <expr>` or `mut <expr>` in a call argument, array element, map value,
/// or object field value.
pub(crate) fn at_pass_modifier(cur: Cursor<'_>) -> bool {
    if !cur.at_in::<PassModifier>() || cur.newline_between_sig(cur.pos(), cur.pos() + 1) {
        return false;
    }
    let Some(next_kind) = cur.kind(1) else {
        return false;
    };
    let adjacent = cur
        .nth(0)
        .zip(cur.nth(1))
        .is_some_and(|(a, b)| b.0 == a.0 + 1);
    match next_kind {
        TokenKind::LParen | TokenKind::LBracket if adjacent => false,
        TokenKind::Minus | TokenKind::Less | TokenKind::LBrace => false,
        _ => at_expression_start(at_sig(cur, cur.pos() + 1)),
    }
}

/// At a top-level `global NAME ...` definition.
pub(crate) fn at_global_def(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Global)
        && !cur.newline_between_sig(cur.pos(), cur.pos() + 1)
        && cur.nth_is_ident(1)
        && !at_catch_clause_start(at_sig(cur, cur.pos() + 1))
}

/// At `implements I {` or `implements<T> I<T> for`, the head of an
/// implementation: `implements` is a name anywhere else. An interface on the next line does
/// not count, so that a name ending one line and a word starting the next stay
/// apart.
pub(crate) fn at_implements_head(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Implements)
        && matches!(
            after_implemented_interface(cur),
            Some(TokenKind::LBrace | TokenKind::For)
        )
}

/// The token after `implements<T> a.I<T>` at the cursor.
fn after_implemented_interface(cur: Cursor<'_>) -> Option<TokenKind> {
    let skip_generics = |at: usize| match cur.kind_at_sig(at) {
        Some(TokenKind::Less) => generic_args_close(cur, at).map(|close| close + 1),
        _ => Some(at),
    };
    let interface_at = skip_generics(cur.pos() + 1)?;
    // `implements as x` links a field, `implements with { … }` updates a value.
    if matches!(
        cur.kind_at_sig(interface_at)?,
        TokenKind::As | TokenKind::With
    ) || !cur.nth_is_ident_at(interface_at)
        || cur.newline_between_sig(cur.pos(), interface_at)
    {
        return None;
    }
    let mut end = interface_at + 1;
    while cur.kind_at_sig(end) == Some(TokenKind::Dot) && cur.nth_is_ident_at(end + 1) {
        end += 2;
    }
    cur.kind_at_sig(skip_generics(end)?)
}

/// At the `throws` of a clause. `throws:` is the next member, named `throws`.
pub(crate) fn at_throws_clause(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Throws) && !cur.nth_is(1, TokenKind::Colon)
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

/// The significant index of the `>` closing the generic argument list that
/// opens at `open` (a `<`), if the tokens between can only be type
/// arguments. `>` is one character, so `>>` closes two lists — only when two
/// are open — and `>=`/`>>=` cannot close one at all (they are operators, so
/// the `<` was a comparison).
pub(crate) fn generic_args_close(cur: Cursor<'_>, open: usize) -> Option<usize> {
    debug_assert_eq!(cur.kind_at_sig(open), Some(TokenKind::Less));
    let mut depth = 1u32;
    let mut i = open + 1;
    loop {
        let kind = cur.kind_at_sig(i)?;
        match kind {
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

/// Whether the `<` at the cursor opens generic arguments rather than a
/// comparison: the list must close ([`generic_args_close`]) and what follows
/// the `>` must not read as the right operand of a comparison — the
/// TypeScript rule, so `foo<int>` is a value and `[a < b, c > d]` two
/// comparisons.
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

pub(crate) fn at_sig(cur: Cursor<'_>, i: usize) -> Cursor<'_> {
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
    if (cur.nth_is_ident(1) && cur.nth_is(2, TokenKind::Colon))
        || (cur.nth_in::<ParamOwnershipKw>(1)
            && cur.nth_is_ident(2)
            && cur.nth_is(3, TokenKind::Colon))
    {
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

/// A word that no grammar rule reads as a keyword at the start of a name:
/// `Word`, `upcast` (a keyword only in `.upcast<T>()`), `default` (a
/// contextual keyword only before `implements`), and the keywords spelled by a
/// constant. The positions that take a
/// plain word and not every contextual keyword (`env.NAME`, a bare `test` name)
/// take this set, so these read there as they did before they had token kinds
/// of their own.
pub(crate) const PLAIN_WORD: KindSet = KindSet::new(&[
    TokenKind::Word,
    TokenKind::Upcast,
    TokenKind::Default,
    TokenKind::Inline,
])
.union(KindSet::new(TokenKind::WORDS));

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

/// `. upcast < … >` at the cursor: the `.upcast<T>()` interface view, with or
/// without its parentheses. The `<` is read as it is after any
/// other name ([`looks_like_generic_args`]): `x.upcast < y` and
/// `f(x.upcast < a, b > c)` compare a member named `upcast`.
pub(crate) fn looks_like_upcast(cur: Cursor<'_>) -> bool {
    cur.at(TokenKind::Dot)
        && cur.nth_is(1, TokenKind::Upcast)
        && cur.nth_is(2, TokenKind::Less)
        && looks_like_generic_args(at_sig(cur, cur.pos() + 2))
}

/// Whether the `{` at the cursor opens a map literal rather than a block: a
/// top-level `:` before any `,`/`;`/statement keyword says map; `{}` is an
/// empty map. A `...` right inside
/// says map too (`{ ...base }`): no statement or expression begins with one,
/// so a block could never have continued there.
pub(crate) fn looks_like_map(cur: Cursor<'_>) -> bool {
    debug_assert!(cur.at(TokenKind::LBrace));
    if cur.nth_is(1, TokenKind::RBrace) || cur.nth_is(1, TokenKind::DotDotDot) {
        return true;
    }
    if binding_intro_at(cur, 1) {
        return false;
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

/// Whether the `{` at significant index `open` opens something field-shaped:
/// `{ name:`, a shorthand `{ name,` / `{ name }`, `{ ...`, `{}` — or a quoted
/// `{ "name":`, which the object literal then reports (a field is named by an
/// identifier) rather than leaving the constructor before it stranded.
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
            if PassModifier::KINDS.contains(kind)
                && cur.nth_is_ident_at(open + 2)
                && matches!(
                    cur.kind_at_sig(open + 3),
                    Some(TokenKind::Comma | TokenKind::RBrace)
                )
            {
                return true;
            }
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
