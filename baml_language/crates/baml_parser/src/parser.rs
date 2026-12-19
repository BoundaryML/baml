use baml_syntax::{
    Token,
    nodes::{Arenas, Name},
    token::{KindSet, Token, TokenIdx, TokenKind, TokenSet, TokenType, sets::NameToken},
    tree::{
        AnyNode, AnyNodeId, Bogus, HasArena, HasPool, Id, Missing, NodeMarker, PoolItem, Sep, Sep1,
        SepItem, TokenRange,
    },
};
use text_size::TextRange;

use crate::{
    cursor::{Cursor, Mark},
    error::ParseError,
    sink::Sink,
};

pub(crate) struct Parser<'t, 'a> {
    pub cur: Cursor<'t>,
    pub out: Sink<'a>,
    pub depth: u32,
}

pub(crate) const MAX_NESTING: u32 = 128;

pub(crate) trait Parse: NodeMarker + Sized
where
    Arenas: HasArena<Self>,
{
    type Head;
    fn parse(p: &mut Parser<'_, '_>, head: Self::Head) -> Id<Self>;
}

impl<'t, 'a> Parser<'t, 'a> {
    pub(crate) fn new(cur: Cursor<'t>, out: Sink<'a>) -> Self {
        Self { cur, out, depth: 0 }
    }

    pub(crate) fn alloc<T: NodeMarker>(&mut self, mark: Mark, node: T) -> Id<T>
    where
        Arenas: HasArena<T>,
    {
        let span = self.cur.range_from(mark);
        self.out.alloc(node, span)
    }

    pub(crate) fn alloc_to<T: NodeMarker>(&mut self, mark: Mark, end: TokenIdx, node: T) -> Id<T>
    where
        Arenas: HasArena<T>,
    {
        let span = mark.to(end);
        self.out.alloc(node, span)
    }

    pub(crate) fn eat_name(&mut self, set: KindSet) -> Option<Id<Name>> {
        let token = self.cur.eat_set::<NameToken>(set)?;
        Some(self.name(token))
    }

    pub(crate) fn name(&mut self, token: Token![NameToken]) -> Id<Name> {
        self.alloc_to(Mark::of(token), TokenIdx(token.idx.0 + 1), Name { token })
    }

    pub(crate) fn expect_name(
        &mut self,
        set: KindSet,
        expected: &str,
    ) -> Result<Id<Name>, Missing> {
        self.eat_name(set).ok_or_else(|| self.missing(expected))
    }

    pub(crate) fn mark_of(&self, id: AnyNodeId) -> Mark {
        Mark::at(self.out.span(id).start())
    }

    pub(crate) fn mark_of_any(&self, node: &impl AnyNode) -> Mark {
        let id = node
            .any_node_id()
            .unwrap_or_else(|| unreachable!("every alternative of the union is a node"));
        self.mark_of(id)
    }

    pub(crate) fn unexpected_error(&self, expected: impl Into<String>) -> ParseError {
        let range = self.cur.error_range();
        match self.cur.kind(0) {
            Some(kind) => ParseError::UnexpectedToken {
                expected: expected.into(),
                found: found_name(kind),
                range,
            },
            None => ParseError::UnexpectedEof {
                expected: expected.into(),
                range,
            },
        }
    }

    pub(crate) fn unexpected(&mut self, expected: impl Into<String>) {
        let error = self.unexpected_error(expected);
        self.out.report(error);
    }

    pub(crate) fn error(&mut self, message: impl Into<String>, range: TextRange) {
        self.out.report(ParseError::InvalidSyntax {
            message: message.into(),
            range,
        });
    }

    pub(crate) fn error_here(&mut self, message: impl Into<String>) {
        let range = self.cur.error_range();
        self.error(message, range);
    }

    pub(crate) fn removed(&mut self, message: impl Into<String>, range: TextRange) {
        self.out.report(ParseError::RemovedFeature {
            message: message.into(),
            range,
        });
    }

    pub(crate) fn expect<K: TokenType>(&mut self) -> Result<Token<K>, Missing> {
        self.cur
            .eat::<K>()
            .ok_or_else(|| self.missing(found_name(K::KIND)))
    }

    pub(crate) fn expect_in<S: TokenSet>(&mut self, expected: &str) -> Result<Token<S>, Missing> {
        self.cur.eat_in::<S>().ok_or_else(|| self.missing(expected))
    }

    pub(crate) fn expect_as<K: TokenType>(&mut self, expected: &str) -> Result<Token<K>, Missing> {
        self.cur.eat::<K>().ok_or_else(|| self.missing(expected))
    }

    pub(crate) fn missing(&mut self, expected: impl Into<String>) -> Missing {
        let error = self.unexpected_error(expected);
        self.out.missing(error)
    }

    pub(crate) fn enter_nesting(&mut self, what: &str) -> Result<(), Missing> {
        match self.nesting_exceeded(what) {
            Some(error) => {
                let missing = self.out.missing(error);
                self.cur.skip_group();
                Err(missing)
            }
            None => Ok(()),
        }
    }

    pub(crate) fn enter_nesting_in_list(&mut self, what: &str) -> Result<(), Id<Bogus>> {
        match self.nesting_exceeded(what) {
            Some(error) => {
                let mark = self.cur.mark();
                self.cur.skip_group();
                Err(self.bogus_since(mark, error))
            }
            None => Ok(()),
        }
    }

    fn nesting_exceeded(&mut self, what: &str) -> Option<ParseError> {
        if self.depth >= MAX_NESTING {
            return Some(ParseError::InvalidSyntax {
                message: format!("{what} nested more than {MAX_NESTING} levels deep"),
                range: self.cur.error_range(),
            });
        }
        self.depth += 1;
        None
    }

    pub(crate) fn leave_nesting(&mut self) {
        self.depth -= 1;
    }

    pub(crate) fn missing_because(
        &mut self,
        message: impl Into<String>,
        range: TextRange,
    ) -> Missing {
        self.out.missing(ParseError::InvalidSyntax {
            message: message.into(),
            range,
        })
    }

    pub(crate) fn bogus_one(&mut self, expected: impl Into<String>) -> Id<Bogus> {
        let error = self.unexpected_error(expected);
        let mark = self.cur.mark();
        self.cur.skip();
        let tokens = self.cur.range_from(mark);
        self.out.bogus(tokens, error)
    }

    pub(crate) fn bogus_since(&mut self, mark: Mark, error: ParseError) -> Id<Bogus> {
        let tokens = self.cur.range_from(mark);
        self.out.bogus(tokens, error)
    }

    pub(crate) fn bogus_tokens(&mut self, tokens: TokenRange, error: ParseError) -> Id<Bogus> {
        debug_assert!(tokens.end() <= self.cur.end(), "`tokens` were consumed");
        self.out.bogus(tokens, error)
    }

    pub(crate) fn attempt<T, E>(
        &mut self,
        f: impl FnOnce(&mut Parser<'t, '_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let cur = self.cur;
        let depth = self.depth;
        let (cur, result) = self.out.speculate(
            |out| {
                let mut child = Parser { cur, out, depth };
                let result = f(&mut child);
                (child.cur, result)
            },
            |(_, result)| result.is_ok(),
        );
        self.cur = cur;
        result
    }

    pub(crate) fn discard(&mut self, f: impl FnOnce(&mut Parser<'t, '_>)) {
        let _discarded: Result<(), ()> = self.attempt(|p| {
            f(p);
            Err(())
        });
    }

    pub(crate) fn probe<R>(&mut self, f: impl FnOnce(&mut Parser<'t, '_>) -> R) -> R {
        let cur = self.cur;
        let depth = self.depth;
        let (cur, result) = self.out.probe(|out| {
            let mut child = Parser { cur, out, depth };
            let result = f(&mut child);
            (child.cur, result)
        });
        self.cur = cur;
        result
    }

    pub(crate) fn sep1_list<T, S: TokenType>(
        &mut self,
        first: T,
        mut item: impl FnMut(&mut Self) -> Option<T>,
    ) -> Sep1<T, S>
    where
        Arenas: HasPool<SepItem<T, S>>,
        SepItem<T, S>: PoolItem,
    {
        let mut items = vec![SepItem {
            item: first,
            sep: None,
        }];
        while let Some(sep) = self.cur.eat::<S>() {
            if let Some(last) = items.last_mut() {
                last.sep = Some(sep);
            }
            match item(self) {
                Some(next) => items.push(SepItem {
                    item: next,
                    sep: None,
                }),
                None => break,
            }
        }
        let mut rest = items.into_iter();
        let first = rest
            .next()
            .unwrap_or_else(|| unreachable!("started with one item"));
        self.out.alloc_list1(first, rest.collect())
    }

    pub(crate) fn sep_list<T, S: TokenType>(
        &mut self,
        close: TokenKind,
        mut item: impl FnMut(&mut Self) -> Option<T>,
    ) -> Sep<T, S>
    where
        Arenas: HasPool<SepItem<T, S>>,
        SepItem<T, S>: PoolItem,
    {
        let mut items = Vec::new();
        if !self.cur.at(close) {
            loop {
                let parsed = item(self);
                if parsed.is_none() {
                    let angles_nest = close == TokenKind::Greater;
                    self.cur
                        .skip_until_in(KindSet::new(&[close, S::KIND]), angles_nest);
                }
                let sep = self.cur.eat::<S>();
                let more = sep.is_some() && !self.cur.at(close) && !self.cur.at_end();
                if let Some(item) = parsed {
                    items.push(SepItem { item, sep });
                }
                if !more {
                    break;
                }
            }
        }
        self.out.alloc_list(items)
    }

    pub(crate) fn members<T>(
        &mut self,
        close: TokenKind,
        boundary: KindSet,
        resume: KindSet,
        mut member: impl FnMut(&mut Self) -> Option<(T, Option<&'static str>)>,
    ) -> Vec<T> {
        let mut items = Vec::new();
        while !self.cur.at(close) && !self.cur.at_end() && !self.cur.at_set(boundary) {
            let before = self.cur.pos();
            match member(self) {
                Some((item, None)) => {
                    items.push(item);
                    continue;
                }
                Some((item, Some(missing_sep))) => {
                    items.push(item);
                    if self.cur.at(close) || self.cur.at_end() || self.cur.at_set(boundary) {
                        break;
                    }
                    self.unexpected(missing_sep);
                }
                None => {
                    if self.cur.at(close) || self.cur.at_end() || self.cur.at_set(boundary) {
                        break;
                    }
                }
            }
            if !self.cur.at_set(resume) || self.cur.pos() == before {
                self.cur.skip();
            }
        }
        items
    }
}

pub(crate) fn found_name(kind: TokenKind) -> String {
    use TokenKind as K;
    let fixed = match kind {
        K::Word | K::RawString | K::UnclosedRawString | K::ByteString | K::UnclosedByteString => {
            "identifier"
        }
        K::Integer => "integer",
        K::Float => "float",
        K::Bigint => "bigint",
        K::String | K::UnclosedString => "'\"'",
        K::LegacyHashString | K::UnclosedHashString | K::Hash => "'#'",
        K::BacktickStart | K::BacktickEnd => "'`'",
        K::DollarLBrace => "'$'",
        K::Error => "error",
        kind if kind.is_contextual_keyword() => "identifier",
        kind if kind.is_punct() => return format!("'{}'", kind.describe()),
        kind => kind.describe(),
    };
    fixed.to_string()
}
