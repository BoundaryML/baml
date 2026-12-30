//! The text of a file while its macros are run, and where each part of it
//! comes from.

use std::rc::Rc;

use baml_db::{Expansion, ExpansionPart, MacroFailure, PartOrigin, SourceFile};
use text_size::{TextRange, TextSize};

use crate::place::Place;

/// Which `quote` some text was written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Quoted {
    /// The run of a macro that used the quote: one number for each `#[...]`.
    pub(crate) run: usize,
    /// Where the quote is.
    pub(crate) place: Rc<Place>,
}

/// What stands in the new text for a range of the old one.
#[derive(Debug, Clone)]
pub(crate) enum Fragment {
    /// A range of the old text.
    Same(TextRange),
    /// Text that the `#[...]` at `by` of the written text made.
    Made {
        text: String,
        by: TextRange,
        quoted: Option<Quoted>,
    },
}

/// A range of the old text, and what stands there in the new one.
pub(crate) type Edit = (TextRange, Vec<Fragment>);

#[derive(Debug, Clone)]
pub(crate) struct FileText {
    pub(crate) file: SourceFile,
    text: String,
    expansion: Expansion,
    /// The parts of the text that were written in a `quote`, in order.
    quotes: Vec<(TextRange, Quoted)>,
}

impl FileText {
    pub(crate) fn new(file: SourceFile, text: String) -> Self {
        Self {
            file,
            expansion: Expansion {
                written: text.clone(),
                parts: vec![WHOLE],
                failures: vec![],
                has_unrun: false,
            },
            text,
            quotes: vec![],
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// How the text was made, or `None` when nothing is different from the
    /// written text.
    pub(crate) fn into_expansion(self) -> Option<Expansion> {
        let is_changed = self.text != self.expansion.written || !self.expansion.failures.is_empty();
        is_changed.then_some(self.expansion)
    }

    pub(crate) fn written_range(&self, range: TextRange) -> TextRange {
        self.expansion.written_range(range)
    }

    /// Records that the macro at `range` of the text has no result.
    pub(crate) fn fail(&mut self, range: TextRange, message: impl Into<String>) {
        let failure = MacroFailure {
            range: self.written_range(range),
            message: message.into(),
        };
        if !self.expansion.failures.contains(&failure) {
            self.expansion.failures.push(failure);
        }
    }

    /// The quote that the text at `offset` was written in.
    pub(crate) fn quoted_at(&self, offset: TextSize) -> Option<Quoted> {
        let index = self
            .quotes
            .partition_point(|(range, _)| range.end() <= offset);
        let (range, quoted) = self.quotes.get(index)?;
        range.contains(offset).then(|| quoted.clone())
    }

    pub(crate) fn has_quoted(&self) -> bool {
        !self.quotes.is_empty()
    }

    /// Takes the quoted text for text of the program from here on.
    pub(crate) fn forget_quotes(&mut self) {
        self.quotes.clear();
    }

    /// Takes a `#[...]` that gives no result away. Everything else stays where it is.
    pub(crate) fn blank(&mut self, range: TextRange) {
        self.expansion.has_unrun = true;
        blank(&mut self.text, range);
    }

    /// Replaces ranges of the text that do not overlap.
    pub(crate) fn edit(&mut self, mut edits: Vec<Edit>) {
        if edits.is_empty() {
            return;
        }
        edits.sort_by_key(|(range, _)| range.start());
        let written = std::mem::take(&mut self.expansion.written);
        let failures = std::mem::take(&mut self.expansion.failures);
        let mut new = Self {
            file: self.file,
            text: String::with_capacity(self.text.len()),
            expansion: Expansion {
                written,
                parts: vec![],
                failures,
                has_unrun: self.expansion.has_unrun,
            },
            quotes: vec![],
        };
        let mut done = TextSize::from(0);
        for (range, fragments) in edits {
            new.copy(self, TextRange::new(done, range.start()));
            for fragment in fragments {
                match fragment {
                    Fragment::Same(range) => new.copy(self, range),
                    Fragment::Made { text, by, quoted } => {
                        if text.is_empty() {
                            continue;
                        }
                        let start = TextSize::of(new.text.as_str());
                        let range = TextRange::at(start, TextSize::of(text.as_str()));
                        new.expansion.parts.push(ExpansionPart {
                            start,
                            origin: PartOrigin::Macro(by),
                        });
                        new.quotes.extend(quoted.map(|quoted| (range, quoted)));
                        new.text.push_str(&text);
                    }
                }
            }
            done = range.end();
        }
        new.copy(self, TextRange::new(done, TextSize::of(self.text.as_str())));
        if new.expansion.parts.is_empty() {
            new.expansion.parts.push(WHOLE);
        }
        *self = new;
    }

    /// Appends the text at `range` of `old`.
    fn copy(&mut self, old: &Self, range: TextRange) {
        if range.is_empty() {
            return;
        }
        let to = TextSize::of(self.text.as_str());
        self.text.push_str(&old.text[range]);
        let first = old.expansion.part_at(range.start());
        for part in &old.expansion.parts[first..] {
            if part.start >= range.end() {
                break;
            }
            let from = part.start.max(range.start());
            self.expansion.parts.push(ExpansionPart {
                start: to + (from - range.start()),
                origin: match part.origin {
                    PartOrigin::Written(at) => PartOrigin::Written(at + (from - part.start)),
                    made @ PartOrigin::Macro(_) => made,
                },
            });
        }
        let first = (old.quotes).partition_point(|(quote, _)| quote.end() <= range.start());
        for (quote, quoted) in &old.quotes[first..] {
            let Some(shared) = quote.intersect(range).filter(|shared| !shared.is_empty()) else {
                break;
            };
            let start = to + (shared.start() - range.start());
            self.quotes
                .push((TextRange::at(start, shared.len()), quoted.clone()));
        }
    }
}

const WHOLE: ExpansionPart = ExpansionPart {
    start: TextSize::new(0),
    origin: PartOrigin::Written(TextSize::new(0)),
};

/// Puts a space for every byte of `range` but the line breaks.
pub(crate) fn blank(text: &mut String, range: TextRange) {
    let spaces: String = text[range]
        .bytes()
        .map(|byte| if byte == b'\n' { '\n' } else { ' ' })
        .collect();
    text.replace_range(std::ops::Range::<usize>::from(range), &spaces);
}
