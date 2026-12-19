use std::num::NonZeroU32;

use baml_syntax::{
    index::TreeIndex,
    nodes::{FileTree, UnaryExpr},
    token::{KindSet, TokenIdx, TokenKind, Tokens},
    tree::AnyNodeId,
};

pub mod docs;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommentKind {
    Line,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gap {
    Edge,
    Inline,
    Lines(NonZeroU32),
}

impl Gap {
    fn of_newlines(newlines: u32) -> Self {
        NonZeroU32::new(newlines).map_or(Self::Inline, Self::Lines)
    }

    pub fn is_line_break(self) -> bool {
        match self {
            Self::Edge | Self::Lines(_) => true,
            Self::Inline => false,
        }
    }

    pub fn has_blank_line(self) -> bool {
        match self {
            Self::Lines(newlines) => newlines.get() >= 2,
            Self::Edge | Self::Inline => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Placement {
    OwnLine,
    EndOfLine,
    SameLine,
}

impl Placement {
    fn of(break_before: bool, break_after: bool) -> Self {
        match (break_before, break_after) {
            (true, _) => Self::OwnLine,
            (false, true) => Self::EndOfLine,
            (false, false) => Self::SameLine,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Position {
    Leading,
    Dangling { after: Option<TokenIdx> },
    Trailing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceComment {
    pub token: TokenIdx,
    pub kind: CommentKind,
    pub placement: Placement,
    pub before: Gap,
    pub after: Gap,
    pub node: AnyNodeId,
    pub position: Position,
}

impl SourceComment {
    pub fn text(self, tree: &FileTree) -> &str {
        tree.token_text(self.token).trim_end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comments {
    comments: Box<[SourceComment]>,
}

impl Comments {
    pub fn from_tree(tree: &FileTree, index: &TreeIndex) -> Self {
        debug_assert!(index.is_for(tree), "an index is read against its own tree");
        let mut comments = Sweep::new(tree, index).comments();
        comments.sort_by_key(|comment| (comment.node, comment.position, comment.token));
        Self {
            comments: comments.into_boxed_slice(),
        }
    }

    pub fn all(&self) -> &[SourceComment] {
        &self.comments
    }

    pub fn of(&self, node: AnyNodeId) -> &[SourceComment] {
        let start = self.comments.partition_point(|c| c.node < node);
        let end = start + self.comments[start..].partition_point(|c| c.node == node);
        &self.comments[start..end]
    }

    pub fn leading(&self, node: AnyNodeId) -> &[SourceComment] {
        let of = self.of(node);
        &of[..of.partition_point(|c| c.position == Position::Leading)]
    }

    pub fn dangling(&self, node: AnyNodeId) -> &[SourceComment] {
        let of = self.of(node);
        let start = of.partition_point(|c| c.position == Position::Leading);
        let end = of.partition_point(|c| c.position != Position::Trailing);
        &of[start..end]
    }

    pub fn dangling_after(&self, node: AnyNodeId, token: TokenIdx) -> &[SourceComment] {
        let position = Position::Dangling { after: Some(token) };
        let of = self.of(node);
        let start = of.partition_point(|c| c.position < position);
        let end = start + of[start..].partition_point(|c| c.position == position);
        &of[start..end]
    }

    pub fn trailing(&self, node: AnyNodeId) -> &[SourceComment] {
        let of = self.of(node);
        &of[of.partition_point(|c| c.position != Position::Trailing)..]
    }

    pub fn gap_before_node(&self, tree: &FileTree, node: AnyNodeId) -> Gap {
        self.leading(node).first().map_or_else(
            || gap_before(tree.tokens(), tree.arenas().span(node).start()),
            |first| first.before,
        )
    }
}

pub fn is_comment(kind: TokenKind) -> bool {
    comment_kind(kind).is_some()
}

fn comment_kind(kind: TokenKind) -> Option<CommentKind> {
    match kind {
        TokenKind::LineComment => Some(CommentKind::Line),
        TokenKind::BlockComment | TokenKind::UnclosedBlockComment => Some(CommentKind::Block),
        TokenKind::Whitespace | TokenKind::Newline => None,
        kind => {
            debug_assert!(
                !kind.is_trivia(),
                "{kind:?} is trivia the formatter does not place"
            );
            None
        }
    }
}

pub fn gap_before(tokens: &Tokens, token: TokenIdx) -> Gap {
    let mut newlines = 0;
    for earlier in (0..token.0).rev().map(TokenIdx) {
        match tokens.kind(earlier) {
            TokenKind::Whitespace => {}
            TokenKind::Newline => newlines += 1,
            _ => return Gap::of_newlines(newlines),
        }
    }
    Gap::Edge
}

pub fn gap_after(tokens: &Tokens, token: TokenIdx) -> Gap {
    let mut newlines = 0;
    for later in (token.0 + 1..len(tokens)).map(TokenIdx) {
        match tokens.kind(later) {
            TokenKind::Whitespace => {}
            TokenKind::Newline => newlines += 1,
            _ => return Gap::of_newlines(newlines),
        }
    }
    Gap::Edge
}

fn len(tokens: &Tokens) -> u32 {
    u32::try_from(tokens.len()).unwrap_or_else(|_| unreachable!("a file never has 2^32 tokens"))
}

const SEPARATORS: KindSet =
    KindSet::new(&[TokenKind::Comma, TokenKind::Semicolon, TokenKind::Pipe]);

const TUCKED: KindSet = KindSet::new(&[TokenKind::Comma, TokenKind::Semicolon]);

#[derive(Debug, Clone, Copy)]
struct Owned {
    token: TokenIdx,
    owner: AnyNodeId,
}

#[derive(Debug, Clone, Copy)]
struct Found {
    token: TokenIdx,
    kind: CommentKind,
    prev: Option<Owned>,
    next: Option<Owned>,
}

struct Sweep<'t> {
    tree: &'t FileTree,
    index: &'t TreeIndex,
    newlines: Vec<u32>,
}

impl<'t> Sweep<'t> {
    fn new(tree: &'t FileTree, index: &'t TreeIndex) -> Self {
        let tokens = tree.tokens();
        let mut newlines = Vec::with_capacity(tokens.len() + 1);
        newlines.push(0);
        for token in tokens.iter() {
            let count =
                newlines[token.index()] + u32::from(tokens.kind(token) == TokenKind::Newline);
            newlines.push(count);
        }
        Self {
            tree,
            index,
            newlines,
        }
    }

    fn owned(&self, token: TokenIdx) -> Option<Owned> {
        self.index
            .token_owner(token)
            .map(|owner| Owned { token, owner })
    }

    fn newlines_between(&self, a: TokenIdx, b: TokenIdx) -> u32 {
        self.newlines[b.index()] - self.newlines[a.index() + 1]
    }

    fn comments(&self) -> Vec<SourceComment> {
        let tokens = self.tree.tokens();
        let mut found = Vec::new();
        let mut prev = None;
        for token in tokens.iter() {
            match (comment_kind(tokens.kind(token)), self.owned(token)) {
                (Some(kind), None) => found.push(Found {
                    token,
                    kind,
                    prev,
                    next: None,
                }),
                (_, Some(owned)) => prev = Some(owned),
                (None, None) => {}
            }
        }
        let mut next: Option<Owned> = None;
        let mut scanned_to = len(tokens);
        for comment in found.iter_mut().rev() {
            for token in (comment.token.0 + 1..scanned_to).rev().map(TokenIdx) {
                if let Some(owned) = self.owned(token) {
                    next = Some(owned);
                }
            }
            scanned_to = comment.token.0 + 1;
            comment.next = next;
        }
        found
            .into_iter()
            .map(|comment| self.attach(comment))
            .collect()
    }

    fn attach(&self, comment: Found) -> SourceComment {
        let tokens = self.tree.tokens();
        let Found {
            token,
            kind,
            prev,
            next,
        } = comment;
        let enclosing = match (prev, next) {
            (Some(prev), Some(next)) => self.index.common_ancestor(prev.owner, next.owner),
            (None, _) | (_, None) => self.tree.root_id(),
        };
        let child = |owned: Owned| {
            (owned.owner != enclosing).then(|| self.child_of(enclosing, owned.owner))
        };
        let preceding = prev.and_then(child);
        let following = next.and_then(child);
        let after_separator = prev
            .filter(|prev| SEPARATORS.contains(tokens.kind(prev.token)))
            .map(|separator| {
                (
                    separator.owner,
                    Position::Dangling {
                        after: Some(separator.token),
                    },
                )
            });
        let before_separator = || {
            prev.filter(|prev| {
                prev.owner == enclosing && SEPARATORS.contains(tokens.kind(prev.token))
            })
            .and_then(|separator| self.owned_before(separator.token))
            .and_then(child)
        };
        let placement = Placement::of(
            prev.is_none_or(|prev| self.newlines_between(prev.token, token) > 0),
            next.is_none_or(|next| self.newlines_between(token, next.token) > 0),
        );
        let terminator = (placement != Placement::SameLine)
            .then(|| {
                next.filter(|next| {
                    let separator = tokens.kind(next.token);
                    let tucks_in = placement == Placement::EndOfLine
                        && kind == CommentKind::Line
                        && TUCKED.contains(separator);
                    next.owner == enclosing
                        && SEPARATORS.contains(separator)
                        && (TokenIdx(next.token.0 + 1) == self.tree.arenas().span(enclosing).end()
                            || tucks_in)
                })
            })
            .flatten();
        let before_tucked = (placement == Placement::OwnLine)
            .then(|| {
                next.filter(|next| {
                    next.owner == enclosing && TUCKED.contains(tokens.kind(next.token))
                })
            })
            .flatten();
        let dangling = (
            enclosing,
            Position::Dangling {
                after: prev.map(|prev| prev.token),
            },
        );
        let after_prefix_operator = prev.is_some_and(|prev| prev.owner == enclosing)
            && following.is_some()
            && enclosing.cast::<UnaryExpr>().is_some();
        let (node, position) = if after_prefix_operator {
            (enclosing, Position::Leading)
        } else if let Some(separator) = terminator.or(before_tucked) {
            (
                enclosing,
                Position::Dangling {
                    after: Some(separator.token),
                },
            )
        } else {
            match placement {
                Placement::OwnLine => match (following, after_separator, preceding) {
                    (Some(following), _, _) => (following, Position::Leading),
                    (None, Some(after_separator), _) => after_separator,
                    (None, None, Some(preceding)) => (preceding, Position::Trailing),
                    (None, None, None) => dangling,
                },
                Placement::EndOfLine => match (after_separator, preceding) {
                    (Some(after_separator), _) => after_separator,
                    (None, Some(preceding)) => (preceding, Position::Trailing),
                    (None, None) => dangling,
                },
                Placement::SameLine => match (after_separator, preceding, following) {
                    (Some(after_separator), _, _) => after_separator,
                    (None, Some(preceding), _) => (preceding, Position::Trailing),
                    (None, None, Some(following)) => (following, Position::Leading),
                    (None, None, None) => match before_separator() {
                        Some(preceding) => (preceding, Position::Trailing),
                        None => dangling,
                    },
                },
            }
        };
        SourceComment {
            token,
            kind,
            placement,
            before: gap_before(tokens, token),
            after: gap_after(tokens, token),
            node,
            position,
        }
    }

    fn owned_before(&self, token: TokenIdx) -> Option<Owned> {
        (0..token.0)
            .rev()
            .map(TokenIdx)
            .find_map(|earlier| self.owned(earlier))
    }

    fn child_of(&self, enclosing: AnyNodeId, descendant: AnyNodeId) -> AnyNodeId {
        self.index
            .ancestors(descendant)
            .find(|&node| self.index.parent(node) == Some(enclosing))
            .unwrap_or_else(|| unreachable!("`descendant` lies under `enclosing`"))
    }
}
