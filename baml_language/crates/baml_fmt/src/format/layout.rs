use baml_syntax::{
    Token,
    nodes::{AnyDoc, AnyId, AnyStmt, Block},
    token::{Token, TokenIdx, TokenSet, punct},
    tree::{AnyNodeId, Id, List, NodeUnion, SepItem},
};

use super::{
    Formatter,
    rules::control::{diverges, statement},
};
use crate::{
    comments::{CommentKind, SourceComment, gap_before},
    ir::{Doc, Docs, GroupId},
};

#[derive(Debug, Clone, Copy)]
pub struct ListItem<'a> {
    pub doc: Doc<'a>,
    pub comma: Option<TokenIdx>,
    pub blank_before: bool,
}

pub(super) fn braced(id: AnyNodeId) -> bool {
    matches!(
        id.typed(),
        AnyId::Block(_)
            | AnyId::IfExpr(_)
            | AnyId::IfLetExpr(_)
            | AnyId::MatchExpr(_)
            | AnyId::CatchExpr(_)
            | AnyId::LambdaExpr(_)
            | AnyId::SpawnExpr(_)
    )
}

pub(super) fn multi_line_before_last<'a>(docs: &[Doc<'a>]) -> Doc<'a> {
    match docs.split_last() {
        Some((_, init)) if init.iter().any(|doc| doc.spans_lines()) => Doc::EXPAND_PARENT,
        _ => Doc::NIL,
    }
}

fn within<'a>(d: Docs<'a>, doc: Doc<'a>, max_width: Option<u32>) -> Doc<'a> {
    match max_width {
        Some(max_width) => d.limited(doc, max_width),
        None => doc,
    }
}

fn multi_line_item_before_last<'a>(items: &[ListItem<'a>]) -> Doc<'a> {
    match items.split_last() {
        Some((_, init)) if init.iter().any(|item| item.doc.spans_lines()) => Doc::EXPAND_PARENT,
        _ => Doc::NIL,
    }
}

impl<'a> Formatter<'a> {
    pub fn line_before(&self, node: AnyNodeId) -> Doc<'a> {
        if self
            .comments
            .gap_before_node(self.tree, node)
            .has_blank_line()
        {
            Doc::EMPTY_LINE
        } else {
            Doc::HARD_LINE
        }
    }

    pub fn line_before_token(&self, token: TokenIdx) -> Doc<'a> {
        if gap_before(self.tree.tokens(), token).has_blank_line() {
            Doc::EMPTY_LINE
        } else {
            Doc::HARD_LINE
        }
    }

    pub fn docs(&self, docs: List<AnyDoc>, first: TokenIdx) -> Doc<'a> {
        let docs = self.tree.list(docs);
        let d = self.docs;
        d.concat(docs.iter().enumerate().map(|(i, &doc)| {
            let line_after = match docs.get(i + 1) {
                Some(next) => self.line_before(next.node_id()),
                None => self.line_before_token(first),
            };
            d.concat([self.alt(doc), line_after])
        }))
    }

    pub fn body(
        &self,
        node: AnyNodeId,
        l: Token!["{"],
        members: &[impl NodeUnion + Copy],
        r: Token!["}"],
    ) -> Doc<'a> {
        let items: Vec<AnyNodeId> = members.iter().map(NodeUnion::node_id).collect();
        self.braced(node, l, &items, r, false)
    }

    pub fn braced(
        &self,
        node: AnyNodeId,
        l: Token!["{"],
        items: &[AnyNodeId],
        r: Token!["}"],
        flat: bool,
    ) -> Doc<'a> {
        let items: Vec<(AnyNodeId, Doc<'a>)> = items.iter().map(|&id| (id, self.any(id))).collect();
        let doc = self.braced_items(node, l, &items, r, flat);
        if flat { self.docs.group(doc) } else { doc }
    }

    pub fn braced_items(
        &self,
        node: AnyNodeId,
        l: Token!["{"],
        items: &[(AnyNodeId, Doc<'a>)],
        r: Token!["}"],
        flat: bool,
    ) -> Doc<'a> {
        let d = self.docs;
        let open_comments = self.comments.dangling_after(node, l.idx);
        if items.is_empty() {
            if open_comments.is_empty() {
                return d.concat([Doc::LINE_SUFFIX_BOUNDARY, d.text("{"), self.token(r)]);
            }
            let comments = self.comments_after_opener(l.idx);
            let close = if comments.will_break() {
                Doc::HARD_LINE
            } else {
                Doc::SPACE
            };
            return d.concat([
                Doc::LINE_SUFFIX_BOUNDARY,
                d.text("{"),
                d.indent(comments),
                close,
                self.token(r),
            ]);
        }
        let flat = flat && items.len() == 1 && open_comments.is_empty();
        let edge = if flat {
            Doc::SOFT_LINE_OR_SPACE
        } else {
            Doc::HARD_LINE
        };
        let inside = items.iter().enumerate().map(|(i, &(id, doc))| {
            let line = if i == 0 { edge } else { self.line_before(id) };
            d.concat([line, d.scope(doc)])
        });
        let doc = d.concat([
            Doc::LINE_SUFFIX_BOUNDARY,
            d.text("{"),
            d.indent(d.concat(std::iter::once(self.comments_after_opener(l.idx)).chain(inside))),
            edge,
            self.token(r),
        ]);
        if flat { doc } else { d.group(doc) }
    }

    pub fn expanded_block(&self, id: Id<Block>) -> Doc<'a> {
        self.with_comments(id, self.block(id, false))
    }

    pub fn block_forms(&self, id: Id<Block>) -> (Doc<'a>, Doc<'a>) {
        let node = self.tree.get(id);
        let items = self.block_items(id);
        let any = AnyNodeId::of(id);
        let r = self.tree.present(node.r);
        let flat = self.braced_items(any, node.l, &items, r, self.tail_only(id));
        let flat = if self.tail_only(id) {
            self.docs.group(flat)
        } else {
            flat
        };
        (
            self.with_comments(id, flat),
            self.with_comments(id, self.braced_items(any, node.l, &items, r, false)),
        )
    }

    pub fn tail_only(&self, id: Id<Block>) -> bool {
        let node = self.tree.get(id);
        self.tree.list(node.stmts).is_empty() && node.tail.is_some_and(|tail| !diverges(tail))
    }

    pub fn block(&self, id: Id<Block>, flat: bool) -> Doc<'a> {
        let doc = self.block_parts(id, flat);
        if flat { self.docs.group(doc) } else { doc }
    }

    pub fn block_parts(&self, id: Id<Block>, flat: bool) -> Doc<'a> {
        let node = self.tree.get(id);
        self.braced_items(
            AnyNodeId::of(id),
            node.l,
            &self.block_items(id),
            self.tree.present(node.r),
            flat,
        )
    }

    fn block_items(&self, id: Id<Block>) -> Vec<(AnyNodeId, Doc<'a>)> {
        let node = self.tree.get(id);
        let mut items: Vec<(AnyNodeId, Doc<'a>)> = Vec::new();
        for &stmt in self.tree.list(node.stmts) {
            let doc = self.alt(stmt);
            match (stmt, items.last_mut()) {
                (AnyStmt::Empty(_), Some(previous)) => {
                    previous.1 = self.docs.concat([previous.1, doc]);
                }
                (AnyStmt::Empty(_), None) if self.comments.of(stmt.node_id()).is_empty() => {}
                _ => items.push((stmt.node_id(), doc)),
            }
        }
        items.extend(node.tail.map(|tail| {
            let doc = if diverges(tail) {
                self.docs
                    .concat([statement(self, tail), self.docs.text(";")])
            } else {
                statement(self, tail)
            };
            (tail.node_id(), doc)
        }));
        items
    }

    pub fn assigned(
        &self,
        op: impl IntoIterator<Item = TokenIdx>,
        rhs: impl NodeUnion + Copy,
    ) -> Doc<'a> {
        let id = rhs.node_id();
        self.assigned_doc(op, id, self.any(id))
    }

    pub fn assigned_doc(
        &self,
        op: impl IntoIterator<Item = TokenIdx>,
        id: AnyNodeId,
        doc: Doc<'a>,
    ) -> Doc<'a> {
        let d = self.docs;
        let same_line = d.concat([Doc::SPACE, doc]);
        if self.comments_between(op, id) {
            return d.indent(same_line);
        }
        let next_line = d.indent(d.concat([Doc::HARD_LINE, doc]));
        if braced(id) || doc.will_break() {
            return d.layouts([same_line.broken(), next_line.into()]);
        }
        d.best_fitting([same_line.into(), next_line.all_lines(), same_line.into()])
    }

    pub fn after_operator(
        &self,
        op: impl IntoIterator<Item = TokenIdx>,
        rhs: impl NodeUnion + Copy,
    ) -> Doc<'a> {
        let d = self.docs;
        let id = rhs.node_id();
        let same_line = d.concat([Doc::SPACE, self.any(id)]);
        if self.comments_between(op, id) {
            d.indent(same_line)
        } else {
            same_line
        }
    }

    pub fn comments_between(&self, op: impl IntoIterator<Item = TokenIdx>, id: AnyNodeId) -> bool {
        let ends_line = |comment: &SourceComment| {
            comment.kind == CommentKind::Line
                || comment.before.is_line_break()
                || comment.after.is_line_break()
        };
        op.into_iter()
            .any(|token| self.dangling_after(token).iter().any(ends_line))
            || self.comments.leading(id).iter().any(ends_line)
    }

    pub fn body_after(
        &self,
        header: Option<GroupId<'a>>,
        flat: Doc<'a>,
        broken: Doc<'a>,
    ) -> Doc<'a> {
        header.map_or(flat, |group| self.docs.if_group_breaks(group, broken, flat))
    }

    pub fn delimited<L: TokenSet, R: TokenSet, T: Copy>(
        &self,
        l: Token<L>,
        items: &[SepItem<T, punct::Comma>],
        r: Token<R>,
        max_width: Option<u32>,
        node: impl Fn(T) -> AnyNodeId,
        item: impl Fn(T) -> Doc<'a>,
    ) -> Doc<'a> {
        self.docs
            .group(self.delimited_parts(l, items, r, max_width, node, item))
    }

    pub fn tuple<L: TokenSet, R: TokenSet, T: Copy>(
        &self,
        l: Token<L>,
        items: &[SepItem<T, punct::Comma>],
        r: Token<R>,
        node: impl Fn(T) -> AnyNodeId,
        item: impl Fn(T) -> Doc<'a>,
    ) -> Doc<'a> {
        let d = self.docs;
        let max_width = self.heuristics.call_args;
        if let [only] = items {
            return d.group(d.concat([
                d.text(self.tree.token_text(l.idx)),
                d.indent(d.limited(
                    d.concat([
                        self.comments_inside(l.idx),
                        self.line_after_opener(l.idx),
                        item(only.item),
                        self.separator(only.sep, ","),
                    ]),
                    max_width,
                )),
                Doc::SOFT_LINE,
                self.token(r),
            ]));
        }
        self.delimited(l, items, r, Some(max_width), node, item)
    }

    pub fn delimited_parts<L: TokenSet, R: TokenSet, T: Copy>(
        &self,
        l: Token<L>,
        items: &[SepItem<T, punct::Comma>],
        r: Token<R>,
        max_width: Option<u32>,
        node: impl Fn(T) -> AnyNodeId,
        item: impl Fn(T) -> Doc<'a>,
    ) -> Doc<'a> {
        let items: Vec<ListItem<'a>> = items
            .iter()
            .enumerate()
            .map(|(i, &SepItem { item: it, sep })| ListItem {
                doc: item(it),
                comma: sep.map(|comma| comma.idx),
                blank_before: i > 0
                    && self
                        .comments
                        .gap_before_node(self.tree, node(it))
                        .has_blank_line(),
            })
            .collect();
        self.delimited_items(l.idx, &items, r, max_width)
    }

    pub fn delimited_items<R: TokenSet>(
        &self,
        l: TokenIdx,
        items: &[ListItem<'a>],
        r: Token<R>,
        max_width: Option<u32>,
    ) -> Doc<'a> {
        let d = self.docs;
        if items.is_empty() && !self.has_comments_after(l) {
            return d.concat([d.text(self.tree.token_text(l)), self.token(r)]);
        }
        let last = items.len().checked_sub(1);
        let inside = items.iter().enumerate().map(|(i, item)| {
            let separator = match (item.comma, Some(i) == last) {
                (Some(comma), false) => self.separator_at(Some(comma), ","),
                (None, false) => d.text(","),
                (Some(comma), true) => d.concat([
                    d.if_break(d.text(","), Doc::NIL),
                    self.comments_after(comma),
                ]),
                (None, true) => d.if_break(d.text(","), Doc::NIL),
            };
            let line = if i == 0 {
                self.line_after_opener(l)
            } else if item.blank_before {
                Doc::EMPTY_LINE
            } else {
                Doc::SOFT_LINE_OR_SPACE
            };
            d.concat([line, d.scope(d.concat([item.doc, separator]))])
        });
        let inside = d.concat(std::iter::once(self.comments_inside(l)).chain(inside));
        d.concat([
            multi_line_item_before_last(items),
            d.text(self.tree.token_text(l)),
            d.indent(within(d, inside, max_width)),
            Doc::SOFT_LINE,
            self.token(r),
        ])
    }

    pub fn list_parts(
        &self,
        node: AnyNodeId,
        l: TokenIdx,
        items: &[ListItem<'a>],
        r: TokenIdx,
        padded: bool,
        max_width: u32,
    ) -> Doc<'a> {
        let d = self.docs;
        let open_comments = if padded {
            self.comments_after_opener(l)
        } else {
            self.comments_inside(l)
        };
        let open = d.concat([Doc::LINE_SUFFIX_BOUNDARY, d.text(self.tree.token_text(l))]);
        let close = d.concat([d.text(self.tree.token_text(r)), self.comments_after(r)]);
        if items.is_empty() && self.comments.dangling_after(node, l).is_empty() {
            return d.concat([open, close]);
        }
        let edge = if padded {
            Doc::SOFT_LINE_OR_SPACE
        } else {
            Doc::SOFT_LINE
        };
        let last = items.len().checked_sub(1);
        let inside = items.iter().enumerate().map(|(i, item)| {
            let separator = match (item.comma, Some(i) == last) {
                (Some(comma), false) => d.concat([d.text(","), self.comments_after(comma)]),
                (None, false) => d.text(","),
                (Some(comma), true) => d.concat([
                    d.if_break(d.text(","), Doc::NIL),
                    self.comments_after(comma),
                ]),
                (None, true) => d.if_break(d.text(","), Doc::NIL),
            };
            let line = if i == 0 {
                Doc::NIL
            } else if item.blank_before {
                Doc::EMPTY_LINE
            } else {
                Doc::SOFT_LINE_OR_SPACE
            };
            d.concat([line, d.scope(d.concat([item.doc, separator]))])
        });
        let first_edge = if items.is_empty() {
            Doc::NIL
        } else if padded {
            edge
        } else {
            self.line_after_opener(l)
        };
        d.concat([
            multi_line_item_before_last(items),
            open,
            d.indent(d.concat([
                open_comments,
                first_edge,
                d.limited(d.concat(inside), max_width),
            ])),
            edge,
            close,
        ])
    }

    pub fn list_item(&self, node: AnyNodeId, comma: Option<TokenIdx>, first: bool) -> ListItem<'a> {
        ListItem {
            doc: self.any(node),
            comma,
            blank_before: !first
                && self
                    .comments
                    .gap_before_node(self.tree, node)
                    .has_blank_line(),
        }
    }

    pub fn separated<T: Copy>(
        &self,
        items: &[SepItem<T, punct::Comma>],
        tail: Doc<'a>,
        item: impl Fn(T) -> Doc<'a>,
    ) -> (Doc<'a>, GroupId<'a>) {
        let d = self.docs;
        let last = items.len().checked_sub(1);
        let docs: Vec<Doc<'a>> = items.iter().map(|it| item(it.item)).collect();
        let parts =
            items
                .iter()
                .zip(&docs)
                .enumerate()
                .flat_map(|(i, (&SepItem { sep, .. }, &doc))| {
                    let separator = match (sep, Some(i) == last) {
                        (Some(comma), false) => self.separator(Some(comma), ","),
                        (None, false) => d.text(","),
                        (Some(comma), true) => d.concat([
                            d.if_break(d.text(","), Doc::NIL),
                            self.comments_after(comma.idx),
                        ]),
                        (None, true) => d.if_break(d.text(","), Doc::NIL),
                    };
                    [Doc::SOFT_LINE_OR_SPACE, doc, separator]
                });
        d.group_with_id(d.concat([
            multi_line_before_last(&docs),
            d.indent(d.concat(parts.chain([tail]))),
        ]))
    }

    pub fn separator<S: TokenSet>(&self, written: Option<Token<S>>, text: &'a str) -> Doc<'a> {
        self.separator_at(written.map(|token| token.idx), text)
    }

    pub fn separator_at(&self, written: Option<TokenIdx>, text: &'a str) -> Doc<'a> {
        let d = self.docs;
        match written {
            Some(token) => d.concat([d.text(text), self.comments_after(token)]),
            None => d.text(text),
        }
    }

    pub fn punct<S: TokenSet>(&self, written: Option<Token<S>>, text: &'a str) -> Doc<'a> {
        match written {
            Some(token) => self.token(token),
            None => self.docs.text(text),
        }
    }
}
