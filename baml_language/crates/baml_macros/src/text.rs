//! The text of a file while its macros are run, and where each part of it
//! comes from.

use baml_db::{Expansion, ExpansionPart, MacroFailure, PartOrigin, SourceFile, Stage};
use text_size::{TextRange, TextSize};

/// Which `quote` some text was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Quoted {
    /// The run of a macro that used the quote: one number for each `#[...]`.
    pub(crate) run: usize,
    /// The file that the quote is in.
    pub(crate) file: SourceFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    length: TextSize,
    origin: PartOrigin,
    quoted: Option<Quoted>,
}

/// What stands in the new text for a range of the old one.
#[derive(Debug, Clone)]
pub(crate) enum Fragment {
    /// A range of the old text.
    Same(TextRange),
    /// A range of the old text with a space for every byte but the line breaks.
    Blank(TextRange),
    /// Text that the `#[...]` at `by` of the written text made.
    Made {
        text: String,
        by: TextRange,
        quoted: Option<Quoted>,
    },
    /// Text that stands for the `comptime` code at a range of the old text.
    Computed(String, TextRange),
    /// The same, at a range of the written text.
    ComputedAt(String, TextRange),
}

#[derive(Debug, Clone)]
pub(crate) struct FileText {
    pub(crate) file: SourceFile,
    written: String,
    text: String,
    parts: Vec<Part>,
    pub(crate) failures: Vec<MacroFailure>,
}

impl FileText {
    pub(crate) fn new(file: SourceFile, text: String) -> Self {
        Self {
            file,
            parts: vec![Part {
                length: TextSize::of(text.as_str()),
                origin: PartOrigin::Written(0.into()),
                quoted: None,
            }],
            written: text.clone(),
            text,
            failures: vec![],
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Whether anything is different from the written text.
    pub(crate) fn is_changed(&self) -> bool {
        self.text != self.written || !self.failures.is_empty()
    }

    pub(crate) fn expansion(&self) -> Expansion {
        let mut start = TextSize::from(0);
        let parts = self
            .parts
            .iter()
            .map(|part| {
                let part_start = start;
                start += part.length;
                ExpansionPart {
                    start: part_start,
                    origin: part.origin,
                }
            })
            .collect();
        Expansion {
            written: self.written.clone(),
            parts,
            failures: self.failures.clone(),
        }
    }

    pub(crate) fn written_range(&self, range: TextRange) -> TextRange {
        self.expansion().written_range(range)
    }

    /// Records that the macro at `range` of the text has no result.
    pub(crate) fn fail(&mut self, range: TextRange, message: impl Into<String>) {
        self.fail_in(Stage::Macros, range, message);
    }

    pub(crate) fn fail_in(&mut self, stage: Stage, range: TextRange, message: impl Into<String>) {
        let failure = MacroFailure {
            stage,
            range: self.written_range(range),
            message: message.into(),
        };
        if !self.failures.contains(&failure) {
            self.failures.push(failure);
        }
    }

    /// The quote that the text at `offset` was written in.
    pub(crate) fn quoted_at(&self, offset: TextSize) -> Option<Quoted> {
        let mut end = TextSize::from(0);
        for part in &self.parts {
            end += part.length;
            if offset < end {
                return part.quoted;
            }
        }
        None
    }

    pub(crate) fn has_quoted(&self) -> bool {
        self.parts.iter().any(|part| part.quoted.is_some())
    }

    /// Takes the quoted text for text of the program from here on.
    pub(crate) fn forget_quotes(&mut self) {
        for part in &mut self.parts {
            part.quoted = None;
        }
    }

    /// Replaces ranges of the text. They are in order and do not overlap.
    pub(crate) fn edit(&mut self, edits: Vec<(TextRange, Vec<Fragment>)>) {
        if edits.is_empty() {
            return;
        }
        let mut text = String::with_capacity(self.text.len());
        let mut parts: Vec<Part> = Vec::new();
        let mut done = TextSize::from(0);
        for (range, fragments) in edits {
            self.copy(TextRange::new(done, range.start()), &mut text, &mut parts);
            for fragment in fragments {
                match fragment {
                    Fragment::Same(range) => self.copy(range, &mut text, &mut parts),
                    Fragment::Blank(range) => {
                        let start = text.len();
                        self.copy(range, &mut text, &mut parts);
                        let blank = blank(&text[start..]);
                        text.replace_range(start.., &blank);
                    }
                    Fragment::Made {
                        text: made,
                        by,
                        quoted,
                    } => {
                        parts.push(Part {
                            length: TextSize::of(made.as_str()),
                            origin: PartOrigin::Macro(by),
                            quoted,
                        });
                        text.push_str(&made);
                    }
                    Fragment::Computed(made, range) => {
                        parts.push(Part {
                            length: TextSize::of(made.as_str()),
                            origin: self.computed_origin(range),
                            quoted: None,
                        });
                        text.push_str(&made);
                    }
                    Fragment::ComputedAt(made, by) => {
                        parts.push(Part {
                            length: TextSize::of(made.as_str()),
                            origin: PartOrigin::Comptime(by),
                            quoted: None,
                        });
                        text.push_str(&made);
                    }
                }
            }
            done = range.end();
        }
        let rest = TextRange::new(done, TextSize::of(self.text.as_str()));
        self.copy(rest, &mut text, &mut parts);
        parts.retain(|part| part.length > 0.into());
        if parts.is_empty() {
            parts.push(Part {
                length: 0.into(),
                origin: PartOrigin::Written(0.into()),
                quoted: None,
            });
        }
        self.text = text;
        self.parts = parts;
    }

    /// The origin of what stands for the code at `range`. What a macro made
    /// stays the macro's.
    fn computed_origin(&self, range: TextRange) -> PartOrigin {
        let expansion = self.expansion();
        let by = expansion.written_range(range);
        if expansion.is_of_macro(range.start()) {
            PartOrigin::Macro(by)
        } else {
            PartOrigin::Comptime(by)
        }
    }

    fn copy(&self, range: TextRange, text: &mut String, parts: &mut Vec<Part>) {
        text.push_str(&self.text[range]);
        let mut start = TextSize::from(0);
        for part in &self.parts {
            let all = TextRange::at(start, part.length);
            start = all.end();
            let Some(shared) = all.intersect(range) else {
                continue;
            };
            if shared.is_empty() {
                continue;
            }
            let origin = match part.origin {
                PartOrigin::Written(at) => PartOrigin::Written(at + (shared.start() - all.start())),
                made => made,
            };
            parts.push(Part {
                length: shared.len(),
                origin,
                quoted: part.quoted,
            });
        }
    }
}

/// `text` with a space for every byte but the line breaks.
pub(crate) fn blank(text: &str) -> String {
    text.bytes()
        .map(|byte| if byte == b'\n' { '\n' } else { ' ' })
        .collect()
}
