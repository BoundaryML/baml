use std::iter;

use rustc_hash::FxHashMap;

use super::doc::{
    Doc, GroupId, LineMode, Measure, Node, SuffixWidth, VerbatimPiece, display_width,
};
use crate::FormatOptions;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Mode {
    Flat,
    Break,
}

#[derive(Debug, Clone, Copy)]
struct Layout {
    line_width: u32,
    indent_width: u32,
}

impl From<FormatOptions> for Layout {
    fn from(options: FormatOptions) -> Self {
        let clamp = |columns: usize| u32::try_from(columns).unwrap_or(u32::MAX);
        Self {
            line_width: clamp(options.line_width),
            indent_width: clamp(options.indent_width),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Piece<'a> {
    doc: Doc<'a>,
    mode: Mode,
    indent: u32,
}

#[derive(Debug, Clone, Copy)]
struct Rest<'r, 'a> {
    siblings: &'r [Doc<'a>],
    mode: Mode,
    indent: u32,
    outer: Option<&'r Rest<'r, 'a>>,
}

impl<'a> Rest<'_, 'a> {
    fn pieces(rest: Option<&Self>) -> impl Iterator<Item = Piece<'a>> {
        iter::successors(rest, |frame| frame.outer).flat_map(|frame| {
            frame.siblings.iter().map(|&doc| Piece {
                doc,
                mode: frame.mode,
                indent: frame.indent,
            })
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TailIndent {
    Fixed(u32),
    AtLeast(u32),
}

#[derive(Debug, Clone, Copy)]
enum Item<'a> {
    Text { text: &'a str, end: u32 },
    Tail(&'a str),
    TailLine {
        text: &'a str,
        blank_before: bool,
        indent: TailIndent,
    },
    Newline {
        indent: u32,
        blank: bool,
        in_text: bool,
    },
}

#[derive(Debug)]
struct Output<'a> {
    items: Vec<Item<'a>>,
    measured_fits: bool,
    line: usize,
    tails: usize,
    line_texts: usize,
    pending_tails: usize,
}

impl<'a> Output<'a> {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            line: 0,
            tails: 0,
            measured_fits: false,
            line_texts: 0,
            pending_tails: 0,
        }
    }

    fn column(&self) -> u32 {
        self.items
            .iter()
            .rev()
            .find_map(|item| match *item {
                Item::Text { end, .. } => Some(end),
                Item::Newline { indent, .. } => Some(indent),
                Item::Tail(_) | Item::TailLine { .. } => None,
            })
            .unwrap_or(0)
    }

    fn has_pending_tail(&self) -> bool {
        self.pending_tails > 0
    }

    fn line_has_text(&self) -> bool {
        self.line_texts > 0
    }

    fn line_ends_with_closer(&self) -> bool {
        self.items[self.line..]
            .iter()
            .rev()
            .find_map(|item| match *item {
                Item::Text { text, .. } => Some(text),
                Item::Newline { .. } | Item::Tail(_) | Item::TailLine { .. } => None,
            })
            .is_some_and(|text| text.trim_end().ends_with([')', ']', '}']))
    }

    fn counts_agree(&self) -> bool {
        let texts = self.items[self.line..]
            .iter()
            .filter(|item| matches!(item, Item::Text { .. }))
            .count();
        let tails = self.items[self.tails..]
            .iter()
            .filter(|item| matches!(item, Item::Tail(_) | Item::TailLine { .. }))
            .count();
        (texts, tails) == (self.line_texts, self.pending_tails)
    }

    fn line_has_content(&self) -> bool {
        self.line_has_text() || self.has_pending_tail()
    }

    fn push_str(&mut self, text: &'a str, width: u32) {
        if !text.is_empty() {
            let end = self.column().saturating_add(width);
            self.items.push(Item::Text { text, end });
            self.line_texts += 1;
        }
    }

    fn push_space(&mut self) {
        if self.line_has_text() {
            self.push_str(" ", 1);
        }
    }

    fn push_multi_line(&mut self, text: &'a str) {
        let mut lines = text.split('\n');
        let first = lines
            .next()
            .unwrap_or_else(|| unreachable!("`split` yields at least one piece"));
        self.push_str(first, display_width(first));
        for line in lines {
            self.push_newline(Item::Newline {
                indent: 0,
                blank: false,
                in_text: true,
            });
            self.push_str(line, display_width(line));
        }
    }

    fn line_indent(&self) -> u32 {
        match self.tails.checked_sub(1).map(|at| &self.items[at]) {
            Some(Item::Newline { indent, .. }) => *indent,
            Some(Item::Text { .. } | Item::Tail(_) | Item::TailLine { .. }) | None => 0,
        }
    }

    fn push_reindented(&mut self, text: &'a str, source_indent: u32, indent: u32) {
        let mut lines = text.split('\n');
        let first = lines
            .next()
            .unwrap_or_else(|| unreachable!("`split` yields at least one piece"));
        self.push_str(first, display_width(first));
        for line in lines {
            let kept = past_source_indent(line, source_indent);
            self.push_newline(Item::Newline {
                indent,
                blank: false,
                in_text: true,
            });
            if !kept.trim_start_matches([' ', '\t']).is_empty() {
                self.push_str(kept, display_width(kept));
            }
        }
    }

    fn push_tail(&mut self, text: &'a str) {
        if !text.is_empty() {
            self.items.push(Item::Tail(text));
            self.pending_tails += 1;
        }
    }

    fn push_tail_line(&mut self, text: &'a str, blank_before: bool, indent: TailIndent) {
        if text.is_empty() {
            return;
        }
        if self.line_has_content() {
            self.items.push(Item::TailLine {
                text,
                blank_before,
                indent,
            });
            self.pending_tails += 1;
        } else {
            let indent = match indent {
                TailIndent::Fixed(indent) => indent,
                TailIndent::AtLeast(scope) => scope.max(self.line_indent()),
            };
            if blank_before {
                self.empty_line(indent);
            } else {
                self.end_line(indent);
            }
            self.push_multi_line(text);
        }
    }

    fn push_newline(&mut self, newline: Item<'a>) {
        debug_assert!(matches!(newline, Item::Newline { .. }));
        debug_assert!(self.counts_agree());
        self.items.push(newline);
        self.line = self.items.len();
        self.line_texts = 0;
        self.measured_fits = false;
        if let Item::Newline { in_text: false, .. } = newline {
            self.tails = self.line;
            self.pending_tails = 0;
        }
    }

    fn trim_current(&mut self) {
        while let Some(index) = self.items[self.line..]
            .iter()
            .rposition(|item| matches!(item, Item::Text { .. }))
            .map(|index| self.line + index)
            && let Item::Text { text, end } = self.items[index]
        {
            let trimmed = text.trim_end_matches(' ');
            if trimmed.is_empty() {
                self.items.remove(index);
                self.line_texts -= 1;
                continue;
            }
            let dropped = u32::try_from(text.len() - trimmed.len())
                .unwrap_or_else(|_| unreachable!("a line is narrower than 2^32"));
            self.items[index] = Item::Text {
                text: trimmed,
                end: end - dropped,
            };
            break;
        }
        while let Some(index) = self.items[self.tails..]
            .iter()
            .rposition(|item| matches!(item, Item::Tail(_)))
            .map(|index| self.tails + index)
            && let Item::Tail(text) = self.items[index]
        {
            let trimmed = text.trim_end_matches(' ');
            if trimmed.is_empty() {
                self.items.remove(index);
                if index < self.line {
                    self.line -= 1;
                }
                self.pending_tails -= 1;
                continue;
            }
            self.items[index] = Item::Tail(trimmed);
            break;
        }
        for item in &mut self.items[self.tails..] {
            if let Item::TailLine { text, .. } = item {
                *text = text.trim_end_matches(' ');
            }
        }
    }

    fn end_line(&mut self, indent: u32) {
        self.trim_current();
        let blank_line = !self.line_has_content();
        match self.items.last_mut() {
            Some(Item::Newline {
                indent: pending, ..
            }) if blank_line => *pending = indent,
            _ => self.push_newline(Item::Newline {
                indent,
                blank: false,
                in_text: false,
            }),
        }
    }

    fn empty_line(&mut self, indent: u32) {
        self.trim_current();
        let blank_line = !self.line_has_content();
        match self.items.last_mut() {
            Some(Item::Newline {
                indent: pending,
                blank,
                ..
            }) if blank_line => {
                *pending = indent;
                *blank = true;
            }
            _ => self.push_newline(Item::Newline {
                indent,
                blank: true,
                in_text: false,
            }),
        }
    }

    fn into_string(mut self) -> String {
        self.trim_current();
        let capacity = self
            .items
            .iter()
            .map(|item| match *item {
                Item::Text { text, .. } | Item::Tail(text) => text.len(),
                Item::TailLine { text, .. } => text.len() + 2,
                Item::Newline { indent, .. } => 2 + indent as usize,
            })
            .sum();
        let mut render = Render {
            out: String::with_capacity(capacity),
            indent: 0,
            on_line: false,
            started: false,
        };
        let mut tails = Vec::new();
        for item in self.items {
            match item {
                Item::Text { text, .. } => render.text(text),
                Item::Tail(_) | Item::TailLine { .. } => tails.push(item),
                Item::Newline {
                    indent,
                    blank,
                    in_text,
                } => {
                    if !in_text {
                        render.tails(&tails, indent);
                        tails.clear();
                    }
                    render.line_break(indent, blank, in_text);
                }
            }
        }
        let indent = render.indent;
        render.tails(&tails, indent);
        render.out
    }
}

struct Render {
    out: String,
    indent: u32,
    on_line: bool,
    started: bool,
}

impl Render {
    fn text(&mut self, text: &str) {
        if !self.on_line {
            self.out.extend(iter::repeat_n(' ', self.indent as usize));
            self.on_line = true;
            self.started = true;
        }
        self.out.push_str(text);
    }

    fn line_break(&mut self, indent: u32, blank: bool, in_text: bool) {
        if self.started || in_text {
            self.out.push('\n');
            if blank {
                self.out.push('\n');
            }
            self.started = true;
        }
        self.on_line = false;
        self.indent = indent;
    }

    fn tails(&mut self, tails: &[Item<'_>], next_indent: u32) {
        for tail in tails {
            if let Item::Tail(text) = *tail
                && (self.on_line || !text.trim_start_matches(' ').is_empty())
            {
                self.text(text);
            }
        }
        for tail in tails {
            if let Item::TailLine {
                text,
                blank_before,
                indent,
            } = *tail
            {
                let indent = match indent {
                    TailIndent::Fixed(indent) => indent,
                    TailIndent::AtLeast(scope) => scope.max(next_indent),
                };
                self.line_break(indent, blank_before, false);
                self.text(text);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Fits,
    Overflows,
}

type Measured = Result<Room, Verdict>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Room {
    remaining: i64,
    has_suffix: bool,
    has_text: bool,
    line_indent: u32,
    line: u32,
}

impl Room {
    fn consume(self, columns: u32) -> Measured {
        Self {
            remaining: self.remaining - i64::from(columns),
            has_text: self.has_text || columns > 0,
            ..self
        }
        .check()
    }

    fn space(self) -> Measured {
        if self.has_text {
            self.consume(1)
        } else {
            Ok(self)
        }
    }

    fn with_suffix(self) -> Self {
        Self {
            has_suffix: true,
            ..self
        }
    }

    fn check(self) -> Measured {
        if self.remaining < 0 {
            Err(Verdict::Overflows)
        } else {
            Ok(self)
        }
    }
}

fn past_source_indent(line: &str, source_indent: u32) -> &str {
    let columns = usize::try_from(source_indent).unwrap_or(usize::MAX);
    let cut = line
        .bytes()
        .take(columns)
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    &line[cut..]
}

fn reindented_end(text: &str, source_indent: u32, indent: u32, start: u32) -> u32 {
    match text.rsplit_once('\n') {
        None => start.saturating_add(display_width(text)),
        Some((_, last)) => {
            let kept = past_source_indent(last, source_indent);
            if kept.trim_start_matches([' ', '\t']).is_empty() {
                indent
            } else {
                indent.saturating_add(display_width(kept))
            }
        }
    }
}

type MemoKey = (usize, u32, Measure, i64, bool, bool, u32, u32);

pub(crate) fn print(root: Doc<'_>, options: FormatOptions) -> String {
    let mut printer = Printer {
        layout: Layout::from(options),
        out: Output::new(),
        groups: FxHashMap::default(),
        measured: FxHashMap::default(),
        memo: FxHashMap::default(),
        scopes: Vec::new(),
    };
    printer.print(
        Piece {
            doc: root,
            mode: Mode::Break,
            indent: 0,
        },
        None,
    );
    printer.out.into_string()
}

struct Printer<'a> {
    layout: Layout,
    out: Output<'a>,
    groups: FxHashMap<GroupId<'a>, Mode>,
    measured: FxHashMap<GroupId<'a>, Mode>,
    memo: FxHashMap<MemoKey, Measured>,
    scopes: Vec<u32>,
}

impl<'a> Printer<'a> {
    fn scope(&self, indent: u32) -> u32 {
        self.scopes.last().copied().unwrap_or(indent)
    }

    fn print(&mut self, piece: Piece<'a>, rest: Option<&Rest<'_, 'a>>) {
        let Piece { doc, mode, indent } = piece;
        match doc.node() {
            Node::Text {
                text,
                width,
                forced: false,
            } => self.out.push_str(text, width),
            Node::Text {
                text, forced: true, ..
            } => {
                if self.out.has_pending_tail() {
                    self.out.end_line(indent);
                }
                self.out.push_multi_line(text);
            }
            Node::Verbatim {
                pieces,
                source_indent,
                ..
            } => {
                if self.out.has_pending_tail() {
                    self.out.end_line(indent);
                }
                let line_indent = self.out.line_indent();
                for piece in pieces {
                    match *piece {
                        VerbatimPiece::Moved(text) => {
                            self.out.push_reindented(text, source_indent, line_indent);
                        }
                        VerbatimPiece::Exact(text) => self.out.push_multi_line(text),
                    }
                }
            }
            Node::Space => self.out.push_space(),
            Node::Line(line) => match (mode, line) {
                (Mode::Flat, LineMode::Soft) => {}
                (Mode::Flat, LineMode::SoftOrSpace) => self.out.push_space(),
                (Mode::Flat | Mode::Break, LineMode::Empty) => self.out.empty_line(indent),
                (Mode::Flat, LineMode::Hard)
                | (Mode::Break, LineMode::Soft | LineMode::SoftOrSpace | LineMode::Hard) => {
                    self.out.end_line(indent);
                }
                (Mode::Flat | Mode::Break, LineMode::Hang) => {
                    if self.out.line_indent() <= indent {
                        self.out.push_space();
                    } else {
                        self.out.end_line(indent);
                    }
                }
            },
            Node::Snuggle { content, .. } => {
                let content = Piece {
                    doc: content,
                    mode,
                    indent,
                };
                if mode == Mode::Flat {
                    self.out.push_space();
                    return self.print(content, rest);
                }
                let line_indent = self.out.line_indent();
                let siblings = [content.doc];
                let here = Rest {
                    siblings: &siblings,
                    mode: Mode::Break,
                    indent: line_indent,
                    outer: rest,
                };
                let joins = self.out.column() <= indent
                    && self.out.line_ends_with_closer()
                    && !self.out.has_pending_tail()
                    && self.fits(
                        Piece {
                            doc: Doc::SPACE,
                            mode: Mode::Flat,
                            indent,
                        },
                        Measure::FirstLine,
                        Some(&here),
                    );
                if joins {
                    self.out.push_space();
                    self.print(
                        Piece {
                            indent: line_indent,
                            ..content
                        },
                        rest,
                    );
                } else {
                    self.out.end_line(indent);
                    self.print(content, rest);
                }
            }
            Node::Concat { children, .. } => {
                for (index, &child) in children.iter().enumerate() {
                    let following = &children[index + 1..];
                    let here = Rest {
                        siblings: following,
                        mode,
                        indent,
                        outer: rest,
                    };
                    let rest = if following.is_empty() {
                        rest
                    } else {
                        Some(&here)
                    };
                    self.print(
                        Piece {
                            doc: child,
                            ..piece
                        },
                        rest,
                    );
                }
            }
            Node::Group { content, named, .. } => {
                let content = Piece {
                    doc: content,
                    ..piece
                };
                let flat = Piece {
                    mode: Mode::Flat,
                    ..content
                };
                let mode = if doc.forced() {
                    Mode::Break
                } else if (mode == Mode::Flat && self.out.measured_fits)
                    || self.fits(flat, Measure::FirstLine, rest)
                {
                    self.out.measured_fits = true;
                    Mode::Flat
                } else {
                    Mode::Break
                };
                if named {
                    self.groups.insert(GroupId::of(doc), mode);
                }
                self.print(Piece { mode, ..content }, rest);
            }
            Node::Indent { content, .. } => self.print(
                Piece {
                    doc: content,
                    indent: indent.saturating_add(self.layout.indent_width),
                    ..piece
                },
                rest,
            ),
            Node::Scope { content, .. } => {
                self.scopes.push(self.out.line_indent());
                self.print(
                    Piece {
                        doc: content,
                        ..piece
                    },
                    rest,
                );
                self.scopes.pop();
            }
            Node::Limited { content, .. } => self.print(
                Piece {
                    doc: content,
                    ..piece
                },
                rest,
            ),
            Node::IfBreak {
                group,
                breaks,
                flat,
                ..
            } => {
                let chosen = match self.group_mode(group, mode) {
                    Mode::Break => breaks,
                    Mode::Flat => flat,
                };
                self.print(
                    Piece {
                        doc: chosen,
                        ..piece
                    },
                    rest,
                );
            }
            Node::LineSuffix { text, .. } => self.out.push_tail(text),
            Node::ClosingSuffix { text } => {
                if self.out.has_pending_tail() {
                    let indent = TailIndent::AtLeast(self.scope(indent));
                    self.out.push_tail_line(text, false, indent);
                } else {
                    self.out.push_tail(" ");
                    self.out.push_tail(text);
                }
            }
            Node::TrailingLine {
                text,
                blank_before,
                forced,
            } => {
                let indent = if forced {
                    TailIndent::Fixed(indent)
                } else {
                    TailIndent::AtLeast(self.scope(indent))
                };
                self.out.push_tail_line(text, blank_before, indent);
            }
            Node::LineSuffixBoundary => {
                if self.out.has_pending_tail() {
                    self.out.end_line(indent);
                }
            }
            Node::ExpandParent => {}
            Node::BestFitting { variants } => {
                if mode == Mode::Flat && self.out.measured_fits {
                    let first = variants.first();
                    return self.print(
                        Piece {
                            doc: first.doc,
                            mode: first.measure.mode(),
                            indent,
                        },
                        rest,
                    );
                }
                let (most_expanded, candidates) = variants.split_last();
                for variant in candidates {
                    let candidate = Piece {
                        doc: variant.doc,
                        mode: variant.measure.mode(),
                        indent,
                    };
                    if self.fits(candidate, variant.measure, rest) {
                        self.out.measured_fits = true;
                        return self.print(candidate, rest);
                    }
                }
                self.print(
                    Piece {
                        doc: most_expanded.doc,
                        mode: Mode::Break,
                        indent,
                    },
                    rest,
                );
            }
        }
    }

    fn group_mode(&self, group: Option<GroupId<'a>>, enclosing: Mode) -> Mode {
        group.map_or(enclosing, |group| {
            self.measured
                .get(&group)
                .or_else(|| self.groups.get(&group))
                .copied()
                .unwrap_or(if group.is_forced() {
                    Mode::Break
                } else {
                    Mode::Flat
                })
        })
    }

    fn fits(
        &mut self,
        candidate: Piece<'a>,
        measure: Measure,
        rest: Option<&Rest<'_, 'a>>,
    ) -> bool {
        self.memo.clear();
        self.measured.clear();
        let room = Room {
            remaining: i64::from(self.layout.line_width) - i64::from(self.out.column()),
            has_suffix: self.out.has_pending_tail(),
            has_text: self.out.line_has_text(),
            line_indent: self.out.line_indent(),
            line: 0,
        };
        let measured = self.measure(candidate, room, measure).and_then(|room| {
            Rest::pieces(rest).try_fold(room, |room, piece| {
                self.measure(piece, room, Measure::FirstLine)
            })
        });
        self.measured.clear();
        match measured {
            Ok(_) | Err(Verdict::Fits) => true,
            Err(Verdict::Overflows) => false,
        }
    }

    fn line_room(&self, indent: u32, line: u32) -> Room {
        Room {
            remaining: i64::from(self.layout.line_width) - i64::from(indent),
            has_suffix: false,
            has_text: false,
            line_indent: indent,
            line,
        }
    }

    fn measure(&mut self, piece: Piece<'a>, room: Room, measure: Measure) -> Measured {
        let Piece { doc, mode, indent } = piece;
        let line_room = self.line_room(indent, room.line + 1);
        let line_break = || match measure {
            Measure::FirstLine | Measure::Broken => Err(Verdict::Fits),
            Measure::AllLines | Measure::AllLinesFlat => Ok(line_room),
        };
        let before_lines = |room: Room| match (room.has_suffix, mode) {
            (false, _) => Ok(room),
            (true, Mode::Flat) => Err(Verdict::Overflows),
            (true, Mode::Break) => line_break(),
        };
        let past_lines = |room: Room, end: u32, line_indent: u32| match measure {
            Measure::FirstLine | Measure::Broken => Err(Verdict::Fits),
            Measure::AllLines | Measure::AllLinesFlat => Room {
                remaining: i64::from(self.layout.line_width) - i64::from(end),
                has_suffix: room.has_suffix,
                has_text: end > line_indent,
                line_indent,
                line: room.line + 1,
            }
            .check(),
        };
        match doc.node() {
            Node::Text {
                text,
                width,
                forced,
            } => {
                let room = if forced { before_lines(room)? } else { room };
                let room = room.consume(width)?;
                if forced {
                    let last = text.rsplit('\n').next().unwrap_or(text);
                    past_lines(room, display_width(last), 0)
                } else {
                    Ok(room)
                }
            }
            Node::Verbatim {
                pieces,
                width,
                source_indent,
                ..
            } => {
                let room = before_lines(room)?.consume(width)?;
                let mut end = 0u32;
                let mut line_indent = room.line_indent;
                let mut on_first_line = true;
                for piece in pieces {
                    let text = piece.text();
                    end = match (*piece, on_first_line) {
                        (_, true) if !text.contains('\n') => {
                            end.saturating_add(display_width(text))
                        }
                        (VerbatimPiece::Moved(text), _) => {
                            if text.contains('\n') {
                                line_indent = room.line_indent;
                            }
                            reindented_end(text, source_indent, room.line_indent, end)
                        }
                        (VerbatimPiece::Exact(text), _) => match text.rsplit_once('\n') {
                            None => end.saturating_add(display_width(text)),
                            Some((_, last)) => {
                                line_indent = 0;
                                display_width(last)
                            }
                        },
                    };
                    on_first_line = on_first_line && !text.contains('\n');
                }
                past_lines(room, end, line_indent)
            }
            Node::Space => room.space(),
            Node::Line(line) => match (mode, line) {
                (Mode::Flat, LineMode::Soft) => Ok(room),
                (Mode::Flat, LineMode::SoftOrSpace) => room.space(),
                (Mode::Flat | Mode::Break, LineMode::Hang) => {
                    if room.line_indent <= indent {
                        room.space()
                    } else {
                        line_break()
                    }
                }
                (Mode::Flat, LineMode::Hard | LineMode::Empty)
                | (
                    Mode::Break,
                    LineMode::Soft | LineMode::SoftOrSpace | LineMode::Hard | LineMode::Empty,
                ) => line_break(),
            },
            Node::Snuggle { content, .. } => {
                let content = Piece {
                    doc: content,
                    ..piece
                };
                match mode {
                    Mode::Flat => self.measure(content, room.space()?, measure),
                    Mode::Break => self.measure(content, line_break()?, measure),
                }
            }
            Node::Concat { children, .. } => children.iter().try_fold(room, |room, &child| {
                self.measure(
                    Piece {
                        doc: child,
                        ..piece
                    },
                    room,
                    measure,
                )
            }),
            Node::Group { content, named, .. } => {
                let mode = match (doc.forced(), measure) {
                    (true, _) => Mode::Break,
                    (false, Measure::AllLinesFlat) => Mode::Flat,
                    (false, Measure::FirstLine | Measure::AllLines | Measure::Broken) => mode,
                };
                if named && self.measured.insert(GroupId::of(doc), mode) != Some(mode) {
                    self.memo.clear();
                }
                self.measure(
                    Piece {
                        doc: content,
                        mode,
                        indent,
                    },
                    room,
                    measure,
                )
            }
            Node::Indent { content, .. } => self.measure(
                Piece {
                    doc: content,
                    indent: indent.saturating_add(self.layout.indent_width),
                    ..piece
                },
                room,
                measure,
            ),
            Node::Scope { content, .. } => self.measure(
                Piece {
                    doc: content,
                    ..piece
                },
                room,
                measure,
            ),
            Node::Limited {
                content, max_width, ..
            } => {
                let content = Piece {
                    doc: content,
                    ..piece
                };
                match mode {
                    Mode::Break => self.measure(content, room, measure),
                    Mode::Flat => {
                        let withheld = (room.remaining - i64::from(max_width)).max(0);
                        let capped = Room {
                            remaining: room.remaining - withheld,
                            ..room
                        };
                        let after = self.measure(content, capped, measure)?;
                        Ok(if after.line == room.line {
                            Room {
                                remaining: after.remaining + withheld,
                                ..after
                            }
                        } else {
                            after
                        })
                    }
                }
            }
            Node::IfBreak {
                group,
                breaks,
                flat,
                ..
            } => {
                let chosen = match self.group_mode(group, mode) {
                    Mode::Break => breaks,
                    Mode::Flat => flat,
                };
                self.measure(
                    Piece {
                        doc: chosen,
                        ..piece
                    },
                    room,
                    measure,
                )
            }
            Node::LineSuffix { width, fit, .. } => match fit {
                SuffixWidth::Reserved => room.with_suffix().consume(width),
                SuffixWidth::Ignored => Ok(room.with_suffix()),
            },
            Node::TrailingLine { .. } | Node::ClosingSuffix { .. } => Ok(room.with_suffix()),
            Node::LineSuffixBoundary => match (room.has_suffix, mode) {
                (false, _) => Ok(room),
                (true, Mode::Flat) => Err(Verdict::Overflows),
                (true, Mode::Break) => line_break(),
            },
            Node::ExpandParent => Ok(room),
            Node::BestFitting { variants } => match (mode, measure) {
                (Mode::Flat, _) | (Mode::Break, Measure::AllLinesFlat) => {
                    let first = variants.first();
                    self.measure(
                        Piece {
                            doc: first.doc,
                            mode: first.measure.mode(),
                            indent,
                        },
                        room,
                        measure,
                    )
                }
                (Mode::Break, Measure::FirstLine | Measure::AllLines | Measure::Broken) => {
                    let key: MemoKey = (
                        doc.addr(),
                        indent,
                        measure,
                        room.remaining,
                        room.has_suffix,
                        room.has_text,
                        room.line_indent,
                        room.line,
                    );
                    if let Some(&measured) = self.memo.get(&key) {
                        return measured;
                    }
                    let (most_expanded, candidates) = variants.split_last();
                    let mut best = Err(Verdict::Overflows);
                    for variant in candidates {
                        let flat = Piece {
                            doc: variant.doc,
                            mode: variant.measure.mode(),
                            indent,
                        };
                        best = furthest(best, self.measure(flat, room, measure));
                        if best == Err(Verdict::Fits) {
                            break;
                        }
                    }
                    if best != Err(Verdict::Fits) {
                        let broken = Piece {
                            doc: most_expanded.doc,
                            mode: Mode::Break,
                            indent,
                        };
                        best = furthest(best, self.measure(broken, room, measure));
                    }
                    self.memo.insert(key, best);
                    best
                }
            },
        }
    }
}

fn furthest(a: Measured, b: Measured) -> Measured {
    match (a, b) {
        (Err(Verdict::Fits), _) | (_, Err(Verdict::Fits)) => Err(Verdict::Fits),
        (Ok(a), Ok(b)) => Ok(if a.remaining >= b.remaining { a } else { b }),
        (Ok(room), Err(Verdict::Overflows)) | (Err(Verdict::Overflows), Ok(room)) => Ok(room),
        (Err(Verdict::Overflows), Err(Verdict::Overflows)) => Err(Verdict::Overflows),
    }
}
