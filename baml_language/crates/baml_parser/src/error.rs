use std::fmt;

use baml_base::escape::EscapeIssue;
use text_size::TextRange;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ParseError {
    UnexpectedToken {
        expected: String,
        found: String,
        range: TextRange,
    },
    UnexpectedEof {
        expected: String,
        range: TextRange,
    },
    InvalidSyntax {
        message: String,
        range: TextRange,
    },
    AmbiguousUnion {
        range: TextRange,
        groupings: Vec<String>,
    },
    InvalidStringEscape {
        issue: EscapeIssue,
        range: TextRange,
    },
    /// A `//baml:` directive or `/// baml:$trace` hook that names no
    /// directive, has no hook path, repeats a hook, or precedes a declaration
    /// that takes none (E0105).
    InvalidDirective {
        message: String,
        range: TextRange,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedToken {
                expected, found, ..
            } => write!(f, "expected {expected}, found {found}"),
            Self::UnexpectedEof { expected, .. } => write!(f, "expected {expected}, found EOF"),
            Self::InvalidSyntax { message, .. } | Self::InvalidDirective { message, .. } => {
                f.write_str(message)
            }
            Self::InvalidStringEscape { issue, .. } => write!(f, "{issue}"),
            Self::AmbiguousUnion { groupings, .. } => {
                f.write_str("ambiguous union")?;
                for grouping in groupings {
                    write!(f, "; {grouping}")?;
                }
                Ok(())
            }
        }
    }
}

impl ParseError {
    pub const AMBIGUOUS_UNION_MESSAGE: &str = "ambiguous union";

    pub fn ambiguous_union_label(groupings: &[String]) -> String {
        let explicit = "use parentheses to make the intended grouping explicit";
        if groupings.is_empty() {
            explicit.to_string()
        } else {
            let options = groupings
                .iter()
                .map(|grouping| format!("`{grouping}`"))
                .collect::<Vec<_>>()
                .join(" or ");
            format!("{explicit}: {options}")
        }
    }

    pub fn range(&self) -> TextRange {
        match self {
            Self::UnexpectedToken { range, .. }
            | Self::UnexpectedEof { range, .. }
            | Self::InvalidSyntax { range, .. }
            | Self::AmbiguousUnion { range, .. }
            | Self::InvalidStringEscape { range, .. }
            | Self::InvalidDirective { range, .. } => *range,
        }
    }
}
