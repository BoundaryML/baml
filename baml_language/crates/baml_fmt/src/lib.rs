pub mod comments;
pub mod format;
pub mod ir;
mod newline_style;
pub mod oracle;

use baml_db::{ProjectDatabase, SourceRootSpec};
use baml_parser::ParseError;
use baml_syntax::{
    complete::{CompleteTree, Incomplete},
    nodes::FileTree,
    token::TokenKind,
};
use bumpalo::Bump;
use newline_style::apply_newline_style;

use crate::{comments::Comments, format::Formatter, ir::Docs};

/// Runs the formatter on the given source code. The output keeps the line
/// ending of `source`'s first line, `\n` or `\r\n`. A file that opts out with
/// `baml-format: ignore` comes back byte for byte.
///
/// Also see [`format_salsa`] if you already have a [`salsa::Database`] with the source files in it.
///
/// # Errors
/// The parser's errors when the source does not parse; see
/// [`FormatterError`] for the two formatter faults that are reported rather
/// than written out.
pub fn format(source: &str, options: &FormatOptions) -> Result<String, FormatterError> {
    let (db, source_file) = single_file_db("file.baml", source);
    Ok(format_salsa(&db, source_file, *options)?.apply_to(source))
}

/// A throwaway database holding exactly one workspace file.
///
/// Formatting is purely syntactic (lexer + parser over one file), so the
/// database carries no stdlib — only the workspace root the file must belong
/// to. The root's virtual path never touches the filesystem.
pub(crate) fn single_file_db(name: &str, source: &str) -> (ProjectDatabase, baml_db::SourceFile) {
    let mut db = ProjectDatabase::new();
    let root = db
        .add_source_root(SourceRootSpec::new(
            "<fmt>",
            baml_db::SourceRootKind::Workspace,
        ))
        .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
    let file = db
        .add_or_update_file_in(root, std::path::Path::new(name), source)
        .unwrap_or_else(|e| unreachable!("the formatter names its one file: {e}"));
    (db, file)
}

/// What formatting a file produced. The database's copy of the file has
/// normalized line endings, so turning this into new file text needs the
/// file's text as it is on disk or in the editor: see [`Formatted::apply_to`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted {
    output: Option<String>,
}

impl Formatted {
    pub fn apply_to(self, raw: &str) -> String {
        match self.output {
            None => raw.to_owned(),
            Some(output) => apply_newline_style(output, raw),
        }
    }
}

#[salsa::tracked(returns(clone))]
pub fn format_salsa(
    db: &dyn salsa::Database,
    file: baml_db::SourceFile,
    options: FormatOptions,
) -> Result<Formatted, FormatterError> {
    let tree = baml_parser::typed_tree(db, file);

    // Honor the documented escape hatch at the shared library boundary so
    // CLI and LSP behavior cannot diverge. Inspect parser-classified comment
    // tokens rather than the raw source: directive-like text inside a string
    // must not disable formatting. This check intentionally precedes the parse
    // error gate so the directive can protect an incomplete or intentionally
    // non-canonical file.
    if has_ignore_directive(&tree) {
        return Ok(Formatted { output: None });
    }

    let errors = baml_parser::typed_parse_errors(db, file);
    if !errors.is_empty() {
        return Err(FormatterError::ParseErrors(errors.to_vec()));
    }

    let complete = CompleteTree::try_from(&*tree).map_err(FormatterError::Incomplete)?;
    let index = baml_parser::tree_index(db, file);
    let comments = Comments::from_tree(&tree, &index);
    let bump = Bump::new();
    let formatter = Formatter::new(Docs::new(&bump), &complete, &index, &comments, options);
    let output = formatter.file().print(options);
    oracle::check(&tree, &output).map_err(FormatterError::Violation)?;
    Ok(Formatted {
        output: Some(output),
    })
}

fn has_ignore_directive(tree: &FileTree) -> bool {
    let tokens = tree.tokens();
    tokens.iter().any(|idx| {
        matches!(
            tokens.kind(idx),
            TokenKind::LineComment | TokenKind::BlockComment | TokenKind::UnclosedBlockComment
        ) && comment_contains_ignore_directive(tree.token_text(idx))
    })
}

fn comment_contains_ignore_directive(comment: &str) -> bool {
    const PREFIX: &str = "baml-format";
    let lowercase = comment.to_ascii_lowercase();
    lowercase.match_indices(PREFIX).any(|(start, _)| {
        lowercase[start + PREFIX.len()..]
            .trim_start()
            .strip_prefix(':')
            .is_some_and(|rest| rest.trim_start().starts_with("ignore"))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FormatOptions {
    /// Maximum line width before wrapping kicks in. Default: `100`. The
    /// widths past which a construct breaks though it would fit — rustfmt's
    /// small heuristics, see [`format::Heuristics`] — are shares of it.
    pub line_width: usize,
    /// Indent width. Default: `4`
    pub indent_width: usize,
}
impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            line_width: 100,
            indent_width: CANONICAL_INDENT_WIDTH,
        }
    }
}

pub const CANONICAL_INDENT_WIDTH: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatterError {
    #[error("{0:?}")]
    ParseErrors(Vec<ParseError>),
    #[error("the parse reported no errors but {} is incomplete", .0.node.kind().name())]
    Incomplete(Incomplete),
    #[error("the formatter broke its oracle: {0}")]
    Violation(oracle::Violation),
}

#[cfg(test)]
mod format_options_tests {
    use super::*;

    #[test]
    fn bigint_literal_unions_preserve_the_suffix() {
        let source = "function value() -> 9007199254740993n | \"unsure\" { 9007199254740993n }\n";
        let options = FormatOptions::default();
        let formatted = format(source, &options).expect("bigint literal union should format");
        assert!(formatted.contains("-> 9007199254740993n | \"unsure\""));
        assert_eq!(format(&formatted, &options).unwrap(), formatted);
    }

    #[test]
    fn default_options_use_the_canonical_four_space_indent() {
        let options = FormatOptions::default();
        assert_eq!(CANONICAL_INDENT_WIDTH, 4);
        assert_eq!(options.indent_width, CANONICAL_INDENT_WIDTH);
        let formatted = format("function f() -> int {\n  result\n}\n", &options).unwrap();
        assert_eq!(formatted, "function f() -> int {\n    result\n}\n");
    }

    #[test]
    fn a_long_operator_chain_formats() {
        let terms = vec!["a"; 20_000].join(" + ");
        let source = format!("function f() -> int {{\n    {terms}\n}}\n");
        let options = FormatOptions::default();
        let formatted = format(&source, &options).expect("the chain formats");
        assert_eq!(formatted.lines().count(), 20_000 + 2);
        assert_eq!(format(&formatted, &options).unwrap(), formatted);
    }

    #[test]
    fn items_are_one_blank_line_apart() {
        let source = "class A {}\n\n\nclass B {}\nclass C {}\n";
        let formatted = format(source, &FormatOptions::default()).expect("the file formats");
        assert_eq!(formatted, "class A {}\n\nclass B {}\n\nclass C {}\n");
    }
}

#[cfg(test)]
mod ignore_directive_tests {
    use super::*;

    #[test]
    fn line_comment_directive_preserves_invalid_source_verbatim() {
        let source = "// BAML-FORMAT : ignore\nfunction unfinished(\n";
        let formatted = format(source, &FormatOptions::default())
            .expect("the ignore directive should bypass parse errors");
        assert_eq!(formatted, source);
    }

    #[test]
    fn doc_comment_is_not_an_ignore_directive() {
        let source = "/// baml-format: ignore\nfunction f() -> int { 1 }\n\n\nclass A {}\n";
        let formatted =
            format(source, &FormatOptions::default()).expect("a documented function formats");
        assert_eq!(
            formatted,
            "/// baml-format: ignore\nfunction f() -> int {\n    1\n}\n\nclass A {}\n"
        );
    }

    #[test]
    fn directive_text_inside_a_string_does_not_disable_formatting() {
        let source = "function main() -> string {\n  let marker = \"// baml-format: ignore\";\n  marker\n}\n\n\nclass A {}\n";
        let formatted = format(source, &FormatOptions::default())
            .expect("directive-like string content is ordinary source text");
        assert_ne!(formatted, source);
        assert!(formatted.ends_with("}\n\nclass A {}\n"));
    }
}

#[cfg(test)]
mod rejection_tests {
    use super::*;

    #[test]
    fn expression_bodied_lambda_is_rejected() {
        let options = FormatOptions::default();
        for arrow in ["->", "=>"] {
            let source = format!(
                "function apply() -> int {{\n    let add_one = (x: int) {arrow} x + 1\n    add_one(41)\n}}\n"
            );
            assert!(
                format(&source, &options).is_err(),
                "formatter must reject a lambda body without braces for {arrow}"
            );
        }
    }

    #[test]
    fn hash_comment_above_function_is_kept() {
        let source = "//# generated text\nfunction generate() -> string {\n    `hello`\n}\n";
        let formatted = format(source, &FormatOptions::default())
            .expect("a function with a leading `//#` comment formats");
        assert_eq!(formatted, source);
    }

    #[test]
    fn hash_line_comments_in_declarations_format() {
        for source in [
            "interface Animal {\n    //# methods\n    function name(self) -> string;\n}\n",
            "//# generated text\nclass Generated {\n    text: string,\n}\n",
        ] {
            let formatted = format(source, &FormatOptions::default())
                .expect("formatter should accept `//#` as a regular line comment");
            assert_eq!(formatted, source);
        }
    }

    #[test]
    fn typed_wildcard_patterns_format_and_round_trip() {
        let source = "\
class Box {
    value: int | string,
}

function classify(v: int | string, xs: (int | string)[], b: Box) -> int {
    let _ : int = 1;
    let a = match (v) {
        let _ : int => 1,
        let _ : string => 2,
    };
    let c = match (xs) {
        [let _ : int, ..] => 3,
        let _ => 4,
    };
    let d = match (b) {
        Box { value: let _ : string } => 5,
        _ => 6,
    };
    a + c + d
}
";
        let expected = "\
class Box {
    value: int | string,
}

function classify(v: int | string, xs: (int | string)[], b: Box) -> int {
    let _: int = 1;
    let a = match (v) {
        let _: int => 1,
        let _: string => 2,
    };
    let c = match (xs) {
        [let _: int, ..] => 3,
        let _ => 4,
    };
    let d = match (b) {
        Box {
            value: let _: string,
        } => 5,
        _ => 6,
    };
    a + c + d
}
";
        let options = FormatOptions::default();
        let once = format(source, &options).expect("typed wildcard patterns must format");
        assert_eq!(once, expected);
        let twice = format(&once, &options).expect("formatted output must round-trip");
        assert_eq!(twice, once);
    }
}
