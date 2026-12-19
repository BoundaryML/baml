use std::{
    fmt::{self, Write as _},
    hash::{Hash, Hasher},
    ptr,
};

use bumpalo::Bump;
use unicode_width::UnicodeWidthStr;

use super::printer::{self, Mode};
use crate::FormatOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineMode {
    Soft,
    SoftOrSpace,
    Hang,
    Hard,
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Measure {
    FirstLine,
    AllLines,
    AllLinesFlat,
    Broken,
}

impl Measure {
    pub(crate) fn mode(self) -> Mode {
        match self {
            Self::FirstLine | Self::AllLines | Self::AllLinesFlat => Mode::Flat,
            Self::Broken => Mode::Break,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Variant<'a> {
    pub doc: Doc<'a>,
    pub measure: Measure,
}

impl<'a> From<Doc<'a>> for Variant<'a> {
    fn from(doc: Doc<'a>) -> Self {
        Self {
            doc,
            measure: Measure::FirstLine,
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[must_use = "a document prints nothing until it is part of the one that is printed"]
pub struct Doc<'a>(&'a Node<'a>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerbatimPiece<'a> {
    Moved(&'a str),
    Exact(&'a str),
}

impl<'a> VerbatimPiece<'a> {
    pub(crate) fn text(self) -> &'a str {
        match self {
            Self::Moved(text) | Self::Exact(text) => text,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Node<'a> {
    Text {
        text: &'a str,
        width: u32,
        forced: bool,
    },
    Verbatim {
        pieces: &'a [VerbatimPiece<'a>],
        width: u32,
        source_indent: u32,
        forced: bool,
    },
    Space,
    Line(LineMode),
    Snuggle {
        content: Doc<'a>,
        forced: bool,
    },
    Concat {
        children: &'a [Doc<'a>],
        forced: bool,
    },
    Group {
        content: Doc<'a>,
        forced: bool,
        named: bool,
    },
    Indent {
        content: Doc<'a>,
        forced: bool,
    },
    Scope {
        content: Doc<'a>,
        forced: bool,
    },
    Limited {
        content: Doc<'a>,
        max_width: u32,
        forced: bool,
    },
    IfBreak {
        group: Option<GroupId<'a>>,
        breaks: Doc<'a>,
        flat: Doc<'a>,
        forced: bool,
    },
    LineSuffix {
        text: &'a str,
        width: u32,
        fit: SuffixWidth,
        forced: bool,
    },
    TrailingLine {
        text: &'a str,
        blank_before: bool,
        forced: bool,
    },
    ClosingSuffix {
        text: &'a str,
    },
    LineSuffixBoundary,
    ExpandParent,
    BestFitting {
        variants: &'a nunny::Slice<Variant<'a>>,
    },
}

const _: () = assert!(size_of::<Node<'_>>() <= 32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuffixWidth {
    Reserved,
    Ignored,
}

#[derive(Debug, Clone, Copy)]
pub struct GroupId<'a>(&'a Node<'a>);

impl<'a> GroupId<'a> {
    pub(crate) fn of(group: Doc<'a>) -> Self {
        debug_assert!(matches!(group.node(), Node::Group { named: true, .. }));
        Self(group.0)
    }

    pub(crate) fn is_forced(self) -> bool {
        matches!(self.0, Node::Group { forced: true, .. })
    }
}

impl PartialEq for GroupId<'_> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.0, other.0)
    }
}

impl Eq for GroupId<'_> {}

impl Hash for GroupId<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        ptr::hash(self.0, state);
    }
}

impl<'a> Doc<'a> {
    pub(crate) fn node(self) -> Node<'a> {
        *self.0
    }

    pub(crate) fn addr(self) -> usize {
        std::ptr::from_ref(self.0) as usize
    }

    pub(crate) fn will_break(self) -> bool {
        match self.node() {
            Node::BestFitting { variants } => variants.first().doc.will_break(),
            Node::Concat { children, .. } => children.iter().any(|child| child.will_break()),
            Node::Group { content, .. }
            | Node::Indent { content, .. }
            | Node::Scope { content, .. }
            | Node::Snuggle { content, .. }
            | Node::Limited { content, .. } => self.forced() || content.will_break(),
            Node::IfBreak {
                group,
                breaks,
                flat,
                ..
            } => {
                breaks.will_break() && (flat.will_break() || group.is_some_and(GroupId::is_forced))
            }
            _ => self.forced(),
        }
    }

    pub(crate) fn forced(self) -> bool {
        match self.node() {
            Node::Space
            | Node::Line(LineMode::Soft | LineMode::SoftOrSpace | LineMode::Hang)
            | Node::LineSuffixBoundary
            | Node::ClosingSuffix { .. }
            | Node::BestFitting { .. } => false,
            Node::Line(LineMode::Hard | LineMode::Empty) | Node::ExpandParent => true,
            Node::TrailingLine { forced, .. } => forced,
            Node::Text { forced, .. }
            | Node::Verbatim { forced, .. }
            | Node::Concat { forced, .. }
            | Node::Group { forced, .. }
            | Node::Indent { forced, .. }
            | Node::Scope { forced, .. }
            | Node::Snuggle { forced, .. }
            | Node::Limited { forced, .. }
            | Node::IfBreak { forced, .. }
            | Node::LineSuffix { forced, .. } => forced,
        }
    }

    pub fn spans_lines(self) -> bool {
        match self.node() {
            Node::Verbatim { .. } => true,
            Node::BestFitting { variants } => variants.first().doc.spans_lines(),
            Node::Concat { children, .. } => children.iter().any(|child| child.spans_lines()),
            Node::Group { content, .. }
            | Node::Indent { content, .. }
            | Node::Scope { content, .. }
            | Node::Snuggle { content, .. }
            | Node::Limited { content, .. } => self.forced() || content.spans_lines(),
            Node::IfBreak { breaks, flat, .. } => {
                self.will_break() || (breaks.spans_lines() && flat.spans_lines())
            }
            _ => self.forced(),
        }
    }

    pub fn print(self, options: FormatOptions) -> String {
        printer::print(self, options)
    }

    pub fn all_lines(self) -> Variant<'a> {
        Variant {
            doc: self,
            measure: Measure::AllLines,
        }
    }

    pub fn broken(self) -> Variant<'a> {
        Variant {
            doc: self,
            measure: Measure::Broken,
        }
    }

    pub fn all_lines_flat(self) -> Variant<'a> {
        Variant {
            doc: self,
            measure: Measure::AllLinesFlat,
        }
    }
}

impl fmt::Display for Doc<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut referenced = Vec::new();
        collect_referenced_groups(*self, &mut referenced);
        let mut display = Display {
            referenced,
            numbered: Vec::new(),
            out: String::new(),
        };
        display.doc(*self);
        f.write_str(&display.out)
    }
}

impl Doc<'static> {

    pub const NIL: Self = Doc(&Node::Concat {
        children: &[],
        forced: false,
    });
    pub const SPACE: Self = Doc(&Node::Space);
    pub const SOFT_LINE: Self = Doc(&Node::Line(LineMode::Soft));
    pub const SOFT_LINE_OR_SPACE: Self = Doc(&Node::Line(LineMode::SoftOrSpace));
    pub const HANG_LINE: Self = Doc(&Node::Line(LineMode::Hang));
    pub const HARD_LINE: Self = Doc(&Node::Line(LineMode::Hard));
    pub const EMPTY_LINE: Self = Doc(&Node::Line(LineMode::Empty));
    pub const LINE_SUFFIX_BOUNDARY: Self = Doc(&Node::LineSuffixBoundary);
    pub const EXPAND_PARENT: Self = Doc(&Node::ExpandParent);
}

#[derive(Debug, Clone, Copy)]
pub struct Docs<'a> {
    bump: &'a Bump,
}

impl<'a> Docs<'a> {
    pub fn new(bump: &'a Bump) -> Self {
        Self { bump }
    }

    fn alloc(self, node: Node<'a>) -> Doc<'a> {
        Doc(self.bump.alloc(node))
    }

    fn slice_of<T>(self, items: impl IntoIterator<Item = T>) -> &'a [T] {
        bumpalo::collections::Vec::from_iter_in(items, self.bump).into_bump_slice()
    }

    fn slice(self, items: impl IntoIterator<Item = Doc<'a>>) -> &'a [Doc<'a>] {
        bumpalo::collections::Vec::from_iter_in(items, self.bump).into_bump_slice()
    }

    pub fn text(self, text: &'a str) -> Doc<'a> {
        let (first, rest) = text.split_once('\n').unzip();
        self.alloc(Node::Text {
            text,
            width: display_width(first.unwrap_or(text)),
            forced: rest.is_some(),
        })
    }

    pub fn copy_text(self, text: &str) -> Doc<'a> {
        self.text(self.bump.alloc_str(text))
    }

    pub fn literal(self, text: &str) -> Doc<'a> {
        let text = self.bump.alloc_str(text);
        match text.split_once('\n') {
            None => self.text(text),
            Some((first, _)) => self.alloc(Node::Verbatim {
                pieces: self.slice_of([VerbatimPiece::Moved(text)]),
                width: display_width(first),
                source_indent: 0,
                forced: false,
            }),
        }
    }

    pub fn verbatim(self, text: &'a str, source_indent: u32) -> Doc<'a> {
        self.verbatim_pieces([VerbatimPiece::Moved(text)], source_indent)
    }

    pub fn verbatim_pieces(
        self,
        pieces: impl IntoIterator<Item = VerbatimPiece<'a>>,
        source_indent: u32,
    ) -> Doc<'a> {
        let pieces = self.slice_of(pieces);
        let before_newline: u32 = pieces
            .iter()
            .map(|piece| piece.text())
            .take_while(|text| !text.contains('\n'))
            .map(display_width)
            .sum();
        let first_with_newline = pieces
            .iter()
            .map(|piece| piece.text())
            .find(|text| text.contains('\n'));
        match first_with_newline {
            None => match pieces {
                [only] => self.text(only.text()),
                pieces => self.concat(pieces.iter().map(|piece| self.text(piece.text()))),
            },
            Some(text) => {
                let first = text.split_once('\n').map_or(text, |(first, _)| first);
                self.alloc(Node::Verbatim {
                    pieces,
                    width: before_newline.saturating_add(display_width(first)),
                    source_indent,
                    forced: true,
                })
            }
        }
    }

    pub fn concat(self, items: impl IntoIterator<Item = Doc<'a>>) -> Doc<'a> {
        let children = self.slice(items);
        self.alloc(Node::Concat {
            children,
            forced: children.iter().any(|child| child.forced()),
        })
    }

    pub fn group(self, content: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::Group {
            content,
            forced: content.forced(),
            named: false,
        })
    }

    pub fn group_with_id(self, content: Doc<'a>) -> (Doc<'a>, GroupId<'a>) {
        let group = self.alloc(Node::Group {
            content,
            forced: content.forced(),
            named: true,
        });
        (group, GroupId::of(group))
    }

    pub fn expanded_group(self, content: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::Group {
            content,
            forced: true,
            named: false,
        })
    }

    pub fn indent(self, content: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::Indent {
            content,
            forced: content.forced(),
        })
    }

    pub fn snuggle(self, content: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::Snuggle {
            content,
            forced: content.forced(),
        })
    }

    pub fn scope(self, content: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::Scope {
            content,
            forced: content.forced(),
        })
    }

    pub fn limited(self, content: Doc<'a>, max_width: u32) -> Doc<'a> {
        self.alloc(Node::Limited {
            content,
            max_width,
            forced: content.forced(),
        })
    }

    pub fn if_break(self, breaks: Doc<'a>, flat: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::IfBreak {
            group: None,
            breaks,
            flat,
            forced: flat.forced(),
        })
    }

    pub fn if_group_breaks(self, group: GroupId<'a>, breaks: Doc<'a>, flat: Doc<'a>) -> Doc<'a> {
        self.alloc(Node::IfBreak {
            group: Some(group),
            breaks,
            flat,
            forced: flat.forced() || (group.is_forced() && breaks.forced()),
        })
    }

    pub fn line_suffix(self, text: &'a str, fit: SuffixWidth) -> Doc<'a> {
        self.alloc(Node::LineSuffix {
            text,
            width: display_width(text),
            fit,
            forced: text.contains('\n'),
        })
    }

    pub fn trailing_line(self, text: &'a str, blank_before: bool) -> Doc<'a> {
        self.alloc(Node::TrailingLine {
            text,
            blank_before,
            forced: true,
        })
    }

    pub fn closing_line(self, text: &'a str) -> Doc<'a> {
        self.alloc(Node::TrailingLine {
            text,
            blank_before: false,
            forced: false,
        })
    }

    pub fn closing_suffix(self, text: &'a str) -> Doc<'a> {
        self.alloc(Node::ClosingSuffix { text })
    }

    pub fn best_fitting<V: Into<Variant<'a>>, const N: usize>(self, variants: [V; N]) -> Doc<'a> {
        const {
            assert!(N >= 2, "best_fitting needs two or more variants");
        }
        let variants = variants.map(Into::into);
        let (kept, sure_to_break) = match &variants[..] {
            [flat, ..] if !flat.doc.forced() => (&variants[..], false),
            [_, rest @ ..] => (rest, true),
            [] => unreachable!("two or more variants"),
        };
        let choice = match kept {
            [only] => self.expanded_group(only.doc),
            kept => self.choice(kept),
        };
        if sure_to_break {
            self.concat([Doc::EXPAND_PARENT, choice])
        } else {
            choice
        }
    }

    pub fn layouts<V: Into<Variant<'a>>, const N: usize>(self, variants: [V; N]) -> Doc<'a> {
        const {
            assert!(N >= 2, "layouts needs two or more variants");
        }
        self.choice(&variants.map(Into::into))
    }

    fn choice(self, variants: &[Variant<'a>]) -> Doc<'a> {
        self.alloc(Node::BestFitting {
            variants: nunny::Slice::new(self.slice_of(variants.iter().copied()))
                .unwrap_or_else(|| unreachable!("two or more variants")),
        })
    }
}

fn collect_referenced_groups<'a>(doc: Doc<'a>, referenced: &mut Vec<GroupId<'a>>) {
    match doc.node() {
        Node::Text { .. }
        | Node::Verbatim { .. }
        | Node::Space
        | Node::Line(_)
        | Node::LineSuffix { .. }
        | Node::TrailingLine { .. }
        | Node::ClosingSuffix { .. }
        | Node::LineSuffixBoundary
        | Node::ExpandParent => {}
        Node::Concat { children, .. } => {
            for &child in children {
                collect_referenced_groups(child, referenced);
            }
        }
        Node::BestFitting { variants } => {
            for variant in variants {
                collect_referenced_groups(variant.doc, referenced);
            }
        }
        Node::Group { content, .. }
        | Node::Indent { content, .. }
        | Node::Scope { content, .. }
        | Node::Snuggle { content, .. }
        | Node::Limited { content, .. } => {
            collect_referenced_groups(content, referenced);
        }
        Node::IfBreak {
            group,
            breaks,
            flat,
            ..
        } => {
            if let Some(group) = group
                && !referenced.contains(&group)
            {
                referenced.push(group);
            }
            collect_referenced_groups(breaks, referenced);
            collect_referenced_groups(flat, referenced);
        }
    }
}

struct Display<'a> {
    referenced: Vec<GroupId<'a>>,
    numbered: Vec<GroupId<'a>>,
    out: String,
}

impl<'a> Display<'a> {
    fn number(&mut self, group: GroupId<'a>) {
        let number = self
            .numbered
            .iter()
            .position(|&seen| seen == group)
            .unwrap_or_else(|| {
                self.numbered.push(group);
                self.numbered.len() - 1
            });
        write!(self.out, " #{}", number + 1).unwrap_or_else(|_| unreachable!("String never fails"));
    }

    fn doc(&mut self, doc: Doc<'a>) {
        let never = |_| unreachable!("String never fails");
        match doc.node() {
            Node::Text { text, .. } => write!(self.out, "{text:?}").unwrap_or_else(never),
            Node::Verbatim {
                pieces,
                source_indent,
                forced,
                ..
            } => {
                let kind = if forced { "verbatim" } else { "literal" };
                write!(self.out, "({kind} {source_indent}").unwrap_or_else(never);
                for piece in pieces {
                    match piece {
                        VerbatimPiece::Moved(text) => write!(self.out, " {text:?}"),
                        VerbatimPiece::Exact(text) => write!(self.out, " (exact {text:?})"),
                    }
                    .unwrap_or_else(never);
                }
                self.out.push(')');
            }
            Node::Space => self.out.push_str("space"),
            Node::Line(LineMode::Soft) => self.out.push_str("softline"),
            Node::Line(LineMode::SoftOrSpace) => self.out.push_str("line"),
            Node::Line(LineMode::Hang) => self.out.push_str("hang"),
            Node::Snuggle { content, .. } => {
                self.out.push_str("(snuggle ");
                self.doc(content);
                self.out.push(')');
            }
            Node::Line(LineMode::Hard) => self.out.push_str("hardline"),
            Node::Line(LineMode::Empty) => self.out.push_str("emptyline"),
            Node::Concat { children, .. } => {
                self.out.push_str("(concat");
                for &child in children {
                    self.out.push(' ');
                    self.doc(child);
                }
                self.out.push(')');
            }
            Node::Group {
                content,
                forced,
                named,
            } => {
                self.out.push_str("(group");
                if named {
                    let id = GroupId::of(doc);
                    if self.referenced.contains(&id) {
                        self.number(id);
                    }
                }
                if forced && !content.forced() {
                    self.out.push_str(" expanded");
                }
                self.out.push(' ');
                self.doc(content);
                self.out.push(')');
            }
            Node::Indent { content, .. } => {
                self.out.push_str("(indent ");
                self.doc(content);
                self.out.push(')');
            }
            Node::Scope { content, .. } => {
                self.out.push_str("(scope ");
                self.doc(content);
                self.out.push(')');
            }
            Node::Limited {
                content, max_width, ..
            } => {
                write!(self.out, "(limited {max_width} ").unwrap_or_else(never);
                self.doc(content);
                self.out.push(')');
            }
            Node::IfBreak {
                group,
                breaks,
                flat,
                ..
            } => {
                self.out.push_str("(if_break");
                if let Some(group) = group {
                    self.number(group);
                }
                self.out.push(' ');
                self.doc(breaks);
                self.out.push(' ');
                self.doc(flat);
                self.out.push(')');
            }
            Node::LineSuffix { text, fit, .. } => {
                let fit = match fit {
                    SuffixWidth::Reserved => " reserved",
                    SuffixWidth::Ignored => "",
                };
                write!(self.out, "(line_suffix{fit} {text:?})").unwrap_or_else(never);
            }
            Node::TrailingLine {
                text,
                blank_before,
                forced,
            } => {
                let blank = if blank_before { " blank" } else { "" };
                let kind = if forced {
                    "trailing_line"
                } else {
                    "closing_line"
                };
                write!(self.out, "({kind}{blank} {text:?})").unwrap_or_else(never);
            }
            Node::ClosingSuffix { text } => {
                write!(self.out, "(closing_suffix {text:?})").unwrap_or_else(never);
            }
            Node::LineSuffixBoundary => self.out.push_str("line_suffix_boundary"),
            Node::ExpandParent => self.out.push_str("expand_parent"),
            Node::BestFitting { variants } => {
                self.out.push_str("(best_fitting");
                for variant in variants {
                    self.out.push(' ');
                    let label = match variant.measure {
                        Measure::FirstLine => None,
                        Measure::AllLines => Some("(all_lines "),
                        Measure::AllLinesFlat => Some("(all_lines_flat "),
                        Measure::Broken => Some("(broken "),
                    };
                    match label {
                        None => self.doc(variant.doc),
                        Some(label) => {
                            self.out.push_str(label);
                            self.doc(variant.doc);
                            self.out.push(')');
                        }
                    }
                }
                self.out.push(')');
            }
        }
    }
}

pub(crate) fn display_width(text: &str) -> u32 {
    u32::try_from(text.width()).unwrap_or_else(|_| unreachable!("a line is narrower than 2^32"))
}
