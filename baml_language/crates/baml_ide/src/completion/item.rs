use text_size::TextRange;

/// One completion.
///
/// The item carries the range it REPLACES rather than trusting the editor to
/// guess a word boundary: `@alias`, `baml.http`, and a bare `x` all end at
/// the cursor but start in different places, and only the classification
/// knows where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub source_range: TextRange,
    pub insert: CompletionInsert,
    pub kind: CompletionKind,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub relevance: CompletionRelevance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionInsert {
    Plain(String),
    Snippet(String),
}

impl CompletionInsert {
    pub fn plain_text(&self) -> String {
        match self {
            CompletionInsert::Plain(text) => text.clone(),
            CompletionInsert::Snippet(snippet) => strip_snippet(snippet),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Field,
    Method,
    Function,
    Local,
    Parameter,
    Class,
    Enum,
    EnumVariant,
    Interface,
    TypeAlias,
    Package,
    TypeParam,
    BuiltinType,
    Attribute,
    Keyword,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about one item, deliberately additive: a member \
              can be inherent AND from the reader's own package, and the score \
              below is derived from all of them. Collapsing them into an enum \
              would force a ranking decision into the place that observes the \
              fact instead of the place that weighs it."
)]
pub struct CompletionRelevance {
    pub is_inherent: bool,
    pub is_local: bool,
    pub is_parameter: bool,
    /// Declared in the reader's own package rather than a dependency. The
    /// stdlib's root namespace holds ~150 companion classes and interfaces
    /// that a bare name CAN reach; they are not what a reader reaching for
    /// their own `Point` means.
    pub is_own_package: bool,
}

impl CompletionRelevance {
    pub fn score(&self) -> u32 {
        u32::from(self.is_parameter) * 8
            + u32::from(self.is_local) * 4
            + u32::from(self.is_own_package) * 2
            + u32::from(self.is_inherent)
    }
}

fn strip_snippet(snippet: &str) -> String {
    let mut out = String::with_capacity(snippet.len());
    let mut rest = snippet;
    while let Some(dollar) = rest.find('$') {
        out.push_str(&rest[..dollar]);
        rest = &rest[dollar + 1..];
        if let Some(body) = rest.strip_prefix('{') {
            let Some(close) = body.find('}') else {
                out.push('$');
                out.push('{');
                rest = body;
                continue;
            };
            let placeholder = &body[..close];
            if let Some((_, default)) = placeholder.split_once(':') {
                out.push_str(default);
            }
            rest = &body[close + 1..];
        } else {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_collapses_to_its_defaults_for_clients_without_snippet_support() {
        assert_eq!(
            CompletionInsert::Snippet("map(${1:f})$0".to_string()).plain_text(),
            "map(f)"
        );
        assert_eq!(
            CompletionInsert::Snippet("length()".to_string()).plain_text(),
            "length()"
        );
    }

    #[test]
    fn relevance_ranks_parameters_over_locals_over_inherited_members() {
        let parameter = CompletionRelevance {
            is_parameter: true,
            ..CompletionRelevance::default()
        };
        let local = CompletionRelevance {
            is_local: true,
            ..CompletionRelevance::default()
        };
        let own = CompletionRelevance {
            is_own_package: true,
            ..CompletionRelevance::default()
        };
        let inherent = CompletionRelevance {
            is_inherent: true,
            ..CompletionRelevance::default()
        };
        assert!(parameter.score() > local.score());
        assert!(local.score() > own.score());
        assert!(own.score() > inherent.score());
        assert!(inherent.score() > CompletionRelevance::default().score());
    }
}
