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
    /// What could not be run, or has a result that cannot be used.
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
    /// What was left of the `comptime` code at this range of the written text.
    Comptime(TextRange),
    /// The same text, in a file that is only there while `comptime` code runs.
    /// The names of copies are allowed in it.
    Internal(TextSize),
}

/// Why a macro or `comptime` code has no result, at a range of the written text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroFailure {
    pub stage: Stage,
    pub range: TextRange,
    pub message: String,
}

/// What runs before a program is compiled, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Macros,
    Comptime,
}

impl Expansion {
    /// Where the code at `range` of the new text is in the written text. A range
    /// that starts in one part and ends in another is cut to the first, unless
    /// the user wrote both in this order.
    pub fn written_range(&self, range: TextRange) -> TextRange {
        let start = self.part_at(range.start());
        let from = match self.parts[start].origin {
            PartOrigin::Macro(by) | PartOrigin::Comptime(by) => return by,
            PartOrigin::Written(at) | PartOrigin::Internal(at) => {
                at + (range.start() - self.parts[start].start)
            }
        };
        // The end belongs to the part of the last byte, which the next part
        // starts after.
        let last = range.end().max(range.start() + TextSize::from(1)) - TextSize::from(1);
        let end = self.part_at(last);
        let to = match self.parts[end].origin {
            PartOrigin::Written(at) | PartOrigin::Internal(at) => {
                at + (range.end() - self.parts[end].start)
            }
            PartOrigin::Macro(_) | PartOrigin::Comptime(_) => from,
        };
        if to >= from && (start == end || to > from) {
            return TextRange::new(from, to);
        }
        let length = self.parts[start + 1].start - range.start();
        TextRange::at(from, length)
    }

    /// The expansion of `text`, which the compiler wrote.
    pub fn internal(text: &str) -> Self {
        Self {
            written: text.to_string(),
            parts: vec![ExpansionPart {
                start: TextSize::from(0),
                origin: PartOrigin::Internal(TextSize::from(0)),
            }],
            failures: Vec::new(),
        }
    }

    /// Whether the user did not write the code at `offset` of the new text.
    pub fn is_made(&self, offset: TextSize) -> bool {
        !matches!(
            self.parts[self.part_at(offset)].origin,
            PartOrigin::Written(_)
        )
    }

    /// Whether a macro made the code at `offset` of the new text.
    pub fn is_of_macro(&self, offset: TextSize) -> bool {
        matches!(
            self.parts[self.part_at(offset)].origin,
            PartOrigin::Macro(_)
        )
    }

    /// Where the user wrote the code at `range` of the new text, if only its
    /// `comptime` code is different there. A person should see that text.
    pub fn with_comptime(&self, range: TextRange) -> Option<TextRange> {
        if range.is_empty() {
            return None;
        }
        let first = self.part_at(range.start());
        let last = self.part_at(range.end() - TextSize::from(1));
        let parts = &self.parts[first..=last];
        let has_comptime = |part: &ExpansionPart| matches!(part.origin, PartOrigin::Comptime(_));
        if parts
            .iter()
            .any(|part| !has_comptime(part) && !matches!(part.origin, PartOrigin::Written(_)))
            || !parts.iter().any(has_comptime)
        {
            return None;
        }
        let from = match self.parts[first].origin {
            PartOrigin::Written(at) => at + (range.start() - self.parts[first].start),
            _ => return None,
        };
        let to = match self.parts[last].origin {
            PartOrigin::Written(at) => at + (range.end() - self.parts[last].start),
            PartOrigin::Comptime(by) => by.end(),
            _ => return None,
        };
        (from < to).then(|| TextRange::new(from, to))
    }

    /// Whether the code at `range` of the new text can be less than what the user
    /// wrote, since `comptime` code there has run or still has to.
    pub fn is_changed_by_comptime(&self, range: TextRange) -> bool {
        let first = self.part_at(range.start());
        let parts = &self.parts[first..];
        let parts = &parts[..parts.partition_point(|part| part.start < range.end())];
        let is_left = |part: &ExpansionPart| {
            matches!(
                part.origin,
                PartOrigin::Comptime(_) | PartOrigin::Internal(_)
            )
        };
        // Code of which nothing is left has no part.
        let has_gap = |pair: &[ExpansionPart]| match (pair[0].origin, pair[1].origin) {
            (PartOrigin::Written(at), PartOrigin::Written(next)) => {
                at + (pair[1].start - pair[0].start) != next
            }
            _ => false,
        };
        parts.iter().any(is_left) || parts.windows(2).any(has_gap)
    }

    fn part_at(&self, offset: TextSize) -> usize {
        self.parts
            .partition_point(|part| part.start <= offset)
            .saturating_sub(1)
    }
}

/// What [`marked_variable`] puts after a name. It is long so that it is not in
/// the strings of a program, which are shown with the marks taken out too. A copy of a
/// function with `comptime` code is named the same way.
pub const VARIABLE_MARK: &str = "$__macro";

/// What a variable that a macro declares is called in the new text: `total$__macro3`,
/// where the number is that of the `#[...]`.
pub fn marked_variable(name: &str, run: usize) -> String {
    format!("{name}{VARIABLE_MARK}{run}")
}

/// `text` as a person should see it, with the variables of [`marked_variable`]
/// called what the macro calls them.
pub fn without_variable_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(VARIABLE_MARK) {
        let after = at + VARIABLE_MARK.len();
        let digits = rest[after..].bytes().take_while(u8::is_ascii_digit).count();
        out.push_str(&rest[..at]);
        // A mark is always at the end of a name.
        let is_after_name = out.ends_with(|c: char| c.is_alphanumeric() || c == '_');
        if digits == 0 || !is_after_name {
            out.push_str(VARIABLE_MARK);
        }
        rest = &rest[after..][if is_after_name { digits } else { 0 }..];
    }
    out.push_str(rest);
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
            without_variable_marks(&format!("`{marked}` is `a$m12`")),
            "`total` is `a$m12`"
        );
        assert_eq!(without_variable_marks("\"$__macro12\""), "\"$__macro12\"");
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
    }
    #[test]
    fn comptime_code_is_shown_as_written() {
        // `f { ab } g` became `f { XXX } g`, and a macro made the `g`.
        let part = |start: u32, origin| ExpansionPart {
            start: start.into(),
            origin,
        };
        let expansion = Expansion {
            written: "f { ab } g".to_string(),
            parts: vec![
                part(0, PartOrigin::Written(0.into())),
                part(4, PartOrigin::Comptime(range(4, 6))),
                part(7, PartOrigin::Written(6.into())),
                part(10, PartOrigin::Macro(range(9, 10))),
            ],
            failures: vec![],
        };
        assert_eq!(expansion.with_comptime(range(0, 9)), Some(range(0, 8)));
        assert_eq!(expansion.with_comptime(range(2, 7)), Some(range(2, 6)));
        assert_eq!(expansion.with_comptime(range(0, 4)), None);
        assert_eq!(expansion.with_comptime(range(0, 11)), None);
    }
}
