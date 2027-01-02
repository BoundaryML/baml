//! The read head over a file's tokens.
//!
//! The [`Input`] is the text, its tokens and the *significant* ones (everything
//! but trivia) in order, built once and never changed. A [`Cursor`] is a
//! position in it, and nothing else: `Copy`, so a lookahead is a copy that
//! walks ahead, and a node's span — from the significant token it started at
//! ([`Mark`]) to the last one consumed — never includes trivia.

use baml_syntax::{
    lexer::lex,
    ops::{OpTok, Operator},
    token::{Ident, KindSet, Token, TokenIdx, TokenKind, TokenSet, TokenType, Tokens},
    tree::TokenRange,
};
use text_size::{TextRange, TextSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark(TokenIdx);

impl Mark {
    pub(crate) fn at(start: TokenIdx) -> Self {
        Self(start)
    }

    pub(crate) fn of<S: TokenSet>(token: Token<S>) -> Self {
        Self(token.idx)
    }

    pub(crate) fn to(self, end: TokenIdx) -> TokenRange {
        TokenRange::new(self.0, end.max(self.0))
    }
}

pub(crate) struct Input<'t> {
    text: &'t str,
    tokens: Tokens,
    sig: Box<[TokenIdx]>,
}

impl<'t> Input<'t> {
    pub(crate) fn new(text: &'t str) -> Self {
        let tokens = lex(text);
        let sig = tokens
            .iter()
            .filter(|&i| !tokens.kind(i).is_trivia())
            .collect();
        Self { text, tokens, sig }
    }

    pub(crate) fn into_tokens(self) -> Tokens {
        self.tokens
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Cursor<'t> {
    input: &'t Input<'t>,
    pos: usize,
}

impl<'t> Cursor<'t> {
    pub(crate) fn new(input: &'t Input<'t>) -> Self {
        Self { input, pos: 0 }
    }

    pub(crate) fn tokens(&self) -> &'t Tokens {
        &self.input.tokens
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn set_pos(&mut self, i: usize) {
        self.pos = i;
    }

    pub(crate) fn kind(&self, n: usize) -> Option<TokenKind> {
        self.kind_at_sig(self.pos + n)
    }

    pub(crate) fn sig(&self, i: usize) -> Option<TokenIdx> {
        self.input.sig.get(i).copied()
    }

    pub(crate) fn kind_at_sig(&self, i: usize) -> Option<TokenKind> {
        self.input
            .sig
            .get(i)
            .map(|&idx| self.input.tokens.kind(idx))
    }

    pub(crate) fn sig_index(&self, idx: TokenIdx) -> usize {
        self.input.sig.partition_point(|&token| token < idx)
    }

    pub(crate) fn sig_range(&self, span: TokenRange) -> std::ops::Range<usize> {
        self.sig_index(span.start())..self.sig_index(span.end())
    }

    pub(crate) fn nth(&self, n: usize) -> Option<TokenIdx> {
        self.input.sig.get(self.pos + n).copied()
    }

    pub(crate) fn text_at(&self, n: usize) -> Option<&'t str> {
        self.nth(n).map(|idx| self.text_of(idx))
    }

    pub(crate) fn text_of(&self, idx: TokenIdx) -> &'t str {
        self.input.tokens.text(self.input.text, idx)
    }

    pub(crate) fn at(&self, kind: TokenKind) -> bool {
        self.kind(0) == Some(kind)
    }

    pub(crate) fn nth_is(&self, n: usize, kind: TokenKind) -> bool {
        self.kind(n) == Some(kind)
    }

    pub(crate) fn at_in<S: TokenSet>(&self) -> bool {
        self.nth_in::<S>(0)
    }

    pub(crate) fn nth_in<S: TokenSet>(&self, n: usize) -> bool {
        self.kind(n).is_some_and(|kind| S::KINDS.contains(kind))
    }

    pub(crate) fn at_set(&self, set: KindSet) -> bool {
        self.kind(0).is_some_and(|kind| set.contains(kind))
    }

    pub(crate) fn at_ident(&self) -> bool {
        self.at_in::<Ident>()
    }

    pub(crate) fn nth_is_ident(&self, n: usize) -> bool {
        self.nth_in::<Ident>(n)
    }

    pub(crate) fn nth_is_ident_at(&self, i: usize) -> bool {
        self.kind_at_sig(i)
            .is_some_and(|kind| Ident::KINDS.contains(kind))
    }

    pub(crate) fn at_end(&self) -> bool {
        self.pos >= self.input.sig.len()
    }

    pub(crate) fn eat<K: TokenType>(&mut self) -> Option<Token<K>> {
        self.eat_in::<K>()
    }

    pub(crate) fn eat_in<S: TokenSet>(&mut self) -> Option<Token<S>> {
        self.eat_set(S::KINDS)
    }

    pub(crate) fn eat_set<S: TokenSet>(&mut self, set: KindSet) -> Option<Token<S>> {
        debug_assert!(set.is_subset(S::KINDS), "a set is consumed as its superset");
        let idx = self.nth(0)?;
        let kind = self.input.tokens.kind(idx);
        set.contains(kind).then(|| {
            self.pos += 1;
            Token::new(idx, kind)
        })
    }

    pub(crate) fn eat_op<O: Operator>(&mut self) -> Option<OpTok<O>> {
        let op = OpTok::<O>::at(&self.input.tokens, self.nth(0)?)?;
        self.pos += op.op().token_len();
        Some(op)
    }

    pub(crate) fn at_op<O: Operator>(&self) -> bool {
        self.nth(0)
            .is_some_and(|idx| O::at(&self.input.tokens, idx).is_some())
    }

    pub(crate) fn skip(&mut self) {
        debug_assert!(!self.at_end(), "`skip` past the end");
        self.pos += 1;
    }

    pub(crate) fn skip_balanced_braces(&mut self, resync: impl Fn(Self) -> bool) -> bool {
        if !self.at(TokenKind::LBrace) {
            return true;
        }
        self.skip();
        let mut depth = 1u32;
        while let Some(kind) = self.kind(0) {
            match kind {
                TokenKind::LBrace | TokenKind::DollarLBrace => depth += 1,
                TokenKind::RBrace => {
                    depth -= 1;
                    self.skip();
                    if depth == 0 {
                        return true;
                    }
                    continue;
                }
                _ if self.starts_line(0) && resync(*self) => return false,
                _ => {}
            }
            self.skip();
        }
        false
    }

    pub(crate) fn starts_line(&self, n: usize) -> bool {
        let i = self.pos + n;
        let Some(&idx) = self.input.sig.get(i) else {
            return false;
        };
        let gap_start = match i.checked_sub(1) {
            Some(prev) => self.input.sig[prev].0 + 1,
            None => return true,
        };
        (gap_start..idx.0)
            .rev()
            .map(TokenIdx)
            .any(|raw| matches!(self.input.tokens.kind(raw), TokenKind::Newline))
            && (gap_start..idx.0)
                .rev()
                .map(TokenIdx)
                .take_while(|&raw| self.input.tokens.kind(raw) != TokenKind::Newline)
                .all(|raw| self.input.tokens.kind(raw) == TokenKind::Whitespace)
    }

    pub(crate) fn skip_until(&mut self, until: KindSet) {
        self.skip_until_in(until, true);
    }

    /// [`Cursor::skip_until`], counting `<`/`>` as brackets only when
    /// `angles_nest` (a type list); in an expression list they are
    /// comparisons and must not swallow the rest of the file.
    pub(crate) fn skip_until_in(&mut self, until: KindSet, angles_nest: bool) {
        let mut depth = 0u32;
        while let Some(kind) = self.kind(0) {
            if depth == 0 && until.contains(kind) {
                return;
            }
            match kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::Less if angles_nest => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                TokenKind::Greater if angles_nest => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            self.skip();
        }
    }

    pub(crate) fn skip_group(&mut self) {
        if !matches!(
            self.kind(0),
            Some(TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace)
        ) {
            if !self.at_end() {
                self.skip();
            }
            return;
        }
        self.skip();
        self.skip_group_interior();
        if matches!(
            self.kind(0),
            Some(TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace)
        ) {
            self.skip();
        }
    }

    pub(crate) fn skip_group_interior(&mut self) {
        let mut depth = 1u32;
        while let Some(kind) = self.kind(0) {
            match kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
            self.skip();
        }
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark(self.nth(0).unwrap_or_else(|| self.eof_idx()))
    }

    fn eof_idx(&self) -> TokenIdx {
        TokenIdx(
            u32::try_from(self.input.tokens.len())
                .unwrap_or_else(|_| unreachable!("under 2^32 tokens")),
        )
    }

    pub(crate) fn end(&self) -> TokenIdx {
        match self.pos.checked_sub(1) {
            Some(last) => TokenIdx(self.input.sig[last].0 + 1),
            None => TokenIdx(0),
        }
    }

    pub(crate) fn range_from(&self, mark: Mark) -> TokenRange {
        mark.to(self.end())
    }

    pub(crate) fn text_range(&self, range: TokenRange) -> TextRange {
        if range.is_empty() {
            let at = match range.start().0.checked_sub(1) {
                Some(prev) => self.input.tokens.range(TokenIdx(prev)).end(),
                None => TextSize::from(0),
            };
            return TextRange::empty(at);
        }
        TextRange::new(
            self.input.tokens.range(range.start()).start(),
            self.input.tokens.range(TokenIdx(range.end().0 - 1)).end(),
        )
    }

    pub(crate) fn token_range(&self, idx: TokenIdx) -> TextRange {
        self.input.tokens.range(idx)
    }

    pub(crate) fn text_of_range(&self, range: TokenRange) -> &'t str {
        &self.input.text[self.text_range(range)]
    }

    pub(crate) fn error_range(&self) -> TextRange {
        match self.nth(0) {
            Some(idx) => self.input.tokens.range(idx),
            None => TextRange::empty(
                self.input
                    .sig
                    .last()
                    .map_or(TextSize::from(0), |&idx| self.input.tokens.range(idx).end()),
            ),
        }
    }

    pub(crate) fn has_newline_ahead(&self) -> bool {
        let to = self.nth(0).unwrap_or_else(|| self.eof_idx());
        self.has_newline(self.end(), to)
    }

    /// Whether a line ends between `from` and `to`, in a comment or outside one.
    fn has_newline(&self, from: TokenIdx, to: TokenIdx) -> bool {
        (from.0..to.0)
            .map(TokenIdx)
            .any(|i| match self.input.tokens.kind(i) {
                TokenKind::Newline => true,
                TokenKind::BlockComment => self.text_of(i).contains('\n'),
                _ => false,
            })
    }

    pub(crate) fn space_before_sig(&self, i: usize) -> bool {
        self.sig(i)
            .and_then(|at| at.0.checked_sub(1))
            .is_some_and(|before| self.input.tokens.kind(TokenIdx(before)) == TokenKind::Whitespace)
    }

    pub(crate) fn newline_between_sig(&self, i: usize, j: usize) -> bool {
        let (Some(from), Some(to)) = (self.sig(i), self.sig(j)) else {
            return false;
        };
        self.has_newline(TokenIdx(from.0 + 1), to)
    }
}
