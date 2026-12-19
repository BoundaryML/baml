use baml_syntax::{
    complete::CompleteTree,
    index::TreeIndex,
    nodes::{self, AnyId},
    token::{Token, TokenIdx, TokenKind, TokenSet},
    tree::{AnyNodeId, Id, NodeKindOf, NodeUnion},
};
use text_size::TextSize;

use crate::{
    FormatOptions,
    comments::{
        CommentKind, Comments, SourceComment,
        docs::{self, After},
    },
    ir::{Doc, Docs, VerbatimPiece, display_width},
};

mod layout;
mod rules;

pub use layout::ListItem;
pub(crate) use rules::{control::diverges, exprs::ends_optional_chain};

#[derive(Debug, Clone, Copy)]
pub struct Formatter<'a> {
    pub docs: Docs<'a>,
    pub tree: &'a CompleteTree<'a>,
    pub index: &'a TreeIndex,
    pub comments: &'a Comments,
    pub indent_width: usize,
    pub heuristics: Heuristics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heuristics {
    pub call_args: u32,
    pub attr_args: u32,
    pub object_fields: u32,
    pub array_elements: u32,
    pub chain: u32,
    pub if_else: u32,
}

impl Heuristics {
    pub fn of(options: FormatOptions) -> Self {
        let share = |percent: u64| {
            let width = u64::try_from(options.line_width).unwrap_or(u64::MAX);
            u32::try_from(width.saturating_mul(percent) / 100).unwrap_or(u32::MAX)
        };
        Self {
            call_args: share(60),
            attr_args: share(70),
            object_fields: share(18),
            array_elements: share(60),
            chain: share(60),
            if_else: share(50),
        }
    }
}

pub(crate) fn split_at_line_break(
    comments: &[SourceComment],
) -> (&[SourceComment], &[SourceComment]) {
    let own_line = comments
        .iter()
        .position(|comment| comment.before.is_line_break())
        .unwrap_or(comments.len());
    comments.split_at(own_line)
}

pub trait FormatNode: NodeKindOf + Sized {
    fn fmt<'a>(id: Id<Self>, f: &Formatter<'a>) -> Doc<'a>;
}

impl<'a> Formatter<'a> {
    pub fn new(
        docs: Docs<'a>,
        tree: &'a CompleteTree<'a>,
        index: &'a TreeIndex,
        comments: &'a Comments,
        options: FormatOptions,
    ) -> Self {
        Self {
            docs,
            tree,
            index,
            comments,
            indent_width: options.indent_width,
            heuristics: Heuristics::of(options),
        }
    }

    pub fn file(&self) -> Doc<'a> {
        self.node(self.tree.root())
    }

    pub fn node<T: FormatNode>(&self, id: Id<T>) -> Doc<'a> {
        self.with_comments(id, T::fmt(id, self))
    }

    pub fn with_comments<T: NodeKindOf>(&self, id: Id<T>, doc: Doc<'a>) -> Doc<'a> {
        let any = AnyNodeId::of(id);
        self.docs.concat([
            docs::leading(self.docs, self.tree, self.comments.leading(any)),
            doc,
            docs::trailing(self.docs, self.tree, self.comments.trailing(any)),
        ])
    }

    pub fn alt(&self, alternative: impl NodeUnion + Copy) -> Doc<'a> {
        self.any(alternative.node_id())
    }

    pub fn token<S: TokenSet>(&self, token: Token<S>) -> Doc<'a> {
        self.token_at(token.idx)
    }

    pub fn token_at(&self, token: TokenIdx) -> Doc<'a> {
        self.spelled(self.tree.token_text(token), token)
    }

    pub fn spelled(&self, text: &'a str, token: TokenIdx) -> Doc<'a> {
        self.docs.concat([
            Doc::LINE_SUFFIX_BOUNDARY,
            self.docs.text(text),
            self.comments_after(token),
        ])
    }

    pub fn comments_after(&self, token: TokenIdx) -> Doc<'a> {
        docs::dangling(
            self.docs,
            self.tree,
            self.dangling_after(token),
            After::Token,
        )
    }

    pub fn comments_inside(&self, token: TokenIdx) -> Doc<'a> {
        docs::dangling(
            self.docs,
            self.tree,
            self.dangling_after(token),
            After::Opener { spaced: false },
        )
    }

    pub fn comments_past(&self, comments: impl IntoIterator<Item = SourceComment>) -> Doc<'a> {
        let comments: Vec<SourceComment> = comments.into_iter().collect();
        docs::closing(self.docs, self.tree, &comments)
    }

    pub fn opener_comment_ended_line(&self, token: TokenIdx) -> bool {
        self.dangling_after(token).last().is_some_and(|comment| {
            comment.kind == CommentKind::Block && comment.after.is_line_break()
        })
    }

    pub fn line_after_opener(&self, token: TokenIdx) -> Doc<'a> {
        if self.opener_comment_ended_line(token) {
            Doc::SOFT_LINE_OR_SPACE
        } else {
            Doc::SOFT_LINE
        }
    }

    pub fn space_after_opener(&self, token: TokenIdx) -> Doc<'a> {
        if self.opener_comment_ended_line(token) {
            Doc::SPACE
        } else {
            Doc::NIL
        }
    }

    pub fn comments_after_opener(&self, token: TokenIdx) -> Doc<'a> {
        docs::dangling(
            self.docs,
            self.tree,
            self.dangling_after(token),
            After::Opener { spaced: true },
        )
    }

    pub fn keyword<S: TokenSet>(&self, token: Token<S>) -> Doc<'a> {
        self.docs.concat([
            Doc::LINE_SUFFIX_BOUNDARY,
            self.docs.text(self.tree.token_text(token.idx)),
            docs::dangling(
                self.docs,
                self.tree,
                self.dangling_after(token.idx),
                After::Keyword,
            ),
        ])
    }

    pub fn leading_of(&self, id: AnyNodeId) -> Doc<'a> {
        docs::leading(self.docs, self.tree, self.comments.leading(id))
    }

    pub fn trailing_of(&self, id: AnyNodeId) -> Doc<'a> {
        docs::trailing(self.docs, self.tree, self.comments.trailing(id))
    }

    pub fn trailing_split(&self, id: AnyNodeId) -> (Doc<'a>, Doc<'a>) {
        let (on_line, own_line) = split_at_line_break(self.comments.trailing(id));
        (
            docs::trailing(self.docs, self.tree, on_line),
            docs::trailing(self.docs, self.tree, own_line),
        )
    }

    pub fn continuation(&self, before: AnyNodeId, doc: Doc<'a>) -> Doc<'a> {
        if self.trailing_of(before).will_break() {
            self.docs.indent(doc)
        } else {
            doc
        }
    }

    pub fn has_comments_inside(&self, id: AnyNodeId) -> bool {
        let tokens = self.tree.tokens();
        self.tree
            .arenas()
            .span(id)
            .iter()
            .any(|token| crate::comments::is_comment(tokens.kind(token)))
    }

    pub fn node_text(&self, id: AnyNodeId) -> &'a str {
        let span = self.tree.arenas().span(id);
        &self.tree.text()[self.tree.tokens().text_range(span)]
    }

    pub fn has_comments_after(&self, token: TokenIdx) -> bool {
        !self.dangling_after(token).is_empty()
    }

    pub fn dangling_after(&self, token: TokenIdx) -> &'a [SourceComment] {
        self.index
            .token_owner(token)
            .map_or(&[][..], |owner| self.comments.dangling_after(owner, token))
    }

    pub fn verbatim<T: NodeKindOf>(&self, id: Id<T>) -> Doc<'a> {
        let tree = self.tree;
        let tokens = tree.tokens();
        let text = tree.text();
        let span = tree.arenas().span(AnyNodeId::of(id));
        if span.is_empty() {
            return Doc::NIL;
        }
        let start = tokens.range(span.start()).start();
        let mut pieces = Vec::new();
        let mut piece_start = start;
        let mut token = span.start();
        while token < span.end() {
            let exact_end = match tokens.kind(token) {
                TokenKind::BacktickStart => Some(self.backtick_end(token)),
                TokenKind::String
                | TokenKind::RawString
                | TokenKind::ByteString
                | TokenKind::LegacyHashString
                | TokenKind::BlockComment
                    if tree.token_text(token).contains('\n') =>
                {
                    Some(TokenIdx(token.0 + 1))
                }
                _ => None,
            };
            let Some(end) = exact_end else {
                token = TokenIdx(token.0 + 1);
                continue;
            };
            let exact = tokens.text_range(baml_syntax::tree::TokenRange::new(token, end));
            pieces.push(VerbatimPiece::Moved(
                &text[piece_start.into()..exact.start().into()],
            ));
            pieces.push(VerbatimPiece::Exact(&text[exact]));
            piece_start = exact.end();
            token = end;
        }
        let end = tokens.text_range(span).end();
        pieces.push(VerbatimPiece::Moved(&text[piece_start.into()..end.into()]));
        let source_indent = pieces
            .iter()
            .filter_map(|piece| match *piece {
                VerbatimPiece::Moved(moved) => Some(moved),
                VerbatimPiece::Exact(_) => None,
            })
            .flat_map(|moved| moved.split('\n').skip(1))
            .filter(|line| !line.trim_start_matches([' ', '\t']).is_empty())
            .map(indent_of)
            .fold(self.line_indent(start), u32::min);
        self.docs.verbatim_pieces(pieces, source_indent)
    }

    fn line_indent(&self, offset: TextSize) -> u32 {
        let text = self.tree.text();
        let line_start = text[..offset.into()].rfind('\n').map_or(0, |i| i + 1);
        indent_of(&text[line_start..])
    }

    fn backtick_end(&self, start: TokenIdx) -> TokenIdx {
        let template = self
            .index
            .token_owner(start)
            .unwrap_or_else(|| unreachable!("a template owns its opening backticks"));
        self.tree.arenas().span(template).end()
    }
}

fn indent_of(line: &str) -> u32 {
    display_width(&line[..line.len() - line.trim_start_matches([' ', '\t']).len()])
}

macro_rules! dispatch {
    ($($node:ident),* $(,)?) => {
        impl<'a> Formatter<'a> {
            pub fn any(&self, id: AnyNodeId) -> Doc<'a> {
                match id.typed() {
                    $(AnyId::$node(id) => self.node::<nodes::$node>(id),)*
                }
            }

            pub fn bare(&self, id: AnyNodeId) -> Doc<'a> {
                match id.typed() {
                    $(AnyId::$node(id) => <nodes::$node as FormatNode>::fmt(id, self),)*
                }
            }
        }
    };
}
baml_syntax::for_each_node_type!(dispatch);
