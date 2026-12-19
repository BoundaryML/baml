use baml_syntax::nodes::FileTree;

use super::{CommentKind, Gap, SourceComment};
use crate::ir::{Doc, Docs};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    Opener { spaced: bool },
    Token,
    Keyword,
}

pub fn leading<'a>(d: Docs<'a>, tree: &'a FileTree, comments: &[SourceComment]) -> Doc<'a> {
    d.concat(comments.iter().map(|&comment| {
        let line_before = if comment.before.is_line_break() {
            Doc::HARD_LINE
        } else {
            Doc::NIL
        };
        d.concat([
            Doc::LINE_SUFFIX_BOUNDARY,
            line_before,
            d.text(comment.text(tree)),
            after(comment.after),
        ])
    }))
}

pub fn trailing<'a>(d: Docs<'a>, tree: &'a FileTree, comments: &[SourceComment]) -> Doc<'a> {
    let mut docs = Vec::new();
    let mut rest = comments;
    while let Some((&first, _)) = rest.split_first() {
        if !first.before.is_line_break() {
            docs.push(match first.kind {
                CommentKind::Block => d.concat([
                    Doc::LINE_SUFFIX_BOUNDARY,
                    Doc::SPACE,
                    d.text(first.text(tree)),
                ]),
                CommentKind::Line => end_of_line(d, first.text(tree)),
            });
            rest = &rest[1..];
            continue;
        }
        let run = rest
            .windows(2)
            .take_while(|pair| {
                pair[0].kind == CommentKind::Block && !pair[1].before.is_line_break()
            })
            .count()
            + 1;
        let last = rest[run - 1];
        docs.push(d.trailing_line(run_text(tree, first, last), first.before.has_blank_line()));
        rest = &rest[run..];
    }
    d.concat(docs)
}

fn run_text(tree: &FileTree, first: SourceComment, last: SourceComment) -> &str {
    let tokens = tree.tokens();
    let start = tokens.range(first.token).start();
    let end = tokens.range(last.token).end();
    tree.text()[usize::from(start)..usize::from(end)].trim_end()
}

pub fn dangling<'a>(
    d: Docs<'a>,
    tree: &'a FileTree,
    comments: &[SourceComment],
    after: After,
) -> Doc<'a> {
    let mut after_line_comment = false;
    let docs: Vec<Doc<'a>> = comments
        .iter()
        .enumerate()
        .map(|(i, &comment)| {
            let text = comment.text(tree);
            let own_line = comment.before.is_line_break() || after_line_comment;
            after_line_comment = comment.kind == CommentKind::Line;
            match (comment.kind, own_line) {
                (kind, true) => {
                    let at_edge = i == 0 && matches!(after, After::Opener { .. });
                    let line = if !at_edge && comment.before.has_blank_line() {
                        Doc::EMPTY_LINE
                    } else {
                        Doc::HARD_LINE
                    };
                    let end = match kind {
                        CommentKind::Line => Doc::HARD_LINE,
                        CommentKind::Block => Doc::NIL,
                    };
                    d.concat([line, d.text(text), end])
                }
                (CommentKind::Block, false) => {
                    let space = match after {
                        After::Opener { spaced: false } if i == 0 => Doc::NIL,
                        After::Opener { .. } | After::Token | After::Keyword => Doc::SPACE,
                    };
                    let last = i + 1 == comments.len();
                    let ends_line = match after {
                        After::Opener { .. } => Doc::NIL,
                        After::Token if last && comment.after.is_line_break() => {
                            d.indent(Doc::HARD_LINE)
                        }
                        After::Keyword if last && comment.after.is_line_break() => Doc::HARD_LINE,
                        After::Token | After::Keyword => Doc::NIL,
                    };
                    d.concat([Doc::LINE_SUFFIX_BOUNDARY, space, d.text(text), ends_line])
                }
                (CommentKind::Line, false) => {
                    let continuation = match after {
                        After::Opener { .. } | After::Token => d.indent(Doc::HARD_LINE),
                        After::Keyword => Doc::HARD_LINE,
                    };
                    d.concat([end_of_line(d, text), continuation])
                }
            }
        })
        .collect();
    d.concat(docs)
}

pub fn closing<'a>(d: Docs<'a>, tree: &'a FileTree, comments: &[SourceComment]) -> Doc<'a> {
    let mut left_the_line = false;
    d.concat(comments.iter().map(|&comment| {
        let text = comment.text(tree);
        match (comment.kind, left_the_line || text.contains('\n')) {
            (CommentKind::Line | CommentKind::Block, true) => {
                left_the_line = true;
                d.closing_line(text)
            }
            (CommentKind::Block, false) => {
                d.concat([Doc::LINE_SUFFIX_BOUNDARY, Doc::SPACE, d.text(text)])
            }
            (CommentKind::Line, false) => {
                left_the_line = true;
                d.closing_suffix(text)
            }
        }
    }))
}

fn after(gap: Gap) -> Doc<'static> {
    match gap {
        Gap::Inline => Doc::SPACE,
        gap if gap.has_blank_line() => Doc::EMPTY_LINE,
        Gap::Edge | Gap::Lines(_) => Doc::HARD_LINE,
    }
}

fn end_of_line<'a>(d: Docs<'a>, text: &'a str) -> Doc<'a> {
    d.concat([d.closing_suffix(text), Doc::EXPAND_PARENT])
}
