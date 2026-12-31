//! The syntax tree of code that a macro looks into. The program of a macro has no
//! parser: it asks the compiler for the tree.

use std::ops::Range;

use baml_syntax::{
    index::descendants,
    nodes::{FileTree, NodeKind},
    token::{TokenIdx, TokenKind},
    tree::{AnyNodeId, Missing, TokenRange, Visitor},
};
use serde::{Deserialize, Serialize};

use crate::run::Piece;

/// `_Question` of the `ast` package.
#[derive(Deserialize)]
struct Question {
    wanted: Wanted,
    pieces: Vec<Piece>,
}

#[derive(Deserialize, Clone, Copy)]
enum Wanted {
    #[serde(rename = "a block")]
    Block,
    #[serde(rename = "an expression")]
    Expr,
    #[serde(rename = "a type")]
    Type,
}

/// `_Tree` of the `ast` package, which says what the numbers are.
#[derive(Default, Serialize)]
struct Tree {
    error: Option<String>,
    kinds: Vec<&'static str>,
    parts: Vec<Option<&'static str>>,
    nodes: Vec<usize>,
    texts: Vec<String>,
    places: Vec<usize>,
}

/// The `_Tree` of the `ast` package for a `_Question`, both as JSON.
#[must_use]
pub fn answer(question: &str) -> String {
    let tree = serde_json::from_str(question)
        .map_err(|error| error.to_string())
        .and_then(|question| read(&question))
        .unwrap_or_else(|error| Tree {
            error: Some(error),
            ..Tree::default()
        });
    serde_json::to_string(&tree).unwrap_or_else(|_| unreachable!("it has only text and numbers"))
}

fn read(question: &Question) -> Result<Tree, String> {
    let code: String = question
        .pieces
        .iter()
        .map(|piece| piece.text.as_str())
        .collect();
    let (before, after, kind) = match question.wanted {
        Wanted::Block => ("function f() -> null ", "", NodeKind::Block),
        Wanted::Expr => ("function f() -> null { (", "\n) }", NodeKind::ParenExpr),
        Wanted::Type => ("type T = (", "\n);", NodeKind::ParenType),
    };
    let parsed = baml_parser::parse(&format!("{before}{code}{after}"));
    if let Some(error) = parsed.errors.first() {
        return Err(error.to_string().replace("found ')'", "found the end"));
    }
    let tree = &parsed.tree;
    let is_block = kind == NodeKind::Block;
    // With its parentheses. `a, b` and `a) + (b` have no node there.
    let whole = if is_block {
        before.len()..before.len() + code.len()
    } else {
        before.len() - 1..before.len() + code.len() + 2
    };
    let found = descendants(tree, tree.root_id())
        .find(|node| node.kind() == kind && text_range(tree, tree.arenas().span(*node)) == whole)
        .ok_or("there is other code around it")?;
    let root = if is_block {
        found
    } else {
        Parts::of(tree, found)
            .iter()
            .find_map(|part| part.node)
            .ok_or("it is empty")?
    };
    let mut out = Tree::default();
    // Where each piece starts in the parsed text.
    let starts: Vec<usize> = question
        .pieces
        .iter()
        .scan(before.len(), |at, piece| {
            let start = *at;
            *at += piece.text.len();
            Some(start)
        })
        .collect();
    // A queue: `a + b + ...` is nested as deep as it is long.
    let mut todo = vec![Child {
        kind: root.kind().name(),
        part: None,
        range: end_cut(tree, root),
        node: Some(root),
    }];
    let mut parents = vec![0];
    let mut next = 0;
    while next < todo.len() {
        let Child {
            kind,
            part,
            range,
            node,
        } = todo[next].clone();
        let kind = index_of(&mut out.kinds, kind);
        let part = index_of(&mut out.parts, part);
        out.nodes.extend([kind, part, parents[next]]);
        let parts = node.map_or_else(Vec::new, |node| Parts::of(tree, node));
        if parts.is_empty() {
            // One text for each piece that it is of.
            let mut range = range;
            while !range.is_empty() {
                let piece = starts.partition_point(|start| *start <= range.start) - 1;
                let end = starts
                    .get(piece + 1)
                    .map_or(range.end, |next| range.end.min(*next));
                out.texts.push(tree.text()[range.start..end].to_string());
                out.places
                    .extend([next, piece, range.start - starts[piece]]);
                range.start = end;
            }
        } else {
            let mut at = range.start;
            let text = |range| Child {
                kind: "Text",
                part: None,
                range,
                node: None,
            };
            for part in parts {
                if at < part.range.start {
                    todo.push(text(at..part.range.start));
                }
                at = part.range.end;
                todo.push(part);
            }
            if at < range.end {
                todo.push(text(at..range.end));
            }
            parents.resize(todo.len(), next);
        }
        next += 1;
    }
    Ok(out)
}

fn index_of<T: PartialEq>(list: &mut Vec<T>, item: T) -> usize {
    list.iter()
        .position(|other| *other == item)
        .unwrap_or_else(|| {
            list.push(item);
            list.len() - 1
        })
}

fn text_range(tree: &FileTree, tokens: TokenRange) -> Range<usize> {
    tree.tokens().text_range(tokens).into()
}

fn is_separator(tree: &FileTree, token: TokenIdx) -> bool {
    matches!(
        tree.tokens().kind(token),
        TokenKind::Comma | TokenKind::Semicolon
    )
}

/// The range of `node`. A `,` or `;` that ends it is of the list that it is in.
fn end_cut(tree: &FileTree, node: AnyNodeId) -> Range<usize> {
    let tokens = tree.tokens();
    let span = tree.arenas().span(node);
    let mut last = TokenIdx(span.end().0 - 1);
    if last.0 > span.start().0 && is_separator(tree, last) {
        last = tokens.prev_significant(last).unwrap_or(last);
    }
    tokens.range(span.start()).start().into()..tokens.range(last).end().into()
}

/// Nodes that only put a word or brackets around a part of the node they are in.
const INLINE: &[NodeKind] = &[
    NodeKind::ExprStmt,
    NodeKind::ArgList,
    NodeKind::ParamList,
    NodeKind::GenericArgs,
    NodeKind::TypeArgs,
    NodeKind::GenericParamBounds,
    NodeKind::TypeAscription,
    NodeKind::ThrowsClause,
    NodeKind::CaptureList,
    NodeKind::DefaultValue,
    NodeKind::WithClause,
    NodeKind::ParenForInHeader,
];

/// `Part` of the `ast` package for a field of the syntax tree.
fn part_name(node: NodeKind, field: &'static str) -> &'static str {
    use NodeKind as K;
    match (node, field) {
        (K::UnionType | K::UnionPattern, "first" | "ty" | "pattern" | "pipe") => "members",
        (K::PathExpr | K::PathType | K::DottedName, "name" | "dot") => "segments",
        (K::ArrayLiteral, "value" | "comma") => "elements",
        (K::IfExpr | K::IfBindingExpr, "body") | (K::BindingStmt | K::TypeBindingStmt, "block") => {
            "else_branch"
        }
        (K::Arg, "name") => "label",
        (K::CatchClause, "name") => "trace",
        (K::TemplateFor, "body") => "parts",
        (_, "ty" | "ascription") => "type",
        (_, "ret") => "returns",
        _ => field,
    }
}

#[derive(Clone)]
struct Child {
    kind: &'static str,
    part: Option<&'static str>,
    range: Range<usize>,
    node: Option<AnyNodeId>,
}

/// The parts of a node, in order, without the text between them.
struct Parts<'t> {
    tree: &'t FileTree,
    node: NodeKind,
    /// The part that an inline node stands for.
    within: Option<&'static str>,
    end: usize,
    /// The end of what was visited last.
    done: usize,
    out: Vec<Child>,
}

impl<'t> Parts<'t> {
    fn of(tree: &'t FileTree, node: AnyNodeId) -> Vec<Child> {
        let Range { start, end } = end_cut(tree, node);
        let mut parts = Self {
            tree,
            node: node.kind(),
            within: None,
            end,
            done: start,
            out: vec![],
        };
        tree.arenas().walk_node(node, &mut parts);
        parts.out
    }

    fn part(&self, field: &'static str) -> &'static str {
        self.within.unwrap_or_else(|| part_name(self.node, field))
    }

    fn add(
        &mut self,
        kind: &'static str,
        part: &'static str,
        range: Range<usize>,
        node: Option<AnyNodeId>,
    ) {
        self.done = range.end;
        self.out.push(Child {
            kind,
            part: Some(part),
            range,
            node,
        });
    }
}

impl Visitor for Parts<'_> {
    fn node(&mut self, field: &'static str, id: AnyNodeId) {
        let part = self.part(field);
        if INLINE.contains(&id.kind()) {
            let around = (self.node, self.within);
            (self.node, self.within) = (id.kind(), Some(part));
            self.tree.arenas().walk_node(id, self);
            (self.node, self.within) = around;
            return;
        }
        let range = end_cut(self.tree, id);
        let span = self.tree.arenas().span(id);
        let whole = text_range(self.tree, span);
        // A stray `;` is only a separator.
        if id.kind() != NodeKind::EmptyStmt {
            self.add(id.kind().name(), part, range, Some(id));
        }
        let last = TokenIdx(span.end().0 - 1);
        if is_separator(self.tree, last) && whole.end <= self.end {
            self.separator(field, last);
        }
    }

    fn token(&mut self, field: &'static str, token: TokenIdx) {
        let range: Range<usize> = self.tree.tokens().range(token).into();
        if range.start >= self.end {
            return;
        }
        let end = range.end;
        let part = self.part(field);
        let is_between = matches!(field, "pipe" | "and" | "semi")
            || matches!((field, part), ("comma", "elements") | ("dot", "segments"));
        let says_something = matches!(
            field,
            "op" | "introducer" | "word" | "mutable" | "slot" | "question" | "parts"
        ) || field == "kw"
            && matches!(self.node, NodeKind::CatchClause | NodeKind::TestDef);
        if is_between {
            self.add("Text", part, range, None);
        } else if says_something {
            // `>>` is two tokens.
            match self.out.last_mut() {
                Some(last) if last.part == Some("op") && field == "op" => {
                    last.range.end = range.end;
                }
                _ => self.add("Token", part, range, None),
            }
        }
        self.done = end;
    }

    fn separator(&mut self, field: &'static str, token: TokenIdx) {
        let range = self.tree.tokens().range(token).into();
        self.add("Text", self.part(field), range, None);
    }

    fn empty(&mut self, field: &'static str) {
        let part = self.part(field);
        // A path is a node of its own kind with or without segments, and nothing
        // can stand in the `()` of an `upcast`.
        if !matches!(part, "segments" | "docs" | "call")
            && self.out.iter().all(|other| other.part != Some(part))
        {
            self.add("Text", part, self.done..self.done, None);
        }
    }

    fn range(&mut self, _: &'static str, _: TokenRange) {}
    fn missing(&mut self, _: &'static str, _: Missing) {}
}
