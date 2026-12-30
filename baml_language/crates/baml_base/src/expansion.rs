//! How the text of a file that uses macros was made.

use text_size::{TextRange, TextSize};

/// The result of running the macros of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    /// The text before any macro was run.
    pub written: String,
    /// Where each part of the new text comes from, in order. The parts cover
    /// the whole text, and the first starts at 0.
    pub parts: Vec<ExpansionPart>,
    /// The macros that could not be run, or whose result cannot be used.
    pub failures: Vec<MacroFailure>,
}

/// A run of the new text with one origin. It ends where the next part starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpansionPart {
    pub start: TextSize,
    pub origin: PartOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartOrigin {
    /// The text that starts here in the written text.
    Written(TextSize),
    /// Code that the `#[...]` at this range of the written text made.
    Macro(TextRange),
}

/// Why a macro has no result, at a range of the written text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroFailure {
    pub range: TextRange,
    pub message: String,
}

impl Expansion {
    /// Where the code at `range` of the new text is in the written text. A range
    /// that starts in one part and ends in another is cut to the first, unless
    /// the user wrote both in this order.
    pub fn written_range(&self, range: TextRange) -> TextRange {
        let start = self.part_at(range.start());
        let from = match self.parts[start].origin {
            PartOrigin::Macro(attribute) => return attribute,
            PartOrigin::Written(at) => at + (range.start() - self.parts[start].start),
        };
        // The end belongs to the part of the last byte, which the next part
        // starts after.
        let last = range.end().max(range.start() + TextSize::from(1)) - TextSize::from(1);
        let end = self.part_at(last);
        let to = match self.parts[end].origin {
            PartOrigin::Written(at) => at + (range.end() - self.parts[end].start),
            PartOrigin::Macro(_) => from,
        };
        if to >= from && (start == end || to > from) {
            return TextRange::new(from, to);
        }
        let length = self.parts[start + 1].start - range.start();
        TextRange::at(from, length)
    }

    /// Whether a macro made the code at `offset` of the new text.
    pub fn is_made(&self, offset: TextSize) -> bool {
        matches!(
            self.parts[self.part_at(offset)].origin,
            PartOrigin::Macro(_)
        )
    }

    /// The `#[...]` that made the code right before `offset`, which is written code,
    /// in `text`, the new text.
    pub fn made_before(&self, text: &str, offset: TextSize) -> Option<TextRange> {
        let part = self.part_at(offset);
        let between = TextRange::new(self.parts[part].start, offset);
        match self.parts[part.checked_sub(1)?].origin {
            PartOrigin::Macro(attribute) if text[between].trim().is_empty() => Some(attribute),
            _ => None,
        }
    }

    /// Whether a macro has no result in `text`, the new text. Its `#[...]` is then
    /// blank there.
    pub fn has_unrun_macro(&self, text: &str) -> bool {
        let ends = (self
            .parts
            .iter()
            .skip(1)
            .map(|part| usize::from(part.start)))
        .chain([text.len()]);
        !self.failures.is_empty()
            || self.parts.iter().zip(ends).any(|(part, end)| {
                let PartOrigin::Written(at) = part.origin else {
                    return false;
                };
                let (start, at) = (usize::from(part.start), usize::from(at));
                text.get(start..end) != self.written.get(at..at + (end - start))
            })
    }

    /// The index of the part that `offset` is in.
    pub fn part_at(&self, offset: TextSize) -> usize {
        self.parts
            .partition_point(|part| part.start <= offset)
            .saturating_sub(1)
    }
}

/// What [`marked_variable`] puts after a name. It is legal in a name, so that no
/// phase of the compiler has to know of it, and nothing that a user writes.
pub const VARIABLE_MARK: &str = "__baml_macro";

/// What a variable that a macro declares is called in the new text:
/// `total__baml_macro3`, where the number is that of the `#[...]`.
pub fn marked_variable(name: &str, run: usize) -> String {
    format!("{name}{VARIABLE_MARK}{run}")
}

/// `text` as a person should see it, with the variables of [`marked_variable`]
/// called what the macro calls them.
pub fn without_variable_marks(text: &str) -> String {
    let mut parts = text.split(VARIABLE_MARK);
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}

/// A hash of the text of a file, which tells the files of two packages apart. It
/// is the same on every machine (FNV-1a).
pub fn text_hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(start: u32, end: u32) -> TextRange {
        TextRange::new(start.into(), end.into())
    }

    #[test]
    fn marks_are_not_shown() {
        let marked = marked_variable("total", 12);
        assert_eq!(
            without_variable_marks(&format!("`{marked}` is `a`")),
            "`total` is `a`"
        );
    }

    #[test]
    fn ranges_lead_back_to_the_written_text() {
        // `#[m]abcdef` became `XXabcYdef`.
        let part = |start: u32, origin| ExpansionPart {
            start: start.into(),
            origin,
        };
        let attribute = range(0, 4);
        let expansion = Expansion {
            written: "#[m]abcdef".to_string(),
            parts: vec![
                part(0, PartOrigin::Macro(attribute)),
                part(2, PartOrigin::Written(4.into())),
                part(5, PartOrigin::Macro(attribute)),
                part(6, PartOrigin::Written(7.into())),
            ],
            failures: vec![],
        };
        assert_eq!(expansion.written_range(range(0, 1)), attribute);
        assert_eq!(expansion.written_range(range(3, 5)), range(5, 7));
        assert_eq!(expansion.written_range(range(3, 8)), range(5, 9));
        assert_eq!(expansion.written_range(range(3, 6)), range(5, 7));
        assert_eq!(expansion.written_range(range(5, 6)), attribute);
        assert_eq!(expansion.written_range(range(9, 9)), range(10, 10));

        let text = "XXabcY ef";
        assert_eq!(expansion.made_before(text, 2.into()), Some(attribute));
        assert_eq!(expansion.made_before(text, 3.into()), None);
        assert_eq!(expansion.made_before(text, 7.into()), Some(attribute));
        assert!(!expansion.has_unrun_macro("XXabcYdef"));
        assert!(expansion.has_unrun_macro(text));
    }
}
